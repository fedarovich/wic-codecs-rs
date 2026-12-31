//! The AVIF codec through WIC.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use wic_codecs_core::OptionValue as V;
use wic_codecs_core::PixelFormat as P;
use wic_codecs_core::formats::FormatId::Avif;
use wic_codecs_tests::{
    Encoding, Picture, decode, decode_frame, encode, open, read_rect, rect, system_decode,
};
use windows::Win32::Graphics::Imaging::IWICBitmapSource;
use windows_core::Interface;

const LOSSLESS: &[(&str, V)] = &[("Lossless", V::Bool(true)), ("Speed", V::I32(10))];

#[test]
fn round_trip() {
    let picture = Picture::test(P::Bgra32, 320, 200);
    let file = encode(Avif, &picture, &[("ImageQuality", V::F32(0.9)), ("Speed", V::I32(9))]).unwrap();
    assert_eq!(&file[4..12], b"ftypavif");
    let decoded = decode(Avif, &file).unwrap();
    assert!(decoded.psnr(&picture) > 36.0, "{:.1} dB", decoded.psnr(&picture));
    // The defaults of the encoder
    let file = encode(Avif, &picture, &[]).unwrap();
    let decoded = decode(Avif, &file).unwrap();
    assert!(decoded.psnr(&picture) > 30.0, "{:.1} dB", decoded.psnr(&picture));
}

#[test]
fn lossless_round_trip() {
    for format in [P::Bgra32, P::Bgr24, P::Gray8] {
        let picture = Picture::test(format, 131, 77);
        let file = encode(Avif, &picture, LOSSLESS).unwrap();
        assert_eq!(decode(Avif, &file).unwrap(), picture, "{format:?}");
    }
    // Sixteen bits are stored as twelve
    for format in [P::Rgba64, P::Rgb48, P::Gray16] {
        let picture = Picture::test(format, 131, 77);
        let file = encode(Avif, &picture, LOSSLESS).unwrap();
        let decoded = decode(Avif, &file).unwrap();
        assert_eq!(decoded.format, format);
        assert!(decoded.psnr(&picture) > 70.0, "{format:?}: {:.1} dB", decoded.psnr(&picture));
    }
}

#[test]
fn windows_reads_what_this_codec_writes() {
    // The decoder of Windows takes every file for BT.709: that is what it is given here
    let picture = Picture::test(P::Bgr24, 256, 160);
    for (subsampling, full_range, floor) in
        [(0u8, true, 50.0), (0, false, 50.0), (2, true, 36.0), (2, false, 36.0)]
    {
        let options = [
            ("ImageQuality", V::F32(0.95)),
            ("ChromaSubsampling", V::U8(subsampling)),
            ("FullRange", V::Bool(full_range)),
            ("MatrixCoefficients", V::I32(1)),
            ("Speed", V::I32(9)),
        ];
        let file = encode(Avif, &picture, &options).unwrap();
        let ours = decode(Avif, &file).unwrap();
        let Some(decoded) = system_decode(&file, 0, P::Bgr24) else {
            eprintln!("this Windows has no AVIF codec: not compared");
            return;
        };
        assert_eq!((decoded.width, decoded.height), (256, 160));
        let close = decoded.psnr(&ours);
        assert!(
            close > floor,
            "layout {subsampling}, full range {full_range}: {close:.1} dB between the decoders"
        );
    }
}

#[test]
fn parts_of_a_frame() {
    let picture = Picture::test(P::Bgra32, 131, 77);
    let file = encode(Avif, &picture, LOSSLESS).unwrap();
    let decoder = open(Avif, &file).unwrap();
    // SAFETY: a plain call.
    let frame: IWICBitmapSource = unsafe { decoder.GetFrame(0) }.unwrap().cast().unwrap();
    for area in [rect(0, 0, 131, 10), rect(0, 10, 131, 67), rect(17, 5, 40, 30), rect(130, 76, 1, 1)] {
        let pixels = read_rect(&frame, &area).unwrap();
        let mut expected = Vec::new();
        for row in area.Y..area.Y + area.Height {
            let start = row as usize * picture.stride() + area.X as usize * 4;
            expected.extend_from_slice(&picture.pixels[start..start + area.Width as usize * 4]);
        }
        assert!(pixels == expected, "{area:?}");
    }
    assert!(read_rect(&frame, &rect(100, 0, 40, 10)).is_err());
}

#[test]
fn animation() {
    let frames: Vec<Picture> = (0..3u32)
        .map(|index| {
            let mut picture = Picture::test(P::Bgra32, 96, 64);
            let shift = picture.stride() * index as usize * 9;
            picture.pixels.rotate_left(shift);
            picture
        })
        .collect();
    let encoding = Encoding::new(Avif).unwrap();
    for (index, picture) in frames.iter().enumerate() {
        let mut options = LOSSLESS.to_vec();
        options.push(("FrameDuration", V::U32(50 * (index as u32 + 1))));
        if index == 0 {
            options.push(("LoopCount", V::U32(2)));
        }
        encoding.write(picture, &options).unwrap();
    }
    let file = encoding.finish().unwrap();
    assert_eq!(&file[4..12], b"ftypavis");
    let decoder = open(Avif, &file).unwrap();
    // SAFETY: a plain call.
    assert_eq!(unsafe { decoder.GetFrameCount() }.unwrap(), 3);
    for index in [0, 1, 2, 0] {
        assert_eq!(decode_frame(Avif, &file, index).unwrap(), frames[index as usize], "frame {index}");
    }
    // SAFETY: a plain call.
    assert!(unsafe { decoder.GetFrame(3) }.is_err());
}

#[test]
fn a_rotated_picture_has_the_size_it_is_shown_at() {
    let picture = Picture::test(P::Bgr24, 120, 70);
    let mut options = LOSSLESS.to_vec();
    options.push(("Rotation", V::U8(1)));
    let file = encode(Avif, &picture, &options).unwrap();
    let decoded = decode(Avif, &file).unwrap();
    assert_eq!((decoded.width, decoded.height), (70, 120));
    // A quarter turn anti-clockwise brings the right edge to the top
    for (x, y) in [(0usize, 0usize), (69, 0), (0, 119), (33, 57)] {
        let turned = &decoded.pixels[y * decoded.stride() + x * 3..][..3];
        let original = &picture.pixels[x * picture.stride() + (119 - y) * 3..][..3];
        assert_eq!(turned, original, "({x}, {y})");
    }
}
