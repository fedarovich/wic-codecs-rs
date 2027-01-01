//! Metadata through WIC.
//!
//! The codecs hand over the metadata of a frame as blocks of bytes: an EXIF structure, an XMP packet and an
//! ICC profile. Here the first two become the metadata readers and writers of Windows itself, so that
//! applications use the query paths they know:
//!
//! | Format | EXIF | XMP |
//! |---|---|---|
//! | JPEG | `/app1/ifd/...` | `/xmp/...` |
//! | every other | `/ifd/...` | `/xmp/...` |
//!
//! The profile travels as a color context. The timing of an animation is told with the names the WebP codec
//! of Windows uses, whatever the format: `/ANIM/LoopCount` on the decoder and `/ANMF/FrameDuration` on a
//! frame.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use wic_codecs_core::formats::{Format, FormatId};
use wic_codecs_core::{AnimationInfo, Metadata, tiff};
use windows::Win32::Foundation::{E_INVALIDARG, E_OUTOFMEMORY, E_POINTER, S_FALSE, S_OK};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICWebpAnimMetadataReader, CLSID_WICWebpAnmfMetadataReader, GUID_ContainerFormatJpeg,
    GUID_ContainerFormatTiff, GUID_MetadataFormatApp1, GUID_MetadataFormatIfd, GUID_MetadataFormatWebpANIM,
    GUID_MetadataFormatWebpANMF, GUID_MetadataFormatXMP, IWICColorContext, IWICComponentFactory,
    IWICEnumMetadataItem, IWICEnumMetadataItem_Impl, IWICMetadataBlockReader, IWICMetadataHandlerInfo,
    IWICMetadataReader, IWICMetadataReader_Impl, IWICMetadataWriter, IWICPersistStream,
    WICColorContextProfile, WICPersistOptionBigEndian, WICPersistOptionLittleEndian,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows::Win32::System::Com::{
    CoTaskMemAlloc, IEnumUnknown, IEnumUnknown_Impl, IStream, STREAM_SEEK_END, STREAM_SEEK_SET,
};
use windows::Win32::System::Variant::{VT_BSTR, VT_LPWSTR, VT_UI2, VT_UI4, VT_UNKNOWN};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows_core::{ComObject, GUID, HRESULT, IUnknown, Interface, PWSTR, implement};

use crate::error::{ComResult, Failure, guard, out};
use crate::log;
use crate::util::imaging_factory;

/// `WINCODEC_ERR_PROPERTYNOTFOUND`.
const PROPERTY_NOT_FOUND: HRESULT = HRESULT(0x8898_2F40_u32 as i32);

/// The tag of an XMP packet in a TIFF directory.
const XMP_TAG: u16 = 700;

/// The prefix of an EXIF structure in the APP1 segment of a JPEG file.
const EXIF_PREFIX: &[u8] = b"Exif\0\0";

/// An object of Windows that the codec keeps and hands out on whatever thread it is called on.
pub(crate) struct Agile<T>(pub(crate) T);

// SAFETY: the metadata handlers, color contexts and memory streams of Windows are free-threaded objects: they
// may be called on any thread. The codec itself only touches them under the lock of the frame that keeps them,
// and an application that gets one is bound by the rules of WIC as with any object WIC gives it.
unsafe impl<T> Send for Agile<T> {}
// SAFETY: as above.
unsafe impl<T> Sync for Agile<T> {}

/// Creates the component factory of Windows, which makes the metadata handlers.
pub(crate) fn component_factory() -> ComResult<IWICComponentFactory> {
    Ok(imaging_factory()?.cast()?)
}

/// Returns the container whose rules the blocks of a format follow: those of JPEG for JPEG, and those of
/// TIFF, which keeps a directory at the root, for every other.
pub(crate) fn block_container(format: &Format) -> GUID {
    if format.id == FormatId::Jpeg { GUID_ContainerFormatJpeg } else { GUID_ContainerFormatTiff }
}

fn memory_stream(bytes: &[u8]) -> ComResult<IStream> {
    // SAFETY: a plain call; the bytes are copied.
    unsafe { SHCreateMemStream(Some(bytes)) }.ok_or(Failure::Com(E_OUTOFMEMORY))
}

/// Reads everything a stream holds.
fn stream_bytes(stream: &IStream) -> ComResult<Vec<u8>> {
    let mut size = 0u64;
    // SAFETY: `size` is valid for the write of the position.
    unsafe {
        stream.Seek(0, STREAM_SEEK_END, Some(&mut size))?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
    }
    let size = u32::try_from(size).map_err(|_| Failure::Com(E_OUTOFMEMORY))?;
    let mut bytes = wic_codecs_core::try_zeroed(size as usize)?;
    let mut read = 0u32;
    // SAFETY: the buffer is valid for writes of `size` bytes and `read` for the count.
    unsafe { stream.Read(bytes.as_mut_ptr().cast(), size, Some(&mut read)) }.ok()?;
    bytes.truncate(read as usize);
    Ok(bytes)
}

/// Makes the reader of the first directory of an EXIF structure.
fn ifd_reader(factory: &IWICComponentFactory, exif: &[u8]) -> ComResult<IWICMetadataReader> {
    let little = match exif.get(..4) {
        Some(b"II*\0") => true,
        Some(b"MM\0*") => false,
        _ => return Err(E_INVALIDARG.into()),
    };
    let offset: [u8; 4] =
        exif.get(4..8).and_then(|bytes| bytes.try_into().ok()).ok_or(Failure::Com(E_INVALIDARG))?;
    let offset = if little { u32::from_le_bytes(offset) } else { u32::from_be_bytes(offset) };
    if offset < 8 || offset as usize > exif.len().saturating_sub(2) {
        return Err(E_INVALIDARG.into());
    }
    // The reader wants a stream that stands on the directory, and counts the offsets from where it begins
    let stream = memory_stream(exif)?;
    let order = if little { WICPersistOptionLittleEndian } else { WICPersistOptionBigEndian };
    // SAFETY: plain calls with a valid format and stream; no out-pointer is passed to `Seek`.
    unsafe {
        stream.Seek(i64::from(offset), STREAM_SEEK_SET, None)?;
        Ok(factory.CreateMetadataReader(
            &GUID_MetadataFormatIfd,
            std::ptr::null(),
            order.0 as u32,
            &stream,
        )?)
    }
}

/// Makes the reader of one kind of block from the bytes it is stored as.
fn block_reader(factory: &IWICComponentFactory, kind: &GUID, bytes: &[u8]) -> ComResult<IWICMetadataReader> {
    let stream = memory_stream(bytes)?;
    // SAFETY: a plain call with a valid format and stream.
    Ok(unsafe { factory.CreateMetadataReader(kind, std::ptr::null(), 0, &stream) }?)
}

/// Makes the readers of the metadata of a frame. A block Windows cannot read is left out: it is no reason
/// to refuse the pixels.
pub(crate) fn frame_readers(
    format: &Format,
    metadata: &Metadata,
    duration_ms: Option<u32>,
) -> Vec<Agile<IWICMetadataReader>> {
    let mut readers = Vec::new();
    let mut add = |what: &'static str, reader: ComResult<IWICMetadataReader>| match reader {
        Ok(reader) => readers.push(Agile(reader)),
        Err(Failure::Com(code)) => log::failed(what, code.0, "a metadata block was left out"),
        Err(Failure::Codec(error)) => log::failed(what, error.hresult(), &error.to_string()),
    };
    if !(metadata.exif.is_none() && metadata.xmp.is_none()) {
        match component_factory() {
            Ok(factory) => {
                if let Some(exif) = &metadata.exif {
                    let reader = if format.id == FormatId::Jpeg {
                        block_reader(&factory, &GUID_MetadataFormatApp1, &[EXIF_PREFIX, exif].concat())
                    } else {
                        ifd_reader(&factory, exif)
                    };
                    add("EXIF metadata", reader);
                }
                if let Some(xmp) = &metadata.xmp {
                    add("XMP metadata", block_reader(&factory, &GUID_MetadataFormatXMP, xmp));
                }
            }
            Err(failure) => add("metadata", Err(failure)),
        }
    }
    if let Some(duration) = duration_ms {
        let reader = ValueReader {
            format: GUID_MetadataFormatWebpANMF,
            handler: CLSID_WICWebpAnmfMetadataReader,
            items: Arc::new(vec![("FrameDuration", Number::U32(duration))]),
        };
        readers.push(Agile(ComObject::new(reader).into_interface()));
    }
    readers
}

/// Makes the readers of what a file says of itself as a whole: how often its animation plays.
pub(crate) fn container_readers(animation: Option<AnimationInfo>) -> Vec<Agile<IWICMetadataReader>> {
    let Some(animation) = animation else {
        return Vec::new();
    };
    // The name and the type are those of the WebP codec of Windows, where the count has sixteen bits
    let count = u16::try_from(animation.loop_count).unwrap_or(u16::MAX);
    let reader = ValueReader {
        format: GUID_MetadataFormatWebpANIM,
        handler: CLSID_WICWebpAnimMetadataReader,
        items: Arc::new(vec![("LoopCount", Number::U16(count))]),
    };
    vec![Agile(ComObject::new(reader).into_interface())]
}

/// Makes the writers of the blocks a block reader has, as an encoder does when an application hands it the
/// metadata of another image. A block that has no writer is left out.
pub(crate) fn writers_of(source: &IWICMetadataBlockReader) -> ComResult<Vec<Agile<IWICMetadataWriter>>> {
    let factory = component_factory()?;
    let mut writers = Vec::new();
    // SAFETY: plain calls on valid objects.
    unsafe {
        for index in 0..source.GetCount()? {
            let reader = source.GetReaderByIndex(index)?;
            match factory.CreateMetadataWriterFromReader(&reader, std::ptr::null()) {
                Ok(writer) => writers.push(Agile(writer)),
                Err(error) => log::failed("metadata", error.code().0, "a metadata block was left out"),
            }
        }
    }
    Ok(writers)
}

/// Writes a directory as an EXIF structure: a TIFF header, and the directory right behind it.
fn save_ifd(writer: &IWICMetadataWriter) -> ComResult<Vec<u8>> {
    let stream = memory_stream(b"II*\0\x08\0\0\0")?;
    let persist: IWICPersistStream = writer.cast()?;
    // SAFETY: plain calls on valid objects; the writer counts its offsets from where the stream begins.
    unsafe {
        stream.Seek(0, STREAM_SEEK_END, None)?;
        persist.SaveEx(&stream, WICPersistOptionLittleEndian.0 as u32, false)?;
    }
    stream_bytes(&stream)
}

/// Writes a block the way it is stored.
fn save(writer: &IWICMetadataWriter) -> ComResult<Vec<u8>> {
    // SAFETY: a plain call; null asks for an empty stream.
    let stream = unsafe { SHCreateMemStream(None) }.ok_or(Failure::Com(E_OUTOFMEMORY))?;
    let persist: IWICPersistStream = writer.cast()?;
    // SAFETY: a plain call on valid objects.
    unsafe { persist.SaveEx(&stream, 0, false) }?;
    stream_bytes(&stream)
}

/// Returns the directory an APP1 block holds.
fn directory_of(app1: &IWICMetadataWriter) -> ComResult<Option<IWICMetadataWriter>> {
    // SAFETY: plain calls; the values are valid for the writes and cleared after use.
    unsafe {
        for index in 0..app1.GetCount()? {
            let mut value = PROPVARIANT::default();
            app1.GetValueByIndex(index, std::ptr::null_mut(), std::ptr::null_mut(), &mut value)?;
            let nested = if value.Anonymous.Anonymous.vt == VT_UNKNOWN {
                value.Anonymous.Anonymous.Anonymous.punkVal.as_ref().and_then(|unknown| unknown.cast().ok())
            } else {
                None
            };
            let _ = PropVariantClear(&mut value);
            let nested: Option<IWICMetadataWriter> = nested;
            if let Some(writer) = nested
                && writer.GetMetadataFormat()? == GUID_MetadataFormatIfd
            {
                return Ok(Some(writer));
            }
        }
    }
    Ok(None)
}

/// Turns the blocks an application wrote into the blocks the codecs store. Blocks of other kinds than EXIF
/// and XMP have no place in the formats and are left out.
pub(crate) fn collect(writers: &[Agile<IWICMetadataWriter>], metadata: &mut Metadata) -> ComResult<()> {
    for Agile(writer) in writers {
        // SAFETY: plain calls on a valid object.
        let (kind, count) = unsafe { (writer.GetMetadataFormat()?, writer.GetCount()?) };
        if count == 0 {
            continue;
        }
        if kind == GUID_MetadataFormatIfd {
            metadata.exif = Some(save_ifd(writer)?);
        } else if kind == GUID_MetadataFormatApp1 {
            if let Some(directory) = directory_of(writer)? {
                metadata.exif = Some(save_ifd(&directory)?);
            }
        } else if kind == GUID_MetadataFormatXMP {
            metadata.xmp = Some(save(writer)?);
        }
    }
    // A TIFF file keeps its XMP packet in the directory: here it is a block of its own
    if let Some(mut directory) = metadata.exif.as_deref().and_then(tiff::Directory::from_tiff)
        && let Some(entry) = directory.remove(XMP_TAG)
    {
        if let (None, tiff::Value::Data(packet)) = (&metadata.xmp, entry.value) {
            metadata.xmp = Some(packet);
        }
        metadata.exif = (!directory.entries.is_empty()).then(|| directory.to_tiff());
    }
    Ok(())
}

/// Returns the ICC profile among color contexts.
///
/// # Safety
///
/// `contexts` is null or points to `count` color contexts.
pub(crate) unsafe fn read_profile(
    count: u32,
    contexts: *const Option<IWICColorContext>,
) -> ComResult<Option<Vec<u8>>> {
    if count == 0 {
        return Ok(None);
    }
    if contexts.is_null() {
        return Err(E_POINTER.into());
    }
    // SAFETY: the caller guarantees `count` contexts behind a pointer that is not null.
    let contexts = unsafe { std::slice::from_raw_parts(contexts, count as usize) };
    for context in contexts.iter().flatten() {
        // SAFETY: plain calls; the buffer is valid for the writes of its length.
        unsafe {
            if context.GetType()? != WICColorContextProfile {
                // A color space that is only named is that of the pixels without a profile
                continue;
            }
            let mut size = 0u32;
            // A null buffer asks for the size, which the slice of the safe wrapper cannot say
            (Interface::vtable(context).GetProfileBytes)(
                Interface::as_raw(context),
                0,
                std::ptr::null_mut(),
                &mut size,
            )
            .ok()?;
            let mut profile = wic_codecs_core::try_zeroed(size as usize)?;
            context.GetProfileBytes(&mut profile, &mut size)?;
            profile.truncate(size as usize);
            if !profile.is_empty() {
                return Ok(Some(profile));
            }
        }
    }
    Ok(None)
}

/// Answers `GetColorContexts` with the profile of a frame.
///
/// # Safety
///
/// `contexts` is null or points to `count` color contexts, and `actual` is null or valid for a write.
pub(crate) unsafe fn write_profile(
    profile: Option<&[u8]>,
    count: u32,
    contexts: *mut Option<IWICColorContext>,
    actual: *mut u32,
) -> ComResult<()> {
    // SAFETY: an out-pointer of the method; null is refused.
    let actual = unsafe { out(actual)? };
    *actual = 0;
    let Some(profile) = profile else {
        return Ok(());
    };
    *actual = 1;
    // A caller that passes no contexts asks how many there are
    if count == 0 || contexts.is_null() {
        return Ok(());
    }
    // SAFETY: the caller guarantees at least one context behind a pointer that is not null.
    let context = unsafe { (*contexts).as_ref() }.ok_or(Failure::Com(E_INVALIDARG))?;
    // SAFETY: a plain call; the profile is copied.
    unsafe { context.InitializeFromMemory(profile) }?;
    Ok(())
}

/// A number of a block the codec makes itself.
#[derive(Copy, Clone, Debug)]
enum Number {
    U16(u16),
    U32(u32),
}

/// Writes a number into a value of the caller, when the caller wants it.
///
/// # Safety
///
/// `target` is null or valid for the write of a value.
unsafe fn put_number(target: *mut PROPVARIANT, number: Number) {
    if target.is_null() {
        return;
    }
    // SAFETY: valid for the write, as the caller guarantees; the members written are those the type names.
    unsafe {
        target.write(PROPVARIANT::default());
        let inner = &mut *(*target).Anonymous.Anonymous;
        match number {
            Number::U16(value) => {
                inner.vt = VT_UI2;
                inner.Anonymous.uiVal = value;
            }
            Number::U32(value) => {
                inner.vt = VT_UI4;
                inner.Anonymous.ulVal = value;
            }
        }
    }
}

/// Writes a name into a value of the caller, when the caller wants it.
///
/// # Safety
///
/// `target` is null or valid for the write of a value.
unsafe fn put_name(target: *mut PROPVARIANT, name: &str) -> ComResult<()> {
    if target.is_null() {
        return Ok(());
    }
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: the memory is checked, and large enough for the string; the value is valid for the write, as
    // the caller guarantees, and owns the memory from here on.
    unsafe {
        let memory = CoTaskMemAlloc(wide.len() * 2).cast::<u16>();
        if memory.is_null() {
            return Err(E_OUTOFMEMORY.into());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), memory, wide.len());
        target.write(PROPVARIANT::default());
        let inner = &mut *(*target).Anonymous.Anonymous;
        inner.vt = VT_LPWSTR;
        inner.Anonymous.pwszVal = PWSTR(memory);
    }
    Ok(())
}

/// Marks a value of the caller as empty, when the caller wants it.
///
/// # Safety
///
/// `target` is null or valid for the write of a value.
unsafe fn put_nothing(target: *mut PROPVARIANT) {
    if !target.is_null() {
        // SAFETY: valid for the write, as the caller guarantees.
        unsafe { target.write(PROPVARIANT::default()) };
    }
}

/// Reads the name a caller asks for.
///
/// # Safety
///
/// `id` is null or points to a valid value.
unsafe fn name_of(id: *const PROPVARIANT) -> Option<String> {
    // SAFETY: the type of the value is read first, and then only the member it names.
    unsafe {
        let inner = &id.as_ref()?.Anonymous.Anonymous;
        if inner.vt == VT_LPWSTR {
            inner.Anonymous.pwszVal.to_string().ok()
        } else if inner.vt == VT_BSTR {
            Some(String::from_utf16_lossy(&inner.Anonymous.bstrVal))
        } else {
            None
        }
    }
}

/// A block of named numbers: what the codec itself has to say of an animation.
#[implement(IWICMetadataReader)]
struct ValueReader {
    /// The kind of block, which gives it its name in a query.
    format: GUID,
    /// The class of the reader of Windows for blocks of this kind.
    handler: GUID,
    items: Arc<Vec<(&'static str, Number)>>,
}

impl IWICMetadataReader_Impl for ValueReader_Impl {
    fn GetMetadataFormat(&self) -> windows_core::Result<GUID> {
        Ok(self.format)
    }

    fn GetMetadataHandlerInfo(&self) -> windows_core::Result<IWICMetadataHandlerInfo> {
        guard("IWICMetadataReader::GetMetadataHandlerInfo", || {
            // SAFETY: a plain call with a valid class identifier.
            let info = unsafe { imaging_factory()?.CreateComponentInfo(&self.handler) }?;
            Ok(info.cast()?)
        })
    }

    fn GetCount(&self) -> windows_core::Result<u32> {
        Ok(self.items.len() as u32)
    }

    fn GetValueByIndex(
        &self,
        nindex: u32,
        pvarschema: *mut PROPVARIANT,
        pvarid: *mut PROPVARIANT,
        pvarvalue: *mut PROPVARIANT,
    ) -> windows_core::Result<()> {
        guard("IWICMetadataReader::GetValueByIndex", || {
            let (name, number) = *self.items.get(nindex as usize).ok_or(Failure::Com(E_INVALIDARG))?;
            // SAFETY: out-pointers of the method, each null or valid for a write.
            unsafe {
                put_name(pvarid, name)?;
                put_nothing(pvarschema);
                put_number(pvarvalue, number);
            }
            Ok(())
        })
    }

    fn GetValue(
        &self,
        _pvarschema: *const PROPVARIANT,
        pvarid: *const PROPVARIANT,
        pvarvalue: *mut PROPVARIANT,
    ) -> windows_core::Result<()> {
        // A name that is not there is an answer, not a failure worth a line in the log
        // SAFETY: an in-pointer of the method, null or valid.
        let wanted = unsafe { name_of(pvarid) };
        let found =
            wanted.and_then(|wanted| self.items.iter().find(|(name, _)| name.eq_ignore_ascii_case(&wanted)));
        match found {
            Some((_, number)) => {
                // SAFETY: an out-pointer of the method, null or valid for a write.
                unsafe { put_number(pvarvalue, *number) };
                Ok(())
            }
            None => Err(PROPERTY_NOT_FOUND.into()),
        }
    }

    fn GetEnumerator(&self) -> windows_core::Result<IWICEnumMetadataItem> {
        let enumerator = ItemEnumerator { items: self.items.clone(), next: AtomicUsize::new(0) };
        Ok(ComObject::new(enumerator).into_interface())
    }
}

/// Walks the numbers of a [`ValueReader`].
#[implement(IWICEnumMetadataItem)]
struct ItemEnumerator {
    items: Arc<Vec<(&'static str, Number)>>,
    next: AtomicUsize,
}

impl IWICEnumMetadataItem_Impl for ItemEnumerator_Impl {
    fn Next(
        &self,
        celt: u32,
        rgeltschema: *mut PROPVARIANT,
        rgeltid: *mut PROPVARIANT,
        rgeltvalue: *mut PROPVARIANT,
        pceltfetched: *mut u32,
    ) -> windows_core::Result<()> {
        let fetched = guard("IWICEnumMetadataItem::Next", || {
            let mut fetched = 0u32;
            while fetched < celt {
                let index = self.next.load(Ordering::Relaxed);
                let Some(&(name, number)) = self.items.get(index) else {
                    break;
                };
                // The arrays hold `celt` values each, where they are not null
                let at = |array: *mut PROPVARIANT| {
                    if array.is_null() { array } else { array.wrapping_add(fetched as usize) }
                };
                // SAFETY: out-arrays of the method, each null or valid for `celt` writes.
                unsafe {
                    put_name(at(rgeltid), name)?;
                    put_nothing(at(rgeltschema));
                    put_number(at(rgeltvalue), number);
                }
                self.next.store(index + 1, Ordering::Relaxed);
                fetched += 1;
            }
            // SAFETY: an out-pointer of the method, null or valid for a write.
            if let Some(count) = unsafe { pceltfetched.as_mut() } {
                *count = fetched;
            }
            Ok(fetched)
        })?;
        if fetched == celt { Ok(()) } else { Err(windows_core::Error::from_hresult(S_FALSE)) }
    }

    fn Skip(&self, celt: u32) -> windows_core::Result<()> {
        let next = self.next.load(Ordering::Relaxed).saturating_add(celt as usize);
        self.next.store(next.min(self.items.len()), Ordering::Relaxed);
        if next <= self.items.len() { Ok(()) } else { Err(windows_core::Error::from_hresult(S_FALSE)) }
    }

    fn Reset(&self) -> windows_core::Result<()> {
        self.next.store(0, Ordering::Relaxed);
        Ok(())
    }

    fn Clone(&self) -> windows_core::Result<IWICEnumMetadataItem> {
        let enumerator = ItemEnumerator {
            items: self.items.clone(),
            next: AtomicUsize::new(self.next.load(Ordering::Relaxed)),
        };
        Ok(ComObject::new(enumerator).into_interface())
    }
}

/// Walks the blocks of a frame.
#[implement(IEnumUnknown)]
pub(crate) struct BlockEnumerator {
    blocks: Arc<Vec<Agile<IUnknown>>>,
    next: AtomicUsize,
}

impl BlockEnumerator {
    /// Makes the enumerator of blocks, which stands before the first.
    pub(crate) fn create<T: Interface>(blocks: &[Agile<T>]) -> ComResult<IEnumUnknown> {
        let blocks =
            blocks.iter().map(|Agile(block)| Ok(Agile(block.cast()?))).collect::<ComResult<Vec<_>>>()?;
        let enumerator = Self { blocks: Arc::new(blocks), next: AtomicUsize::new(0) };
        Ok(ComObject::new(enumerator).into_interface())
    }
}

impl IEnumUnknown_Impl for BlockEnumerator_Impl {
    fn Next(&self, celt: u32, rgelt: *mut Option<IUnknown>, pceltfetched: *mut u32) -> HRESULT {
        if rgelt.is_null() {
            return E_POINTER;
        }
        let mut fetched = 0u32;
        while fetched < celt {
            let index = self.next.load(Ordering::Relaxed);
            let Some(Agile(block)) = self.blocks.get(index) else {
                break;
            };
            // SAFETY: the array is valid for `celt` writes, by the contract of the method.
            unsafe { rgelt.add(fetched as usize).write(Some(block.clone())) };
            self.next.store(index + 1, Ordering::Relaxed);
            fetched += 1;
        }
        // SAFETY: an out-pointer of the method, null or valid for a write.
        if let Some(count) = unsafe { pceltfetched.as_mut() } {
            *count = fetched;
        }
        if fetched == celt { S_OK } else { S_FALSE }
    }

    fn Skip(&self, celt: u32) -> windows_core::Result<()> {
        let next = self.next.load(Ordering::Relaxed).saturating_add(celt as usize);
        self.next.store(next.min(self.blocks.len()), Ordering::Relaxed);
        if next <= self.blocks.len() { Ok(()) } else { Err(windows_core::Error::from_hresult(S_FALSE)) }
    }

    fn Reset(&self) -> windows_core::Result<()> {
        self.next.store(0, Ordering::Relaxed);
        Ok(())
    }

    fn Clone(&self) -> windows_core::Result<IEnumUnknown> {
        let enumerator = BlockEnumerator {
            blocks: self.blocks.clone(),
            next: AtomicUsize::new(self.next.load(Ordering::Relaxed)),
        };
        Ok(ComObject::new(enumerator).into_interface())
    }
}
