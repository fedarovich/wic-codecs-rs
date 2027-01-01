//! The JPEG XL encoder.

use std::ffi::{CString, c_int, c_void};
use std::io::{self, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};

use jxl_sys::*;
use wic_codecs_core::convert::{drop_4_to_3, quality_to_percent, swap_red_blue_8};
use wic_codecs_core::formats::options::{FRAME_DURATION, LOOP_COUNT};
use wic_codecs_core::{
    Encoder, Error, FrameParams, Metadata, OptionSet, PixelBuffer, PixelFormat, Result, Sample, Sink,
};

use crate::common::{Runner, layout};

/// The options that are settings of a frame with whole-number values, with the range each is checked against
/// here; the library checks them again.
const SETTINGS: &[(&str, JxlEncoderFrameSettingId, i32, i32)] = &[
    ("Effort", JXL_ENC_FRAME_SETTING_EFFORT, 1, 10),
    ("DecodingSpeed", JXL_ENC_FRAME_SETTING_DECODING_SPEED, 0, 4),
    ("BrotliEffort", JXL_ENC_FRAME_SETTING_BROTLI_EFFORT, -1, 11),
    ("Resampling", JXL_ENC_FRAME_SETTING_RESAMPLING, -1, 8),
    ("ExtraChannelResampling", JXL_ENC_FRAME_SETTING_EXTRA_CHANNEL_RESAMPLING, -1, 8),
    ("Noise", JXL_ENC_FRAME_SETTING_NOISE, -1, 1),
    ("Dots", JXL_ENC_FRAME_SETTING_DOTS, -1, 1),
    ("Patches", JXL_ENC_FRAME_SETTING_PATCHES, -1, 1),
    ("Epf", JXL_ENC_FRAME_SETTING_EPF, -1, 3),
    ("Gaborish", JXL_ENC_FRAME_SETTING_GABORISH, -1, 1),
    ("Modular", JXL_ENC_FRAME_SETTING_MODULAR, -1, 1),
    ("KeepInvisible", JXL_ENC_FRAME_SETTING_KEEP_INVISIBLE, -1, 1),
    ("GroupOrder", JXL_ENC_FRAME_SETTING_GROUP_ORDER, -1, 1),
    ("GroupOrderCenterX", JXL_ENC_FRAME_SETTING_GROUP_ORDER_CENTER_X, -1, i32::MAX),
    ("GroupOrderCenterY", JXL_ENC_FRAME_SETTING_GROUP_ORDER_CENTER_Y, -1, i32::MAX),
    ("Responsive", JXL_ENC_FRAME_SETTING_RESPONSIVE, -1, 1),
    ("ProgressiveAc", JXL_ENC_FRAME_SETTING_PROGRESSIVE_AC, -1, 1),
    ("QProgressiveAc", JXL_ENC_FRAME_SETTING_QPROGRESSIVE_AC, -1, 1),
    ("ProgressiveDc", JXL_ENC_FRAME_SETTING_PROGRESSIVE_DC, -1, 2),
    ("PaletteColors", JXL_ENC_FRAME_SETTING_PALETTE_COLORS, -1, 70913),
    ("LossyPalette", JXL_ENC_FRAME_SETTING_LOSSY_PALETTE, -1, 1),
    ("ColorTransform", JXL_ENC_FRAME_SETTING_COLOR_TRANSFORM, -1, 2),
    ("ModularColorSpace", JXL_ENC_FRAME_SETTING_MODULAR_COLOR_SPACE, -1, 41),
    ("ModularGroupSize", JXL_ENC_FRAME_SETTING_MODULAR_GROUP_SIZE, -1, 3),
    ("ModularPredictor", JXL_ENC_FRAME_SETTING_MODULAR_PREDICTOR, -1, 15),
    ("ModularNbPrevChannels", JXL_ENC_FRAME_SETTING_MODULAR_NB_PREV_CHANNELS, -1, 11),
    ("Buffering", JXL_ENC_FRAME_SETTING_BUFFERING, -1, 3),
    ("UseFullImageHeuristics", JXL_ENC_FRAME_SETTING_USE_FULL_IMAGE_HEURISTICS, -1, 1),
    ("DisablePerceptualHeuristics", JXL_ENC_FRAME_SETTING_DISABLE_PERCEPTUAL_HEURISTICS, -1, 1),
    ("FrameIndexBox", JXL_ENC_FRAME_INDEX_BOX, -1, 1),
];

/// The options that are settings of a frame with fractional values.
const FLOAT_SETTINGS: &[(&str, JxlEncoderFrameSettingId, f32, f32)] = &[
    ("PhotonNoise", JXL_ENC_FRAME_SETTING_PHOTON_NOISE, 0.0, 1.0e9),
    ("ChannelColorsGlobalPercent", JXL_ENC_FRAME_SETTING_CHANNEL_COLORS_GLOBAL_PERCENT, -1.0, 100.0),
    ("ChannelColorsGroupPercent", JXL_ENC_FRAME_SETTING_CHANNEL_COLORS_GROUP_PERCENT, -1.0, 100.0),
    ("ModularMaTreeLearningPercent", JXL_ENC_FRAME_SETTING_MODULAR_MA_TREE_LEARNING_PERCENT, -1.0, 100.0),
];

/// Where the library writes the file.
struct Output {
    sink: Box<dyn Sink>,
    buffer: Vec<u8>,
    error: Option<io::Error>,
}

impl Output {
    fn run(&mut self, operation: impl FnOnce(&mut Self) -> io::Result<()>) {
        if self.error.is_none() {
            let result = catch_unwind(AssertUnwindSafe(|| operation(self)));
            self.error = match result {
                Ok(result) => result.err(),
                Err(_) => Some(io::Error::other("the sink panicked")),
            };
        }
    }
}

unsafe extern "C" fn get_buffer(opaque: *mut c_void, size: *mut usize) -> *mut c_void {
    // SAFETY: the opaque pointer is the output, which outlives the encoder; `size` is valid for reads and
    // writes.
    let (output, size) = unsafe { (&mut *opaque.cast::<Output>(), &mut *size) };
    if output.error.is_some() {
        *size = 0;
        return std::ptr::null_mut();
    }
    let wanted = (*size).clamp(64 * 1024, 4 * 1024 * 1024);
    if output.buffer.len() < wanted {
        if output.buffer.try_reserve_exact(wanted - output.buffer.len()).is_err() {
            output.error = Some(io::Error::from(io::ErrorKind::OutOfMemory));
            *size = 0;
            return std::ptr::null_mut();
        }
        output.buffer.resize(wanted, 0);
    }
    *size = output.buffer.len();
    output.buffer.as_mut_ptr().cast()
}

unsafe extern "C" fn release_buffer(opaque: *mut c_void, written: usize) {
    // SAFETY: the opaque pointer is the output; the library wrote `written` bytes of the buffer it was given.
    let output = unsafe { &mut *opaque.cast::<Output>() };
    output.run(|output| {
        let written = written.min(output.buffer.len());
        output.sink.write_all(&output.buffer[..written])
    });
}

unsafe extern "C" fn seek(opaque: *mut c_void, position: u64) {
    // SAFETY: the opaque pointer is the output.
    let output = unsafe { &mut *opaque.cast::<Output>() };
    output.run(|output| output.sink.seek(SeekFrom::Start(position)).map(drop));
}

unsafe extern "C" fn set_finalized_position(_opaque: *mut c_void, _position: u64) {}

/// The pixels of a frame as the library reads them.
struct Pixels {
    data: *const u8,
    stride: usize,
    pixel: usize,
    layout: JxlPixelFormat,
}

unsafe extern "C" fn color_format(opaque: *mut c_void, format: *mut JxlPixelFormat) {
    // SAFETY: the opaque pointer is the pixels of the frame; `format` is valid for writes.
    unsafe { *format = (*opaque.cast::<Pixels>()).layout };
}

unsafe extern "C" fn color_data(
    opaque: *mut c_void,
    x: usize,
    y: usize,
    _width: usize,
    _height: usize,
    row_offset: *mut usize,
) -> *const c_void {
    // SAFETY: the opaque pointer is the pixels of the frame, of which the library asks for a rectangle that
    // lies inside; `row_offset` is valid for writes.
    unsafe {
        let pixels = &*opaque.cast::<Pixels>();
        *row_offset = pixels.stride;
        pixels.data.add(y * pixels.stride + x * pixels.pixel).cast()
    }
}

unsafe extern "C" fn extra_format(opaque: *mut c_void, _index: usize, format: *mut JxlPixelFormat) {
    // SAFETY: as in `color_format`.
    unsafe { *format = JxlPixelFormat { num_channels: 1, ..(*opaque.cast::<Pixels>()).layout } };
}

/// The one extra channel there can be is alpha, which the library takes from the color pixels it is stored
/// with; were it asked for apart, it is the last sample of each pixel.
unsafe extern "C" fn extra_data(
    opaque: *mut c_void,
    _index: usize,
    x: usize,
    y: usize,
    _width: usize,
    _height: usize,
    row_offset: *mut usize,
) -> *const c_void {
    // SAFETY: as in `color_data`.
    unsafe {
        let pixels = &*opaque.cast::<Pixels>();
        *row_offset = pixels.stride;
        // Samples a pixel apart are not what a plane of one channel is: there is nothing to hand out
        let _ = (x, y);
        std::ptr::null()
    }
}

unsafe extern "C" fn release_pixels(_opaque: *mut c_void, _buffer: *const c_void) {}

/// A frame whose rows have arrived or are arriving.
struct Frame {
    /// The pixels in the order the library reads them: red first, and without a byte that means nothing.
    pixels: PixelBuffer,
    source: PixelFormat,
    width: u32,
    rows: u32,
    options: OptionSet,
}

/// What the first frame says about the file.
struct File {
    width: u32,
    height: u32,
    /// The format of the pixels as they are kept.
    stored: PixelFormat,
    metadata: Metadata,
}

/// An encoder of one JPEG XL file.
///
/// A file with one frame is a still image; with more, an animation. The pixels of a frame are kept as they
/// arrive until the frame is complete, and the library reads them from there in pieces; a complete frame
/// waits until it is known whether another follows, because the file says which frame is its last.
pub struct JpegXlEncoder {
    encoder: *mut jxl_sys::JxlEncoder,
    /// Destroyed after the encoder, in `drop`.
    runner: Option<Runner>,
    /// On the heap: the library keeps a pointer to it.
    output: Box<Output>,
    file: Option<File>,
    /// The frame that is being written.
    current: Option<Frame>,
    /// The frame before it, complete.
    pending: Option<Frame>,
    /// The number of frames given to the library.
    written: u32,
    finished: bool,
}

// SAFETY: the pointers are to objects of the library that this encoder alone owns; the encoder is used by one
// thread at a time.
unsafe impl Send for JpegXlEncoder {}

impl Drop for JpegXlEncoder {
    fn drop(&mut self) {
        // SAFETY: the encoder was created by the library and is destroyed once, before its thread pool and
        // its output.
        unsafe { JxlEncoderDestroy(self.encoder) };
    }
}

/// Returns the format pixels of a format are kept in.
fn stored(format: PixelFormat) -> Option<PixelFormat> {
    use PixelFormat as P;
    Some(match format {
        P::Bgra32 | P::Rgba32 => P::Rgba32,
        P::Bgr24 | P::Rgb24 | P::Bgr32 => P::Rgb24,
        P::Gray8
        | P::Rgba64
        | P::Rgb48
        | P::Gray16
        | P::Rgba64Half
        | P::Rgb48Half
        | P::Gray16Half
        | P::Rgba128Float
        | P::Rgb96Float
        | P::Gray32Float => format,
        _ => return None,
    })
}

fn invalid(name: &'static str, message: &str) -> Error {
    Error::InvalidOption { name, message: message.into() }
}

/// Returns the distance the options ask for; 0 is lossless.
fn distance(options: &OptionSet) -> Result<f32> {
    if options.bool("Lossless") {
        return Ok(0.0);
    }
    let distance = options.f32_in("Distance", -1.0, 25.0)?;
    let quality = quality_to_percent(options.f32_in("ImageQuality", 0.0, 1.0)?);
    // SAFETY: a pure function of the library.
    Ok(if distance >= 0.0 { distance } else { unsafe { JxlEncoderDistanceFromQuality(quality) } })
}

impl JpegXlEncoder {
    /// Creates an encoder that writes to a sink.
    ///
    /// # Errors
    ///
    /// [`Error::OutOfMemory`] when the library cannot create its encoder.
    pub fn new(sink: Box<dyn Sink>) -> Result<Self> {
        // SAFETY: a null memory manager selects the default one.
        let encoder = unsafe { JxlEncoderCreate(std::ptr::null()) };
        if encoder.is_null() {
            return Err(Error::OutOfMemory("libjxl cannot create an encoder".into()));
        }
        let mut this = Self {
            encoder,
            // An encoder works long enough on any image for its threads to pay
            runner: Runner::new(u64::MAX),
            output: Box::new(Output { sink, buffer: Vec::new(), error: None }),
            file: None,
            current: None,
            pending: None,
            written: 0,
            finished: false,
        };
        let processor = JxlEncoderOutputProcessor {
            opaque: (&raw mut *this.output).cast(),
            get_buffer: Some(get_buffer),
            release_buffer: Some(release_buffer),
            seek: Some(seek),
            set_finalized_position: Some(set_finalized_position),
        };
        // SAFETY: the encoder is valid; the runner and the output live as long as it does, at addresses that
        // do not change.
        unsafe {
            if let Some(runner) = &this.runner {
                JxlEncoderSetParallelRunner(encoder, Some(JxlThreadParallelRunner), runner.opaque());
            }
            if JxlEncoderSetOutputProcessor(encoder, processor) != JXL_ENC_SUCCESS {
                return Err(Error::Internal("libjxl refuses the output".into()));
            }
        }
        Ok(this)
    }

    /// Makes the error of a call of the library that failed.
    fn error(&mut self, doing: &str) -> Error {
        if let Some(error) = self.output.error.take() {
            return match error.kind() {
                io::ErrorKind::OutOfMemory => Error::OutOfMemory("no memory for the output of libjxl".into()),
                _ => Error::StreamWrite(error),
            };
        }
        // SAFETY: the encoder is valid.
        match unsafe { JxlEncoderGetError(self.encoder) } {
            JXL_ENC_ERR_OOM => Error::OutOfMemory(format!("libjxl ran out of memory {doing}")),
            JXL_ENC_ERR_NOT_SUPPORTED => Error::unsupported(format!("libjxl cannot do this: {doing}")),
            code => Error::library("libjxl", format!("{doing} failed with error {code}")),
        }
    }

    fn done(&mut self, status: JxlEncoderStatus, doing: &str) -> Result<()> {
        if status == JXL_ENC_SUCCESS && self.output.error.is_none() { Ok(()) } else { Err(self.error(doing)) }
    }

    /// Writes what describes the whole file, from the first frame and what is known when it is written.
    fn begin_file(&mut self, first: &Frame, animated: bool) -> Result<()> {
        let Some(file) = &self.file else {
            return Err(Error::Internal("a file starts with a frame".into()));
        };
        let (options, stored) = (&first.options, file.stored);
        let lossless = distance(options)? == 0.0;
        let mut info = JxlBasicInfo::default();
        let mut color = JxlColorEncoding::default();
        let gray = stored.channels() == 1;
        let depth = options.i32_in("BitDepth", 0, 16)?;
        let (bits, exponent) = match stored.sample() {
            Sample::U8 if depth > 8 => return Err(invalid("BitDepth", "more bits than the pixels have")),
            Sample::U8 => (if depth > 0 { depth as u32 } else { 8 }, 0),
            Sample::U16 => (if depth > 0 { depth as u32 } else { 16 }, 0),
            _ if depth > 0 => return Err(invalid("BitDepth", "applies to whole-number samples")),
            Sample::F16 => (16, 5),
            _ => (32, 8),
        };
        let loops = options.u32(LOOP_COUNT);
        let intensity = options.f32_in("IntensityTarget", 0.0, 65504.0)?;
        let container = options.u8_max("UseContainer", 2)?;
        let level = options.i32_in("CodestreamLevel", -1, 10)?;
        if !matches!(level, -1 | 5 | 10) {
            return Err(invalid("CodestreamLevel", "5, 10 or -1"));
        }
        // Lossless and non-perceptual compression work on the colors as they are
        let original = lossless
            || options.u8_max("ColorEncoding", 1)? == 1
            || options.i32_in("DisablePerceptualHeuristics", -1, 1)? == 1;
        let compress = c_int::from(options.bool("CompressBoxes"));
        let metadata = file.metadata.clone();
        let (width, height) = (file.width, file.height);
        let encoder = self.encoder;
        // SAFETY: the encoder is valid, the structures are initialized by the library before they are filled
        // in, and every block of bytes passed is copied by the call it is passed to.
        unsafe {
            JxlEncoderInitBasicInfo(&mut info);
            (info.xsize, info.ysize) = (width, height);
            (info.bits_per_sample, info.exponent_bits_per_sample) = (bits, exponent);
            info.num_color_channels = if gray { 1 } else { 3 };
            if stored.has_alpha() {
                info.num_extra_channels = 1;
                (info.alpha_bits, info.alpha_exponent_bits) = (bits, exponent);
            }
            info.uses_original_profile = c_int::from(original);
            if intensity > 0.0 {
                info.intensity_target = intensity;
            }
            if animated {
                info.have_animation = 1;
                // A tick is a millisecond
                info.animation = JxlAnimationHeader {
                    tps_numerator: 1000,
                    tps_denominator: 1,
                    num_loops: loops,
                    have_timecodes: 0,
                };
            }
            if container == 1 {
                let status = JxlEncoderUseContainer(encoder, 1);
                self.done(status, "choosing the container")?;
            }
            if level != -1 {
                let status = JxlEncoderSetCodestreamLevel(encoder, level);
                self.done(status, "setting the codestream level")?;
            }
            let status = JxlEncoderSetBasicInfo(encoder, &info);
            self.done(status, "describing the image")?;
            let profiled = metadata.icc.as_ref().is_some_and(|icc| {
                JxlEncoderSetICCProfile(encoder, icc.as_ptr(), icc.len()) == JXL_ENC_SUCCESS
            });
            if !profiled {
                // Without a profile, or with one the library cannot read: whole numbers are sRGB, and
                // fractions are linear, as they are in Windows
                if exponent > 0 {
                    JxlColorEncodingSetToLinearSRGB(&mut color, c_int::from(gray));
                } else {
                    JxlColorEncodingSetToSRGB(&mut color, c_int::from(gray));
                }
                let status = JxlEncoderSetColorEncoding(encoder, &color);
                self.done(status, "describing the colors")?;
            }
            let boxes = [(c"Exif", &metadata.exif, true), (c"xml ", &metadata.xmp, false)];
            if container != 2 && boxes.iter().any(|(_, bytes, _)| bytes.is_some()) {
                let status = JxlEncoderUseBoxes(encoder);
                self.done(status, "starting the metadata")?;
                for (kind, bytes, is_exif) in boxes {
                    let Some(bytes) = bytes else { continue };
                    // In front of the TIFF structure goes its offset in what follows: none
                    let mut contents = if is_exif { vec![0u8; 4] } else { Vec::new() };
                    contents.extend_from_slice(bytes);
                    let status =
                        JxlEncoderAddBox(encoder, kind.as_ptr(), contents.as_ptr(), contents.len(), compress);
                    self.done(status, "storing the metadata")?;
                }
                JxlEncoderCloseBoxes(encoder);
            }
        }
        Ok(())
    }

    /// Gives a complete frame to the library, which writes it out.
    fn encode(&mut self, frame: &Frame, last: bool) -> Result<()> {
        let animated = !(last && self.written == 0);
        if self.written == 0 {
            self.begin_file(frame, animated)?;
        }
        let Some(file) = &self.file else {
            return Err(Error::Internal("a file starts with a frame".into()));
        };
        let (options, stored) = (&frame.options, file.stored);
        let Some(layout) = layout(stored) else {
            return Err(Error::UnsupportedPixelFormat);
        };
        let distance = distance(options)?;
        let alpha_distance = options.f32_in("AlphaDistance", 0.0, 25.0)?;
        let duration = options.u32(FRAME_DURATION);
        let name = options.string("FrameName");
        let name = CString::new(name).map_err(|_| invalid("FrameName", "holds a zero character"))?;
        let encoder = self.encoder;
        // SAFETY: the encoder is valid and owns the settings it creates. The pixels of the frame outlive
        // the call that reads them, and are not changed while it runs.
        unsafe {
            let settings = JxlEncoderFrameSettingsCreate(encoder, std::ptr::null());
            if settings.is_null() {
                return Err(self.error("creating the settings of a frame"));
            }
            for &(name, id, minimum, maximum) in SETTINGS {
                let value = options.i32_in(name, minimum, maximum)?;
                if options.is_set(name)
                    && JxlEncoderFrameSettingsSetOption(settings, id, i64::from(value)) != JXL_ENC_SUCCESS
                {
                    return Err(invalid(name, "libjxl refuses this value"));
                }
            }
            for &(name, id, minimum, maximum) in FLOAT_SETTINGS {
                let value = options.f32_in(name, minimum, maximum)?;
                if options.is_set(name)
                    && JxlEncoderFrameSettingsSetFloatOption(settings, id, value) != JXL_ENC_SUCCESS
                {
                    return Err(invalid(name, "libjxl refuses this value"));
                }
            }
            if distance == 0.0 {
                let status = JxlEncoderSetFrameLossless(settings, 1);
                self.done(status, "choosing lossless compression")?;
            } else {
                let status = JxlEncoderSetFrameDistance(settings, distance);
                self.done(status, "setting the distance")?;
                if stored.has_alpha() {
                    let status = JxlEncoderSetExtraChannelDistance(settings, 0, alpha_distance);
                    self.done(status, "setting the distance of alpha")?;
                }
            }
            if animated {
                let mut header = JxlFrameHeader::default();
                JxlEncoderInitFrameHeader(&mut header);
                header.duration = duration;
                let status = JxlEncoderSetFrameHeader(settings, &header);
                self.done(status, "setting the duration of a frame")?;
            }
            if !name.is_empty() {
                let status = JxlEncoderSetFrameName(settings, name.as_ptr());
                self.done(status, "naming a frame")?;
            }
            let pixels = Pixels {
                data: frame.pixels.as_bytes().as_ptr(),
                stride: frame.pixels.stride(),
                pixel: stored.bytes_per_pixel(),
                layout,
            };
            let source = JxlChunkedFrameInputSource {
                opaque: (&raw const pixels).cast_mut().cast(),
                get_color_channels_pixel_format: Some(color_format),
                get_color_channel_data_at: Some(color_data),
                get_extra_channel_pixel_format: Some(extra_format),
                get_extra_channel_data_at: Some(extra_data),
                release_buffer: Some(release_pixels),
            };
            let status = JxlEncoderAddChunkedFrame(settings, c_int::from(last), source);
            self.done(status, "compressing a frame")?;
            if last {
                JxlEncoderCloseInput(encoder);
            }
            let status = JxlEncoderFlushInput(encoder);
            self.done(status, "writing a frame")?;
        }
        self.written += 1;
        Ok(())
    }
}

impl Encoder for JpegXlEncoder {
    fn begin_frame(&mut self, params: &FrameParams, options: &OptionSet) -> Result<()> {
        if self.finished || self.current.is_some() {
            return Err(Error::WrongState("a frame is started when the one before it is complete"));
        }
        let (width, height) = (params.width, params.height);
        if width == 0 || height == 0 || width > 1 << 30 || height > 1 << 30 {
            return Err(Error::TooLarge(format!(
                "{width} x {height} pixels; JPEG XL holds 1 to 2^30 pixels a side"
            )));
        }
        let Some(stored) = stored(params.format) else {
            return Err(Error::UnsupportedPixelFormat);
        };
        // What is wrong with the options is said before any pixel arrives
        distance(options)?;
        match &self.file {
            None => self.file = Some(File { width, height, stored, metadata: params.metadata.clone() }),
            Some(file) if (file.width, file.height) != (width, height) => {
                return Err(Error::invalid_argument(format!(
                    "the frames of a JPEG XL animation have one size: {} x {}, not {width} x {height}",
                    file.width, file.height
                )));
            }
            Some(file) if file.stored != stored => {
                return Err(Error::unsupported("the frames of a JPEG XL animation have one pixel format"));
            }
            Some(_) => {}
        }
        let pixels = PixelBuffer::new(width, height, stored)?;
        if let Some(pending) = self.pending.take() {
            self.encode(&pending, false)?;
        }
        self.current =
            Some(Frame { pixels, source: params.format, width, rows: 0, options: options.clone() });
        Ok(())
    }

    fn write_rows(&mut self, data: &[u8], stride: usize, rows: u32) -> Result<()> {
        let Some(frame) = &mut self.current else {
            return Err(Error::WrongState("rows are written into a frame"));
        };
        let row_bytes = frame.source.row_bytes(frame.width);
        if rows > frame.pixels.height() - frame.rows {
            return Err(Error::invalid_argument("more rows than the frame has"));
        }
        if rows > 0 && (stride < row_bytes || data.len() < stride * (rows as usize - 1) + row_bytes) {
            return Err(Error::invalid_argument("the rows are shorter than the frame is wide"));
        }
        let target_stride = frame.pixels.stride();
        let first = frame.rows as usize * target_stride;
        let targets = frame.pixels.as_bytes_mut()[first..].chunks_mut(target_stride);
        for (source, target) in data.chunks(stride).take(rows as usize).zip(targets) {
            let source = &source[..row_bytes];
            match frame.source {
                PixelFormat::Bgr32 => drop_4_to_3(source, target, true),
                PixelFormat::Bgra32 | PixelFormat::Bgr24 => {
                    target.copy_from_slice(source);
                    swap_red_blue_8(target, frame.source.bytes_per_pixel());
                }
                _ => target.copy_from_slice(source),
            }
        }
        frame.rows += rows;
        Ok(())
    }

    fn end_frame(&mut self) -> Result<()> {
        let Some(frame) = self.current.take() else {
            return Err(Error::WrongState("there is no frame to end"));
        };
        if frame.rows != frame.pixels.height() {
            return Err(Error::WrongState("the frame ended before its last row"));
        }
        self.pending = Some(frame);
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if self.finished || self.current.is_some() {
            return Err(Error::WrongState("the file is finished once, after its last frame"));
        }
        let Some(last) = self.pending.take() else {
            return Err(Error::WrongState("a file has at least one frame"));
        };
        self.finished = true;
        self.encode(&last, true)?;
        self.output.sink.flush().map_err(Error::StreamWrite)
    }
}
