//! The JPEG backend of the WIC codecs, on libjpeg-turbo.
//!
//! Reads and writes baseline, extended, progressive, arithmetic-coded and lossless JPEG with 8-bit, 12-bit and
//! (lossless) 2- to 16-bit samples, in gray, YCbCr/RGB and CMYK/YCCK.
//!
//! libjpeg reports a fatal error by calling a function that must not return. Here that function unwinds with
//! a Rust panic that carries the message, through the frames of the library, which are written to be left by
//! `longjmp` and hold nothing that needs cleaning up; every call into the library is wrapped to catch it.

mod decoder;
mod encoder;
mod error;

use wic_codecs_core::{Decoder, Encoder, Result, Sink, Source};

pub use decoder::JpegDecoder;
pub use encoder::JpegEncoder;

/// Opens a JPEG file: reads its header and its metadata segments.
///
/// # Errors
///
/// [`wic_codecs_core::Error::BadImage`] when the stream does not hold a JPEG file libjpeg-turbo reads, or the
/// error of reading the stream.
pub fn open(source: Box<dyn Source>) -> Result<Box<dyn Decoder>> {
    Ok(Box::new(JpegDecoder::new(source)?))
}

/// Creates a JPEG encoder that writes to a sink.
///
/// # Errors
///
/// The error of the library when it cannot create its compressor.
pub fn create(sink: Box<dyn Sink>) -> Result<Box<dyn Encoder>> {
    Ok(Box::new(JpegEncoder::new(sink)?))
}
