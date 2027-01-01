//! Encodes and decodes through the backend, without COM.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use std::io::Cursor;
use std::sync::atomic::Ordering;

use wic_codec_jxr::{create, open};
use wic_codecs_core::formats::options::JPEG_XR;
use wic_codecs_core::formats::{self, FormatId};
use wic_codecs_core::testing::{
    FailingSource, MemorySink, check_partial_decoding, decode_frame, encode_frames, encode_image, image,
    options, pack, psnr, unpack,
};
use wic_codecs_core::tiff::{Directory, EXIF_DIRECTORY, Entry, GPS_DIRECTORY, Value};
use wic_codecs_core::{
    Access, Alpha, ColorModel, DecodeRequest, Error, FrameParams, Metadata, OptionSet, OptionValue as V,
    PixelFormat as P, Rect, Sample, Scaling, scale_down,
};

const WIDTH: u32 = 203;
const HEIGHT: u32 = 91;

/// One format of every kind of sample and of color.
const KINDS: [P; 12] = [
    P::Bgr24,
    P::Bgra32,
    P::Gray8,
    P::BlackWhite,
    P::Bgr565,
    P::Bgr101010,
    P::Rgba64,
    P::Rgb48Half,
    P::Rgba128Float,
    P::Rgb96Fixed,
    P::Rgbe32,
    P::CmykAlpha40,
];

fn all() -> &'static [P] {
    formats::all().iter().find(|format| format.id == FormatId::JpegXr).unwrap().encoder_formats
}

fn distance(format: P, decoded: &[u8]) -> f64 {
    let stride = format.row_bytes(WIDTH);
    psnr(format, &image(format, WIDTH, HEIGHT), stride, decoded, stride, WIDTH, HEIGHT)
}

fn lossless(values: &[(&str, V)]) -> OptionSet {
    let mut all = vec![("Lossless", V::Bool(true))];
    all.extend(values.iter().cloned());
    options(JPEG_XR, &all)
}

/// Options that set the parameters of the codec one by one.
fn chosen(values: &[(&str, V)]) -> OptionSet {
    let mut all = vec![("UseCodecOptions", V::Bool(true)), ("Quality", V::U8(30))];
    all.extend(values.iter().cloned());
    options(JPEG_XR, &all)
}

fn params(format: P, width: u32, height: u32) -> FrameParams {
    FrameParams { width, height, format, dpi: (96.0, 96.0), metadata: Metadata::default() }
}

/// Whether the samples of a format are stored whole: 32-bit ones lose their lowest bits.
fn exact(format: P) -> bool {
    !matches!(format.sample(), Sample::F32 | Sample::Fixed32)
}

#[test]
fn lossless_round_trip_in_every_format() {
    assert_eq!(all().len(), 38);
    for &format in all() {
        let file = encode_image(create, format, WIDTH, HEIGHT, &lossless(&[])).unwrap();
        assert_eq!(&file[..4], b"II\xBC\x01", "{format:?}");
        let (info, pixels) = decode_frame(open, &file, 0, None).unwrap();
        assert_eq!((info.width, info.height, info.format), (WIDTH, HEIGHT, format));
        assert_eq!(info.formats, [format]);
        let scaling = match format {
            P::Cmyk32 | P::Cmyk64 | P::CmykAlpha40 | P::CmykAlpha80 | P::Rgbe32 | P::BlackWhite => {
                Scaling::None
            }
            _ => Scaling::PowersOfTwo { max_shift: 4 },
        };
        assert_eq!(
            (info.scaling, info.access, info.duration_ms, info.dpi),
            (scaling, Access::Whole, None, (96.0, 96.0)),
            "{format:?}"
        );
        let close = distance(format, &pixels);
        if format.alpha() == Alpha::Ignored {
            // The channel nobody reads is not stored, and comes back as one
            assert!(close == f64::INFINITY || (!exact(format) && close > 85.0), "{format:?}: {close:.1} dB");
            let values = unpack(format, &pixels, format.row_bytes(WIDTH), WIDTH, HEIGHT);
            assert!(values.chunks(4).all(|pixel| pixel[3] == 1.0), "{format:?}");
        } else if exact(format) {
            assert!(pixels == image(format, WIDTH, HEIGHT), "{format:?} changed");
        } else {
            assert!(close > 85.0, "{format:?}: {close:.1} dB");
        }
        // Only the format of the file is decoded
        let other = if format == P::Bgr24 { P::Rgb24 } else { P::Bgr24 };
        assert!(matches!(decode_frame(open, &file, 0, Some(other)), Err(Error::UnsupportedPixelFormat)));
    }
    // The highest quality is lossless too
    let best = options(JPEG_XR, &[("ImageQuality", V::F32(1.0))]);
    let file = encode_image(create, P::Bgra32, WIDTH, HEIGHT, &best).unwrap();
    assert!(decode_frame(open, &file, 0, None).unwrap().1 == image(P::Bgra32, WIDTH, HEIGHT));
}

#[test]
fn formats_the_library_lacks_are_refused() {
    for format in [P::Prgba64Half, P::Rgba1010102, P::Bgr48] {
        let result = encode_image(create, format, 8, 8, &lossless(&[]));
        assert!(matches!(result, Err(Error::UnsupportedPixelFormat)), "{format:?}");
    }
}

#[test]
fn quality_trades_size_for_fidelity() {
    for format in KINDS {
        let mut last = (0usize, 0.0f64);
        for quality in [0.2f32, 0.45, 0.7, 0.9, 0.98] {
            let lossy = options(JPEG_XR, &[("ImageQuality", V::F32(quality))]);
            let file = encode_image(create, format, WIDTH, HEIGHT, &lossy).unwrap();
            let (_, pixels) = decode_frame(open, &file, 0, None).unwrap();
            let close = distance(format, &pixels);
            assert!(file.len() > last.0, "{format:?} at {quality}: {} bytes after {}", file.len(), last.0);
            if format != P::BlackWhite {
                assert!(close >= last.1, "{format:?} at {quality}: {close:.1} dB after {:.1}", last.1);
            }
            last = (file.len(), close);
        }
        let whole = encode_image(create, format, WIDTH, HEIGHT, &lossless(&[])).unwrap();
        assert!(last.0 < whole.len(), "{format:?}: {} bytes, lossless {}", last.0, whole.len());
        if format != P::BlackWhite {
            // Channels of 5 and 6 bits are quantized as if they had 8
            let floor = if format == P::Bgr565 { 30.0 } else { 38.0 };
            assert!(last.1 > floor, "{format:?}: {:.1} dB at the top", last.1);
        }
    }
    let lossy = options(JPEG_XR, &[]);
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &lossy).unwrap();
    let close = distance(P::Bgr24, &decode_frame(open, &file, 0, None).unwrap().1);
    assert!((38.0..60.0).contains(&close), "the default quality gives {close:.1} dB");
}

#[test]
fn every_option_reaches_the_codestream() {
    let format = P::Bgra32;
    let base = encode_image(create, format, WIDTH, HEIGHT, &chosen(&[])).unwrap();
    let base_close = distance(format, &decode_frame(open, &base, 0, None).unwrap().1);
    assert!(base_close > 30.0, "{base_close:.1} dB");
    let cases: [(&str, V, f64); 23] = [
        ("Quality", V::U8(60), 24.0),
        ("Overlap", V::U8(0), 28.0),
        ("Overlap", V::U8(2), 28.0),
        ("Subsampling", V::U8(1), 24.0),
        ("Subsampling", V::U8(2), 24.0),
        ("Subsampling", V::U8(0), 8.0),
        ("HorizontalTileSlices", V::I32(2), 28.0),
        ("VerticalTileSlices", V::I32(3), 28.0),
        ("TileColumnWidths", V::Str("2, 5,3".into()), 28.0),
        ("TileRowHeights", V::Str("1,1,2".into()), 28.0),
        ("FrequencyOrder", V::Bool(false), 30.0),
        ("InterleavedAlpha", V::Bool(true), 28.0),
        ("AlphaQuality", V::U8(40), 24.0),
        ("BandsPresent", V::U8(1), 26.0),
        ("BandsPresent", V::U8(2), 18.0),
        ("BandsPresent", V::U8(3), 12.0),
        ("TrimFlexBits", V::U8(4), 26.0),
        ("QualityLowPass", V::U8(60), 24.0),
        ("QualityHighPass", V::U8(60), 24.0),
        ("QualityU", V::U8(70), 22.0),
        ("QualityV", V::U8(70), 22.0),
        ("QualityULowPass", V::U8(70), 22.0),
        ("QualityVHighPass", V::U8(70), 22.0),
    ];
    for (name, value, floor) in cases {
        let file = encode_image(create, format, WIDTH, HEIGHT, &chosen(&[(name, value.clone())])).unwrap();
        assert!(file != base, "{name} = {value:?} changes nothing");
        let (info, pixels) = decode_frame(open, &file, 0, None).unwrap();
        assert_eq!(info.format, format);
        let close = distance(format, &pixels);
        assert!(close > floor, "{name} = {value:?}: {close:.1} dB");
        check_partial_decoding(open, &file, 0, format);
    }
    // Tiles that do not share their edges, with the chroma at a lower resolution
    let tiled = [("HorizontalTileSlices", V::I32(1)), ("VerticalTileSlices", V::I32(2))];
    let soft = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &chosen(&tiled)).unwrap();
    let mut hard = tiled.to_vec();
    hard.extend([("HardTileBoundaries", V::Bool(true)), ("Subsampling", V::U8(1)), ("Overlap", V::U8(2))]);
    let hard = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &chosen(&hard)).unwrap();
    assert!(hard != soft);
    assert!(distance(P::Bgr24, &decode_frame(open, &hard, 0, None).unwrap().1) > 24.0);
    check_partial_decoding(open, &hard, 0, P::Bgr24);
    // Bands of all tiles before the next band
    let progressive = encode_image(
        create,
        P::Bgr24,
        WIDTH,
        HEIGHT,
        &chosen(&[tiled[0].clone(), tiled[1].clone(), ("ProgressiveMode", V::Bool(true))]),
    )
    .unwrap();
    assert!(progressive != soft && progressive.len() == soft.len());
    let (first, second) =
        (decode_frame(open, &soft, 0, None).unwrap(), decode_frame(open, &progressive, 0, None).unwrap());
    assert!(first.1 == second.1);
    // Without the option that turns them on, the parameters of the codec are not read
    let ignored = options(JPEG_XR, &[("Quality", V::U8(200)), ("Overlap", V::U8(2))]);
    let plain = encode_image(create, format, WIDTH, HEIGHT, &options(JPEG_XR, &[])).unwrap();
    assert!(encode_image(create, format, WIDTH, HEIGHT, &ignored).unwrap() == plain);
}

#[test]
fn samples_of_32_bits_keep_the_bits_asked_for() {
    let close = |format: P, values: &[(&str, V)]| {
        let file = encode_image(create, format, WIDTH, HEIGHT, &lossless(values)).unwrap();
        (distance(format, &decode_frame(open, &file, 0, None).unwrap().1), file.len())
    };
    let coarse = close(P::Rgb96Float, &[("FloatMantissaBits", V::U8(6))]);
    let usual = close(P::Rgb96Float, &[]);
    let fine = close(P::Rgb96Float, &[("FloatMantissaBits", V::U8(18))]);
    assert!(coarse.0 < usual.0 && usual.0 < fine.0, "{coarse:?} {usual:?} {fine:?}");
    assert!(coarse.1 < usual.1 && usual.1 < fine.1, "{coarse:?} {usual:?} {fine:?}");
    assert!(coarse.0 > 45.0 && fine.0 > 110.0, "{coarse:?} {fine:?}");
    let biased = close(P::Rgb96Float, &[("FloatExponentBias", V::I32(12))]);
    assert!(biased.0 > 85.0 && biased.1 != usual.1, "{biased:?} {usual:?}");
    let usual = close(P::Rgb96Fixed, &[]);
    let fine = close(P::Rgb96Fixed, &[("FixedPointShift", V::U8(6))]);
    assert!(usual.0 < fine.0 && usual.1 < fine.1, "{usual:?} {fine:?}");
    let usual = close(P::Rgb48Fixed, &[]);
    let coarse = close(P::Rgb48Fixed, &[("FixedPointShift", V::U8(4))]);
    assert!(usual.0 == f64::INFINITY && (50.0..90.0).contains(&coarse.0), "{usual:?} {coarse:?}");
    assert!(coarse.1 < usual.1);
    let unscaled = [("ImageQuality", V::F32(0.8)), ("UnscaledArithmetic", V::Bool(true))];
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &options(JPEG_XR, &unscaled)).unwrap();
    let scaled = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &options(JPEG_XR, &unscaled[..1])).unwrap();
    assert!(file != scaled);
    assert!(distance(P::Bgr24, &decode_frame(open, &file, 0, None).unwrap().1) > 34.0);
}

#[test]
fn options_out_of_range_are_refused() {
    let cases = [
        ("ImageQuality", V::F32(1.5)),
        ("Quality", V::U8(0)),
        ("AlphaQuality", V::U8(0)),
        ("Overlap", V::U8(3)),
        ("Subsampling", V::U8(4)),
        ("HorizontalTileSlices", V::I32(4096)),
        ("VerticalTileSlices", V::I32(-1)),
        ("BandsPresent", V::U8(4)),
        ("TrimFlexBits", V::U8(16)),
        ("TileColumnWidths", V::Str("4;4".into())),
        ("TileRowHeights", V::Str("0".into())),
    ];
    for (name, value) in cases {
        let result = encode_image(create, P::Bgra32, WIDTH, HEIGHT, &chosen(&[(name, value.clone())]));
        let Err(Error::InvalidOption { name: reported, .. }) = result else {
            panic!("{name} = {value:?} is accepted");
        };
        assert_eq!(reported, name);
    }
    for (format, name, value) in [
        (P::Rgb96Float, "FloatMantissaBits", V::U8(0)),
        (P::Rgb96Float, "FloatMantissaBits", V::U8(24)),
        (P::Rgb96Float, "FloatExponentBias", V::I32(128)),
        (P::Rgb48, "FixedPointShift", V::U8(16)),
        (P::Rgb96Fixed, "FixedPointShift", V::U8(32)),
    ] {
        let result = encode_image(create, format, WIDTH, HEIGHT, &lossless(&[(name, value.clone())]));
        assert!(matches!(result, Err(Error::InvalidOption { .. })), "{name} = {value:?} is accepted");
    }
}

/// Makes an image smaller the plain way: every pixel is the mean of the pixels it stands for.
fn shrink(format: P, pixels: &[u8], width: u32, height: u32, shift: u32) -> Vec<u8> {
    let channels = format.channels() as usize;
    let values = unpack(format, pixels, format.row_bytes(width), width, height);
    let (small_width, small_height) = (scale_down(width, shift), scale_down(height, shift));
    let mut small = Vec::new();
    for y in 0..small_height {
        for x in 0..small_width {
            for channel in 0..channels {
                let (mut sum, mut count) = (0.0, 0.0);
                for row in (y << shift)..((y + 1) << shift).min(height) {
                    for column in (x << shift)..((x + 1) << shift).min(width) {
                        sum += values[(row * width + column) as usize * channels + channel];
                        count += 1.0;
                    }
                }
                small.push(sum / count);
            }
        }
    }
    pack(format, &small, small_width, small_height)
}

#[test]
fn smaller_sizes_are_decoded_as_such() {
    let scaled = all().iter().filter(|format| !matches!(format.color(), ColorModel::Cmyk | ColorModel::Rgbe));
    for &format in scaled.filter(|format| format.sample() != Sample::Bit) {
        for slices in [0, 2] {
            let tiles = [("HorizontalTileSlices", V::I32(slices)), ("VerticalTileSlices", V::I32(slices))];
            let file = encode_image(create, format, WIDTH, HEIGHT, &lossless(&tiles)).unwrap();
            let mut decoder = open(Box::new(Cursor::new(file))).unwrap();
            assert_eq!(decoder.frame_info(0).unwrap().scaling, Scaling::PowersOfTwo { max_shift: 4 });
            for shift in 1..=4 {
                let (width, height) = (scale_down(WIDTH, shift), scale_down(HEIGHT, shift));
                let stride = format.row_bytes(width);
                let mut pixels = vec![0u8; stride * height as usize];
                let mut request = DecodeRequest {
                    scaled_width: width,
                    scaled_height: height,
                    rect: Rect::full(width, height),
                    format,
                };
                decoder.decode(0, &request, &mut pixels, stride).unwrap();
                let expected = shrink(format, &image(format, WIDTH, HEIGHT), WIDTH, HEIGHT, shift);
                let close = psnr(format, &expected, stride, &pixels, stride, width, height);
                assert!(close > 17.0, "{format:?} at 1/{}: {close:.1} dB", 1 << shift);
                // A part of the smaller frame is the same part of it
                request.rect = Rect { x: width / 3, y: height / 4, width: width / 2, height: height / 2 };
                let part_stride = format.row_bytes(request.rect.width);
                let mut part = vec![0u8; part_stride * request.rect.height as usize];
                decoder.decode(0, &request, &mut part, part_stride).unwrap();
                for (row, line) in part.chunks(part_stride).enumerate() {
                    let start = (request.rect.y as usize + row) * stride + format.row_bytes(request.rect.x);
                    assert!(
                        line == &pixels[start..start + line.len()],
                        "{format:?} at 1/{}, row {row} of a part",
                        1 << shift
                    );
                }
            }
            let request =
                DecodeRequest { scaled_width: 100, scaled_height: 45, rect: Rect::full(100, 45), format };
            let mut out = vec![0u8; format.row_bytes(100) * 45];
            let result = decoder.decode(0, &request, &mut out, format.row_bytes(100));
            assert!(matches!(result, Err(Error::InvalidArgument(_))));
        }
    }
    // A side is not halved below one pixel
    for (width, height, scaling) in [
        (1, 40, Scaling::None),
        (3, 40, Scaling::PowersOfTwo { max_shift: 1 }),
        (40, 9, Scaling::PowersOfTwo { max_shift: 3 }),
    ] {
        let file = encode_image(create, P::Bgr24, width, height, &lossless(&[])).unwrap();
        let mut decoder = open(Box::new(Cursor::new(file))).unwrap();
        assert_eq!(decoder.frame_info(0).unwrap().scaling, scaling, "{width}x{height}");
    }
}

#[test]
fn parts_of_a_frame_are_the_parts_of_the_whole() {
    for &format in all() {
        let file = encode_image(create, format, WIDTH, HEIGHT, &lossless(&[])).unwrap();
        check_partial_decoding(open, &file, 0, format);
    }
    for format in KINDS {
        let lossy = options(JPEG_XR, &[("ImageQuality", V::F32(0.4))]);
        let file = encode_image(create, format, WIDTH, HEIGHT, &lossy).unwrap();
        check_partial_decoding(open, &file, 0, format);
    }
    // Requests that do not fit
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &lossless(&[])).unwrap();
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
    assert_eq!((decoder.container().frame_count, decoder.container().animation.is_none()), (1, true));
}

#[test]
fn sizes_around_a_macroblock() {
    for format in [P::Bgr24, P::Bgra32, P::Gray16, P::BlackWhite, P::Cmyk32, P::Rgb96Float] {
        for (width, height) in [(1, 1), (1, 17), (17, 1), (15, 16), (16, 16), (33, 31), (31, 49), (257, 2)] {
            let file = encode_image(create, format, width, height, &lossless(&[])).unwrap();
            let (info, pixels) = decode_frame(open, &file, 0, None).unwrap();
            assert_eq!((info.width, info.height), (width, height));
            let stride = format.row_bytes(width);
            let source = image(format, width, height);
            let close = psnr(format, &source, stride, &pixels, stride, width, height);
            assert!(pixels == source || (!exact(format) && close > 85.0), "{format:?} {width}x{height}");
            for quality in [0.1f32, 0.5, 0.9] {
                let lossy = options(JPEG_XR, &[("ImageQuality", V::F32(quality))]);
                let file = encode_image(create, format, width, height, &lossy).unwrap();
                let (info, _) = decode_frame(open, &file, 0, None).unwrap();
                assert_eq!((info.width, info.height), (width, height));
            }
            for subsampling in 0..=3 {
                let small = chosen(&[("Subsampling", V::U8(subsampling)), ("Overlap", V::U8(2))]);
                let file = encode_image(create, format, width, height, &small).unwrap();
                decode_frame(open, &file, 0, None).unwrap();
            }
        }
    }
}

fn ascii(tag: u16, text: &str) -> Entry {
    let mut data = text.as_bytes().to_vec();
    data.push(0);
    Entry { tag, kind: 2, count: data.len() as u32, value: Value::Data(data) }
}

fn exif_block() -> (Vec<u8>, Directory, Directory) {
    let mut interoperability = Directory::default();
    interoperability.set(ascii(1, "R98"));
    let mut exif = Directory::default();
    exif.set(Entry { tag: 0x829A, kind: 5, count: 1, value: Value::Data(vec![1, 0, 0, 0, 250, 0, 0, 0]) });
    exif.set(ascii(0x9003, "2026:12:31 10:00:00"));
    exif.set(Entry { tag: 0x8827, kind: 3, count: 1, value: Value::Data(vec![100, 0]) });
    exif.set(ascii(0xA434, "A lens with a long name"));
    let mut gps = Directory::default();
    gps.set(ascii(1, "N"));
    let degrees = [52u32, 1, 30, 1, 1234, 100].iter().flat_map(|part| part.to_le_bytes()).collect();
    gps.set(Entry { tag: 2, kind: 5, count: 3, value: Value::Data(degrees) });
    let mut first = Directory::default();
    first.set(ascii(0x010F, "Camera maker"));
    first.set_directory(GPS_DIRECTORY, gps.clone());
    let mut with_interoperability = exif.clone();
    with_interoperability.set_directory(0xA005, interoperability);
    first.set_directory(EXIF_DIRECTORY, with_interoperability);
    (first.to_tiff(), exif, gps)
}

#[test]
fn metadata_and_resolution_survive() {
    let icc: Vec<u8> = (0..3000u32).map(|index| (index * 7 % 251) as u8).collect();
    let xmp = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF/></x:xmpmeta>".to_vec();
    let (exif, exif_directory, gps_directory) = exif_block();
    let metadata = Metadata { icc: Some(icc.clone()), exif: Some(exif), xmp: Some(xmp.clone()) };
    for format in [P::Bgr24, P::Bgra32, P::Cmyk32, P::Gray16] {
        for (interleaved, quality) in [(false, 0.8f32), (true, 1.0)] {
            let chosen = options(
                JPEG_XR,
                &[("InterleavedAlpha", V::Bool(interleaved)), ("ImageQuality", V::F32(quality))],
            );
            let frame = FrameParams {
                width: WIDTH,
                height: HEIGHT,
                format,
                dpi: (300.0, 72.5),
                metadata: metadata.clone(),
            };
            let file = encode_frames(create, &[(frame, &image(format, WIDTH, HEIGHT), &chosen)], 16).unwrap();
            let mut decoder = open(Box::new(Cursor::new(file.clone()))).unwrap();
            assert_eq!(decoder.frame_info(0).unwrap().dpi, (300.0, 72.5));
            let read = decoder.metadata(0).unwrap();
            assert_eq!(read.icc.as_deref(), Some(&icc[..]), "{format:?}");
            assert_eq!(read.xmp.as_deref(), Some(&xmp[..]), "{format:?}");
            // The directories come back in a structure of their own, with the texts of the first; the
            // directory inside the EXIF directory is lost on the way in
            let first = Directory::from_tiff(&read.exif.unwrap()).unwrap();
            assert_eq!(first.entries.len(), 3);
            assert_eq!(first.entry(0x010F), Some(&ascii(0x010F, "Camera maker")), "{format:?}");
            assert_eq!(first.directory(EXIF_DIRECTORY), Some(&exif_directory), "{format:?}");
            assert_eq!(first.directory(GPS_DIRECTORY), Some(&gps_directory), "{format:?}");
            // The pixels are where they were
            let (_, pixels) = decode_frame(open, &file, 0, None).unwrap();
            assert!(distance(format, &pixels) > 34.0);
            // Reading the metadata again, after the pixels, gives the same
            assert_eq!(decoder.metadata(0).unwrap().icc.as_deref(), Some(&icc[..]));
        }
    }
    // Each block on its own, and none
    for metadata in [
        Metadata::default(),
        Metadata { icc: Some(icc.clone()), ..Metadata::default() },
        Metadata { xmp: Some(xmp.clone()), ..Metadata::default() },
        Metadata { exif: Some(exif_block().0), ..Metadata::default() },
        Metadata { exif: Some(b"not a TIFF structure".to_vec()), ..Metadata::default() },
    ] {
        let frame = FrameParams { metadata: metadata.clone(), ..params(P::Bgra32, 40, 30) };
        let file = encode_frames(create, &[(frame, &image(P::Bgra32, 40, 30), &lossless(&[]))], 16).unwrap();
        let read = open(Box::new(Cursor::new(file))).unwrap().metadata(0).unwrap();
        assert_eq!(read.icc, metadata.icc);
        assert_eq!(read.xmp, metadata.xmp);
        assert_eq!(read.exif.is_some(), metadata.exif.is_some_and(|exif| exif.starts_with(b"II")));
    }
}

#[test]
fn rows_arrive_in_any_number() {
    for format in [P::Bgra32, P::Rgb48, P::BlackWhite] {
        let pixels = image(format, WIDTH, HEIGHT);
        let lossy = options(JPEG_XR, &[("ImageQuality", V::F32(0.7))]);
        let files: Vec<Vec<u8>> = [1, 7, 16, 37, 500]
            .iter()
            .map(|&band| {
                encode_frames(create, &[(params(format, WIDTH, HEIGHT), &pixels, &lossy)], band).unwrap()
            })
            .collect();
        assert!(files.iter().all(|file| file == &files[0]), "{format:?}");
    }
    // Rows that are further apart than they are long
    let format = P::Bgr24;
    let (row, stride) = (format.row_bytes(WIDTH), format.row_bytes(WIDTH) + 13);
    let pixels = image(format, WIDTH, HEIGHT);
    let mut padded = vec![0xEEu8; stride * HEIGHT as usize];
    for (line, source) in padded.chunks_mut(stride).zip(pixels.chunks(row)) {
        line[..row].copy_from_slice(source);
    }
    let sink = MemorySink::new();
    let mut encoder = create(Box::new(sink.clone())).unwrap();
    encoder.begin_frame(&params(format, WIDTH, HEIGHT), &lossless(&[])).unwrap();
    encoder.write_rows(&padded[..stride * 50], stride, 50).unwrap();
    encoder.write_rows(&padded[stride * 50..padded.len() - 13], stride, HEIGHT - 50).unwrap();
    encoder.end_frame().unwrap();
    encoder.finish().unwrap();
    assert!(decode_frame(open, &sink.bytes(), 0, None).unwrap().1 == pixels);
}

#[test]
fn a_file_that_does_not_start_the_sink() {
    let sink = MemorySink::new();
    {
        use std::io::Write;
        sink.clone().write_all(b"before the file").unwrap();
    }
    let mut encoder = create(Box::new(sink.clone())).unwrap();
    let pixels = image(P::Bgra32, WIDTH, HEIGHT);
    encoder.begin_frame(&params(P::Bgra32, WIDTH, HEIGHT), &lossless(&[])).unwrap();
    encoder.write_rows(&pixels, P::Bgra32.row_bytes(WIDTH), HEIGHT).unwrap();
    encoder.end_frame().unwrap();
    encoder.finish().unwrap();
    let bytes = sink.bytes();
    assert_eq!(&bytes[..15], b"before the file");
    assert!(decode_frame(open, &bytes[15..], 0, None).unwrap().1 == pixels);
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
        encoder.begin_frame(&params(P::Bgra32, 1 << 29, 5), &lossless(&[])),
        Err(Error::TooLarge(_))
    ));
    encoder.begin_frame(&params(P::Bgra32, WIDTH, HEIGHT), &lossless(&[])).unwrap();
    assert!(matches!(
        encoder.begin_frame(&params(P::Bgra32, 4, 4), &lossless(&[])),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(encoder.write_rows(&pixels, stride - 1, 2), Err(Error::InvalidArgument(_))));
    assert!(matches!(encoder.write_rows(&pixels[..stride], stride, 2), Err(Error::InvalidArgument(_))));
    encoder.write_rows(&pixels, stride, 40).unwrap();
    assert!(matches!(encoder.end_frame(), Err(Error::WrongState(_))));
    assert!(matches!(encoder.write_rows(&pixels, stride, HEIGHT - 39), Err(Error::InvalidArgument(_))));
    encoder.write_rows(&pixels[40 * stride..], stride, HEIGHT - 40).unwrap();
    encoder.end_frame().unwrap();
    // A file holds one image
    assert!(matches!(
        encoder.begin_frame(&params(P::Bgra32, WIDTH, HEIGHT), &lossless(&[])),
        Err(Error::Unsupported(_))
    ));
    encoder.finish().unwrap();
    assert!(decode_frame(open, &sink.bytes(), 0, None).unwrap().1 == pixels);
}

#[test]
fn an_encoder_that_is_given_up_leaves_nothing_behind() {
    for format in [P::Bgra32, P::Bgr24, P::CmykAlpha80] {
        let pixels = image(format, WIDTH, HEIGHT);
        let stride = format.row_bytes(WIDTH);
        for rows in [0, 5, 16, 40, HEIGHT] {
            for interleaved in [false, true] {
                let chosen = lossless(&[("InterleavedAlpha", V::Bool(interleaved))]);
                let mut encoder = create(Box::new(MemorySink::new())).unwrap();
                encoder.begin_frame(&params(format, WIDTH, HEIGHT), &chosen).unwrap();
                encoder.write_rows(&pixels, stride, rows).unwrap();
                drop(encoder);
            }
        }
    }
}

#[test]
fn files_that_are_not_images_are_refused() {
    for garbage in [&b""[..], b"II", b"II\xBC\x01", b"II\xBC\x01\x20\0\0\0", &[0x49; 400], &[0; 64]] {
        assert!(open(Box::new(Cursor::new(garbage.to_vec()))).is_err(), "{garbage:?}");
    }
    let lossy = options(JPEG_XR, &[("ImageQuality", V::F32(0.8))]);
    for format in [P::Bgr24, P::Bgra32] {
        let file = encode_image(create, format, WIDTH, HEIGHT, &lossy).unwrap();
        // Files cut short: the header is missing, or the pixels are
        for length in [3, 10, 40, 100, 200, file.len() / 4, file.len() / 2, file.len() - 200, file.len() - 1]
        {
            let cut = file[..length].to_vec();
            let Ok(mut decoder) = open(Box::new(Cursor::new(cut))) else { continue };
            let Ok(info) = decoder.frame_info(0) else { continue };
            let stride = format.row_bytes(info.width);
            let mut out = vec![0u8; stride * info.height as usize];
            let request = DecodeRequest {
                scaled_width: info.width,
                scaled_height: info.height,
                rect: Rect::full(info.width, info.height),
                format,
            };
            let _ = decoder.decode(0, &request, &mut out, stride);
            let _ = decoder.metadata(0);
        }
    }
}

#[test]
fn damaged_files_do_no_harm() {
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let sets = [
        options(JPEG_XR, &[("ImageQuality", V::F32(0.3))]),
        lossless(&[("VerticalTileSlices", V::I32(2)), ("HorizontalTileSlices", V::I32(1))]),
        options(JPEG_XR, &[("InterleavedAlpha", V::Bool(true)), ("FrequencyOrder", V::Bool(false))]),
    ];
    for format in [P::Bgr24, P::Bgra32, P::Rgba64, P::Rgb96Float, P::Cmyk32, P::BlackWhite, P::Rgbe32] {
        for set in &sets {
            let file = encode_image(create, format, 97, 61, set).unwrap();
            for round in 0..60 {
                let mut broken = file.clone();
                for _ in 0..1 + next() % 4 {
                    // Half of the damage goes to the headers
                    let range = if round % 2 == 0 { broken.len().min(300) } else { broken.len() };
                    broken[(next() % range as u64) as usize] = (next() >> 32) as u8;
                }
                let Ok(mut decoder) = open(Box::new(Cursor::new(broken))) else { continue };
                let Ok(info) = decoder.frame_info(0) else { continue };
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
                let _ = decoder.decode(0, &request, &mut out, stride);
                let _ = decoder.metadata(0);
            }
        }
    }
}

#[test]
fn a_stream_that_fails_while_decoding_is_an_error() {
    let (width, height, format) = (512, 512, P::Bgr24);
    let file = encode_image(create, format, width, height, &options(JPEG_XR, &[])).unwrap();
    let expected = decode_frame(open, &file, 0, Some(format)).unwrap().1;
    // All but the last rows of the picture can be read
    let (source, failing) = FailingSource::new(file.clone(), file.len() as u64 - 1000);
    let mut decoder = open(Box::new(source)).unwrap();
    let stride = format.row_bytes(width);
    let request =
        DecodeRequest { scaled_width: width, scaled_height: height, rect: Rect::full(width, height), format };
    let mut pixels = vec![0u8; stride * height as usize];
    failing.store(true, Ordering::Relaxed);
    // The library does not look at whether a read failed, and decodes the zeros it is given in place of
    // the file: what it returns is no picture to hand out
    let result = decoder.decode(0, &request, &mut pixels, stride);
    assert!(matches!(result, Err(Error::StreamRead(_))), "{result:?}");
    // The failure is of that call only
    failing.store(false, Ordering::Relaxed);
    decoder.decode(0, &request, &mut pixels, stride).unwrap();
    assert!(pixels == expected);
}
