//! The JPEG XR decoder.

use jxr_sys::*;
use wic_codecs_core::tiff::{Directory, EXIF_DIRECTORY, Entry, GPS_DIRECTORY, Value};
use wic_codecs_core::{
    Access, Alpha, ContainerInfo, DecodeRequest, Decoder, Error, FrameInfo, Metadata, PixelFormat, Rect,
    Result, Sample, Scaling, Settings, Source, try_zeroed,
};

use crate::glue::{DESCRIPTIONS, describe, description, format, read_error};
use crate::stream::{Io, Reader, Stream};

/// The library decodes at a half down to a sixteenth of the size.
const MAX_SHIFT: u32 = 4;

/// How many pixels around a region are decoded with it when the library would leave out too much.
const MARGIN: u32 = 32;

/// The most bytes of one block of metadata that are read.
const MAX_METADATA: u64 = 256 << 20;

/// A decoder object of the library.
struct Image(*mut PKImageDecode);

impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: the object was created by the library and is released once, through its own function.
        unsafe {
            if let Some(release) = self.0.as_ref().and_then(|object| object.Release) {
                release(&mut self.0);
            }
        }
    }
}

/// A decoder of one JPEG XR image.
pub struct JpegXrDecoder {
    /// On the heap: the objects of the library keep its address while they live.
    stream: Box<Stream<Reader>>,
    length: u64,
    container: ContainerInfo,
    width: u32,
    height: u32,
    format: PixelFormat,
    /// How the library names what the format is made of.
    color: COLORFORMAT,
    depth: BITDEPTH_BITS,
    bits: usize,
    alpha: bool,
    dpi: (f64, f64),
    scaling: Scaling,
    /// How far around a region the library has to decode for the region to come out right.
    margin: u32,
}

// SAFETY: the decoder owns its stream, and makes the objects of the library anew for every call; it is used
// by one thread at a time.
unsafe impl Send for JpegXrDecoder {}

impl JpegXrDecoder {
    /// Opens a file.
    ///
    /// # Errors
    ///
    /// [`Error::BadImage`] for a file the library does not read, [`Error::Unsupported`] for a pixel format
    /// Windows has no name for, or the error of the stream.
    pub fn new(source: Box<dyn Source>) -> Result<Self> {
        let mut stream = Stream::new(Reader(source));
        let length = stream.io.0.seek(std::io::SeekFrom::End(0)).map_err(Error::from_read)?;
        let mut decoder = Self {
            stream,
            length,
            container: ContainerInfo { frame_count: 1, animation: None },
            width: 0,
            height: 0,
            format: PixelFormat::Bgr24,
            color: CF_RGB,
            depth: BD_8,
            bits: 24,
            alpha: false,
            dpi: (96.0, 96.0),
            scaling: Scaling::None,
            margin: 0,
        };
        let image = decoder.begin()?;
        // SAFETY: the object is valid, and its fields were filled in when the file was opened.
        let (identifier, width, height, resolution, stored, overlap) = unsafe {
            let object = &*image.0;
            let codestream = &object.WMP.wmiSCP;
            let resolution = (object.fResX, object.fResY);
            (
                object.guidPixFormat,
                object.uWidth,
                object.uHeight,
                resolution,
                codestream.cfColorFormat,
                codestream.olOverlap,
            )
        };
        drop(image);
        let known = format(&identifier).and_then(|format| Some((format, describe(format)?)));
        let Some((format, info)) = known else {
            return Err(Error::unsupported("the pixel format of the JPEG XR image is not one Windows has"));
        };
        if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(Error::bad_image("a JPEG XR image without pixels"));
        }
        (decoder.width, decoder.height, decoder.format) = (width, height, format);
        (decoder.color, decoder.depth, decoder.bits) =
            (info.cfColorFormat, info.bdBitDepth, info.cbitUnit as usize);
        decoder.alpha = info.grBit & PK_pixfmtHasAlpha != 0;
        // Chroma at a lower resolution, filtered twice, reaches further than the library reckons with
        decoder.margin = if matches!(stored, YUV_420 | YUV_422) && overlap == OL_TWO { MARGIN } else { 0 };
        let dpi = |value: f32| if value.is_finite() && value > 0.0 { f64::from(value) } else { 96.0 };
        decoder.dpi = (dpi(resolution.0), dpi(resolution.1));
        // A side is not halved further than to one pixel. The library gets the smaller sizes of CMYK and
        // RGBE images wrong, and those of images of one bit are of no use: they are decoded whole
        let whole = matches!(info.cfColorFormat, CMYK | CF_RGBE) || info.bdBitDepth == BD_1;
        let shift = if whole { 0 } else { MAX_SHIFT.min(width.min(height).ilog2()) };
        decoder.scaling =
            if shift > 0 { Scaling::PowersOfTwo { max_shift: shift as u8 } } else { Scaling::None };
        Ok(decoder)
    }

    /// Opens the file with a new object of the library, which reads the container and the header of the
    /// image. An object decodes once: its state does not come back to the start.
    fn begin(&mut self) -> Result<Image> {
        self.stream.error = None;
        self.stream.io.seek(0).map_err(Error::from_read)?;
        let raw = self.stream.raw();
        // SAFETY: the stream is on the heap and outlives the object, which is dropped before the decoder
        // is used for anything else.
        unsafe {
            let mut image = Image(std::ptr::null_mut());
            if PKImageDecode_Create_WMP(&mut image.0) < 0 || image.0.is_null() {
                return Err(Error::OutOfMemory("jxrlib cannot create a decoder".into()));
            }
            let Some(initialize) = (*image.0).Initialize else {
                return Err(Error::library("jxrlib", "the decoder has no way to open a file"));
            };
            let code = initialize(image.0, raw);
            if code < 0 {
                return Err(read_error(code, self.stream.error.take(), "the file cannot be opened"));
            }
            // Windows leaves the orientation to whoever reads the metadata, and so does this decoder
            (*image.0).WMP.wmiI.oOrientation = O_NONE;
            Ok(image)
        }
    }

    /// Reads bytes of the file, when it has them.
    fn fetch(&mut self, offset: u64, length: usize) -> Option<Vec<u8>> {
        let end = offset.checked_add(length as u64)?;
        if end > self.length || length as u64 > MAX_METADATA.min(Settings::get().memory_limit) {
            return None;
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(length).ok()?;
        bytes.resize(length, 0);
        self.stream.io.seek(offset).ok()?;
        (self.stream.io.read(&mut bytes).ok()? == length).then_some(bytes)
    }
}

impl Decoder for JpegXrDecoder {
    fn container(&self) -> &ContainerInfo {
        &self.container
    }

    fn frame_info(&mut self, index: u32) -> Result<FrameInfo> {
        if index != 0 {
            return Err(Error::FrameMissing(index));
        }
        Ok(FrameInfo {
            width: self.width,
            height: self.height,
            format: self.format,
            formats: vec![self.format],
            dpi: self.dpi,
            scaling: self.scaling,
            // A region is decoded from the top of its tiles every time: the caller keeps what it reads
            access: Access::Whole,
            duration_ms: None,
        })
    }

    fn decode(&mut self, index: u32, request: &DecodeRequest, out: &mut [u8], stride: usize) -> Result<()> {
        if index != 0 {
            return Err(Error::FrameMissing(index));
        }
        if request.format != self.format {
            return Err(Error::UnsupportedPixelFormat);
        }
        let size = (request.scaled_width, request.scaled_height);
        let Some(shift) = self.scaling.shift_for(self.width, self.height, size.0, size.1) else {
            return Err(Error::invalid_argument("the decoder does not scale to this size"));
        };
        let rect = request.rect;
        let row = self.format.row_bytes(rect.width);
        if !rect.fits(size.0, size.1) {
            return Err(Error::invalid_argument("the rectangle is not inside the frame"));
        }
        if stride < row || out.len() < stride * (rect.height as usize - 1) + row || stride > u32::MAX as usize
        {
            return Err(Error::invalid_argument("the buffer is smaller than the rectangle"));
        }
        // The library skips the macroblocks far from a region, some of which it needs: the region is made
        // larger, and what was asked for is taken out of it
        let margin = self.margin.div_ceil(1 << shift);
        let left = rect.x.saturating_sub(margin);
        let top = rect.y.saturating_sub(margin);
        let outer = Rect {
            x: left,
            y: top,
            width: (rect.x + rect.width).saturating_add(margin).min(size.0) - left,
            height: (rect.y + rect.height).saturating_add(margin).min(size.1) - top,
        };
        // The library counts the distance between rows in samples: rows that are not a whole number of them
        // apart are decoded elsewhere too
        let sample = match self.format.sample() {
            Sample::U16 | Sample::F16 | Sample::Fixed16 => 2,
            Sample::F32 | Sample::Fixed32 => 4,
            Sample::Packed => self.format.bytes_per_pixel(),
            _ => 1,
        };
        if outer != rect || stride % sample != 0 {
            let outer_stride = self.format.row_bytes(outer.width);
            let length = outer_stride.checked_mul(outer.height as usize);
            let Some(length) = length.filter(|length| (*length as u64) <= Settings::get().memory_limit)
            else {
                return Err(Error::TooLarge("the region is too large to decode".into()));
            };
            let mut region = try_zeroed(length)?;
            self.copy(size, outer, &mut region, outer_stride)?;
            let skip = self.format.row_bytes(rect.x - left);
            let lines = region.chunks(outer_stride).skip((rect.y - top) as usize);
            for (line, from) in out.chunks_mut(stride).zip(lines).take(rect.height as usize) {
                line[..row].copy_from_slice(&from[skip..skip + row]);
            }
            return Ok(());
        }
        self.copy(size, rect, out, stride)
    }

    fn metadata(&mut self, index: u32) -> Result<Metadata> {
        if index != 0 {
            return Err(Error::FrameMissing(index));
        }
        let image = self.begin()?;
        // SAFETY: the object is valid; where the metadata is was read with the container.
        let (places, mut described) = unsafe { ((*image.0).WMP.wmiDEMisc, (*image.0).WMP.sDescMetadata) };
        // The texts the library read from the directory of the file, which belong to the object
        let mut texts = Vec::new();
        for tag in DESCRIPTIONS {
            if let Some(place) = description(&mut described, tag)
                && place.vt == DPKVT_LPSTR
            {
                // SAFETY: a value of this type holds a string the library made, null or ended by a zero.
                let text = unsafe {
                    let text = place.VT.pszVal;
                    (!text.is_null()).then(|| std::ffi::CStr::from_ptr(text).to_bytes_with_nul().to_vec())
                };
                texts.extend(text.filter(|text| text.len() > 1).map(|text| (tag, text)));
            }
        }
        drop(image);
        let block = |decoder: &mut Self, offset: u32, length: u32| {
            if offset == 0 || length == 0 { None } else { decoder.fetch(u64::from(offset), length as usize) }
        };
        let icc = block(self, places.uColorProfileOffset, places.uColorProfileByteCount);
        let xmp = block(self, places.uXMPMetadataOffset, places.uXMPMetadataByteCount).map(|mut xmp| {
            // The packet is stored as a string, with the zero that ends it
            while xmp.last() == Some(&0) {
                xmp.pop();
            }
            xmp
        });
        // The EXIF and GPS directories are directories of the file, at offsets of the file: they are taken
        // out and put into a structure of their own
        let mut first = Directory::default();
        for (tag, text) in texts {
            first.set(Entry { tag, kind: 2, count: text.len() as u32, value: Value::Data(text) });
        }
        for (tag, offset) in
            [(EXIF_DIRECTORY, places.uEXIFMetadataOffset), (GPS_DIRECTORY, places.uGPSInfoMetadataOffset)]
        {
            if offset != 0 {
                let mut fetch = |offset: u64, length: usize| self.fetch(offset, length);
                if let Some(directory) = Directory::read(&mut fetch, u64::from(offset), false) {
                    first.set_directory(tag, directory);
                }
            }
        }
        let exif = (!first.entries.is_empty()).then(|| first.to_tiff());
        self.stream.error = None;
        Ok(Metadata { icc, exif, xmp: xmp.filter(|xmp| !xmp.is_empty()) })
    }
}

impl JpegXrDecoder {
    /// Decodes a region of the frame at a size into rows `stride` bytes apart.
    fn copy(&mut self, size: (u32, u32), rect: Rect, out: &mut [u8], stride: usize) -> Result<()> {
        let row = self.format.row_bytes(rect.width);
        if self.depth == BD_1 {
            // The library sets the bits of the pixels that are set, and leaves the others as they are
            out.chunks_mut(stride).take(rect.height as usize).for_each(|line| line[..row].fill(0));
        }
        let image = self.begin()?;
        // SAFETY: the object is valid and has not decoded yet; the region is inside the frame at the size
        // asked for, and the library writes its rows, `stride` apart, into a buffer that holds them.
        let code = unsafe {
            let state = &raw mut (*image.0).WMP;
            (*state).wmiSCP.uAlphaMode = if self.alpha { 2 } else { 0 };
            (*state).wmiI.cfColorFormat = self.color;
            (*state).wmiI.bdBitDepth = self.depth;
            (*state).wmiI.cBitsPerUnit = self.bits;
            (*state).wmiI.cThumbnailWidth = size.0 as usize;
            (*state).wmiI.cThumbnailHeight = size.1 as usize;
            (*state).wmiI.bSkipFlexbits = 0;
            (*state).wmiI.cPostProcStrength = 0;
            (*state).wmiI.cROILeftX = rect.x as usize;
            (*state).wmiI.cROITopY = rect.y as usize;
            (*state).wmiI.cROIWidth = rect.width as usize;
            (*state).wmiI.cROIHeight = rect.height as usize;
            let Some(copy) = (*image.0).Copy else {
                return Err(Error::library("jxrlib", "the decoder has no way to decode"));
            };
            let area = PKRect { X: 0, Y: 0, Width: rect.width as i32, Height: rect.height as i32 };
            copy(image.0, &area, out.as_mut_ptr(), stride as u32)
        };
        drop(image);
        // The library reads ahead of what it needs, past the end of a file that is whole, which is no error
        // of the stream. One that is kept here is a read that failed
        let failed = self.stream.error.take();
        if code < 0 {
            return Err(read_error(code, failed, "the image cannot be decoded"));
        }
        // The library does not look at whether a read failed: it decoded the zeros it got in place of the
        // file, and what it made of them is no picture
        if let Some(error) = failed {
            return Err(Error::from_read(error));
        }
        // The library leaves alone the channel that pads a pixel: it is set to what stands for one
        if self.format.alpha() == Alpha::Ignored {
            let one: &[u8] = match self.format.sample() {
                Sample::F16 => &0x3C00u16.to_ne_bytes(),
                Sample::Fixed16 => &0x2000u16.to_ne_bytes(),
                Sample::F32 => &1f32.to_ne_bytes(),
                Sample::Fixed32 => &0x0100_0000u32.to_ne_bytes(),
                _ => &[0xFF],
            };
            let size = self.format.bytes_per_pixel();
            for line in out.chunks_mut(stride).take(rect.height as usize) {
                for pixel in line[..row].chunks_exact_mut(size) {
                    pixel[size - one.len()..].copy_from_slice(one);
                }
            }
        }
        Ok(())
    }
}
