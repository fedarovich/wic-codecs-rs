//! Encodes and decodes through the backend, without COM.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use std::io::Cursor;

use wic_codec_webp::{create, open};
use wic_codecs_core::convert::premultiply_8;
use wic_codecs_core::formats::options::WEBP;
use wic_codecs_core::testing::{decode_frame, encode_frames, encode_image, image, options, psnr};
use wic_codecs_core::{
    Access, DecodeRequest, Error, FrameParams, Metadata, OptionSet, OptionValue as V, PixelFormat as P, Rect,
    Scaling,
};

const WIDTH: u32 = 203;
const HEIGHT: u32 = 91;

fn distance(format: P, decoded: &[u8]) -> f64 {
    let stride = format.row_bytes(WIDTH);
    psnr(format, &image(format, WIDTH, HEIGHT), stride, decoded, stride, WIDTH, HEIGHT)
}

fn lossless() -> OptionSet {
    options(WEBP, &[("Lossless", V::Bool(true))])
}

fn params(format: P, width: u32, height: u32) -> FrameParams {
    FrameParams { width, height, format, dpi: (96.0, 96.0), metadata: Metadata::default() }
}

fn has_chunk(file: &[u8], fourcc: &[u8; 4]) -> bool {
    file.windows(4).any(|window| window == fourcc)
}

#[test]
fn lossless_round_trip_is_exact() {
    for (encoded, decoded) in [
        (P::Bgra32, P::Bgra32),
        (P::Rgba32, P::Rgba32),
        (P::Bgr24, P::Bgr24),
        (P::Rgb24, P::Rgb24),
        (P::Bgr32, P::Bgr24),
    ] {
        let file = encode_image(create, encoded, WIDTH, HEIGHT, &lossless()).unwrap();
        assert!(has_chunk(&file, b"VP8L"), "{encoded:?}");
        let (info, pixels) = decode_frame(open, &file, 0, Some(decoded)).unwrap();
        let native = if decoded == P::Bgr24 || decoded == P::Rgb24 { P::Bgr24 } else { P::Bgra32 };
        assert_eq!((info.width, info.height, info.format), (WIDTH, HEIGHT, native), "{encoded:?}");
        assert_eq!((info.scaling, info.access, info.duration_ms), (Scaling::Any, Access::Whole, None));
        let expected = image(decoded, WIDTH, HEIGHT);
        if encoded == P::Bgr32 {
            // The fourth byte of the source is not alpha and is not stored
            let source = image(P::Bgr32, WIDTH, HEIGHT);
            let colors: Vec<u8> = source.chunks_exact(4).flat_map(|pixel| pixel[..3].to_vec()).collect();
            assert!(pixels == colors, "Bgr32 changed");
        } else {
            assert!(pixels == expected, "{encoded:?} changed");
        }
    }
}

#[test]
fn lossy_round_trip_in_every_format() {
    for format in [P::Bgra32, P::Rgba32, P::Bgr24, P::Rgb24] {
        let chosen = options(WEBP, &[("ImageQuality", V::F32(0.95))]);
        let file = encode_image(create, format, WIDTH, HEIGHT, &chosen).unwrap();
        assert!(has_chunk(&file, b"VP8 "), "{format:?}");
        let (info, pixels) = decode_frame(open, &file, 0, None).unwrap();
        let native = if matches!(format, P::Bgra32 | P::Rgba32) { P::Bgra32 } else { P::Bgr24 };
        assert_eq!(info.format, native, "{format:?}");
        let (_, pixels) = if info.format == format {
            (info, pixels)
        } else {
            decode_frame(open, &file, 0, Some(format)).unwrap()
        };
        let quality = distance(format, &pixels);
        assert!(quality > 32.0, "{format:?}: {quality:.1} dB");
    }
}

#[test]
fn every_decoder_format_shows_the_same_picture() {
    let file = encode_image(create, P::Bgra32, WIDTH, HEIGHT, &lossless()).unwrap();
    let (info, straight) = decode_frame(open, &file, 0, Some(P::Bgra32)).unwrap();
    assert_eq!(info.formats, [P::Bgra32, P::Rgba32, P::Pbgra32, P::Prgba32, P::Bgr24, P::Rgb24]);
    for format in info.formats {
        let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        let mut expected = image(
            match format {
                P::Pbgra32 => P::Bgra32,
                P::Prgba32 => P::Rgba32,
                other => other,
            },
            WIDTH,
            HEIGHT,
        );
        match format {
            P::Pbgra32 | P::Prgba32 => {
                premultiply_8(&mut expected);
                // The library rounds the products its own way
                let worst = pixels.iter().zip(&expected).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                assert!(worst <= 1, "{format:?}: off by {worst}");
            }
            P::Bgr24 | P::Rgb24 => {
                // The colors, without the alpha they are meant to be seen through
                let colors: Vec<u8> =
                    straight.chunks_exact(4).flat_map(|pixel| pixel[..3].to_vec()).collect();
                let mut colors = colors;
                if format == P::Rgb24 {
                    colors.chunks_exact_mut(3).for_each(|pixel| pixel.swap(0, 2));
                }
                assert!(pixels == colors, "{format:?}");
            }
            _ => assert!(pixels == expected, "{format:?}"),
        }
    }
    assert!(matches!(decode_frame(open, &file, 0, Some(P::Gray8)), Err(Error::UnsupportedPixelFormat)));
}

#[test]
fn decodes_to_any_smaller_size() {
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &lossless()).unwrap();
    let mut decoder = open(Box::new(Cursor::new(file))).unwrap();
    let full = image(P::Bgr24, WIDTH, HEIGHT);
    for (width, height) in [(WIDTH / 2, HEIGHT / 2), (67, 30), (1, 1)] {
        let stride = P::Bgr24.row_bytes(width) + 3;
        let mut pixels = vec![0u8; stride * height as usize];
        let request = DecodeRequest {
            scaled_width: width,
            scaled_height: height,
            rect: Rect::full(width, height),
            format: P::Bgr24,
        };
        decoder.decode(0, &request, &mut pixels, stride).unwrap();
        // Each pixel is about the mean of the block of the image it covers
        let (block_x, block_y) = (WIDTH as usize / width as usize, HEIGHT as usize / height as usize);
        let mut error = 0.0;
        for y in 0..height as usize {
            for x in 0..width as usize {
                for channel in 0..3 {
                    let mut sum = 0.0;
                    for (dy, dx) in (0..block_y).flat_map(|dy| (0..block_x).map(move |dx| (dy, dx))) {
                        sum += f64::from(
                            full[(y * block_y + dy) * P::Bgr24.row_bytes(WIDTH)
                                + (x * block_x + dx) * 3
                                + channel],
                        );
                    }
                    error += (sum / (block_x * block_y) as f64
                        - f64::from(pixels[y * stride + x * 3 + channel]))
                    .abs();
                }
            }
        }
        let mean = error / (width * height * 3) as f64;
        assert!(mean < 8.0, "{width} x {height}: mean error {mean:.2}");
    }
    let request = DecodeRequest {
        scaled_width: WIDTH + 1,
        scaled_height: HEIGHT,
        rect: Rect::full(WIDTH + 1, HEIGHT),
        format: P::Bgr24,
    };
    assert!(matches!(decoder.decode(0, &request, &mut vec![0; 70_000], 700), Err(Error::InvalidArgument(_))));
    let part = Rect { x: 0, y: 0, width: WIDTH, height: 1 };
    let request = DecodeRequest { scaled_width: WIDTH, scaled_height: HEIGHT, rect: part, format: P::Bgr24 };
    assert!(matches!(decoder.decode(0, &request, &mut vec![0; 700], 700), Err(Error::InvalidArgument(_))));
}

/// The test image with its rows rotated, so that every frame of an animation differs.
fn frame(format: P, index: u32) -> Vec<u8> {
    let mut pixels = image(format, WIDTH, HEIGHT);
    pixels.rotate_left(format.row_bytes(WIDTH) * (index as usize * 13 % HEIGHT as usize));
    pixels
}

fn animation(format: P, count: u32, first: &[(&str, V)], metadata: Metadata) -> Vec<u8> {
    let frames: Vec<Vec<u8>> = (0..count).map(|index| frame(format, index)).collect();
    let sets: Vec<OptionSet> = (0..count)
        .map(|index| {
            let mut values = vec![("Lossless", V::Bool(true)), ("FrameDuration", V::U32(40 + index * 30))];
            if index == 0 {
                values.extend(first.iter().cloned());
            }
            options(WEBP, &values)
        })
        .collect();
    let list: Vec<(FrameParams, &[u8], &OptionSet)> = (0..count as usize)
        .map(|index| {
            let metadata = if index == 0 { metadata.clone() } else { Metadata::default() };
            (FrameParams { metadata, ..params(format, WIDTH, HEIGHT) }, &frames[index][..], &sets[index])
        })
        .collect();
    encode_frames(create, &list, 32).unwrap()
}

#[test]
fn animations_keep_frames_durations_and_loops() {
    for format in [P::Bgra32, P::Bgr24] {
        let file = animation(format, 4, &[("LoopCount", V::U32(3))], Metadata::default());
        assert!(has_chunk(&file, b"ANIM") && has_chunk(&file, b"ANMF"));
        let mut decoder = open(Box::new(Cursor::new(file.clone()))).unwrap();
        let container = decoder.container().clone();
        assert_eq!(container.frame_count, 4);
        assert_eq!(container.animation.map(|animation| animation.loop_count), Some(3));
        for index in 0..4 {
            let info = decoder.frame_info(index).unwrap();
            assert_eq!((info.width, info.height), (WIDTH, HEIGHT));
            assert_eq!((info.duration_ms, info.scaling), (Some(40 + index * 30), Scaling::None));
        }
        assert!(matches!(decoder.frame_info(4), Err(Error::FrameMissing(4))));
        // In order, then back and forth: every frame comes out as it went in
        for index in [0, 1, 2, 3, 1, 3, 0, 0, 2] {
            let (_, pixels) = decode_frame(open, &file, index, Some(format)).unwrap();
            assert!(pixels == frame(format, index), "{format:?}: frame {index} from a new decoder");
            let stride = format.row_bytes(WIDTH);
            let mut pixels = vec![0u8; stride * HEIGHT as usize];
            let request = DecodeRequest {
                scaled_width: WIDTH,
                scaled_height: HEIGHT,
                rect: Rect::full(WIDTH, HEIGHT),
                format,
            };
            decoder.decode(index, &request, &mut pixels, stride).unwrap();
            assert!(pixels == frame(format, index), "{format:?}: frame {index}");
        }
    }
    // Every format of the decoder, from the canvas of the animation
    let file = animation(P::Bgra32, 2, &[], Metadata::default());
    let (_, rgba) = decode_frame(open, &file, 1, Some(P::Rgba32)).unwrap();
    assert!(rgba == frame(P::Rgba32, 1));
    let (_, premultiplied) = decode_frame(open, &file, 1, Some(P::Pbgra32)).unwrap();
    let mut expected = frame(P::Bgra32, 1);
    premultiply_8(&mut expected);
    assert!(premultiplied == expected);
    let (_, colors) = decode_frame(open, &file, 1, Some(P::Rgb24)).unwrap();
    assert!(colors == rgba.chunks_exact(4).flat_map(|pixel| pixel[..3].to_vec()).collect::<Vec<u8>>());
}

#[test]
fn animation_options_reach_the_library() {
    let plain = animation(P::Bgr24, 6, &[], Metadata::default());
    let forever = open(Box::new(Cursor::new(plain.clone()))).unwrap();
    assert_eq!(forever.container().animation.map(|animation| animation.loop_count), Some(0));
    for (name, value) in [
        ("AnimMinimizeSize", V::Bool(true)),
        ("AnimAllowMixed", V::Bool(true)),
        ("AnimKeyframeMax", V::I32(2)),
        ("AnimKeyframeMin", V::I32(0)),
        ("AnimBackgroundColor", V::U32(0x8010_2030)),
    ] {
        let file = animation(P::Bgr24, 6, &[(name, value)], Metadata::default());
        let decoder = open(Box::new(Cursor::new(file.clone()))).unwrap();
        assert_eq!(decoder.container().frame_count, 6, "{name}");
        if name == "AnimBackgroundColor" {
            let position = file.windows(4).position(|window| window == b"ANIM").unwrap();
            assert_eq!(file[position + 8..position + 12], [0x30, 0x20, 0x10, 0x80]);
        }
    }
    let result = encode_image(create, P::Bgr24, 8, 8, &options(WEBP, &[("LoopCount", V::U32(70_000))]));
    assert!(matches!(result, Err(Error::InvalidOption { name: "LoopCount", .. })));
}

#[test]
fn metadata_survives_in_stills_and_animations() {
    let icc: Vec<u8> = (0..70_000u32).map(|index| (index * 31 % 251) as u8).collect();
    let exif = b"II*\0\x08\0\0\0\0\0\0\0\0\0".to_vec();
    let xmp = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"></x:xmpmeta>".to_vec();
    let metadata = Metadata { icc: Some(icc), exif: Some(exif), xmp: Some(xmp) };
    let pixels = image(P::Bgra32, WIDTH, HEIGHT);
    for chosen in [lossless(), OptionSet::new(WEBP)] {
        let frame = FrameParams { metadata: metadata.clone(), ..params(P::Bgra32, WIDTH, HEIGHT) };
        let file = encode_frames(create, &[(frame, &pixels, &chosen)], 7).unwrap();
        assert!(has_chunk(&file, b"VP8X") && has_chunk(&file, b"ICCP"));
        let mut decoder = open(Box::new(Cursor::new(file))).unwrap();
        assert!(decoder.metadata(0).unwrap() == metadata);
        assert!(matches!(decoder.metadata(1), Err(Error::FrameMissing(1))));
        assert_eq!(decoder.frame_info(0).unwrap().format, P::Bgra32);
    }
    // One part alone
    let only = Metadata { xmp: metadata.xmp.clone(), ..Metadata::default() };
    let frame = FrameParams { metadata: only.clone(), ..params(P::Bgra32, WIDTH, HEIGHT) };
    let file = encode_frames(create, &[(frame, &pixels, &lossless())], 64).unwrap();
    assert!(open(Box::new(Cursor::new(file))).unwrap().metadata(0).unwrap() == only);

    let file = animation(P::Bgra32, 3, &[], metadata.clone());
    let mut decoder = open(Box::new(Cursor::new(file))).unwrap();
    assert!(decoder.metadata(2).unwrap() == metadata);
    // Without metadata a still image has no extended header to carry
    let plain = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &OptionSet::new(WEBP)).unwrap();
    assert!(!has_chunk(&plain, b"VP8X"));
    assert!(open(Box::new(Cursor::new(plain))).unwrap().metadata(0).unwrap().is_empty());
}

#[test]
fn options_reach_the_library() {
    let encode = |values: &[(&str, V)]| {
        encode_image(create, P::Bgra32, WIDTH, HEIGHT, &options(WEBP, values)).unwrap()
    };
    let default = encode(&[]);
    assert!(has_chunk(&default, b"VP8 ") && has_chunk(&default, b"ALPH"));
    assert!(encode(&[("ImageQuality", V::F32(0.2))]).len() < default.len());
    assert!(encode(&[("ImageQuality", V::F32(1.0))]).len() > default.len());
    assert!(has_chunk(&encode(&[("NearLossless", V::I32(40))]), b"VP8L"));
    let exact = encode(&[("Lossless", V::Bool(true))]);
    let levels: Vec<usize> = (0..=9).map(|level| encode(&[("LosslessLevel", V::I32(level))]).len()).collect();
    assert!(
        has_chunk(&encode(&[("LosslessLevel", V::I32(3))]), b"VP8L"),
        "a level selects lossless compression"
    );
    assert!(levels[0] > levels[9] && levels[0] > exact.len(), "{levels:?}");
    assert!(encode(&[("AlphaQuality", V::I32(10))]).len() != default.len());
    assert!(encode(&[("AlphaCompression", V::I32(0))]).len() > default.len());
    let opaque =
        |values: &[(&str, V)]| encode_image(create, P::Bgr24, WIDTH, HEIGHT, &options(WEBP, values)).unwrap();
    let (free, target) = (
        opaque(&[("ImageQuality", V::F32(0.95))]).len(),
        opaque(&[("ImageQuality", V::F32(0.95)), ("TargetSize", V::I32(900))]).len(),
    );
    assert!(
        target < free * 3 / 4 && target.abs_diff(900) < 300,
        "{target} bytes for a target of 900, {free} without"
    );
    assert!(encode(&[("QMax", V::I32(20))]).len() < default.len());
    assert!(encode(&[("QMin", V::I32(95)), ("QMax", V::I32(100))]).len() > default.len());
    for (name, value) in [
        ("Method", V::I32(0)),
        ("Method", V::I32(6)),
        ("Preset", V::U8(2)),
        ("Preset", V::U8(5)),
        ("ImageHint", V::U8(3)),
        ("TargetPsnr", V::F32(42.0)),
        ("Segments", V::I32(1)),
        ("SnsStrength", V::I32(100)),
        ("FilterStrength", V::I32(0)),
        ("FilterSharpness", V::I32(7)),
        ("FilterType", V::I32(0)),
        ("AutoFilter", V::Bool(true)),
        ("AlphaFiltering", V::I32(2)),
        ("Pass", V::I32(6)),
        ("Preprocessing", V::I32(2)),
        ("Partitions", V::I32(3)),
        ("PartitionLimit", V::I32(50)),
        ("EmulateJpegSize", V::Bool(true)),
        ("MultiThreaded", V::Bool(false)),
        ("LowMemory", V::Bool(true)),
        ("Exact", V::Bool(true)),
        ("UseSharpYuv", V::Bool(true)),
    ] {
        let file = encode(&[(name, value.clone())]);
        let (_, pixels) = decode_frame(open, &file, 0, Some(P::Bgra32)).unwrap();
        let quality = distance(P::Bgra32, &pixels);
        assert!(quality > 24.0, "{name} = {value:?}: {quality:.1} dB");
    }
    for (name, value) in [
        ("ImageQuality", V::F32(1.5)),
        ("Preset", V::U8(6)),
        ("Method", V::I32(7)),
        ("Segments", V::I32(0)),
        ("FilterSharpness", V::I32(8)),
        ("NearLossless", V::I32(101)),
        ("LosslessLevel", V::I32(10)),
        ("Pass", V::I32(0)),
        ("QMin", V::I32(90)),
    ] {
        let chosen =
            if name == "QMin" { vec![(name, value), ("QMax", V::I32(10))] } else { vec![(name, value)] };
        let result = encode_image(create, P::Bgr24, 8, 8, &options(WEBP, &chosen));
        assert!(matches!(result, Err(Error::InvalidOption { .. })), "{name}");
    }
}

#[test]
fn frames_come_whole_and_in_order() {
    let pixels = image(P::Bgr24, 8, 8);
    let none = OptionSet::new(WEBP);
    let mut encoder = create(Box::new(Cursor::new(Vec::new()))).unwrap();
    assert!(matches!(encoder.finish(), Err(Error::WrongState(_))));
    assert!(matches!(encoder.write_rows(&pixels, 24, 8), Err(Error::WrongState(_))));
    assert!(matches!(encoder.end_frame(), Err(Error::WrongState(_))));
    encoder.begin_frame(&params(P::Bgr24, 8, 8), &none).unwrap();
    assert!(matches!(encoder.begin_frame(&params(P::Bgr24, 8, 8), &none), Err(Error::WrongState(_))));
    encoder.write_rows(&pixels, 24, 4).unwrap();
    assert!(matches!(encoder.write_rows(&pixels, 24, 5), Err(Error::InvalidArgument(_))));
    assert!(matches!(encoder.write_rows(&pixels, 23, 1), Err(Error::InvalidArgument(_))));
    assert!(matches!(encoder.end_frame(), Err(Error::WrongState(_))));

    let mut encoder = create(Box::new(Cursor::new(Vec::new()))).unwrap();
    encoder.begin_frame(&params(P::Bgr24, 8, 8), &none).unwrap();
    encoder.write_rows(&pixels, 24, 8).unwrap();
    encoder.end_frame().unwrap();
    assert!(matches!(encoder.begin_frame(&params(P::Bgr24, 8, 9), &none), Err(Error::InvalidArgument(_))));
    assert!(matches!(
        encoder.begin_frame(&params(P::Gray8, 8, 8), &none),
        Err(Error::UnsupportedPixelFormat)
    ));
    encoder.finish().unwrap();
    assert!(matches!(encoder.finish(), Err(Error::WrongState(_))));

    let mut encoder = create(Box::new(Cursor::new(Vec::new()))).unwrap();
    assert!(matches!(encoder.begin_frame(&params(P::Bgr24, 16384, 8), &none), Err(Error::TooLarge(_))));
    assert!(matches!(encoder.begin_frame(&params(P::Bgr24, 8, 0), &none), Err(Error::TooLarge(_))));
}

#[test]
fn broken_files_are_errors_not_crashes() {
    assert!(matches!(
        open(Box::new(Cursor::new(b"RIFF\x10\0\0\0WEBPjunkjunkjunk".to_vec()))),
        Err(Error::BadImage(_))
    ));
    assert!(matches!(open(Box::new(Cursor::new(Vec::new()))), Err(Error::BadImage(_))));
    for file in [
        encode_image(create, P::Bgra32, WIDTH, HEIGHT, &OptionSet::new(WEBP)).unwrap(),
        encode_image(create, P::Bgra32, WIDTH, HEIGHT, &lossless()).unwrap(),
        animation(P::Bgra32, 3, &[], Metadata::default()),
    ] {
        for length in [3, 20, 60, file.len() / 2, file.len() - 2] {
            for index in [0, 2] {
                match decode_frame(open, &file[..length], index, None) {
                    Ok((info, _)) => assert_eq!((info.width, info.height), (WIDTH, HEIGHT)),
                    Err(error) => {
                        assert!(
                            matches!(error, Error::BadImage(_) | Error::FrameMissing(_)),
                            "{length}: {error}"
                        );
                    }
                }
            }
        }
        let mut damaged = file.clone();
        let middle = damaged.len() / 2;
        for byte in &mut damaged[middle..middle + 48] {
            *byte = byte.wrapping_mul(31).wrapping_add(7);
        }
        let _ = decode_frame(open, &damaged, 0, None);
        let _ = decode_frame(open, &damaged, 2, None);
    }
}
