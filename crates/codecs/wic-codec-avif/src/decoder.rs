//! The AVIF decoder.

use std::ffi::c_void;
use std::io::{self, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};

use avif_sys::*;
use wic_codecs_core::{
    Access, AnimationInfo, ContainerInfo, DecodeRequest, Decoder, Error, FrameInfo, Metadata, PixelFormat,
    Rect, Result, Scaling, Settings, Source, try_zeroed,
};

use crate::common::{Layout, chroma_shifts, layout, read_error, rows};

/// How many pixels around a region are converted with it when the chroma has to be interpolated, so that
/// the region comes out as it does in the whole frame.
const MARGIN: u32 = 4;

/// The file, as the library reads it.
struct Input {
    source: Box<dyn Source>,
    length: u64,
    /// What the library last asked for: it is good until it asks again.
    buffer: Vec<u8>,
    error: Option<io::Error>,
}

/// The reader of the library: its structure of callbacks, then what they work on.
#[repr(C)]
struct Io {
    raw: avifIO,
    input: Input,
}

unsafe extern "C" fn read(
    io: *mut avifIO,
    flags: u32,
    offset: u64,
    size: usize,
    out: *mut avifROData,
) -> avifResult {
    // SAFETY: the reader is the first field of an `Io`, which the pointer was made from; the library passes
    // a place for what was read.
    let (input, out) = unsafe { (&mut (*io.cast::<Io>()).input, &mut *out) };
    if flags != 0 || offset > input.length || input.error.is_some() {
        return AVIF_RESULT_IO_ERROR;
    }
    // Less than was asked for is what the end of the file gives
    let size = (input.length - offset).min(size as u64);
    if size > Settings::get().memory_limit {
        return AVIF_RESULT_OUT_OF_MEMORY;
    }
    let size = size as usize;
    let result = catch_unwind(AssertUnwindSafe(|| {
        input.buffer.clear();
        input.buffer.try_reserve(size).map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
        input.buffer.resize(size, 0);
        input.source.seek(SeekFrom::Start(offset))?;
        input.source.read_exact(&mut input.buffer)
    }));
    match result {
        Ok(Ok(())) => {
            *out = avifROData { data: input.buffer.as_ptr(), size };
            AVIF_RESULT_OK
        }
        Ok(Err(error)) if error.kind() == io::ErrorKind::OutOfMemory => AVIF_RESULT_OUT_OF_MEMORY,
        Ok(Err(error)) => {
            input.error = Some(error);
            AVIF_RESULT_IO_ERROR
        }
        Err(_) => {
            input.error = Some(io::Error::other("the stream panicked"));
            AVIF_RESULT_IO_ERROR
        }
    }
}

/// How a file wants its image turned before it is shown: first rotated, then mirrored.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
struct Orientation {
    /// Quarter turns anti-clockwise.
    turns: u8,
    /// Whether top and bottom are exchanged after the turns.
    flip_rows: bool,
    /// Whether left and right are exchanged after the turns.
    flip_columns: bool,
}

impl Orientation {
    fn is_identity(self) -> bool {
        self == Self::default()
    }

    /// Returns the pixel of an image of a size that a pixel of the frame shows.
    fn source(self, (x, y): (u32, u32), (width, height): (u32, u32)) -> (u32, u32) {
        let (turned_width, turned_height) =
            if self.turns % 2 == 1 { (height, width) } else { (width, height) };
        let x = if self.flip_columns { turned_width - 1 - x } else { x };
        let y = if self.flip_rows { turned_height - 1 - y } else { y };
        match self.turns {
            0 => (x, y),
            1 => (width - 1 - y, x),
            2 => (width - 1 - x, height - 1 - y),
            _ => (y, height - 1 - x),
        }
    }
}

/// Makes EXIF data say that the picture is upright.
///
/// In this format the orientation of a picture is in its rotation and mirror properties, which the decoder
/// applies; the orientation of the EXIF data is to be ignored, and a reader that applied it too would turn
/// the picture twice.
fn upright(exif: &mut [u8]) {
    const ORIENTATION: u16 = 0x0112;
    const SHORT: u16 = 3;
    let big_endian = match exif.get(..4) {
        Some(b"MM\0*") => true,
        Some(b"II*\0") => false,
        _ => return,
    };
    let short = |bytes: &[u8]| {
        let bytes = [bytes[0], bytes[1]];
        if big_endian { u16::from_be_bytes(bytes) } else { u16::from_le_bytes(bytes) }
    };
    let long = |bytes: &[u8]| {
        let bytes = [bytes[0], bytes[1], bytes[2], bytes[3]];
        if big_endian { u32::from_be_bytes(bytes) } else { u32::from_le_bytes(bytes) }
    };
    let Some(directory) = exif.get(4..8).map(|offset| long(offset) as usize) else { return };
    let Some(count) =
        exif.get(directory..).and_then(|rest| rest.get(..2)).map(|count| usize::from(short(count)))
    else {
        return;
    };
    for index in 0..count {
        let start = directory + 2 + index * 12;
        let Some(entry) = exif.get(start..start + 12) else { return };
        if short(entry) == ORIENTATION && short(&entry[2..]) == SHORT && long(&entry[4..]) == 1 {
            let one = if big_endian { 1u16.to_be_bytes() } else { 1u16.to_le_bytes() };
            exif[start + 8..start + 10].copy_from_slice(&one);
            return;
        }
    }
}

/// A view of a part of an image of the library: it shares the planes.
struct View(*mut avifImage);

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: the image was created by the library and is destroyed once.
        unsafe { avifImageDestroy(self.0) };
    }
}

/// A decoder of an AVIF image or image sequence.
pub struct AvifDecoder {
    // The decoder of the library refers to the reader: it is destroyed first, in `drop`
    raw: *mut avifDecoder,
    /// On the heap: the library keeps its address.
    io: Box<Io>,
    container: ContainerInfo,
    /// The size of the frames, as they are shown.
    width: u32,
    height: u32,
    /// The part of the coded image that is shown, before it is turned.
    crop: Rect,
    orientation: Orientation,
    formats: Vec<PixelFormat>,
    /// The frame the library holds the planes of.
    current: Option<u32>,
    metadata: Metadata,
}

// SAFETY: the decoder owns the objects of the library, which are bound to no thread; it is used by one
// thread at a time.
unsafe impl Send for AvifDecoder {}

impl Drop for AvifDecoder {
    fn drop(&mut self) {
        // SAFETY: the decoder was created by the library and is destroyed once, before its reader.
        unsafe { avifDecoderDestroy(self.raw) };
    }
}

impl AvifDecoder {
    /// Opens a file.
    ///
    /// # Errors
    ///
    /// [`Error::BadImage`] for a file the library does not parse, [`Error::Unsupported`] for one it cannot
    /// decode, [`Error::TooLarge`] for an image beyond the memory limit, or the error of the stream.
    pub fn new(mut source: Box<dyn Source>) -> Result<Self> {
        let length = source.seek(SeekFrom::End(0)).map_err(Error::from_read)?;
        let io = Box::new(Io {
            raw: avifIO {
                destroy: None,
                read: Some(read),
                write: None,
                sizeHint: length,
                persistent: AVIF_FALSE as avifBool,
                data: std::ptr::null_mut::<c_void>(),
            },
            input: Input { source, length, buffer: Vec::new(), error: None },
        });
        // SAFETY: plain calls; the reader is on the heap and outlives the decoder of the library.
        let raw = unsafe { avifDecoderCreate() };
        if raw.is_null() {
            return Err(Error::OutOfMemory("libavif cannot create a decoder".into()));
        }
        let mut decoder = Self {
            raw,
            io,
            container: ContainerInfo { frame_count: 1, animation: None },
            width: 0,
            height: 0,
            crop: Rect::full(0, 0),
            orientation: Orientation::default(),
            formats: Vec::new(),
            current: None,
            metadata: Metadata::default(),
        };
        let settings = Settings::get();
        // The planes of a pixel take from one and a half to eight bytes
        let pixels = (settings.memory_limit / 3).clamp(1, u64::from(AVIF_DEFAULT_IMAGE_SIZE_LIMIT));
        // SAFETY: the decoder is valid; the fields are its settings, and the reader outlives it.
        let code = unsafe {
            (*raw).maxThreads = settings.threads.clamp(1, 64) as i32;
            (*raw).imageSizeLimit = pixels as u32;
            // Files that leave out boxes a reader can do without are common
            (*raw).strictFlags = AVIF_STRICT_CLAP_VALID as avifStrictFlags;
            avifDecoderSetIO(raw, &raw mut decoder.io.raw);
            avifDecoderParse(raw)
        };
        if code != AVIF_RESULT_OK {
            return Err(decoder.failure(code));
        }
        // SAFETY: after parsing, the decoder describes the file and its image describes the frames.
        let (image, count, repetitions, alpha) =
            unsafe { (&*(*raw).image, (*raw).imageCount, (*raw).repetitionCount, (*raw).alphaPresent != 0) };
        if image.width == 0 || image.height == 0 || count < 1 {
            return Err(Error::bad_image("an AVIF file without an image"));
        }
        if !matches!(image.depth, 8 | 10 | 12) {
            return Err(Error::unsupported(format!("AVIF with {} bits a sample", image.depth)));
        }
        if count > 1 {
            // The library counts the repetitions after the first showing; without a count, players loop
            let loop_count =
                u32::try_from(repetitions).map_or(0, |repetitions| repetitions.saturating_add(1));
            decoder.container =
                ContainerInfo { frame_count: count as u32, animation: Some(AnimationInfo { loop_count }) };
        }
        decoder.crop = Rect::full(image.width, image.height);
        if image.transformFlags & AVIF_TRANSFORM_CLAP as u32 != 0 {
            let mut crop = avifCropRect::default();
            // SAFETY: plain data in, plain data out.
            let valid = unsafe {
                let mut diagnostics: avifDiagnostics = std::mem::zeroed();
                avifCropRectFromCleanApertureBox(
                    &mut crop,
                    &image.clap,
                    image.width,
                    image.height,
                    &mut diagnostics,
                )
            };
            let area = Rect { x: crop.x, y: crop.y, width: crop.width, height: crop.height };
            if valid != 0 && crop.width > 0 && crop.height > 0 && area.fits(image.width, image.height) {
                decoder.crop = area;
            }
        }
        if image.transformFlags & AVIF_TRANSFORM_IROT as u32 != 0 {
            decoder.orientation.turns = image.irot.angle & 3;
        }
        if image.transformFlags & AVIF_TRANSFORM_IMIR as u32 != 0 {
            // Axis 0 exchanges top and bottom, axis 1 left and right
            decoder.orientation.flip_rows = image.imir.axis == 0;
            decoder.orientation.flip_columns = image.imir.axis != 0;
        }
        (decoder.width, decoder.height) = match decoder.orientation.turns % 2 {
            0 => (decoder.crop.width, decoder.crop.height),
            _ => (decoder.crop.height, decoder.crop.width),
        };

        use PixelFormat as P;
        let gray = image.yuvFormat == AVIF_PIXEL_FORMAT_YUV400;
        let native = match (image.depth > 8, alpha, gray) {
            (false, true, _) => P::Bgra32,
            (false, false, true) => P::Gray8,
            (false, false, false) => P::Bgr24,
            (true, true, _) => P::Rgba64,
            (true, false, true) => P::Gray16,
            (true, false, false) => P::Rgb48,
        };
        decoder.formats = vec![native];
        let others = [
            P::Bgra32,
            P::Bgr24,
            P::Rgba32,
            P::Rgb24,
            P::Pbgra32,
            P::Prgba32,
            P::Gray8,
            P::Rgba64,
            P::Rgb48,
            P::Prgba64,
            P::Gray16,
        ];
        decoder.formats.extend(others.into_iter().filter(|format| *format != native));

        let block = |data: &avifRWData| {
            // SAFETY: the library owns the block, which holds `size` bytes.
            (!data.data.is_null() && data.size > 0)
                .then(|| unsafe { std::slice::from_raw_parts(data.data, data.size) })
        };
        decoder.metadata = Metadata {
            icc: block(&image.icc).map(<[u8]>::to_vec),
            exif: block(&image.exif).and_then(|exif| {
                let mut offset = 0usize;
                // SAFETY: the block is valid; the library looks for the start of the TIFF structure in it.
                let found = unsafe { avifGetExifTiffHeaderOffset(exif.as_ptr(), exif.len(), &mut offset) };
                (found == AVIF_RESULT_OK && offset < exif.len()).then(|| {
                    let mut exif = exif[offset..].to_vec();
                    upright(&mut exif);
                    exif
                })
            }),
            xmp: block(&image.xmp).map(<[u8]>::to_vec),
        };
        Ok(decoder)
    }

    /// Makes the error of a call of the library that failed.
    fn failure(&mut self, code: avifResult) -> Error {
        // SAFETY: the decoder is valid, and its details are plain data.
        let diagnostics = unsafe { (*self.raw).diag };
        read_error(code, &diagnostics, self.io.input.error.take())
    }

    fn check(&self, index: u32) -> Result<()> {
        if index < self.container.frame_count { Ok(()) } else { Err(Error::FrameMissing(index)) }
    }

    /// Has the library decode a frame, unless it holds its planes already.
    fn load(&mut self, index: u32) -> Result<()> {
        if self.current == Some(index) {
            return Ok(());
        }
        self.current = None;
        // SAFETY: the decoder is valid and has parsed the file.
        let code = unsafe { avifDecoderNthImage(self.raw, index) };
        if code != AVIF_RESULT_OK {
            return Err(self.failure(code));
        }
        self.io.input.error = None;
        // SAFETY: the library has decoded the frame into its image.
        let image = unsafe { &*(*self.raw).image };
        if !self.crop.fits(image.width, image.height) || image.yuvPlanes[0].is_null() {
            return Err(Error::bad_image("the frames of the AVIF file differ in size"));
        }
        self.current = Some(index);
        Ok(())
    }

    /// Converts a region of the image the library holds to rows of pixels `stride` bytes apart.
    fn convert(
        &mut self,
        region: Rect,
        format: PixelFormat,
        shape: Layout,
        out: &mut [u8],
        stride: usize,
    ) -> Result<()> {
        // SAFETY: a frame is loaded: the image of the decoder holds its planes.
        let image = unsafe { (*self.raw).image };
        // SAFETY: as above.
        let (width, height, yuv) = unsafe { ((*image).width, (*image).height, (*image).yuvFormat) };
        let (shift_x, shift_y) = chroma_shifts(yuv);
        // Chroma that is interpolated takes its neighbors into account: the region is converted with some
        // of what surrounds it, from a place where the chroma starts
        let margin = |shift: u32| if shift == 0 { 0 } else { MARGIN };
        let left = region.x.saturating_sub(margin(shift_x)) & !shift_x;
        let top = region.y.saturating_sub(margin(shift_y)) & !shift_y;
        let outer = Rect {
            x: left,
            y: top,
            width: (region.x + region.width).saturating_add(margin(shift_x)).min(width) - left,
            height: (region.y + region.height).saturating_add(margin(shift_y)).min(height) - top,
        };
        let row = format.row_bytes(region.width);
        if outer != region {
            let outer_stride = format.row_bytes(outer.width);
            let length = outer_stride.checked_mul(outer.height as usize);
            let Some(length) = length.filter(|length| (*length as u64) <= Settings::get().memory_limit)
            else {
                return Err(Error::TooLarge("the region is too large to convert".into()));
            };
            let mut pixels = try_zeroed(length)?;
            self.convert_exactly(outer, shape, &mut pixels, outer_stride)?;
            let skip = format.row_bytes(region.x - left);
            let lines = pixels.chunks(outer_stride).skip((region.y - top) as usize);
            for (line, from) in out.chunks_mut(stride).zip(lines).take(region.height as usize) {
                line[..row].copy_from_slice(&from[skip..skip + row]);
            }
            return Ok(());
        }
        self.convert_exactly(region, shape, out, stride)
    }

    /// Converts a region of the image the library holds, which starts where its chroma does.
    fn convert_exactly(&mut self, region: Rect, shape: Layout, out: &mut [u8], stride: usize) -> Result<()> {
        let Ok(row_bytes) = u32::try_from(stride) else {
            return Err(Error::invalid_argument("the rows are too far apart"));
        };
        let mut pixels = rows(shape, region.width, region.height, out.as_mut_ptr(), row_bytes);
        // SAFETY: a frame is loaded: the image of the decoder describes it.
        let (range, matrix) = unsafe {
            let image = &*(*self.raw).image;
            (image.yuvRange, i32::from(image.matrixCoefficients))
        };
        // The fast conversion of libyuv is some decibels off for the limited range of every matrix but that
        // of BT.601, which the library also takes where a file names none: there the exact one is worth
        // its time
        let fast = matches!(
            matrix,
            AVIF_MATRIX_COEFFICIENTS_BT470BG
                | AVIF_MATRIX_COEFFICIENTS_BT601
                | AVIF_MATRIX_COEFFICIENTS_UNSPECIFIED
        );
        pixels.avoidLibYUV = avifBool::from(range == AVIF_RANGE_LIMITED && !fast);
        // SAFETY: a frame is loaded; the view shares the planes of the image, which outlives it, and the
        // library writes `region.height` rows of `region.width` pixels, `stride` bytes apart, into a buffer
        // the caller checked.
        let code = unsafe {
            let image = (*self.raw).image;
            if region == Rect::full((*image).width, (*image).height) {
                avifImageYUVToRGB(image, &mut pixels)
            } else {
                let view = View(avifImageCreateEmpty());
                if view.0.is_null() {
                    return Err(Error::OutOfMemory("libavif cannot create an image".into()));
                }
                let area =
                    avifCropRect { x: region.x, y: region.y, width: region.width, height: region.height };
                match avifImageSetViewRect(view.0, image, &area) {
                    AVIF_RESULT_OK => avifImageYUVToRGB(view.0, &mut pixels),
                    code => code,
                }
            }
        };
        if code != AVIF_RESULT_OK {
            return Err(self.failure(code));
        }
        Ok(())
    }
}

impl Decoder for AvifDecoder {
    fn container(&self) -> &ContainerInfo {
        &self.container
    }

    fn frame_info(&mut self, index: u32) -> Result<FrameInfo> {
        self.check(index)?;
        let duration_ms = if self.container.animation.is_some() {
            let mut timing = avifImageTiming::default();
            // SAFETY: the decoder has parsed the file; the timing is plain data.
            let code = unsafe { avifDecoderNthImageTiming(self.raw, index, &mut timing) };
            if code != AVIF_RESULT_OK {
                return Err(self.failure(code));
            }
            let milliseconds = (timing.duration * 1000.0).round();
            Some(if milliseconds.is_finite() {
                milliseconds.clamp(0.0, f64::from(u32::MAX)) as u32
            } else {
                0
            })
        } else {
            None
        };
        Ok(FrameInfo {
            width: self.width,
            height: self.height,
            format: self.formats[0],
            formats: self.formats.clone(),
            dpi: (96.0, 96.0),
            scaling: Scaling::None,
            // The library keeps the planes of the frame it decoded last: any part of it is at hand
            access: Access::Random,
            duration_ms,
        })
    }

    fn decode(&mut self, index: u32, request: &DecodeRequest, out: &mut [u8], stride: usize) -> Result<()> {
        self.check(index)?;
        let format = request.format;
        let Some(shape) = layout(format).filter(|_| self.formats.contains(&format)) else {
            return Err(Error::UnsupportedPixelFormat);
        };
        if (request.scaled_width, request.scaled_height) != (self.width, self.height) {
            return Err(Error::invalid_argument("the decoder does not scale"));
        }
        let rect = request.rect;
        if !rect.fits(self.width, self.height) {
            return Err(Error::invalid_argument("the rectangle is not inside the frame"));
        }
        let row = format.row_bytes(rect.width);
        if stride < row || out.len() < stride * (rect.height as usize - 1) + row {
            return Err(Error::invalid_argument("the buffer is smaller than the rectangle"));
        }
        self.load(index)?;
        let (crop, orientation) = (self.crop, self.orientation);
        if orientation.is_identity() {
            let region = Rect { x: crop.x + rect.x, y: crop.y + rect.y, ..rect };
            return self.convert(region, format, shape, out, stride);
        }
        // The part of the image the rectangle shows is converted as it lies, and turned on the way out
        let size = (crop.width, crop.height);
        let first = orientation.source((rect.x, rect.y), size);
        let last = orientation.source((rect.x + rect.width - 1, rect.y + rect.height - 1), size);
        let part = Rect {
            x: first.0.min(last.0),
            y: first.1.min(last.1),
            width: first.0.abs_diff(last.0) + 1,
            height: first.1.abs_diff(last.1) + 1,
        };
        let part_stride = format.row_bytes(part.width);
        let length = part_stride.checked_mul(part.height as usize);
        let Some(length) = length.filter(|length| (*length as u64) <= Settings::get().memory_limit) else {
            return Err(Error::TooLarge("the region is too large to turn".into()));
        };
        let mut pixels = try_zeroed(length)?;
        let region = Rect { x: crop.x + part.x, y: crop.y + part.y, ..part };
        self.convert(region, format, shape, &mut pixels, part_stride)?;
        let size_of_pixel = format.bytes_per_pixel();
        let place = |(x, y): (u32, u32)| {
            ((y - part.y) as usize * part_stride + (x - part.x) as usize * size_of_pixel) as isize
        };
        for (y, line) in (rect.y..rect.y + rect.height).zip(out.chunks_mut(stride)) {
            // Along a row of the frame, the image is walked in a straight line
            let mut from = place(orientation.source((rect.x, y), size));
            let step =
                if rect.width > 1 { place(orientation.source((rect.x + 1, y), size)) - from } else { 0 };
            for pixel in line[..row].chunks_exact_mut(size_of_pixel) {
                pixel.copy_from_slice(&pixels[from as usize..from as usize + size_of_pixel]);
                from += step;
            }
        }
        Ok(())
    }

    fn metadata(&mut self, index: u32) -> Result<Metadata> {
        self.check(index)?;
        Ok(self.metadata.clone())
    }
}
