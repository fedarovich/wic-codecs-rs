//! The codecs as an installer, or `regsvr32`, left them in the registry of this machine.
//!
//! The test reads the real registry, so it only runs when asked for, after an installation:
//!
//! ```text
//! set WICCODECSRS_EXPECT_FORMATS=default
//! cargo test -p wic-codecs-tests --test registered -- --ignored
//! ```
//!
//! The file is not called `installed`: Windows takes a 32-bit program with such a name for an installer and
//! wants it elevated.
//!
//! `WICCODECSRS_EXPECT_FORMATS` names the formats that must be registered: keys separated by `;` or `,`,
//! `default` for the formats an installation selects by itself, `all`, or `none`. Every other format of the
//! build must not be registered. A test program sees the registration for programs of its own kind: a 32-bit
//! one the x86 DLL, a 64-bit one the DLL of the system.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use wic_codecs_core::PixelFormat;
use wic_codecs_core::formats::{self, Format};
use wic_codecs_core::registration::select_formats;
use wic_codecs_tests::{
    Picture, available, convert, encode, factory, guid, init, quick, read_source, stream,
};
use windows::Win32::Foundation::REGDB_E_CLASSNOTREG;
use windows::Win32::Graphics::Imaging::{
    GUID_VendorMicrosoft, IWICBitmapDecoder, IWICBitmapEncoder, IWICBitmapSource,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows_core::{GUID, Interface};

const EXPECT_VARIABLE: &str = "WICCODECSRS_EXPECT_FORMATS";
const HEIC: bool = cfg!(feature = "heic");

fn expected() -> Vec<&'static Format> {
    let selection = std::env::var(EXPECT_VARIABLE)
        .unwrap_or_else(|_| panic!("set {EXPECT_VARIABLE} to the formats that are installed"));
    match selection.trim().to_ascii_lowercase().as_str() {
        "none" => Vec::new(),
        "default" => select_formats(None, HEIC).unwrap(),
        _ => select_formats(Some(&selection), HEIC)
            .unwrap_or_else(|key| panic!("{EXPECT_VARIABLE} names {key}, which is no format of this build")),
    }
}

fn create<T: Interface>(clsid: GUID) -> windows_core::Result<T> {
    // SAFETY: a plain COM activation.
    unsafe { CoCreateInstance(&clsid, None, CLSCTX_INPROC_SERVER) }
}

#[test]
#[ignore = "reads the registry of this machine: run it after installing the codecs"]
fn the_registered_codecs_are_the_expected_ones() {
    init();
    let expected = expected();
    let vendor = guid(formats::VENDOR);
    let picture = Picture::test(PixelFormat::Bgr24, 96, 64);
    for format in available() {
        let key = format.key;
        let decoder_clsid = guid(format.decoder_clsid());
        let encoder_clsid = guid(format.encoder_clsid());
        let decoder = create::<IWICBitmapDecoder>(decoder_clsid);
        let encoder = create::<IWICBitmapEncoder>(encoder_clsid);
        if !expected.iter().any(|other| other.id == format.id) {
            assert_eq!(decoder.map(|_| ()).unwrap_err().code(), REGDB_E_CLASSNOTREG, "{key} decoder");
            assert_eq!(encoder.map(|_| ()).unwrap_err().code(), REGDB_E_CLASSNOTREG, "{key} encoder");
            continue;
        }
        decoder.unwrap_or_else(|error| panic!("the {key} decoder is not registered: {error}"));
        encoder.unwrap_or_else(|error| panic!("the {key} encoder is not registered: {error}"));

        // The registered encoder writes a file, and WIC finds the registered decoder for it by its first bytes
        let factory = factory();
        // SAFETY: plain calls with valid arguments.
        let found = unsafe { factory.CreateEncoder(&guid(format.container_format()), &vendor) }
            .unwrap_or_else(|error| panic!("WIC finds no {key} encoder: {error}"));
        // SAFETY: plain calls.
        let found_clsid = unsafe { found.GetEncoderInfo().unwrap().GetCLSID() }.unwrap();
        assert_eq!(found_clsid, encoder_clsid, "{key}: WIC found another encoder");

        let file = encode(format.id, &picture, &quick(format.id)).unwrap();
        // SAFETY: plain calls with valid arguments.
        let decoder = unsafe {
            factory.CreateDecoderFromStream(&stream(&file), &vendor, WICDecodeMetadataCacheOnDemand)
        }
        .unwrap_or_else(|error| panic!("WIC finds no decoder for a {key} file: {error}"));
        // SAFETY: plain calls.
        let found_clsid = unsafe { decoder.GetDecoderInfo().unwrap().GetCLSID() }.unwrap();
        assert_eq!(found_clsid, decoder_clsid, "{key}: WIC found another decoder");

        // SAFETY: a plain call.
        let frame: IWICBitmapSource = unsafe { decoder.GetFrame(0) }.unwrap().cast().unwrap();
        let decoded = read_source(&frame).unwrap();
        assert_eq!((decoded.width, decoded.height), (picture.width, picture.height), "{key}");
        let decoded = convert(&frame, PixelFormat::Bgr24).unwrap();
        assert!(decoded.psnr(&picture) > 25.0, "{key}: {:.1} dB", decoded.psnr(&picture));
    }
}

/// Prints which decoder WIC hands out for a file of every format, to an application without a preference and to
/// one that prefers the codecs of Microsoft, as WPF does, and which encoder it hands out for the format when no
/// vendor is named. Nothing is asserted: what Windows chooses is its own business, and the README says what
/// was seen.
#[test]
#[ignore = "reads the registry of this machine: run it after installing the codecs"]
fn which_codecs_wic_chooses() {
    init();
    let picture = Picture::test(PixelFormat::Bgr24, 96, 64);
    let factory = factory();
    let name = |vendor: *const GUID, file: &[u8]| {
        // SAFETY: plain calls with valid arguments; the vendor is null or points to a GUID that outlives the call.
        unsafe {
            let decoder = match factory.CreateDecoderFromStream(
                &stream(file),
                vendor,
                WICDecodeMetadataCacheOnDemand,
            ) {
                Ok(decoder) => decoder,
                Err(error) => return format!("none ({:#010X})", error.code().0),
            };
            let info = decoder.GetDecoderInfo().unwrap();
            let mut text = [0u16; 128];
            let mut length = 0;
            info.GetFriendlyName(&mut text, &mut length).unwrap();
            String::from_utf16_lossy(&text[..(length as usize).saturating_sub(1)])
        }
    };
    let encoder = |container: GUID| {
        // SAFETY: plain calls with valid arguments.
        unsafe {
            let encoder = match factory.CreateEncoder(&container, std::ptr::null()) {
                Ok(encoder) => encoder,
                Err(error) => return format!("none ({:#010X})", error.code().0),
            };
            let info = encoder.GetEncoderInfo().unwrap();
            let mut text = [0u16; 128];
            let mut length = 0;
            info.GetFriendlyName(&mut text, &mut length).unwrap();
            String::from_utf16_lossy(&text[..(length as usize).saturating_sub(1)])
        }
    };
    for format in available() {
        let file = encode(format.id, &picture, &quick(format.id)).unwrap();
        println!(
            "{}: no preference -> {} | Microsoft preferred -> {} | encoder without a vendor -> {}",
            format.key,
            name(std::ptr::null(), &file),
            name(&GUID_VendorMicrosoft, &file),
            encoder(guid(format.container_format()))
        );
    }
}
