//! The WebP backend of the WIC codecs, on libwebp.
//!
//! Reads and writes lossy, lossless and near-lossless WebP, still and animated, with and without alpha, and
//! the ICC, EXIF and XMP chunks of the extended format.
//!
//! libwebp decodes from memory, so a file is read whole before it is opened; the pixels of a still image are
//! decoded straight into the buffer of the caller, at any size not larger than the image.

mod decoder;
mod encoder;

use wic_codecs_core::{Decoder, Encoder, Result, Sink, Source};

pub use decoder::WebpDecoder;
pub use encoder::WebpEncoder;

/// Opens a WebP file: reads it and parses its structure.
///
/// # Errors
///
/// [`wic_codecs_core::Error::BadImage`] when the stream does not hold a WebP file, or the error of reading it.
pub fn open(source: Box<dyn Source>) -> Result<Box<dyn Decoder>> {
    Ok(Box::new(WebpDecoder::new(source)?))
}

/// Creates a WebP encoder that writes to a sink.
///
/// # Errors
///
/// None at present; the signature is that of every backend.
pub fn create(sink: Box<dyn Sink>) -> Result<Box<dyn Encoder>> {
    Ok(Box::new(WebpEncoder::new(sink)))
}
