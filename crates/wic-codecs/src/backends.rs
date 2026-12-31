//! The format backends behind the COM objects.

use wic_codecs_core::formats::FormatId;
use wic_codecs_core::{Decoder, Encoder, Error, Result, Sink, Source};

/// Opens a file with the decoder of a format. The header is read; pixels are not.
pub(crate) fn open_decoder(format: FormatId, source: Box<dyn Source>) -> Result<Box<dyn Decoder>> {
    match format {
        FormatId::Jpeg => wic_codec_jpeg::open(source),
        FormatId::WebP => wic_codec_webp::open(source),
        FormatId::JpegXl => wic_codec_jxl::open(source),
        FormatId::Jpeg2000 => wic_codec_jp2::open(source),
        FormatId::JpegXr => wic_codec_jxr::open(source),
        FormatId::Avif => wic_codec_avif::open(source),
        _ => Err(Error::unsupported(format!("the {format:?} decoder is not part of this build"))),
    }
}

/// Creates the encoder of a format over a sink.
pub(crate) fn create_encoder(format: FormatId, sink: Box<dyn Sink>) -> Result<Box<dyn Encoder>> {
    match format {
        FormatId::Jpeg => wic_codec_jpeg::create(sink),
        FormatId::WebP => wic_codec_webp::create(sink),
        FormatId::JpegXl => wic_codec_jxl::create(sink),
        FormatId::Jpeg2000 => wic_codec_jp2::create(sink),
        FormatId::JpegXr => wic_codec_jxr::create(sink),
        FormatId::Avif => wic_codec_avif::create(sink),
        _ => Err(Error::unsupported(format!("the {format:?} encoder is not part of this build"))),
    }
}
