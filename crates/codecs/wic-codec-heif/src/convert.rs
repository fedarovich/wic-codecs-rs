//! Making RGB of a picture that is coded as YCbCr.
//!
//! libheif converts on one thread, a sample at a time, which for a large picture takes as long as decoding it.
//! libavif, which is linked for the AVIF codec anyway, converts with the vector code of libyuv and on several
//! threads. So a picture coded as YCbCr is had from libheif as it is coded, and converted here.

use std::ffi::c_int;

use avif_sys::{
    AVIF_FALSE, AVIF_PIXEL_FORMAT_YUV420, AVIF_PIXEL_FORMAT_YUV422, AVIF_PIXEL_FORMAT_YUV444,
    AVIF_RANGE_FULL, AVIF_RANGE_LIMITED, AVIF_RESULT_OK, AVIF_RGB_FORMAT_BGR, AVIF_RGB_FORMAT_BGRA,
    AVIF_RGB_FORMAT_RGB, AVIF_RGB_FORMAT_RGBA, AVIF_TRUE, avifImage, avifImageCreateEmpty, avifImageDestroy,
    avifImageYUVToRGB, avifRGBImage, avifRGBImageSetDefaults,
};
use heif_sys::*;

use crate::common::{DecodingOptions, Handle, Image, ok};

/// An image of libavif that lends the planes of an image of libheif.
struct Lent(*mut avifImage);

impl Drop for Lent {
    fn drop(&mut self) {
        // SAFETY: the image was created by the library and owns no planes.
        unsafe { avifImageDestroy(self.0) };
    }
}

/// What a picture is wanted as: with alpha or without, and in samples of sixteen bits or of eight.
#[derive(Copy, Clone)]
pub(crate) struct Wanted {
    pub(crate) alpha: bool,
    pub(crate) wide: bool,
    /// Blue before red in a pixel.
    pub(crate) blue_first: bool,
    pub(crate) threads: u32,
}

/// Decodes a picture, or one tile of it, that is coded as YCbCr, and makes interleaved RGB of it: what
/// libheif makes when asked for `heif_chroma_interleaved_RGB` and its kin, in the same layout.
///
/// `None` when the picture is not coded so, or in a way the converter does not take: then libheif converts.
pub(crate) fn decode(
    handle: &Handle,
    tile: Option<(u32, u32)>,
    options: &DecodingOptions,
    wanted: Wanted,
) -> Option<Image> {
    let (mut colorspace, mut chroma) = (heif_colorspace_undefined, heif_chroma_undefined);
    // SAFETY: the handle is valid; the two values are written.
    let error = unsafe {
        heif_image_handle_get_preferred_decoding_colorspace(handle.0, &mut colorspace, &mut chroma)
    };
    let planar = [heif_chroma_420, heif_chroma_422, heif_chroma_444].contains(&chroma);
    if !ok(&error) || colorspace != heif_colorspace_YCbCr || !planar {
        return None;
    }
    let mut coded = Image(std::ptr::null_mut());
    // SAFETY: the handle and the options are valid; the options are changed for this call, by the one thread
    // that has them, and the library returns an image or an error.
    let error = unsafe {
        // The planes as they are coded: deep ones are made shallower, and YCbCr of another kind RGB, here
        (*options.0).convert_hdr_to_8bit = 0;
        (*options.0).output_image_nclx_profile_passthrough = 1;
        match tile {
            Some((column, row)) => heif_image_handle_decode_image_tile(
                handle.0,
                &mut coded.0,
                colorspace,
                chroma,
                options.0,
                column,
                row,
            ),
            None => heif_decode_image(handle.0, &mut coded.0, colorspace, chroma, options.0),
        }
    };
    if !ok(&error) || coded.0.is_null() {
        return None;
    }
    to_rgb(&coded, wanted)
}

/// A plane of an image: its first sample, the bytes between its rows, its size and the bits of its samples.
struct Plane {
    data: *mut u8,
    stride: u32,
    width: u32,
    height: u32,
    bits: u32,
}

fn plane(image: &Image, channel: heif_channel) -> Option<Plane> {
    let mut stride = 0usize;
    // SAFETY: the image is valid; the library returns the plane, or null when the image has none such.
    let (data, width, height, bits) = unsafe {
        (
            heif_image_get_plane_readonly2(image.0, channel, &mut stride),
            heif_image_get_width(image.0, channel),
            heif_image_get_height(image.0, channel),
            heif_image_get_bits_per_pixel_range(image.0, channel),
        )
    };
    let plane = Plane {
        data: data.cast_mut(),
        stride: u32::try_from(stride).ok()?,
        width: u32::try_from(width).ok()?,
        height: u32::try_from(height).ok()?,
        bits: u32::try_from(bits).ok()?,
    };
    let sample = if plane.bits > 8 { 2 } else { 1 };
    (!data.is_null() && plane.width > 0 && plane.height > 0 && plane.stride / sample >= plane.width)
        .then_some(plane)
}

fn to_rgb(coded: &Image, wanted: Wanted) -> Option<Image> {
    // SAFETY: the image is valid.
    let (colorspace, chroma, premultiplied) = unsafe {
        (
            heif_image_get_colorspace(coded.0),
            heif_image_get_chroma_format(coded.0),
            heif_image_is_premultiplied_alpha(coded.0) != 0,
        )
    };
    if colorspace != heif_colorspace_YCbCr {
        return None;
    }
    let (format, across, down) = match chroma {
        value if value == heif_chroma_420 => (AVIF_PIXEL_FORMAT_YUV420, 2, 2),
        value if value == heif_chroma_422 => (AVIF_PIXEL_FORMAT_YUV422, 2, 1),
        value if value == heif_chroma_444 => (AVIF_PIXEL_FORMAT_YUV444, 1, 1),
        _ => return None,
    };
    let luma = plane(coded, heif_channel_Y)?;
    let (blue, red) = (plane(coded, heif_channel_Cb)?, plane(coded, heif_channel_Cr)?);
    let (width, height, bits) = (luma.width, luma.height, luma.bits);
    // The converter takes planes of the sizes and the depth it expects, and no others
    let fits = |chroma: &Plane| {
        chroma.bits == bits
            && chroma.width == width.div_ceil(across)
            && chroma.height == height.div_ceil(down)
    };
    if !matches!(bits, 8 | 10 | 12) || !fits(&blue) || !fits(&red) || (wanted.wide && bits == 8) {
        return None;
    }
    // SAFETY: the image is valid.
    let alpha = if wanted.alpha && unsafe { heif_image_has_channel(coded.0, heif_channel_Alpha) } != 0 {
        let alpha = plane(coded, heif_channel_Alpha)?;
        if alpha.bits != bits || alpha.width != width || alpha.height != height {
            return None;
        }
        Some(alpha)
    } else {
        None
    };

    // What the picture says of its colors, and what libheif takes for what it does not say
    let mut profile = std::ptr::null_mut();
    // SAFETY: the image is valid; the library returns a profile, which is freed here, or an error.
    let (matrix, primaries, transfer, full) = unsafe {
        if ok(&heif_image_get_nclx_color_profile(coded.0, &mut profile)) && !profile.is_null() {
            let values = (
                (*profile).matrix_coefficients,
                (*profile).color_primaries,
                (*profile).transfer_characteristics,
                (*profile).full_range_flag != 0,
            );
            heif_nclx_color_profile_free(profile);
            values
        } else {
            (heif_matrix_coefficients_unspecified, heif_color_primaries_unspecified, 2, true)
        }
    };
    let matrix = if matrix == heif_matrix_coefficients_unspecified {
        heif_matrix_coefficients_ITU_R_BT_601_6
    } else {
        matrix
    };
    let primaries = if primaries == heif_color_primaries_unspecified {
        heif_color_primaries_ITU_R_BT_709_5
    } else {
        primaries
    };

    // SAFETY: a plain call; the library returns an empty image or null.
    let lent = Lent(unsafe { avifImageCreateEmpty() });
    if lent.0.is_null() {
        return None;
    }
    // SAFETY: the image is valid and empty: it is given the planes of the coded image, which outlives it, and
    // told that they are not its own.
    unsafe {
        let image = &mut *lent.0;
        image.width = width;
        image.height = height;
        image.depth = bits;
        image.yuvFormat = format;
        image.yuvRange = if full { AVIF_RANGE_FULL } else { AVIF_RANGE_LIMITED };
        image.yuvPlanes = [luma.data, blue.data, red.data];
        image.yuvRowBytes = [luma.stride, blue.stride, red.stride];
        image.imageOwnsYUVPlanes = AVIF_FALSE as _;
        image.colorPrimaries = primaries as _;
        image.transferCharacteristics = transfer as _;
        image.matrixCoefficients = matrix as _;
        image.alphaPremultiplied = if premultiplied { AVIF_TRUE } else { AVIF_FALSE } as _;
        if let Some(alpha) = &alpha {
            image.alphaPlane = alpha.data;
            image.alphaRowBytes = alpha.stride;
            image.imageOwnsAlphaPlane = AVIF_FALSE as _;
        }
    }

    // The image libheif would have made: interleaved samples of eight bits, or of the bits of the picture
    let depth = if wanted.wide { bits } else { 8 };
    let layout = match (wanted.wide, wanted.alpha) {
        (false, false) => heif_chroma_interleaved_RGB,
        (false, true) => heif_chroma_interleaved_RGBA,
        (true, false) => heif_chroma_interleaved_RRGGBB_LE,
        (true, true) => heif_chroma_interleaved_RRGGBBAA_LE,
    };
    let (signed_width, signed_height) = (c_int::try_from(width).ok()?, c_int::try_from(height).ok()?);
    let mut made = Image(std::ptr::null_mut());
    let mut stride = 0usize;
    // SAFETY: plain calls; the library returns an image with the plane that was added, or an error.
    let pixels = unsafe {
        if !ok(&heif_image_create(signed_width, signed_height, heif_colorspace_RGB, layout, &mut made.0))
            || made.0.is_null()
            || !ok(&heif_image_add_plane(
                made.0,
                heif_channel_interleaved,
                signed_width,
                signed_height,
                depth as c_int,
            ))
        {
            return None;
        }
        heif_image_get_plane2(made.0, heif_channel_interleaved, &mut stride)
    };
    let channels = 3 + usize::from(wanted.alpha);
    let sample = if wanted.wide { 2 } else { 1 };
    if pixels.is_null() || stride < width as usize * channels * sample {
        return None;
    }

    let mut rgb = avifRGBImage::default();
    // SAFETY: both images are valid; the pixels are the plane just made, `stride` bytes a row and as many
    // rows as the image is high.
    let code = unsafe {
        avifRGBImageSetDefaults(&mut rgb, lent.0);
        rgb.format = match (wanted.blue_first, wanted.alpha) {
            (false, false) => AVIF_RGB_FORMAT_RGB,
            (false, true) => AVIF_RGB_FORMAT_RGBA,
            (true, false) => AVIF_RGB_FORMAT_BGR,
            (true, true) => AVIF_RGB_FORMAT_BGRA,
        };
        rgb.depth = depth;
        rgb.ignoreAlpha = if wanted.alpha { AVIF_FALSE } else { AVIF_TRUE } as _;
        // Colors multiplied by alpha stay so: the copy that follows divides them
        rgb.alphaPremultiplied = (*lent.0).alphaPremultiplied;
        // The fast conversion of libyuv is some decibels off for the limited range of every matrix but that
        // of BT.601: there the exact one is worth its time
        let plain = matrix == heif_matrix_coefficients_ITU_R_BT_601_6
            || matrix == heif_matrix_coefficients_ITU_R_BT_470_6_System_B_G;
        rgb.avoidLibYUV = if full || plain { AVIF_FALSE } else { AVIF_TRUE } as _;
        // The conversion starts its threads anew each time: they pay from about a megapixel on
        let area = u64::from(width) * u64::from(height);
        rgb.maxThreads = (area >> 19).clamp(1, u64::from(wanted.threads.clamp(1, 64))) as c_int;
        rgb.pixels = pixels;
        rgb.rowBytes = u32::try_from(stride).ok()?;
        avifImageYUVToRGB(lent.0, &mut rgb)
    };
    if code != AVIF_RESULT_OK {
        return None;
    }
    // SAFETY: the image is valid.
    unsafe { heif_image_set_premultiplied_alpha(made.0, c_int::from(premultiplied && wanted.alpha)) };
    Some(made)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests fail by panicking")]
mod tests {
    use wic_codecs_core::formats::options::HEIC;
    use wic_codecs_core::testing::{encode_image, options};
    use wic_codecs_core::{OptionValue as V, PixelFormat as P};

    use super::*;
    use crate::common::Context;

    const WIDTH: u32 = 203;
    const HEIGHT: u32 = 131;

    /// The interleaved samples of an image, row after row, and the bits of a sample.
    fn samples(image: &Image, channels: usize) -> (Vec<u16>, u32) {
        let plane = plane(image, heif_channel_interleaved).unwrap();
        let wide = plane.bits > 8;
        let mut samples = Vec::new();
        for row in 0..plane.height as usize {
            // SAFETY: the row lies in the plane.
            let row = unsafe {
                std::slice::from_raw_parts(
                    plane.data.add(row * plane.stride as usize),
                    plane.width as usize * channels * if wide { 2 } else { 1 },
                )
            };
            if wide {
                samples.extend(row.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])));
            } else {
                samples.extend(row.iter().map(|sample| u16::from(*sample)));
            }
        }
        (samples, plane.bits)
    }

    /// Decodes the first picture of a file both ways and returns how far, in decibels, the two are apart and
    /// how far, in levels of eight bits, the means of their channels are; `None` when the converter does not
    /// take the picture.
    fn compare(file: &[u8], alpha: bool, wide: bool) -> Option<(f64, f64)> {
        let context = Context::new().unwrap();
        let mut handle = Handle(std::ptr::null_mut());
        let mut theirs = Image(std::ptr::null_mut());
        let layout = match (wide, alpha) {
            (false, false) => heif_chroma_interleaved_RGB,
            (false, true) => heif_chroma_interleaved_RGBA,
            (true, false) => heif_chroma_interleaved_RRGGBB_LE,
            (true, true) => heif_chroma_interleaved_RRGGBBAA_LE,
        };
        // SAFETY: plain calls on valid objects; the file outlives the context.
        let options = unsafe {
            let error = heif_context_read_from_memory_without_copy(
                context.0,
                file.as_ptr().cast(),
                file.len(),
                std::ptr::null(),
            );
            assert!(ok(&error));
            assert!(ok(&heif_context_get_primary_image_handle(context.0, &mut handle.0)));
            let options = DecodingOptions(heif_decoding_options_alloc());
            (*options.0).convert_hdr_to_8bit = u8::from(!wide);
            assert!(ok(&heif_decode_image(handle.0, &mut theirs.0, heif_colorspace_RGB, layout, options.0)));
            options
        };
        let ours = decode(&handle, None, &options, Wanted { alpha, wide, blue_first: false, threads: 4 })?;
        let channels = 3 + usize::from(alpha);
        let ((ours, our_bits), (theirs, their_bits)) = (samples(&ours, channels), samples(&theirs, channels));
        assert_eq!((ours.len(), our_bits), (theirs.len(), their_bits));
        assert_eq!(ours.len(), (WIDTH * HEIGHT) as usize * channels);
        let scale = 255.0 / f64::from((1u32 << our_bits) - 1);
        let (mut squares, mut sums) = (0.0, vec![0.0; channels]);
        for (index, (ours, theirs)) in ours.iter().zip(&theirs).enumerate() {
            let difference = (f64::from(*ours) - f64::from(*theirs)) * scale;
            squares += difference * difference;
            sums[index % channels] += difference;
        }
        let count = f64::from(WIDTH * HEIGHT);
        let psnr = 10.0 * (255.0 * 255.0 / (squares / (count * channels as f64)).max(1e-9)).log10();
        let shift = sums.iter().map(|sum| (sum / count).abs()).fold(0.0, f64::max);
        Some((psnr, shift))
    }

    #[test]
    fn the_colors_are_the_ones_libheif_makes() {
        // (pixels, options of the encoder, whether the converter must take the picture)
        type Case = (P, Vec<(&'static str, V)>, bool);
        let cases: Vec<Case> = vec![
            (P::Bgr24, vec![], true),
            (P::Bgr24, vec![("ImageQuality", V::F32(0.95))], true),
            (P::Bgra32, vec![], true),
            (P::Bgra32, vec![("PremultiplyAlpha", V::Bool(true))], true),
            (P::Bgr24, vec![("MatrixCoefficients", V::I32(1)), ("FullRange", V::Bool(false))], true),
            (P::Bgr24, vec![("MatrixCoefficients", V::I32(9)), ("ColorPrimaries", V::I32(9))], true),
            (P::Bgr24, vec![("MatrixCoefficients", V::I32(6)), ("FullRange", V::Bool(false))], true),
            (P::Bgr24, vec![("Compression", V::U8(1))], true),
            (P::Bgr24, vec![("Compression", V::U8(2)), ("ChromaSubsampling", V::U8(1))], false),
            (P::Bgr24, vec![("Compression", V::U8(2)), ("ChromaSubsampling", V::U8(2))], false),
            (
                P::Rgb48,
                vec![("Compression", V::U8(2)), ("ChromaSubsampling", V::U8(1)), ("BitDepth", V::I32(10))],
                false,
            ),
            (
                P::Rgba64,
                vec![("Compression", V::U8(2)), ("ChromaSubsampling", V::U8(3)), ("BitDepth", V::I32(12))],
                false,
            ),
        ];
        let mut taken = 0;
        for (format, values, must) in cases {
            let file = encode_image(crate::create, format, WIDTH, HEIGHT, &options(HEIC, &values)).unwrap();
            let alpha = matches!(format, P::Bgra32 | P::Rgba64);
            for wide in [false, true] {
                let Some((psnr, shift)) = compare(&file, alpha, wide) else {
                    // Samples of eight bits are not made wider here
                    assert!(!must || wide, "{format:?} {values:?} is not converted");
                    continue;
                };
                taken += 1;
                eprintln!("{format:?} {values:?} wide {wide}: {psnr:.1} dB apart, means {shift:.3} apart");
                // The two differ where they make the missing chroma samples, which libheif repeats and libavif
                // interpolates, and in the last bit, where libheif cuts off what libavif rounds
                assert!(psnr > 38.0, "{format:?} {values:?} wide {wide}: {psnr:.1} dB");
                assert!(shift < 1.0, "{format:?} {values:?} wide {wide}: the means are {shift:.3} apart");
            }
        }
        assert!(taken >= 8);
    }
}
