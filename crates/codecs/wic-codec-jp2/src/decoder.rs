//! The JPEG 2000 decoder.

use std::io::{Read, Seek, SeekFrom};

use openjpeg_sys::*;
use wic_codecs_core::convert::write_u16;
use wic_codecs_core::{
    Access, ContainerInfo, DecodeRequest, Decoder, Error, FrameInfo, Metadata, PixelFormat, Rect, Result,
    Sample, Scaling, Settings, Source,
};

use crate::container::{CODESTREAM, Extras, SIGNATURE, read_extras};
use crate::stream::{Codec, Image, Input, Io, Stream};

/// The most the planes of samples of one strip take, in bytes.
const STRIP_BUDGET: u64 = 256 * 1024 * 1024;

/// The largest power of two a frame is scaled down by.
const MAX_SHIFT: u32 = 6;

/// What the samples of a file are.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Kind {
    Gray,
    GrayAlpha,
    Rgb,
    Rgba,
    Cmyk,
}

/// A decoder of one JPEG 2000 image.
pub struct Jpeg2000Decoder {
    /// On the heap: the streams of the library keep a pointer to it.
    input: Box<Input>,
    length: u64,
    codec: OPJ_CODEC_FORMAT,
    container: ContainerInfo,
    width: u32,
    height: u32,
    kind: Kind,
    /// The colors are stored as luminance and two color differences.
    ycc: bool,
    /// The number of components, and whether one of them has more than 8 bits.
    components: usize,
    deep: bool,
    scaling: Scaling,
    /// The height of a tile, in rows of the full size.
    tile_height: u32,
    icc: Option<Vec<u8>>,
    extras: Extras,
}

// SAFETY: the decoder owns its stream and creates the objects of the library anew for every call; it is used
// by one thread at a time.
unsafe impl Send for Jpeg2000Decoder {}

/// Scales a sample of `precision` bits to `bits` bits.
#[inline]
fn scale(value: i32, precision: u32, signed: bool, bits: u32) -> u16 {
    let (mut value, mut precision) = (i64::from(value), precision.clamp(1, 31));
    if signed {
        value += 1 << (precision - 1);
    }
    if precision > 16 {
        value >>= precision - 16;
        precision = 16;
    }
    let (from, to) = ((1i64 << precision) - 1, (1i64 << bits) - 1);
    let value = value.clamp(0, from);
    if from == to { value as u16 } else { ((value * to + from / 2) / from) as u16 }
}

impl Jpeg2000Decoder {
    /// Opens a file.
    ///
    /// # Errors
    ///
    /// [`Error::BadImage`] for a stream that starts with neither a JP2 signature nor a codestream, or that
    /// the library does not parse; or the error of the stream.
    pub fn new(mut source: Box<dyn Source>) -> Result<Self> {
        let length = source.seek(SeekFrom::End(0)).map_err(Error::from_read)?;
        let mut start = [0u8; 12];
        source.seek(SeekFrom::Start(0)).map_err(Error::from_read)?;
        let mut filled = 0;
        while filled < start.len() {
            match source.read(&mut start[filled..]).map_err(Error::from_read)? {
                0 => break,
                count => filled += count,
            }
        }
        let codec = if start == SIGNATURE {
            OPJ_CODEC_JP2
        } else if start[..4] == CODESTREAM {
            OPJ_CODEC_J2K
        } else {
            return Err(Error::bad_image("the stream holds neither a JP2 file nor a JPEG 2000 codestream"));
        };
        let mut decoder = Self {
            input: Box::new(Io { base: 0, error: None, inner: source }),
            length,
            codec,
            container: ContainerInfo { frame_count: 1, animation: None },
            width: 0,
            height: 0,
            kind: Kind::Gray,
            ycc: false,
            components: 0,
            deep: false,
            scaling: Scaling::None,
            tile_height: 0,
            icc: None,
            extras: Extras::default(),
        };
        decoder.read_header()?;
        if codec == OPJ_CODEC_JP2 {
            decoder.extras = read_extras(&mut *decoder.input.inner, length);
        }
        // A palette turns the one component of the codestream into the columns of its entries, which the
        // library does while it decodes
        if let Some((columns, deep)) = decoder.extras.palette.filter(|_| decoder.components == 1) {
            decoder.kind = match columns {
                1 => Kind::Gray,
                2 => Kind::GrayAlpha,
                3 => Kind::Rgb,
                _ => Kind::Rgba,
            };
            (decoder.components, decoder.deep, decoder.ycc) = (columns.min(4), deep, false);
        }
        // A profile says what four components are when the file does not
        let inks = decoder.icc.as_deref().is_some_and(|icc| icc.get(16..20) == Some(b"CMYK"));
        if inks && decoder.components >= 4 {
            decoder.kind = Kind::Cmyk;
        }
        Ok(decoder)
    }

    /// Makes the error of a call of the library that failed.
    fn failure(&mut self, codec: &mut Codec, doing: &str) -> Error {
        match self.input.error.take() {
            Some(error) => Error::from_read(error),
            None => Error::bad_image(format!("OpenJPEG: {}", codec.message(doing))),
        }
    }

    /// Starts over on the file and reads its header, to decode at the size divided by `2^shift`.
    fn begin(&mut self, shift: u32) -> Result<(Codec, Stream, Image)> {
        self.input.error = None;
        self.input.inner.seek(SeekFrom::Start(0)).map_err(Error::from_read)?;
        // SAFETY: the input is on the heap and outlives the stream, which is dropped before this decoder
        // is used for anything else; the parameters are plain data that the library fills in.
        unsafe {
            let stream = Stream::input(&raw mut *self.input, self.length)?;
            let mut codec = Codec::new(opj_create_decompress(self.codec))?;
            let mut parameters: opj_dparameters_t = std::mem::zeroed();
            opj_set_default_decoder_parameters(&mut parameters);
            parameters.cp_reduce = shift;
            if opj_setup_decoder(codec.raw, &mut parameters) == 0 {
                return Err(self.failure(&mut codec, "the decoder cannot be set up"));
            }
            // A file that is cut short gives the part of the image that is there
            opj_decoder_set_strict_mode(codec.raw, OPJ_FALSE as OPJ_BOOL);
            let threads = Settings::get().threads;
            if threads > 1 {
                opj_codec_set_threads(codec.raw, threads as i32);
            }
            let mut image = Image(std::ptr::null_mut());
            if opj_read_header(stream.0, codec.raw, &mut image.0) == 0 || image.0.is_null() {
                return Err(self.failure(&mut codec, "the header cannot be read"));
            }
            Ok((codec, stream, image))
        }
    }

    fn read_header(&mut self) -> Result<()> {
        let (codec, _stream, image) = self.begin(0)?;
        // SAFETY: the library returned a valid image with `numcomps` components, and the information on the
        // codestream, when there is any, is valid until it is destroyed here.
        unsafe {
            let header = &*image.0;
            let components = std::slice::from_raw_parts(header.comps, header.numcomps as usize);
            let (Some(width), Some(height)) =
                (header.x1.checked_sub(header.x0), header.y1.checked_sub(header.y0))
            else {
                return Err(Error::bad_image("a JPEG 2000 image of a negative size"));
            };
            if width == 0 || height == 0 || components.is_empty() {
                return Err(Error::bad_image("a JPEG 2000 image without pixels"));
            }
            (self.width, self.height, self.components) = (width, height, components.len());
            self.deep = components.iter().any(|component| component.prec > 8);
            self.kind = match components.len() {
                1 => Kind::Gray,
                2 => Kind::GrayAlpha,
                3 => Kind::Rgb,
                _ if header.color_space == OPJ_CLRSPC_CMYK => Kind::Cmyk,
                _ => Kind::Rgba,
            };
            let subsampled = components.len() >= 3 && (components[1].dx > 1 || components[1].dy > 1);
            self.ycc = components.len() >= 3
                && (matches!(header.color_space, OPJ_CLRSPC_SYCC | OPJ_CLRSPC_EYCC)
                    || (header.color_space <= OPJ_CLRSPC_UNSPECIFIED && subsampled));
            if header.icc_profile_len > 0 && !header.icc_profile_buf.is_null() {
                let icc = std::slice::from_raw_parts(header.icc_profile_buf, header.icc_profile_len as usize);
                self.icc = Some(icc.to_vec());
            }
            let mut information = opj_get_cstr_info(codec.raw);
            if !information.is_null() {
                let codestream = &*information;
                self.tile_height = codestream.tdy;
                let tile = &codestream.m_default_tile_info;
                let levels =
                    if tile.tccp_info.is_null() { 1 } else { (*tile.tccp_info).numresolutions.max(1) };
                // Only an image that starts at the origin of its grid is halved where its sizes say
                let mut shift =
                    if header.x0 == 0 && header.y0 == 0 { (levels - 1).min(MAX_SHIFT) } else { 0 };
                while shift > 0 && (width >> shift == 0 || height >> shift == 0) {
                    shift -= 1;
                }
                self.scaling =
                    if shift > 0 { Scaling::PowersOfTwo { max_shift: shift as u8 } } else { Scaling::None };
                opj_destroy_cstr_info(&mut information);
            }
        }
        Ok(())
    }

    fn formats(&self) -> Vec<PixelFormat> {
        use PixelFormat as P;
        let (shallow, deep): (&[P], &[P]) = match self.kind {
            Kind::Gray => {
                (&[P::Gray8, P::Bgr24, P::Rgb24, P::Bgra32, P::Rgba32], &[P::Gray16, P::Rgb48, P::Rgba64])
            }
            Kind::Rgb => (&[P::Bgr24, P::Rgb24, P::Bgra32, P::Rgba32], &[P::Rgb48, P::Rgba64]),
            Kind::GrayAlpha | Kind::Rgba => {
                (&[P::Bgra32, P::Rgba32, P::Bgr24, P::Rgb24], &[P::Rgba64, P::Rgb48])
            }
            Kind::Cmyk => (&[P::Cmyk32], &[P::Cmyk64]),
        };
        if self.deep { [deep, shallow].concat() } else { [shallow, deep].concat() }
    }

    /// Decodes rows `rows` of a rectangle of the frame at the size divided by `2^shift`, and writes them to
    /// `out`, whose first row is the first of them.
    fn decode_strip(
        &mut self,
        shift: u32,
        size: (u32, u32),
        rect: Rect,
        format: PixelFormat,
        out: &mut [u8],
        stride: usize,
    ) -> Result<()> {
        let (mut codec, stream, image) = self.begin(shift)?;
        // SAFETY: the codec, the stream and the image belong together and are valid; after decoding, each
        // component has `w * h` samples.
        unsafe {
            if rect != Rect::full(size.0, size.1) {
                let header = &*image.0;
                let edge = |position: u32, origin: u32, limit: u32| {
                    let full = (u64::from(position) << shift) + u64::from(origin);
                    full.min(u64::from(limit)) as i32
                };
                let set = opj_set_decode_area(
                    codec.raw,
                    image.0,
                    edge(rect.x, header.x0, header.x1),
                    edge(rect.y, header.y0, header.y1),
                    edge(rect.x + rect.width, header.x0, header.x1),
                    edge(rect.y + rect.height, header.y0, header.y1),
                );
                if set == 0 {
                    return Err(self.failure(&mut codec, "the area cannot be selected"));
                }
            }
            if opj_decode(codec.raw, stream.0, image.0) == 0 {
                return Err(self.failure(&mut codec, "the image cannot be decoded"));
            }
            // A read that failed is the end of the file to the library, which decodes what it has: that is
            // right for a file that ends early, and no picture when the stream failed
            if let Some(error) = self.input.error.take() {
                return Err(Error::from_read(error));
            }
            // What is wrong with the end of a file does not take away the pixels before it
            opj_end_decompress(codec.raw, stream.0);
            self.input.error = None;
            let decoded = &*image.0;
            let components = std::slice::from_raw_parts(decoded.comps, decoded.numcomps as usize);
            self.pack(components, rect, format, out, stride)
        }
    }

    /// Makes pixels of the planes of samples the library decoded for a rectangle.
    ///
    /// # Safety
    ///
    /// Each component has `w * h` samples at `data`, or a null `data`.
    unsafe fn pack(
        &self,
        components: &[opj_image_comp_t],
        rect: Rect,
        format: PixelFormat,
        out: &mut [u8],
        stride: usize,
    ) -> Result<()> {
        let (width, height) = (rect.width as usize, rect.height as usize);
        let bits = if format.sample() == Sample::U16 { 16 } else { 8 };
        // The components that make a pixel, in the order gray or red, green, blue, then alpha, or the inks
        let used: &[usize] = match self.kind {
            Kind::Gray => &[0],
            Kind::GrayAlpha => &[0, 1],
            Kind::Rgb => &[0, 1, 2],
            Kind::Rgba | Kind::Cmyk => &[0, 1, 2, 3],
        };
        let mut planes = Vec::with_capacity(used.len());
        for &index in used {
            let Some(component) = components.get(index).filter(|component| !component.data.is_null()) else {
                return Err(Error::bad_image("OpenJPEG decoded fewer components than the image has"));
            };
            let (w, h) = (component.w as usize, component.h as usize);
            if w == 0 || h == 0 || w > width || h > height {
                return Err(Error::bad_image("OpenJPEG decoded another area than the one asked for"));
            }
            // SAFETY: the caller vouches for the samples.
            planes.push((
                unsafe { std::slice::from_raw_parts(component.data, w * h) },
                w,
                h,
                component.prec,
                component.sgnd != 0,
            ));
        }
        let half = 1i32 << (bits - 1);
        let top = (1i32 << bits) - 1;
        let mut line = vec![[0u16; 4]; width];
        let row_bytes = format.row_bytes(rect.width);
        for (y, target) in out.chunks_mut(stride).take(height).enumerate() {
            for (channel, &(samples, w, h, precision, signed)) in planes.iter().enumerate() {
                // A component with fewer samples than the image has pixels is spread over them
                let row = &samples[(y * h / height) * w..][..w];
                if w == width {
                    for (pixel, &sample) in line.iter_mut().zip(row) {
                        pixel[channel] = scale(sample, precision, signed, bits);
                    }
                } else {
                    for (x, pixel) in line.iter_mut().enumerate() {
                        pixel[channel] = scale(row[x * w / width], precision, signed, bits);
                    }
                }
            }
            if self.ycc {
                for pixel in &mut line {
                    let (luma, blue, red) = (
                        f32::from(pixel[0]),
                        f32::from(pixel[1]) - half as f32,
                        f32::from(pixel[2]) - half as f32,
                    );
                    let clamp = |value: f32| (value.round() as i32).clamp(0, top) as u16;
                    pixel[0] = clamp(luma + 1.402 * red);
                    pixel[1] = clamp(luma - 0.344_136 * blue - 0.714_136 * red);
                    pixel[2] = clamp(luma + 1.772 * blue);
                }
            }
            let target = &mut target[..row_bytes];
            let opaque = top as u16;
            // What a pixel is in the order red, green, blue, alpha, whatever the file stores
            let rgba = |pixel: &[u16; 4]| match self.kind {
                Kind::Gray => [pixel[0], pixel[0], pixel[0], opaque],
                Kind::GrayAlpha => [pixel[0], pixel[0], pixel[0], pixel[1]],
                Kind::Rgb => [pixel[0], pixel[1], pixel[2], opaque],
                Kind::Rgba | Kind::Cmyk => *pixel,
            };
            match format {
                PixelFormat::Gray8 => line.iter().zip(target).for_each(|(pixel, out)| *out = pixel[0] as u8),
                PixelFormat::Gray16 => {
                    line.iter().enumerate().for_each(|(x, pixel)| write_u16(target, x, pixel[0]))
                }
                PixelFormat::Bgr24
                | PixelFormat::Rgb24
                | PixelFormat::Bgra32
                | PixelFormat::Rgba32
                | PixelFormat::Cmyk32 => {
                    let size = format.bytes_per_pixel();
                    let order: [usize; 4] = if matches!(format, PixelFormat::Bgr24 | PixelFormat::Bgra32) {
                        [2, 1, 0, 3]
                    } else {
                        [0, 1, 2, 3]
                    };
                    for (pixel, out) in line.iter().zip(target.chunks_exact_mut(size)) {
                        let pixel = rgba(pixel);
                        for (byte, &channel) in out.iter_mut().zip(&order) {
                            *byte = pixel[channel] as u8;
                        }
                    }
                }
                PixelFormat::Rgb48 | PixelFormat::Rgba64 | PixelFormat::Cmyk64 => {
                    let channels = format.channels() as usize;
                    for (x, pixel) in line.iter().enumerate() {
                        let pixel = rgba(pixel);
                        for (channel, &sample) in pixel.iter().take(channels).enumerate() {
                            write_u16(target, x * channels + channel, sample);
                        }
                    }
                }
                _ => return Err(Error::UnsupportedPixelFormat),
            }
        }
        Ok(())
    }
}

impl Decoder for Jpeg2000Decoder {
    fn container(&self) -> &ContainerInfo {
        &self.container
    }

    fn frame_info(&mut self, index: u32) -> Result<FrameInfo> {
        if index != 0 {
            return Err(Error::FrameMissing(index));
        }
        let formats = self.formats();
        Ok(FrameInfo {
            width: self.width,
            height: self.height,
            format: formats[0],
            formats,
            dpi: self.extras.dpi.unwrap_or((96.0, 96.0)),
            scaling: self.scaling,
            access: Access::Random,
            duration_ms: None,
        })
    }

    fn decode(&mut self, index: u32, request: &DecodeRequest, out: &mut [u8], stride: usize) -> Result<()> {
        if index != 0 {
            return Err(Error::FrameMissing(index));
        }
        let format = request.format;
        if !self.formats().contains(&format) {
            return Err(Error::UnsupportedPixelFormat);
        }
        let size = (request.scaled_width, request.scaled_height);
        let shift = if size == (self.width, self.height) {
            0
        } else {
            let shift = self.scaling.shift_for(self.width, self.height, size.0, size.1);
            u32::from(
                shift.ok_or_else(|| Error::invalid_argument("the decoder does not scale to this size"))?,
            )
        };
        let rect = request.rect;
        let row = format.row_bytes(rect.width);
        if !rect.fits(size.0, size.1) {
            return Err(Error::invalid_argument("the rectangle is not inside the frame"));
        }
        if stride < row || out.len() < stride * (rect.height as usize - 1) + row {
            return Err(Error::invalid_argument("the buffer is smaller than the rectangle"));
        }
        // The library decodes into planes of 32-bit samples: strips keep them within a budget. A strip ends
        // where a row of tiles ends when it can, so that no tile is decoded twice.
        let budget = STRIP_BUDGET.min(Settings::get().memory_limit / 4).max(1 << 20);
        let per_row = u64::from(rect.width) * self.components as u64 * 4;
        let mut rows = u32::try_from(budget / per_row.max(1)).unwrap_or(u32::MAX).clamp(1, rect.height);
        let tile = (self.tile_height >> shift).max(1);
        if rows < rect.height && tile <= rows {
            rows = rows / tile * tile;
        }
        let mut top = rect.y;
        let bottom = rect.y + rect.height;
        while top < bottom {
            let mut end = (top + rows).min(bottom);
            if end < bottom && tile <= rows {
                end = (end / tile * tile).max(top + 1);
            }
            let strip = Rect { x: rect.x, y: top, width: rect.width, height: end - top };
            let offset = (top - rect.y) as usize * stride;
            self.decode_strip(shift, size, strip, format, &mut out[offset..], stride)?;
            top = end;
        }
        Ok(())
    }

    fn metadata(&mut self, index: u32) -> Result<Metadata> {
        if index != 0 {
            return Err(Error::FrameMissing(index));
        }
        Ok(Metadata { icc: self.icc.clone(), exif: self.extras.exif.clone(), xmp: self.extras.xmp.clone() })
    }
}
