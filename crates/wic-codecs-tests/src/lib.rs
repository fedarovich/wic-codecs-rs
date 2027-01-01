//! The harness of the integration tests: creates the codecs the way COM does and drives them through the
//! Windows Imaging Component.
//!
//! By default the codecs are the ones linked into the test program. When the environment variable
//! `WICCODECSRS_DLL` holds the path of a built `WicCodecsRs.dll`, that DLL is loaded and tested instead, through
//! its exported `DllGetClassObject`: this is how the release build that ships is tested.

#![allow(clippy::unwrap_used, clippy::missing_panics_doc, reason = "a test harness fails by panicking")]

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use wic_codecs_core::formats::{self, Format, FormatId};
use wic_codecs_core::testing;
use wic_codecs_core::{OptionValue, PixelFormat};
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, E_POINTER};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, IWICBitmap, IWICBitmapDecoder, IWICBitmapEncoder, IWICBitmapFrameDecode,
    IWICBitmapFrameEncode, IWICBitmapSource, IWICBitmapSource_Impl, IWICImagingFactory,
    IWICMetadataQueryReader, IWICMetadataQueryWriter, IWICPalette, WICBitmapEncoderNoCache,
    WICDecodeMetadataCacheOnDemand, WICRect,
};
use windows::Win32::Graphics::Imaging::{GUID_VendorMicrosoft, WICConvertBitmapSource};
use windows::Win32::System::Com::StructuredStorage::{
    IPropertyBag2, PROPBAG2, PROPVARIANT, PropVariantClear,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    IClassFactory, IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::System::Variant::{
    VARIANT, VT_EMPTY, VT_LPSTR, VT_LPWSTR, VT_UI1, VT_UI2, VT_UI4, VT_UNKNOWN,
};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows_core::{BSTR, GUID, HRESULT, HSTRING, Interface, PCSTR, PSTR, PWSTR, Ref, implement, s};

/// The environment variable that names a built DLL to test instead of the linked-in codecs.
pub const DLL_VARIABLE: &str = "WICCODECSRS_DLL";

type GetClassObject = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

/// Initializes COM on the calling thread; every test calls it first.
pub fn init() {
    // SAFETY: a plain call; a thread that is already initialized answers S_FALSE.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

/// Returns an export of the DLL named by [`DLL_VARIABLE`], or `None` when the linked-in codecs are tested.
fn export(name: PCSTR) -> Option<unsafe extern "system" fn() -> isize> {
    let path = std::env::var_os(DLL_VARIABLE)?;
    // The way COM loads a server: what the DLL needs is looked for next to it. That is where the ARM64X
    // forwarder of Windows on ARM has the DLLs it forwards to. The search needs the full path.
    let path = std::path::absolute(&path).unwrap_or_else(|_| path.clone().into());
    // SAFETY: the library is loaded and never freed; the name is a terminated string.
    unsafe {
        let module = LoadLibraryExW(&HSTRING::from(path.as_os_str()), None, LOAD_WITH_ALTERED_SEARCH_PATH)
            .unwrap_or_else(|error| panic!("{DLL_VARIABLE}={path:?} could not be loaded: {error}"));
        Some(
            GetProcAddress(module, name)
                .unwrap_or_else(|| panic!("{path:?} does not export {}", name.display())),
        )
    }
}

/// Returns the `DllGetClassObject` under test.
fn get_class_object() -> GetClassObject {
    static FUNCTION: OnceLock<GetClassObject> = OnceLock::new();
    *FUNCTION.get_or_init(|| match export(s!("DllGetClassObject")) {
        None => WicCodecsRs::DllGetClassObject,
        // SAFETY: the export has the signature COM defines.
        Some(function) => unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, GetClassObject>(function)
        },
    })
}

/// Calls the `DllRegisterServer` under test.
pub fn register_server() -> HRESULT {
    match export(s!("DllRegisterServer")) {
        None => WicCodecsRs::DllRegisterServer(),
        // SAFETY: the export takes no arguments and returns an `HRESULT`.
        Some(function) => HRESULT(unsafe { function() } as i32),
    }
}

/// Calls the `DllUnregisterServer` under test.
pub fn unregister_server() -> HRESULT {
    match export(s!("DllUnregisterServer")) {
        None => WicCodecsRs::DllUnregisterServer(),
        // SAFETY: the export takes no arguments and returns an `HRESULT`.
        Some(function) => HRESULT(unsafe { function() } as i32),
    }
}

/// Returns the formats of the build under test.
pub fn available() -> impl Iterator<Item = &'static Format> {
    formats::available(cfg!(feature = "heic"))
}

/// Returns the options that make the slow encoders quick, for the tests that are not about how well a format
/// compresses.
#[must_use]
pub fn quick(id: FormatId) -> Vec<(&'static str, OptionValue)> {
    match id {
        FormatId::Avif => vec![("Speed", OptionValue::I32(10))],
        FormatId::JpegXl => vec![("Effort", OptionValue::I32(1))],
        _ => Vec::new(),
    }
}

/// Returns the memory the process has committed, in bytes.
#[must_use]
pub fn committed_memory() -> u64 {
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    // SAFETY: the structure is valid for writes of the size passed.
    unsafe {
        GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size_of::<PROCESS_MEMORY_COUNTERS>() as u32)
            .unwrap();
    }
    counters.PagefileUsage as u64
}

/// Runs a piece of work and returns what it returned with the most memory the process had committed during
/// it, beyond what it had committed before: the memory of everything that runs in the process meanwhile, so
/// a test that measures runs alone.
pub fn measure_memory<T>(work: impl FnOnce() -> T) -> (T, u64) {
    let before = committed_memory();
    let (most, done) = (AtomicU64::new(before), AtomicBool::new(false));
    /// Stops the thread that watches, also when the work panics: the scope waits for that thread.
    struct Stop<'a>(&'a AtomicBool);
    impl Drop for Stop<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                most.fetch_max(committed_memory(), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let _stop = Stop(&done);
        let result = work();
        most.fetch_max(committed_memory(), Ordering::Relaxed);
        result
    });
    (result, most.load(Ordering::Relaxed) - before)
}

/// Returns whether the codecs under test are a DLL named by [`DLL_VARIABLE`].
#[must_use]
pub fn testing_dll() -> bool {
    std::env::var_os(DLL_VARIABLE).is_some()
}

/// Creates an object of a class of the codecs, as `CoCreateInstance` would.
pub fn create_instance<T: Interface>(clsid: GUID) -> windows_core::Result<T> {
    init();
    let mut factory = std::ptr::null_mut();
    // SAFETY: the pointers are valid for the call; the factory is released when it goes out of scope.
    unsafe {
        get_class_object()(&clsid, &IClassFactory::IID, &mut factory).ok()?;
        let factory = IClassFactory::from_raw(factory);
        factory.CreateInstance(None)
    }
}

/// Converts a GUID of the format table.
#[must_use]
pub fn guid(guid: wic_codecs_core::Guid) -> GUID {
    GUID::from_u128(guid.0)
}

/// Returns the format with an identifier.
#[must_use]
pub fn format(id: FormatId) -> &'static Format {
    formats::get(id)
}

/// Creates the decoder of a format, not yet initialized.
pub fn new_decoder(id: FormatId) -> windows_core::Result<IWICBitmapDecoder> {
    create_instance(guid(format(id).decoder_clsid()))
}

/// Creates the encoder of a format, not yet initialized.
pub fn new_encoder(id: FormatId) -> windows_core::Result<IWICBitmapEncoder> {
    create_instance(guid(format(id).encoder_clsid()))
}

/// Creates the imaging factory of Windows.
#[must_use]
pub fn factory() -> IWICImagingFactory {
    init();
    // SAFETY: a plain COM activation.
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.unwrap()
}

/// Creates a stream over a copy of bytes.
#[must_use]
pub fn stream(bytes: &[u8]) -> IStream {
    // SAFETY: the bytes are copied by the call.
    unsafe { SHCreateMemStream(Some(bytes)) }.unwrap()
}

/// Returns everything a stream holds.
#[must_use]
pub fn stream_bytes(stream: &IStream) -> Vec<u8> {
    let mut stat = STATSTG::default();
    // SAFETY: plain calls with valid out-pointers; the buffer has the size read.
    unsafe {
        stream.Stat(&mut stat, STATFLAG_NONAME).unwrap();
        let mut bytes = vec![0u8; stat.cbSize as usize];
        stream.Seek(0, STREAM_SEEK_SET, None).unwrap();
        let mut read = 0;
        stream.Read(bytes.as_mut_ptr().cast(), bytes.len() as u32, Some(&mut read)).ok().unwrap();
        assert_eq!(read as usize, bytes.len());
        bytes
    }
}

/// Opens a file with the decoder of a format.
pub fn open(id: FormatId, file: &[u8]) -> windows_core::Result<IWICBitmapDecoder> {
    let decoder = new_decoder(id)?;
    // SAFETY: a plain call with a valid stream.
    unsafe { decoder.Initialize(&stream(file), WICDecodeMetadataCacheOnDemand) }?;
    Ok(decoder)
}

/// What a frame says about itself, and its pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    /// The width in pixels.
    pub width: u32,
    /// The height in pixels.
    pub height: u32,
    /// The pixel format.
    pub format: PixelFormat,
    /// The resolution in dots per inch.
    pub dpi: (f64, f64),
    /// The rows of pixels, packed without padding.
    pub pixels: Vec<u8>,
}

impl Picture {
    /// Makes the test image of a format and size.
    #[must_use]
    pub fn test(format: PixelFormat, width: u32, height: u32) -> Self {
        Self { width, height, format, dpi: (96.0, 96.0), pixels: testing::image(format, width, height) }
    }

    /// Returns the number of bytes of a row.
    #[must_use]
    pub fn stride(&self) -> usize {
        self.format.row_bytes(self.width)
    }

    /// Returns the distance to another picture of the same size and format, in decibels.
    #[must_use]
    pub fn psnr(&self, other: &Picture) -> f64 {
        assert_eq!((self.width, self.height, self.format), (other.width, other.height, other.format));
        testing::psnr(
            self.format,
            &self.pixels,
            self.stride(),
            &other.pixels,
            other.stride(),
            self.width,
            self.height,
        )
    }
}

/// Reads everything of a bitmap source.
pub fn read_source(source: &IWICBitmapSource) -> windows_core::Result<Picture> {
    let (mut width, mut height) = (0, 0);
    let mut dpi = (0.0, 0.0);
    // SAFETY: plain calls with valid out-pointers; the buffer has the size passed.
    unsafe {
        source.GetSize(&mut width, &mut height)?;
        source.GetResolution(&mut dpi.0, &mut dpi.1)?;
        let format = source.GetPixelFormat()?;
        let format = PixelFormat::from_guid(wic_codecs_core::Guid(format.to_u128()))
            .unwrap_or_else(|| panic!("the pixel format {format:?} is not one of the codecs"));
        let stride = format.row_bytes(width);
        let mut pixels = vec![0u8; stride * height as usize];
        source.CopyPixels(std::ptr::null(), stride as u32, &mut pixels)?;
        Ok(Picture { width, height, format, dpi, pixels })
    }
}

/// A picture of slanted stripes that exists one row at a time: a source for the tests of large images,
/// which must not hold the image they are about.
pub struct Stripes {
    width: u32,
    height: u32,
    /// A row of pixels, twice: every row of the picture is a part of it.
    rows: Vec<u8>,
}

impl Stripes {
    /// Makes the picture of a size, in `Bgr24`.
    #[must_use]
    pub fn new(width: u32, height: u32) -> Self {
        let wave = |x: u32, period: u32| {
            let place = x % period;
            let half = period / 2;
            (if place < half { place } else { period - place } * 255 / half) as u8
        };
        let row: Vec<u8> = (0..width).flat_map(|x| [wave(x, 512), wave(x, 256), wave(x, 1024)]).collect();
        Self { width, height, rows: [row.clone(), row].concat() }
    }

    /// Returns the pixels of a row from a column on.
    #[must_use]
    pub fn row(&self, y: u32, x: u32, width: u32) -> &[u8] {
        let start = ((y * 3 + x) % self.width) as usize * 3;
        &self.rows[start..start + width as usize * 3]
    }

    /// Returns the picture as a source of WIC.
    #[must_use]
    pub fn source(width: u32, height: u32) -> IWICBitmapSource {
        StripeSource(Self::new(width, height)).into()
    }
}

#[implement(IWICBitmapSource)]
struct StripeSource(Stripes);

impl std::ops::Deref for StripeSource {
    type Target = Stripes;

    fn deref(&self) -> &Stripes {
        &self.0
    }
}

impl IWICBitmapSource_Impl for StripeSource_Impl {
    fn GetSize(&self, width: *mut u32, height: *mut u32) -> windows_core::Result<()> {
        // SAFETY: the pointers are the caller's, valid for the writes.
        unsafe {
            *width = self.width;
            *height = self.height;
        }
        Ok(())
    }

    fn GetPixelFormat(&self) -> windows_core::Result<GUID> {
        Ok(guid(PixelFormat::Bgr24.guid()))
    }

    fn GetResolution(&self, x: *mut f64, y: *mut f64) -> windows_core::Result<()> {
        // SAFETY: the pointers are the caller's, valid for the writes.
        unsafe {
            *x = 96.0;
            *y = 96.0;
        }
        Ok(())
    }

    fn CopyPalette(&self, _palette: Ref<IWICPalette>) -> windows_core::Result<()> {
        Err(E_INVALIDARG.into())
    }

    fn CopyPixels(
        &self,
        area: *const WICRect,
        stride: u32,
        size: u32,
        buffer: *mut u8,
    ) -> windows_core::Result<()> {
        // SAFETY: the rectangle is null or the caller's.
        let area =
            unsafe { area.as_ref() }.copied().unwrap_or(rect(0, 0, self.width as i32, self.height as i32));
        if buffer.is_null() {
            return Err(E_POINTER.into());
        }
        let (x, y, width, height) = (area.X as u32, area.Y as u32, area.Width as u32, area.Height as u32);
        let bytes = width as usize * 3;
        if height == 0
            || x + width > self.width
            || y + height > self.height
            || (stride as usize) < bytes
            || (size as usize) < stride as usize * (height as usize - 1) + bytes
        {
            return Err(E_INVALIDARG.into());
        }
        for line in 0..height {
            // SAFETY: the buffer holds `height` rows of `stride` bytes, the last at least `bytes` long.
            let out =
                unsafe { std::slice::from_raw_parts_mut(buffer.add(line as usize * stride as usize), bytes) };
            out.copy_from_slice(self.row(y + line, x, width));
        }
        Ok(())
    }
}

/// Writes a source as the only frame of a file of a format.
pub fn encode_source(
    id: FormatId,
    source: &IWICBitmapSource,
    options: &[(&str, OptionValue)],
) -> windows_core::Result<Vec<u8>> {
    let encoding = Encoding::new(id)?;
    let frame = encoding.frame(options)?;
    // SAFETY: plain calls.
    unsafe {
        frame.WriteSource(source, std::ptr::null())?;
        frame.Commit()?;
    }
    encoding.finish()
}

/// Reads a frame of the size of [`Stripes`] from the top down in bands, as an application that shows or
/// converts a large picture does, and returns how far the worst of the pixels looked at is from the stripes.
pub fn read_stripes_in_bands(id: FormatId, file: &[u8], stripes: &Stripes) -> windows_core::Result<u32> {
    const BAND: u32 = 256;
    let decoder = open(id, file)?;
    // SAFETY: plain calls; the buffer has the size passed.
    unsafe {
        let frame = decoder.GetFrame(0)?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height)?;
        assert_eq!((width, height), (stripes.width, stripes.height), "{id:?}");
        let format =
            PixelFormat::from_guid(wic_codecs_core::Guid(frame.GetPixelFormat()?.to_u128())).unwrap();
        let (pixel, stride) = (format.row_bytes(1), format.row_bytes(width));
        let mut rows = vec![0u8; stride * BAND as usize];
        let mut worst = 0u32;
        let mut y = 0;
        while y < height {
            let count = BAND.min(height - y);
            let area = rect(0, y as i32, width as i32, count as i32);
            frame.CopyPixels(&area, stride as u32, &mut rows[..stride * count as usize])?;
            // One row of each band is looked at, and a pixel in seven of it
            let wanted = stripes.row(y, 0, width);
            for (got, wanted) in rows[..stride].chunks_exact(pixel).zip(wanted.chunks_exact(3)).step_by(7) {
                for channel in 0..3 {
                    worst = worst.max(u32::from(got[channel].abs_diff(wanted[channel])));
                }
            }
            y += count;
        }
        Ok(worst)
    }
}

/// Makes a bitmap of Windows that holds a picture.
#[must_use]
pub fn bitmap(picture: &Picture) -> IWICBitmap {
    // SAFETY: a plain call; the pixels are copied.
    unsafe {
        factory().CreateBitmapFromMemory(
            picture.width,
            picture.height,
            &guid(picture.format.guid()),
            picture.stride() as u32,
            &picture.pixels,
        )
    }
    .unwrap()
}

/// Converts a bitmap source to a pixel format with the converters of Windows; `None` when Windows has no way
/// from the one to the other.
#[must_use]
pub fn convert(source: &IWICBitmapSource, format: PixelFormat) -> Option<Picture> {
    // SAFETY: a plain call with a valid format and source.
    let converted = unsafe { WICConvertBitmapSource(&guid(format.guid()), source) }.ok()?;
    read_source(&converted).ok()
}

/// Decodes a frame of a file with the decoder of a format.
pub fn decode_frame(id: FormatId, file: &[u8], index: u32) -> windows_core::Result<Picture> {
    let decoder = open(id, file)?;
    // SAFETY: a plain call.
    let frame: IWICBitmapFrameDecode = unsafe { decoder.GetFrame(index) }?;
    read_source(&frame.cast()?)
}

/// Decodes the first frame of a file with the decoder of a format.
pub fn decode(id: FormatId, file: &[u8]) -> windows_core::Result<Picture> {
    decode_frame(id, file, 0)
}

/// Makes the `VARIANT` of an option value.
#[must_use]
pub fn variant(value: &OptionValue) -> VARIANT {
    match value {
        OptionValue::Bool(value) => VARIANT::from(*value),
        OptionValue::U8(value) => VARIANT::from(*value),
        OptionValue::I32(value) => VARIANT::from(*value),
        OptionValue::U32(value) => VARIANT::from(*value),
        OptionValue::F32(value) => VARIANT::from(*value),
        OptionValue::Str(value) => VARIANT::from(BSTR::from(value.as_str())),
    }
}

/// Writes options into the property bag of a frame.
pub fn write_options(bag: &IPropertyBag2, options: &[(&str, OptionValue)]) -> windows_core::Result<()> {
    for (name, value) in options {
        let mut name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let property = PROPBAG2 { pstrName: PWSTR(name.as_mut_ptr()), ..Default::default() };
        // SAFETY: one property and one value are passed; the name outlives the call.
        unsafe { bag.Write(1, &property, &variant(value)) }?;
    }
    Ok(())
}

/// An encoder writing to a stream in memory.
pub struct Encoding {
    /// The encoder.
    pub encoder: IWICBitmapEncoder,
    /// The stream the encoder writes to.
    pub stream: IStream,
}

impl Encoding {
    /// Creates the encoder of a format over an empty stream.
    pub fn new(id: FormatId) -> windows_core::Result<Self> {
        let encoder = new_encoder(id)?;
        let stream = stream(&[]);
        // SAFETY: a plain call with a valid stream.
        unsafe { encoder.Initialize(&stream, WICBitmapEncoderNoCache) }?;
        Ok(Self { encoder, stream })
    }

    /// Creates a frame, sets its options and initializes it.
    pub fn frame(&self, options: &[(&str, OptionValue)]) -> windows_core::Result<IWICBitmapFrameEncode> {
        let mut frame = None;
        let mut bag = None;
        // SAFETY: plain calls with valid out-pointers.
        unsafe {
            self.encoder.CreateNewFrame(&mut frame, &mut bag)?;
            let (frame, bag) = (frame.ok_or(E_FAIL)?, bag.ok_or(E_FAIL)?);
            write_options(&bag, options)?;
            frame.Initialize(&bag)?;
            Ok(frame)
        }
    }

    /// Writes a picture as the next frame, with `WritePixels`, and commits the frame.
    pub fn write(&self, picture: &Picture, options: &[(&str, OptionValue)]) -> windows_core::Result<()> {
        write_frame(&self.frame(options)?, picture)
    }

    /// Commits the file and returns it.
    pub fn finish(self) -> windows_core::Result<Vec<u8>> {
        // SAFETY: a plain call.
        unsafe { self.encoder.Commit() }?;
        Ok(stream_bytes(&self.stream))
    }
}

/// Gives an initialized frame its size, its format and its pixels, and commits it.
pub fn write_frame(frame: &IWICBitmapFrameEncode, picture: &Picture) -> windows_core::Result<()> {
    // SAFETY: plain calls; the pixel buffer holds the rows passed.
    unsafe {
        frame.SetSize(picture.width, picture.height)?;
        frame.SetResolution(picture.dpi.0, picture.dpi.1)?;
        let mut format = guid(picture.format.guid());
        frame.SetPixelFormat(&mut format)?;
        assert_eq!(format, guid(picture.format.guid()), "the encoder does not take {:?}", picture.format);
        frame.WritePixels(picture.height, picture.stride() as u32, &picture.pixels)?;
        frame.Commit()
    }
}

/// A value of a metadata query.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// A number of sixteen bits, as the SHORT of a TIFF directory is.
    U16(u16),
    /// A number of thirty-two bits.
    U32(u32),
    /// Text of single bytes, as the ASCII of a TIFF directory is.
    Ascii(String),
    /// Text.
    Text(String),
    /// A block with values of its own.
    Block,
    /// A value of another type, by its `VARTYPE`.
    Other(u16),
}

/// Asks a query reader for the value at a path; `None` when there is none.
#[must_use]
pub fn query(reader: &IWICMetadataQueryReader, path: &str) -> Option<Item> {
    let mut value = PROPVARIANT::default();
    // SAFETY: plain calls; the value is valid for the write, read by its type and cleared after.
    unsafe {
        reader.GetMetadataByName(&HSTRING::from(path), &mut value).ok()?;
        let inner = &value.Anonymous.Anonymous;
        let item = match inner.vt {
            VT_UI1 => Item::U16(u16::from(inner.Anonymous.bVal)),
            VT_UI2 => Item::U16(inner.Anonymous.uiVal),
            VT_UI4 => Item::U32(inner.Anonymous.ulVal),
            VT_LPSTR => Item::Ascii(inner.Anonymous.pszVal.to_string().unwrap()),
            VT_LPWSTR => Item::Text(inner.Anonymous.pwszVal.to_string().unwrap()),
            VT_UNKNOWN => Item::Block,
            other => Item::Other(other.0),
        };
        let _ = PropVariantClear(&mut value);
        Some(item)
    }
}

/// Lists the paths a query reader has at its root.
#[must_use]
pub fn query_paths(reader: &IWICMetadataQueryReader) -> Vec<String> {
    let mut paths = Vec::new();
    // SAFETY: plain calls with valid out-pointers; each string is freed after it is copied.
    unsafe {
        let names = reader.GetEnumerator().unwrap();
        loop {
            let mut name = [PWSTR::null()];
            let mut fetched = 0;
            let _ = names.Next(&mut name, Some(&mut fetched));
            if fetched == 0 {
                return paths;
            }
            paths.push(name[0].to_string().unwrap());
            CoTaskMemFree(Some(name[0].0.cast()));
        }
    }
}

/// Sets the value at a path of a query writer.
pub fn set_query(writer: &IWICMetadataQueryWriter, path: &str, item: &Item) -> windows_core::Result<()> {
    let mut value = PROPVARIANT::default();
    let text = match item {
        Item::Ascii(text) | Item::Text(text) => text.as_str(),
        _ => "",
    };
    let mut narrow: Vec<u8> = text.bytes().chain([0]).collect();
    let mut wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: the members written are those the type names; the strings outlive the call, which copies them.
    unsafe {
        let inner = &mut *value.Anonymous.Anonymous;
        match item {
            Item::U16(number) => {
                inner.vt = VT_UI2;
                inner.Anonymous.uiVal = *number;
            }
            Item::U32(number) => {
                inner.vt = VT_UI4;
                inner.Anonymous.ulVal = *number;
            }
            Item::Ascii(_) => {
                inner.vt = VT_LPSTR;
                inner.Anonymous.pszVal = PSTR(narrow.as_mut_ptr());
            }
            Item::Text(_) => {
                inner.vt = VT_LPWSTR;
                inner.Anonymous.pwszVal = PWSTR(wide.as_mut_ptr());
            }
            Item::Block | Item::Other(_) => panic!("{item:?} cannot be written"),
        }
        let result = writer.SetMetadataByName(&HSTRING::from(path), &value);
        // The strings are not the value's to free
        (*value.Anonymous.Anonymous).vt = VT_EMPTY;
        result
    }
}

/// Reads the color profile of a frame; `None` when it has none.
#[must_use]
pub fn profile(frame: &IWICBitmapFrameDecode) -> Option<Vec<u8>> {
    // SAFETY: plain calls; one context is passed, and the buffer has the size passed.
    unsafe {
        let mut count = 0;
        frame.GetColorContexts(&mut [], &mut count).unwrap();
        if count == 0 {
            return None;
        }
        let mut context = [Some(factory().CreateColorContext().unwrap())];
        frame.GetColorContexts(&mut context, &mut count).unwrap();
        let context = context[0].take().unwrap();
        let mut size = 0;
        // A null buffer asks for the size, which the slice of the safe wrapper cannot say
        (Interface::vtable(&context).GetProfileBytes)(
            Interface::as_raw(&context),
            0,
            std::ptr::null_mut(),
            &mut size,
        )
        .ok()
        .unwrap();
        let mut bytes = vec![0u8; size as usize];
        context.GetProfileBytes(&mut bytes, &mut size).unwrap();
        Some(bytes)
    }
}

/// Gives a frame that is being written a color profile.
pub fn set_profile(frame: &IWICBitmapFrameEncode, bytes: &[u8]) -> windows_core::Result<()> {
    // SAFETY: plain calls; one context is passed.
    unsafe {
        let context = factory().CreateColorContext()?;
        context.InitializeFromMemory(bytes)?;
        frame.SetColorContexts(&[Some(context)])
    }
}

/// Encodes one picture with the encoder of a format.
pub fn encode(
    id: FormatId,
    picture: &Picture,
    options: &[(&str, OptionValue)],
) -> windows_core::Result<Vec<u8>> {
    let encoding = Encoding::new(id)?;
    encoding.write(picture, options)?;
    encoding.finish()
}

/// Returns a rectangle for the WIC calls.
#[must_use]
pub fn rect(x: i32, y: i32, width: i32, height: i32) -> WICRect {
    WICRect { X: x, Y: y, Width: width, Height: height }
}

/// Reads a rectangle of a bitmap source into rows without padding.
pub fn read_rect(source: &IWICBitmapSource, area: &WICRect) -> windows_core::Result<Vec<u8>> {
    // SAFETY: plain calls with valid pointers; the buffer has the size passed.
    unsafe {
        let format = source.GetPixelFormat()?;
        let format = PixelFormat::from_guid(wic_codecs_core::Guid(format.to_u128()))
            .unwrap_or_else(|| panic!("the pixel format {format:?} is not one of the codecs"));
        let stride = format.row_bytes(area.Width as u32);
        let mut pixels = vec![0u8; stride * area.Height as usize];
        source.CopyPixels(area, stride as u32, &mut pixels)?;
        Ok(pixels)
    }
}

/// Decodes a frame of a file with a codec that ships with Windows, converted to a pixel format. Returns `None`
/// when this Windows has no codec for the file.
#[must_use]
pub fn system_decode(file: &[u8], index: u32, format: PixelFormat) -> Option<Picture> {
    let factory = factory();
    // SAFETY: plain calls with valid arguments.
    unsafe {
        let decoder = factory
            .CreateDecoderFromStream(&stream(file), &GUID_VendorMicrosoft, WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(index).ok()?;
        let converted = WICConvertBitmapSource(&guid(format.guid()), &frame).ok()?;
        read_source(&converted).ok()
    }
}

/// Encodes a picture with a codec that ships with Windows. Returns `None` when this Windows has no encoder for
/// the container format.
#[must_use]
pub fn system_encode(container: GUID, picture: &Picture) -> Option<Vec<u8>> {
    let factory = factory();
    // SAFETY: plain calls with valid arguments; the pixel buffer holds the rows passed.
    unsafe {
        let encoder = factory.CreateEncoder(&container, &GUID_VendorMicrosoft).ok()?;
        let stream = stream(&[]);
        encoder.Initialize(&stream, WICBitmapEncoderNoCache).ok()?;
        let mut frame = None;
        let mut bag = None;
        encoder.CreateNewFrame(&mut frame, &mut bag).ok()?;
        let frame = frame?;
        frame.Initialize(bag.as_ref()).ok()?;
        frame.SetSize(picture.width, picture.height).ok()?;
        let mut format = guid(picture.format.guid());
        frame.SetPixelFormat(&mut format).ok()?;
        if format != guid(picture.format.guid()) {
            return None;
        }
        frame.WritePixels(picture.height, picture.stride() as u32, &picture.pixels).ok()?;
        frame.Commit().ok()?;
        encoder.Commit().ok()?;
        Some(stream_bytes(&stream))
    }
}
