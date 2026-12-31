//! The JPEG encoder.

use std::io::{self, Write};

use jpeg_sys::*;
use wic_codecs_core::convert::quality_to_percent;
use wic_codecs_core::{
    ColorModel, Encoder, Error, FrameParams, OptionSet, PixelFormat, Result, Sample, Sink,
};

use crate::error::{call, error_manager, fail};

/// The size of the buffer the library writes the file through.
const BUFFER_SIZE: usize = 64 * 1024;

/// The largest width and height the library takes (`JPEG_MAX_DIMENSION`).
const MAX_DIMENSION: u32 = 65500;

/// The most bytes of payload a segment holds.
const MAX_SEGMENT: usize = 65533;

const EXIF_PREFIX: &[u8] = b"Exif\0\0";
const XMP_PREFIX: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

/// `JCS_YCbCr` under a name the compiler takes in a pattern.
const JCS_YCBCR: J_COLOR_SPACE = jpeg_sys::JCS_YCbCr;

/// The destination manager of libjpeg over a [`Sink`]. The library sees the first field.
#[repr(C)]
struct DestinationManager {
    base: jpeg_destination_mgr,
    sink: Box<dyn Sink>,
    buffer: Box<[u8]>,
    /// The error of the stream that stopped the library.
    error: Option<io::Error>,
}

impl DestinationManager {
    fn reset(&mut self) {
        self.base.next_output_byte = self.buffer.as_mut_ptr();
        self.base.free_in_buffer = self.buffer.len();
    }

    fn write(&mut self, count: usize) {
        if let Err(error) = self.sink.write_all(&self.buffer[..count]) {
            self.error = Some(error);
            fail("the stream could not be written");
        }
        self.reset();
    }
}

unsafe extern "C-unwind" fn init_destination(cinfo: j_compress_ptr) {
    // SAFETY: `dest` is the DestinationManager the encoder installed; the library calls this on the encoder's
    // thread while the encoder is borrowed mutably, so nothing else touches the manager.
    unsafe { &mut *(*cinfo).dest.cast::<DestinationManager>() }.reset();
}

unsafe extern "C-unwind" fn empty_output_buffer(cinfo: j_compress_ptr) -> boolean {
    // SAFETY: as in init_destination.
    let manager = unsafe { &mut *(*cinfo).dest.cast::<DestinationManager>() };
    // The library asks for the whole buffer to be written, whatever the counters say
    manager.write(manager.buffer.len());
    1
}

unsafe extern "C-unwind" fn term_destination(cinfo: j_compress_ptr) {
    // SAFETY: as in init_destination.
    let manager = unsafe { &mut *(*cinfo).dest.cast::<DestinationManager>() };
    manager.write(manager.buffer.len() - manager.base.free_in_buffer);
    if let Err(error) = manager.sink.flush() {
        manager.error = Some(error);
        fail("the stream could not be written");
    }
}

/// The compression object of the library, destroyed when dropped.
struct Handle(Box<jpeg_compress_struct>);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the object was created by jpeg_CreateCompress, or is zeroed, which destroy tolerates.
        let _ = call(|| unsafe { jpeg_destroy_compress(&mut *self.0) });
    }
}

/// The sample type of the scanline functions that write a file.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Api {
    Bits8,
    Bits12,
    Bits16,
}

/// The frame being written.
struct Frame {
    api: Api,
    /// The number of bits of a sample of the pixels.
    depth: u32,
    /// The number of bits of a sample of the file.
    precision: u32,
    /// Whether the samples are inverted on their way in, as Adobe applications store CMYK.
    inverted: bool,
    samples: usize,
    row_bytes: usize,
}

/// An encoder of one JPEG file.
pub struct JpegEncoder {
    // Declared first, and so dropped first: destroying it may still call into the managers below
    cinfo: Handle,
    _errors: Box<jpeg_error_mgr>,
    manager: Box<DestinationManager>,
    frame: Option<Frame>,
    written: bool,
    row8: Vec<u8>,
    row16: Vec<u16>,
}

// SAFETY: the raw pointers inside point into the boxes the encoder owns or into memory the library owns for
// this object; nothing is shared with another object, and the encoder is used by one thread at a time.
unsafe impl Send for JpegEncoder {}

impl JpegEncoder {
    /// Creates an encoder that writes to a sink.
    ///
    /// # Errors
    ///
    /// The error of the library when it cannot create its compressor.
    pub fn new(sink: Box<dyn Sink>) -> Result<Self> {
        let mut errors = error_manager();
        let mut manager = Box::new(DestinationManager {
            base: jpeg_destination_mgr {
                next_output_byte: core::ptr::null_mut(),
                free_in_buffer: 0,
                init_destination: Some(init_destination),
                empty_output_buffer: Some(empty_output_buffer),
                term_destination: Some(term_destination),
            },
            sink,
            buffer: vec![0; BUFFER_SIZE].into_boxed_slice(),
            error: None,
        });
        let mut cinfo = Handle(Box::default());
        cinfo.0.err = &mut *errors;
        // SAFETY: the object is zeroed with a valid error manager; the size and version are those of the
        // declarations this crate was built with.
        call(|| unsafe {
            jpeg_CreateCompress(&mut *cinfo.0, JPEG_LIB_VERSION as i32, size_of::<jpeg_compress_struct>());
        })
        .map_err(|message| Error::library("libjpeg-turbo", message))?;
        cinfo.0.dest = &mut manager.base;
        Ok(Self {
            cinfo,
            _errors: errors,
            manager,
            frame: None,
            written: false,
            row8: Vec::new(),
            row16: Vec::new(),
        })
    }

    /// Runs calls into the library and turns its fatal error into an error of the encoder.
    fn library<T>(&mut self, body: impl FnOnce(&mut jpeg_compress_struct) -> T) -> Result<T> {
        let cinfo = &mut *self.cinfo.0;
        match call(|| body(cinfo)) {
            Ok(value) => Ok(value),
            Err(message) => {
                self.frame = None;
                // SAFETY: aborting is what the library asks for after an error.
                let _ = call(|| unsafe { jpeg_abort_compress(&mut *self.cinfo.0) });
                Err(match self.manager.error.take() {
                    Some(error) => Error::StreamWrite(error),
                    None => Error::library("libjpeg-turbo", message),
                })
            }
        }
    }
}

/// What the options and the pixel format make of a frame.
struct Plan {
    input_space: J_COLOR_SPACE,
    components: i32,
    precision: u32,
    lossless: bool,
}

fn plan(format: PixelFormat, options: &OptionSet) -> Result<Plan> {
    let (input_space, components) = match format {
        PixelFormat::Gray8 | PixelFormat::Gray16 => (JCS_GRAYSCALE, 1),
        PixelFormat::Bgr24 => (JCS_EXT_BGR, 3),
        PixelFormat::Rgb24 | PixelFormat::Rgb48 => (JCS_EXT_RGB, 3),
        PixelFormat::Bgr32 => (JCS_EXT_BGRX, 4),
        PixelFormat::Bgra32 => (JCS_EXT_BGRA, 4),
        PixelFormat::Rgba32 => (JCS_EXT_RGBA, 4),
        PixelFormat::Cmyk32 | PixelFormat::Cmyk64 => (JCS_CMYK, 4),
        _ => return Err(Error::UnsupportedPixelFormat),
    };
    let lossless = options.bool("Lossless");
    let depth = if format.sample() == Sample::U16 { 16 } else { 8 };
    let precision = match options.i32_in("BitDepth", 0, 16)? {
        0 if depth == 8 => 8,
        0 if lossless => 16,
        0 => 12,
        bits @ 2..=16 if lossless => bits as u32,
        bits @ (8 | 12) => bits as u32,
        bits => {
            return Err(Error::InvalidOption {
                name: "BitDepth",
                message: format!("{bits} bits: lossy JPEG has 8 or 12, lossless JPEG 2 to 16"),
            });
        }
    };
    Ok(Plan { input_space, components, precision, lossless })
}

impl Encoder for JpegEncoder {
    fn begin_frame(&mut self, params: &FrameParams, options: &OptionSet) -> Result<()> {
        if self.written || self.frame.is_some() {
            return Err(Error::unsupported("a JPEG file holds one frame"));
        }
        if params.width > MAX_DIMENSION || params.height > MAX_DIMENSION {
            return Err(Error::TooLarge(format!(
                "{}x{}: JPEG holds at most {MAX_DIMENSION} pixels a side",
                params.width, params.height
            )));
        }
        let plan = plan(params.format, options)?;
        let quality = quality_to_percent(options.f32_in("ImageQuality", 0.0, 1.0)?).round() as i32;
        let subsampling = options.u8_max("JpegYCrCbSubsampling", 5)?;
        let dct = options.u8_max("DctMethod", 2)?;
        let smoothing = options.i32_in("SmoothingFactor", 0, 100)?;
        let restart_interval = options.i32_in("RestartInterval", 0, 65535)?;
        let restart_rows = options.i32_in("RestartInRows", 0, i32::MAX)?;
        let predictor = options.i32_in("LosslessPredictor", 1, 7)?;
        let transform = options.i32_in("LosslessPointTransform", 0, plan.precision as i32 - 1)?;
        let keep_space = options.u8_max("ColorSpace", 1)? == 1;
        let (progressive, arithmetic) = (options.bool("Progressive"), options.bool("ArithmeticCoding"));
        if plan.lossless && (progressive || arithmetic) {
            return Err(Error::InvalidOption {
                name: "Lossless",
                message: "lossless JPEG is neither progressive nor arithmetic-coded".into(),
            });
        }
        let optimize = options.bool("OptimizeCoding");
        let baseline = options.bool("ForceBaseline") && plan.precision == 8;
        let (suppress_app0, adobe) = (options.bool("SuppressApp0"), options.bool("WriteAdobeMarker"));
        let cmyk = params.format.color() == ColorModel::Cmyk;
        let density = |dpi: f64| dpi.round().clamp(1.0, 65535.0) as u16;
        let (width, height, dpi) = (params.width, params.height, params.dpi);
        let metadata = &params.metadata;

        self.library(|cinfo| {
            cinfo.image_width = width;
            cinfo.image_height = height;
            cinfo.input_components = plan.components;
            cinfo.in_color_space = plan.input_space;
            // The precision is set before the defaults, which depend on it, and again after them, as
            // versions of the library differ in whether the defaults reset it
            cinfo.data_precision = plan.precision as i32;
            // SAFETY: the object is idle and describes the input; the calls only set parameters.
            unsafe {
                jpeg_set_defaults(cinfo);
                cinfo.data_precision = plan.precision as i32;
                if plan.lossless {
                    jpeg_enable_lossless(cinfo, predictor, transform);
                    // Lossless JPEG stores the channels as they are
                    jpeg_set_colorspace(
                        cinfo,
                        if cmyk {
                            JCS_CMYK
                        } else if plan.components == 1 {
                            JCS_GRAYSCALE
                        } else {
                            JCS_RGB
                        },
                    );
                } else {
                    if keep_space && plan.components != 1 {
                        jpeg_set_colorspace(cinfo, if cmyk { JCS_CMYK } else { JCS_RGB });
                    } else if cmyk {
                        jpeg_set_colorspace(cinfo, JCS_YCCK);
                    }
                    jpeg_set_quality(cinfo, quality, boolean::from(baseline));
                    if matches!(cinfo.jpeg_color_space, JCS_YCBCR | JCS_YCCK) {
                        let (horizontal, vertical) = match subsampling {
                            2 => (2, 1),
                            3 => (1, 1),
                            4 => (1, 2),
                            5 => (4, 1),
                            _ => (2, 2),
                        };
                        let components =
                            std::slice::from_raw_parts_mut(cinfo.comp_info, cinfo.num_components as usize);
                        for (index, component) in components.iter_mut().enumerate() {
                            // Luminance, and the black of YCCK, keep the full resolution
                            let full = index == 0 || index == 3;
                            component.h_samp_factor = if full { horizontal } else { 1 };
                            component.v_samp_factor = if full { vertical } else { 1 };
                        }
                    }
                    cinfo.smoothing_factor = smoothing;
                    cinfo.dct_method = J_DCT_METHOD::from(dct);
                    cinfo.arith_code = boolean::from(arithmetic);
                    // 12-bit files have no standard tables: the library always computes them
                    cinfo.optimize_coding = boolean::from(optimize || (plan.precision > 8 && !arithmetic));
                    if progressive {
                        jpeg_simple_progression(cinfo);
                    }
                }
                cinfo.restart_interval = restart_interval as u32;
                cinfo.restart_in_rows = restart_rows;
                cinfo.write_JFIF_header =
                    boolean::from(!suppress_app0 && !cmyk && cinfo.jpeg_color_space != JCS_RGB);
                cinfo.density_unit = 1;
                cinfo.X_density = density(dpi.0);
                cinfo.Y_density = density(dpi.1);
                if adobe || cmyk {
                    cinfo.write_Adobe_marker = 1;
                }
                jpeg_start_compress(cinfo, 1);
                // The metadata goes right behind the headers the library writes; what does not fit in a
                // segment is left out rather than failing the image
                if let Some(exif) =
                    metadata.exif.as_deref().filter(|exif| EXIF_PREFIX.len() + exif.len() <= MAX_SEGMENT)
                {
                    write_segment(cinfo, EXIF_PREFIX, exif);
                }
                if let Some(xmp) =
                    metadata.xmp.as_deref().filter(|xmp| XMP_PREFIX.len() + xmp.len() <= MAX_SEGMENT)
                {
                    write_segment(cinfo, XMP_PREFIX, xmp);
                }
                if let Some(icc) =
                    metadata.icc.as_deref().filter(|icc| !icc.is_empty() && icc.len() <= 255 * 65519)
                {
                    jpeg_write_icc_profile(cinfo, icc.as_ptr(), icc.len() as u32);
                }
            }
        })?;
        let depth = if params.format.sample() == Sample::U16 { 16 } else { 8 };
        self.frame = Some(Frame {
            api: match plan.precision {
                0..=8 => Api::Bits8,
                9..=12 => Api::Bits12,
                _ => Api::Bits16,
            },
            depth,
            precision: plan.precision,
            inverted: cmyk,
            samples: params.width as usize * plan.components as usize,
            row_bytes: params.format.row_bytes(params.width),
        });
        Ok(())
    }

    fn write_rows(&mut self, data: &[u8], stride: usize, rows: u32) -> Result<()> {
        let Some(frame) = &self.frame else { return Err(Error::WrongState("no frame has been started")) };
        let (api, depth, precision, inverted) = (frame.api, frame.depth, frame.precision, frame.inverted);
        let (samples, row_bytes) = (frame.samples, frame.row_bytes);
        let direct = api == Api::Bits8 && depth == 8 && precision == 8 && !inverted;
        let mut row8 = std::mem::take(&mut self.row8);
        let mut row16 = std::mem::take(&mut self.row16);
        let mut result = Ok(());
        for row in 0..rows as usize {
            let line = &data[row * stride..row * stride + row_bytes];
            // A sample of `depth` bits becomes one of `precision` bits: the low bits go, or the high bits
            // are repeated below
            let convert = |sample: u32| {
                let sample = if inverted { ((1u32 << depth) - 1) - sample } else { sample };
                if depth >= precision {
                    sample >> (depth - precision)
                } else {
                    (sample << (precision - depth)) | (sample >> (2 * depth - precision))
                }
            };
            let sample_at = |index: usize| match depth {
                8 => u32::from(line[index]),
                _ => u32::from(u16::from_ne_bytes([line[2 * index], line[2 * index + 1]])),
            };
            result = match api {
                Api::Bits8 => {
                    let pointer = if direct {
                        // The library reads the row and does not write to it
                        line.as_ptr().cast_mut()
                    } else {
                        row8.clear();
                        row8.extend((0..samples).map(|index| convert(sample_at(index)) as u8));
                        row8.as_mut_ptr()
                    };
                    let mut pointers = [pointer];
                    // SAFETY: the row holds a full row of input samples.
                    self.library(|cinfo| unsafe { jpeg_write_scanlines(cinfo, pointers.as_mut_ptr(), 1) })
                }
                Api::Bits12 | Api::Bits16 => {
                    row16.clear();
                    row16.extend((0..samples).map(|index| convert(sample_at(index)) as u16));
                    let mut pointers = [row16.as_mut_ptr()];
                    // SAFETY: as above; the 12-bit function takes signed shorts, which hold the same values.
                    self.library(|cinfo| unsafe {
                        match api {
                            Api::Bits12 => jpeg12_write_scanlines(cinfo, pointers.as_mut_ptr().cast(), 1),
                            _ => jpeg16_write_scanlines(cinfo, pointers.as_mut_ptr(), 1),
                        }
                    })
                }
            }
            .map(|_| ());
            if result.is_err() {
                break;
            }
        }
        self.row8 = row8;
        self.row16 = row16;
        result
    }

    fn end_frame(&mut self) -> Result<()> {
        if self.frame.take().is_none() {
            return Err(Error::WrongState("no frame has been started"));
        }
        // SAFETY: every row of the frame has been written, which the caller of the encoder guarantees; the
        // library reports rows that are missing as an error.
        self.library(|cinfo| unsafe { jpeg_finish_compress(cinfo) })?;
        self.written = true;
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if !self.written {
            return Err(Error::WrongState("no frame has been written"));
        }
        self.manager.sink.flush().map_err(Error::StreamWrite)
    }
}

/// Writes an APP1 segment: a prefix that names the content, and the content.
///
/// # Safety
///
/// The compression must have been started and no scanline written yet.
unsafe fn write_segment(cinfo: &mut jpeg_compress_struct, prefix: &[u8], content: &[u8]) {
    // SAFETY: the caller guarantees the state; the length fits in a segment, which the caller checked.
    unsafe {
        jpeg_write_m_header(cinfo, (JPEG_APP0 + 1) as i32, (prefix.len() + content.len()) as u32);
        for &byte in prefix.iter().chain(content) {
            jpeg_write_m_byte(cinfo, i32::from(byte));
        }
    }
}
