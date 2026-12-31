//! The boundary between the codecs and COM: errors become `HRESULT`s and panics stop here.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, MutexGuard};

use wic_codecs_core::Error;
use windows::Win32::Foundation::{E_POINTER, E_UNEXPECTED};
use windows_core::HRESULT;

use crate::log;

/// `WINCODEC_ERR_NOTINITIALIZED`: the codec has no stream yet.
pub(crate) const NOT_INITIALIZED: HRESULT = HRESULT(0x8898_2F0C_u32 as i32);
/// `WINCODEC_ERR_WRONGSTATE`: the call does not fit the state of the codec.
pub(crate) const WRONG_STATE: HRESULT = HRESULT(0x8898_2F04_u32 as i32);
/// `WINCODEC_ERR_UNSUPPORTEDOPERATION`.
pub(crate) const UNSUPPORTED_OPERATION: HRESULT = HRESULT(0x8898_2F81_u32 as i32);
/// `WINCODEC_ERR_CODECNOTHUMBNAIL`.
pub(crate) const NO_THUMBNAIL: HRESULT = HRESULT(0x8898_2F44_u32 as i32);
/// `WINCODEC_ERR_PALETTEUNAVAILABLE`.
pub(crate) const PALETTE_UNAVAILABLE: HRESULT = HRESULT(0x8898_2F45_u32 as i32);
/// `WINCODEC_ERR_INSUFFICIENTBUFFER`.
pub(crate) const INSUFFICIENT_BUFFER: HRESULT = HRESULT(0x8898_2F8C_u32 as i32);
/// `WINCODEC_ERR_PROPERTYNOTSUPPORTED`.
pub(crate) const PROPERTY_NOT_SUPPORTED: HRESULT = HRESULT(0x8898_2F41_u32 as i32);
/// `WINCODEC_ERR_PROPERTYUNEXPECTEDTYPE`.
pub(crate) const PROPERTY_UNEXPECTED_TYPE: HRESULT = HRESULT(0x8898_2F8E_u32 as i32);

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
