//! The JPEG XR backend of the WIC codecs, on jxrlib.
//!
//! Reads and writes every pixel format the library has that Windows has too: 8 and 16-bit integers, half and
//! single-precision floats, fixed point, packed 5, 6 and 10-bit channels, black and white, RGBE, CMYK, with
//! or without alpha. A file is decoded in its own format; the ICC profile, the XMP packet and the EXIF and
//! GPS directories are read and written.
//!
//! The decoder asks the library for the region and the size it needs (a half down to a sixteenth), and the
//! library writes into the buffer of the caller. The encoder hands the library bands of 16 rows as they
//! arrive, so neither side holds the image.

mod decoder;
mod encoder;
mod glue;
mod stream;

use wic_codecs_core::{Decoder, Encoder, Result, Sink, Source};

pub use decoder::JpegXrDecoder;
pub use encoder::JpegXrEncoder;

/// Opens a JPEG XR file: reads its container and the header of its image.
///
/// # Errors
///
/// [`wic_codecs_core::Error::BadImage`] when the stream does not hold a JPEG XR image,
/// [`wic_codecs_core::Error::Unsupported`] when its pixel format is one Windows has no name for, or the
/// error of reading it.
pub fn open(source: Box<dyn Source>) -> Result<Box<dyn Decoder>> {
    Ok(Box::new(JpegXrDecoder::new(source)?))
}

/// Creates a JPEG XR encoder that writes to a sink.
///
/// # Errors
///
/// None at present; the signature is that of every backend.
pub fn create(sink: Box<dyn Sink>) -> Result<Box<dyn Encoder>> {
    Ok(Box::new(JpegXrEncoder::new(sink)))
}
