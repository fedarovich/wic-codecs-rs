//! Encodes and decodes through the backend, without COM.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use std::io::Cursor;

use wic_codec_jpeg::{create, open};
use wic_codecs_core::convert::drop_4_to_3;
use wic_codecs_core::formats::options::JPEG;
use wic_codecs_core::testing::{
    check_partial_decoding, decode_frame, encode_frames, encode_image, image, options, psnr,
};
use wic_codecs_core::{
    DecodeRequest, Error, FrameParams, Metadata, OptionSet, OptionValue as V, PixelFormat as P, Rect, Scaling,
};

const WIDTH: u32 = 211;
const HEIGHT: u32 = 97;

fn distance(format: P, decoded: &[u8]) -> f64 {
    let stride = format.row_bytes(WIDTH);
    psnr(format, &image(format, WIDTH, HEIGHT), stride, decoded, stride, WIDTH, HEIGHT)
}

#[test]
fn lossy_round_trip_in_every_format() {
    let cases = [
        (P::Bgr24, P::Bgr24),
        (P::Rgb24, P::Rgb24),
        (P::Bgr32, P::Bgr24),
        (P::Bgra32, P::Bgr24),
        (P::Rgba32, P::Rgb24),
        (P::Gray8, P::Gray8),
        (P::Cmyk32, P::Cmyk32),
        (P::Rgb48, P::Rgb48),
        (P::Gray16, P::Gray16),
        (P::Cmyk64, P::Cmyk64),
    ];
    for (encoded, expected) in cases {
        let file = encode_image(create, encoded, WIDTH, HEIGHT, &OptionSet::new(JPEG)).unwrap();
        let (info, pixels) = decode_frame(open, &file, 0, Some(expected)).unwrap();
        assert_eq!((info.width, info.height), (WIDTH, HEIGHT), "{encoded:?}");
        assert!(info.formats.contains(&expected), "{encoded:?}: {:?}", info.formats);
        let quality = distance(expected, &pixels);
        assert!(quality > 36.0, "{encoded:?} decoded as {expected:?}: {quality:.1} dB");
    }
}

#[test]
fn every_decoder_format_shows_the_same_picture() {
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &OptionSet::new(JPEG)).unwrap();
    let (info, _) = decode_frame(open, &file, 0, None).unwrap();
    assert_eq!(info.format, P::Bgr24);
    for format in info.formats {
        let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        // The file has no alpha: what comes back is opaque, and the colors are compared without it
        let (format, pixels) = match format {
            P::Bgra32 | P::Rgba32 => {
                assert!(pixels.chunks_exact(4).all(|pixel| pixel[3] == 255), "{format:?} is not opaque");
                let mut colors = vec![0; pixels.len() / 4 * 3];
                drop_4_to_3(&pixels, &mut colors, false);
                (if format == P::Bgra32 { P::Bgr24 } else { P::Rgb24 }, colors)
            }
            _ => (format, pixels),
        };
        let quality = distance(format, &pixels);
        assert!(quality > 30.0, "{format:?}: {quality:.1} dB");
    }
    let gray = encode_image(create, P::Gray8, WIDTH, HEIGHT, &OptionSet::new(JPEG)).unwrap();
    let (info, _) = decode_frame(open, &gray, 0, None).unwrap();
    assert_eq!(info.format, P::Gray8);
    assert!(decode_frame(open, &gray, 0, Some(P::Bgra32)).is_ok());
    assert!(matches!(decode_frame(open, &gray, 0, Some(P::Cmyk32)), Err(Error::UnsupportedPixelFormat)));
}

#[test]
fn lossless_round_trip_is_exact() {
    for format in [P::Rgb24, P::Gray8, P::Cmyk32, P::Rgb48, P::Gray16, P::Cmyk64] {
        let file =
            encode_image(create, format, WIDTH, HEIGHT, &options(JPEG, &[("Lossless", V::Bool(true))]))
                .unwrap();
        let (info, pixels) = decode_frame(open, &file, 0, None).unwrap();
        assert_eq!(info.format, format);
        assert_eq!(info.scaling, Scaling::None, "{format:?}");
        assert!(pixels == image(format, WIDTH, HEIGHT), "{format:?} changed");
    }
    // The order of the channels is the one thing a lossless file is converted in
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &options(JPEG, &[("Lossless", V::Bool(true))]))
        .unwrap();
    let (_, pixels) = decode_frame(open, &file, 0, Some(P::Bgr24)).unwrap();
    assert!(pixels == image(P::Bgr24, WIDTH, HEIGHT));
    let (_, pixels) = decode_frame(open, &file, 0, Some(P::Rgb24)).unwrap();
    assert!(pixels == image(P::Rgb24, WIDTH, HEIGHT));
}

#[test]
fn lossless_takes_every_bit_depth() {
    for depth in [2, 5, 8, 10, 12, 13, 16] {
        let format = if depth > 8 { P::Gray16 } else { P::Gray8 };
        let chosen = options(JPEG, &[("Lossless", V::Bool(true)), ("BitDepth", V::I32(depth))]);
        let file = encode_image(create, format, WIDTH, HEIGHT, &chosen).unwrap();
        let (info, pixels) = decode_frame(open, &file, 0, None).unwrap();
        assert_eq!(info.format, format, "{depth} bits");
        // What is left of the samples after dropping the low bits comes back stretched to the full range
        let quality = distance(format, &pixels);
        let expected = 6.0 * f64::from(depth) - 6.0;
        assert!(quality > expected.min(80.0), "{depth} bits: {quality:.1} dB");
    }
}

#[test]
fn twelve_bit_files_keep_more_than_eight_bits() {
    let chosen = options(JPEG, &[("ImageQuality", V::F32(1.0)), ("JpegYCrCbSubsampling", V::U8(3))]);
    let file = encode_image(create, P::Rgb48, WIDTH, HEIGHT, &chosen).unwrap();
    let (info, pixels) = decode_frame(open, &file, 0, None).unwrap();
    assert_eq!(info.format, P::Rgb48);
    let quality = distance(P::Rgb48, &pixels);
    assert!(quality > 55.0, "{quality:.1} dB");
    // And 8 bits can be asked for from 16-bit pixels
    let file =
        encode_image(create, P::Rgb48, WIDTH, HEIGHT, &options(JPEG, &[("BitDepth", V::I32(8))])).unwrap();
    assert_eq!(decode_frame(open, &file, 0, None).unwrap().0.format, P::Bgr24);
}

#[test]
fn parts_of_a_frame_equal_the_whole() {
    for (format, lossless) in
        [(P::Bgr24, false), (P::Rgba32, false), (P::Gray8, false), (P::Rgb48, false), (P::Rgb24, true)]
    {
        let source = if format == P::Rgba32 { P::Bgr24 } else { format };
        let chosen = options(JPEG, &[("Lossless", V::Bool(lossless))]);
        let file = encode_image(create, source, WIDTH, HEIGHT, &chosen).unwrap();
        check_partial_decoding(open, &file, 0, format);
    }
    let progressive = options(JPEG, &[("Progressive", V::Bool(true))]);
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &progressive).unwrap();
    check_partial_decoding(open, &file, 0, P::Bgr24);
}

#[test]
fn decodes_to_smaller_sizes() {
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &OptionSet::new(JPEG)).unwrap();
    let mut decoder = open(Box::new(Cursor::new(file))).unwrap();
    let info = decoder.frame_info(0).unwrap();
    assert_eq!(info.scaling, Scaling::PowersOfTwo { max_shift: 3 });
    let (_, full) = {
        let stride = P::Bgr24.row_bytes(WIDTH);
        let mut pixels = vec![0; stride * HEIGHT as usize];
        let request = DecodeRequest {
            scaled_width: WIDTH,
            scaled_height: HEIGHT,
            rect: Rect::full(WIDTH, HEIGHT),
            format: P::Bgr24,
        };
        decoder.decode(0, &request, &mut pixels, stride).unwrap();
        (stride, pixels)
    };
    for shift in 1..=3u32 {
        let (width, height) = (WIDTH.div_ceil(1 << shift), HEIGHT.div_ceil(1 << shift));
        assert_eq!(info.scaling.closest(WIDTH, HEIGHT, width, height), (width, height));
        let stride = P::Bgr24.row_bytes(width);
        let mut pixels = vec![0; stride * height as usize];
        let request = DecodeRequest {
            scaled_width: width,
            scaled_height: height,
            rect: Rect::full(width, height),
            format: P::Bgr24,
        };
        decoder.decode(0, &request, &mut pixels, stride).unwrap();
        // The small image is the large one averaged: compare with the mean of the block each pixel covers
        let block = 1usize << shift;
        let mut error = 0.0;
        for y in 0..height as usize - 1 {
            for x in 0..width as usize - 1 {
                for channel in 0..3 {
                    let mut sum = 0.0;
                    for (dy, dx) in (0..block).flat_map(|dy| (0..block).map(move |dx| (dy, dx))) {
                        sum += f64::from(
                            full[(y * block + dy) * P::Bgr24.row_bytes(WIDTH)
                                + (x * block + dx) * 3
                                + channel],
                        );
                    }
                    error += (sum / (block * block) as f64 - f64::from(pixels[y * stride + x * 3 + channel]))
                        .abs();
                }
            }
        }
        let mean = error / ((width - 1) * (height - 1) * 3) as f64;
        assert!(mean < 3.0, "1/{block}: mean error {mean:.2}");
    }
    let request =
        DecodeRequest { scaled_width: 100, scaled_height: 50, rect: Rect::full(100, 50), format: P::Bgr24 };
    assert!(matches!(decoder.decode(0, &request, &mut [0; 15000], 300), Err(Error::InvalidArgument(_))));
}

#[test]
fn metadata_and_resolution_survive() {
    // A profile larger than a segment, so that it is split and joined
    let icc: Vec<u8> = (0..150_000u32).map(|index| (index * 31 % 251) as u8).collect();
    let exif = b"II*\0\x08\0\0\0\0\0\0\0\0\0".to_vec();
    let xmp = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"></x:xmpmeta>".to_vec();
    let metadata = Metadata { icc: Some(icc), exif: Some(exif), xmp: Some(xmp) };
    let params = FrameParams {
        width: 32,
        height: 16,
        format: P::Bgr24,
        dpi: (300.0, 150.0),
        metadata: metadata.clone(),
    };
    let pixels = image(P::Bgr24, 32, 16);
    let file = encode_frames(create, &[(params, &pixels, &OptionSet::new(JPEG))], 4).unwrap();
    let mut decoder = open(Box::new(Cursor::new(file))).unwrap();
    assert_eq!(decoder.frame_info(0).unwrap().dpi, (300.0, 150.0));
    assert!(decoder.metadata(0).unwrap() == metadata);
    assert!(matches!(decoder.metadata(1), Err(Error::FrameMissing(1))));
    assert_eq!(decoder.container().frame_count, 1);
}

fn has_marker(file: &[u8], marker: u8) -> bool {
    file.windows(2).any(|pair| pair == [0xFF, marker])
}

#[test]
fn options_reach_the_library() {
    let encode =
        |values: &[(&str, V)]| encode_image(create, P::Bgr24, WIDTH, HEIGHT, &options(JPEG, values)).unwrap();
    let default = encode(&[]);
    assert!(has_marker(&default, 0xC0) && has_marker(&default, 0xE0), "baseline with JFIF");
    assert!(encode(&[("ImageQuality", V::F32(0.3))]).len() < default.len());
    assert!(encode(&[("ImageQuality", V::F32(1.0))]).len() > default.len());
    assert!(encode(&[("JpegYCrCbSubsampling", V::U8(3))]).len() > default.len());
    assert!(encode(&[("JpegYCrCbSubsampling", V::U8(2))]).len() > default.len());
    assert!(has_marker(&encode(&[("Progressive", V::Bool(true))]), 0xC2));
    assert!(has_marker(&encode(&[("ArithmeticCoding", V::Bool(true))]), 0xC9));
    assert!(has_marker(&encode(&[("Lossless", V::Bool(true))]), 0xC3));
    assert!(has_marker(&encode(&[("RestartInRows", V::I32(1))]), 0xD0));
    assert!(has_marker(&encode(&[("RestartInterval", V::I32(4))]), 0xDD));
    assert!(!has_marker(&encode(&[("SuppressApp0", V::Bool(true))]), 0xE0));
    assert!(has_marker(&encode(&[("WriteAdobeMarker", V::Bool(true))]), 0xEE));
    assert!(encode(&[("OptimizeCoding", V::Bool(true))]).len() < default.len());
    assert!(encode(&[("SmoothingFactor", V::I32(60))]).len() != default.len());
    assert!(encode(&[("DctMethod", V::U8(2))]).len().abs_diff(default.len()) < default.len() / 10);
    // RGB stored as RGB: larger, and decoded to the same picture
    let rgb = encode(&[("ColorSpace", V::U8(1))]);
    assert!(rgb.len() > default.len());
    let (_, pixels) = decode_frame(open, &rgb, 0, Some(P::Bgr24)).unwrap();
    assert!(distance(P::Bgr24, &pixels) > 36.0);

    for (name, value) in [
        ("ImageQuality", V::F32(1.5)),
        ("JpegYCrCbSubsampling", V::U8(9)),
        ("LosslessPredictor", V::I32(8)),
        ("BitDepth", V::I32(10)),
        ("SmoothingFactor", V::I32(101)),
    ] {
        let result = encode_image(create, P::Bgr24, 8, 8, &options(JPEG, &[(name, value)]));
        assert!(matches!(result, Err(Error::InvalidOption { .. })), "{name}");
    }
}

#[test]
fn one_frame_only_and_in_order() {
    let pixels = image(P::Gray8, 8, 8);
    let params = FrameParams {
        width: 8,
        height: 8,
        format: P::Gray8,
        dpi: (96.0, 96.0),
        metadata: Metadata::default(),
    };
    let none = OptionSet::new(JPEG);
    let frames = [(params.clone(), &pixels[..], &none), (params.clone(), &pixels[..], &none)];
    assert!(matches!(encode_frames(create, &frames, 8), Err(Error::Unsupported(_))));
    let mut encoder = create(Box::new(Cursor::new(Vec::new()))).unwrap();
    assert!(matches!(encoder.finish(), Err(Error::WrongState(_))));
    assert!(matches!(encoder.write_rows(&pixels, 8, 8), Err(Error::WrongState(_))));
    // A frame that ends before its last row is an error of the library, not a broken file
    encoder.begin_frame(&params, &none).unwrap();
    encoder.write_rows(&pixels, 8, 4).unwrap();
    assert!(matches!(encoder.end_frame(), Err(Error::Library { .. })));
    let huge = FrameParams { width: 70_000, ..params };
    let mut encoder = create(Box::new(Cursor::new(Vec::new()))).unwrap();
    assert!(matches!(encoder.begin_frame(&huge, &none), Err(Error::TooLarge(_))));
}

#[test]
fn broken_files_are_errors_not_crashes() {
    assert!(matches!(
        open(Box::new(Cursor::new(b"not a jpeg file at all".to_vec()))),
        Err(Error::BadImage(_))
    ));
    assert!(matches!(open(Box::new(Cursor::new(Vec::new()))), Err(Error::BadImage(_))));
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &OptionSet::new(JPEG)).unwrap();
    // Cut anywhere: the header alone fails to open, the rest decodes as far as it goes
    for length in [2, 20, 200, file.len() / 2, file.len() - 2] {
        let cut = &file[..length];
        match decode_frame(open, cut, 0, None) {
            Ok((info, _)) => assert_eq!((info.width, info.height), (WIDTH, HEIGHT)),
            Err(error) => assert!(matches!(error, Error::BadImage(_)), "{length}: {error}"),
        }
    }
    // Garbage in the middle
    let mut damaged = file.clone();
    let middle = damaged.len() / 2;
    for byte in &mut damaged[middle..middle + 64] {
        *byte = byte.wrapping_mul(31).wrapping_add(7);
    }
    let _ = decode_frame(open, &damaged, 0, None);
    let mut header = file;
    header[7..12].fill(0xFF);
    let _ = decode_frame(open, &header, 0, None);
}
