//! Encodes and decodes through the backend, without COM.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use std::io::Cursor;

use wic_codec_jxl::{create, open};
use wic_codecs_core::formats::options::JPEG_XL;
use wic_codecs_core::testing::{
    check_partial_decoding, decode_frame, encode_frames, encode_image, image, options, psnr,
};
use wic_codecs_core::{
    Access, DecodeRequest, Error, FrameParams, Metadata, OptionSet, OptionValue as V, PixelFormat as P, Rect,
    Scaling,
};

const WIDTH: u32 = 203;
const HEIGHT: u32 = 91;

const ALL: [P; 14] = [
    P::Bgra32,
    P::Bgr24,
    P::Rgba32,
    P::Rgb24,
    P::Gray8,
    P::Rgba64,
    P::Rgb48,
    P::Gray16,
    P::Rgba64Half,
    P::Rgb48Half,
    P::Gray16Half,
    P::Rgba128Float,
    P::Rgb96Float,
    P::Gray32Float,
];

fn distance(format: P, decoded: &[u8]) -> f64 {
    let stride = format.row_bytes(WIDTH);
    psnr(format, &image(format, WIDTH, HEIGHT), stride, decoded, stride, WIDTH, HEIGHT)
}

fn lossless() -> OptionSet {
    options(JPEG_XL, &[("Lossless", V::Bool(true)), ("Effort", V::I32(3))])
}

fn fast(values: &[(&str, V)]) -> OptionSet {
    let mut all = vec![("Effort", V::I32(3))];
    all.extend(values.iter().cloned());
    options(JPEG_XL, &all)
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
        let file = encode_image(create, format, WIDTH, HEIGHT, &lossless()).unwrap();
        let (info, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        assert_eq!((info.width, info.height, info.format), (WIDTH, HEIGHT, native(format)), "{format:?}");
        assert_eq!((info.scaling, info.access, info.duration_ms), (Scaling::None, Access::Whole, None));
        assert!(pixels == image(format, WIDTH, HEIGHT), "{format:?} changed");
    }
    // The fourth byte of this format is not alpha and is not stored
    let file = encode_image(create, P::Bgr32, WIDTH, HEIGHT, &lossless()).unwrap();
    let (info, pixels) = decode_frame(open, &file, 0, None).unwrap();
    assert_eq!(info.format, P::Bgr24);
    let colors: Vec<u8> =
        image(P::Bgr32, WIDTH, HEIGHT).chunks_exact(4).flat_map(|pixel| pixel[..3].to_vec()).collect();
    assert!(pixels == colors);
}

#[test]
fn lossy_round_trip_in_every_format() {
    for format in ALL {
        let file = encode_image(create, format, WIDTH, HEIGHT, &fast(&[])).unwrap();
        let (info, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        assert_eq!(info.format, native(format), "{format:?}");
        let quality = distance(format, &pixels);
        assert!(quality > 30.0, "{format:?}: {quality:.1} dB");
    }
}

#[test]
fn every_decoder_format_shows_the_same_picture() {
    let file = encode_image(create, P::Rgba64, WIDTH, HEIGHT, &lossless()).unwrap();
    let (info, _) = decode_frame(open, &file, 0, None).unwrap();
    assert_eq!(info.format, P::Rgba64);
    // Gray is not made of color
    assert_eq!(info.formats.len(), 10);
    for format in info.formats {
        let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        // Without alpha the colors are the ones that were under it: those of the picture
        let quality = distance(format, &pixels);
        assert!(quality > 45.0, "{format:?}: {quality:.1} dB");
    }
    let gray = encode_image(create, P::Gray8, WIDTH, HEIGHT, &lossless()).unwrap();
    let (info, _) = decode_frame(open, &gray, 0, None).unwrap();
    assert_eq!((info.format, info.formats.len()), (P::Gray8, 14));
    for (plain, color) in [(P::Gray8, P::Bgr24), (P::Gray16, P::Rgb48), (P::Gray32Float, P::Rgb96Float)] {
        let (_, samples) = decode_frame(open, &gray, 0, Some(plain)).unwrap();
        let quality = distance(plain, &samples);
        assert!(quality > 40.0, "gray as {plain:?}: {quality:.1} dB");
        // As color, gray is the same sample three times
        let (_, pixels) = decode_frame(open, &gray, 0, Some(color)).unwrap();
        let size = plain.bytes_per_pixel();
        let repeated: Vec<u8> = samples.chunks_exact(size).flat_map(|sample| sample.repeat(3)).collect();
        assert!(pixels == repeated, "gray as {color:?}");
    }
    assert!(matches!(decode_frame(open, &file, 0, Some(P::Gray8)), Err(Error::UnsupportedPixelFormat)));
    assert!(matches!(decode_frame(open, &file, 0, Some(P::Cmyk32)), Err(Error::UnsupportedPixelFormat)));
}

#[test]
fn parts_of_a_frame_equal_the_whole() {
    for (format, chosen) in
        [(P::Bgra32, lossless()), (P::Rgb48, fast(&[])), (P::Gray8, lossless()), (P::Rgba128Float, fast(&[]))]
    {
        let file = encode_image(create, format, WIDTH, HEIGHT, &chosen).unwrap();
        check_partial_decoding(open, &file, 0, format);
    }
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &lossless()).unwrap();
    let mut decoder = open(Box::new(Cursor::new(file))).unwrap();
    let request = DecodeRequest {
        scaled_width: WIDTH / 2,
        scaled_height: HEIGHT / 2,
        rect: Rect::full(WIDTH / 2, HEIGHT / 2),
        format: P::Bgr24,
    };
    assert!(matches!(decoder.decode(0, &request, &mut vec![0; 70_000], 700), Err(Error::InvalidArgument(_))));
    let outside = Rect { x: WIDTH - 1, y: 0, width: 2, height: 1 };
    let request =
        DecodeRequest { scaled_width: WIDTH, scaled_height: HEIGHT, rect: outside, format: P::Bgr24 };
    assert!(matches!(decoder.decode(0, &request, &mut vec![0; 700], 700), Err(Error::InvalidArgument(_))));
    let request = DecodeRequest {
        scaled_width: WIDTH,
        scaled_height: HEIGHT,
        rect: Rect::full(WIDTH, HEIGHT),
        format: P::Bgr24,
    };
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
            let mut values = vec![
                ("Lossless", V::Bool(true)),
                ("Effort", V::I32(2)),
                ("FrameDuration", V::U32(40 + index * 30)),
                ("FrameName", V::Str(format!("frame {index}"))),
            ];
            if index == 0 {
                values.extend(first.iter().cloned());
            }
            options(JPEG_XL, &values)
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
    for format in [P::Bgra32, P::Rgb48] {
        let file = animation(format, 4, &[("LoopCount", V::U32(3))], Metadata::default());
        let mut decoder = open(Box::new(Cursor::new(file.clone()))).unwrap();
        let container = decoder.container().clone();
        assert_eq!(container.frame_count, 4);
        assert_eq!(container.animation.map(|animation| animation.loop_count), Some(3));
        for index in 0..4 {
            let info = decoder.frame_info(index).unwrap();
            assert_eq!((info.width, info.height, info.duration_ms), (WIDTH, HEIGHT, Some(40 + index * 30)));
        }
        assert!(matches!(decoder.frame_info(4), Err(Error::FrameMissing(4))));
        // In order, then back and forth: every frame comes out as it went in
        for index in [0, 1, 2, 3, 1, 3, 0, 0, 2] {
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
        let (_, last) = decode_frame(open, &file, 3, Some(format)).unwrap();
        assert!(last == frame(format, 3), "{format:?}: the last frame from a new decoder");
        check_partial_decoding(open, &file, 2, format);
    }
    let forever = animation(P::Gray8, 2, &[("FrameIndexBox", V::I32(1))], Metadata::default());
    let decoder = open(Box::new(Cursor::new(forever))).unwrap();
    assert_eq!(decoder.container().animation.map(|animation| animation.loop_count), Some(0));
    assert_eq!(decoder.container().frame_count, 2);
}

#[test]
fn metadata_survives() {
    // The library reads the profiles it stores, so the test needs real ones: those it makes itself
    let profile = |format: P| {
        let file = encode_image(create, format, 16, 16, &lossless()).unwrap();
        open(Box::new(Cursor::new(file))).unwrap().metadata(0).unwrap().icc.unwrap()
    };
    let (srgb, linear) = (profile(P::Bgr24), profile(P::Rgb96Float));
    assert!(srgb != linear && srgb.len() > 128 && &srgb[36..40] == b"acsp");
    let exif = b"II*\0\x08\0\0\0\0\0\0\0\0\0".to_vec();
    let xmp = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"></x:xmpmeta>".repeat(3000);
    let metadata = Metadata { icc: Some(linear.clone()), exif: Some(exif), xmp: Some(xmp) };
    let pixels = image(P::Bgra32, WIDTH, HEIGHT);
    for chosen in [
        lossless(),
        fast(&[]),
        fast(&[("CompressBoxes", V::Bool(true))]),
        fast(&[("UseContainer", V::U8(1))]),
    ] {
        let frame = FrameParams { metadata: metadata.clone(), ..params(P::Bgra32, WIDTH, HEIGHT) };
        let file = encode_frames(create, &[(frame, &pixels, &chosen)], 7).unwrap();
        assert_eq!(&file[4..8], b"JXL ", "a file with metadata is a container");
        let mut decoder = open(Box::new(Cursor::new(file))).unwrap();
        let read = decoder.metadata(0).unwrap();
        assert!(read.exif == metadata.exif && read.xmp == metadata.xmp, "EXIF or XMP changed");
        assert!(read.icc.as_ref() == Some(&linear), "the profile changed");
        assert!(matches!(decoder.metadata(1), Err(Error::FrameMissing(1))));
        // Reading the boxes does not disturb the pixels
        let stride = P::Bgra32.row_bytes(WIDTH);
        let mut decoded = vec![0u8; stride * HEIGHT as usize];
        let request = DecodeRequest {
            scaled_width: WIDTH,
            scaled_height: HEIGHT,
            rect: Rect::full(WIDTH, HEIGHT),
            format: P::Bgra32,
        };
        decoder.decode(0, &request, &mut decoded, stride).unwrap();
        assert!(decoder.metadata(0).unwrap() == read);
    }
    // A bare codestream has no place for boxes
    let frame = FrameParams { metadata: metadata.clone(), ..params(P::Bgra32, WIDTH, HEIGHT) };
    let file = encode_frames(create, &[(frame, &pixels, &fast(&[("UseContainer", V::U8(2))]))], 64).unwrap();
    assert_eq!(file[..2], [0xFF, 0x0A]);
    let read = open(Box::new(Cursor::new(file))).unwrap().metadata(0).unwrap();
    assert!(read.exif.is_none() && read.xmp.is_none() && read.icc.as_ref() == Some(&linear));
    // Without metadata the file is a bare codestream, and what the decoder says of its colors is sRGB
    let plain = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &fast(&[])).unwrap();
    assert_eq!(plain[..2], [0xFF, 0x0A]);
    let read = open(Box::new(Cursor::new(plain))).unwrap().metadata(0).unwrap();
    assert!(read.exif.is_none() && read.xmp.is_none() && read.icc.as_ref() == Some(&srgb));
    // A profile the library cannot read is left out, and the image is written
    let broken = Metadata { icc: Some(vec![7; 300]), ..Metadata::default() };
    let frame = FrameParams { metadata: broken, ..params(P::Bgra32, WIDTH, HEIGHT) };
    let file = encode_frames(create, &[(frame, &pixels, &fast(&[]))], 64).unwrap();
    assert!(open(Box::new(Cursor::new(file))).unwrap().metadata(0).unwrap().icc.as_ref() == Some(&srgb));
    // In an animation the metadata is that of the file
    let file = animation(P::Bgra32, 3, &[], metadata.clone());
    let read = open(Box::new(Cursor::new(file))).unwrap().metadata(2).unwrap();
    assert!(read.exif == metadata.exif && read.xmp == metadata.xmp);
}

#[test]
fn options_reach_the_library() {
    let encode =
        |values: &[(&str, V)]| encode_image(create, P::Bgra32, WIDTH, HEIGHT, &fast(values)).unwrap();
    let default = encode(&[]);
    assert!(encode(&[("ImageQuality", V::F32(0.3))]).len() < default.len());
    assert!(encode(&[("ImageQuality", V::F32(0.99))]).len() > default.len());
    assert!(encode(&[("Distance", V::F32(8.0))]).len() < default.len());
    assert!(encode(&[("AlphaDistance", V::F32(6.0))]).len() < default.len());
    assert_eq!(encode(&[("Distance", V::F32(1.0))]).len(), default.len(), "quality 0.9 is distance 1");
    // Quality 1 and distance 0 are lossless
    for values in [&[("ImageQuality", V::F32(1.0))][..], &[("Distance", V::F32(0.0))][..]] {
        let (_, pixels) = decode_frame(open, &encode(values), 0, Some(P::Bgra32)).unwrap();
        assert!(pixels == image(P::Bgra32, WIDTH, HEIGHT));
    }
    for (name, value) in [
        ("Effort", V::I32(1)),
        ("Effort", V::I32(7)),
        ("DecodingSpeed", V::I32(4)),
        ("BrotliEffort", V::I32(3)),
        ("CodestreamLevel", V::I32(10)),
        ("ColorEncoding", V::U8(1)),
        ("Resampling", V::I32(2)),
        ("ExtraChannelResampling", V::I32(2)),
        ("PhotonNoise", V::F32(800.0)),
        ("Noise", V::I32(1)),
        ("Dots", V::I32(0)),
        ("Patches", V::I32(0)),
        ("Epf", V::I32(3)),
        ("Gaborish", V::I32(0)),
        ("Modular", V::I32(1)),
        ("KeepInvisible", V::I32(1)),
        ("GroupOrder", V::I32(1)),
        ("GroupOrderCenterX", V::I32(20)),
        ("GroupOrderCenterY", V::I32(20)),
        ("Responsive", V::I32(1)),
        ("ProgressiveAc", V::I32(1)),
        ("QProgressiveAc", V::I32(1)),
        ("ProgressiveDc", V::I32(1)),
        ("ChannelColorsGlobalPercent", V::F32(50.0)),
        ("ChannelColorsGroupPercent", V::F32(50.0)),
        ("PaletteColors", V::I32(16)),
        ("LossyPalette", V::I32(0)),
        ("ColorTransform", V::I32(0)),
        ("ModularColorSpace", V::I32(6)),
        ("ModularGroupSize", V::I32(1)),
        ("ModularPredictor", V::I32(5)),
        ("ModularMaTreeLearningPercent", V::F32(20.0)),
        ("ModularNbPrevChannels", V::I32(2)),
        ("Buffering", V::I32(0)),
        ("Buffering", V::I32(3)),
        ("UseFullImageHeuristics", V::I32(1)),
        ("DisablePerceptualHeuristics", V::I32(1)),
        ("IntensityTarget", V::F32(1000.0)),
    ] {
        let file = encode(&[(name, value.clone())]);
        let (_, pixels) = decode_frame(open, &file, 0, Some(P::Bgra32)).unwrap();
        let quality = distance(P::Bgra32, &pixels);
        assert!(quality > 22.0, "{name} = {value:?}: {quality:.1} dB");
    }
    // Fewer bits than the pixels have
    let chosen =
        options(JPEG_XL, &[("Lossless", V::Bool(true)), ("BitDepth", V::I32(10)), ("Effort", V::I32(3))]);
    let file = encode_image(create, P::Rgb48, WIDTH, HEIGHT, &chosen).unwrap();
    let (info, pixels) = decode_frame(open, &file, 0, None).unwrap();
    assert_eq!(info.format, P::Rgb48);
    let quality = distance(P::Rgb48, &pixels);
    assert!((50.0..90.0).contains(&quality), "10 bits: {quality:.1} dB");

    for (format, name, value) in [
        (P::Bgr24, "ImageQuality", V::F32(1.5)),
        (P::Bgr24, "Distance", V::F32(26.0)),
        (P::Bgr24, "Effort", V::I32(0)),
        (P::Bgr24, "Effort", V::I32(11)),
        (P::Bgr24, "DecodingSpeed", V::I32(5)),
        (P::Bgr24, "CodestreamLevel", V::I32(7)),
        (P::Bgr24, "UseContainer", V::U8(3)),
        (P::Bgr24, "BitDepth", V::I32(12)),
        (P::Rgb96Float, "BitDepth", V::I32(12)),
        (P::Bgr24, "Resampling", V::I32(3)),
        (P::Bgr24, "FrameName", V::Str("a\0b".into())),
    ] {
        let result = encode_image(create, format, 8, 8, &options(JPEG_XL, &[(name, value)]));
        assert!(matches!(result, Err(Error::InvalidOption { .. })), "{name}: {:?}", result.err());
    }
}

#[test]
fn frames_come_whole_and_in_order() {
    let pixels = image(P::Bgr24, 8, 8);
    let none = fast(&[]);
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
    assert!(matches!(encoder.begin_frame(&params(P::Gray8, 8, 8), &none), Err(Error::Unsupported(_))));
    assert!(matches!(
        encoder.begin_frame(&params(P::Cmyk32, 8, 8), &none),
        Err(Error::UnsupportedPixelFormat)
    ));
    encoder.finish().unwrap();
    assert!(matches!(encoder.finish(), Err(Error::WrongState(_))));

    let mut encoder = create(Box::new(Cursor::new(Vec::new()))).unwrap();
    assert!(matches!(encoder.begin_frame(&params(P::Bgr24, 8, 0), &none), Err(Error::TooLarge(_))));
}

#[test]
fn broken_files_are_errors_not_crashes() {
    assert!(matches!(
        open(Box::new(Cursor::new(b"\xFF\x0Anot a codestream at all".to_vec()))),
        Err(Error::BadImage(_))
    ));
    assert!(matches!(open(Box::new(Cursor::new(b"RIFF".to_vec()))), Err(Error::BadImage(_))));
    assert!(matches!(open(Box::new(Cursor::new(Vec::new()))), Err(Error::BadImage(_))));
    let metadata = Metadata { xmp: Some(b"<x/>".repeat(100)), ..Metadata::default() };
    for file in [
        encode_image(create, P::Bgra32, WIDTH, HEIGHT, &fast(&[])).unwrap(),
        encode_image(create, P::Rgb48, WIDTH, HEIGHT, &lossless()).unwrap(),
        animation(P::Bgra32, 3, &[], metadata),
    ] {
        for length in [1, 3, 20, 60, file.len() / 2, file.len() - 2] {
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
            if let Ok(mut decoder) = open(Box::new(Cursor::new(file[..length].to_vec()))) {
                let _ = decoder.metadata(0);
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
