//! The harness of the integration tests: creates the codecs the way COM does and drives them through the
//! Windows Imaging Component.
//!
//! By default the codecs are the ones linked into the test program. When the environment variable
//! `WICCODECSRS_DLL` holds the path of a built `WicCodecsRs.dll`, that DLL is loaded and tested instead, through
//! its exported `DllGetClassObject`: this is how the release build that ships is tested.

#![allow(clippy::unwrap_used, clippy::missing_panics_doc, reason = "a test harness fails by panicking")]

use std::ffi::c_void;
use std::sync::OnceLock;

use wic_codecs_core::formats::{self, Format, FormatId};
use wic_codecs_core::testing;
use wic_codecs_core::{OptionValue, PixelFormat};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, IWICBitmapDecoder, IWICBitmapEncoder, IWICBitmapFrameDecode,
    IWICBitmapFrameEncode, IWICBitmapSource, IWICImagingFactory, WICBitmapEncoderNoCache,
    WICDecodeMetadataCacheOnDemand, WICRect,
};
use windows::Win32::Graphics::Imaging::{GUID_VendorMicrosoft, WICConvertBitmapSource};
use windows::Win32::System::Com::StructuredStorage::{IPropertyBag2, PROPBAG2};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, IClassFactory, IStream,
    STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows_core::{BSTR, GUID, HRESULT, HSTRING, Interface, PWSTR, s};

/// The environment variable that names a built DLL to test instead of the linked-in codecs.
pub const DLL_VARIABLE: &str = "WICCODECSRS_DLL";

type GetClassObject = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

/// Initializes COM on the calling thread; every test calls it first.
pub fn init() {
    // SAFETY: a plain call; a thread that is already initialized answers S_FALSE.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

/// Returns the `DllGetClassObject` under test.
fn get_class_object() -> GetClassObject {
    static FUNCTION: OnceLock<GetClassObject> = OnceLock::new();
    *FUNCTION.get_or_init(|| match std::env::var_os(DLL_VARIABLE) {
        None => WicCodecsRs::DllGetClassObject,
        Some(path) => {
            // SAFETY: the library is loaded once and never freed; the export has the signature COM defines.
            unsafe {
                let module = LoadLibraryW(&HSTRING::from(path.as_os_str()))
                    .unwrap_or_else(|error| panic!("{DLL_VARIABLE}={path:?} could not be loaded: {error}"));
                let function = GetProcAddress(module, s!("DllGetClassObject"))
                    .unwrap_or_else(|| panic!("{path:?} does not export DllGetClassObject"));
                std::mem::transmute::<unsafe extern "system" fn() -> isize, GetClassObject>(function)
            }
        }
    })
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
        let frame = self.frame(options)?;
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

    /// Commits the file and returns it.
    pub fn finish(self) -> windows_core::Result<Vec<u8>> {
        // SAFETY: a plain call.
        unsafe { self.encoder.Commit() }?;
        Ok(stream_bytes(&self.stream))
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
