//! The format backends behind the COM objects.

#[cfg(not(feature = "heic"))]
use wic_codecs_core::Error;
use wic_codecs_core::formats::FormatId;
use wic_codecs_core::{Decoder, Encoder, Result, Sink, Source};

/// Opens a file with the decoder of a format. The header is read; pixels are not.
pub(crate) fn open_decoder(format: FormatId, source: Box<dyn Source>) -> Result<Box<dyn Decoder>> {
    match format {
        FormatId::Jpeg => wic_codec_jpeg::open(source),
        FormatId::WebP => wic_codec_webp::open(source),
        FormatId::JpegXl => wic_codec_jxl::open(source),
        FormatId::Jpeg2000 => wic_codec_jp2::open(source),
        FormatId::JpegXr => wic_codec_jxr::open(source),
        FormatId::Avif => wic_codec_avif::open(source),
        #[cfg(feature = "heic")]
        FormatId::Heic => wic_codec_heif::open(source),
        #[cfg(not(feature = "heic"))]
        FormatId::Heic => Err(Error::unsupported("the HEIC decoder is not part of this build")),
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
        #[cfg(feature = "heic")]
        FormatId::Heic => wic_codec_heif::create(sink),
        #[cfg(not(feature = "heic"))]
        FormatId::Heic => Err(Error::unsupported("the HEIC encoder is not part of this build")),
    }
}
