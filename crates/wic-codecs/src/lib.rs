//! Windows Imaging Component codecs for JPEG, WebP, JPEG XL, JPEG 2000, JPEG XR, AVIF and HEIC.
//!
//! This crate is the COM layer: the `WicCodecsRs.dll` that applications load through WIC. It implements the
//! WIC interfaces over the format backends, which are built on the reference libraries of the formats:
//!
//! | Class | Interfaces |
//! |---|---|
//! | decoder | `IWICBitmapDecoder`, `IWICMetadataBlockReader` |
//! | decoder frame | `IWICBitmapFrameDecode`, `IWICBitmapSourceTransform`, `IWICMetadataBlockReader` |
//! | encoder | `IWICBitmapEncoder` |
//! | encoder frame | `IWICBitmapFrameEncode`, `IWICMetadataBlockWriter` |
//! | encoder options | `IPropertyBag2` |
//!
//! The DLL exports the four functions of an in-process COM server. The class identifiers, and everything else
//! that goes into the registry, come from the format table in `wic_codecs_core::formats`.
//!
//! No panic and no foreign exception leaves the DLL: every method runs inside [`error::guard`].

// The DLL is named like the product, and COM methods are named like COM methods
#![allow(non_snake_case)]

mod backends;
mod class_factory;
mod decoder;
mod encoder;
mod error;
mod log;
mod metadata;
mod property_bag;
mod register;
mod settings;
mod stream;
mod util;
mod variant;

use core::ffi::c_void;

use wic_codecs_core::formats;
use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, E_POINTER, E_UNEXPECTED, S_FALSE, S_OK};
use windows::Win32::System::Com::IClassFactory;
use windows_core::{ComObject, GUID, HRESULT, Interface};

use crate::class_factory::{ClassFactory, Kind};
use crate::error::guard;
use crate::util::from_guid;

/// Whether this build has the HEIC codec.
pub const HAS_HEIC: bool = register::HEIC;

fn to_hresult(result: windows_core::Result<()>) -> HRESULT {
    match result {
        Ok(()) => S_OK,
        Err(error) => error.code(),
    }
}

/// Hands out the class factory of a decoder or an encoder.
///
/// # Safety
///
/// The pointers must be valid as COM requires of `DllGetClassObject`: `rclsid` and `riid` point to GUIDs and
/// `ppv` to a pointer that can be written.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    to_hresult(guard("DllGetClassObject", || {
        if rclsid.is_null() || riid.is_null() || ppv.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: checked to be non-null; valid by the contract of the function.
        let clsid = unsafe {
            ppv.write(core::ptr::null_mut());
            from_guid(&*rclsid)
        };
        log::init();
        settings::init();
        let class = formats::by_decoder_clsid(clsid)
            .map(|format| (format, Kind::Decoder))
            .or_else(|| formats::by_encoder_clsid(clsid).map(|format| (format, Kind::Encoder)))
            .filter(|(format, _)| HAS_HEIC || !format.requires_heic);
        let Some((format, kind)) = class else {
            return Err(CLASS_E_CLASSNOTAVAILABLE.into());
        };
        let factory: IClassFactory = ComObject::new(ClassFactory::new(format, kind)).into_interface();
        // SAFETY: both pointers were checked and are valid by the contract of the function.
        unsafe { factory.query(riid, ppv) }.ok()?;
        Ok(())
    }))
}

/// Tells COM whether the DLL can be unloaded: never.
///
/// The libraries keep thread pools and the logging provider stays registered; neither survives an unload under
/// a host that goes on running.
#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}

/// Registers the codecs: for the machine when the caller may write there, otherwise for the current user.
///
/// The environment variable `WICCODECSRS_FORMATS` chooses the formats: a list of format keys separated by `;`
/// or `,`, or `all`. Without it the formats Windows has no codec of its own for are registered.
#[unsafe(no_mangle)]
pub extern "system" fn DllRegisterServer() -> HRESULT {
    log::init();
    to_hresult(guard("DllRegisterServer", register::register_module))
}

/// Removes the registration of every codec, from the current user and, when permitted, from the machine.
#[unsafe(no_mangle)]
pub extern "system" fn DllUnregisterServer() -> HRESULT {
    log::init();
    to_hresult(guard("DllUnregisterServer", register::unregister_module))
}

/// Keeps `E_UNEXPECTED` in one place for the modules that report a broken invariant.
#[allow(dead_code, reason = "used by modules that follow")]
const INTERNAL: HRESULT = E_UNEXPECTED;
