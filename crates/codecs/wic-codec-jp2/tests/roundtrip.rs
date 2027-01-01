//! Encodes and decodes through the backend, without COM.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use std::io::Cursor;
use std::sync::atomic::Ordering;

use wic_codec_jp2::{create, open};
use wic_codecs_core::formats::options::JPEG_2000;
use wic_codecs_core::testing::{
    FailingSource, check_partial_decoding, decode_frame, encode_frames, encode_image, image, options, psnr,
};
use wic_codecs_core::{
    Access, DecodeRequest, Error, FrameParams, Metadata, OptionSet, OptionValue as V, PixelFormat as P, Rect,
    Scaling, scale_down,
};

const WIDTH: u32 = 203;
const HEIGHT: u32 = 91;

const ALL: [P; 10] = [
    P::Bgra32,
    P::Bgr24,
    P::Rgba32,
    P::Rgb24,
    P::Gray8,
    P::Rgba64,
    P::Rgb48,
    P::Gray16,
    P::Cmyk32,
    P::Cmyk64,
];

fn distance(format: P, decoded: &[u8]) -> f64 {
    let stride = format.row_bytes(WIDTH);
    psnr(format, &image(format, WIDTH, HEIGHT), stride, decoded, stride, WIDTH, HEIGHT)
}

fn lossless(values: &[(&str, V)]) -> OptionSet {
    let mut all = vec![("Lossless", V::Bool(true))];
    all.extend(values.iter().cloned());
    options(JPEG_2000, &all)
}

fn params(format: P, width: u32, height: u32) -> FrameParams {
    FrameParams { width, height, format, dpi: (96.0, 96.0), metadata: Metadata::default() }
}

/// The format a file made from pixels of a format reports.
fn native(format: P) -> P {
    match format {
        P::Rgba32 => P::Bgra32,
        P::Rgb24 | P::Bgr32 => P::Bgr24,
        other => other,
    }
}

#[test]
fn lossless_round_trip_is_exact() {
    for format in ALL {
        let file = encode_image(create, format, WIDTH, HEIGHT, &lossless(&[])).unwrap();
        assert_eq!(&file[4..8], b"jP  ", "{format:?}");
        let (info, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        assert_eq!((info.width, info.height, info.format), (WIDTH, HEIGHT, native(format)), "{format:?}");
        assert_eq!(
            (info.scaling, info.access, info.duration_ms),
            (Scaling::PowersOfTwo { max_shift: 5 }, Access::Random, None)
        );
        assert!(pixels == image(format, WIDTH, HEIGHT), "{format:?} changed");
    }
    // The fourth byte of this format is not alpha and is not stored
    let file = encode_image(create, P::Bgr32, WIDTH, HEIGHT, &lossless(&[])).unwrap();
    let (info, pixels) = decode_frame(open, &file, 0, None).unwrap();
    assert_eq!(info.format, P::Bgr24);
    let source = image(P::Bgr32, WIDTH, HEIGHT);
    assert!(pixels.chunks(3).zip(source.chunks(4)).all(|(decoded, source)| decoded == &source[..3]));
}

#[test]
fn every_offered_format_decodes() {
    for format in [P::Gray8, P::Bgr24, P::Bgra32, P::Gray16, P::Rgb48, P::Rgba64, P::Cmyk32] {
        let file = encode_image(create, format, WIDTH, HEIGHT, &lossless(&[])).unwrap();
        let (info, _) = decode_frame(open, &file, 0, None).unwrap();
        assert_eq!(info.formats[0], info.format);
        for &other in &info.formats {
            let (_, pixels) = decode_frame(open, &file, 0, Some(other)).unwrap();
            // Colors are kept in every format; alpha that the file has not is opaque, alpha the format has
            // not is dropped, and gray becomes equal channels: compare what both sides have
            let same = match (format.has_alpha(), other.has_alpha()) {
                (true, true) | (false, false) if format.channels() == other.channels() => {
                    distance(other, &pixels)
                }
                _ => f64::INFINITY,
            };
            assert!(same > 45.0, "{format:?} as {other:?}: {same:.1} dB");
            assert_eq!(pixels.len(), other.row_bytes(WIDTH) * HEIGHT as usize);
        }
        assert!(matches!(
            decode_frame(open, &file, 0, Some(P::Rgba128Float)),
            Err(Error::UnsupportedPixelFormat)
        ));
    }
}

#[test]
fn lossy_files_are_close_and_smaller() {
    for format in [P::Bgr24, P::Bgra32, P::Gray8, P::Rgb48, P::Gray16, P::Cmyk32] {
        let exact = encode_image(create, format, WIDTH, HEIGHT, &lossless(&[])).unwrap();
        let mut sizes = Vec::new();
        for quality in [0.3, 0.6, 0.9] {
            let chosen = options(JPEG_2000, &[("ImageQuality", V::F32(quality))]);
            let file = encode_image(create, format, WIDTH, HEIGHT, &chosen).unwrap();
            let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
            let decibels = distance(format, &pixels);
            assert!(
                decibels > 24.0 + 24.0 * f64::from(quality) - 3.0,
                "{format:?} at {quality}: {decibels:.1} dB"
            );
            sizes.push(file.len());
        }
        assert!(
            sizes[0] < sizes[1] && sizes[1] < sizes[2] && sizes[2] < exact.len(),
            "{format:?}: {sizes:?}"
        );
    }
    // The default is lossy, and a quality of 1 keeps all the irreversible wavelet gives
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &OptionSet::new(JPEG_2000)).unwrap();
    let (_, pixels) = decode_frame(open, &file, 0, Some(P::Bgr24)).unwrap();
    assert!(pixels != image(P::Bgr24, WIDTH, HEIGHT) && distance(P::Bgr24, &pixels) > 40.0);
    let best = options(JPEG_2000, &[("ImageQuality", V::F32(1.0))]);
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &best).unwrap();
    let (_, pixels) = decode_frame(open, &file, 0, Some(P::Bgr24)).unwrap();
    assert!(distance(P::Bgr24, &pixels) > 50.0, "{:.1} dB", distance(P::Bgr24, &pixels));
}

#[test]
fn layers_set_the_size_and_the_quality() {
    let format = P::Bgr24;
    let raw = format.row_bytes(WIDTH) * HEIGHT as usize;
    let ratios = options(JPEG_2000, &[("CompressionRatios", V::Str("40, 20,10".into()))]);
    let file = encode_image(create, format, WIDTH, HEIGHT, &ratios).unwrap();
    assert!(file.len() < raw / 8 && file.len() > raw / 16, "{} of {raw}", file.len());
    let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
    assert!(distance(format, &pixels) > 30.0);

    let decibels = |layers: &str| {
        let chosen = options(JPEG_2000, &[("QualityLayers", V::Str(layers.into()))]);
        let file = encode_image(create, format, WIDTH, HEIGHT, &chosen).unwrap();
        let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        (distance(format, &pixels), file.len())
    };
    let (low, high) = (decibels("30"), decibels("30,38,46"));
    assert!((low.0 - 30.0).abs() < 3.0 && (high.0 - 46.0).abs() < 3.0, "{low:?} {high:?}");
    assert!(low.1 < high.1);

    // Reversible coding with a layer that leaves part out is lossy; with a last layer of everything it is not
    let cut = lossless(&[("CompressionRatios", V::Str("20".into()))]);
    let file = encode_image(create, format, WIDTH, HEIGHT, &cut).unwrap();
    assert!(decode_frame(open, &file, 0, Some(format)).unwrap().1 != image(format, WIDTH, HEIGHT));
    let whole = lossless(&[("CompressionRatios", V::Str("20,1".into()))]);
    let file = encode_image(create, format, WIDTH, HEIGHT, &whole).unwrap();
    assert!(decode_frame(open, &file, 0, Some(format)).unwrap().1 == image(format, WIDTH, HEIGHT));

    for (name, value) in [("CompressionRatios", "20;10"), ("QualityLayers", "-3"), ("PrecinctSizes", "64")] {
        let chosen = options(JPEG_2000, &[(name, V::Str(value.into()))]);
        let error = encode_image(create, format, WIDTH, HEIGHT, &chosen).unwrap_err();
        assert!(
            matches!(error, Error::InvalidOption { name: option, .. } if option == name),
            "{name}: {error}"
        );
    }
}

#[test]
fn a_bare_codestream_is_written_and_read() {
    for format in [P::Bgr24, P::Bgra32, P::Gray16] {
        let chosen = lossless(&[("Container", V::U8(1))]);
        let metadata = Metadata { xmp: Some(b"<x/>".to_vec()), ..Metadata::default() };
        let frame = FrameParams { metadata, dpi: (300.0, 300.0), ..params(format, WIDTH, HEIGHT) };
        let file = encode_frames(create, &[(frame, &image(format, WIDTH, HEIGHT), &chosen)], 16).unwrap();
        assert_eq!(file[..4], [0xFF, 0x4F, 0xFF, 0x51]);
        assert_eq!(file[file.len() - 2..], [0xFF, 0xD9]);
        let (info, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        assert_eq!((info.format, info.dpi), (native(format), (96.0, 96.0)));
        assert!(pixels == image(format, WIDTH, HEIGHT));
        // A codestream has no place for metadata
        assert!(open(Box::new(Cursor::new(file))).unwrap().metadata(0).unwrap().is_empty());
    }
}

#[test]
fn metadata_and_resolution_survive() {
    let mut icc = vec![0u8; 200];
    icc[12..20].copy_from_slice(b"mntrRGB ");
    icc[36..40].copy_from_slice(b"acsp");
    let exif = b"II*\0\x08\0\0\0\0\0\0\0\0\0".to_vec();
    let xmp = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"></x:xmpmeta>".repeat(3000);
    let metadata = Metadata { icc: Some(icc), exif: Some(exif), xmp: Some(xmp) };
    for format in [P::Bgra32, P::Gray8, P::Rgb48] {
        for dpi in [(300.0, 300.0), (72.0, 144.0), (96.0, 96.0), (1200.0, 25.4)] {
            let frame = FrameParams { metadata: metadata.clone(), dpi, ..params(format, WIDTH, HEIGHT) };
            let file =
                encode_frames(create, &[(frame, &image(format, WIDTH, HEIGHT), &lossless(&[]))], 7).unwrap();
            let mut decoder = open(Box::new(Cursor::new(file.clone()))).unwrap();
            assert_eq!(decoder.metadata(0).unwrap(), metadata, "{format:?}");
            assert_eq!(decoder.frame_info(0).unwrap().dpi, dpi);
            assert!(matches!(decoder.metadata(1), Err(Error::FrameMissing(1))));
            assert!(decode_frame(open, &file, 0, Some(format)).unwrap().1 == image(format, WIDTH, HEIGHT));
        }
    }
    // Without metadata there is none, and the resolution is the one given
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &lossless(&[])).unwrap();
    let mut decoder = open(Box::new(Cursor::new(file))).unwrap();
    assert!(decoder.metadata(0).unwrap().is_empty());
    assert_eq!(decoder.frame_info(0).unwrap().dpi, (96.0, 96.0));
}

#[test]
fn a_profile_says_that_four_channels_are_inks() {
    let mut icc = vec![0u8; 200];
    icc[12..20].copy_from_slice(b"prtrCMYK");
    icc[36..40].copy_from_slice(b"acsp");
    let metadata = Metadata { icc: Some(icc), ..Metadata::default() };
    let frame = FrameParams { metadata, ..params(P::Cmyk32, WIDTH, HEIGHT) };
    let file =
        encode_frames(create, &[(frame, &image(P::Cmyk32, WIDTH, HEIGHT), &lossless(&[]))], 30).unwrap();
    let (info, pixels) = decode_frame(open, &file, 0, None).unwrap();
    assert_eq!(info.formats, [P::Cmyk32, P::Cmyk64]);
    assert!(pixels == image(P::Cmyk32, WIDTH, HEIGHT));
}

#[test]
fn tiles_and_parts_of_a_frame() {
    for (format, tile) in
        [(P::Bgra32, (64, 48)), (P::Rgb48, (100, 0)), (P::Gray8, (0, 0)), (P::Cmyk32, (0, 16))]
    {
        let chosen = lossless(&[("TileWidth", V::I32(tile.0)), ("TileHeight", V::I32(tile.1))]);
        // Rows arrive in bands that do not line up with the tiles
        let frame = params(format, WIDTH, HEIGHT);
        let file = encode_frames(create, &[(frame, &image(format, WIDTH, HEIGHT), &chosen)], 13).unwrap();
        let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        assert!(pixels == image(format, WIDTH, HEIGHT), "{format:?} in tiles of {tile:?}");
        check_partial_decoding(open, &file, 0, format);
    }
    let lossy = options(JPEG_2000, &[("TileWidth", V::I32(64))]);
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &lossy).unwrap();
    check_partial_decoding(open, &file, 0, P::Bgr24);
    // Tiles that leave a sliver at the edge get the resolution levels the sliver has, and no more on demand
    for tile in [97, 100, 101, 202] {
        let chosen = lossless(&[("TileWidth", V::I32(tile)), ("TileHeight", V::I32(45))]);
        let file = encode_image(create, P::Rgb48, WIDTH, HEIGHT, &chosen).unwrap();
        assert!(
            decode_frame(open, &file, 0, Some(P::Rgb48)).unwrap().1 == image(P::Rgb48, WIDTH, HEIGHT),
            "{tile}"
        );
        let lossy = options(JPEG_2000, &[("TileWidth", V::I32(tile))]);
        let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &lossy).unwrap();
        let (_, pixels) = decode_frame(open, &file, 0, Some(P::Bgr24)).unwrap();
        assert!(distance(P::Bgr24, &pixels) > 38.0, "{tile}: {:.1} dB", distance(P::Bgr24, &pixels));
    }
    let deep = lossless(&[("TileWidth", V::I32(100)), ("NumResolutions", V::I32(6))]);
    let error = encode_image(create, P::Gray8, WIDTH, HEIGHT, &deep).unwrap_err();
    assert!(matches!(error, Error::InvalidOption { name: "NumResolutions", .. }), "{error}");
    let many = lossless(&[("TileWidth", V::I32(1))]);
    let error = encode_image(create, P::Gray8, 300, 300, &many).unwrap_err();
    assert!(matches!(error, Error::InvalidOption { name: "TileWidth", .. }), "{error}");
}

/// Averages squares of `2^shift` pixels of an 8-bit gray image.
fn shrink(pixels: &[u8], width: u32, height: u32, shift: u32) -> Vec<u8> {
    let (small_width, small_height) = (scale_down(width, shift), scale_down(height, shift));
    let mut small = Vec::new();
    for y in 0..small_height {
        for x in 0..small_width {
            let (mut sum, mut count) = (0u32, 0u32);
            for row in (y << shift)..((y + 1) << shift).min(height) {
                for column in (x << shift)..((x + 1) << shift).min(width) {
                    sum += u32::from(pixels[(row * width + column) as usize]);
                    count += 1;
                }
            }
            small.push((sum / count) as u8);
        }
    }
    small
}

#[test]
fn smaller_sizes_come_from_the_resolution_levels() {
    for tile in [0, 64] {
        let chosen = lossless(&[("TileWidth", V::I32(tile))]);
        let file = encode_image(create, P::Gray8, WIDTH, HEIGHT, &chosen).unwrap();
        let mut decoder = open(Box::new(Cursor::new(file))).unwrap();
        let info = decoder.frame_info(0).unwrap();
        assert_eq!(info.scaling, Scaling::PowersOfTwo { max_shift: 5 });
        for shift in 1..=3 {
            let (width, height) = (scale_down(WIDTH, shift), scale_down(HEIGHT, shift));
            let mut pixels = vec![0u8; (width * height) as usize];
            let mut request = DecodeRequest {
                scaled_width: width,
                scaled_height: height,
                rect: Rect::full(width, height),
                format: P::Gray8,
            };
            decoder.decode(0, &request, &mut pixels, width as usize).unwrap();
            let expected = shrink(&image(P::Gray8, WIDTH, HEIGHT), WIDTH, HEIGHT, shift);
            let close = psnr(P::Gray8, &expected, width as usize, &pixels, width as usize, width, height);
            assert!(close > 20.0, "1/{}: {close:.1} dB", 1 << shift);
            // A part of the smaller frame is the same part of it
            request.rect = Rect { x: width / 3, y: height / 4, width: width / 2, height: height / 2 };
            let mut part = vec![0u8; (request.rect.width * request.rect.height) as usize];
            decoder.decode(0, &request, &mut part, request.rect.width as usize).unwrap();
            for (row, line) in part.chunks(request.rect.width as usize).enumerate() {
                let start = (request.rect.y as usize + row) * width as usize + request.rect.x as usize;
                assert_eq!(line, &pixels[start..start + line.len()], "1/{} row {row}", 1 << shift);
            }
        }
        let request = DecodeRequest {
            scaled_width: 100,
            scaled_height: 45,
            rect: Rect::full(100, 45),
            format: P::Gray8,
        };
        assert!(matches!(decoder.decode(0, &request, &mut [0; 4500], 100), Err(Error::InvalidArgument(_))));
    }
    // An image too small to halve offers no other size
    let file = encode_image(create, P::Gray8, 1, 1, &lossless(&[])).unwrap();
    let (info, pixels) = decode_frame(open, &file, 0, None).unwrap();
    assert_eq!((info.scaling, pixels), (Scaling::None, image(P::Gray8, 1, 1)));
}

#[test]
fn other_bit_depths_are_scaled() {
    for (format, depth, least) in
        [(P::Rgb48, 12, 70.0), (P::Gray16, 10, 58.0), (P::Bgra32, 5, 28.0), (P::Rgb48, 8, 46.0)]
    {
        let chosen = lossless(&[("BitDepth", V::I32(depth))]);
        let file = encode_image(create, format, WIDTH, HEIGHT, &chosen).unwrap();
        let (info, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        // The file says how many bits it has, and the decoder offers the formats that hold them first
        let deep = depth > 8;
        assert_eq!(
            info.format.bits_per_pixel() / info.format.channels() == 16,
            deep,
            "{format:?} in {depth} bits"
        );
        let decibels = distance(format, &pixels);
        assert!(decibels > least && decibels.is_finite(), "{format:?} in {depth} bits: {decibels:.1} dB");
    }
    let full = lossless(&[("BitDepth", V::I32(16))]);
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &full).unwrap();
    let (info, pixels) = decode_frame(open, &file, 0, Some(P::Bgr24)).unwrap();
    assert_eq!(info.format, P::Rgb48);
    assert!(pixels == image(P::Bgr24, WIDTH, HEIGHT));
}

#[test]
fn the_options_of_the_library_are_applied() {
    let format = P::Bgr24;
    let plain = encode_image(create, format, WIDTH, HEIGHT, &lossless(&[])).unwrap();
    let cases: Vec<(&str, Vec<(&str, V)>)> = vec![
        ("resolutions", vec![("NumResolutions", V::I32(3))]),
        ("code-blocks", vec![("CodeBlockWidth", V::I32(16)), ("CodeBlockHeight", V::I32(32))]),
        ("precincts", vec![("PrecinctSizes", V::Str("128x128, 64x64".into()))]),
        ("style", vec![("CodeBlockStyle", V::I32(1 | 2 | 4 | 8 | 16 | 32))]),
        ("markers", vec![("Sop", V::Bool(true)), ("Eph", V::Bool(true))]),
        ("lengths", vec![("Plt", V::Bool(true)), ("Tlm", V::Bool(true))]),
        ("tile-parts", vec![("TilePartDivision", V::U8(1)), ("TileWidth", V::I32(64))]),
        ("no transform", vec![("MultiComponentTransform", V::I32(0))]),
        ("guard bits", vec![("GuardBits", V::I32(4))]),
        ("comment", vec![("Comment", V::Str("made by a test".into()))]),
        ("region", vec![("RoiComponent", V::I32(0)), ("RoiShift", V::I32(4))]),
    ];
    for (name, values) in cases {
        let file = encode_image(create, format, WIDTH, HEIGHT, &lossless(&values)).unwrap();
        assert!(file != plain, "{name} changes nothing");
        let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        assert!(pixels == image(format, WIDTH, HEIGHT), "{name}");
    }
    let mut orders = Vec::new();
    for order in 0..=4 {
        let chosen = lossless(&[("ProgressionOrder", V::U8(order)), ("TileWidth", V::I32(128))]);
        let file = encode_image(create, format, WIDTH, HEIGHT, &chosen).unwrap();
        assert!(decode_frame(open, &file, 0, Some(format)).unwrap().1 == image(format, WIDTH, HEIGHT));
        assert!(!orders.contains(&file), "progression order {order} is that of another");
        orders.push(file);
    }
    let commented = encode_image(
        create,
        format,
        WIDTH,
        HEIGHT,
        &lossless(&[("Comment", V::Str("made by a test".into()))]),
    )
    .unwrap();
    assert!(commented.windows(14).any(|window| window == b"made by a test"));

    for (name, value) in [
        ("CodeBlockWidth", V::I32(48)),
        ("CodeBlockHeight", V::I32(2048)),
        ("NumResolutions", V::I32(40)),
        ("ProgressionOrder", V::U8(5)),
        ("BitDepth", V::I32(17)),
        ("Container", V::U8(2)),
        ("ImageQuality", V::F32(1.5)),
        ("GuardBits", V::I32(9)),
    ] {
        let error = encode_image(create, format, WIDTH, HEIGHT, &lossless(&[(name, value)])).unwrap_err();
        assert!(matches!(error, Error::InvalidOption { .. }), "{name}: {error}");
    }
    // What only the library can judge is its error
    let deep = lossless(&[("NumResolutions", V::I32(12))]);
    let error = encode_image(create, format, WIDTH, HEIGHT, &deep).unwrap_err();
    assert!(matches!(error, Error::Library { library: "OpenJPEG", .. }), "{error}");
}

#[test]
fn samples_can_be_spread_over_a_wider_grid() {
    let chosen =
        lossless(&[("SubsamplingX", V::I32(2)), ("SubsamplingY", V::I32(3)), ("TileWidth", V::I32(90))]);
    let file = encode_image(create, P::Bgr24, 60, 40, &chosen).unwrap();
    let (info, pixels) = decode_frame(open, &file, 0, Some(P::Bgr24)).unwrap();
    assert_eq!((info.width, info.height), (119, 118));
    let source = image(P::Bgr24, 60, 40);
    for (y, x) in [(0, 0), (39, 59), (17, 23), (5, 58)] {
        let (decoded, original) = ((y * 3 * 119 + x * 2) * 3, (y * 60 + x) * 3);
        assert_eq!(pixels[decoded..decoded + 3], source[original..original + 3], "({x}, {y})");
    }
}

#[test]
fn a_file_holds_one_frame() {
    let mut sink = wic_codecs_core::testing::MemorySink::new();
    let mut encoder = create(Box::new(sink.clone())).unwrap();
    let chosen = lossless(&[]);
    assert!(matches!(encoder.finish(), Err(Error::WrongState(_))));
    assert!(matches!(encoder.write_rows(&[0; 12], 12, 1), Err(Error::WrongState(_))));
    encoder.begin_frame(&params(P::Bgr24, 4, 3), &chosen).unwrap();
    encoder.write_rows(&image(P::Bgr24, 4, 3)[..24], 12, 2).unwrap();
    assert!(matches!(encoder.write_rows(&[0; 24], 12, 2), Err(Error::InvalidArgument(_))));
    assert!(matches!(encoder.write_rows(&[0; 10], 12, 1), Err(Error::InvalidArgument(_))));
    encoder.write_rows(&image(P::Bgr24, 4, 3)[24..], 12, 1).unwrap();
    encoder.end_frame().unwrap();
    assert!(matches!(encoder.begin_frame(&params(P::Bgr24, 4, 3), &chosen), Err(Error::Unsupported(_))));
    encoder.finish().unwrap();
    let (info, pixels) = decode_frame(open, &sink.bytes(), 0, Some(P::Bgr24)).unwrap();
    assert_eq!((info.width, info.height, info.scaling), (4, 3, Scaling::PowersOfTwo { max_shift: 1 }));
    assert!(pixels == image(P::Bgr24, 4, 3));
    assert!(matches!(decode_frame(open, &sink.bytes(), 1, None), Err(Error::FrameMissing(1))));

    sink = wic_codecs_core::testing::MemorySink::new();
    let mut encoder = create(Box::new(sink)).unwrap();
    encoder.begin_frame(&params(P::Bgr24, 4, 3), &chosen).unwrap();
    encoder.write_rows(&[0; 12], 12, 1).unwrap();
    assert!(matches!(encoder.end_frame(), Err(Error::WrongState(_))));
    let mut encoder = create(Box::new(wic_codecs_core::testing::MemorySink::new())).unwrap();
    assert!(matches!(
        encoder.begin_frame(&params(P::Rgba128Float, 4, 3), &chosen),
        Err(Error::UnsupportedPixelFormat)
    ));
}

#[test]
fn broken_files_are_errors_not_crashes() {
    for junk in [
        &b""[..],
        b"\xFF\x4F",
        b"RIFF....WEBP",
        b"\0\0\0\x0CjP  \r\n\x87\n",
        b"\xFF\x4F\xFF\x51 not a codestream",
    ] {
        assert!(matches!(open(Box::new(Cursor::new(junk.to_vec()))), Err(Error::BadImage(_))), "{junk:?}");
    }
    let metadata = Metadata { xmp: Some(b"<x/>".repeat(100)), ..Metadata::default() };
    let frame = FrameParams { metadata, ..params(P::Bgra32, WIDTH, HEIGHT) };
    let tiled = lossless(&[("TileWidth", V::I32(64))]);
    for file in [
        encode_image(create, P::Bgr24, WIDTH, HEIGHT, &OptionSet::new(JPEG_2000)).unwrap(),
        encode_image(create, P::Rgb48, WIDTH, HEIGHT, &lossless(&[("Container", V::U8(1))])).unwrap(),
        encode_frames(create, &[(frame, &image(P::Bgra32, WIDTH, HEIGHT), &tiled)], 16).unwrap(),
    ] {
        for length in [1, 3, 20, 60, 200, file.len() / 2, file.len() - 2] {
            match decode_frame(open, &file[..length], 0, None) {
                // A file that is cut short gives the part of the image it holds
                Ok((info, _)) => assert_eq!((info.width, info.height), (WIDTH, HEIGHT)),
                Err(error) => assert!(matches!(error, Error::BadImage(_)), "{length}: {error}"),
            }
        }
        // Damage inside the file is an error or a damaged picture
        for position in [file.len() / 3, file.len() / 2, file.len() - 40] {
            let mut damaged = file.clone();
            for byte in &mut damaged[position..position + 24] {
                *byte = !*byte;
            }
            if let Err(error) = decode_frame(open, &damaged, 0, None) {
                assert!(matches!(error, Error::BadImage(_)), "{position}: {error}");
            }
        }
    }
}

#[test]
fn a_stream_that_fails_while_decoding_is_an_error() {
    let (width, height, format) = (512u32, 512u32, P::Bgr24);
    // Noise, which does not compress: the file is larger than what the library reads at a time, so that
    // the header is read and the rest of the file is not
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let picture: Vec<u8> = (0..format.row_bytes(width) * height as usize)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect();
    let frame = (params(format, width, height), &picture[..], &lossless(&[]));
    let file = encode_frames(create, &[frame], 64).unwrap();
    assert!(file.len() > 600_000, "{} bytes", file.len());
    let (source, failing) = FailingSource::new(file.clone(), file.len() as u64 / 2);
    let mut decoder = open(Box::new(source)).unwrap();
    let stride = format.row_bytes(width);
    let request =
        DecodeRequest { scaled_width: width, scaled_height: height, rect: Rect::full(width, height), format };
    let mut pixels = vec![0u8; stride * height as usize];
    failing.store(true, Ordering::Relaxed);
    // The library takes a read that fails for the end of the file, and decodes what it has
    let result = decoder.decode(0, &request, &mut pixels, stride);
    assert!(matches!(result, Err(Error::StreamRead(_))), "{result:?}");
    // The failure is of that call only
    failing.store(false, Ordering::Relaxed);
    decoder.decode(0, &request, &mut pixels, stride).unwrap();
    assert!(pixels == picture);
}
