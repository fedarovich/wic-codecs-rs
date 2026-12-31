//! The AVIF encoder.

use std::ffi::CString;

use avif_sys::*;
use wic_codecs_core::formats::options::{FRAME_DURATION, LOOP_COUNT};
use wic_codecs_core::{
    Encoder, Error, FrameParams, OptionSet, PixelFormat, Result, Sample, Settings, Sink, try_zeroed,
};

use crate::common::{Layout, chroma_shifts, layout, rows, write_error};

/// About how many bytes of rows are converted at a time.
const BAND_BYTES: usize = 1 << 20;

/// The side beyond which an image is split into cells, and the largest side of a cell then.
const GRID_FROM: u32 = 8192;
const CELL_SIDE: u32 = 4096;

/// The smallest side of a cell of a grid, and the most cells along a side.
const MIN_CELL: u32 = 64;
const MAX_CELLS: u32 = 256;

/// An image of the library.
struct Image(*mut avifImage);

impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: the image was created by the library and is destroyed once.
        unsafe { avifImageDestroy(self.0) };
    }
}

/// A view of some rows of an image: it shares the planes.
struct View(*mut avifImage);

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: the view was created by the library and is destroyed once. Converting into an image makes
        // the library mark its planes as its own, which those of a view are not: they belong to the image
        // the view was made of, and must not be freed with the view.
        unsafe {
            (*self.0).imageOwnsYUVPlanes = AVIF_FALSE as avifBool;
            (*self.0).imageOwnsAlphaPlane = AVIF_FALSE as avifBool;
            avifImageDestroy(self.0);
        }
    }
}

/// What the options make of the frames: the same for every frame of a file.
#[derive(Copy, Clone)]
struct Plan {
    width: u32,
    height: u32,
    format: PixelFormat,
    shape: Layout,
    yuv: avifPixelFormat,
    depth: u32,
    alpha: bool,
    premultiply: bool,
    range: avifRange,
    primaries: u16,
    transfer: u16,
    matrix: u16,
    sample_position: avifChromaSamplePosition,
    downsampling: avifChromaDownsampling,
    light: (u16, u16),
    /// The turns and the mirror axis the options ask of readers, when they say anything about it.
    transform: Option<(u8, Option<u8>)>,
    columns: u32,
    lines: u32,
    cell_width: u32,
    cell_height: u32,
}

/// A frame that is being written, or is complete and waits to be coded.
struct Frame {
    /// The cells of the frame, row by row; one for an image that is not a grid.
    cells: Vec<Image>,
    duration: u64,
    /// Rows that wait to be converted.
    band: Vec<u8>,
    band_rows: usize,
    filled: usize,
    row: u32,
}

/// An encoder of an AVIF image or image sequence.
pub struct AvifEncoder {
    sink: Box<dyn Sink>,
    raw: *mut avifEncoder,
    plan: Option<Plan>,
    /// The frame rows are written to.
    frame: Option<Frame>,
    /// The frame before it: it is coded when it is known whether another follows.
    pending: Option<Frame>,
    count: u32,
    timescale: u64,
    finished: bool,
}

// SAFETY: the encoder owns the sink and the objects of the library, which are bound to no thread; it is used
// by one thread at a time.
unsafe impl Send for AvifEncoder {}

impl Drop for AvifEncoder {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: the encoder was created by the library and is destroyed once.
            unsafe { avifEncoderDestroy(self.raw) };
        }
    }
}

fn invalid(name: &'static str, message: impl Into<String>) -> Error {
    Error::InvalidOption { name, message: message.into() }
}

/// Splits a side into cells: returns their number and the size of all but the last.
fn cells(name: &'static str, side: u32, chosen: i32, subsampled: bool) -> Result<(u32, u32)> {
    let automatic = chosen == 0;
    let count =
        if automatic { if side > GRID_FROM { side.div_ceil(CELL_SIDE) } else { 1 } } else { chosen as u32 };
    if count == 1 {
        return Ok((1, side));
    }
    // Where the chroma is at half the resolution, cells and image have even sizes
    let size = side.div_ceil(count).next_multiple_of(if subsampled { 2 } else { 1 });
    let fits = size >= MIN_CELL && size * (count - 1) < side && !(subsampled && side % 2 == 1);
    match (fits, automatic) {
        (true, _) => Ok((count, size)),
        (false, true) => Ok((1, side)),
        (false, false) => Err(invalid(
            name,
            format!("{side} pixels do not make {count} cells of at least {MIN_CELL} pixels and an even size"),
        )),
    }
}

impl AvifEncoder {
    /// Creates an encoder that writes to a sink.
    #[must_use]
    pub fn new(sink: Box<dyn Sink>) -> Self {
        Self {
            sink,
            raw: std::ptr::null_mut(),
            plan: None,
            frame: None,
            pending: None,
            count: 0,
            timescale: 1000,
            finished: false,
        }
    }

    /// Makes the error of a call of the library that failed.
    fn failure(&self, code: avifResult) -> Error {
        // SAFETY: the encoder is valid, and its details are plain data.
        let diagnostics = unsafe { (*self.raw).diag };
        write_error(code, &diagnostics)
    }

    /// Creates the encoder of the library from the options of the first frame, and the plan of the frames.
    fn start(&mut self, params: &FrameParams, options: &OptionSet) -> Result<Plan> {
        let format = params.format;
        let shape = layout(format).ok_or(Error::UnsupportedPixelFormat)?;
        let lossless = options.bool("Lossless");
        let quality = |name| options.f32_in(name, 0.0, 1.0).map(|quality| (quality * 100.0).round() as i32);
        let (color_quality, alpha_quality) = (quality("ImageQuality")?, quality("AlphaQuality")?);
        let speed = options.i32_in("Speed", -1, 10)?;
        let gray = shape.format == AVIF_RGB_FORMAT_GRAY;
        let yuv = match (gray, lossless, options.u8_max("ChromaSubsampling", 3)?) {
            (true, ..) | (_, false, 3) => AVIF_PIXEL_FORMAT_YUV400,
            (_, true, _) | (_, _, 0) => AVIF_PIXEL_FORMAT_YUV444,
            (_, _, 1) => AVIF_PIXEL_FORMAT_YUV422,
            _ => AVIF_PIXEL_FORMAT_YUV420,
        };
        let deep = format.sample() == Sample::U16;
        let depth = match options.i32("BitDepth") {
            // Ten bits are what every AV1 decoder reads; twelve keep more of what must not be lost
            0 if deep => {
                if lossless {
                    12
                } else {
                    10
                }
            }
            0 => 8,
            depth @ (8 | 10 | 12) => depth as u32,
            _ => return Err(invalid("BitDepth", "8, 10 or 12 bits are expected")),
        };
        let code_point = |name| options.i32_in(name, 0, 255).map(|value| value as u16);
        // A profile says what the colors are: the code points then say that they do not
        let described = params.metadata.icc.is_some();
        let unless_described = |name: &'static str| {
            if described && !options.is_set(name) { Ok(2) } else { code_point(name) }
        };
        let primaries = unless_described("ColorPrimaries")?;
        let transfer = unless_described("TransferCharacteristics")?;
        let mut matrix = code_point("MatrixCoefficients")?;
        if lossless && yuv == AVIF_PIXEL_FORMAT_YUV444 {
            // Only the identity keeps the colors as they are
            matrix = AVIF_MATRIX_COEFFICIENTS_IDENTITY as u16;
        }
        if matrix == AVIF_MATRIX_COEFFICIENTS_IDENTITY as u16 && yuv != AVIF_PIXEL_FORMAT_YUV444 {
            if gray || yuv == AVIF_PIXEL_FORMAT_YUV400 {
                matrix = AVIF_MATRIX_COEFFICIENTS_BT601 as u16;
            } else {
                return Err(invalid(
                    "MatrixCoefficients",
                    "the identity needs chroma at the full resolution",
                ));
            }
        }
        let full_range = lossless || options.bool("FullRange");
        let quantizer = |name| options.i32_in(name, 0, 63);
        let (shift_x, shift_y) = chroma_shifts(yuv);
        let (columns, cell_width) =
            cells("GridCols", params.width, options.i32_in("GridCols", 0, 256)?, shift_x == 1)?;
        let (lines, cell_height) =
            cells("GridRows", params.height, options.i32_in("GridRows", 0, 256)?, shift_y == 1)?;
        if columns > MAX_CELLS || lines > MAX_CELLS {
            return Err(Error::TooLarge(format!("{}x{} is too large for AVIF", params.width, params.height)));
        }
        let turns = options.u8_max("Rotation", 3)?;
        let mirror = options.u8_max("Mirror", 2)?.checked_sub(1);
        // Without these options, the orientation of the EXIF data is what readers are asked to apply
        let transform = (options.is_set("Rotation") || options.is_set("Mirror")).then_some((turns, mirror));
        let light = |name| options.i32_in(name, 0, 65535).map(|level| level as u16);
        let plan = Plan {
            width: params.width,
            height: params.height,
            format,
            shape,
            yuv,
            depth,
            alpha: format.has_alpha(),
            premultiply: options.bool("PremultiplyAlpha") && !lossless,
            range: if full_range { AVIF_RANGE_FULL } else { AVIF_RANGE_LIMITED },
            primaries,
            transfer,
            matrix,
            sample_position: options.u8_max("ChromaSamplePosition", 2)?.into(),
            downsampling: options.u8_max("ChromaDownsampling", 3)?.into(),
            light: (light("MaxContentLightLevel")?, light("MaxPicAverageLightLevel")?),
            transform,
            columns,
            lines,
            cell_width,
            cell_height,
        };
        let timescale = options.u32("Timescale");
        if timescale == 0 {
            return Err(invalid("Timescale", "at least one unit a second is expected"));
        }
        let repetitions = match options.u32(LOOP_COUNT) {
            0 => AVIF_REPETITION_COUNT_INFINITE,
            count => i32::try_from(count - 1).map_err(|_| invalid(LOOP_COUNT, "too many"))?,
        };
        let keyframes = options.i32_in("KeyframeInterval", 0, i32::MAX)?;
        let tiles = (options.i32_in("TileRowsLog2", 0, 6)?, options.i32_in("TileColsLog2", 0, 6)?);
        let quantizers = (
            quantizer("MinQuantizer")?,
            quantizer("MaxQuantizer")?,
            quantizer("MinQuantizerAlpha")?,
            quantizer("MaxQuantizerAlpha")?,
        );
        let mut specific = Vec::new();
        for item in
            options.string("CodecSpecificOptions").split(';').map(str::trim).filter(|item| !item.is_empty())
        {
            let (key, value) = item.split_once('=').unwrap_or((item, ""));
            let text = |text: &str| {
                CString::new(text.trim()).map_err(|_| {
                    invalid("CodecSpecificOptions", "key=value pairs separated by semicolons are expected")
                })
            };
            specific.push((text(key)?, text(value)?));
        }

        // SAFETY: a plain call.
        self.raw = unsafe { avifEncoderCreate() };
        if self.raw.is_null() {
            return Err(Error::OutOfMemory("libavif cannot create an encoder".into()));
        }
        // SAFETY: the encoder is valid; the fields are its settings, and the library copies the strings.
        unsafe {
            let encoder = &mut *self.raw;
            encoder.maxThreads = Settings::get().threads.clamp(1, 64) as i32;
            encoder.speed = speed;
            encoder.quality = if lossless { AVIF_QUALITY_LOSSLESS as i32 } else { color_quality };
            encoder.qualityAlpha = if lossless { AVIF_QUALITY_LOSSLESS as i32 } else { alpha_quality };
            if !lossless {
                (
                    encoder.minQuantizer,
                    encoder.maxQuantizer,
                    encoder.minQuantizerAlpha,
                    encoder.maxQuantizerAlpha,
                ) = quantizers;
            }
            encoder.autoTiling = avifBool::from(options.bool("AutoTiling"));
            (encoder.tileRowsLog2, encoder.tileColsLog2) = tiles;
            encoder.keyframeInterval = keyframes;
            encoder.timescale = u64::from(timescale);
            encoder.repetitionCount = repetitions;
            for (key, value) in &specific {
                let code = avifEncoderSetCodecSpecificOption(self.raw, key.as_ptr(), value.as_ptr());
                if code != AVIF_RESULT_OK {
                    return Err(invalid("CodecSpecificOptions", crate::common::message(code, &encoder.diag)));
                }
            }
        }
        self.timescale = u64::from(timescale);
        Ok(plan)
    }

    /// Creates the cells of a frame, with planes for its pixels.
    fn allocate(plan: &Plan, params: &FrameParams) -> Result<Vec<Image>> {
        // What the planes take must fit
        let (shift_x, shift_y) = chroma_shifts(plan.yuv);
        let luma = u64::from(plan.width) * u64::from(plan.height);
        let chroma = if plan.yuv == AVIF_PIXEL_FORMAT_YUV400 { 0 } else { 2 * (luma >> (shift_x + shift_y)) };
        let samples = luma + chroma + if plan.alpha { luma } else { 0 };
        let bytes = samples.saturating_mul(if plan.depth > 8 { 2 } else { 1 });
        if bytes > Settings::get().memory_limit {
            return Err(Error::TooLarge(format!(
                "{}x{} does not fit the memory limit",
                plan.width, plan.height
            )));
        }
        let mut cells = Vec::with_capacity((plan.columns * plan.lines) as usize);
        for line in 0..plan.lines {
            for column in 0..plan.columns {
                let width = plan.cell_width.min(plan.width - column * plan.cell_width);
                let height = plan.cell_height.min(plan.height - line * plan.cell_height);
                // SAFETY: plain calls; the image is destroyed with its wrapper, and the library copies the
                // metadata it is given.
                unsafe {
                    let image = Image(avifImageCreate(width, height, plan.depth, plan.yuv));
                    if image.0.is_null() {
                        return Err(Error::OutOfMemory("libavif cannot create an image".into()));
                    }
                    let raw = &mut *image.0;
                    raw.yuvRange = plan.range;
                    raw.yuvChromaSamplePosition = plan.sample_position;
                    raw.colorPrimaries = plan.primaries;
                    raw.transferCharacteristics = plan.transfer;
                    raw.matrixCoefficients = plan.matrix;
                    raw.alphaPremultiplied = avifBool::from(plan.premultiply && plan.alpha);
                    (raw.clli.maxCLL, raw.clli.maxPALL) = plan.light;
                    let planes = if plan.alpha { AVIF_PLANES_ALL } else { AVIF_PLANES_YUV };
                    let mut code = avifImageAllocatePlanes(image.0, planes as avifPlanesFlags);
                    if cells.is_empty() {
                        // The metadata of a grid is that of its first cell
                        let metadata = &params.metadata;
                        if let (AVIF_RESULT_OK, Some(icc)) = (code, metadata.icc.as_deref()) {
                            code = avifImageSetProfileICC(image.0, icc.as_ptr(), icc.len());
                        }
                        if let (AVIF_RESULT_OK, Some(exif)) = (code, metadata.exif.as_deref()) {
                            code = avifImageSetMetadataExif(image.0, exif.as_ptr(), exif.len());
                        }
                        if let (AVIF_RESULT_OK, Some(xmp)) = (code, metadata.xmp.as_deref()) {
                            code = avifImageSetMetadataXMP(image.0, xmp.as_ptr(), xmp.len());
                        }
                    }
                    if let Some((turns, mirror)) = plan.transform {
                        // The library takes the orientation from the EXIF data: the options go before it
                        let raw = &mut *image.0;
                        raw.transformFlags &= !((AVIF_TRANSFORM_IROT | AVIF_TRANSFORM_IMIR) as u32);
                        if turns != 0 {
                            raw.transformFlags |= AVIF_TRANSFORM_IROT as u32;
                            raw.irot.angle = turns;
                        }
                        if let Some(axis) = mirror {
                            raw.transformFlags |= AVIF_TRANSFORM_IMIR as u32;
                            raw.imir.axis = axis;
                        }
                    }
                    if code != AVIF_RESULT_OK {
                        let diagnostics: avifDiagnostics = std::mem::zeroed();
                        return Err(write_error(code, &diagnostics));
                    }
                    cells.push(image);
                }
            }
        }
        Ok(cells)
    }

    /// Converts the rows that wait into the planes of the cells they belong to.
    fn convert(plan: &Plan, frame: &mut Frame) -> avifResult {
        let rows_in_band = frame.filled as u32;
        let first = frame.row - rows_in_band;
        let (line, top) = (first / plan.cell_height, first % plan.cell_height);
        let row_bytes = plan.format.row_bytes(plan.width);
        let size_of_pixel = plan.format.bytes_per_pixel();
        for column in 0..plan.columns {
            let cell = frame.cells[(line * plan.columns + column) as usize].0;
            // SAFETY: the cell is valid and has planes; the band holds `rows_in_band` rows of the frame, of
            // which the cell takes the pixels from its left edge on; the view shares the planes of the
            // cell, which outlives it.
            let code = unsafe {
                let (width, height) = ((*cell).width, (*cell).height);
                let pixels = frame.band.as_mut_ptr().add((column * plan.cell_width) as usize * size_of_pixel);
                let mut band = rows(plan.shape, width, rows_in_band, pixels, row_bytes as u32);
                band.chromaDownsampling = plan.downsampling;
                // The fast conversion of libyuv to the limited range loses a decibel or two, which is nothing
                // next to the time the encoder takes
                band.avoidLibYUV = avifBool::from(plan.range == AVIF_RANGE_LIMITED);
                if top == 0 && rows_in_band == height {
                    avifImageRGBToYUV(cell, &band)
                } else {
                    let view = View(avifImageCreateEmpty());
                    if view.0.is_null() {
                        return AVIF_RESULT_OUT_OF_MEMORY;
                    }
                    let area = avifCropRect { x: 0, y: top, width, height: rows_in_band };
                    match avifImageSetViewRect(view.0, cell, &area) {
                        AVIF_RESULT_OK => avifImageRGBToYUV(view.0, &band),
                        code => code,
                    }
                }
            };
            if code != AVIF_RESULT_OK {
                return code;
            }
        }
        frame.filled = 0;
        AVIF_RESULT_OK
    }

    /// Hands the frame that waits to the library, as the only one of the file or as one of several.
    fn code_pending(&mut self, single: bool) -> Result<()> {
        let (Some(frame), Some(plan)) = (self.pending.take(), self.plan) else { return Ok(()) };
        let grid = frame.cells.len() > 1;
        if grid && !single {
            return Err(Error::unsupported("an AVIF animation cannot be a grid of cells"));
        }
        // SAFETY: the encoder and the cells are valid; the library copies what it needs of the cells before
        // it returns.
        let code = unsafe {
            if single && plan.alpha && frame.cells.iter().all(|cell| avifImageIsOpaque(cell.0) != 0) {
                // Alpha that hides nothing is not worth a plane
                for cell in &frame.cells {
                    avifImageFreePlanes(cell.0, AVIF_PLANES_A as avifPlanesFlags);
                }
            }
            if grid {
                let cells: Vec<*const avifImage> =
                    frame.cells.iter().map(|cell| cell.0.cast_const()).collect();
                let flags = AVIF_ADD_IMAGE_FLAG_SINGLE as avifAddImageFlags;
                avifEncoderAddImageGrid(self.raw, plan.columns, plan.lines, cells.as_ptr(), flags)
            } else {
                let flags = if single { AVIF_ADD_IMAGE_FLAG_SINGLE } else { AVIF_ADD_IMAGE_FLAG_NONE };
                avifEncoderAddImage(self.raw, frame.cells[0].0, frame.duration, flags as avifAddImageFlags)
            }
        };
        if code != AVIF_RESULT_OK {
            return Err(self.failure(code));
        }
        Ok(())
    }
}

impl Encoder for AvifEncoder {
    fn begin_frame(&mut self, params: &FrameParams, options: &OptionSet) -> Result<()> {
        if self.finished {
            return Err(Error::WrongState("the file is complete"));
        }
        if self.frame.is_some() {
            return Err(Error::WrongState("a frame is being written"));
        }
        if params.width == 0 || params.height == 0 {
            return Err(Error::invalid_argument("a frame has at least one pixel"));
        }
        let plan = match self.plan {
            Some(plan) => {
                if (plan.width, plan.height, plan.format) != (params.width, params.height, params.format) {
                    return Err(Error::invalid_argument(
                        "the frames of an AVIF animation have one size and one pixel format",
                    ));
                }
                plan
            }
            None => {
                let plan = self.start(params, options)?;
                self.plan = Some(plan);
                plan
            }
        };
        // The frame before this one is not the only one
        self.code_pending(false)?;
        let duration = u64::from(options.u32(FRAME_DURATION)) * self.timescale / 1000;
        let row_bytes = plan.format.row_bytes(plan.width);
        // Bands are whole pairs of rows, for the chroma that two rows share, and end with their cells
        let band_rows =
            ((BAND_BYTES / row_bytes.max(1)).max(2) & !1).min(plan.cell_height.next_multiple_of(2) as usize);
        let length = row_bytes
            .checked_mul(band_rows)
            .filter(|length| (*length as u64) <= Settings::get().memory_limit);
        let Some(length) = length else {
            return Err(Error::TooLarge("the rows of the image are too long".into()));
        };
        let cells = Self::allocate(&plan, params)?;
        self.frame = Some(Frame {
            cells,
            duration: duration.max(1),
            band: try_zeroed(length)?,
            band_rows,
            filled: 0,
            row: 0,
        });
        Ok(())
    }

    fn write_rows(&mut self, data: &[u8], stride: usize, rows: u32) -> Result<()> {
        let (Some(frame), Some(plan)) = (self.frame.as_mut(), self.plan.as_ref()) else {
            return Err(Error::WrongState("no frame has been started"));
        };
        if rows == 0 {
            return Ok(());
        }
        let row_bytes = plan.format.row_bytes(plan.width);
        if rows > plan.height - frame.row {
            return Err(Error::invalid_argument("more rows than the frame has"));
        }
        if stride < row_bytes || data.len() < stride * (rows as usize - 1) + row_bytes {
            return Err(Error::invalid_argument("the buffer is smaller than the rows"));
        }
        for row in data.chunks(stride).take(rows as usize) {
            let start = frame.filled * row_bytes;
            frame.band[start..start + row_bytes].copy_from_slice(&row[..row_bytes]);
            frame.filled += 1;
            frame.row += 1;
            if frame.filled == frame.band_rows
                || frame.row == plan.height
                || frame.row % plan.cell_height == 0
            {
                let code = Self::convert(plan, frame);
                if code != AVIF_RESULT_OK {
                    // SAFETY: the details are plain data, and the conversion leaves none.
                    let diagnostics: avifDiagnostics = unsafe { std::mem::zeroed() };
                    self.frame = None;
                    return Err(write_error(code, &diagnostics));
                }
            }
        }
        Ok(())
    }

    fn end_frame(&mut self) -> Result<()> {
        let (Some(frame), Some(plan)) = (self.frame.as_mut(), self.plan.as_ref()) else {
            return Err(Error::WrongState("no frame has been started"));
        };
        if frame.row != plan.height {
            return Err(Error::WrongState("the frame has rows missing"));
        }
        // The rows are in the planes: the band has done its work
        frame.band = Vec::new();
        self.pending = self.frame.take();
        self.count += 1;
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if self.finished || self.frame.is_some() || self.count == 0 {
            return Err(Error::WrongState("no frame is ready to be written"));
        }
        self.code_pending(self.count == 1)?;
        let mut output = avifRWData { data: std::ptr::null_mut(), size: 0 };
        // SAFETY: the encoder is valid; the library allocates the file, which is freed below.
        let code = unsafe { avifEncoderFinish(self.raw, &mut output) };
        let result = if code == AVIF_RESULT_OK && !output.data.is_null() {
            // SAFETY: the library returned `size` bytes.
            let file = unsafe { std::slice::from_raw_parts(output.data, output.size) };
            self.sink.write_all(file).and_then(|()| self.sink.flush()).map_err(Error::StreamWrite)
        } else {
            Err(self.failure(code))
        };
        // SAFETY: the data is the library's to free, and is not used after.
        unsafe { avifRWDataFree(&mut output) };
        self.finished = result.is_ok();
        result
    }
}
