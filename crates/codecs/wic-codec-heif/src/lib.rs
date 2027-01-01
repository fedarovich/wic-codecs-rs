//! The HEIC backend of the WIC codecs, on libheif, with libde265 to decode HEVC and Kvazaar to encode it.
//!
//! Reads the still images, grids, image collections and image sequences of HEIF files whose pictures are
//! coded as HEVC, JPEG, JPEG 2000 or without compression, of 8 to 16 bits, with alpha, and writes them: as
//! 8 or 16-bit BGR(A), RGB(A) or gray pixels. Rotation, mirroring and cropping of a file are applied, as the
//! format asks of every reader. The ICC profile, EXIF and XMP are carried both ways.
//!
//! Large images are grids of tiles in this format. The decoder decodes only the tiles a request touches
//! once an image is large, and the encoder codes a grid tile row by tile row as the rows arrive, so that
//! neither holds a whole image of any size.
//!
//! Kvazaar codes 8 bits with the chroma at half the resolution: that is what HEVC pictures are written as.
//! JPEG 2000 and uncompressed pictures keep more bits and every chroma layout, and are exact when asked to.

mod boxes;
mod common;
mod convert;
mod decoder;
mod encoder;
mod reader;

use wic_codecs_core::{Decoder, Encoder, Result, Sink, Source};

pub use decoder::HeifDecoder;
pub use encoder::HeifEncoder;

/// Opens a HEIF file: parses its boxes, without decoding a picture.
///
/// # Errors
///
/// [`wic_codecs_core::Error::BadImage`] when the stream does not hold a HEIF file,
/// [`wic_codecs_core::Error::Unsupported`] for a file the library cannot decode, or the error of reading it.
pub fn open(source: Box<dyn Source>) -> Result<Box<dyn Decoder>> {
    Ok(Box::new(HeifDecoder::new(source)?))
}

/// Creates a HEIF encoder that writes to a sink.
///
/// # Errors
///
/// [`wic_codecs_core::Error::OutOfMemory`] when the library cannot create its context.
pub fn create(sink: Box<dyn Sink>) -> Result<Box<dyn Encoder>> {
    Ok(Box::new(HeifEncoder::new(sink)?))
}
