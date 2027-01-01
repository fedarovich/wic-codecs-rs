//! The JPEG decoder.

use std::io::{self, Read, Seek, SeekFrom};

use jpeg_sys::*;
use wic_codecs_core::{
    Access, ContainerInfo, DecodeRequest, Decoder, Error, FrameInfo, Metadata, PixelFormat, Result, Sample,
    Scaling, Settings, Source,
};

use crate::error::{call, error_manager, fail};

/// The size of the buffer the library reads the file through.
const BUFFER_SIZE: usize = 32 * 1024;

const EXIF_PREFIX: &[u8] = b"Exif\0\0";
const XMP_PREFIX: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const ICC_PREFIX: &[u8] = b"ICC_PROFILE\0";

/// `JCS_YCbCr` under a name the compiler takes in a pattern.
const JCS_YCBCR: J_COLOR_SPACE = jpeg_sys::JCS_YCbCr;

/// The source manager of libjpeg over a [`Source`]. The library sees the first field.
#[repr(C)]
struct SourceManager {
    base: jpeg_source_mgr,
    source: Box<dyn Source>,
    buffer: Box<[u8]>,
    /// The error of the stream that stopped the library.
    error: Option<io::Error>,
}

unsafe extern "C-unwind" fn init_source(_cinfo: j_decompress_ptr) {}

unsafe extern "C-unwind" fn fill_input_buffer(cinfo: j_decompress_ptr) -> boolean {
    // SAFETY: `src` is the SourceManager the decoder installed; the library calls this on the decoder's thread
    // while the decoder is borrowed mutably, so nothing else touches the manager.
    let manager = unsafe { &mut *(*cinfo).src.cast::<SourceManager>() };
    let read = loop {
        match manager.source.read(&mut manager.buffer) {
            Ok(read) => break read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => {
                manager.error = Some(error);
                fail("the stream could not be read");
            }
        }
    };
    let read = if read == 0 {
        // The file ends early: an end-of-image marker lets the library return what it has decoded
        manager.buffer[..2].copy_from_slice(&[0xFF, 0xD9]);
        2
    } else {
        read
    };
    manager.base.next_input_byte = manager.buffer.as_ptr();
    manager.base.bytes_in_buffer = read;
    1
}

unsafe extern "C-unwind" fn skip_input_data(cinfo: j_decompress_ptr, num_bytes: core::ffi::c_long) {
    // SAFETY: as in fill_input_buffer.
    let manager = unsafe { &mut *(*cinfo).src.cast::<SourceManager>() };
    let Ok(count) = usize::try_from(num_bytes) else { return };
    if count <= manager.base.bytes_in_buffer {
        // SAFETY: the pointer stays inside the buffer: `count` bytes of it are left.
        manager.base.next_input_byte = unsafe { manager.base.next_input_byte.add(count) };
        manager.base.bytes_in_buffer -= count;
        return;
    }
    let beyond = (count - manager.base.bytes_in_buffer) as i64;
    manager.base.bytes_in_buffer = 0;
    if let Err(error) = manager.source.seek(SeekFrom::Current(beyond)) {
        manager.error = Some(error);
        fail("the stream could not be read");
    }
}

unsafe extern "C-unwind" fn term_source(_cinfo: j_decompress_ptr) {}

/// The sample type of the scanline functions that read a file.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Api {
    /// `jpeg_read_scanlines`: up to 8 bits.
    Bits8,
    /// `jpeg12_read_scanlines`: 9 to 12 bits.
    Bits12,
    /// `jpeg16_read_scanlines`: 13 to 16 bits, lossless only.
    Bits16,
}

/// A decompression in progress.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
struct Pass {
    shift: u8,
    format: PixelFormat,
    /// The next row the library returns.
    next_row: u32,
    width: u32,
    height: u32,
}

/// Returns the bytes the library allocates for the whole image of a file whose header has been read, or
/// `None` for a file it decodes a few rows at a time.
///
/// A file of one scan is decoded as it is read. Of a file of several scans, which every progressive file is,
/// the library reads all the scans into memory before it returns the first row: the coefficients of every
/// block, or the samples of a lossless file, at the full size whatever scale is asked for.
fn whole_image_bytes(cinfo: &jpeg_decompress_struct, lossless: bool) -> Option<u64> {
    if cinfo.comps_in_scan >= cinfo.num_components && cinfo.progressive_mode == 0 {
        return None;
    }
    let count = usize::try_from(cinfo.num_components).ok().filter(|_| !cinfo.comp_info.is_null())?;
    // SAFETY: once the header is read, the library holds the description of `num_components` components.
    let components = unsafe { std::slice::from_raw_parts(cinfo.comp_info, count) };
    let unit = match (lossless, cinfo.data_precision) {
        (false, _) => size_of::<JBLOCK>() as u64,
        (true, ..=8) => 1,
        (true, _) => 2,
    };
    let bytes = components.iter().fold(0u64, |bytes, component| {
        // The rows and columns of a component are filled up to whole units of the sampling
        let across = u64::from(component.width_in_blocks)
            .next_multiple_of(u64::try_from(component.h_samp_factor).unwrap_or(1).max(1));
        let down = u64::from(component.height_in_blocks)
            .next_multiple_of(u64::try_from(component.v_samp_factor).unwrap_or(1).max(1));
        bytes.saturating_add(across.saturating_mul(down).saturating_mul(unit))
    });
    Some(bytes)
}

/// A decoder of one JPEG file.
pub struct JpegDecoder {
    // Declared first, and so dropped first: destroying it may still call into the managers below
    cinfo: Handle,
    _errors: Box<jpeg_error_mgr>,
    manager: Box<SourceManager>,
    container: ContainerInfo,
    info: FrameInfo,
    metadata: Metadata,
    api: Api,
    precision: u32,
    lossless: bool,
    /// Whether the CMYK samples of the file are inverted, as Adobe applications write them.
    inverted: bool,
    /// Whether the header has been read and no decompression has started since.
    header_ready: bool,
    pass: Option<Pass>,
    /// A row of samples wider than 8 bits, or of pixels that are changed on their way out.
    row8: Vec<u8>,
    row16: Vec<u16>,
}

/// The decompression object of the library, destroyed when dropped.
struct Handle(Box<jpeg_decompress_struct>);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the object was created by jpeg_CreateDecompress, or is zeroed, which destroy tolerates.
        let _ = call(|| unsafe { jpeg_destroy_decompress(&mut *self.0) });
    }
}

// SAFETY: the raw pointers inside point into the boxes the decoder owns or into memory the library owns for
// this object; nothing is shared with another object, and the decoder is used by one thread at a time.
unsafe impl Send for JpegDecoder {}

impl JpegDecoder {
    /// Opens a file: reads the header and the metadata segments.
    ///
    /// # Errors
    ///
    /// [`Error::BadImage`] for a file the library does not read, or the error of the stream.
    pub fn new(source: Box<dyn Source>) -> Result<Self> {
        let mut errors = error_manager();
        let mut manager = Box::new(SourceManager {
            base: jpeg_source_mgr {
                next_input_byte: core::ptr::null(),
                bytes_in_buffer: 0,
                init_source: Some(init_source),
                fill_input_buffer: Some(fill_input_buffer),
                skip_input_data: Some(skip_input_data),
                resync_to_restart: Some(jpeg_resync_to_restart),
                term_source: Some(term_source),
            },
            source,
            buffer: vec![0; BUFFER_SIZE].into_boxed_slice(),
            error: None,
        });
        let mut cinfo = Handle(Box::default());
        cinfo.0.err = &mut *errors;
        // SAFETY: the object is zeroed with a valid error manager; the size and version are those of the
        // declarations this crate was built with.
        call(|| unsafe {
            jpeg_CreateDecompress(
                &mut *cinfo.0,
                JPEG_LIB_VERSION as i32,
                size_of::<jpeg_decompress_struct>(),
            );
        })
        .map_err(|message| Error::library("libjpeg-turbo", message))?;
        cinfo.0.src = &mut manager.base;
        let mut decoder = Self {
            cinfo,
            _errors: errors,
            manager,
            container: ContainerInfo { frame_count: 1, animation: None },
            info: FrameInfo {
                width: 0,
                height: 0,
                format: PixelFormat::Bgr24,
                formats: Vec::new(),
                dpi: (96.0, 96.0),
                scaling: Scaling::None,
                access: Access::Sequential,
                duration_ms: None,
            },
            metadata: Metadata::default(),
            api: Api::Bits8,
            precision: 8,
            lossless: false,
            inverted: false,
            header_ready: false,
            pass: None,
            row8: Vec::new(),
            row16: Vec::new(),
        };
        decoder.read_header(true)?;
        decoder.describe()?;
        Ok(decoder)
    }

    /// Runs calls into the library and turns its fatal error into an error of the decoder.
    fn library<T>(&mut self, body: impl FnOnce(&mut jpeg_decompress_struct) -> T) -> Result<T> {
        let cinfo = &mut *self.cinfo.0;
        match call(|| body(cinfo)) {
            Ok(value) => Ok(value),
            Err(message) => {
                self.pass = None;
                self.header_ready = false;
                // SAFETY: aborting is what the library asks for after an error; it leaves the object reusable.
                let _ = call(|| unsafe { jpeg_abort_decompress(&mut *self.cinfo.0) });
                Err(match self.manager.error.take() {
                    Some(error) => Error::from_read(error),
                    None => Error::bad_image(format!("libjpeg-turbo: {message}")),
                })
            }
        }
    }

    /// Reads the header from the start of the stream.
    fn read_header(&mut self, save_markers: bool) -> Result<()> {
        self.manager.source.seek(SeekFrom::Start(0)).map_err(Error::from_read)?;
        self.manager.base.bytes_in_buffer = 0;
        self.manager.base.next_input_byte = core::ptr::null();
        // SAFETY: the object is created and idle; the source manager is installed.
        self.library(|cinfo| unsafe {
            // The metadata is only collected when the file is opened
            let limit = if save_markers { 0xFFFF } else { 0 };
            jpeg_save_markers(cinfo, (JPEG_APP0 + 1) as i32, limit);
            jpeg_save_markers(cinfo, (JPEG_APP0 + 2) as i32, limit);
            jpeg_read_header(cinfo, 1);
        })?;
        self.header_ready = true;
        Ok(())
    }

    /// Works out what the frame is from the header just read.
    fn describe(&mut self) -> Result<()> {
        let (width, height) = (self.cinfo.0.image_width, self.cinfo.0.image_height);
        let precision = self.cinfo.0.data_precision as u32;
        // A lossless file is not scaled by the library: asked for half the size, it keeps the full size
        let lossless = self.library(|cinfo| {
            cinfo.scale_num = 1;
            cinfo.scale_denom = 2;
            // SAFETY: the header has been read, which is the state this function is documented for.
            unsafe { jpeg_calc_output_dimensions(cinfo) };
            let unscaled =
                (cinfo.output_width, cinfo.output_height) == (cinfo.image_width, cinfo.image_height);
            cinfo.scale_denom = 1;
            unscaled && (cinfo.image_width > 1 || cinfo.image_height > 1)
        })?;
        let cinfo = &*self.cinfo.0;
        self.api = match precision {
            2..=8 => Api::Bits8,
            9..=12 => Api::Bits12,
            13..=16 => Api::Bits16,
            _ => return Err(Error::bad_image(format!("{precision}-bit samples"))),
        };
        self.precision = precision;
        self.lossless = lossless;
        let deep = self.api != Api::Bits8;
        use PixelFormat as P;
        let formats: &[P] = match (cinfo.jpeg_color_space, deep, lossless) {
            (JCS_GRAYSCALE, false, false) => &[P::Gray8, P::Bgr24, P::Rgb24, P::Bgra32, P::Rgba32],
            (JCS_GRAYSCALE, false, true) => &[P::Gray8],
            (JCS_GRAYSCALE, true, _) => &[P::Gray16],
            (JCS_CMYK | JCS_YCCK, false, _) => &[P::Cmyk32],
            (JCS_CMYK | JCS_YCCK, true, _) => &[P::Cmyk64],
            (JCS_YCBCR, false, false) => &[P::Bgr24, P::Rgb24, P::Bgra32, P::Rgba32, P::Gray8],
            (JCS_RGB, false, false) => &[P::Bgr24, P::Rgb24, P::Bgra32, P::Rgba32],
            // The library converts nothing in a lossless file but the order of the channels
            (JCS_RGB | JCS_YCBCR, false, true) => &[P::Rgb24, P::Bgr24, P::Bgra32, P::Rgba32],
            (JCS_RGB | JCS_YCBCR, true, _) => &[P::Rgb48],
            (_, _, _) => {
                return Err(Error::unsupported(format!(
                    "a JPEG file with {} components in an unknown color space",
                    cinfo.num_components
                )));
            }
        };
        self.inverted = cinfo.saw_Adobe_marker != 0 && matches!(cinfo.jpeg_color_space, JCS_CMYK | JCS_YCCK);
        let dpi = match (cinfo.saw_JFIF_marker != 0, cinfo.density_unit, cinfo.X_density, cinfo.Y_density) {
            (true, 1, x, y) if x > 0 && y > 0 => (f64::from(x), f64::from(y)),
            (true, 2, x, y) if x > 0 && y > 0 => (f64::from(x) * 2.54, f64::from(y) * 2.54),
            _ => (96.0, 96.0),
        };
        self.metadata = self.read_metadata();
        self.info = FrameInfo {
            width,
            height,
            format: formats[0],
            formats: formats.to_vec(),
            dpi,
            scaling: if lossless { Scaling::None } else { Scaling::PowersOfTwo { max_shift: 3 } },
            access: Access::Sequential,
            duration_ms: None,
        };
        Ok(())
    }

    /// Collects the metadata from the segments the library saved while it read the header.
    fn read_metadata(&self) -> Metadata {
        let mut metadata = Metadata::default();
        let mut icc: Vec<(u8, &[u8])> = Vec::new();
        let mut marker = self.cinfo.0.marker_list;
        // SAFETY: the list is the library's, valid until the object is aborted or destroyed, and every
        // entry holds `data_length` bytes.
        while let Some(entry) = unsafe { marker.as_ref() } {
            let data = if entry.data.is_null() {
                &[][..]
            } else {
                // SAFETY: see above.
                unsafe { std::slice::from_raw_parts(entry.data, entry.data_length as usize) }
            };
            if u32::from(entry.marker) == JPEG_APP0 + 1 {
                if let Some(exif) = data.strip_prefix(EXIF_PREFIX) {
                    metadata.exif.get_or_insert_with(|| exif.to_vec());
                } else if let Some(xmp) = data.strip_prefix(XMP_PREFIX) {
                    metadata.xmp.get_or_insert_with(|| xmp.to_vec());
                }
            } else if u32::from(entry.marker) == JPEG_APP0 + 2 {
                if let Some([sequence, _count, chunk @ ..]) = data.strip_prefix(ICC_PREFIX) {
                    icc.push((*sequence, chunk));
                }
            }
            marker = entry.next;
        }
        if !icc.is_empty() {
            // A profile larger than a segment is split; the chunks are numbered from 1
            icc.sort_by_key(|&(sequence, _)| sequence);
            metadata.icc = Some(icc.iter().flat_map(|&(_, chunk)| chunk.iter().copied()).collect());
        }
        metadata
    }

    /// Refuses a file whose decoding takes more memory than the limit, before the library allocates it.
    fn check_memory(&self) -> Result<()> {
        let Some(bytes) = whole_image_bytes(&self.cinfo.0, self.lossless) else { return Ok(()) };
        let limit = Settings::get().memory_limit;
        if bytes > limit {
            let (width, height) = (self.cinfo.0.image_width, self.cinfo.0.image_height);
            return Err(Error::OutOfMemory(format!(
                "a JPEG file of {width} x {height} pixels in several scans needs {bytes} bytes, more than the \
                 limit of {limit} bytes"
            )));
        }
        Ok(())
    }

    /// Starts decompressing at a scale and in a format, from the top of the image.
    fn start(&mut self, shift: u8, format: PixelFormat) -> Result<()> {
        if self.pass.take().is_some() {
            // SAFETY: a decompression is in progress; aborting returns the object to idle.
            self.library(|cinfo| unsafe { jpeg_abort_decompress(cinfo) })?;
            self.header_ready = false;
        }
        if !self.header_ready {
            self.read_header(false)?;
        }
        self.check_memory()?;
        let space = match format {
            PixelFormat::Gray8 | PixelFormat::Gray16 => JCS_GRAYSCALE,
            PixelFormat::Bgr24 => JCS_EXT_BGR,
            PixelFormat::Rgb24 | PixelFormat::Rgb48 => JCS_EXT_RGB,
            PixelFormat::Bgra32 => JCS_EXT_BGRA,
            PixelFormat::Rgba32 => JCS_EXT_RGBA,
            PixelFormat::Cmyk32 | PixelFormat::Cmyk64 => JCS_CMYK,
            _ => return Err(Error::UnsupportedPixelFormat),
        };
        let (width, height) = self.library(|cinfo| {
            cinfo.out_color_space = space;
            cinfo.scale_num = 1;
            cinfo.scale_denom = 1 << shift;
            // SAFETY: the header has been read and the parameters are set.
            unsafe { jpeg_start_decompress(cinfo) };
            (cinfo.output_width, cinfo.output_height)
        })?;
        self.header_ready = false;
        self.pass = Some(Pass { shift, format, next_row: 0, width, height });
        Ok(())
    }

    /// Skips rows of the decompression in progress.
    fn skip(&mut self, rows: u32) -> Result<()> {
        if rows == 0 {
            return Ok(());
        }
        if self.lossless || self.api == Api::Bits16 {
            // The library cannot skip in a lossless file: every sample depends on the ones before it
            for _ in 0..rows {
                self.read_row(None)?;
            }
            return Ok(());
        }
        let api = self.api;
        // SAFETY: a decompression is in progress and at least `rows` rows are left.
        self.library(|cinfo| unsafe {
            match api {
                Api::Bits8 => jpeg_skip_scanlines(cinfo, rows),
                _ => jpeg12_skip_scanlines(cinfo, rows),
            }
        })?;
        if let Some(pass) = &mut self.pass {
            pass.next_row += rows;
        }
        Ok(())
    }

    /// Reads the next row. `out` takes the pixels from column `x` on, as many as fit in it; `None` drops them.
    fn read_row(&mut self, out: Option<(&mut [u8], usize)>) -> Result<()> {
        let Some(pass) = self.pass else {
            return Err(Error::Internal("no decompression in progress".into()));
        };
        let channels = pass.format.channels() as usize;
        let samples = pass.width as usize * channels;
        let max = (1u32 << self.precision) - 1;
        let (inverted, api) = (self.inverted, self.api);
        match api {
            Api::Bits8 => {
                let whole = out.as_ref().is_some_and(|(out, x)| *x == 0 && out.len() == samples);
                let direct = whole && !inverted && max == 255;
                let mut row = std::mem::take(&mut self.row8);
                row.resize(samples, 0);
                let mut out = out;
                let target = match &mut out {
                    Some((out, _)) if direct => out.as_mut_ptr(),
                    _ => row.as_mut_ptr(),
                };
                let mut rows = [target];
                // SAFETY: the row is valid for writes of a full row of the output, and a row is left to read.
                let result =
                    self.library(|cinfo| unsafe { jpeg_read_scanlines(cinfo, rows.as_mut_ptr(), 1) });
                if let (Ok(_), Some((out, x)), false) = (&result, out, direct) {
                    let source = &row[x * channels..x * channels + out.len()];
                    for (target, &sample) in out.iter_mut().zip(source) {
                        // Fewer than 8 bits are stretched to the full range; Adobe CMYK is stored inverted
                        let value = if max == 255 { sample } else { (u32::from(sample) * 255 / max) as u8 };
                        *target = if inverted { 255 - value } else { value };
                    }
                }
                self.row8 = row;
                result?;
            }
            Api::Bits12 | Api::Bits16 => {
                let mut row = std::mem::take(&mut self.row16);
                row.resize(samples, 0);
                let mut rows = [row.as_mut_ptr()];
                // SAFETY: as above; the 12-bit functions take signed shorts, which hold the same values.
                let result = self.library(|cinfo| unsafe {
                    match api {
                        Api::Bits12 => jpeg12_read_scanlines(cinfo, rows.as_mut_ptr().cast(), 1),
                        _ => jpeg16_read_scanlines(cinfo, rows.as_mut_ptr(), 1),
                    }
                });
                if let (Ok(_), Some((out, x))) = (&result, out) {
                    let source = &row[x * channels..x * channels + out.len() / 2];
                    for (target, &sample) in out.chunks_exact_mut(2).zip(source) {
                        let value = (u32::from(sample).min(max) * 65535 / max) as u16;
                        let value = if inverted { 65535 - value } else { value };
                        target.copy_from_slice(&value.to_ne_bytes());
                    }
                }
                self.row16 = row;
                result?;
            }
        }
        if let Some(pass) = &mut self.pass {
            pass.next_row += 1;
        }
        Ok(())
    }
}

impl Decoder for JpegDecoder {
    fn container(&self) -> &ContainerInfo {
        &self.container
    }

    fn frame_info(&mut self, index: u32) -> Result<FrameInfo> {
        if index == 0 { Ok(self.info.clone()) } else { Err(Error::FrameMissing(index)) }
    }

    fn decode(&mut self, index: u32, request: &DecodeRequest, out: &mut [u8], stride: usize) -> Result<()> {
        if index != 0 {
            return Err(Error::FrameMissing(index));
        }
        let (width, height) = (self.info.width, self.info.height);
        let shift = self
            .info
            .scaling
            .shift_for(width, height, request.scaled_width, request.scaled_height)
            .ok_or_else(|| Error::invalid_argument("the decoder does not scale to this size"))?;
        if !self.info.formats.contains(&request.format) {
            return Err(Error::UnsupportedPixelFormat);
        }
        let rect = request.rect;
        if !rect.fits(request.scaled_width, request.scaled_height) {
            return Err(Error::invalid_argument("the rectangle lies outside the frame"));
        }
        // Rows come from the top down: a pass that is already past the first row asked for starts over
        let reusable = self.pass.is_some_and(|pass| {
            pass.shift == shift && pass.format == request.format && pass.next_row <= rect.y
        });
        if !reusable {
            self.start(shift, request.format)?;
        }
        let Some(pass) = self.pass else {
            return Err(Error::Internal("the decompression did not start".into()));
        };
        if (pass.width, pass.height) != (request.scaled_width, request.scaled_height) {
            return Err(Error::Internal(format!(
                "the library scales to {}x{}, not to {}x{}",
                pass.width, pass.height, request.scaled_width, request.scaled_height
            )));
        }
        self.skip(rect.y - pass.next_row)?;
        let row_bytes = request.format.row_bytes(rect.width);
        debug_assert!(request.format.sample() != Sample::Bit);
        for row in 0..rect.height as usize {
            let target = &mut out[row * stride..row * stride + row_bytes];
            self.read_row(Some((target, rect.x as usize)))?;
        }
        if self.pass.is_some_and(|pass| pass.next_row == pass.height) {
            // The whole image has been read: let the library check the end of the file and free its buffers
            self.pass = None;
            // SAFETY: every row of the decompression in progress has been read.
            self.library(|cinfo| unsafe { jpeg_finish_decompress(cinfo) })?;
        }
        Ok(())
    }

    fn metadata(&mut self, index: u32) -> Result<Metadata> {
        if index == 0 { Ok(self.metadata.clone()) } else { Err(Error::FrameMissing(index)) }
    }
}
