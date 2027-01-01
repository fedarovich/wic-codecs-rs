//! Encodes and decodes through the backend, without COM.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use wic_codec_heif::{HeifDecoder, create, open};
use wic_codecs_core::formats::options::HEIC;
use wic_codecs_core::testing::{
    MemorySink, OpenDecoder, check_partial_decoding, decode_frame, encode_frames, encode_image, image,
    options, psnr,
};
use wic_codecs_core::{
    Access, AnimationInfo, ContainerInfo, DecodeRequest, Decoder, Error, FrameParams, Metadata, OptionSet,
    OptionValue as V, PixelFormat as P, Rect, Result, Scaling, Source,
};

const WIDTH: u32 = 203;
const HEIGHT: u32 = 131;

const HEVC: u8 = 0;
const JPEG: u8 = 1;
const JPEG_2000: u8 = 2;
const UNCOMPRESSED: u8 = 3;

const ALL: [P; 9] =
    [P::Bgra32, P::Bgr24, P::Rgba32, P::Rgb24, P::Bgr32, P::Gray8, P::Rgba64, P::Rgb48, P::Gray16];

/// Opens a file so that every tiled image is decoded tile by tile.
fn tiled(source: Box<dyn Source>) -> Result<Box<dyn Decoder>> {
    Ok(Box::new(HeifDecoder::with_tiles_from(source, 0)?))
}

fn with(compression: u8, values: &[(&str, V)]) -> OptionSet {
    let mut all = vec![("Compression", V::U8(compression))];
    all.extend(values.iter().cloned());
    options(HEIC, &all)
}

fn exact(compression: u8, values: &[(&str, V)]) -> OptionSet {
    let mut all = vec![("Lossless", V::Bool(true))];
    all.extend(values.iter().cloned());
    with(compression, &all)
}

fn params(format: P, width: u32, height: u32) -> FrameParams {
    FrameParams { width, height, format, dpi: (96.0, 96.0), metadata: Metadata::default() }
}

fn distance(format: P, decoded: &[u8]) -> f64 {
    let stride = format.row_bytes(WIDTH);
    psnr(format, &image(format, WIDTH, HEIGHT), stride, decoded, stride, WIDTH, HEIGHT)
}

#[test]
fn hevc_round_trip() {
    for format in ALL {
        let mut last = (0usize, 0.0f64);
        for quality in [0.3f32, 0.6, 0.9] {
            let file = encode_image(
                create,
                format,
                WIDTH,
                HEIGHT,
                &with(HEVC, &[("ImageQuality", V::F32(quality))]),
            )
            .unwrap();
            assert_eq!(&file[4..12], b"ftypheic", "{format:?}");
            let (info, pixels) =
                decode_frame(open, &file, 0, Some(format).filter(|format| *format != P::Bgr32)).unwrap();
            assert_eq!((info.width, info.height), (WIDTH, HEIGHT));
            // The pictures are stored with eight bits
            let stored = match format {
                P::Bgra32 | P::Rgba32 | P::Rgba64 => P::Bgra32,
                P::Gray8 | P::Gray16 => P::Gray8,
                _ => P::Bgr24,
            };
            assert_eq!(info.format, stored, "{format:?}");
            assert_eq!(info.formats.len(), 8);
            assert_eq!(
                (info.scaling, info.access, info.duration_ms, info.dpi),
                (Scaling::None, Access::Random, None, (96.0, 96.0))
            );
            if format == P::Bgr32 {
                continue;
            }
            let close = distance(format, &pixels);
            assert!(file.len() > last.0, "{format:?} at {quality}: {} bytes after {}", file.len(), last.0);
            assert!(close > last.1, "{format:?} at {quality}: {close:.1} dB after {:.1}", last.1);
            last = (file.len(), close);
        }
        assert!(last.1 > 36.0 || format == P::Bgr32, "{format:?}: {:.1} dB at the top", last.1);
    }
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &options(HEIC, &[])).unwrap();
    let close = distance(P::Bgr24, &decode_frame(open, &file, 0, None).unwrap().1);
    assert!((30.0..50.0).contains(&close), "the default quality gives {close:.1} dB");
    // Gray has no chroma to halve: it is exact when asked to be
    let file = encode_image(create, P::Gray8, WIDTH, HEIGHT, &exact(HEVC, &[])).unwrap();
    assert!(decode_frame(open, &file, 0, None).unwrap().1 == image(P::Gray8, WIDTH, HEIGHT));
}

#[test]
fn jpeg_2000_and_uncompressed_pictures_are_exact() {
    for compression in [JPEG_2000, UNCOMPRESSED] {
        for format in ALL {
            let file = encode_image(create, format, WIDTH, HEIGHT, &exact(compression, &[])).unwrap();
            let source = image(format, WIDTH, HEIGHT);
            if format == P::Bgr32 {
                // The fourth byte of this format is not alpha and is not stored
                let (info, pixels) = decode_frame(open, &file, 0, Some(P::Bgr24)).unwrap();
                assert!(!info.format.has_alpha());
                assert!(
                    pixels.chunks(3).zip(source.chunks(4)).all(|(decoded, source)| decoded == &source[..3])
                );
                continue;
            }
            let (info, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
            assert!(pixels == source, "{format:?} with compression {compression} changed");
            assert_eq!(info.format.sample(), format.sample(), "{format:?} is {:?}", info.format);
            check_partial_decoding(open, &file, 0, format);
        }
        // Fewer bits than the pixels have
        for depth in [10, 12] {
            let chosen = exact(compression, &[("BitDepth", V::I32(depth))]);
            for format in [P::Rgb48, P::Rgba64, P::Gray16, P::Bgr24] {
                let file = encode_image(create, format, WIDTH, HEIGHT, &chosen).unwrap();
                let (info, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
                assert!(
                    info.format.bits_per_pixel() >= 48 || info.format == P::Gray16,
                    "{format:?} is {:?}",
                    info.format
                );
                let close = distance(format, &pixels);
                assert!(close > 58.0, "{format:?} at {depth} bits: {close:.1} dB");
            }
        }
    }
    // JPEG 2000 that is not asked to be exact is close to it: the encoder of the library takes no quality
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &with(JPEG_2000, &[])).unwrap();
    let close = distance(P::Bgr24, &decode_frame(open, &file, 0, None).unwrap().1);
    assert!((45.0..100.0).contains(&close), "{close:.1} dB");
}

#[test]
fn jpeg_pictures() {
    for format in [P::Bgra32, P::Bgr24, P::Rgb48, P::Gray8] {
        let file = encode_image(create, format, WIDTH, HEIGHT, &with(JPEG, &[("ImageQuality", V::F32(0.9))]))
            .unwrap();
        assert_eq!(&file[4..12], b"ftypjpeg");
        let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        let close = distance(format, &pixels);
        assert!(close > 33.0, "{format:?}: {close:.1} dB");
        check_partial_decoding(open, &file, 0, format);
    }
}

#[test]
fn a_file_is_decoded_to_every_format() {
    for (source, compression) in [
        (P::Bgra32, JPEG_2000),
        (P::Bgr24, UNCOMPRESSED),
        (P::Gray8, UNCOMPRESSED),
        (P::Rgba64, JPEG_2000),
        (P::Gray16, UNCOMPRESSED),
        (P::Gray8, JPEG_2000),
        (P::Gray16, JPEG_2000),
        (P::Gray8, HEVC),
        (P::Bgr24, HEVC),
    ] {
        let file = encode_image(create, source, WIDTH, HEIGHT, &exact(compression, &[])).unwrap();
        let info = open(Box::new(Cursor::new(file.clone()))).unwrap().frame_info(0).unwrap();
        for format in info.formats {
            let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
            let (gray, to_gray) = (source.channels() == 1, format.channels() == 1);
            assert_eq!(info.format.channels() == 1, gray, "{source:?} with compression {compression}");
            let size = format.bytes_per_pixel();
            if !source.has_alpha() && format.has_alpha() {
                // Alpha the file does not have is full
                let full = if size == 4 { &[0xFF][..] } else { &[0xFF, 0xFF][..] };
                assert!(pixels.chunks(size).all(|pixel| pixel.ends_with(full)), "{source:?} as {format:?}");
            }
            if gray && !to_gray && size <= 4 {
                assert!(pixels.chunks(size).all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2]));
            }
            // What the file does not hold of the test picture is not compared: alpha, or color
            if source.has_alpha() != format.has_alpha() || gray != to_gray {
                continue;
            }
            let expected = image(format, WIDTH, HEIGHT);
            let stride = format.row_bytes(WIDTH);
            let close = psnr(format, &expected, stride, &pixels, stride, WIDTH, HEIGHT);
            let floor = if compression == HEVC { 30.0 } else { 45.0 };
            assert!(close > floor, "{source:?} as {format:?}: {close:.1} dB");
            check_partial_decoding(open, &file, 0, format);
        }
        assert!(matches!(decode_frame(open, &file, 0, Some(P::Cmyk32)), Err(Error::UnsupportedPixelFormat)));
    }
}

#[test]
fn grids_are_written_and_read_by_their_tiles() {
    for (format, compression, width, height, side) in [
        (P::Bgra32, UNCOMPRESSED, 203, 131, 64),
        (P::Bgr24, JPEG_2000, 256, 192, 64),
        (P::Rgb48, UNCOMPRESSED, 130, 331, 128),
        (P::Gray8, HEVC, 203, 131, 64),
        (P::Gray16, JPEG_2000, 65, 64, 64),
    ] {
        let source = image(format, width, height);
        let single = encode_image(create, format, width, height, &exact(compression, &[])).unwrap();
        let file =
            encode_image(create, format, width, height, &exact(compression, &[("TileSize", V::U32(side))]))
                .unwrap();
        assert!(file != single);
        for reader in [open, tiled] {
            let (info, pixels) = decode_frame(reader, &file, 0, Some(format)).unwrap();
            assert_eq!((info.width, info.height), (width, height));
            assert!(pixels == source, "{format:?} with compression {compression}");
            check_partial_decoding(reader, &file, 0, format);
        }
        // An image that fits a tile is not a grid
        let side = V::U32(width.max(height).next_multiple_of(2));
        assert!(
            encode_image(create, format, width, height, &exact(compression, &[("TileSize", side)])).unwrap()
                == single
        );
    }
    // Colors through HEVC, which is not exact: the tiles are where they belong
    let file = encode_image(
        create,
        P::Bgr24,
        300,
        200,
        &with(HEVC, &[("TileSize", V::U32(128)), ("ImageQuality", V::F32(0.9))]),
    )
    .unwrap();
    for reader in [open, tiled] {
        let (_, pixels) = decode_frame(reader, &file, 0, None).unwrap();
        let close = psnr(P::Bgr24, &image(P::Bgr24, 300, 200), 900, &pixels, 900, 300, 200);
        assert!(close > 34.0, "{close:.1} dB");
        check_partial_decoding(reader, &file, 0, P::Bgra32);
    }
    for side in [1u32, 63, 65] {
        let result = encode_image(create, P::Bgr24, 300, 200, &with(HEVC, &[("TileSize", V::U32(side))]));
        assert!(matches!(result, Err(Error::InvalidOption { name: "TileSize", .. })), "{side} is accepted");
    }
}

/// Turns a picture the way an orientation of EXIF asks for.
fn oriented(pixels: &[u8], width: u32, height: u32, orientation: u8) -> (Vec<u8>, u32, u32) {
    let (width, height) = (width as usize, height as usize);
    let turned = orientation > 4;
    let (new_width, new_height) = if turned { (height, width) } else { (width, height) };
    let mut out = vec![0u8; pixels.len()];
    for y in 0..new_height {
        for x in 0..new_width {
            // Where the pixel of the upright picture lies in the stored one
            let (from_x, from_y) = match orientation {
                1 => (x, y),
                2 => (width - 1 - x, y),
                3 => (width - 1 - x, height - 1 - y),
                4 => (x, height - 1 - y),
                5 => (y, x),
                6 => (y, height - 1 - x),
                7 => (width - 1 - y, height - 1 - x),
                _ => (width - 1 - y, x),
            };
            out[(y * new_width + x) * 3..][..3]
                .copy_from_slice(&pixels[(from_y * width + from_x) * 3..][..3]);
        }
    }
    (out, new_width as u32, new_height as u32)
}

/// EXIF data that says how a picture is to be turned.
fn exif(orientation: u8) -> Vec<u8> {
    [&b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0"[..], &[orientation], &[0; 7]].concat()
}

#[test]
fn orientation_is_applied() {
    let source = image(P::Bgr24, WIDTH, HEIGHT);
    for orientation in 1..=8u8 {
        let (expected, width, height) = oriented(&source, WIDTH, HEIGHT, orientation);
        for tile in [0u32, 64] {
            for from_exif in [false, true] {
                let mut values = vec![("TileSize", V::U32(tile))];
                let mut frame = params(P::Bgr24, WIDTH, HEIGHT);
                if from_exif {
                    frame.metadata.exif = Some(exif(orientation));
                } else {
                    values.push(("Orientation", V::U8(orientation)));
                    frame.metadata.exif = Some(exif(3));
                }
                let file =
                    encode_frames(create, &[(frame, &source, &exact(UNCOMPRESSED, &values))], 16).unwrap();
                for reader in [open, tiled] {
                    let (info, pixels) = decode_frame(reader, &file, 0, Some(P::Bgr24)).unwrap();
                    assert_eq!(
                        (info.width, info.height),
                        (width, height),
                        "orientation {orientation}, tiles {tile}"
                    );
                    assert!(
                        pixels == expected,
                        "orientation {orientation}, tiles {tile}, from EXIF {from_exif}"
                    );
                    check_partial_decoding(reader, &file, 0, P::Bgr24);
                    // The picture comes out turned: its data must not ask for it again
                    let mut decoder = reader(Box::new(Cursor::new(file.clone()))).unwrap();
                    assert_eq!(decoder.metadata(0).unwrap().exif, Some(exif(1)));
                }
            }
        }
    }
}

/// The frames of a sequence: the test image, shifted down each time.
fn frames(format: P, count: usize) -> Vec<Vec<u8>> {
    (0..count)
        .map(|index| {
            let mut picture = image(format, WIDTH, HEIGHT);
            picture.rotate_left(format.row_bytes(WIDTH) * index * 17);
            picture
        })
        .collect()
}

#[test]
fn sequences_keep_their_frames_and_their_time() {
    for (format, compression, floor) in [
        (P::Bgra32, HEVC, 32.0),
        (P::Bgr24, HEVC, 32.0),
        (P::Gray8, HEVC, 40.0),
        (P::Bgra32, JPEG_2000, 45.0),
        (P::Rgb48, UNCOMPRESSED, 200.0),
        (P::Bgra32, UNCOMPRESSED, 200.0),
    ] {
        let pictures = frames(format, 4);
        let durations = [40u32, 100, 250, 1000];
        let sets: Vec<OptionSet> = durations
            .iter()
            .map(|&duration| {
                let values = [
                    ("FrameDuration", V::U32(duration)),
                    ("LoopCount", V::U32(3)),
                    ("ImageQuality", V::F32(0.9)),
                    // The colors of a sequence are read as they were written
                    ("MatrixCoefficients", V::I32(if format == P::Bgr24 { 1 } else { 6 })),
                    ("FullRange", V::Bool(format != P::Bgr24)),
                ];
                if compression == HEVC { with(HEVC, &values) } else { exact(compression, &values) }
            })
            .collect();
        let list: Vec<(FrameParams, &[u8], &OptionSet)> = pictures
            .iter()
            .zip(&sets)
            .map(|(picture, set)| (params(format, WIDTH, HEIGHT), &picture[..], set))
            .collect();
        let file = encode_frames(create, &list, 16).unwrap();
        let mut decoder = open(Box::new(Cursor::new(file.clone()))).unwrap();
        assert_eq!(
            *decoder.container(),
            ContainerInfo { frame_count: 4, animation: Some(AnimationInfo { loop_count: 3 }) }
        );
        let stride = format.row_bytes(WIDTH);
        let request = DecodeRequest {
            scaled_width: WIDTH,
            scaled_height: HEIGHT,
            rect: Rect::full(WIDTH, HEIGHT),
            format,
        };
        // In any order, and again: the library decodes a sequence from its start only
        for index in [0u32, 1, 2, 3, 1, 1, 0, 3, 2] {
            let info = decoder.frame_info(index).unwrap();
            assert_eq!((info.width, info.height), (WIDTH, HEIGHT));
            assert_eq!(
                info.format.has_alpha(),
                format.has_alpha(),
                "{format:?} with compression {compression}"
            );
            assert_eq!(info.duration_ms, Some(durations[index as usize]), "{format:?} frame {index}");
            let mut pixels = vec![0u8; stride * HEIGHT as usize];
            decoder.decode(index, &request, &mut pixels, stride).unwrap();
            let close = psnr(format, &pictures[index as usize], stride, &pixels, stride, WIDTH, HEIGHT);
            assert!(close > floor, "{format:?} with compression {compression}, frame {index}: {close:.1} dB");
            assert!(
                decode_frame(open, &file, index, Some(format)).unwrap().1 == pixels,
                "{format:?} frame {index} alone"
            );
        }
        check_partial_decoding(open, &file, 2, format);
        assert!(matches!(decoder.frame_info(4), Err(Error::FrameMissing(4))));
        assert_eq!(decoder.metadata(1).unwrap(), Metadata::default());
    }
    // A sequence that plays for ever, of pictures that do not refer to each other
    let pictures = frames(P::Bgr24, 3);
    let set = with(
        HEVC,
        &[
            ("FrameDuration", V::U32(33)),
            ("LoopCount", V::U32(0)),
            ("GopStructure", V::U8(0)),
            ("Timescale", V::U32(90000)),
            ("KeyframeInterval", V::I32(2)),
        ],
    );
    let list: Vec<(FrameParams, &[u8], &OptionSet)> =
        pictures.iter().map(|picture| (params(P::Bgr24, WIDTH, HEIGHT), &picture[..], &set)).collect();
    let file = encode_frames(create, &list, 16).unwrap();
    let mut decoder = open(Box::new(Cursor::new(file))).unwrap();
    assert_eq!(decoder.container().animation, Some(AnimationInfo { loop_count: 0 }));
    assert_eq!(decoder.frame_info(2).unwrap().duration_ms, Some(33));
    // Frames of one size and one format only, and no grids
    let mut encoder = create(Box::new(MemorySink::new())).unwrap();
    let small = with(UNCOMPRESSED, &[]);
    encoder.begin_frame(&params(P::Bgr24, 64, 64), &small).unwrap();
    encoder.write_rows(&image(P::Bgr24, 64, 64), 192, 64).unwrap();
    encoder.end_frame().unwrap();
    assert!(matches!(encoder.begin_frame(&params(P::Bgr24, 64, 66), &small), Err(Error::InvalidArgument(_))));
    assert!(matches!(encoder.begin_frame(&params(P::Rgb24, 64, 64), &small), Err(Error::InvalidArgument(_))));
    let grid = with(UNCOMPRESSED, &[("TileSize", V::U32(64))]);
    let picture = image(P::Bgr24, 200, 100);
    let list = [
        (params(P::Bgr24, 200, 100), &picture[..], &grid),
        (params(P::Bgr24, 200, 100), &picture[..], &grid),
    ];
    assert!(matches!(encode_frames(create, &list, 16), Err(Error::Unsupported(_))));
}

#[test]
fn collections_of_still_images() {
    let sizes = [(203u32, 131u32, P::Bgra32), (64, 90, P::Gray8), (300, 70, P::Rgb48), (160, 160, P::Bgr24)];
    let pictures: Vec<Vec<u8>> =
        sizes.iter().map(|&(width, height, format)| image(format, width, height)).collect();
    let sets: Vec<OptionSet> = (0..4)
        .map(|index| {
            exact(
                UNCOMPRESSED,
                &[("MultiFrameMode", V::U8(1)), ("TileSize", V::U32(if index == 3 { 64 } else { 0 }))],
            )
        })
        .collect();
    let list: Vec<(FrameParams, &[u8], &OptionSet)> = sizes
        .iter()
        .zip(&pictures)
        .zip(&sets)
        .map(|((&(width, height, format), picture), set)| (params(format, width, height), &picture[..], set))
        .collect();
    let file = encode_frames(create, &list, 16).unwrap();
    let decoder = open(Box::new(Cursor::new(file.clone()))).unwrap();
    assert_eq!(*decoder.container(), ContainerInfo { frame_count: 4, animation: None });
    for (index, (&(width, height, format), picture)) in sizes.iter().zip(&pictures).enumerate().rev() {
        for reader in [open, tiled] {
            let (info, pixels) = decode_frame(reader, &file, index as u32, Some(format)).unwrap();
            assert_eq!((info.width, info.height, info.duration_ms), (width, height, None), "frame {index}");
            assert!(pixels == *picture, "frame {index}");
        }
    }
}

#[test]
fn metadata_survives() {
    let icc: Vec<u8> = (0..3000u32).map(|index| (index * 7 % 251) as u8).collect();
    let xmp = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF/></x:xmpmeta>".to_vec();
    let all = Metadata { icc: Some(icc.clone()), exif: Some(exif(1)), xmp: Some(xmp.clone()) };
    for metadata in [
        all.clone(),
        Metadata::default(),
        Metadata { icc: Some(icc), ..Metadata::default() },
        Metadata { exif: Some(exif(1)), ..Metadata::default() },
        Metadata { xmp: Some(xmp), ..Metadata::default() },
    ] {
        for (compression, tile) in
            [(HEVC, 0u32), (UNCOMPRESSED, 0), (UNCOMPRESSED, 64), (JPEG_2000, 0), (JPEG, 0)]
        {
            let frame = FrameParams { metadata: metadata.clone(), ..params(P::Bgra32, 160, 80) };
            let chosen = with(compression, &[("TileSize", V::U32(tile))]);
            let file = encode_frames(create, &[(frame, &image(P::Bgra32, 160, 80), &chosen)], 16).unwrap();
            let mut decoder = open(Box::new(Cursor::new(file.clone()))).unwrap();
            assert_eq!(decoder.metadata(0).unwrap(), metadata, "compression {compression}, tiles {tile}");
            assert!(matches!(decoder.metadata(1), Err(Error::FrameMissing(1))));
        }
    }
    // Each picture of a collection has its own
    let other = Metadata { xmp: Some(b"<x:xmpmeta/>".to_vec()), ..Metadata::default() };
    let picture = image(P::Bgr24, 64, 64);
    let set = with(UNCOMPRESSED, &[("MultiFrameMode", V::U8(1))]);
    let list = [
        (FrameParams { metadata: all.clone(), ..params(P::Bgr24, 64, 64) }, &picture[..], &set),
        (FrameParams { metadata: other.clone(), ..params(P::Bgr24, 64, 64) }, &picture[..], &set),
    ];
    let file = encode_frames(create, &list, 16).unwrap();
    let mut decoder = open(Box::new(Cursor::new(file))).unwrap();
    assert_eq!((decoder.metadata(0).unwrap(), decoder.metadata(1).unwrap()), (all, other));
}

#[test]
fn alpha_is_kept_dropped_or_premultiplied() {
    let source = image(P::Bgra32, WIDTH, HEIGHT);
    let file = encode_image(
        create,
        P::Bgra32,
        WIDTH,
        HEIGHT,
        &exact(UNCOMPRESSED, &[("SaveAlpha", V::Bool(false))]),
    )
    .unwrap();
    let (info, pixels) = decode_frame(open, &file, 0, Some(P::Bgra32)).unwrap();
    assert_eq!(info.format, P::Bgr24);
    assert!(
        pixels
            .chunks(4)
            .zip(source.chunks(4))
            .all(|(decoded, source)| decoded[..3] == source[..3] && decoded[3] == 0xFF)
    );
    // Colors stored multiplied by their alpha come back straight, as close as the multiplication leaves them
    for (format, compression) in [(P::Bgra32, JPEG_2000), (P::Bgra32, HEVC)] {
        let stored =
            with(compression, &[("PremultiplyAlpha", V::Bool(true)), ("ImageQuality", V::F32(0.95))]);
        let file = encode_image(create, format, WIDTH, HEIGHT, &stored).unwrap();
        let plain = encode_image(
            create,
            format,
            WIDTH,
            HEIGHT,
            &with(compression, &[("ImageQuality", V::F32(0.95))]),
        )
        .unwrap();
        assert!(file != plain);
        let (info, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        assert!(info.format.has_alpha());
        let stride = format.row_bytes(WIDTH);
        // Where alpha is low, little is left of the colors: they are compared as they are shown
        let shown = |pixels: &[u8]| -> Vec<u8> {
            let mut shown = pixels.to_vec();
            if format == P::Bgra32 {
                for pixel in shown.chunks_exact_mut(4) {
                    for color in 0..3 {
                        pixel[color] = ((u32::from(pixel[color]) * u32::from(pixel[3]) + 127) / 255) as u8;
                    }
                }
            } else {
                for pixel in shown.chunks_exact_mut(8) {
                    let alpha = u64::from(u16::from_le_bytes([pixel[6], pixel[7]]));
                    for color in 0..3 {
                        let value = u64::from(u16::from_le_bytes([pixel[color * 2], pixel[color * 2 + 1]]));
                        pixel[color * 2..color * 2 + 2]
                            .copy_from_slice(&(((value * alpha + 32767) / 65535) as u16).to_le_bytes());
                    }
                }
            }
            shown
        };
        let close = psnr(
            format,
            &shown(&image(format, WIDTH, HEIGHT)),
            stride,
            &shown(&pixels),
            stride,
            WIDTH,
            HEIGHT,
        );
        let floor = if compression == HEVC { 34.0 } else { 44.0 };
        assert!(close > floor, "{format:?} with compression {compression}: {close:.1} dB");
    }
    // Pictures without compression have no place to say it: they are stored as they come
    let stored = exact(UNCOMPRESSED, &[("PremultiplyAlpha", V::Bool(true))]);
    let file = encode_image(create, P::Bgra32, WIDTH, HEIGHT, &stored).unwrap();
    assert!(decode_frame(open, &file, 0, None).unwrap().1 == source);
}

#[test]
fn every_option_reaches_the_file() {
    let format = P::Bgra32;
    let base = encode_image(create, format, WIDTH, HEIGHT, &with(HEVC, &[])).unwrap();
    let cases: [(&str, V); 11] = [
        ("Compression", V::U8(JPEG)),
        ("Lossless", V::Bool(true)),
        ("ImageQuality", V::F32(0.3)),
        ("PremultiplyAlpha", V::Bool(true)),
        ("SaveAlpha", V::Bool(false)),
        ("ColorPrimaries", V::I32(9)),
        ("TransferCharacteristics", V::I32(16)),
        ("MatrixCoefficients", V::I32(6)),
        ("FullRange", V::Bool(false)),
        ("TileSize", V::U32(64)),
        ("Orientation", V::U8(6)),
    ];
    for (name, value) in cases {
        let file =
            encode_image(create, format, WIDTH, HEIGHT, &with(HEVC, &[(name, value.clone())])).unwrap();
        assert!(file != base, "{name} = {value:?} changes nothing");
        let (info, _) = decode_frame(open, &file, 0, None).unwrap();
        assert_eq!(info.width.max(info.height), WIDTH);
    }
    // What only some of the codecs have
    let base = encode_image(create, P::Rgb48, WIDTH, HEIGHT, &with(JPEG_2000, &[])).unwrap();
    for (name, value) in [
        ("ChromaSubsampling", V::U8(1)),
        ("ChromaSubsampling", V::U8(2)),
        ("BitDepth", V::I32(10)),
        ("EncoderParameters", V::Str("chroma=420".into())),
    ] {
        let file = encode_image(create, P::Rgb48, WIDTH, HEIGHT, &with(JPEG_2000, &[(name, value.clone())]))
            .unwrap();
        assert!(file != base, "{name} = {value:?} changes nothing");
        let close = distance(P::Rgb48, &decode_frame(open, &file, 0, Some(P::Rgb48)).unwrap().1);
        assert!(close > 30.0, "{name} = {value:?}: {close:.1} dB");
    }
    let coarse = with(HEVC, &[("EncoderParameters", V::Str(" quality = 20 ;".into()))]);
    let file = encode_image(create, format, WIDTH, HEIGHT, &coarse).unwrap();
    assert!(file.len() < encode_image(create, format, WIDTH, HEIGHT, &with(HEVC, &[])).unwrap().len());
}

#[test]
fn options_out_of_range_are_refused() {
    let cases = [
        (HEVC, "Compression", V::U8(4)),
        (HEVC, "ImageQuality", V::F32(1.5)),
        (HEVC, "ChromaSubsampling", V::U8(4)),
        (HEVC, "ChromaSubsampling", V::U8(3)),
        (JPEG, "ChromaSubsampling", V::U8(2)),
        (UNCOMPRESSED, "ChromaSubsampling", V::U8(1)),
        (HEVC, "BitDepth", V::I32(10)),
        (JPEG, "BitDepth", V::I32(12)),
        (JPEG_2000, "BitDepth", V::I32(7)),
        (UNCOMPRESSED, "BitDepth", V::I32(17)),
        (JPEG, "Lossless", V::Bool(true)),
        (HEVC, "ColorPrimaries", V::I32(256)),
        (HEVC, "MatrixCoefficients", V::I32(0)),
        (HEVC, "MultiFrameMode", V::U8(2)),
        (HEVC, "Timescale", V::U32(0)),
        (HEVC, "KeyframeInterval", V::I32(-1)),
        (HEVC, "GopStructure", V::U8(2)),
        (HEVC, "TileSize", V::U32(33)),
        (HEVC, "Orientation", V::U8(9)),
        (HEVC, "EncoderParameters", V::Str("no-such-parameter=1".into())),
        (HEVC, "EncoderParameters", V::Str("qua\0lity=1".into())),
    ];
    for (compression, name, value) in cases {
        let chosen = if name == "Compression" {
            options(HEIC, &[(name, value.clone())])
        } else {
            with(compression, &[(name, value.clone())])
        };
        let result = encode_image(create, P::Bgra32, WIDTH, HEIGHT, &chosen);
        let Err(Error::InvalidOption { name: reported, .. }) = result else {
            panic!("{name} = {value:?} is accepted with compression {compression}");
        };
        assert_eq!(reported, name);
    }
}

#[test]
fn the_encoder_keeps_its_order() {
    let pixels = image(P::Bgra32, WIDTH, HEIGHT);
    let stride = P::Bgra32.row_bytes(WIDTH);
    let lossless = exact(UNCOMPRESSED, &[]);
    for tile in [0u32, 64] {
        let chosen = exact(UNCOMPRESSED, &[("TileSize", V::U32(tile))]);
        let sink = MemorySink::new();
        let mut encoder = create(Box::new(sink.clone())).unwrap();
        assert!(matches!(encoder.write_rows(&pixels, stride, 1), Err(Error::WrongState(_))));
        assert!(matches!(encoder.end_frame(), Err(Error::WrongState(_))));
        assert!(matches!(encoder.finish(), Err(Error::WrongState(_))));
        assert!(matches!(
            encoder.begin_frame(&params(P::Bgra32, 0, 5), &chosen),
            Err(Error::InvalidArgument(_))
        ));
        assert!(matches!(
            encoder.begin_frame(&params(P::Cmyk32, 5, 5), &chosen),
            Err(Error::UnsupportedPixelFormat)
        ));
        encoder.begin_frame(&params(P::Bgra32, WIDTH, HEIGHT), &chosen).unwrap();
        assert!(matches!(
            encoder.begin_frame(&params(P::Bgra32, WIDTH, HEIGHT), &chosen),
            Err(Error::WrongState(_))
        ));
        assert!(matches!(encoder.write_rows(&pixels, stride - 1, 2), Err(Error::InvalidArgument(_))));
        assert!(matches!(encoder.write_rows(&pixels[..stride], stride, 2), Err(Error::InvalidArgument(_))));
        // Rows in any number, further apart than they are long
        let mut padded = vec![0xEEu8; (stride + 7) * HEIGHT as usize];
        for (line, source) in padded.chunks_mut(stride + 7).zip(pixels.chunks(stride)) {
            line[..stride].copy_from_slice(source);
        }
        encoder.write_rows(&padded, stride + 7, 71).unwrap();
        assert!(matches!(encoder.end_frame(), Err(Error::WrongState(_))));
        assert!(matches!(encoder.finish(), Err(Error::WrongState(_))));
        assert!(matches!(encoder.write_rows(&pixels, stride, HEIGHT - 70), Err(Error::InvalidArgument(_))));
        encoder.write_rows(&padded[71 * (stride + 7)..padded.len() - 7], stride + 7, HEIGHT - 71).unwrap();
        encoder.end_frame().unwrap();
        encoder.finish().unwrap();
        assert!(matches!(encoder.finish(), Err(Error::WrongState(_))));
        assert!(matches!(
            encoder.begin_frame(&params(P::Bgra32, WIDTH, HEIGHT), &chosen),
            Err(Error::WrongState(_))
        ));
        assert!(decode_frame(open, &sink.bytes(), 0, None).unwrap().1 == pixels, "tiles {tile}");
    }
    // Encoders that are given up
    for rows in [0, 70, HEIGHT] {
        for tile in [0u32, 64] {
            let mut encoder = create(Box::new(MemorySink::new())).unwrap();
            encoder
                .begin_frame(
                    &params(P::Bgra32, WIDTH, HEIGHT),
                    &exact(UNCOMPRESSED, &[("TileSize", V::U32(tile))]),
                )
                .unwrap();
            encoder.write_rows(&pixels, stride, rows).unwrap();
        }
    }
    drop(lossless);
}

#[test]
fn damaged_files_do_no_harm() {
    for garbage in
        [&b""[..], b"\0\0\0\x1Cftypheic", b"\0\0\0\x18ftypheic\0\0\0\0mif1heic", &[0xFF; 400], &[0; 64]]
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
    let hevc = with(HEVC, &[]);
    let still = encode_image(create, P::Bgra32, 97, 61, &hevc).unwrap();
    let grid =
        encode_image(create, P::Bgra32, 160, 80, &with(UNCOMPRESSED, &[("TileSize", V::U32(64))])).unwrap();
    let list =
        [(params(P::Bgra32, 97, 61), &picture[..], &hevc), (params(P::Bgra32, 97, 61), &picture[..], &hevc)];
    let moving = encode_frames(create, &list, 16).unwrap();
    let old = encode_image(create, P::Bgr24, 97, 61, &with(JPEG_2000, &[])).unwrap();
    for file in [still, grid, moving, old] {
        let attempt = |bytes: Vec<u8>, reader: OpenDecoder| -> Option<bool> {
            let mut decoder = reader(Box::new(Cursor::new(bytes))).ok()?;
            let mut decoded = false;
            for index in 0..decoder.container().frame_count.min(3) {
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
                decoded |= decoder.decode(index, &request, &mut out, stride).is_ok();
                let _ = decoder.metadata(index);
            }
            Some(decoded)
        };
        // Files cut short
        for length in [3, 16, 40, 100, 300, file.len() / 2, file.len() - 40] {
            assert_ne!(
                attempt(file[..length].to_vec(), open),
                Some(true),
                "{length} bytes of {}",
                file.len()
            );
        }
        // Files with bytes changed
        for round in 0..120 {
            let mut broken = file.clone();
            for _ in 0..1 + next() % 4 {
                let range = if round % 2 == 0 { broken.len().min(700) } else { broken.len() };
                broken[(next() % range as u64) as usize] = (next() >> 32) as u8;
            }
            let _ = attempt(broken.clone(), if round % 3 == 0 { tiled } else { open });
        }
    }
}

/// A file that cannot be read while its switch is on.
struct Flaky {
    file: Cursor<Vec<u8>>,
    broken: Arc<AtomicBool>,
}

impl Read for Flaky {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.broken.load(Ordering::Relaxed) {
            return Err(io::Error::other("the stream failed"));
        }
        self.file.read(buffer)
    }
}

impl Seek for Flaky {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.file.seek(position)
    }
}

#[test]
fn a_sequence_survives_a_stream_that_fails_when_it_starts_over() {
    let format = P::Bgr24;
    let pictures = frames(format, 4);
    let set = exact(UNCOMPRESSED, &[("FrameDuration", V::U32(40))]);
    let list: Vec<(FrameParams, &[u8], &OptionSet)> =
        pictures.iter().map(|picture| (params(format, WIDTH, HEIGHT), &picture[..], &set)).collect();
    let file = encode_frames(create, &list, 16).unwrap();
    let broken = Arc::new(AtomicBool::new(false));
    let source = Flaky { file: Cursor::new(file.clone()), broken: Arc::clone(&broken) };
    let mut decoder = open(Box::new(source)).unwrap();
    let stride = format.row_bytes(WIDTH);
    let request =
        DecodeRequest { scaled_width: WIDTH, scaled_height: HEIGHT, rect: Rect::full(WIDTH, HEIGHT), format };
    let mut decode = |index: u32| -> Result<Vec<u8>> {
        let mut pixels = vec![0u8; stride * HEIGHT as usize];
        decoder.decode(index, &request, &mut pixels, stride)?;
        Ok(pixels)
    };
    let expected = |index: u32| decode_frame(open, &file, index, Some(format)).unwrap().1;
    assert!(decode(2).unwrap() == expected(2));
    // An earlier picture has the file read again from its start, which fails
    broken.store(true, Ordering::Relaxed);
    assert!(decode(0).is_err());
    assert!(decode(1).is_err());
    // The decoder is where it was: it goes on with the pictures that follow, and starts over when it can
    broken.store(false, Ordering::Relaxed);
    assert!(decode(3).unwrap() == expected(3));
    assert!(decode(0).unwrap() == expected(0));
    assert!(decode(2).unwrap() == expected(2));
}
