//! The JPEG 2000 backend of the WIC codecs, on OpenJPEG.
//!
//! Reads JP2 files and bare codestreams, including HTJ2K, with any number of bits up to 16, in gray, RGB,
//! YCbCr and CMYK, with or without alpha, and writes all of those but HTJ2K. The ICC profile, the resolution
//! and the EXIF and XMP boxes of a JP2 file are read and written.
//!
//! The library decodes into planes of 32-bit samples, so a frame is decoded in strips that keep those planes
//! small; a part of a frame costs about what its pixels cost, and the resolution levels of the wavelet give
//! smaller sizes for less work. The encoder hands the library one row of tiles at a time.

mod container;
mod decoder;
mod encoder;
mod stream;

use wic_codecs_core::{Decoder, Encoder, Result, Sink, Source};

pub use decoder::Jpeg2000Decoder;
pub use encoder::Jpeg2000Encoder;

/// Opens a JPEG 2000 file: reads its header.
///
/// # Errors
///
/// [`wic_codecs_core::Error::BadImage`] when the stream does not hold a JPEG 2000 image, or the error of
/// reading it.
pub fn open(source: Box<dyn Source>) -> Result<Box<dyn Decoder>> {
    Ok(Box::new(Jpeg2000Decoder::new(source)?))
}

/// Creates a JPEG 2000 encoder that writes to a sink.
///
/// # Errors
///
/// None at present; the signature is that of every backend.
pub fn create(sink: Box<dyn Sink>) -> Result<Box<dyn Encoder>> {
    Ok(Box::new(Jpeg2000Encoder::new(sink)))
}
