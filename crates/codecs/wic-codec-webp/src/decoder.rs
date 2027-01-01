//! The WebP decoder.

use std::io::SeekFrom;

use webp_sys::*;
use wic_codecs_core::convert::{drop_4_to_3, premultiply_8, swap_red_blue_8};
use wic_codecs_core::{
    Access, AnimationInfo, ContainerInfo, DecodeRequest, Decoder, Error, FrameInfo, Metadata, PixelFormat,
    Rect, Result, Scaling, Settings, Source, checked_image_size, try_zeroed,
};

/// The animation decoder of the library and where it stands.
struct Animation {
    decoder: *mut WebPAnimDecoder,
    /// The index of the frame the next call of `WebPAnimDecoderGetNext` returns.
    next: u32,
    /// The canvas the library returned last, with the frame `next - 1` on it: BGRA, valid until the next call.
    canvas: *const u8,
}

/// A decoder of one WebP file.
pub struct WebpDecoder {
    /// The file. The demuxer and the animation decoder point into it, so it is never changed.
    data: Vec<u8>,
    demuxer: *mut WebPDemuxer,
    animation: Option<Animation>,
    container: ContainerInfo,
    width: u32,
    height: u32,
    has_alpha: bool,
    /// The time each frame of an animation is shown, in milliseconds.
    durations: Vec<u32>,
    metadata: Metadata,
}

// SAFETY: the pointers are to objects of the library that this decoder alone owns and to the file it owns;
// the decoder is used by one thread at a time.
unsafe impl Send for WebpDecoder {}

impl Drop for WebpDecoder {
    fn drop(&mut self) {
        // SAFETY: the objects were created by the library and are deleted once; the file outlives them.
        unsafe {
            if let Some(animation) = self.animation.take() {
                WebPAnimDecoderDelete(animation.decoder);
            }
            WebPDemuxDelete(self.demuxer);
        }
    }
}

fn status_error(status: VP8StatusCode) -> Error {
    match status {
        VP8_STATUS_OUT_OF_MEMORY => Error::OutOfMemory("libwebp ran out of memory".into()),
        VP8_STATUS_INVALID_PARAM => Error::Internal("libwebp refused the decoding parameters".into()),
        VP8_STATUS_UNSUPPORTED_FEATURE => Error::unsupported("a WebP feature libwebp does not decode"),
        _ => Error::bad_image("libwebp: the bitstream is damaged or incomplete"),
    }
}

impl WebpDecoder {
    /// Opens a file.
    ///
    /// # Errors
    ///
    /// [`Error::BadImage`] for a file the library does not parse, [`Error::TooLarge`] for a file beyond the
    /// memory limit, or the error of the stream.
    pub fn new(mut source: Box<dyn Source>) -> Result<Self> {
        let length = source.seek(SeekFrom::End(0)).map_err(Error::from_read)?;
        // The format itself ends at 4 GiB
        if length > Settings::get().memory_limit.min(u64::from(u32::MAX)) {
            return Err(Error::TooLarge(format!("a WebP file of {length} bytes")));
        }
        let mut data = try_zeroed(length as usize)?;
        source.seek(SeekFrom::Start(0)).map_err(Error::from_read)?;
        source.read_exact(&mut data).map_err(Error::from_read)?;
        drop(source);

        let view = WebPData { bytes: data.as_ptr(), size: data.len() };
        // SAFETY: the view covers the file, which lives as long as the demuxer.
        let demuxer =
            unsafe { WebPDemuxInternal(&view, 0, core::ptr::null_mut(), WEBP_DEMUX_ABI_VERSION as i32) };
        if demuxer.is_null() {
            return Err(Error::bad_image("libwebp: not a WebP file, or one cut short"));
        }
        let mut decoder = Self {
            data,
            demuxer,
            animation: None,
            container: ContainerInfo { frame_count: 1, animation: None },
            width: 0,
            height: 0,
            has_alpha: false,
            durations: Vec::new(),
            metadata: Metadata::default(),
        };
        // SAFETY: the demuxer is valid.
        let feature = |feature| unsafe { WebPDemuxGetI(decoder.demuxer, feature) };
        let flags = feature(WEBP_FF_FORMAT_FLAGS);
        let frame_count = feature(WEBP_FF_FRAME_COUNT);
        let loop_count = feature(WEBP_FF_LOOP_COUNT);
        (decoder.width, decoder.height) = (feature(WEBP_FF_CANVAS_WIDTH), feature(WEBP_FF_CANVAS_HEIGHT));
        if decoder.width == 0 || decoder.height == 0 || frame_count == 0 {
            return Err(Error::bad_image("a WebP file without an image"));
        }
        if flags & ANIMATION_FLAG as u32 != 0 {
            decoder.container = ContainerInfo { frame_count, animation: Some(AnimationInfo { loop_count }) };
            decoder.has_alpha = true;
            decoder.read_durations();
        } else {
            let mut features = WebPBitstreamFeatures::default();
            // SAFETY: the pointer and size describe the file; the structure is valid for writes.
            let status = unsafe {
                WebPGetFeaturesInternal(
                    decoder.data.as_ptr(),
                    decoder.data.len(),
                    &mut features,
                    WEBP_DECODER_ABI_VERSION as i32,
                )
            };
            if status != VP8_STATUS_OK {
                return Err(status_error(status));
            }
            decoder.has_alpha = features.has_alpha != 0;
        }
        decoder.metadata = Metadata {
            icc: decoder.chunk(c"ICCP"),
            // Some writers put the JPEG prefix in front of the TIFF structure
            exif: decoder.chunk(c"EXIF").map(|exif| match exif.strip_prefix(b"Exif\0\0") {
                Some(tiff) => tiff.to_vec(),
                None => exif,
            }),
            xmp: decoder.chunk(c"XMP "),
        };
        Ok(decoder)
    }

    fn read_durations(&mut self) {
        let mut iterator = WebPIterator::default();
        // SAFETY: the demuxer is valid, frames are numbered from 1, and the iterator is released.
        unsafe {
            if WebPDemuxGetFrame(self.demuxer, 1, &mut iterator) != 0 {
                loop {
                    self.durations.push(iterator.duration.max(0) as u32);
                    if WebPDemuxNextFrame(&mut iterator) == 0 {
                        break;
                    }
                }
            }
            WebPDemuxReleaseIterator(&mut iterator);
        }
    }

    fn chunk(&self, fourcc: &core::ffi::CStr) -> Option<Vec<u8>> {
        let mut iterator = WebPChunkIterator::default();
        // SAFETY: the demuxer is valid, chunks are numbered from 1, the chunk points into the file, and the
        // iterator is released.
        unsafe {
            let found = WebPDemuxGetChunk(self.demuxer, fourcc.as_ptr(), 1, &mut iterator) != 0;
            let chunk = (found && !iterator.chunk.bytes.is_null())
                .then(|| std::slice::from_raw_parts(iterator.chunk.bytes, iterator.chunk.size).to_vec());
            WebPDemuxReleaseChunkIterator(&mut iterator);
            chunk.filter(|chunk| !chunk.is_empty())
        }
    }

    fn info(&self, index: u32) -> FrameInfo {
        use PixelFormat as P;
        let animated = self.container.animation.is_some();
        let formats: &[P] = if self.has_alpha {
            &[P::Bgra32, P::Rgba32, P::Pbgra32, P::Prgba32, P::Bgr24, P::Rgb24]
        } else {
            &[P::Bgr24, P::Rgb24, P::Bgra32, P::Rgba32, P::Pbgra32, P::Prgba32]
        };
        FrameInfo {
            width: self.width,
            height: self.height,
            format: formats[0],
            formats: formats.to_vec(),
            dpi: (96.0, 96.0),
            // The frames of an animation are drawn onto each other at their own size
            scaling: if animated { Scaling::None } else { Scaling::Any },
            access: Access::Whole,
            duration_ms: animated.then(|| self.durations.get(index as usize).copied().unwrap_or(0)),
        }
    }

    fn decode_still(&self, request: &DecodeRequest, out: &mut [u8], stride: usize) -> Result<()> {
        let mut config = WebPDecoderConfig::default();
        // SAFETY: the structure is valid for the library to initialize.
        if unsafe { WebPInitDecoderConfigInternal(&mut config, WEBP_DECODER_ABI_VERSION as i32) } == 0 {
            return Err(Error::Internal("libwebp has another version than its declarations".into()));
        }
        config.output.colorspace = match request.format {
            PixelFormat::Bgra32 => MODE_BGRA,
            PixelFormat::Rgba32 => MODE_RGBA,
            PixelFormat::Pbgra32 => MODE_bgrA,
            PixelFormat::Prgba32 => MODE_rgbA,
            PixelFormat::Bgr24 => MODE_BGR,
            PixelFormat::Rgb24 => MODE_RGB,
            _ => return Err(Error::UnsupportedPixelFormat),
        };
        config.output.is_external_memory = 1;
        config.output.u.RGBA =
            WebPRGBABuffer { rgba: out.as_mut_ptr(), stride: stride as i32, size: out.len() };
        if (request.scaled_width, request.scaled_height) != (self.width, self.height) {
            config.options.use_scaling = 1;
            config.options.scaled_width = request.scaled_width as i32;
            config.options.scaled_height = request.scaled_height as i32;
        }
        config.options.use_threads = i32::from(Settings::get().threads > 1);
        // SAFETY: the input is the file; the output is the buffer of the caller with its real size, which
        // the library checks against the size of the image.
        let status = unsafe { WebPDecode(self.data.as_ptr(), self.data.len(), &mut config) };
        if status == VP8_STATUS_OK { Ok(()) } else { Err(status_error(status)) }
    }

    /// Draws the frames of the animation up to `index` and returns the canvas: BGRA, rows without padding.
    fn canvas(&mut self, index: u32) -> Result<&[u8]> {
        if self.animation.is_none() {
            // The library allocates the canvas, at the size the file claims, when its decoder is created
            checked_image_size(self.width, self.height, PixelFormat::Bgra32)?;
            let mut options = WebPAnimDecoderOptions::default();
            let view = WebPData { bytes: self.data.as_ptr(), size: self.data.len() };
            // SAFETY: the options are initialized by the library before use; the view covers the file, which
            // lives as long as the animation decoder.
            let decoder = unsafe {
                if WebPAnimDecoderOptionsInitInternal(&mut options, WEBP_DEMUX_ABI_VERSION as i32) == 0 {
                    return Err(Error::Internal("libwebp has another version than its declarations".into()));
                }
                options.color_mode = MODE_BGRA;
                options.use_threads = i32::from(Settings::get().threads > 1);
                WebPAnimDecoderNewInternal(&view, &options, WEBP_DEMUX_ABI_VERSION as i32)
            };
            if decoder.is_null() {
                return Err(Error::bad_image("libwebp: the animation cannot be decoded"));
            }
            self.animation = Some(Animation { decoder, next: 0, canvas: core::ptr::null() });
        }
        let Some(animation) = &mut self.animation else { unreachable!("created above") };
        if animation.next > index + 1 || animation.canvas.is_null() && animation.next > 0 {
            // Each frame is drawn onto the one before it: going back means starting over
            // SAFETY: the decoder is valid.
            unsafe { WebPAnimDecoderReset(animation.decoder) };
            animation.next = 0;
            animation.canvas = core::ptr::null();
        }
        while animation.next <= index {
            let mut canvas = core::ptr::null_mut();
            let mut timestamp = 0;
            animation.canvas = core::ptr::null();
            // SAFETY: the decoder is valid and the out-pointers are valid for writes.
            if unsafe { WebPAnimDecoderGetNext(animation.decoder, &mut canvas, &mut timestamp) } == 0 {
                return Err(Error::bad_image(format!("libwebp: frame {} cannot be decoded", animation.next)));
            }
            animation.canvas = canvas;
            animation.next += 1;
        }
        // SAFETY: the canvas is the one of the library, as large as the canvas of the file with four bytes
        // a pixel, and stays valid until the next call into the animation decoder, which needs `&mut self`.
        Ok(unsafe {
            std::slice::from_raw_parts(animation.canvas, self.width as usize * self.height as usize * 4)
        })
    }

    fn decode_animated(
        &mut self,
        index: u32,
        request: &DecodeRequest,
        out: &mut [u8],
        stride: usize,
    ) -> Result<()> {
        let (width, format) = (self.width as usize, request.format);
        let canvas = self.canvas(index)?;
        let row_bytes = format.row_bytes(width as u32);
        for (line, target) in canvas.chunks_exact(width * 4).zip(out.chunks_mut(stride)) {
            let target = &mut target[..row_bytes];
            match format {
                PixelFormat::Bgra32 | PixelFormat::Pbgra32 | PixelFormat::Rgba32 | PixelFormat::Prgba32 => {
                    target.copy_from_slice(line);
                    if matches!(format, PixelFormat::Rgba32 | PixelFormat::Prgba32) {
                        swap_red_blue_8(target, 4);
                    }
                    if matches!(format, PixelFormat::Pbgra32 | PixelFormat::Prgba32) {
                        premultiply_8(target);
                    }
                }
                PixelFormat::Bgr24 => drop_4_to_3(line, target, false),
                PixelFormat::Rgb24 => drop_4_to_3(line, target, true),
                _ => return Err(Error::UnsupportedPixelFormat),
            }
        }
        Ok(())
    }
}

impl Decoder for WebpDecoder {
    fn container(&self) -> &ContainerInfo {
        &self.container
    }

    fn frame_info(&mut self, index: u32) -> Result<FrameInfo> {
        if index < self.container.frame_count {
            Ok(self.info(index))
        } else {
            Err(Error::FrameMissing(index))
        }
    }

    fn decode(&mut self, index: u32, request: &DecodeRequest, out: &mut [u8], stride: usize) -> Result<()> {
        let info = self.frame_info(index)?;
        if !info.formats.contains(&request.format) {
            return Err(Error::UnsupportedPixelFormat);
        }
        if !info.scaling.supports(info.width, info.height, request.scaled_width, request.scaled_height) {
            return Err(Error::invalid_argument("the decoder does not scale to this size"));
        }
        if request.rect != Rect::full(request.scaled_width, request.scaled_height) {
            return Err(Error::invalid_argument("the WebP decoder decodes whole frames"));
        }
        if self.container.animation.is_some() {
            self.decode_animated(index, request, out, stride)
        } else {
            self.decode_still(request, out, stride)
        }
    }

    fn metadata(&mut self, index: u32) -> Result<Metadata> {
        if index < self.container.frame_count {
            Ok(self.metadata.clone())
        } else {
            Err(Error::FrameMissing(index))
        }
    }
}
