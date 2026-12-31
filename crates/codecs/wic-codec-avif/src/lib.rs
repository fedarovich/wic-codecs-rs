//! The AVIF backend of the WIC codecs, on libavif, with dav1d to decode and libaom to encode.
//!
//! Reads still images, grids of them and image sequences of 8, 10 and 12 bits, in any chroma layout, with
//! alpha, and writes them: as 8 or 16-bit BGR(A), RGB(A) or gray pixels. Rotation, mirroring and the clean
//! aperture of a file are applied, as the format asks of every reader. The ICC profile, EXIF and XMP are
//! carried both ways.
//!
//! libavif decodes a frame as a whole, into planes it keeps; the decoder converts only the region asked
//! for, straight into the buffer of the caller. The encoder converts rows to planes as they arrive, so one
//! copy of a frame exists, and splits very large images into a grid of cells that are coded one by one.

mod common;
mod decoder;
mod encoder;

use wic_codecs_core::{Decoder, Encoder, Result, Sink, Source};

pub use decoder::AvifDecoder;
pub use encoder::AvifEncoder;

/// Opens an AVIF file: parses its boxes, without decoding a frame.
///
/// # Errors
///
/// [`wic_codecs_core::Error::BadImage`] when the stream does not hold an AVIF image,
/// [`wic_codecs_core::Error::Unsupported`] for a file the library cannot decode, or the error of reading it.
pub fn open(source: Box<dyn Source>) -> Result<Box<dyn Decoder>> {
    Ok(Box::new(AvifDecoder::new(source)?))
}

/// Creates an AVIF encoder that writes to a sink.
///
/// # Errors
///
/// None at present; the signature is that of every backend.
pub fn create(sink: Box<dyn Sink>) -> Result<Box<dyn Encoder>> {
    Ok(Box::new(AvifEncoder::new(sink)))
}
