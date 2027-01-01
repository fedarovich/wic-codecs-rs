//! The encoder objects: `IWICBitmapEncoder` and the frames it hands out.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use wic_codecs_core::formats::Format;
use wic_codecs_core::{
    Alpha, ColorModel, Encoder, Error, FrameParams, Metadata, OptionSet, PixelFormat, Sample,
};
use windows::Win32::Foundation::{E_INVALIDARG, E_POINTER};
use windows::Win32::Graphics::Imaging::{
    IWICBitmapEncoder, IWICBitmapEncoder_Impl, IWICBitmapEncoderInfo, IWICBitmapFrameEncode,
    IWICBitmapFrameEncode_Impl, IWICBitmapSource, IWICColorContext, IWICMetadataBlockReader,
    IWICMetadataBlockReader_Impl, IWICMetadataBlockWriter, IWICMetadataBlockWriter_Impl,
    IWICMetadataQueryWriter, IWICMetadataReader, IWICMetadataWriter, IWICPalette,
    WICBitmapEncoderCacheOption, WICConvertBitmapSource, WICRect,
};
use windows::Win32::System::Com::StructuredStorage::IPropertyBag2;
use windows::Win32::System::Com::{IEnumUnknown, IStream};
use windows_core::{ComObject, GUID, IUnknownImpl, Interface, OutRef, Ref, implement};

use crate::error::{
    ComResult, Failure, NOT_INITIALIZED, UNSUPPORTED_OPERATION, WRONG_STATE, guard, lock, out,
};
use crate::metadata::{self, Agile, BlockEnumerator};
use crate::property_bag::{PropertyBag, read_options};
use crate::stream::StreamWriter;
use crate::util::{from_guid, imaging_factory, read_rect, rows_size, to_guid};
use crate::{backends, log};

/// The most bytes `WriteSource` pulls from a source in one piece.
const BAND_BYTES: usize = 4 << 20;

/// The file being written, shared by the encoder object and its frames.
struct Shared {
    format: &'static Format,
    state: Mutex<State>,
}

struct State {
    encoder: Box<dyn Encoder>,
    /// The number of frames created so far.
    created: u32,
    /// The number of frames committed so far.
    committed: u32,
    /// Whether the file is complete.
    finished: bool,
}

/// `IWICBitmapEncoder` of one format.
#[implement(IWICBitmapEncoder)]
pub(crate) struct BitmapEncoder {
    format: &'static Format,
    shared: Mutex<Option<Arc<Shared>>>,
}

impl BitmapEncoder {
    /// Creates the encoder of a format; it has no stream until `Initialize`.
    pub(crate) fn new(format: &'static Format) -> Self {
        log::created(format.key, "encoder");
        Self { format, shared: Mutex::new(None) }
    }

    fn shared(&self) -> ComResult<Arc<Shared>> {
        lock(&self.shared)?.clone().ok_or(Failure::Com(NOT_INITIALIZED))
    }
}

impl IWICBitmapEncoder_Impl for BitmapEncoder_Impl {
    fn Initialize(
        &self,
        pistream: Ref<IStream>,
        _cacheoption: WICBitmapEncoderCacheOption,
    ) -> windows_core::Result<()> {
        guard("IWICBitmapEncoder::Initialize", || {
            let stream = pistream.ok()?.clone();
            let mut shared = lock(&self.shared)?;
            if shared.is_some() {
                return Err(WRONG_STATE.into());
            }
            let sink = StreamWriter::new(stream).map_err(Error::StreamWrite)?;
            let encoder = backends::create_encoder(self.format.id, Box::new(sink))?;
            let state = State { encoder, created: 0, committed: 0, finished: false };
            *shared = Some(Arc::new(Shared { format: self.format, state: Mutex::new(state) }));
            Ok(())
        })
    }

    fn GetContainerFormat(&self) -> windows_core::Result<GUID> {
        Ok(to_guid(self.format.container_format()))
    }

    fn GetEncoderInfo(&self) -> windows_core::Result<IWICBitmapEncoderInfo> {
        guard("IWICBitmapEncoder::GetEncoderInfo", || {
            let factory = imaging_factory()?;
            // SAFETY: a plain call with a valid class identifier.
            let info = unsafe { factory.CreateComponentInfo(&to_guid(self.format.encoder_clsid())) }?;
            Ok(info.cast()?)
        })
    }

    fn SetColorContexts(
        &self,
        _ccount: u32,
        _ppicolorcontext: *const Option<IWICColorContext>,
    ) -> windows_core::Result<()> {
        // The color profile belongs to the frames
        Err(UNSUPPORTED_OPERATION.into())
    }

    fn SetPalette(&self, _pipalette: Ref<IWICPalette>) -> windows_core::Result<()> {
        Err(UNSUPPORTED_OPERATION.into())
    }

    fn SetThumbnail(&self, _pithumbnail: Ref<IWICBitmapSource>) -> windows_core::Result<()> {
        Err(UNSUPPORTED_OPERATION.into())
    }

    fn SetPreview(&self, _pipreview: Ref<IWICBitmapSource>) -> windows_core::Result<()> {
        Err(UNSUPPORTED_OPERATION.into())
    }

    fn CreateNewFrame(
        &self,
        ppiframeencode: OutRef<IWICBitmapFrameEncode>,
        ppiencoderoptions: OutRef<IPropertyBag2>,
    ) -> windows_core::Result<()> {
        guard("IWICBitmapEncoder::CreateNewFrame", || {
            if ppiframeencode.is_null() {
                return Err(E_POINTER.into());
            }
            let shared = self.shared()?;
            let index = {
                let mut state = lock(&shared.state)?;
                // One frame at a time: the frames go into the file in the order they are created
                if state.finished || state.created != state.committed {
                    return Err(WRONG_STATE.into());
                }
                if state.created >= 1 && !self.format.animation {
                    return Err(UNSUPPORTED_OPERATION.into());
                }
                state.created += 1;
                state.created - 1
            };
            let frame = FrameEncode {
                shared,
                index,
                state: Mutex::new(FrameState {
                    stage: Stage::Created,
                    options: OptionSet::new(self.format.options),
                    size: None,
                    dpi: None,
                    format: None,
                    metadata: Metadata::default(),
                    writers: Vec::new(),
                    rows: 0,
                    started: None,
                }),
            };
            ppiframeencode.write(Some(ComObject::new(frame).into_interface()))?;
            // The options are optional for the caller
            if !ppiencoderoptions.is_null() {
                let bag: IPropertyBag2 =
                    ComObject::new(PropertyBag::new(self.format.options)).into_interface();
                ppiencoderoptions.write(Some(bag))?;
            }
            Ok(())
        })
    }

    fn Commit(&self) -> windows_core::Result<()> {
        guard("IWICBitmapEncoder::Commit", || {
            let shared = self.shared()?;
            let mut state = lock(&shared.state)?;
            if state.finished || state.created == 0 || state.created != state.committed {
                return Err(WRONG_STATE.into());
            }
            state.encoder.finish()?;
            state.finished = true;
            Ok(())
        })
    }

    fn GetMetadataQueryWriter(&self) -> windows_core::Result<IWICMetadataQueryWriter> {
        // The metadata belongs to the frames
        Err(UNSUPPORTED_OPERATION.into())
    }
}

/// How far a frame has come.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Stage {
    /// Created; `Initialize` comes next.
    Created,
    /// Initialized; the size, the format and the metadata may be set.
    Initialized,
    /// The encoder has the description of the frame and takes rows.
    Writing,
    /// Committed.
    Committed,
}

struct FrameState {
    stage: Stage,
    options: OptionSet,
    size: Option<(u32, u32)>,
    dpi: Option<(f64, f64)>,
    format: Option<PixelFormat>,
    /// The color profile, and once the rows begin, the blocks the writers were turned into.
    metadata: Metadata,
    /// The metadata blocks the application has written so far.
    writers: Vec<Agile<IWICMetadataWriter>>,
    /// The number of rows written so far.
    rows: u32,
    /// When the first rows arrived.
    started: Option<Instant>,
}

/// A frame of the file being written.
///
/// The encoders write the metadata of a frame ahead of its pixels, so the metadata blocks and the color
/// profile are taken as they are when the first rows arrive.
#[implement(IWICBitmapFrameEncode, IWICMetadataBlockWriter)]
pub(crate) struct FrameEncode {
    shared: Arc<Shared>,
    index: u32,
    state: Mutex<FrameState>,
}

impl FrameEncode {
    /// Hands rows to the encoder, describing the frame to it first when these are the first rows.
    fn write(&self, frame: &mut FrameState, data: &[u8], stride: usize, rows: u32) -> ComResult<()> {
        let (Some((width, height)), Some(format)) = (frame.size, frame.format) else {
            return Err(WRONG_STATE.into());
        };
        if rows == 0 || rows > height - frame.rows {
            return Err(E_INVALIDARG.into());
        }
        let mut state = lock(&self.shared.state)?;
        match frame.stage {
            Stage::Initialized => {
                let FrameState { writers, metadata, .. } = &mut *frame;
                metadata::collect(writers, metadata)?;
                let params = FrameParams {
                    width,
                    height,
                    format,
                    dpi: frame.dpi.unwrap_or((96.0, 96.0)),
                    metadata: std::mem::take(&mut frame.metadata),
                };
                frame.started = Some(Instant::now());
                state.encoder.begin_frame(&params, &frame.options)?;
                frame.stage = Stage::Writing;
            }
            Stage::Writing => {}
            Stage::Created | Stage::Committed => return Err(WRONG_STATE.into()),
        }
        state.encoder.write_rows(data, stride, rows)?;
        frame.rows += rows;
        Ok(())
    }

    /// Picks the pixel format of the frame: the one asked for when the encoder takes it, or the closest.
    fn choose_format(&self, wanted: &GUID) -> PixelFormat {
        let candidates = self.shared.format.encoder_formats;
        match PixelFormat::from_guid(from_guid(wanted)) {
            Some(format) if candidates.contains(&format) => format,
            Some(format) => closest_format(format, candidates),
            // Indexed and other formats without a counterpart here may carry transparency
            None => candidates
                .iter()
                .copied()
                .find(|candidate| candidate.has_alpha() && candidate.sample() == Sample::U8)
                .unwrap_or(candidates[0]),
        }
    }
}

/// Returns the format an encoder takes that keeps the most of a format it does not take.
fn closest_format(wanted: PixelFormat, candidates: &[PixelFormat]) -> PixelFormat {
    let depth = |sample: Sample| match sample {
        Sample::Bit | Sample::Packed | Sample::U8 => 0,
        Sample::U16 | Sample::Fixed16 => 1,
        Sample::F16 => 2,
        Sample::F32 | Sample::Fixed32 => 3,
    };
    let gray = |format: PixelFormat| format.color() == ColorModel::Gray;
    let cmyk = |format: PixelFormat| format.color() == ColorModel::Cmyk;
    // Lower is better; the terms are ordered by how much is lost when they differ
    let cost = |candidate: PixelFormat| {
        let mut cost = 0u32;
        if cmyk(wanted) != cmyk(candidate) {
            cost += 1000;
        }
        if !gray(wanted) && gray(candidate) {
            cost += 500;
        }
        if wanted.has_alpha() && !candidate.has_alpha() {
            cost += 200;
        }
        let (have, need) = (depth(candidate.sample()), depth(wanted.sample()));
        cost += if have < need { 50 * (need - have) } else { 5 * (have - need) };
        if gray(wanted) && !gray(candidate) {
            cost += 4;
        }
        if !wanted.has_alpha() && candidate.has_alpha() {
            cost += 3;
        }
        if wanted.alpha() == Alpha::Premultiplied && candidate.alpha() == Alpha::Straight
            || wanted.alpha() == Alpha::Straight && candidate.alpha() == Alpha::Premultiplied
        {
            cost += 2;
        }
        if wanted.color() != candidate.color() {
            cost += 1;
        }
        cost
    };
    candidates.iter().copied().min_by_key(|&candidate| cost(candidate)).unwrap_or(candidates[0])
}

impl IWICBitmapFrameEncode_Impl for FrameEncode_Impl {
    fn Initialize(&self, piencoderoptions: Ref<IPropertyBag2>) -> windows_core::Result<()> {
        guard("IWICBitmapFrameEncode::Initialize", || {
            let mut frame = lock(&self.state)?;
            if frame.stage != Stage::Created {
                return Err(WRONG_STATE.into());
            }
            if let Some(bag) = piencoderoptions.as_ref() {
                frame.options = read_options(bag, self.shared.format.options)?;
            }
            frame.stage = Stage::Initialized;
            Ok(())
        })
    }

    fn SetSize(&self, uiwidth: u32, uiheight: u32) -> windows_core::Result<()> {
        guard("IWICBitmapFrameEncode::SetSize", || {
            let mut frame = lock(&self.state)?;
            if frame.stage != Stage::Initialized {
                return Err(WRONG_STATE.into());
            }
            if uiwidth == 0 || uiheight == 0 {
                return Err(E_INVALIDARG.into());
            }
            frame.size = Some((uiwidth, uiheight));
            Ok(())
        })
    }

    fn SetResolution(&self, dpix: f64, dpiy: f64) -> windows_core::Result<()> {
        guard("IWICBitmapFrameEncode::SetResolution", || {
            let mut frame = lock(&self.state)?;
            if frame.stage != Stage::Initialized {
                return Err(WRONG_STATE.into());
            }
            if !(dpix.is_finite() && dpiy.is_finite() && dpix > 0.0 && dpiy > 0.0) {
                return Err(E_INVALIDARG.into());
            }
            frame.dpi = Some((dpix, dpiy));
            Ok(())
        })
    }

    fn SetPixelFormat(&self, ppixelformat: *mut GUID) -> windows_core::Result<()> {
        guard("IWICBitmapFrameEncode::SetPixelFormat", || {
            // SAFETY: an in-out pointer of the method; null is refused.
            let guid = unsafe { out(ppixelformat)? };
            let mut frame = lock(&self.state)?;
            if frame.stage != Stage::Initialized {
                return Err(WRONG_STATE.into());
            }
            let format = self.choose_format(guid);
            frame.format = Some(format);
            *guid = to_guid(format.guid());
            Ok(())
        })
    }

    fn SetColorContexts(
        &self,
        ccount: u32,
        ppicolorcontext: *const Option<IWICColorContext>,
    ) -> windows_core::Result<()> {
        guard("IWICBitmapFrameEncode::SetColorContexts", || {
            let mut frame = lock(&self.state)?;
            if frame.stage != Stage::Initialized {
                return Err(WRONG_STATE.into());
            }
            // SAFETY: the contexts are the caller's, valid by the contract of the method.
            frame.metadata.icc = unsafe { metadata::read_profile(ccount, ppicolorcontext) }?;
            Ok(())
        })
    }

    fn SetPalette(&self, _pipalette: Ref<IWICPalette>) -> windows_core::Result<()> {
        Err(UNSUPPORTED_OPERATION.into())
    }

    fn SetThumbnail(&self, _pithumbnail: Ref<IWICBitmapSource>) -> windows_core::Result<()> {
        Err(UNSUPPORTED_OPERATION.into())
    }

    fn WritePixels(
        &self,
        linecount: u32,
        cbstride: u32,
        cbbuffersize: u32,
        pbpixels: *const u8,
    ) -> windows_core::Result<()> {
        guard("IWICBitmapFrameEncode::WritePixels", || {
            if pbpixels.is_null() {
                return Err(E_POINTER.into());
            }
            let mut frame = lock(&self.state)?;
            let (Some((width, _)), Some(format)) = (frame.size, frame.format) else {
                return Err(WRONG_STATE.into());
            };
            let size = rows_size(format, width, linecount, cbstride, cbbuffersize)?;
            // SAFETY: the buffer is valid for `cbbuffersize` bytes, and `size` is not more than that.
            let data = unsafe { std::slice::from_raw_parts(pbpixels, size) };
            self.write(&mut frame, data, cbstride as usize, linecount)
        })
    }

    fn WriteSource(
        &self,
        pibitmapsource: Ref<IWICBitmapSource>,
        prc: *const WICRect,
    ) -> windows_core::Result<()> {
        guard("IWICBitmapFrameEncode::WriteSource", || {
            let source = pibitmapsource.ok()?;
            let mut frame = lock(&self.state)?;
            if !matches!(frame.stage, Stage::Initialized | Stage::Writing) {
                return Err(WRONG_STATE.into());
            }
            let (mut source_width, mut source_height) = (0, 0);
            // SAFETY: plain calls with valid out-pointers.
            let source_format = unsafe {
                source.GetSize(&mut source_width, &mut source_height)?;
                source.GetPixelFormat()?
            };
            // SAFETY: the rectangle is null or the caller's, valid by the contract of WriteSource.
            let rect = unsafe { read_rect(prc, source_width, source_height) }?;
            // What the caller did not set comes from the source
            let (width, height) = *frame.size.get_or_insert((rect.width, rect.height));
            if rect.width != width || rect.height > height - frame.rows {
                return Err(E_INVALIDARG.into());
            }
            if frame.dpi.is_none() {
                let (mut x, mut y) = (0.0, 0.0);
                // SAFETY: a plain call with valid out-pointers.
                if unsafe { source.GetResolution(&mut x, &mut y) }.is_ok() && x > 0.0 && y > 0.0 {
                    frame.dpi = Some((x, y));
                }
            }
            let format = match frame.format {
                Some(format) => format,
                None => *frame.format.insert(self.choose_format(&source_format)),
            };
            let target = to_guid(format.guid());
            let converted = if source_format == target {
                source.clone()
            } else {
                // SAFETY: a plain call with a valid format and source.
                unsafe { WICConvertBitmapSource(&target, source) }?
            };
            // Bands keep the memory flat however large the image is
            let stride = format.row_bytes(width);
            let band_rows = (BAND_BYTES / stride.max(1)).clamp(1, rect.height as usize) as u32;
            let mut band = wic_codecs_core::try_zeroed(stride * band_rows as usize)?;
            let mut row = 0;
            while row < rect.height {
                let rows = band_rows.min(rect.height - row);
                let part = WICRect {
                    X: rect.x as i32,
                    Y: (rect.y + row) as i32,
                    Width: rect.width as i32,
                    Height: rows as i32,
                };
                let size = stride * rows as usize;
                // SAFETY: the band is valid for writes of `size` bytes.
                unsafe { converted.CopyPixels(&part, stride as u32, &mut band[..size]) }?;
                self.write(&mut frame, &band[..size], stride, rows)?;
                row += rows;
            }
            Ok(())
        })
    }

    fn Commit(&self) -> windows_core::Result<()> {
        guard("IWICBitmapFrameEncode::Commit", || {
            let mut frame = lock(&self.state)?;
            let (Some((width, height)), Some(format)) = (frame.size, frame.format) else {
                return Err(WRONG_STATE.into());
            };
            if frame.stage != Stage::Writing || frame.rows != height {
                return Err(WRONG_STATE.into());
            }
            let mut state = lock(&self.shared.state)?;
            state.encoder.end_frame()?;
            state.committed += 1;
            frame.stage = Stage::Committed;
            let elapsed = frame.started.map_or(0, |started| started.elapsed().as_micros() as u64);
            log::encoded(self.shared.format.key, self.index, width, height, format.wic_name(), elapsed);
            Ok(())
        })
    }

    fn GetMetadataQueryWriter(&self) -> windows_core::Result<IWICMetadataQueryWriter> {
        guard("IWICBitmapFrameEncode::GetMetadataQueryWriter", || {
            if lock(&self.state)?.stage != Stage::Initialized {
                return Err(WRONG_STATE.into());
            }
            let blocks = self.to_interface::<IWICMetadataBlockWriter>();
            // SAFETY: a plain call with a valid block writer.
            Ok(unsafe { metadata::component_factory()?.CreateQueryWriterFromBlockWriter(&blocks) }?)
        })
    }
}

impl FrameEncode {
    /// Changes the blocks of the frame, which is possible until its rows begin.
    fn edit<T>(
        &self,
        change: impl FnOnce(&mut Vec<Agile<IWICMetadataWriter>>) -> ComResult<T>,
    ) -> ComResult<T> {
        let mut frame = lock(&self.state)?;
        if frame.stage != Stage::Initialized {
            return Err(WRONG_STATE.into());
        }
        change(&mut frame.writers)
    }
}

impl IWICMetadataBlockReader_Impl for FrameEncode_Impl {
    fn GetContainerFormat(&self) -> windows_core::Result<GUID> {
        Ok(metadata::block_container(self.shared.format))
    }

    fn GetCount(&self) -> windows_core::Result<u32> {
        guard("IWICMetadataBlockReader::GetCount", || Ok(lock(&self.state)?.writers.len() as u32))
    }

    fn GetReaderByIndex(&self, nindex: u32) -> windows_core::Result<IWICMetadataReader> {
        guard("IWICMetadataBlockReader::GetReaderByIndex", || {
            let frame = lock(&self.state)?;
            let Agile(writer) = frame.writers.get(nindex as usize).ok_or(Failure::Com(E_INVALIDARG))?;
            Ok(writer.cast()?)
        })
    }

    fn GetEnumerator(&self) -> windows_core::Result<IEnumUnknown> {
        guard("IWICMetadataBlockReader::GetEnumerator", || {
            BlockEnumerator::create(&lock(&self.state)?.writers)
        })
    }
}

impl IWICMetadataBlockWriter_Impl for FrameEncode_Impl {
    fn InitializeFromBlockReader(
        &self,
        pimdblockreader: Ref<IWICMetadataBlockReader>,
    ) -> windows_core::Result<()> {
        guard("IWICMetadataBlockWriter::InitializeFromBlockReader", || {
            let writers = metadata::writers_of(pimdblockreader.ok()?)?;
            self.edit(|blocks| {
                *blocks = writers;
                Ok(())
            })
        })
    }

    fn GetWriterByIndex(&self, nindex: u32) -> windows_core::Result<IWICMetadataWriter> {
        guard("IWICMetadataBlockWriter::GetWriterByIndex", || {
            let frame = lock(&self.state)?;
            let Agile(writer) = frame.writers.get(nindex as usize).ok_or(Failure::Com(E_INVALIDARG))?;
            Ok(writer.clone())
        })
    }

    fn AddWriter(&self, pimetadatawriter: Ref<IWICMetadataWriter>) -> windows_core::Result<()> {
        guard("IWICMetadataBlockWriter::AddWriter", || {
            let writer = pimetadatawriter.ok()?.clone();
            self.edit(|blocks| {
                blocks.push(Agile(writer));
                Ok(())
            })
        })
    }

    fn SetWriterByIndex(
        &self,
        nindex: u32,
        pimetadatawriter: Ref<IWICMetadataWriter>,
    ) -> windows_core::Result<()> {
        guard("IWICMetadataBlockWriter::SetWriterByIndex", || {
            let writer = pimetadatawriter.ok()?.clone();
            self.edit(|blocks| {
                *blocks.get_mut(nindex as usize).ok_or(Failure::Com(E_INVALIDARG))? = Agile(writer);
                Ok(())
            })
        })
    }

    fn RemoveWriterByIndex(&self, nindex: u32) -> windows_core::Result<()> {
        guard("IWICMetadataBlockWriter::RemoveWriterByIndex", || {
            self.edit(|blocks| {
                if nindex as usize >= blocks.len() {
                    return Err(E_INVALIDARG.into());
                }
                blocks.remove(nindex as usize);
                Ok(())
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PixelFormat as P;

    #[test]
    fn the_closest_format_keeps_what_matters_most() {
        let eight = [P::Bgra32, P::Bgr24, P::Rgba32, P::Rgb24, P::Gray8];
        assert_eq!(closest_format(P::Pbgra32, &eight), P::Bgra32);
        assert_eq!(closest_format(P::Bgr32, &eight), P::Bgr24);
        assert_eq!(closest_format(P::Rgba64, &eight), P::Rgba32);
        assert_eq!(closest_format(P::Gray16, &eight), P::Gray8);
        assert_eq!(closest_format(P::BlackWhite, &eight), P::Gray8);
        assert_eq!(closest_format(P::Bgr565, &eight), P::Bgr24);
        let deep =
            [P::Bgra32, P::Bgr24, P::Gray8, P::Rgba64, P::Rgb48, P::Gray16, P::Rgba128Float, P::Cmyk32];
        assert_eq!(closest_format(P::Prgba64, &deep), P::Rgba64);
        assert_eq!(closest_format(P::Rgb96Float, &deep), P::Rgba128Float);
        assert_eq!(closest_format(P::Rgba64Half, &deep), P::Rgba128Float);
        assert_eq!(closest_format(P::Cmyk64, &deep), P::Cmyk32);
        assert_eq!(closest_format(P::Bgr48, &deep), P::Rgb48);
    }
}
