//! What the benchmarks of the WIC codecs are made of: the three codecs that are measured, driven through the
//! same COM calls, the picture they work on, and the record of the files they write.
//!
//! The codecs are
//!
//! - the codec of this project: linked into the benchmark, or the DLL `WICCODECSRS_DLL` names;
//! - the codec of Windows for the format, where Windows has one;
//! - the codec of [WicCodecsSharp](https://github.com/fedarovich/wic-codecs-sharp) for the format, where it has
//!   one and its DLL is there: the one `WICCODECSSHARP_NATIVE_DLL` names, or the one `cargo xtask bench-fetch`
//!   took from its release.

#![allow(clippy::unwrap_used, clippy::missing_panics_doc, reason = "a benchmark fails by panicking")]

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::OnceLock;

use wic_codecs_core::formats::{Format, FormatId};
use wic_codecs_core::{OptionValue, PixelFormat};
use wic_codecs_tests::{
    Picture, factory, guid, new_decoder, new_encoder, stream, stream_bytes, write_options,
};
use windows::Win32::Graphics::Imaging::{
    GUID_VendorMicrosoft, IWICBitmapDecoder, IWICBitmapEncoder, IWICBitmapSource, IWICPixelFormatInfo,
    WICBitmapEncoderNoCache, WICBitmapInterpolationModeFant, WICConvertBitmapSource,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::IPropertyBag2;
use windows::Win32::System::Com::{IClassFactory, IStream, STREAM_SEEK_SET};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows_core::{GUID, HRESULT, HSTRING, Interface, s};

/// The environment variable that names the DLL of WicCodecsSharp.
pub const SHARP_VARIABLE: &str = "WICCODECSSHARP_NATIVE_DLL";

/// The environment variable that lists the sides of the square pictures the benchmarks run on.
pub const SIZES_VARIABLE: &str = "WICCODECSRS_BENCH_SIZES";

/// The environment variable that lists the keys of the formats to measure; all of them without it.
pub const FORMATS_VARIABLE: &str = "WICCODECSRS_BENCH_FORMATS";

/// The environment variable that lists the codecs to measure (`codec`, `windows`, `sharp`); all without it.
pub const CODECS_VARIABLE: &str = "WICCODECSRS_BENCH_CODECS";

/// The longest side of the reduced picture the thumbnail benchmark asks for.
pub const THUMBNAIL: u32 = 256;

/// A codec that is measured.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Codec {
    /// The codec of this project.
    Ours,
    /// The codec that ships with Windows.
    Windows,
    /// The codec of WicCodecsSharp.
    Sharp,
}

impl Codec {
    /// Every codec, the one of this project last.
    pub const ALL: [Codec; 3] = [Codec::Windows, Codec::Sharp, Codec::Ours];

    /// The codecs that are measured: those `WICCODECSRS_BENCH_CODECS` lists, or all of them.
    pub fn measured() -> impl Iterator<Item = Codec> {
        let list = std::env::var(CODECS_VARIABLE).unwrap_or_default();
        let names: Vec<String> =
            list.split([',', ';', ' ']).filter(|name| !name.is_empty()).map(str::to_lowercase).collect();
        Codec::ALL
            .into_iter()
            .filter(move |codec| names.is_empty() || names.iter().any(|name| name == codec.name()))
    }

    /// The name of the codec in the identifiers of the benchmarks.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Codec::Ours => "codec",
            Codec::Windows => "windows",
            Codec::Sharp => "sharp",
        }
    }
}

/// A way of writing a format.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Mode {
    /// With loss: the defaults of every encoder.
    Lossy,
    /// Without loss: the option `Lossless` of the encoder, everything else at its default.
    Lossless,
}

impl Mode {
    /// The name of the mode in the identifiers of the benchmarks.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Mode::Lossy => "lossy",
            Mode::Lossless => "lossless",
        }
    }

    /// Asks an encoder for the mode, through the property bag of its frame.
    ///
    /// An encoder without the option `Lossless` writes one way only: lossy, for the encoders measured here.
    pub fn apply(self, bag: Option<&IPropertyBag2>) -> windows_core::Result<()> {
        let written = match bag {
            Some(bag) => write_options(bag, &[("Lossless", OptionValue::Bool(self == Mode::Lossless))]),
            None => Err(windows::Win32::Foundation::E_NOTIMPL.into()),
        };
        if self == Mode::Lossy { Ok(()) } else { written }
    }

    /// The modes a format is measured in.
    #[must_use]
    pub fn of(format: &Format) -> Vec<Mode> {
        if format.options.iter().any(|option| option.name == "Lossless") {
            vec![Mode::Lossy, Mode::Lossless]
        } else {
            vec![Mode::Lossy]
        }
    }
}

/// Returns the sides of the pictures to measure: `WICCODECSRS_BENCH_SIZES`, or 256, 1024 and 4096.
#[must_use]
pub fn sizes() -> Vec<u32> {
    let sizes: Vec<u32> = std::env::var(SIZES_VARIABLE)
        .unwrap_or_default()
        .split([',', ';', ' '])
        .filter_map(|size| size.trim().parse().ok())
        .filter(|size| (16..=16384).contains(size))
        .collect();
    if sizes.is_empty() { vec![256, 1024, 4096] } else { sizes }
}

/// Returns whether a format is measured: whether `WICCODECSRS_BENCH_FORMATS` lists its key, or is not set.
#[must_use]
pub fn selected(format: &Format) -> bool {
    let list = std::env::var(FORMATS_VARIABLE).unwrap_or_default();
    let mut keys = list.split([',', ';', ' ']).filter(|key| !key.is_empty()).peekable();
    keys.peek().is_none() || keys.any(|key| key.eq_ignore_ascii_case(format.key))
}

/// Makes the picture the benchmarks work on: a square that is like a photo in that it has gradients, edges
/// and a little noise. It is the picture the benchmarks of WicCodecsSharp use.
#[must_use]
pub fn sample(size: u32) -> Picture {
    let mut pixels = Vec::with_capacity(size as usize * size as usize * 3);
    let mut noise = 0x9E37_79B9_u32;
    for y in 0..size {
        for x in 0..size {
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            let grain = noise & 7;
            let block = ((x >> 6) + (y >> 6)) & 1;
            let red = (x * 200 / size + block * 40 + grain).min(255);
            let green = (y * 200 / size + grain).min(255);
            let blue = ((x + y) * 100 / size + block * 30 + grain).min(255);
            pixels.extend_from_slice(&[blue as u8, green as u8, red as u8]);
        }
    }
    Picture { width: size, height: size, format: PixelFormat::Bgr24, dpi: (96.0, 96.0), pixels }
}

type GetClassObject = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

/// Returns where the DLL of WicCodecsSharp is, if it is anywhere.
#[must_use]
pub fn sharp_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(SHARP_VARIABLE).filter(|path| !path.is_empty()) {
        return Some(PathBuf::from(path));
    }
    // Where `cargo xtask bench-fetch` leaves it
    let arch = match std::env::consts::ARCH {
        "x86" => "x86",
        "aarch64" => "arm64",
        _ => "x64",
    };
    let fetched = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/wic-codecs-sharp")
        .join(arch)
        .join("WicCodecsSharp.dll");
    fetched.is_file().then_some(fetched)
}

fn sharp() -> Option<GetClassObject> {
    static FUNCTION: OnceLock<Option<GetClassObject>> = OnceLock::new();
    *FUNCTION.get_or_init(|| {
        let path = sharp_path()?;
        // The way COM loads a server: what the DLL needs is looked for next to it
        let path = std::path::absolute(&path).unwrap_or(path);
        // SAFETY: the library is loaded once and never freed; the export has the signature COM defines.
        unsafe {
            let module =
                LoadLibraryExW(&HSTRING::from(path.as_os_str()), None, LOAD_WITH_ALTERED_SEARCH_PATH)
                    .unwrap_or_else(|error| panic!("{path:?} could not be loaded: {error}"));
            let function = GetProcAddress(module, s!("DllGetClassObject"))
                .unwrap_or_else(|| panic!("{path:?} does not export DllGetClassObject"));
            Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, GetClassObject>(function))
        }
    })
}

/// Returns the number WicCodecsSharp gives a format in its class identifiers.
fn sharp_number(id: FormatId) -> Option<u32> {
    Some(match id {
        FormatId::Jpeg => 0x03,
        FormatId::WebP => 0x04,
        FormatId::Avif => 0x0D,
        FormatId::JpegXl => 0x0E,
        FormatId::Heic => 0x0F,
        FormatId::Jpeg2000 => 0x10,
        FormatId::JpegXr => return None,
    })
}

fn sharp_instance<T: Interface>(kind: u32, id: FormatId) -> Option<T> {
    let clsid = GUID::from_values(
        0x5749_0000 | kind << 8 | sharp_number(id)?,
        0x7C1E,
        0x4B5A,
        [0x9D, 0x3F, 0x57, 0x43, 0xA9, 0xC0, 0xD5, 0xE1],
    );
    let mut factory = std::ptr::null_mut();
    // SAFETY: the pointers are valid for the call; the factory is released when it goes out of scope.
    unsafe {
        sharp()?(&clsid, &IClassFactory::IID, &mut factory).ok().ok()?;
        IClassFactory::from_raw(factory).CreateInstance(None).ok()
    }
}

/// Creates the decoder a codec has for a format, not yet initialized; `None` when it has none.
#[must_use]
pub fn decoder(codec: Codec, format: &Format) -> Option<IWICBitmapDecoder> {
    match codec {
        Codec::Ours => new_decoder(format.id).ok(),
        // SAFETY: a plain call with valid identifiers.
        Codec::Windows => unsafe {
            factory().CreateDecoder(&guid(format.wic_container?), &GUID_VendorMicrosoft).ok()
        },
        Codec::Sharp => sharp_instance(1, format.id),
    }
}

/// Creates the encoder a codec has for a format, not yet initialized; `None` when it has none.
#[must_use]
pub fn encoder(codec: Codec, format: &Format) -> Option<IWICBitmapEncoder> {
    match codec {
        Codec::Ours => new_encoder(format.id).ok(),
        // SAFETY: a plain call with valid identifiers.
        Codec::Windows => unsafe {
            factory().CreateEncoder(&guid(format.wic_container?), &GUID_VendorMicrosoft).ok()
        },
        Codec::Sharp => sharp_instance(2, format.id),
    }
}

/// Pixels in a layout of WIC, which need not be one the codecs of this project know.
#[derive(Clone)]
pub struct Pixels {
    /// The width in pixels.
    pub width: u32,
    /// The height in pixels.
    pub height: u32,
    /// The pixel format.
    pub format: GUID,
    /// The number of bytes of a row.
    pub stride: u32,
    /// The rows.
    pub data: Vec<u8>,
}

impl Pixels {
    /// Reads a source, converted to a pixel format.
    pub fn read(source: &IWICBitmapSource, format: &GUID) -> windows_core::Result<Self> {
        // SAFETY: plain calls with valid pointers; the buffer has the size passed.
        unsafe {
            let converted = WICConvertBitmapSource(format, source)?;
            let (mut width, mut height) = (0, 0);
            converted.GetSize(&mut width, &mut height)?;
            let info: IWICPixelFormatInfo = factory().CreateComponentInfo(format)?.cast()?;
            let stride = (width * info.GetBitsPerPixel()?).div_ceil(8);
            let mut data = vec![0u8; stride as usize * height as usize];
            converted.CopyPixels(std::ptr::null(), stride, &mut data)?;
            Ok(Self { width, height, format: *format, stride, data })
        }
    }
}

/// Finds the layout an encoder wants a picture in, and makes the picture that.
///
/// `None` when the codec has no encoder for the format or the encoder does not take the options.
#[must_use]
pub fn prepare(codec: Codec, format: &Format, picture: &Picture, mode: Mode) -> Option<Pixels> {
    let encoder = encoder(codec, format)?;
    // SAFETY: plain calls with valid pointers.
    let wanted = unsafe {
        encoder.Initialize(&SHCreateMemStream(None)?, WICBitmapEncoderNoCache).ok()?;
        let (mut frame, mut bag) = (None, None);
        encoder.CreateNewFrame(&mut frame, &mut bag).ok()?;
        let frame = frame?;
        mode.apply(bag.as_ref()).ok()?;
        frame.Initialize(bag.as_ref()).ok()?;
        frame.SetSize(picture.width, picture.height).ok()?;
        let mut wanted = guid(picture.format.guid());
        frame.SetPixelFormat(&mut wanted).ok()?;
        wanted
    };
    Pixels::read(&wic_codecs_tests::bitmap(picture).cast().ok()?, &wanted).ok()
}

/// Writes pixels as a file with an encoder, everything an application does from the new encoder to the
/// finished file, and returns the stream that holds the file.
pub fn encode(encoder: &IWICBitmapEncoder, pixels: &Pixels, mode: Mode) -> windows_core::Result<IStream> {
    // SAFETY: plain calls with valid pointers; the pixel buffer holds the rows passed.
    unsafe {
        let stream = SHCreateMemStream(None).ok_or(windows::Win32::Foundation::E_OUTOFMEMORY)?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let (mut frame, mut bag) = (None, None);
        encoder.CreateNewFrame(&mut frame, &mut bag)?;
        let frame = frame.ok_or(windows::Win32::Foundation::E_FAIL)?;
        mode.apply(bag.as_ref())?;
        frame.Initialize(bag.as_ref())?;
        frame.SetSize(pixels.width, pixels.height)?;
        let mut format = pixels.format;
        frame.SetPixelFormat(&mut format)?;
        frame.WritePixels(pixels.height, pixels.stride, &pixels.data)?;
        frame.Commit()?;
        encoder.Commit()?;
        Ok(stream)
    }
}

/// Writes pixels with a new encoder of a codec and returns the file.
#[must_use]
pub fn encode_file(codec: Codec, format: &Format, pixels: &Pixels, mode: Mode) -> Option<Vec<u8>> {
    let stream = encode(&encoder(codec, format)?, pixels, mode).ok()?;
    Some(stream_bytes(&stream))
}

/// Reads the first frame of a file into a buffer with a decoder, everything an application does from the new
/// decoder to the pixels. The rows are as long as the buffer allows, whatever the pixel format.
pub fn decode(
    decoder: &IWICBitmapDecoder,
    file: &IStream,
    side: u32,
    buffer: &mut [u8],
) -> windows_core::Result<GUID> {
    // SAFETY: plain calls with valid pointers; the buffer has the size passed.
    unsafe {
        file.Seek(0, STREAM_SEEK_SET, None)?;
        decoder.Initialize(file, WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let stride = buffer.len() as u32 / side;
        frame.CopyPixels(std::ptr::null(), stride, buffer)?;
        frame.GetPixelFormat()
    }
}

/// Reads the first frame of a file made to fit a square of [`THUMBNAIL`] pixels, through the scaler of
/// Windows, which lets a decoder that can decode to a smaller size do so.
pub fn thumbnail(
    decoder: &IWICBitmapDecoder,
    file: &IStream,
    side: u32,
    buffer: &mut [u8],
) -> windows_core::Result<()> {
    // SAFETY: plain calls with valid pointers; the buffer has the size passed.
    unsafe {
        file.Seek(0, STREAM_SEEK_SET, None)?;
        decoder.Initialize(file, WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let scaler = factory().CreateBitmapScaler()?;
        let small = THUMBNAIL.min(side);
        scaler.Initialize(&frame, small, small, WICBitmapInterpolationModeFant)?;
        let stride = buffer.len() as u32 / side;
        scaler.CopyPixels(std::ptr::null(), stride, &mut buffer[..(stride * small) as usize])
    }
}

/// Returns how far, in decibels, what a decoder reads from a file is from a picture: infinite when nothing
/// was lost, `None` when the decoder does not read the file.
#[must_use]
pub fn distance(decoder: &IWICBitmapDecoder, file: &[u8], picture: &Picture) -> Option<f64> {
    // SAFETY: plain calls with valid pointers.
    let frame: IWICBitmapSource = unsafe {
        decoder.Initialize(&stream(file), WICDecodeMetadataCacheOnDemand).ok()?;
        decoder.GetFrame(0).ok()?.cast().ok()?
    };
    let decoded = wic_codecs_tests::convert(&frame, picture.format)?;
    (decoded.width == picture.width && decoded.height == picture.height).then(|| decoded.psnr(picture))
}

/// What one codec did with one format in one mode at one size, for the report.
#[derive(Clone, Debug)]
pub struct Record {
    /// The key of the format.
    pub format: &'static str,
    /// The mode.
    pub mode: Mode,
    /// The codec.
    pub codec: Codec,
    /// The side of the picture.
    pub size: u32,
    /// The size in bytes of the file the codec wrote; `None` when it wrote none.
    pub bytes: Option<usize>,
    /// How far the decoded file is from the picture, in decibels; infinite for a file that is the picture.
    pub psnr: Option<f64>,
    /// The most memory the process committed while the codec wrote the file, in bytes.
    pub encode_peak: Option<u64>,
    /// The most memory the process committed while the codec read the file the decoders read, in bytes.
    pub decode_peak: Option<u64>,
    /// The codec that wrote the file the decoders read.
    pub decoded: Codec,
}

impl Record {
    fn json(&self) -> String {
        fn number<T: ToString>(value: Option<T>) -> String {
            value.map_or("null".to_owned(), |value| value.to_string())
        }
        let psnr = self.psnr.filter(|psnr| psnr.is_finite()).map(|psnr| format!("{psnr:.2}"));
        format!(
            "{{\"format\":\"{}\",\"mode\":\"{}\",\"codec\":\"{}\",\"size\":{},\"bytes\":{},\"exact\":{},\"psnr\":{},\"encode_peak\":{},\"decode_peak\":{},\"decoded\":\"{}\"}}",
            self.format,
            self.mode.name(),
            self.codec.name(),
            self.size,
            number(self.bytes),
            self.psnr.is_some_and(f64::is_infinite),
            number(psnr),
            number(self.encode_peak),
            number(self.decode_peak),
            self.decoded.name(),
        )
    }

    /// The start of the line of a record: what says which record it is.
    fn key(&self) -> String {
        let line = self.json();
        line[..line.find(",\"bytes\"").unwrap_or(line.len())].to_owned()
    }
}

/// Writes the records next to the results of the benchmarks, where `cargo xtask bench-report` looks for
/// them, and returns where that is. Records of an earlier run that this run did not make again are kept.
pub fn save(records: &[Record]) -> std::io::Result<PathBuf> {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/wic-codecs-bench");
    std::fs::create_dir_all(&directory)?;
    let path = directory.join("records.json");
    let keys: Vec<String> = records.iter().map(Record::key).collect();
    let mut lines: Vec<String> = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .lines()
        .map(|line| line.trim().trim_end_matches(',').to_owned())
        .filter(|line| line.starts_with('{') && !keys.iter().any(|key| line.starts_with(key.as_str())))
        .collect();
    lines.extend(records.iter().map(Record::json));
    std::fs::write(&path, format!("[\n  {}\n]\n", lines.join(",\n  ")))?;
    Ok(path)
}

/// Notes next to the records which DLL of WicCodecsSharp was measured, for the report.
pub fn note_sharp() -> std::io::Result<()> {
    let note = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/wic-codecs-bench/sharp.txt");
    match sharp_path() {
        Some(path) => std::fs::write(note, std::path::absolute(path)?.to_string_lossy().as_bytes()),
        None => std::fs::remove_file(note).or(Ok(())),
    }
}
