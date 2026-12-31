//! The JPEG XL backend of the WIC codecs, on libjxl.
//!
//! Reads and writes lossy and lossless JPEG XL, still and animated, in gray or color with or without alpha,
//! with 8-bit, 16-bit, half and float samples, and the ICC profile, EXIF and XMP of a file.
//!
//! A file is read in pieces as the library asks for them, and the library hands decoded pixels over in runs
//! that go straight into the buffer of the caller. The encoder gives the library its pixels through the
//! chunked-frame interface and takes the file through the output processor, so neither side holds a second
//! copy of the image or of the file.

mod common;
mod decoder;
mod encoder;

use wic_codecs_core::{Decoder, Encoder, Result, Sink, Source};

pub use decoder::JpegXlDecoder;
pub use encoder::JpegXlEncoder;

/// Opens a JPEG XL file: reads its header and, for an animation, the headers of its frames.
///
/// # Errors
///
/// [`wic_codecs_core::Error::BadImage`] when the stream does not hold a JPEG XL file, or the error of reading it.
pub fn open(source: Box<dyn Source>) -> Result<Box<dyn Decoder>> {
    Ok(Box::new(JpegXlDecoder::new(source)?))
}

/// Creates a JPEG XL encoder that writes to a sink.
///
/// # Errors
///
/// [`wic_codecs_core::Error::OutOfMemory`] when the library cannot create its encoder.
pub fn create(sink: Box<dyn Sink>) -> Result<Box<dyn Encoder>> {
    Ok(Box::new(JpegXlEncoder::new(sink)?))
}
