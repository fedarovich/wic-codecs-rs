//! The WebP encoder.

use std::ffi::{CStr, c_int, c_void};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};

use webp_sys::*;
use wic_codecs_core::convert::{expand_3_to_4, quality_to_percent, swap_red_blue_8};
use wic_codecs_core::formats::options::{FRAME_DURATION, LOOP_COUNT};
use wic_codecs_core::{
    Encoder, Error, FrameParams, Metadata, OptionSet, PixelFormat, Result, Settings, Sink, checked_image_size,
};

/// The largest width and height of a WebP image.
const MAX_DIMENSION: u32 = 16383;

fn library(message: impl Into<String>) -> Error {
    Error::library("libwebp", message)
}

/// A picture of the library with its pixels: `width` x `height` values of 0xAARRGGBB.
struct Picture(Box<WebPPicture>);

impl Picture {
    fn new(width: u32, height: u32) -> Result<Self> {
        let mut picture = Box::new(WebPPicture::default());
        // SAFETY: the structure is valid for the library to initialize, and is freed when dropped.
        unsafe {
            if WebPPictureInitInternal(&mut *picture, WEBP_ENCODER_ABI_VERSION as c_int) == 0 {
                return Err(Error::Internal("libwebp has another version than its declarations".into()));
            }
            picture.use_argb = 1;
            picture.width = width as c_int;
            picture.height = height as c_int;
            let mut picture = Self(picture);
            if WebPPictureAlloc(&mut *picture.0) == 0 {
                return Err(Error::OutOfMemory(format!("libwebp: no memory for {width} x {height} pixels")));
            }
            Ok(picture)
        }
    }

    /// Returns the bytes of a row: blue, green, red, alpha for each pixel.
    fn row(&mut self, row: u32) -> &mut [u8] {
        let stride = self.0.argb_stride as usize * 4;
        // SAFETY: the library allocated `height` rows of `argb_stride` values of 4 bytes; rows asked for are
        // below the height.
        unsafe {
            std::slice::from_raw_parts_mut(
                self.0.argb.cast::<u8>().add(row as usize * stride),
                self.0.width as usize * 4,
            )
        }
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: the picture was initialized by the library; freeing it twice or unallocated is allowed.
        unsafe { WebPPictureFree(&mut *self.0) };
    }
}

/// A block of memory the library allocated.
struct Data(WebPData);

impl Data {
    fn bytes(&self) -> &[u8] {
        if self.0.bytes.is_null() {
            return &[];
        }
        // SAFETY: the library filled the structure with a block it allocated.
        unsafe { std::slice::from_raw_parts(self.0.bytes, self.0.size) }
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        // SAFETY: the block comes from the allocator of the library, and null is allowed.
        unsafe { WebPFree(self.0.bytes.cast_mut().cast()) };
    }
}

fn view(bytes: &[u8]) -> WebPData {
    WebPData { bytes: bytes.as_ptr(), size: bytes.len() }
}

/// A frame whose rows have arrived or are arriving.
struct Frame {
    picture: Picture,
    config: WebPConfig,
    format: PixelFormat,
    duration: u32,
    rows: u32,
}

/// What the first frame says about the file.
struct File {
    width: u32,
    height: u32,
    metadata: Metadata,
    options: WebPAnimEncoderOptions,
}

struct Animation {
    encoder: *mut WebPAnimEncoder,
    /// The time the next frame starts at, in milliseconds.
    timestamp: i32,
}

impl Animation {
    fn add(&mut self, frame: &mut Frame) -> Result<()> {
        // SAFETY: the encoder and the picture are valid; the library copies what it needs of both.
        let added =
            unsafe { WebPAnimEncoderAdd(self.encoder, &mut *frame.picture.0, self.timestamp, &frame.config) };
        if added == 0 {
            return Err(self.error(frame.picture.0.error_code));
        }
        self.timestamp = self.timestamp.saturating_add(i32::try_from(frame.duration).unwrap_or(i32::MAX));
        Ok(())
    }

    fn error(&self, code: WebPEncodingError) -> Error {
        // SAFETY: the encoder is valid and returns a string that it owns.
        let message =
            unsafe { CStr::from_ptr(WebPAnimEncoderGetError(self.encoder)) }.to_string_lossy().into_owned();
        match code {
            VP8_ENC_ERROR_OUT_OF_MEMORY | VP8_ENC_ERROR_BITSTREAM_OUT_OF_MEMORY => {
                Error::OutOfMemory(message)
            }
            _ => library(message),
        }
    }
}

impl Drop for Animation {
    fn drop(&mut self) {
        // SAFETY: the encoder was created by the library and is deleted once.
        unsafe { WebPAnimEncoderDelete(self.encoder) };
    }
}

/// An encoder of one WebP file.
///
/// A file with one frame is a still image; with more, an animation. The library compresses whole pictures, so
/// the pixels of a frame are kept, as 32 bits a pixel, until the frame is complete, and the first frame until
/// it is known whether another follows.
pub struct WebpEncoder {
    sink: Box<dyn Sink>,
    file: Option<File>,
    /// The frame that is being written.
    current: Option<Frame>,
    /// The first frame, complete, while it may still be the only one.
    first: Option<Frame>,
    animation: Option<Animation>,
    finished: bool,
}

// SAFETY: the pointers are to objects of the library that this encoder alone owns; the encoder is used by one
// thread at a time.
unsafe impl Send for WebpEncoder {}

/// What the writer of a still image writes to, and the error that stopped it.
struct Output<'a> {
    sink: &'a mut dyn Sink,
    error: Option<io::Error>,
}

unsafe extern "C" fn write(data: *const u8, size: usize, picture: *const WebPPicture) -> c_int {
    // SAFETY: the library passes the picture it was given, whose custom pointer is the output, and a block
    // of `size` bytes.
    let (output, bytes) =
        unsafe { (&mut *(*picture).custom_ptr.cast::<Output>(), std::slice::from_raw_parts(data, size)) };
    match catch_unwind(AssertUnwindSafe(|| output.sink.write_all(bytes))) {
        Ok(Ok(())) => 1,
        Ok(Err(error)) => {
            output.error = Some(error);
            0
        }
        Err(_) => {
            output.error = Some(io::Error::other("the sink panicked"));
            0
        }
    }
}

fn encoding_error(code: WebPEncodingError, output: Option<io::Error>) -> Error {
    match (code, output) {
        (_, Some(error)) => Error::StreamWrite(error),
        (VP8_ENC_ERROR_OUT_OF_MEMORY | VP8_ENC_ERROR_BITSTREAM_OUT_OF_MEMORY, _) => {
            Error::OutOfMemory("libwebp ran out of memory".into())
        }
        (VP8_ENC_ERROR_BAD_DIMENSION, _) => {
            Error::TooLarge("libwebp: the picture has a size WebP does not hold".into())
        }
        (VP8_ENC_ERROR_INVALID_CONFIGURATION, _) => library("the options do not go together"),
        (VP8_ENC_ERROR_PARTITION0_OVERFLOW, _) => {
            library("the first partition is larger than 512 KB; raise PartitionLimit")
        }
        (VP8_ENC_ERROR_PARTITION_OVERFLOW, _) => library("a partition is larger than 16 MB"),
        (VP8_ENC_ERROR_FILE_TOO_BIG, _) => {
            Error::TooLarge("libwebp: the file would be larger than 4 GB".into())
        }
        (code, _) => library(format!("encoding failed with error {code}")),
    }
}

/// Makes the configuration of the library from the options of a frame.
fn config(options: &OptionSet) -> Result<WebPConfig> {
    let preset = WebPPreset::from(options.u8_max("Preset", 5)?);
    let quality = quality_to_percent(options.f32_in("ImageQuality", 0.0, 1.0)?);
    let mut config = WebPConfig::default();
    // SAFETY: the structure is valid for the library to initialize.
    if unsafe { WebPConfigInitInternal(&mut config, preset, quality, WEBP_ENCODER_ABI_VERSION as c_int) } == 0
    {
        return Err(Error::Internal("libwebp has another version than its declarations".into()));
    }
    let level = options.i32_in("LosslessLevel", -1, 9)?;
    if level >= 0 {
        // SAFETY: the configuration is initialized and the level is in range.
        unsafe { WebPConfigLosslessPreset(&mut config, level) };
        if options.is_set("ImageQuality") {
            config.quality = quality;
        }
    }
    let near_lossless = options.i32_in("NearLossless", 0, 100)?;
    if options.bool("Lossless") || near_lossless < 100 {
        config.lossless = 1;
    }
    config.near_lossless = near_lossless;
    // A preset chooses some of the values below: only what was asked for replaces its choice
    let int = |name: &'static str, min: i32, max: i32, field: &mut c_int| -> Result<()> {
        let value = options.i32_in(name, min, max)?;
        if options.is_set(name) {
            *field = value;
        }
        Ok(())
    };
    int("Method", 0, 6, &mut config.method)?;
    int("TargetSize", 0, i32::MAX, &mut config.target_size)?;
    int("Segments", 1, 4, &mut config.segments)?;
    int("SnsStrength", 0, 100, &mut config.sns_strength)?;
    int("FilterStrength", 0, 100, &mut config.filter_strength)?;
    int("FilterSharpness", 0, 7, &mut config.filter_sharpness)?;
    int("FilterType", 0, 1, &mut config.filter_type)?;
    int("AlphaCompression", 0, 1, &mut config.alpha_compression)?;
    int("AlphaFiltering", 0, 2, &mut config.alpha_filtering)?;
    int("AlphaQuality", 0, 100, &mut config.alpha_quality)?;
    int("Pass", 1, 10, &mut config.pass)?;
    int("Preprocessing", 0, 7, &mut config.preprocessing)?;
    int("Partitions", 0, 3, &mut config.partitions)?;
    int("PartitionLimit", 0, 100, &mut config.partition_limit)?;
    int("QMin", 0, 100, &mut config.qmin)?;
    int("QMax", 0, 100, &mut config.qmax)?;
    if (config.target_size > 0 || options.f32("TargetPsnr") > 0.0) && !options.is_set("Pass") {
        // One pass does not come near a target; this is the number the tools of the library start from
        config.pass = 6;
    }
    if options.is_set("ImageHint") {
        config.image_hint = WebPImageHint::from(options.u8_max("ImageHint", 3)?);
    }
    if options.is_set("TargetPsnr") {
        config.target_PSNR = options.f32_in("TargetPsnr", 0.0, 99.0)?;
    }
    let flag = |name: &str, field: &mut c_int| {
        if options.is_set(name) {
            *field = c_int::from(options.bool(name));
        }
    };
    flag("AutoFilter", &mut config.autofilter);
    flag("EmulateJpegSize", &mut config.emulate_jpeg_size);
    flag("LowMemory", &mut config.low_memory);
    flag("Exact", &mut config.exact);
    flag("UseSharpYuv", &mut config.use_sharp_yuv);
    config.thread_level = c_int::from(options.bool("MultiThreaded") && Settings::get().threads > 1);
    if config.qmin > config.qmax {
        return Err(Error::InvalidOption { name: "QMin", message: "larger than QMax".into() });
    }
    // SAFETY: the configuration is initialized.
    if unsafe { WebPValidateConfig(&config) } == 0 {
        return Err(Error::InvalidOption {
            name: "Preset",
            message: "libwebp refuses this set of options".into(),
        });
    }
    Ok(config)
}

/// Makes the animation settings of the library from the options of the first frame.
fn animation_options(options: &OptionSet) -> Result<WebPAnimEncoderOptions> {
    let mut animation = WebPAnimEncoderOptions::default();
    // SAFETY: the structure is valid for the library to initialize.
    if unsafe { WebPAnimEncoderOptionsInitInternal(&mut animation, WEBP_MUX_ABI_VERSION as c_int) } == 0 {
        return Err(Error::Internal("libwebp has another version than its declarations".into()));
    }
    animation.anim_params.loop_count = i32::try_from(options.u32(LOOP_COUNT))
        .ok()
        .filter(|count| *count <= 0xFFFF)
        .ok_or_else(|| Error::InvalidOption { name: LOOP_COUNT, message: "more than 65535".into() })?;
    animation.anim_params.bgcolor = options.u32("AnimBackgroundColor");
    animation.minimize_size = c_int::from(options.bool("AnimMinimizeSize"));
    animation.allow_mixed = c_int::from(options.bool("AnimAllowMixed"));
    let (minimum, maximum) =
        (options.i32_in("AnimKeyframeMin", -1, i32::MAX)?, options.i32_in("AnimKeyframeMax", -1, i32::MAX)?);
    if maximum >= 0 {
        animation.kmax = maximum;
        // The library wants the smallest distance above half the largest and below it
        animation.kmin = if maximum > 1 { maximum / 2 + 1 } else { maximum };
    }
    if minimum >= 0 {
        animation.kmin = minimum;
    }
    Ok(animation)
}

impl WebpEncoder {
    /// Creates an encoder that writes to a sink.
    #[must_use]
    pub fn new(sink: Box<dyn Sink>) -> Self {
        Self { sink, file: None, current: None, first: None, animation: None, finished: false }
    }

    /// Turns the file into an animation and adds the first frame to it.
    fn start_animation(&mut self) -> Result<()> {
        let (Some(file), Some(mut first)) = (&self.file, self.first.take()) else {
            return Err(Error::Internal("an animation starts with a complete first frame".into()));
        };
        // SAFETY: the options are initialized, and the size is that of a picture the library accepted.
        let encoder = unsafe {
            WebPAnimEncoderNewInternal(
                file.width as c_int,
                file.height as c_int,
                &file.options,
                WEBP_MUX_ABI_VERSION as c_int,
            )
        };
        if encoder.is_null() {
            return Err(Error::InvalidOption {
                name: "AnimKeyframeMin",
                message: "libwebp refuses these animation options".into(),
            });
        }
        let animation = self.animation.insert(Animation { encoder, timestamp: 0 });
        animation.add(&mut first)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.sink.write_all(bytes).map_err(Error::StreamWrite)
    }

    fn finish_animation(&mut self, animation: &mut Animation, metadata: &Metadata) -> Result<()> {
        // SAFETY: the encoder is valid; a null frame ends the animation at the time given. The chunks are
        // copied. The block the file is assembled into is freed when dropped.
        let file = unsafe {
            if WebPAnimEncoderAdd(
                animation.encoder,
                std::ptr::null_mut(),
                animation.timestamp,
                std::ptr::null(),
            ) == 0
            {
                return Err(animation.error(VP8_ENC_OK));
            }
            for (fourcc, chunk) in
                [(c"ICCP", &metadata.icc), (c"EXIF", &metadata.exif), (c"XMP ", &metadata.xmp)]
            {
                if let Some(chunk) = chunk {
                    let error = WebPAnimEncoderSetChunk(animation.encoder, fourcc.as_ptr(), &view(chunk), 1);
                    if error != WEBP_MUX_OK {
                        return Err(library(format!(
                            "storing the {fourcc:?} chunk failed with error {error}"
                        )));
                    }
                }
            }
            let mut file = Data(WebPData::default());
            if WebPAnimEncoderAssemble(animation.encoder, &mut file.0) == 0 {
                return Err(animation.error(VP8_ENC_OK));
            }
            file
        };
        self.write(file.bytes())
    }

    fn finish_still(&mut self, frame: &mut Frame, metadata: &Metadata) -> Result<()> {
        if metadata.is_empty() {
            // Nothing but the image: it goes to the sink as the library produces it
            let mut output = Output { sink: &mut *self.sink, error: None };
            frame.picture.0.writer = Some(write);
            frame.picture.0.custom_ptr = (&raw mut output).cast::<c_void>();
            // SAFETY: the configuration was validated, the picture holds every row, and the output outlives
            // the call.
            let encoded = unsafe { WebPEncode(&frame.config, &mut *frame.picture.0) };
            frame.picture.0.custom_ptr = std::ptr::null_mut();
            return if encoded == 0 {
                Err(encoding_error(frame.picture.0.error_code, output.error))
            } else {
                Ok(())
            };
        }
        // Metadata goes into chunks around the image, which the library lays out once it has all of them
        let mut writer = WebPMemoryWriter::default();
        // SAFETY: the writer is initialized by the library, lives until the image is in the file, and is
        // cleared on every path; the mux refers to blocks that outlive it and is deleted on every path.
        unsafe {
            WebPMemoryWriterInit(&mut writer);
            frame.picture.0.writer = Some(WebPMemoryWrite);
            frame.picture.0.custom_ptr = (&raw mut writer).cast::<c_void>();
            let encoded = WebPEncode(&frame.config, &mut *frame.picture.0);
            frame.picture.0.custom_ptr = std::ptr::null_mut();
            let result = if encoded == 0 {
                Err(encoding_error(frame.picture.0.error_code, None))
            } else {
                let mux = WebPNewInternal(WEBP_MUX_ABI_VERSION as c_int);
                let image = WebPData { bytes: writer.mem, size: writer.size };
                let mut file = Data(WebPData::default());
                let mut error =
                    if mux.is_null() { WEBP_MUX_MEMORY_ERROR } else { WebPMuxSetImage(mux, &image, 0) };
                for (fourcc, chunk) in
                    [(c"ICCP", &metadata.icc), (c"EXIF", &metadata.exif), (c"XMP ", &metadata.xmp)]
                {
                    if let (WEBP_MUX_OK, Some(chunk)) = (error, chunk) {
                        error = WebPMuxSetChunk(mux, fourcc.as_ptr(), &view(chunk), 0);
                    }
                }
                if error == WEBP_MUX_OK {
                    error = WebPMuxAssemble(mux, &mut file.0);
                }
                WebPMuxDelete(mux);
                match error {
                    WEBP_MUX_OK => Ok(file),
                    WEBP_MUX_MEMORY_ERROR => Err(Error::OutOfMemory("libwebp ran out of memory".into())),
                    error => Err(library(format!("putting the file together failed with error {error}"))),
                }
            };
            WebPMemoryWriterClear(&mut writer);
            self.write(result?.bytes())
        }
    }
}

impl Encoder for WebpEncoder {
    fn begin_frame(&mut self, params: &FrameParams, options: &OptionSet) -> Result<()> {
        if self.finished || self.current.is_some() {
            return Err(Error::WrongState("a frame is started when the one before it is complete"));
        }
        let (width, height) = (params.width, params.height);
        if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(Error::TooLarge(format!(
                "{width} x {height} pixels; WebP holds 1 to {MAX_DIMENSION} pixels a side"
            )));
        }
        if !matches!(
            params.format,
            PixelFormat::Bgra32
                | PixelFormat::Bgr32
                | PixelFormat::Rgba32
                | PixelFormat::Bgr24
                | PixelFormat::Rgb24
        ) {
            return Err(Error::UnsupportedPixelFormat);
        }
        let config = config(options)?;
        match &self.file {
            None => {
                self.file = Some(File {
                    width,
                    height,
                    metadata: params.metadata.clone(),
                    options: animation_options(options)?,
                });
            }
            Some(file) if (file.width, file.height) != (width, height) => {
                return Err(Error::invalid_argument(format!(
                    "the frames of a WebP animation have one size: {} x {}, not {width} x {height}",
                    file.width, file.height
                )));
            }
            Some(_) => {}
        }
        checked_image_size(width, height, PixelFormat::Bgra32)?;
        let picture = Picture::new(width, height)?;
        if self.first.is_some() {
            self.start_animation()?;
        }
        self.current = Some(Frame {
            picture,
            config,
            format: params.format,
            duration: options.u32(FRAME_DURATION),
            rows: 0,
        });
        Ok(())
    }

    fn write_rows(&mut self, data: &[u8], stride: usize, rows: u32) -> Result<()> {
        let Some(frame) = &mut self.current else {
            return Err(Error::WrongState("rows are written into a frame"));
        };
        let height = frame.picture.0.height as u32;
        let row_bytes = frame.format.row_bytes(frame.picture.0.width as u32);
        if rows > height - frame.rows {
            return Err(Error::invalid_argument("more rows than the frame has"));
        }
        if rows > 0 && (stride < row_bytes || data.len() < stride * (rows as usize - 1) + row_bytes) {
            return Err(Error::invalid_argument("the rows are shorter than the frame is wide"));
        }
        for (index, source) in data.chunks(stride).take(rows as usize).enumerate() {
            let source = &source[..row_bytes];
            let target = frame.picture.row(frame.rows + index as u32);
            match frame.format {
                PixelFormat::Bgra32 => target.copy_from_slice(source),
                PixelFormat::Bgr32 => {
                    target.copy_from_slice(source);
                    target.chunks_exact_mut(4).for_each(|pixel| pixel[3] = 0xFF);
                }
                PixelFormat::Rgba32 => {
                    target.copy_from_slice(source);
                    swap_red_blue_8(target, 4);
                }
                PixelFormat::Bgr24 => expand_3_to_4(source, target, false),
                _ => expand_3_to_4(source, target, true),
            }
        }
        frame.rows += rows;
        Ok(())
    }

    fn end_frame(&mut self) -> Result<()> {
        let Some(mut frame) = self.current.take() else {
            return Err(Error::WrongState("there is no frame to end"));
        };
        if frame.rows != frame.picture.0.height as u32 {
            return Err(Error::WrongState("the frame ended before its last row"));
        }
        match &mut self.animation {
            Some(animation) => animation.add(&mut frame),
            None => {
                self.first = Some(frame);
                Ok(())
            }
        }
    }

    fn finish(&mut self) -> Result<()> {
        if self.finished || self.current.is_some() {
            return Err(Error::WrongState("the file is finished once, after its last frame"));
        }
        let Some(file) = self.file.take() else {
            return Err(Error::WrongState("a file has at least one frame"));
        };
        self.finished = true;
        if let Some(mut animation) = self.animation.take() {
            self.finish_animation(&mut animation, &file.metadata)?;
        } else if let Some(mut frame) = self.first.take() {
            self.finish_still(&mut frame, &file.metadata)?;
        } else {
            return Err(Error::WrongState("a file has at least one frame"));
        }
        self.sink.flush().map_err(Error::StreamWrite)
    }
}
