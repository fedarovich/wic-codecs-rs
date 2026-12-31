//! The error type of the codecs and the `HRESULT` each error becomes.

use std::io;

/// The result of a codec operation.
pub type Result<T> = std::result::Result<T, Error>;

/// Why a codec operation failed.
///
/// Every error maps to one `HRESULT` ([`Error::hresult`]); the message goes to the log.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The stream does not hold an image of the format.
    #[error("the stream does not hold an image of this format")]
    UnknownFormat,

    /// The file is damaged or cut short.
    #[error("the image is damaged: {0}")]
    BadImage(String),

    /// The file uses a feature the codec does not implement.
    #[error("not supported: {0}")]
    Unsupported(String),

    /// The pixel format is not one the codec offers for this image.
    #[error("the pixel format is not supported here")]
    UnsupportedPixelFormat,

    /// An argument is out of range.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    /// An encoder option has a value the encoder cannot use.
    #[error("option {name}: {message}")]
    InvalidOption {
        /// The name of the option.
        name: &'static str,
        /// What is wrong with the value.
        message: String,
    },

    /// A method was called at the wrong time.
    #[error("called in the wrong state: {0}")]
    WrongState(&'static str),

    /// The frame does not exist.
    #[error("frame {0} does not exist")]
    FrameMissing(u32),

    /// Memory could not be allocated, or the image exceeds the memory limit.
    #[error("out of memory: {0}")]
    OutOfMemory(String),

    /// The image is larger than the format or the codec can handle.
    #[error("the image is too large: {0}")]
    TooLarge(String),

    /// Reading the stream of the host failed.
    #[error("reading the stream failed: {0}")]
    StreamRead(#[source] io::Error),

    /// Writing the stream of the host failed.
    #[error("writing the stream failed: {0}")]
    StreamWrite(#[source] io::Error),

    /// A native library reported a failure that fits none of the above.
    #[error("{library}: {message}")]
    Library {
        /// The library.
        library: &'static str,
        /// The message of the library.
        message: String,
    },

    /// A bug in the codec: a panic stopped at the COM boundary, or a state that should be impossible.
    #[error("internal error: {0}")]
    Internal(String),
}

impl Error {
    /// `E_INVALIDARG`.
    pub const E_INVALIDARG: i32 = 0x8007_0057_u32 as i32;
    /// `E_OUTOFMEMORY`.
    pub const E_OUTOFMEMORY: i32 = 0x8007_000E_u32 as i32;
    /// `E_FAIL`.
    pub const E_FAIL: i32 = 0x8000_4005_u32 as i32;
    /// `E_UNEXPECTED`.
    pub const E_UNEXPECTED: i32 = 0x8000_FFFF_u32 as i32;
    /// `WINCODEC_ERR_WRONGSTATE`.
    pub const WINCODEC_ERR_WRONGSTATE: i32 = 0x8898_2F04_u32 as i32;
    /// `WINCODEC_ERR_UNKNOWNIMAGEFORMAT`.
    pub const WINCODEC_ERR_UNKNOWNIMAGEFORMAT: i32 = 0x8898_2F07_u32 as i32;
    /// `WINCODEC_ERR_FRAMEMISSING`.
    pub const WINCODEC_ERR_FRAMEMISSING: i32 = 0x8898_2F62_u32 as i32;
    /// `WINCODEC_ERR_BADIMAGE`.
    pub const WINCODEC_ERR_BADIMAGE: i32 = 0x8898_2F60_u32 as i32;
    /// `WINCODEC_ERR_STREAMWRITE`.
    pub const WINCODEC_ERR_STREAMWRITE: i32 = 0x8898_2F71_u32 as i32;
    /// `WINCODEC_ERR_STREAMREAD`.
    pub const WINCODEC_ERR_STREAMREAD: i32 = 0x8898_2F72_u32 as i32;
    /// `WINCODEC_ERR_UNSUPPORTEDPIXELFORMAT`.
    pub const WINCODEC_ERR_UNSUPPORTEDPIXELFORMAT: i32 = 0x8898_2F80_u32 as i32;
    /// `WINCODEC_ERR_UNSUPPORTEDOPERATION`.
    pub const WINCODEC_ERR_UNSUPPORTEDOPERATION: i32 = 0x8898_2F81_u32 as i32;
    /// `WINCODEC_ERR_IMAGESIZEOUTOFRANGE`.
    pub const WINCODEC_ERR_IMAGESIZEOUTOFRANGE: i32 = 0x8898_2F45_u32 as i32;
    /// `WINCODEC_ERR_PROPERTYUNEXPECTEDTYPE`.
    pub const WINCODEC_ERR_PROPERTYUNEXPECTEDTYPE: i32 = 0x8898_2F8E_u32 as i32;

    /// Returns the `HRESULT` WIC is given for this error.
    #[must_use]
    pub fn hresult(&self) -> i32 {
        match self {
            Error::UnknownFormat => Self::WINCODEC_ERR_UNKNOWNIMAGEFORMAT,
            Error::BadImage(_) => Self::WINCODEC_ERR_BADIMAGE,
            Error::Unsupported(_) => Self::WINCODEC_ERR_UNSUPPORTEDOPERATION,
            Error::UnsupportedPixelFormat => Self::WINCODEC_ERR_UNSUPPORTEDPIXELFORMAT,
            Error::InvalidArgument(_) | Error::InvalidOption { .. } => Self::E_INVALIDARG,
            Error::WrongState(_) => Self::WINCODEC_ERR_WRONGSTATE,
            Error::FrameMissing(_) => Self::WINCODEC_ERR_FRAMEMISSING,
            Error::OutOfMemory(_) => Self::E_OUTOFMEMORY,
            Error::TooLarge(_) => Self::WINCODEC_ERR_IMAGESIZEOUTOFRANGE,
            Error::StreamRead(error) => stream_hresult(error).unwrap_or(Self::WINCODEC_ERR_STREAMREAD),
            Error::StreamWrite(error) => stream_hresult(error).unwrap_or(Self::WINCODEC_ERR_STREAMWRITE),
            Error::Library { .. } => Self::E_FAIL,
            Error::Internal(_) => Self::E_UNEXPECTED,
        }
    }

    /// Makes an error of a native library.
    pub fn library(library: &'static str, message: impl Into<String>) -> Self {
        Error::Library { library, message: message.into() }
    }

    /// Makes a [`Error::BadImage`].
    pub fn bad_image(message: impl Into<String>) -> Self {
        Error::BadImage(message.into())
    }

    /// Makes a [`Error::Unsupported`].
    pub fn unsupported(message: impl Into<String>) -> Self {
        Error::Unsupported(message.into())
    }

    /// Makes a [`Error::InvalidArgument`].
    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Error::InvalidArgument(message.into())
    }

    /// Turns an I/O error of a read into a codec error: a stream that ends early is a damaged image.
    #[must_use]
    pub fn from_read(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            Error::BadImage("the file ends early".to_owned())
        } else {
            Error::StreamRead(error)
        }
    }
}

// An out-of-memory condition reported by a stream stays an out-of-memory condition
fn stream_hresult(error: &io::Error) -> Option<i32> {
    (error.kind() == io::ErrorKind::OutOfMemory).then_some(Error::E_OUTOFMEMORY)
}

impl From<std::collections::TryReserveError> for Error {
    fn from(error: std::collections::TryReserveError) -> Self {
        Error::OutOfMemory(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_error_is_a_failure_hresult() {
        let errors = [
            Error::UnknownFormat,
            Error::bad_image("x"),
            Error::unsupported("x"),
            Error::UnsupportedPixelFormat,
            Error::invalid_argument("x"),
            Error::InvalidOption { name: "Quality", message: "x".into() },
            Error::WrongState("x"),
            Error::FrameMissing(3),
            Error::OutOfMemory("x".into()),
            Error::TooLarge("x".into()),
            Error::StreamRead(io::Error::other("x")),
            Error::StreamWrite(io::Error::other("x")),
            Error::library("lib", "x"),
            Error::Internal("x".into()),
        ];
        for error in errors {
            assert!(error.hresult() < 0, "{error} must be a failure");
        }
    }

    #[test]
    fn a_stream_that_ends_early_is_a_bad_image() {
        let error = Error::from_read(io::Error::from(io::ErrorKind::UnexpectedEof));
        assert_eq!(error.hresult(), Error::WINCODEC_ERR_BADIMAGE);
    }
}
