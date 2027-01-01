//! What the decoder and the encoder share: pixel layouts and errors.

use std::ffi::CStr;
use std::io;

use avif_sys::*;
use wic_codecs_core::{Alpha, Error, PixelFormat, Settings};

/// How the library is told about the pixels of a format.
#[derive(Copy, Clone, Debug)]
pub(crate) struct Layout {
    pub(crate) format: avifRGBFormat,
    pub(crate) depth: u32,
    pub(crate) premultiplied: bool,
    pub(crate) ignore_alpha: bool,
}

/// Returns how the library names the pixels of a format, when it has them.
pub(crate) fn layout(format: PixelFormat) -> Option<Layout> {
    use PixelFormat as P;
    let (rgb, depth) = match format {
        P::Bgra32 | P::Pbgra32 | P::Bgr32 => (AVIF_RGB_FORMAT_BGRA, 8),
        P::Rgba32 | P::Prgba32 => (AVIF_RGB_FORMAT_RGBA, 8),
        P::Bgr24 => (AVIF_RGB_FORMAT_BGR, 8),
        P::Rgb24 => (AVIF_RGB_FORMAT_RGB, 8),
        P::Gray8 => (AVIF_RGB_FORMAT_GRAY, 8),
        P::Rgba64 | P::Prgba64 => (AVIF_RGB_FORMAT_RGBA, 16),
        P::Rgb48 => (AVIF_RGB_FORMAT_RGB, 16),
        P::Gray16 => (AVIF_RGB_FORMAT_GRAY, 16),
        _ => return None,
    };
    Some(Layout {
        format: rgb,
        depth,
        premultiplied: format.alpha() == Alpha::Premultiplied,
        ignore_alpha: format.alpha() == Alpha::Ignored,
    })
}

/// Describes rows of pixels to the library.
pub(crate) fn rows(layout: Layout, width: u32, height: u32, pixels: *mut u8, row_bytes: u32) -> avifRGBImage {
    avifRGBImage {
        width,
        height,
        depth: layout.depth,
        format: layout.format,
        chromaUpsampling: AVIF_CHROMA_UPSAMPLING_AUTOMATIC,
        chromaDownsampling: AVIF_CHROMA_DOWNSAMPLING_AUTOMATIC,
        avoidLibYUV: AVIF_FALSE as avifBool,
        ignoreAlpha: avifBool::from(layout.ignore_alpha),
        alphaPremultiplied: avifBool::from(layout.premultiplied),
        isFloat: AVIF_FALSE as avifBool,
        // The conversion starts its threads anew each time: they pay from about a megapixel on
        maxThreads: Settings::get().threads_for(u64::from(width) * u64::from(height), 1 << 19).min(64) as i32,
        pixels,
        rowBytes: row_bytes,
    }
}

/// Returns how far apart the chroma samples of a layout are, as shifts across and down.
pub(crate) fn chroma_shifts(format: avifPixelFormat) -> (u32, u32) {
    match format {
        AVIF_PIXEL_FORMAT_YUV420 => (1, 1),
        AVIF_PIXEL_FORMAT_YUV422 => (1, 0),
        _ => (0, 0),
    }
}

/// Says what a result of the library means, with the details it left.
pub(crate) fn message(code: avifResult, diagnostics: &avifDiagnostics) -> String {
    // SAFETY: the library returns a constant string for every result, and ends its details with a zero.
    let (result, details) = unsafe {
        let details = diagnostics.error;
        let length = details.iter().position(|&byte| byte == 0).unwrap_or(details.len());
        let bytes = std::slice::from_raw_parts(details.as_ptr().cast::<u8>(), length);
        (
            CStr::from_ptr(avifResultToString(code)).to_string_lossy(),
            String::from_utf8_lossy(bytes).into_owned(),
        )
    };
    if details.is_empty() { result.into_owned() } else { format!("{result}: {details}") }
}

/// Makes the error of a call of the library that failed while reading.
pub(crate) fn read_error(
    code: avifResult,
    diagnostics: &avifDiagnostics,
    stream: Option<io::Error>,
) -> Error {
    if let Some(error) = stream {
        return Error::from_read(error);
    }
    let message = format!("libavif: {}", message(code, diagnostics));
    match code {
        AVIF_RESULT_OUT_OF_MEMORY => Error::OutOfMemory(message),
        AVIF_RESULT_NOT_IMPLEMENTED | AVIF_RESULT_UNSUPPORTED_DEPTH | AVIF_RESULT_NO_CODEC_AVAILABLE => {
            Error::Unsupported(message)
        }
        _ => Error::BadImage(message),
    }
}

/// Makes the error of a call of the library that failed while writing.
pub(crate) fn write_error(code: avifResult, diagnostics: &avifDiagnostics) -> Error {
    let message = message(code, diagnostics);
    match code {
        AVIF_RESULT_OUT_OF_MEMORY => Error::OutOfMemory(format!("libavif: {message}")),
        _ => Error::library("libavif", message),
    }
}
