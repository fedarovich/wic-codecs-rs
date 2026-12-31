//! The error manager of libjpeg: fatal errors leave the library as Rust panics and are caught here.

use std::ffi::CStr;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use jpeg_sys::{JMSG_LENGTH_MAX, j_common_ptr, jpeg_error_mgr, jpeg_std_error};

/// What `error_exit` unwinds with.
pub(crate) struct LibraryError(pub(crate) String);

/// Unwinds out of the library with a message; for the callbacks of the stream managers.
pub(crate) fn fail(message: &str) -> ! {
    resume_unwind(Box::new(LibraryError(message.to_owned())))
}

/// `error_exit` of the error manager: formats the message and unwinds instead of exiting.
unsafe extern "C-unwind" fn error_exit(cinfo: j_common_ptr) {
    let mut buffer = [0 as core::ffi::c_char; JMSG_LENGTH_MAX as usize];
    // SAFETY: libjpeg calls this with its own valid object, whose error manager `error_manager` set up; the
    // buffer has the size format_message requires.
    let message = unsafe {
        if let Some(format_message) = (*(*cinfo).err).format_message {
            format_message(cinfo, buffer.as_mut_ptr());
        }
        CStr::from_ptr(buffer.as_ptr()).to_string_lossy().into_owned()
    };
    // Not a panic in the sense of a bug: no panic hook runs, the payload is caught by `call`
    resume_unwind(Box::new(LibraryError(message)));
}

/// `output_message` of the error manager: warnings (corrupt data the library decodes around) go nowhere.
unsafe extern "C-unwind" fn output_message(_cinfo: j_common_ptr) {}

/// Creates an error manager that unwinds on fatal errors. It is boxed because the library keeps its address.
pub(crate) fn error_manager() -> Box<jpeg_error_mgr> {
    let mut manager = Box::<jpeg_error_mgr>::default();
    // SAFETY: the structure is valid for the library to fill in.
    unsafe { jpeg_std_error(&mut *manager) };
    manager.error_exit = Some(error_exit);
    manager.output_message = Some(output_message);
    manager
}

/// Runs calls into the library and returns the message of the fatal error they stop with, if any.
///
/// After an error the object of the library must be aborted or destroyed before it is used again.
pub(crate) fn call<T>(body: impl FnOnce() -> T) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(body)).map_err(|payload| match payload.downcast::<LibraryError>() {
        Ok(error) => error.0,
        // A real panic of a callback: not ours to swallow
        Err(payload) => resume_unwind(payload),
    })
}
