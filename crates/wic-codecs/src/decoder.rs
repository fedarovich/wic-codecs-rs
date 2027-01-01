//! The decoder objects: `IWICBitmapDecoder` and the frames it hands out.

use std::io::{Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use wic_codecs_core::formats::Format;
use wic_codecs_core::{
    Access, DecodeRequest, Decoder, Error, FrameInfo, PixelBuffer, PixelFormat, Rect, Settings,
};
use windows::Win32::Foundation::{E_INVALIDARG, E_POINTER};
use windows::Win32::Graphics::Imaging::{
    IWICBitmapDecoder, IWICBitmapDecoder_Impl, IWICBitmapDecoderInfo, IWICBitmapFrameDecode,
    IWICBitmapFrameDecode_Impl, IWICBitmapSource, IWICBitmapSource_Impl, IWICBitmapSourceTransform,
    IWICBitmapSourceTransform_Impl, IWICColorContext, IWICMetadataBlockReader, IWICMetadataBlockReader_Impl,
    IWICMetadataQueryReader, IWICMetadataReader, IWICPalette, WICBitmapDecoderCapabilityCanDecodeAllImages,
    WICBitmapDecoderCapabilityCanDecodeThumbnail, WICBitmapDecoderCapabilityCanEnumerateMetadata,
    WICBitmapInterpolationModeFant, WICBitmapTransformOptions, WICBitmapTransformRotate0, WICDecodeOptions,
    WICRect,
};
use windows::Win32::System::Com::{IEnumUnknown, IStream};
use windows_core::{BOOL, ComObject, GUID, IUnknownImpl, Interface, Ref, implement};

use crate::error::{
    ComResult, Failure, NO_THUMBNAIL, NOT_INITIALIZED, PALETTE_UNAVAILABLE, UNSUPPORTED_OPERATION,
    WRONG_STATE, guard, lock, out,
};
use crate::metadata::{self, Agile, BlockEnumerator};
use crate::stream::StreamReader;
use crate::util::{copy_rect, from_guid, imaging_factory, read_rect, rows_size, to_guid};
use crate::{backends, log};

/// The longest side of a thumbnail.
const THUMBNAIL_SIZE: u32 = 256;

/// An opened file, shared by the decoder object and its frames.
pub(crate) struct Shared {
    format: &'static Format,
    state: Mutex<State>,
}

struct State {
    decoder: Box<dyn Decoder>,
    /// The last frame that had to be decoded as a whole to answer for a part of it.
    cache: Option<Cached>,
}

struct Cached {
    index: u32,
    width: u32,
    height: u32,
    format: PixelFormat,
    pixels: PixelBuffer,
}

impl Cached {
    fn holds(&self, index: u32, size: (u32, u32), format: PixelFormat) -> bool {
        self.index == index && (self.width, self.height) == size && self.format == format
    }
}

impl Shared {
    /// Decodes a rectangle of a frame, scaled to `size`, into `out`.
    #[allow(clippy::too_many_arguments, reason = "what to decode, and where to")]
    fn copy(
        &self,
        index: u32,
        info: &FrameInfo,
        size: (u32, u32),
        format: PixelFormat,
        rect: Rect,
        out: &mut [u8],
        stride: usize,
    ) -> ComResult<()> {
        let started = Instant::now();
        let mut state = lock(&self.state)?;
        let State { decoder, cache } = &mut *state;
        let whole = Rect::full(size.0, size.1);
        let cached = cache.as_ref().is_some_and(|cached| cached.holds(index, size, format));
        if cached || (info.access == Access::Whole && rect != whole) {
            // The format gives no cheap way to a part of a frame: decode it once and answer from the copy,
            // as an application that reads in bands will come back for the rest
            if !cached {
                *cache = None;
                let bytes = (format.row_bytes(size.0) as u64).saturating_mul(u64::from(size.1));
                if bytes > Settings::get().memory_limit {
                    // No room for a copy: a decoder that can pick the rectangle out of the frame as it
                    // decodes does that, each time anew, which is slow and works
                    let request = DecodeRequest { scaled_width: size.0, scaled_height: size.1, rect, format };
                    return match decoder.decode(index, &request, out, stride) {
                        Err(Error::InvalidArgument(_)) => Err(Error::TooLarge(format!(
                            "reading a part of this {}x{} frame takes a copy of {bytes} bytes, more than the memory limit",
                            size.0, size.1
                        ))
                        .into()),
                        result => Ok(result?),
                    };
                }
                let mut pixels = PixelBuffer::new(size.0, size.1, format)?;
                let pixel_stride = pixels.stride();
                let request =
                    DecodeRequest { scaled_width: size.0, scaled_height: size.1, rect: whole, format };
                decoder.decode(index, &request, pixels.as_bytes_mut(), pixel_stride)?;
                *cache = Some(Cached { index, width: size.0, height: size.1, format, pixels });
            }
            if let Some(cached) = cache.as_ref() {
                copy_rect(format, cached.pixels.as_bytes(), cached.pixels.stride(), rect, out, stride);
            }
        } else {
            let request = DecodeRequest { scaled_width: size.0, scaled_height: size.1, rect, format };
            decoder.decode(index, &request, out, stride)?;
        }
        log::decoded(
            self.format.key,
            index,
            rect.width,
            rect.height,
            format.wic_name(),
            started.elapsed().as_micros() as u64,
        );
        Ok(())
    }

    /// The body of every `CopyPixels`.
    ///
    /// # Safety
    ///
    /// `rect` is null or points to a rectangle, and `buffer` is valid for writes of `buffer_size` bytes.
    #[allow(clippy::too_many_arguments, reason = "the arguments of CopyPixels, plus what to copy")]
    unsafe fn copy_pixels(
        &self,
        index: u32,
        info: &FrameInfo,
        size: (u32, u32),
        format: PixelFormat,
        rect: *const WICRect,
        stride: u32,
        buffer_size: u32,
        buffer: *mut u8,
    ) -> ComResult<()> {
        if buffer.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: the caller passes null or a valid rectangle.
        let rect = unsafe { read_rect(rect, size.0, size.1) }?;
        let needed = rows_size(format, rect.width, rect.height, stride, buffer_size)?;
        // SAFETY: the buffer is valid for `buffer_size` bytes, and `needed` is not more than that.
        let out = unsafe { std::slice::from_raw_parts_mut(buffer, needed) };
        self.copy(index, info, size, format, rect, out, stride as usize)
    }
}

/// `IWICBitmapDecoder` of one format. Its metadata blocks are what the file says of itself as a whole.
#[implement(IWICBitmapDecoder, IWICMetadataBlockReader)]
pub(crate) struct BitmapDecoder {
    format: &'static Format,
    shared: Mutex<Option<Arc<Shared>>>,
}

impl BitmapDecoder {
    /// Creates the decoder of a format; it has no file until `Initialize`.
    pub(crate) fn new(format: &'static Format) -> Self {
        log::created(format.key, "decoder");
        Self { format, shared: Mutex::new(None) }
    }

    fn shared(&self) -> ComResult<Arc<Shared>> {
        lock(&self.shared)?.clone().ok_or(Failure::Com(NOT_INITIALIZED))
    }

    /// Makes the blocks of the file as a whole: how its animation plays, when it has one.
    fn blocks(&self) -> ComResult<Vec<Agile<IWICMetadataReader>>> {
        let shared = self.shared()?;
        let animation = lock(&shared.state)?.decoder.container().animation;
        Ok(metadata::container_readers(animation))
    }

    /// Returns whether the stream holds a file this decoder opens.
    fn recognizes(&self, stream: &IStream) -> bool {
        let mut reader = StreamReader::new(stream.clone());
        let mut header = [0u8; 64];
        let mut filled = 0;
        while filled < header.len() {
            match reader.read(&mut header[filled..]) {
                Ok(0) | Err(_) => break,
                Ok(read) => filled += read,
            }
        }
        if !self.format.matches(&header[..filled]) || reader.seek(SeekFrom::Start(0)).is_err() {
            return false;
        }
        // The signature is not the last word: two formats share the HEIF container, and a file may be broken
        backends::open_decoder(self.format.id, Box::new(reader)).is_ok()
    }
}

impl IWICBitmapDecoder_Impl for BitmapDecoder_Impl {
    fn QueryCapability(&self, pistream: Ref<IStream>) -> windows_core::Result<u32> {
        guard("IWICBitmapDecoder::QueryCapability", || {
            let stream = pistream.ok()?;
            let mut position = 0u64;
            // SAFETY: `position` is valid for the write of the current position.
            unsafe { stream.Seek(0, windows::Win32::System::Com::STREAM_SEEK_CUR, Some(&mut position)) }?;
            // When several decoders recognize a file, WIC keeps the one that answers the most, so everything
            // the frames do is declared
            let capability = if self.recognizes(stream) {
                (WICBitmapDecoderCapabilityCanDecodeAllImages.0
                    | WICBitmapDecoderCapabilityCanEnumerateMetadata.0
                    | WICBitmapDecoderCapabilityCanDecodeThumbnail.0) as u32
            } else {
                0
            };
            // The caller gets its stream back where it was
            // SAFETY: a plain call; no out-pointer is passed.
            unsafe { stream.Seek(position as i64, windows::Win32::System::Com::STREAM_SEEK_SET, None) }?;
            log::capability(self.format.key, capability);
            Ok(capability)
        })
    }

    fn Initialize(
        &self,
        pistream: Ref<IStream>,
        _cacheoptions: WICDecodeOptions,
    ) -> windows_core::Result<()> {
        guard("IWICBitmapDecoder::Initialize", || {
            let stream = pistream.ok()?.clone();
            let mut shared = lock(&self.shared)?;
            if shared.is_some() {
                return Err(WRONG_STATE.into());
            }
            let decoder = backends::open_decoder(self.format.id, Box::new(StreamReader::new(stream)))?;
            log::opened(self.format.key, decoder.container().frame_count);
            *shared = Some(Arc::new(Shared {
                format: self.format,
                state: Mutex::new(State { decoder, cache: None }),
            }));
            Ok(())
        })
    }

    fn GetContainerFormat(&self) -> windows_core::Result<GUID> {
        Ok(to_guid(self.format.container_format()))
    }

    fn GetDecoderInfo(&self) -> windows_core::Result<IWICBitmapDecoderInfo> {
        guard("IWICBitmapDecoder::GetDecoderInfo", || {
            let factory = imaging_factory()?;
            // SAFETY: a plain call with a valid class identifier.
            let info = unsafe { factory.CreateComponentInfo(&to_guid(self.format.decoder_clsid())) }?;
            Ok(info.cast()?)
        })
    }

    fn CopyPalette(&self, _pipalette: Ref<IWICPalette>) -> windows_core::Result<()> {
        Err(PALETTE_UNAVAILABLE.into())
    }

    fn GetMetadataQueryReader(&self) -> windows_core::Result<IWICMetadataQueryReader> {
        guard("IWICBitmapDecoder::GetMetadataQueryReader", || {
            // The metadata belongs to the frames: only an animation has something to say as a whole
            if self.blocks()?.is_empty() {
                return Err(UNSUPPORTED_OPERATION.into());
            }
            let blocks = self.to_interface::<IWICMetadataBlockReader>();
            // SAFETY: a plain call with a valid block reader.
            Ok(unsafe { metadata::component_factory()?.CreateQueryReaderFromBlockReader(&blocks) }?)
        })
    }

    fn GetPreview(&self) -> windows_core::Result<IWICBitmapSource> {
        Err(UNSUPPORTED_OPERATION.into())
    }

    fn GetColorContexts(
        &self,
        _ccount: u32,
        _ppicolorcontexts: *mut Option<IWICColorContext>,
        _pcactualcount: *mut u32,
    ) -> windows_core::Result<()> {
        // The color profile belongs to the frames
        Err(UNSUPPORTED_OPERATION.into())
    }

    fn GetThumbnail(&self) -> windows_core::Result<IWICBitmapSource> {
        // The thumbnails belong to the frames
        Err(NO_THUMBNAIL.into())
    }

    fn GetFrameCount(&self) -> windows_core::Result<u32> {
        guard("IWICBitmapDecoder::GetFrameCount", || {
            let shared = self.shared()?;
            let state = lock(&shared.state)?;
            Ok(state.decoder.container().frame_count)
        })
    }

    fn GetFrame(&self, index: u32) -> windows_core::Result<IWICBitmapFrameDecode> {
        guard("IWICBitmapDecoder::GetFrame", || {
            let shared = self.shared()?;
            let info = lock(&shared.state)?.decoder.frame_info(index)?;
            let frame = FrameDecode { shared, index, info, loaded: Mutex::new(None) };
            Ok(ComObject::new(frame).into_interface())
        })
    }
}

impl IWICMetadataBlockReader_Impl for BitmapDecoder_Impl {
    fn GetContainerFormat(&self) -> windows_core::Result<GUID> {
        Ok(metadata::block_container(self.format))
    }

    fn GetCount(&self) -> windows_core::Result<u32> {
        guard("IWICMetadataBlockReader::GetCount", || Ok(self.blocks()?.len() as u32))
    }

    fn GetReaderByIndex(&self, nindex: u32) -> windows_core::Result<IWICMetadataReader> {
        guard("IWICMetadataBlockReader::GetReaderByIndex", || {
            let blocks = self.blocks()?;
            let Agile(block) = blocks.get(nindex as usize).ok_or(Failure::Com(E_INVALIDARG))?;
            Ok(block.clone())
        })
    }

    fn GetEnumerator(&self) -> windows_core::Result<IEnumUnknown> {
        guard("IWICMetadataBlockReader::GetEnumerator", || BlockEnumerator::create(&self.blocks()?))
    }
}

/// The metadata of a frame, read when it is first asked for.
struct Loaded {
    profile: Option<Vec<u8>>,
    blocks: Vec<Agile<IWICMetadataReader>>,
}

/// A frame of an opened file.
#[implement(IWICBitmapFrameDecode, IWICBitmapSourceTransform, IWICMetadataBlockReader)]
pub(crate) struct FrameDecode {
    shared: Arc<Shared>,
    index: u32,
    info: FrameInfo,
    loaded: Mutex<Option<Arc<Loaded>>>,
}

impl FrameDecode {
    fn size(&self) -> (u32, u32) {
        (self.info.width, self.info.height)
    }

    /// Returns the metadata of the frame, which is read from the file the first time.
    fn loaded(&self) -> ComResult<Arc<Loaded>> {
        let mut loaded = lock(&self.loaded)?;
        if let Some(loaded) = loaded.as_ref() {
            return Ok(loaded.clone());
        }
        let mut found = lock(&self.shared.state)?.decoder.metadata(self.index)?;
        let blocks = metadata::frame_readers(self.shared.format, &found, self.info.duration_ms);
        let made = Arc::new(Loaded { profile: found.icc.take(), blocks });
        *loaded = Some(made.clone());
        Ok(made)
    }
}

impl IWICBitmapSource_Impl for FrameDecode_Impl {
    fn GetSize(&self, puiwidth: *mut u32, puiheight: *mut u32) -> windows_core::Result<()> {
        guard("IWICBitmapSource::GetSize", || {
            // SAFETY: out-pointers of the method; null is refused.
            unsafe {
                *out(puiwidth)? = self.info.width;
                *out(puiheight)? = self.info.height;
            }
            Ok(())
        })
    }

    fn GetPixelFormat(&self) -> windows_core::Result<GUID> {
        Ok(to_guid(self.info.format.guid()))
    }

    fn GetResolution(&self, pdpix: *mut f64, pdpiy: *mut f64) -> windows_core::Result<()> {
        guard("IWICBitmapSource::GetResolution", || {
            // SAFETY: out-pointers of the method; null is refused.
            unsafe {
                *out(pdpix)? = self.info.dpi.0;
                *out(pdpiy)? = self.info.dpi.1;
            }
            Ok(())
        })
    }

    fn CopyPalette(&self, _pipalette: Ref<IWICPalette>) -> windows_core::Result<()> {
        Err(PALETTE_UNAVAILABLE.into())
    }

    fn CopyPixels(
        &self,
        prc: *const WICRect,
        cbstride: u32,
        cbbuffersize: u32,
        pbbuffer: *mut u8,
    ) -> windows_core::Result<()> {
        guard("IWICBitmapSource::CopyPixels", || {
            // SAFETY: the rectangle and the buffer are the caller's, valid by the contract of CopyPixels.
            unsafe {
                self.shared.copy_pixels(
                    self.index,
                    &self.info,
                    self.size(),
                    self.info.format,
                    prc,
                    cbstride,
                    cbbuffersize,
                    pbbuffer,
                )
            }
        })
    }
}

impl IWICBitmapFrameDecode_Impl for FrameDecode_Impl {
    fn GetMetadataQueryReader(&self) -> windows_core::Result<IWICMetadataQueryReader> {
        guard("IWICBitmapFrameDecode::GetMetadataQueryReader", || {
            let blocks = self.to_interface::<IWICMetadataBlockReader>();
            // SAFETY: a plain call with a valid block reader.
            Ok(unsafe { metadata::component_factory()?.CreateQueryReaderFromBlockReader(&blocks) }?)
        })
    }

    fn GetColorContexts(
        &self,
        ccount: u32,
        ppicolorcontexts: *mut Option<IWICColorContext>,
        pcactualcount: *mut u32,
    ) -> windows_core::Result<()> {
        guard("IWICBitmapFrameDecode::GetColorContexts", || {
            let loaded = self.loaded()?;
            // SAFETY: the contexts and the count are the caller's, valid by the contract of the method.
            unsafe {
                metadata::write_profile(loaded.profile.as_deref(), ccount, ppicolorcontexts, pcactualcount)
            }
        })
    }

    fn GetThumbnail(&self) -> windows_core::Result<IWICBitmapSource> {
        guard("IWICBitmapFrameDecode::GetThumbnail", || {
            let (width, height) = self.size();
            let longest = width.max(height);
            if longest <= THUMBNAIL_SIZE {
                return Err(NO_THUMBNAIL.into());
            }
            // The decoder goes as far down as it can by itself; the scaler of Windows does the rest
            let fit = |side: u32| {
                ((u64::from(side) * u64::from(THUMBNAIL_SIZE)).div_ceil(u64::from(longest)) as u32).max(1)
            };
            let target = (fit(width), fit(height));
            let size = self.info.scaling.closest(width, height, target.0, target.1);
            let source: IWICBitmapSource = ComObject::new(ScaledSource {
                shared: self.shared.clone(),
                index: self.index,
                info: self.info.clone(),
                size,
            })
            .into_interface();
            if size == target {
                return Ok(source);
            }
            let factory = imaging_factory()?;
            // SAFETY: plain calls on objects of Windows with valid arguments.
            unsafe {
                let scaler = factory.CreateBitmapScaler()?;
                scaler.Initialize(&source, target.0, target.1, WICBitmapInterpolationModeFant)?;
                Ok(scaler.cast()?)
            }
        })
    }
}

impl IWICMetadataBlockReader_Impl for FrameDecode_Impl {
    fn GetContainerFormat(&self) -> windows_core::Result<GUID> {
        Ok(metadata::block_container(self.shared.format))
    }

    fn GetCount(&self) -> windows_core::Result<u32> {
        guard("IWICMetadataBlockReader::GetCount", || Ok(self.loaded()?.blocks.len() as u32))
    }

    fn GetReaderByIndex(&self, nindex: u32) -> windows_core::Result<IWICMetadataReader> {
        guard("IWICMetadataBlockReader::GetReaderByIndex", || {
            let loaded = self.loaded()?;
            let Agile(block) = loaded.blocks.get(nindex as usize).ok_or(Failure::Com(E_INVALIDARG))?;
            Ok(block.clone())
        })
    }

    fn GetEnumerator(&self) -> windows_core::Result<IEnumUnknown> {
        guard("IWICMetadataBlockReader::GetEnumerator", || BlockEnumerator::create(&self.loaded()?.blocks))
    }
}

impl IWICBitmapSourceTransform_Impl for FrameDecode_Impl {
    fn CopyPixels(
        &self,
        prc: *const WICRect,
        uiwidth: u32,
        uiheight: u32,
        pguiddstformat: *const GUID,
        dsttransform: WICBitmapTransformOptions,
        nstride: u32,
        cbbuffersize: u32,
        pbbuffer: *mut u8,
    ) -> windows_core::Result<()> {
        guard("IWICBitmapSourceTransform::CopyPixels", || {
            if dsttransform != WICBitmapTransformRotate0 {
                return Err(UNSUPPORTED_OPERATION.into());
            }
            let (width, height) = self.size();
            if !self.info.scaling.supports(width, height, uiwidth, uiheight) {
                return Err(E_INVALIDARG.into());
            }
            // SAFETY: the format is null or points to a GUID, by the contract of the method.
            let format = match unsafe { pguiddstformat.as_ref() } {
                None => self.info.format,
                Some(guid) => PixelFormat::from_guid(from_guid(guid))
                    .filter(|format| self.info.formats.contains(format))
                    .ok_or(Error::UnsupportedPixelFormat)?,
            };
            // SAFETY: the rectangle and the buffer are the caller's, valid by the contract of CopyPixels.
            unsafe {
                self.shared.copy_pixels(
                    self.index,
                    &self.info,
                    (uiwidth, uiheight),
                    format,
                    prc,
                    nstride,
                    cbbuffersize,
                    pbbuffer,
                )
            }
        })
    }

    fn GetClosestSize(&self, puiwidth: *mut u32, puiheight: *mut u32) -> windows_core::Result<()> {
        guard("IWICBitmapSourceTransform::GetClosestSize", || {
            // SAFETY: in-out pointers of the method; null is refused.
            let (width, height) = unsafe { (out(puiwidth)?, out(puiheight)?) };
            (*width, *height) = self.info.scaling.closest(self.info.width, self.info.height, *width, *height);
            Ok(())
        })
    }

    fn GetClosestPixelFormat(&self, pguiddstformat: *mut GUID) -> windows_core::Result<()> {
        guard("IWICBitmapSourceTransform::GetClosestPixelFormat", || {
            // SAFETY: an in-out pointer of the method; null is refused.
            let guid = unsafe { out(pguiddstformat)? };
            let wanted = PixelFormat::from_guid(from_guid(guid));
            if !wanted.is_some_and(|format| self.info.formats.contains(&format)) {
                *guid = to_guid(self.info.format.guid());
            }
            Ok(())
        })
    }

    fn DoesSupportTransform(&self, dsttransform: WICBitmapTransformOptions) -> windows_core::Result<BOOL> {
        Ok((dsttransform == WICBitmapTransformRotate0).into())
    }
}

/// A frame decoded to a smaller size: what a thumbnail is made of.
#[implement(IWICBitmapSource)]
struct ScaledSource {
    shared: Arc<Shared>,
    index: u32,
    info: FrameInfo,
    size: (u32, u32),
}

impl IWICBitmapSource_Impl for ScaledSource_Impl {
    fn GetSize(&self, puiwidth: *mut u32, puiheight: *mut u32) -> windows_core::Result<()> {
        guard("IWICBitmapSource::GetSize", || {
            // SAFETY: out-pointers of the method; null is refused.
            unsafe {
                *out(puiwidth)? = self.size.0;
                *out(puiheight)? = self.size.1;
            }
            Ok(())
        })
    }

    fn GetPixelFormat(&self) -> windows_core::Result<GUID> {
        Ok(to_guid(self.info.format.guid()))
    }

    fn GetResolution(&self, pdpix: *mut f64, pdpiy: *mut f64) -> windows_core::Result<()> {
        guard("IWICBitmapSource::GetResolution", || {
            // SAFETY: out-pointers of the method; null is refused.
            unsafe {
                *out(pdpix)? = self.info.dpi.0;
                *out(pdpiy)? = self.info.dpi.1;
            }
            Ok(())
        })
    }

    fn CopyPalette(&self, _pipalette: Ref<IWICPalette>) -> windows_core::Result<()> {
        Err(PALETTE_UNAVAILABLE.into())
    }

    fn CopyPixels(
        &self,
        prc: *const WICRect,
        cbstride: u32,
        cbbuffersize: u32,
        pbbuffer: *mut u8,
    ) -> windows_core::Result<()> {
        guard("IWICBitmapSource::CopyPixels", || {
            // SAFETY: the rectangle and the buffer are the caller's, valid by the contract of CopyPixels.
            unsafe {
                self.shared.copy_pixels(
                    self.index,
                    &self.info,
                    self.size,
                    self.info.format,
                    prc,
                    cbstride,
                    cbbuffersize,
                    pbbuffer,
                )
            }
        })
    }
}
