//! The JPEG XL codec through WIC.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use wic_codecs_core::OptionValue as V;
use wic_codecs_core::PixelFormat as P;
use wic_codecs_core::formats::FormatId::JpegXl;
use wic_codecs_tests::{
    Encoding, Picture, decode, decode_frame, encode, open, read_rect, rect, system_decode,
};
use windows::Win32::Graphics::Imaging::IWICBitmapSource;
use windows_core::Interface;

const LOSSLESS: &[(&str, V)] = &[("Lossless", V::Bool(true)), ("Effort", V::I32(3))];

#[test]
fn round_trip() {
    let picture = Picture::test(P::Bgra32, 320, 200);
    let file = encode(JpegXl, &picture, &[("Effort", V::I32(3))]).unwrap();
    assert_eq!(file[..2], [0xFF, 0x0A]);
    let decoded = decode(JpegXl, &file).unwrap();
    assert!(decoded.psnr(&picture) > 32.0, "{:.1} dB", decoded.psnr(&picture));
}

#[test]
fn lossless_round_trip_in_deep_formats() {
    for format in [
        P::Bgra32,
        P::Bgr24,
        P::Gray8,
        P::Rgb48,
        P::Rgba64,
        P::Gray16,
        P::Rgba64Half,
        P::Rgba128Float,
        P::Gray32Float,
    ] {
        let picture = Picture::test(format, 131, 77);
        let file = encode(JpegXl, &picture, LOSSLESS).unwrap();
        assert_eq!(decode(JpegXl, &file).unwrap(), picture, "{format:?}");
    }
}

#[test]
fn windows_reads_what_the_encoder_writes() {
    let picture = Picture::test(P::Bgra32, 131, 77);
    let file = encode(JpegXl, &picture, LOSSLESS).unwrap();
    match system_decode(&file, 0, P::Bgra32) {
        Some(decoded) => assert_eq!(decoded.pixels, picture.pixels),
        None => eprintln!("this Windows has no JPEG XL codec: not compared"),
    }
}

#[test]
fn parts_of_a_frame() {
    let picture = Picture::test(P::Rgb48, 131, 77);
    let file = encode(JpegXl, &picture, LOSSLESS).unwrap();
    let decoder = open(JpegXl, &file).unwrap();
    // SAFETY: a plain call.
    let frame: IWICBitmapSource = unsafe { decoder.GetFrame(0) }.unwrap().cast().unwrap();
    for area in [rect(0, 0, 131, 10), rect(0, 10, 131, 67), rect(17, 5, 40, 30), rect(130, 76, 1, 1)] {
        let pixels = read_rect(&frame, &area).unwrap();
        let mut expected = Vec::new();
        for row in area.Y..area.Y + area.Height {
            let start = row as usize * picture.stride() + area.X as usize * 6;
            expected.extend_from_slice(&picture.pixels[start..start + area.Width as usize * 6]);
        }
        assert!(pixels == expected, "{area:?}");
    }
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
    let encoding = Encoding::new(JpegXl).unwrap();
    for (index, picture) in frames.iter().enumerate() {
        let mut options = LOSSLESS.to_vec();
        options.push(("FrameDuration", V::U32(50 * (index as u32 + 1))));
        if index == 0 {
            options.push(("LoopCount", V::U32(2)));
        }
        encoding.write(picture, &options).unwrap();
    }
    let file = encoding.finish().unwrap();
    let decoder = open(JpegXl, &file).unwrap();
    // SAFETY: a plain call.
    assert_eq!(unsafe { decoder.GetFrameCount() }.unwrap(), 3);
    for index in [0, 1, 2, 0] {
        assert_eq!(decode_frame(JpegXl, &file, index).unwrap(), frames[index as usize], "frame {index}");
    }
}
