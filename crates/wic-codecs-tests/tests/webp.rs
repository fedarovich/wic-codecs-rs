//! The WebP codec through WIC.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use wic_codecs_core::OptionValue as V;
use wic_codecs_core::PixelFormat as P;
use wic_codecs_core::formats::FormatId::WebP;
use wic_codecs_tests::{
    Encoding, Picture, decode, decode_frame, encode, open, read_rect, rect, system_decode,
};
use windows::Win32::Graphics::Imaging::IWICBitmapSource;
use windows_core::Interface;

const LOSSLESS: &[(&str, V)] = &[("Lossless", V::Bool(true))];

#[test]
fn round_trip() {
    let picture = Picture::test(P::Bgra32, 320, 200);
    let file = encode(WebP, &picture, &[("ImageQuality", V::F32(0.95))]).unwrap();
    assert_eq!((&file[..4], &file[8..12]), (&b"RIFF"[..], &b"WEBP"[..]));
    let decoded = decode(WebP, &file).unwrap();
    assert!(decoded.psnr(&picture) > 32.0, "{:.1} dB", decoded.psnr(&picture));
}

#[test]
fn lossless_round_trip() {
    for format in [P::Bgra32, P::Bgr24] {
        let picture = Picture::test(format, 131, 77);
        let file = encode(WebP, &picture, LOSSLESS).unwrap();
        assert_eq!(decode(WebP, &file).unwrap(), picture);
    }
}

#[test]
fn windows_reads_what_the_encoder_writes() {
    let picture = Picture::test(P::Bgra32, 131, 77);
    let file = encode(WebP, &picture, LOSSLESS).unwrap();
    match system_decode(&file, 0, P::Bgra32) {
        Some(decoded) => assert_eq!(decoded.pixels, picture.pixels),
        None => eprintln!("this Windows has no WebP codec: not compared"),
    }
}

#[test]
fn parts_of_a_frame() {
    let picture = Picture::test(P::Bgra32, 131, 77);
    let file = encode(WebP, &picture, LOSSLESS).unwrap();
    let decoder = open(WebP, &file).unwrap();
    // SAFETY: a plain call.
    let frame: IWICBitmapSource = unsafe { decoder.GetFrame(0) }.unwrap().cast().unwrap();
    // The decoder gives whole frames; the bands come from the copy the COM layer keeps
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
    let encoding = Encoding::new(WebP).unwrap();
    for (index, picture) in frames.iter().enumerate() {
        let mut options =
            vec![("Lossless", V::Bool(true)), ("FrameDuration", V::U32(50 * (index as u32 + 1)))];
        if index == 0 {
            options.push(("LoopCount", V::U32(2)));
        }
        encoding.write(picture, &options).unwrap();
    }
    let file = encoding.finish().unwrap();
    let decoder = open(WebP, &file).unwrap();
    // SAFETY: a plain call.
    assert_eq!(unsafe { decoder.GetFrameCount() }.unwrap(), 3);
    for index in [0, 1, 2, 0] {
        assert_eq!(decode_frame(WebP, &file, index).unwrap(), frames[index as usize], "frame {index}");
    }
    // SAFETY: a plain call.
    assert!(unsafe { decoder.GetFrame(3) }.is_err());
}
