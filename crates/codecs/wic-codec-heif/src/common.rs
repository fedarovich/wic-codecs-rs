//! What the decoder and the encoder share: the objects of the library and its errors.

use std::ffi::CStr;
use std::io;
use std::sync::Once;

use heif_sys::*;
use wic_codecs_core::Error;

/// Prepares the library: registers the codecs that are built into it. Done once, and never undone, since
/// the library may be in use for as long as the process lives.
pub(crate) fn init() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        // A library that cannot prepare itself fails every call that follows, which is reported there.
        // SAFETY: a plain call; null asks for the defaults.
        let _ = unsafe { heif_init(std::ptr::null_mut()) };
    });
}

/// Declares the owner of an object of the library, which releases it once.
macro_rules! owner {
    ($(#[$doc:meta])* $name:ident, $raw:ty, $release:ident) => {
        $(#[$doc])*
        pub(crate) struct $name(pub(crate) *mut $raw);

        impl Drop for $name {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    // SAFETY: the object was created by the library and is released once.
                    unsafe { $release(self.0) };
                }
            }
        }
    };
}

owner!(
    /// A file that is read or written.
    Context,
    heif_context,
    heif_context_free
);
owner!(
    /// A picture of a file.
    Handle,
    heif_image_handle,
    heif_image_handle_release
);
owner!(
    /// Pixels.
    Image,
    heif_image,
    heif_image_release
);
owner!(
    /// A sequence of pictures.
    Track,
    heif_track,
    heif_track_release
);
owner!(
    /// An encoder of pictures.
    Coder,
    heif_encoder,
    heif_encoder_release
);
owner!(
    /// How pictures are decoded.
    DecodingOptions,
    heif_decoding_options,
    heif_decoding_options_free
);
owner!(
    /// How pictures are encoded.
    EncodingOptions,
    heif_encoding_options,
    heif_encoding_options_free
);
owner!(
    /// How the pictures of a sequence are encoded.
    SequenceOptions,
    heif_sequence_encoding_options,
    heif_sequence_encoding_options_release
);
owner!(
    /// The colors of a picture, as code points.
    Nclx,
    heif_color_profile_nclx,
    heif_nclx_color_profile_free
);

impl Context {
    /// Creates an empty file.
    pub(crate) fn new() -> Result<Self, Error> {
        init();
        // SAFETY: a plain call.
        let context = unsafe { heif_context_alloc() };
        if context.is_null() {
            return Err(Error::OutOfMemory("libheif cannot create a context".into()));
        }
        Ok(Self(context))
    }
}

/// Returns what the library says about an error. The text may belong to the object the call was made on,
/// so it is copied before anything else is done with that.
pub(crate) fn message(error: &heif_error) -> String {
    if error.message.is_null() {
        return format!("error {}.{}", error.code, error.subcode);
    }
    // SAFETY: the library ends its messages with a zero.
    let text = unsafe { CStr::from_ptr(error.message) }.to_string_lossy();
    if text.is_empty() { format!("error {}.{}", error.code, error.subcode) } else { text.into_owned() }
}

/// Makes the error of a call of the library that failed while reading.
pub(crate) fn read_error(error: &heif_error, stream: Option<io::Error>) -> Error {
    if let Some(stream) = stream {
        return Error::from_read(stream);
    }
    let text = format!("libheif: {}", message(error));
    #[allow(non_upper_case_globals, reason = "the constants are named by the library")]
    match (error.code, error.subcode) {
        (heif_error_Memory_allocation_error, heif_suberror_Security_limit_exceeded) => Error::TooLarge(text),
        (_, heif_suberror_Security_limit_exceeded) => Error::TooLarge(text),
        (heif_error_Memory_allocation_error, _) => Error::OutOfMemory(text),
        (heif_error_Unsupported_filetype | heif_error_Unsupported_feature, _) => Error::Unsupported(text),
        _ => Error::BadImage(text),
    }
}

/// Makes the error of a call of the library that failed while writing.
pub(crate) fn write_error(error: &heif_error) -> Error {
    let text = message(error);
    #[allow(non_upper_case_globals, reason = "the constants are named by the library")]
    match error.code {
        heif_error_Memory_allocation_error => Error::OutOfMemory(format!("libheif: {text}")),
        heif_error_Unsupported_feature | heif_error_Unsupported_filetype => {
            Error::Unsupported(format!("libheif: {text}"))
        }
        _ => Error::library("libheif", text),
    }
}

/// Whether a call of the library succeeded.
pub(crate) fn ok(error: &heif_error) -> bool {
    error.code == heif_error_Ok
}
