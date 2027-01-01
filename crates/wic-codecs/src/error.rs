//! The boundary between the codecs and COM: errors become `HRESULT`s and panics stop here.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, MutexGuard};

use wic_codecs_core::Error;
use windows::Win32::Foundation::{E_POINTER, E_UNEXPECTED};
use windows_core::HRESULT;

use crate::log;

// The codes of WIC, under the names the codecs use for them: the codec has no stream yet, the call does not
// fit the state of the codec, and so on.
pub(crate) use windows::Win32::Foundation::{
    WINCODEC_ERR_CODECNOTHUMBNAIL as NO_THUMBNAIL, WINCODEC_ERR_INSUFFICIENTBUFFER as INSUFFICIENT_BUFFER,
    WINCODEC_ERR_NOTINITIALIZED as NOT_INITIALIZED, WINCODEC_ERR_PALETTEUNAVAILABLE as PALETTE_UNAVAILABLE,
    WINCODEC_ERR_PROPERTYNOTFOUND as PROPERTY_NOT_FOUND,
    WINCODEC_ERR_PROPERTYNOTSUPPORTED as PROPERTY_NOT_SUPPORTED,
    WINCODEC_ERR_PROPERTYUNEXPECTEDTYPE as PROPERTY_UNEXPECTED_TYPE,
    WINCODEC_ERR_UNSUPPORTEDOPERATION as UNSUPPORTED_OPERATION, WINCODEC_ERR_WRONGSTATE as WRONG_STATE,
};

/// What a COM method of the codecs fails with.
#[derive(Debug)]
pub(crate) enum Failure {
    /// An error of a codec.
    Codec(Error),
    /// An error with a fixed `HRESULT`: a state or argument the COM layer itself refuses, or the error of a
    /// call into Windows.
    Com(HRESULT),
}

impl Failure {
    fn hresult(&self) -> HRESULT {
        match self {
            Failure::Codec(error) => HRESULT(error.hresult()),
            Failure::Com(hresult) => *hresult,
        }
    }

    fn message(&self) -> String {
        match self {
            Failure::Codec(error) => error.to_string(),
            Failure::Com(hresult) => hresult.message(),
        }
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Failure::Codec(error)
    }
}

impl From<HRESULT> for Failure {
    fn from(hresult: HRESULT) -> Self {
        Failure::Com(hresult)
    }
}

impl From<windows_core::Error> for Failure {
    fn from(error: windows_core::Error) -> Self {
        Failure::Com(error.code())
    }
}

/// The result of the body of a COM method.
pub(crate) type ComResult<T> = Result<T, Failure>;

/// Runs the body of a COM method: errors are logged and become `HRESULT`s, and a panic becomes `E_UNEXPECTED`
/// instead of unwinding into the host.
pub(crate) fn guard<T>(
    operation: &'static str,
    body: impl FnOnce() -> ComResult<T>,
) -> windows_core::Result<T> {
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(failure)) => {
            let hresult = failure.hresult();
            log::failed(operation, hresult.0, &failure.message());
            Err(windows_core::Error::from_hresult(hresult))
        }
        Err(payload) => {
            log::panicked(operation, panic_message(payload.as_ref()));
            Err(windows_core::Error::from_hresult(E_UNEXPECTED))
        }
    }
}

fn panic_message(payload: &(dyn Any + Send)) -> &str {
    if let Some(text) = payload.downcast_ref::<&str>() {
        text
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text
    } else {
        "a panic without a message"
    }
}

/// Locks the state of an object. A lock poisoned by a panic stays refused: what it guards may be half-changed.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> ComResult<MutexGuard<'_, T>> {
    mutex.lock().map_err(|_| Failure::Com(E_UNEXPECTED))
}

/// Returns the reference behind an out-pointer of a COM method, or `E_POINTER` when the caller passed null.
///
/// # Safety
///
/// A pointer that is not null must be valid for writes of a `T`, as the COM contract of the method requires.
pub(crate) unsafe fn out<'a, T>(pointer: *mut T) -> ComResult<&'a mut T> {
    // SAFETY: the caller guarantees that a non-null pointer is valid for writes.
    unsafe { pointer.as_mut() }.ok_or(Failure::Com(E_POINTER))
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation as wic;
    use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, E_OUTOFMEMORY};

    use super::*;

    /// The core crate knows nothing of Windows and spells the codes out: here they meet the ones Windows
    /// defines.
    #[test]
    fn the_codes_of_the_core_are_the_codes_of_windows() {
        for (core, windows) in [
            (Error::E_INVALIDARG, E_INVALIDARG),
            (Error::E_OUTOFMEMORY, E_OUTOFMEMORY),
            (Error::E_FAIL, E_FAIL),
            (Error::E_UNEXPECTED, E_UNEXPECTED),
            (Error::WINCODEC_ERR_WRONGSTATE, wic::WINCODEC_ERR_WRONGSTATE),
            (Error::WINCODEC_ERR_UNKNOWNIMAGEFORMAT, wic::WINCODEC_ERR_UNKNOWNIMAGEFORMAT),
            (Error::WINCODEC_ERR_FRAMEMISSING, wic::WINCODEC_ERR_FRAMEMISSING),
            (Error::WINCODEC_ERR_BADIMAGE, wic::WINCODEC_ERR_BADIMAGE),
            (Error::WINCODEC_ERR_STREAMWRITE, wic::WINCODEC_ERR_STREAMWRITE),
            (Error::WINCODEC_ERR_STREAMREAD, wic::WINCODEC_ERR_STREAMREAD),
            (Error::WINCODEC_ERR_UNSUPPORTEDPIXELFORMAT, wic::WINCODEC_ERR_UNSUPPORTEDPIXELFORMAT),
            (Error::WINCODEC_ERR_UNSUPPORTEDOPERATION, wic::WINCODEC_ERR_UNSUPPORTEDOPERATION),
            (Error::WINCODEC_ERR_IMAGESIZEOUTOFRANGE, wic::WINCODEC_ERR_IMAGESIZEOUTOFRANGE),
            (Error::WINCODEC_ERR_PROPERTYUNEXPECTEDTYPE, wic::WINCODEC_ERR_PROPERTYUNEXPECTEDTYPE),
        ] {
            assert_eq!(HRESULT(core), windows, "{core:#010X}");
        }
    }
}
