//! The JPEG XR codec through WIC, and next to the JPEG XR codec of Windows.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use wic_codecs_core::formats::FormatId::JpegXr;
use wic_codecs_core::{Alpha, OptionValue as V, PixelFormat as P, Sample};
use wic_codecs_tests::{
    Picture, decode, encode, format, guid, open, read_rect, rect, system_decode, system_encode,
};
use windows::Win32::Graphics::Imaging::IWICBitmapSource;
use windows_core::Interface;

const LOSSLESS: &[(&str, V)] = &[("Lossless", V::Bool(true))];

/// Whether a format comes back bit for bit from a lossless file: 32-bit samples lose their lowest bits, and
/// a channel that pads a pixel is not stored.
fn exact(format: P) -> bool {
    !matches!(format.sample(), Sample::F32 | Sample::Fixed32) && format.alpha() != Alpha::Ignored
}

fn same(format: P, a: &Picture, b: &Picture) -> bool {
    if exact(format) { a == b } else { a.psnr(b) > 85.0 }
}

#[test]
fn round_trip() {
    let picture = Picture::test(P::Bgra32, 320, 200);
    let file = encode(JpegXr, &picture, &[]).unwrap();
    assert_eq!(&file[..4], b"II\xBC\x01");
    let decoded = decode(JpegXr, &file).unwrap();
    assert!(decoded.psnr(&picture) > 38.0, "{:.1} dB", decoded.psnr(&picture));
    assert!(decoded != picture, "the default is lossy");
    let mut picture = Picture::test(P::Rgb48, 131, 77);
    picture.dpi = (300.0, 150.0);
    let file = encode(JpegXr, &picture, LOSSLESS).unwrap();
    assert_eq!(decode(JpegXr, &file).unwrap(), picture);
}

#[test]
fn lossless_round_trip_in_every_format() {
    for &pixel in format(JpegXr).encoder_formats {
        let picture = Picture::test(pixel, 131, 77);
        let file = encode(JpegXr, &picture, LOSSLESS).unwrap();
        let decoded = decode(JpegXr, &file).unwrap();
        assert_eq!(decoded.format, pixel);
        assert!(same(pixel, &decoded, &picture), "{pixel:?}");
    }
}

#[test]
fn windows_reads_what_this_codec_writes() {
    let cases: [&[(&str, V)]; 8] = [
        LOSSLESS,
        &[("Lossless", V::Bool(true)), ("InterleavedAlpha", V::Bool(true))],
        &[("Lossless", V::Bool(true)), ("FrequencyOrder", V::Bool(false))],
        &[
            ("Lossless", V::Bool(true)),
            ("HorizontalTileSlices", V::I32(2)),
            ("VerticalTileSlices", V::I32(3)),
            ("ProgressiveMode", V::Bool(true)),
        ],
        &[("ImageQuality", V::F32(0.9))],
        &[("ImageQuality", V::F32(0.3))],
        &[
            ("ImageQuality", V::F32(0.6)),
            ("InterleavedAlpha", V::Bool(true)),
            ("VerticalTileSlices", V::I32(1)),
        ],
        &[
            ("UseCodecOptions", V::Bool(true)),
            ("Quality", V::U8(25)),
            ("Subsampling", V::U8(2)),
            ("Overlap", V::U8(2)),
            ("VerticalTileSlices", V::I32(1)),
        ],
    ];
    let mut checked = 0;
    for &pixel in format(JpegXr).encoder_formats {
        let picture = Picture::test(pixel, 131, 77);
        for (index, options) in cases.iter().enumerate() {
            let file = encode(JpegXr, &picture, options).unwrap();
            let ours = decode(JpegXr, &file).unwrap();
            let Some(theirs) = system_decode(&file, 0, pixel) else { continue };
            checked += 1;
            assert_eq!((theirs.width, theirs.height, theirs.format), (131, 77, pixel));
            let close = theirs.psnr(&ours);
            if index < 4 {
                assert!(
                    same(pixel, &theirs, &picture),
                    "Windows reads {pixel:?} of case {index} differently"
                );
            } else {
                // The two decoders round on their own
                assert!(close > 45.0, "{pixel:?} of case {index}: {close:.1} dB between the decoders");
            }
        }
    }
    if checked == 0 {
        eprintln!("this Windows has no JPEG XR decoder: nothing was compared");
    }
}

#[test]
fn this_codec_reads_what_windows_writes() {
    let container = guid(format(JpegXr).wic_container.unwrap());
    let mut checked = 0;
    for &pixel in format(JpegXr).encoder_formats {
        let picture = Picture::test(pixel, 131, 77);
        let Some(file) = system_encode(container, &picture) else { continue };
        let Some(theirs) = system_decode(&file, 0, pixel) else { continue };
        checked += 1;
        let ours = decode(JpegXr, &file).unwrap();
        assert_eq!((ours.width, ours.height, ours.format), (131, 77, pixel));
        let close = ours.psnr(&theirs);
        assert!(close > 45.0, "{pixel:?}: {close:.1} dB between the decoders");
        if pixel != P::BlackWhite {
            // Channels of 5 and 6 bits are quantized as if they had 8
            let floor = if matches!(pixel, P::Bgr555 | P::Bgr565) { 26.0 } else { 30.0 };
            let close = ours.psnr(&picture);
            assert!(close > floor, "{pixel:?}: {close:.1} dB from the picture");
        }
    }
    if checked == 0 {
        eprintln!("this Windows has no JPEG XR encoder: nothing was compared");
    }
}

#[test]
fn parts_of_a_frame() {
    for (pixel, options) in [
        (P::Rgb48, LOSSLESS),
        (P::Bgr24, &[("ImageQuality", V::F32(0.3))][..]),
        (P::Bgra32, &[("ImageQuality", V::F32(0.7)), ("VerticalTileSlices", V::I32(2))][..]),
    ] {
        let picture = Picture::test(pixel, 131, 77);
        let file = encode(JpegXr, &picture, options).unwrap();
        let whole = decode(JpegXr, &file).unwrap();
        let decoder = open(JpegXr, &file).unwrap();
        // SAFETY: a plain call.
        let frame: IWICBitmapSource = unsafe { decoder.GetFrame(0) }.unwrap().cast().unwrap();
        let size = pixel.bytes_per_pixel();
        for area in [rect(0, 0, 131, 10), rect(0, 10, 131, 67), rect(17, 5, 40, 30), rect(130, 76, 1, 1)] {
            let pixels = read_rect(&frame, &area).unwrap();
            let mut expected = Vec::new();
            for row in area.Y..area.Y + area.Height {
                let start = row as usize * whole.stride() + area.X as usize * size;
                expected.extend_from_slice(&whole.pixels[start..start + area.Width as usize * size]);
            }
            assert!(pixels == expected, "{pixel:?} {area:?}");
        }
    }
}
