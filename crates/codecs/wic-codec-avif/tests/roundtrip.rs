//! Encodes and decodes through the backend, without COM.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use std::io::Cursor;

use wic_codec_avif::{create, open};
use wic_codecs_core::formats::options::AVIF;
use wic_codecs_core::testing::{
    MemorySink, check_partial_decoding, decode_frame, encode_frames, encode_image, image, options, psnr,
};
use wic_codecs_core::{
    Access, AnimationInfo, DecodeRequest, Error, FrameParams, Metadata, OptionSet, OptionValue as V,
    PixelFormat as P, Rect, Scaling, Settings,
};

const WIDTH: u32 = 203;
const HEIGHT: u32 = 91;

/// The fastest the encoder goes: the tests are about the codec, not about libaom.
const FAST: (&str, V) = ("Speed", V::I32(10));

fn distance(format: P, decoded: &[u8]) -> f64 {
    let stride = format.row_bytes(WIDTH);
    psnr(format, &image(format, WIDTH, HEIGHT), stride, decoded, stride, WIDTH, HEIGHT)
}

fn fast(values: &[(&str, V)]) -> OptionSet {
    let mut all = vec![FAST];
    all.extend(values.iter().cloned());
    options(AVIF, &all)
}

fn lossless(values: &[(&str, V)]) -> OptionSet {
    let mut all = vec![FAST, ("Lossless", V::Bool(true))];
    all.extend(values.iter().cloned());
    options(AVIF, &all)
}

fn params(format: P, width: u32, height: u32) -> FrameParams {
    FrameParams { width, height, format, dpi: (96.0, 96.0), metadata: Metadata::default() }
}

/// The format a file made from pixels of a format reports.
fn native(format: P) -> P {
    match format {
        P::Rgba32 | P::Pbgra32 | P::Prgba32 => P::Bgra32,
        P::Rgb24 | P::Bgr32 => P::Bgr24,
        P::Prgba64 => P::Rgba64,
        other => other,
    }
}

#[test]
fn lossless_round_trip_is_exact() {
    for format in [P::Bgra32, P::Bgr24, P::Rgba32, P::Rgb24, P::Gray8] {
        let file = encode_image(create, format, WIDTH, HEIGHT, &lossless(&[])).unwrap();
        assert_eq!(&file[4..12], b"ftypavif", "{format:?}");
        let (info, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        assert_eq!((info.width, info.height, info.format), (WIDTH, HEIGHT, native(format)), "{format:?}");
        assert_eq!(info.formats.len(), 11);
        assert_eq!(
            (info.scaling, info.access, info.duration_ms, info.dpi),
            (Scaling::None, Access::Random, None, (96.0, 96.0))
        );
        assert!(pixels == image(format, WIDTH, HEIGHT), "{format:?} changed");
    }
    // The fourth byte of this format is not alpha and is not stored
    let file = encode_image(create, P::Bgr32, WIDTH, HEIGHT, &lossless(&[])).unwrap();
    let (info, pixels) = decode_frame(open, &file, 0, None).unwrap();
    assert_eq!(info.format, P::Bgr24);
    let source = image(P::Bgr32, WIDTH, HEIGHT);
    assert!(pixels.chunks(3).zip(source.chunks(4)).all(|(decoded, source)| decoded == &source[..3]));
    // Sixteen bits are stored as twelve
    for format in [P::Rgba64, P::Rgb48, P::Gray16] {
        let file = encode_image(create, format, WIDTH, HEIGHT, &lossless(&[])).unwrap();
        let (info, pixels) = decode_frame(open, &file, 0, None).unwrap();
        assert_eq!(info.format, format);
        let close = distance(format, &pixels);
        assert!(close > 70.0, "{format:?}: {close:.1} dB");
    }
    // Premultiplied pixels are stored straight, and come back as either
    for format in [P::Pbgra32, P::Prgba32, P::Prgba64] {
        let file = encode_image(create, format, WIDTH, HEIGHT, &lossless(&[])).unwrap();
        let (info, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        assert_eq!(info.format, native(format));
        let close = distance(format, &pixels);
        assert!(close > 45.0, "{format:?}: {close:.1} dB");
    }
}

#[test]
fn quality_trades_size_for_fidelity() {
    for format in [P::Bgra32, P::Bgr24, P::Gray8, P::Rgb48] {
        let mut last = (0usize, 0.0f64);
        for quality in [0.2f32, 0.5, 0.75, 0.95] {
            let lossy = fast(&[("ImageQuality", V::F32(quality))]);
            let file = encode_image(create, format, WIDTH, HEIGHT, &lossy).unwrap();
            let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
            let close = distance(format, &pixels);
            assert!(file.len() > last.0, "{format:?} at {quality}: {} bytes after {}", file.len(), last.0);
            assert!(close > last.1, "{format:?} at {quality}: {close:.1} dB after {:.1}", last.1);
            last = (file.len(), close);
        }
        assert!(last.1 > 38.0, "{format:?}: {:.1} dB at the top", last.1);
        let whole = encode_image(create, format, WIDTH, HEIGHT, &lossless(&[])).unwrap();
        assert!(last.0 < whole.len(), "{format:?}: {} bytes, lossless {}", last.0, whole.len());
    }
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &options(AVIF, &[])).unwrap();
    let close = distance(P::Bgr24, &decode_frame(open, &file, 0, None).unwrap().1);
    assert!((32.0..55.0).contains(&close), "the default quality gives {close:.1} dB");
}

#[test]
fn a_file_is_decoded_to_every_format() {
    for (source, deep) in [(P::Bgra32, false), (P::Bgr24, false), (P::Gray8, false), (P::Rgba64, true)] {
        let chosen = if deep { lossless(&[]) } else { lossless(&[("BitDepth", V::I32(8))]) };
        let file = encode_image(create, source, WIDTH, HEIGHT, &chosen).unwrap();
        let info = open(Box::new(Cursor::new(file.clone()))).unwrap().frame_info(0).unwrap();
        assert_eq!(info.format, source);
        for format in info.formats {
            let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
            let (gray, to_gray) = (source.channels() == 1, format.channels() == 1);
            if !source.has_alpha() && format.has_alpha() {
                // Alpha the file does not have is full
                let size = format.bytes_per_pixel();
                let full = if size == 4 { &[0xFF][..] } else { &[0xFF, 0xFF][..] };
                assert!(pixels.chunks(size).all(|pixel| pixel.ends_with(full)), "{source:?} as {format:?}");
            }
            if gray && !to_gray && format.bytes_per_pixel() <= 4 {
                assert!(
                    pixels
                        .chunks(format.bytes_per_pixel())
                        .all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2])
                );
            }
            // What the file does not hold of the test picture is not compared: alpha, or color
            if source.has_alpha() != format.has_alpha() || gray != to_gray {
                continue;
            }
            let expected = image(format, WIDTH, HEIGHT);
            let stride = format.row_bytes(WIDTH);
            let close = psnr(format, &expected, stride, &pixels, stride, WIDTH, HEIGHT);
            assert!(close > 45.0, "{source:?} as {format:?}: {close:.1} dB");
        }
        assert!(matches!(decode_frame(open, &file, 0, Some(P::Cmyk32)), Err(Error::UnsupportedPixelFormat)));
    }
}

#[test]
fn chroma_layouts_and_depths() {
    for (subsampling, floor) in [(0u8, 40.0), (1, 34.0), (2, 32.0), (3, 12.0)] {
        for depth in [8, 10, 12] {
            for format in [P::Bgra32, P::Rgb48] {
                let chosen = fast(&[
                    ("ImageQuality", V::F32(0.9)),
                    ("ChromaSubsampling", V::U8(subsampling)),
                    ("BitDepth", V::I32(depth)),
                ]);
                let file = encode_image(create, format, WIDTH, HEIGHT, &chosen).unwrap();
                let (info, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
                let expected = match (depth > 8, format.has_alpha(), subsampling == 3) {
                    (false, true, _) => P::Bgra32,
                    (false, false, true) => P::Gray8,
                    (false, false, false) => P::Bgr24,
                    (true, true, _) => P::Rgba64,
                    (true, false, true) => P::Gray16,
                    (true, false, false) => P::Rgb48,
                };
                assert_eq!(info.format, expected, "{format:?} at {depth} bits, layout {subsampling}");
                let close = distance(format, &pixels);
                assert!(close > floor, "{format:?} at {depth} bits, layout {subsampling}: {close:.1} dB");
                check_partial_decoding(open, &file, 0, format);
                check_partial_decoding(open, &file, 0, info.format);
            }
        }
    }
}

#[test]
fn every_range_and_matrix_is_converted_exactly() {
    for full in [false, true] {
        for matrix in [1, 5, 6, 9] {
            for (format, depth) in [(P::Bgr24, 8), (P::Bgra32, 8), (P::Rgb48, 10)] {
                let chosen = fast(&[
                    ("ImageQuality", V::F32(0.97)),
                    ("ChromaSubsampling", V::U8(0)),
                    ("FullRange", V::Bool(full)),
                    ("MatrixCoefficients", V::I32(matrix)),
                    ("BitDepth", V::I32(depth)),
                ]);
                let file = encode_image(create, format, WIDTH, HEIGHT, &chosen).unwrap();
                let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
                let close = distance(format, &pixels);
                assert!(close > 44.0, "{format:?} with matrix {matrix}, full range {full}: {close:.1} dB");
            }
        }
    }
}

#[test]
fn parts_of_a_frame_are_the_parts_of_the_whole() {
    for (width, height) in [(203, 91), (64, 64), (33, 17), (2, 9), (1, 1)] {
        for subsampling in 0..=2 {
            for format in [P::Bgra32, P::Bgr24, P::Gray8, P::Rgba64, P::Pbgra32] {
                let chosen = fast(&[("ChromaSubsampling", V::U8(subsampling))]);
                let file = encode_image(create, format, width, height, &chosen).unwrap();
                check_partial_decoding(open, &file, 0, format);
            }
        }
    }
    // Requests that do not fit
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &fast(&[])).unwrap();
    let mut decoder = open(Box::new(Cursor::new(file))).unwrap();
    let mut out = vec![0u8; WIDTH as usize * 3 * HEIGHT as usize];
    let mut request = DecodeRequest {
        scaled_width: WIDTH,
        scaled_height: HEIGHT,
        rect: Rect::full(WIDTH, HEIGHT),
        format: P::Bgr24,
    };
    assert!(matches!(decoder.decode(1, &request, &mut out, 609), Err(Error::FrameMissing(1))));
    assert!(matches!(decoder.frame_info(2), Err(Error::FrameMissing(2))));
    assert!(matches!(decoder.metadata(1), Err(Error::FrameMissing(1))));
    assert!(matches!(decoder.decode(0, &request, &mut out, 608), Err(Error::InvalidArgument(_))));
    assert!(matches!(decoder.decode(0, &request, &mut out[1..], 609), Err(Error::InvalidArgument(_))));
    request.rect = Rect { x: 200, y: 0, width: 4, height: 1 };
    assert!(matches!(decoder.decode(0, &request, &mut out, 609), Err(Error::InvalidArgument(_))));
    request.rect = Rect::full(102, 46);
    (request.scaled_width, request.scaled_height) = (102, 46);
    assert!(matches!(decoder.decode(0, &request, &mut out, 609), Err(Error::InvalidArgument(_))));
    assert_eq!((decoder.container().frame_count, decoder.container().animation), (1, None));
}

#[test]
fn tall_images_are_converted_in_bands() {
    // More rows than are converted at a time, with and without a grid whose cells end inside a band
    for (format, width, height, grid) in [
        (P::Bgra32, 300, 2000, 1),
        (P::Rgba64, 300, 2000, 2),
        (P::Bgr24, 1200, 700, 1),
        (P::Gray8, 2000, 1500, 3),
    ] {
        let stride = format.row_bytes(width);
        let source = image(format, width, height);
        let file =
            encode_image(create, format, width, height, &lossless(&[("GridRows", V::I32(grid))])).unwrap();
        let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        let close = psnr(format, &source, stride, &pixels, stride, width, height);
        assert!(pixels == source || (format == P::Rgba64 && close > 70.0), "{format:?}: {close:.1} dB");
        for subsampling in [1u8, 2] {
            let chosen = [
                ("ChromaSubsampling", V::U8(subsampling)),
                ("GridRows", V::I32(grid)),
                ("ImageQuality", V::F32(0.9)),
            ];
            let file = encode_image(create, format, width, height, &fast(&chosen)).unwrap();
            let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
            let close = psnr(format, &source, stride, &pixels, stride, width, height);
            assert!(close > 34.0, "{format:?} with layout {subsampling}: {close:.1} dB");
        }
    }
}

/// The frames of an animation: the test image, each time with other colors.
fn frames(format: P, count: u8) -> Vec<Vec<u8>> {
    (0..count)
        .map(|index| {
            image(format, WIDTH, HEIGHT)
                .iter()
                .map(|byte| byte.wrapping_add(index.wrapping_mul(53)))
                .collect()
        })
        .collect()
}

#[test]
fn animations_keep_their_frames_and_their_time() {
    for format in [P::Bgra32, P::Bgr24, P::Rgb48] {
        let pictures = frames(format, 4);
        let durations = [40u32, 100, 250, 1000];
        let sets: Vec<OptionSet> = durations
            .iter()
            .map(|&duration| lossless(&[("FrameDuration", V::U32(duration)), ("LoopCount", V::U32(3))]))
            .collect();
        let list: Vec<(FrameParams, &[u8], &OptionSet)> = pictures
            .iter()
            .zip(&sets)
            .map(|(picture, set)| (params(format, WIDTH, HEIGHT), &picture[..], set))
            .collect();
        let file = encode_frames(create, &list, 16).unwrap();
        assert_eq!(&file[4..12], b"ftypavis", "{format:?}");
        let mut decoder = open(Box::new(Cursor::new(file.clone()))).unwrap();
        assert_eq!(
            *decoder.container(),
            wic_codecs_core::ContainerInfo {
                frame_count: 4,
                animation: Some(AnimationInfo { loop_count: 3 })
            }
        );
        // In any order, and again
        for index in [2u32, 0, 3, 1, 1, 0] {
            let info = decoder.frame_info(index).unwrap();
            assert_eq!(info.duration_ms, Some(durations[index as usize]), "{format:?} frame {index}");
            let (_, pixels) = decode_frame(open, &file, index, Some(format)).unwrap();
            let stride = format.row_bytes(WIDTH);
            let exact = pixels == pictures[index as usize];
            let close = psnr(format, &pictures[index as usize], stride, &pixels, stride, WIDTH, HEIGHT);
            assert!(exact || (format == P::Rgb48 && close > 70.0), "{format:?} frame {index}: {close:.1} dB");
            let mut out = vec![0u8; stride * HEIGHT as usize];
            let request = DecodeRequest {
                scaled_width: WIDTH,
                scaled_height: HEIGHT,
                rect: Rect::full(WIDTH, HEIGHT),
                format,
            };
            decoder.decode(index, &request, &mut out, stride).unwrap();
            assert!(out == pixels, "{format:?} frame {index} after others");
        }
        assert!(matches!(decoder.frame_info(4), Err(Error::FrameMissing(4))));
    }
    // An animation that plays for ever, with lossy frames that build on each other
    let pictures = frames(P::Bgr24, 6);
    let set =
        fast(&[("FrameDuration", V::U32(33)), ("KeyframeInterval", V::I32(4)), ("Timescale", V::U32(90000))]);
    let list: Vec<(FrameParams, &[u8], &OptionSet)> =
        pictures.iter().map(|picture| (params(P::Bgr24, WIDTH, HEIGHT), &picture[..], &set)).collect();
    let file = encode_frames(create, &list, 16).unwrap();
    let mut decoder = open(Box::new(Cursor::new(file.clone()))).unwrap();
    assert_eq!(decoder.container().animation, Some(AnimationInfo { loop_count: 0 }));
    for index in [5u32, 2, 0, 3] {
        assert_eq!(decoder.frame_info(index).unwrap().duration_ms, Some(33));
        let (_, pixels) = decode_frame(open, &file, index, None).unwrap();
        let close = psnr(P::Bgr24, &pictures[index as usize], 609, &pixels, 609, WIDTH, HEIGHT);
        assert!(close > 30.0, "frame {index}: {close:.1} dB");
    }
    // Frames of one size and one format only
    let mut encoder = create(Box::new(MemorySink::new())).unwrap();
    encoder.begin_frame(&params(P::Bgr24, 64, 64), &fast(&[])).unwrap();
    encoder.write_rows(&image(P::Bgr24, 64, 64), 192, 64).unwrap();
    encoder.end_frame().unwrap();
    assert!(matches!(
        encoder.begin_frame(&params(P::Bgr24, 64, 65), &fast(&[])),
        Err(Error::InvalidArgument(_))
    ));
    assert!(matches!(
        encoder.begin_frame(&params(P::Rgb24, 64, 64), &fast(&[])),
        Err(Error::InvalidArgument(_))
    ));
}

#[test]
fn grids_of_cells() {
    for (format, subsampling, width, height) in [
        (P::Bgra32, 0u8, 203, 131),
        (P::Bgr24, 2, 256, 192),
        (P::Rgb48, 1, 200, 131),
        (P::Gray8, 0, 203, 131),
    ] {
        let single = lossless(&[("GridCols", V::I32(1)), ("GridRows", V::I32(1))]);
        let single = encode_image(create, format, width, height, &single).unwrap();
        for (columns, lines) in [(2, 2), (3, 1), (1, 2)] {
            let grid = [("GridCols", V::I32(columns)), ("GridRows", V::I32(lines))];
            let file = encode_image(create, format, width, height, &lossless(&grid)).unwrap();
            assert!(file != single);
            let (info, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
            assert_eq!((info.width, info.height), (width, height));
            assert!(
                pixels == decode_frame(open, &single, 0, Some(format)).unwrap().1,
                "{format:?} {columns}x{lines}"
            );
            let mut lossy = vec![("ChromaSubsampling", V::U8(subsampling)), ("ImageQuality", V::F32(0.9))];
            lossy.extend(grid);
            let file = encode_image(create, format, width, height, &fast(&lossy)).unwrap();
            let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
            let stride = format.row_bytes(width);
            let close = psnr(format, &image(format, width, height), stride, &pixels, stride, width, height);
            assert!(close > 32.0, "{format:?} {columns}x{lines}: {close:.1} dB");
            check_partial_decoding(open, &file, 0, format);
        }
    }
    // Cells are at least 64 pixels a side, and even where the chroma is halved
    for (width, height, values) in [
        (203, 131, vec![("GridCols", V::I32(4))]),
        (203, 131, vec![("GridRows", V::I32(3))]),
        (203, 132, vec![("GridCols", V::I32(2)), ("ChromaSubsampling", V::U8(2))]),
        (204, 131, vec![("GridRows", V::I32(2)), ("ChromaSubsampling", V::U8(2))]),
        (203, 131, vec![("GridCols", V::I32(257))]),
    ] {
        let result = encode_image(create, P::Bgr24, width, height, &fast(&values));
        assert!(matches!(result, Err(Error::InvalidOption { .. })), "{values:?} is accepted");
    }
    // A grid is one image: it cannot be a frame of an animation
    let grid = fast(&[("GridCols", V::I32(2))]);
    let picture = image(P::Bgr24, 200, 100);
    let list = [
        (params(P::Bgr24, 200, 100), &picture[..], &grid),
        (params(P::Bgr24, 200, 100), &picture[..], &grid),
    ];
    assert!(matches!(encode_frames(create, &list, 16), Err(Error::Unsupported(_))));
}

/// Turns a picture the way a file asks for: quarter turns anti-clockwise, then a mirror.
fn turned(pixels: &[u8], width: u32, height: u32, turns: u8, mirror: u8) -> (Vec<u8>, u32, u32) {
    let (mut pixels, mut width, mut height) = (pixels.to_vec(), width as usize, height as usize);
    for _ in 0..turns {
        // The right edge becomes the top
        let mut next = vec![0u8; pixels.len()];
        for y in 0..width {
            for x in 0..height {
                let from = (x * width + (width - 1 - y)) * 3;
                next[(y * height + x) * 3..][..3].copy_from_slice(&pixels[from..from + 3]);
            }
        }
        (pixels, width, height) = (next, height, width);
    }
    let rows: Vec<&[u8]> = pixels.chunks(width * 3).collect();
    let pixels = match mirror {
        1 => rows.iter().rev().flat_map(|row| row.to_vec()).collect(),
        2 => {
            rows.iter().flat_map(|row| row.chunks(3).rev().flatten().copied().collect::<Vec<u8>>()).collect()
        }
        _ => pixels.clone(),
    };
    (pixels, width as u32, height as u32)
}

#[test]
fn rotation_and_mirroring_are_applied() {
    let source = image(P::Bgr24, WIDTH, HEIGHT);
    for turns in 0..4u8 {
        for mirror in 0..3u8 {
            for subsampling in [0u8, 2] {
                let exact = subsampling == 0;
                let mut values = vec![("Rotation", V::U8(turns)), ("Mirror", V::U8(mirror))];
                if exact {
                    values.push(("Lossless", V::Bool(true)));
                } else {
                    values.extend([("ChromaSubsampling", V::U8(2)), ("ImageQuality", V::F32(0.9))]);
                }
                let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &fast(&values)).unwrap();
                let (info, pixels) = decode_frame(open, &file, 0, Some(P::Bgr24)).unwrap();
                let (expected, width, height) = turned(&source, WIDTH, HEIGHT, turns, mirror);
                assert_eq!((info.width, info.height), (width, height), "{turns} turns, mirror {mirror}");
                let stride = width as usize * 3;
                let close = psnr(P::Bgr24, &expected, stride, &pixels, stride, width, height);
                assert!(
                    if exact { pixels == expected } else { close > 32.0 },
                    "{turns} turns, mirror {mirror}: {close:.1} dB"
                );
                check_partial_decoding(open, &file, 0, P::Bgr24);
            }
        }
    }
}

/// EXIF data that says how a picture is to be turned.
fn exif(orientation: u8, big_endian: bool) -> Vec<u8> {
    if big_endian {
        [&b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0"[..], &[orientation], &[0; 6]].concat()
    } else {
        [&b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0"[..], &[orientation], &[0; 7]].concat()
    }
}

#[test]
fn the_orientation_of_exif_data_becomes_that_of_the_file() {
    let source = image(P::Bgr24, WIDTH, HEIGHT);
    // What the eight orientations ask for, as quarter turns anti-clockwise and a mirror after them
    let meaning = [(0, 0), (0, 2), (2, 0), (0, 1), (3, 2), (3, 0), (1, 2), (1, 0)];
    for (orientation, (turns, mirror)) in (1u8..).zip(meaning) {
        for big_endian in [false, true] {
            let metadata = Metadata { exif: Some(exif(orientation, big_endian)), ..Metadata::default() };
            let frame = FrameParams { metadata, ..params(P::Bgr24, WIDTH, HEIGHT) };
            let file = encode_frames(create, &[(frame.clone(), &source, &lossless(&[]))], 16).unwrap();
            let (info, pixels) = decode_frame(open, &file, 0, Some(P::Bgr24)).unwrap();
            let (expected, width, height) = turned(&source, WIDTH, HEIGHT, turns, mirror);
            assert_eq!((info.width, info.height), (width, height), "orientation {orientation}");
            assert!(pixels == expected, "orientation {orientation}");
            // The picture comes out turned: its data must not ask for it again
            let mut decoder = open(Box::new(Cursor::new(file))).unwrap();
            assert_eq!(
                decoder.metadata(0).unwrap().exif,
                Some(exif(1, big_endian)),
                "orientation {orientation}"
            );
            // The options have the last word
            let chosen = lossless(&[("Rotation", V::U8(0))]);
            let file = encode_frames(create, &[(frame, &source, &chosen)], 16).unwrap();
            assert!(decode_frame(open, &file, 0, Some(P::Bgr24)).unwrap().1 == source);
        }
    }
}

#[test]
fn metadata_survives() {
    let icc: Vec<u8> = (0..3000u32).map(|index| (index * 7 % 251) as u8).collect();
    let exif = exif(1, false);
    let xmp = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF/></x:xmpmeta>".to_vec();
    let all = Metadata { icc: Some(icc.clone()), exif: Some(exif.clone()), xmp: Some(xmp.clone()) };
    for metadata in [
        all.clone(),
        Metadata::default(),
        Metadata { icc: Some(icc), ..Metadata::default() },
        Metadata { exif: Some(exif), ..Metadata::default() },
        Metadata { xmp: Some(xmp), ..Metadata::default() },
    ] {
        for grid in [1, 2] {
            let frame = FrameParams { metadata: metadata.clone(), ..params(P::Bgra32, 160, 80) };
            let chosen = lossless(&[("GridCols", V::I32(grid))]);
            let file = encode_frames(create, &[(frame, &image(P::Bgra32, 160, 80), &chosen)], 16).unwrap();
            let mut decoder = open(Box::new(Cursor::new(file.clone()))).unwrap();
            assert_eq!(decoder.metadata(0).unwrap(), metadata);
            assert!(decode_frame(open, &file, 0, None).unwrap().1 == image(P::Bgra32, 160, 80));
        }
    }
    // The frames of an animation share the metadata of the first
    let frame = FrameParams { metadata: all.clone(), ..params(P::Bgr24, 64, 64) };
    let picture = image(P::Bgr24, 64, 64);
    let set = fast(&[]);
    let list = [(frame, &picture[..], &set), (params(P::Bgr24, 64, 64), &picture[..], &set)];
    let file = encode_frames(create, &list, 16).unwrap();
    let mut decoder = open(Box::new(Cursor::new(file))).unwrap();
    assert_eq!(decoder.metadata(0).unwrap(), all);
    assert_eq!(decoder.metadata(1).unwrap(), all);
}

#[test]
fn alpha_that_hides_nothing_is_not_stored() {
    let opaque: Vec<u8> = image(P::Bgr32, WIDTH, HEIGHT)
        .chunks(4)
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
        .collect();
    let set = lossless(&[]);
    let file = encode_frames(create, &[(params(P::Bgra32, WIDTH, HEIGHT), &opaque, &set)], 16).unwrap();
    let (info, pixels) = decode_frame(open, &file, 0, Some(P::Bgra32)).unwrap();
    assert_eq!(info.format, P::Bgr24);
    assert!(pixels == opaque);
    // In an animation every frame has the planes of the first
    let list = [
        (params(P::Bgra32, WIDTH, HEIGHT), &opaque[..], &set),
        (params(P::Bgra32, WIDTH, HEIGHT), &opaque[..], &set),
    ];
    let file = encode_frames(create, &list, 16).unwrap();
    assert_eq!(decode_frame(open, &file, 1, None).unwrap().0.format, P::Bgra32);
    // Premultiplied storage
    let stored = fast(&[("PremultiplyAlpha", V::Bool(true)), ("ImageQuality", V::F32(0.95))]);
    for format in [P::Bgra32, P::Pbgra32] {
        let file = encode_image(create, format, WIDTH, HEIGHT, &stored).unwrap();
        let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        let close = distance(format, &pixels);
        assert!(close > 34.0, "{format:?}: {close:.1} dB");
    }
}

#[test]
fn every_option_reaches_the_file() {
    let format = P::Bgra32;
    let base = encode_image(create, format, WIDTH, HEIGHT, &fast(&[])).unwrap();
    let cases: [(&str, V); 19] = [
        ("ImageQuality", V::F32(0.3)),
        ("AlphaQuality", V::F32(0.4)),
        ("Speed", V::I32(8)),
        ("ChromaSubsampling", V::U8(2)),
        ("BitDepth", V::I32(10)),
        ("FullRange", V::Bool(false)),
        ("ColorPrimaries", V::I32(9)),
        ("TransferCharacteristics", V::I32(16)),
        ("MatrixCoefficients", V::I32(6)),
        ("PremultiplyAlpha", V::Bool(true)),
        ("MinQuantizer", V::I32(40)),
        ("MaxQuantizer", V::I32(10)),
        ("MaxContentLightLevel", V::I32(1000)),
        ("MaxPicAverageLightLevel", V::I32(400)),
        ("Rotation", V::U8(2)),
        ("Mirror", V::U8(1)),
        ("CodecSpecificOptions", V::Str("tune=ssim; sharpness=3".into())),
        ("Lossless", V::Bool(true)),
        ("GridCols", V::I32(2)),
    ];
    for (name, value) in cases {
        let file = encode_image(create, format, WIDTH, HEIGHT, &fast(&[(name, value.clone())])).unwrap();
        assert!(file != base, "{name} = {value:?} changes nothing");
        let (info, _) = decode_frame(open, &file, 0, Some(format)).unwrap();
        assert_eq!((info.width, info.height), (WIDTH, HEIGHT));
    }
    // The limits of the alpha quantizer bind where alpha is not lossless
    let coarse = [("AlphaQuality", V::F32(0.3))];
    let plain = encode_image(create, format, WIDTH, HEIGHT, &fast(&coarse)).unwrap();
    for (name, value) in [("MaxQuantizerAlpha", V::I32(5)), ("MinQuantizerAlpha", V::I32(60))] {
        let file =
            encode_image(create, format, WIDTH, HEIGHT, &fast(&[coarse[0].clone(), (name, value)])).unwrap();
        assert!(file != plain, "{name} changes nothing");
    }
    // Tiles by hand, the position of the chroma samples and the way the chroma is made
    let wide = |values: &[(&str, V)]| encode_image(create, P::Bgr24, 512, 256, &fast(values)).unwrap();
    let plain = wide(&[("AutoTiling", V::Bool(false)), ("ChromaSubsampling", V::U8(2))]);
    for (name, value) in [
        ("TileColsLog2", V::I32(1)),
        ("TileRowsLog2", V::I32(1)),
        ("ChromaSamplePosition", V::U8(2)),
        ("ChromaDownsampling", V::U8(1)),
    ] {
        let file =
            wide(&[("AutoTiling", V::Bool(false)), ("ChromaSubsampling", V::U8(2)), (name, value.clone())]);
        assert!(file != plain || name == "ChromaDownsampling", "{name} = {value:?} changes nothing");
        assert_eq!(decode_frame(open, &file, 0, None).unwrap().0.width, 512);
    }
    // Tiles the encoder chooses: there are some when it has threads and the picture is large enough
    let large = |automatic| {
        encode_image(create, P::Bgr24, 1024, 1024, &fast(&[("AutoTiling", V::Bool(automatic))])).unwrap()
    };
    assert!(large(true) != large(false) || Settings::get().threads < 2);
}

#[test]
fn options_out_of_range_are_refused() {
    let cases = [
        ("ImageQuality", V::F32(1.5)),
        ("AlphaQuality", V::F32(-0.1)),
        ("Speed", V::I32(11)),
        ("ChromaSubsampling", V::U8(4)),
        ("BitDepth", V::I32(9)),
        ("ColorPrimaries", V::I32(256)),
        ("MatrixCoefficients", V::I32(0)),
        ("ChromaDownsampling", V::U8(4)),
        ("TileRowsLog2", V::I32(7)),
        ("TileColsLog2", V::I32(-1)),
        ("GridCols", V::I32(-1)),
        ("GridRows", V::I32(300)),
        ("KeyframeInterval", V::I32(-1)),
        ("Timescale", V::U32(0)),
        ("MinQuantizer", V::I32(64)),
        ("MaxQuantizerAlpha", V::I32(-1)),
        ("ChromaSamplePosition", V::U8(3)),
        ("MaxContentLightLevel", V::I32(65536)),
        ("Rotation", V::U8(4)),
        ("Mirror", V::U8(3)),
        ("CodecSpecificOptions", V::Str("tune=ss\0im".into())),
    ];
    for (name, value) in cases {
        let chosen = fast(&[("ChromaSubsampling", V::U8(2)), (name, value.clone())]);
        let result = encode_image(create, P::Bgra32, WIDTH, HEIGHT, &chosen);
        let Err(Error::InvalidOption { name: reported, .. }) = result else {
            panic!("{name} = {value:?} is accepted");
        };
        assert_eq!(reported, name);
    }
    // What libaom does not know, it says when it is asked to encode
    let unknown = fast(&[("CodecSpecificOptions", V::Str("no-such-option=1".into()))]);
    assert!(matches!(encode_image(create, P::Bgr24, 64, 64, &unknown), Err(Error::Library { .. })));
}

#[test]
fn the_encoder_keeps_its_order() {
    let pixels = image(P::Bgra32, WIDTH, HEIGHT);
    let stride = P::Bgra32.row_bytes(WIDTH);
    let sink = MemorySink::new();
    let mut encoder = create(Box::new(sink.clone())).unwrap();
    assert!(matches!(encoder.write_rows(&pixels, stride, 1), Err(Error::WrongState(_))));
    assert!(matches!(encoder.end_frame(), Err(Error::WrongState(_))));
    assert!(matches!(encoder.finish(), Err(Error::WrongState(_))));
    assert!(matches!(
        encoder.begin_frame(&params(P::Bgra32, 0, 5), &lossless(&[])),
        Err(Error::InvalidArgument(_))
    ));
    assert!(matches!(
        encoder.begin_frame(&params(P::Cmyk32, 5, 5), &lossless(&[])),
        Err(Error::UnsupportedPixelFormat)
    ));
    encoder.begin_frame(&params(P::Bgra32, WIDTH, HEIGHT), &lossless(&[])).unwrap();
    assert!(matches!(
        encoder.begin_frame(&params(P::Bgra32, WIDTH, HEIGHT), &lossless(&[])),
        Err(Error::WrongState(_))
    ));
    assert!(matches!(encoder.write_rows(&pixels, stride - 1, 2), Err(Error::InvalidArgument(_))));
    assert!(matches!(encoder.write_rows(&pixels[..stride], stride, 2), Err(Error::InvalidArgument(_))));
    // Rows in any number, further apart than they are long
    let mut padded = vec![0xEEu8; (stride + 7) * HEIGHT as usize];
    for (line, source) in padded.chunks_mut(stride + 7).zip(pixels.chunks(stride)) {
        line[..stride].copy_from_slice(source);
    }
    encoder.write_rows(&padded, stride + 7, 39).unwrap();
    assert!(matches!(encoder.end_frame(), Err(Error::WrongState(_))));
    assert!(matches!(encoder.finish(), Err(Error::WrongState(_))));
    assert!(matches!(encoder.write_rows(&pixels, stride, HEIGHT - 38), Err(Error::InvalidArgument(_))));
    encoder.write_rows(&padded[39 * (stride + 7)..padded.len() - 7], stride + 7, HEIGHT - 39).unwrap();
    encoder.end_frame().unwrap();
    encoder.finish().unwrap();
    assert!(matches!(encoder.finish(), Err(Error::WrongState(_))));
    assert!(matches!(
        encoder.begin_frame(&params(P::Bgra32, WIDTH, HEIGHT), &lossless(&[])),
        Err(Error::WrongState(_))
    ));
    assert!(decode_frame(open, &sink.bytes(), 0, None).unwrap().1 == pixels);
    // Encoders that are given up
    for rows in [0, 5, HEIGHT] {
        let mut encoder = create(Box::new(MemorySink::new())).unwrap();
        encoder.begin_frame(&params(P::Bgra32, WIDTH, HEIGHT), &fast(&[])).unwrap();
        encoder.write_rows(&pixels, stride, rows).unwrap();
    }
}

#[test]
fn damaged_files_do_no_harm() {
    for garbage in
        [&b""[..], b"\0\0\0\x1Cftypavif", b"\0\0\0\x1Cftypavif\0\0\0\0avifmif1miaf", &[0xFF; 400], &[0; 64]]
    {
        assert!(open(Box::new(Cursor::new(garbage.to_vec()))).is_err(), "{garbage:?}");
    }
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let picture = image(P::Bgra32, 97, 61);
    let set = fast(&[("ChromaSubsampling", V::U8(2))]);
    let still = encode_image(create, P::Bgra32, 97, 61, &set).unwrap();
    let grid = encode_image(create, P::Bgra32, 160, 80, &fast(&[("GridCols", V::I32(2))])).unwrap();
    let list =
        [(params(P::Bgra32, 97, 61), &picture[..], &set), (params(P::Bgra32, 97, 61), &picture[..], &set)];
    let moving = encode_frames(create, &list, 16).unwrap();
    for file in [still, grid, moving] {
        // Files cut short
        for length in [3, 16, 40, 100, 300, file.len() / 2, file.len() - 40, file.len() - 1] {
            let Ok(mut decoder) = open(Box::new(Cursor::new(file[..length].to_vec()))) else { continue };
            let Ok(info) = decoder.frame_info(0) else { continue };
            let stride = info.format.row_bytes(info.width);
            let mut out = vec![0u8; stride * info.height as usize];
            let request = DecodeRequest {
                scaled_width: info.width,
                scaled_height: info.height,
                rect: Rect::full(info.width, info.height),
                format: info.format,
            };
            assert!(
                decoder.decode(0, &request, &mut out, stride).is_err(),
                "{length} bytes of {}",
                file.len()
            );
        }
        // Files with bytes changed
        for round in 0..150 {
            let mut broken = file.clone();
            for _ in 0..1 + next() % 4 {
                let range = if round % 2 == 0 { broken.len().min(600) } else { broken.len() };
                broken[(next() % range as u64) as usize] = (next() >> 32) as u8;
            }
            let Ok(mut decoder) = open(Box::new(Cursor::new(broken))) else { continue };
            let count = decoder.container().frame_count.min(3);
            for index in 0..count {
                let Ok(info) = decoder.frame_info(index) else { continue };
                if u64::from(info.width) * u64::from(info.height) > 1 << 22 {
                    continue;
                }
                let stride = info.format.row_bytes(info.width);
                let mut out = vec![0u8; stride * info.height as usize];
                let request = DecodeRequest {
                    scaled_width: info.width,
                    scaled_height: info.height,
                    rect: Rect::full(info.width, info.height),
                    format: info.format,
                };
                let _ = decoder.decode(index, &request, &mut out, stride);
                let _ = decoder.metadata(index);
            }
        }
    }
}
