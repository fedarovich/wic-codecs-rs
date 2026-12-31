//! The JPEG 2000 codec through WIC.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use wic_codecs_core::OptionValue as V;
use wic_codecs_core::PixelFormat as P;
use wic_codecs_core::formats::FormatId::Jpeg2000;
use wic_codecs_tests::{Picture, decode, encode, open, read_rect, rect};
use windows::Win32::Graphics::Imaging::IWICBitmapSource;
use windows_core::Interface;

const LOSSLESS: &[(&str, V)] = &[("Lossless", V::Bool(true))];

#[test]
fn round_trip() {
    let picture = Picture::test(P::Bgra32, 320, 200);
    let file = encode(Jpeg2000, &picture, &[]).unwrap();
    assert_eq!(&file[4..8], b"jP  ");
    let decoded = decode(Jpeg2000, &file).unwrap();
    assert!(decoded.psnr(&picture) > 38.0, "{:.1} dB", decoded.psnr(&picture));
    assert!(decoded != picture, "the default is lossy");
}

#[test]
fn lossless_round_trip_in_every_kind_of_pixel() {
    for format in [P::Bgra32, P::Bgr24, P::Gray8, P::Rgb48, P::Rgba64, P::Gray16, P::Cmyk32, P::Cmyk64] {
        let picture = Picture::test(format, 131, 77);
        let file = encode(Jpeg2000, &picture, LOSSLESS).unwrap();
        assert_eq!(decode(Jpeg2000, &file).unwrap(), picture, "{format:?}");
    }
}

#[test]
fn a_codestream_and_the_resolution() {
    let mut picture = Picture::test(P::Bgr24, 131, 77);
    picture.dpi = (300.0, 150.0);
    let file = encode(Jpeg2000, &picture, LOSSLESS).unwrap();
    assert_eq!(decode(Jpeg2000, &file).unwrap(), picture);
    // A bare codestream is recognised by its first marker, and has no place for the resolution
    let bare = encode(Jpeg2000, &picture, &[("Lossless", V::Bool(true)), ("Container", V::U8(1))]).unwrap();
    assert_eq!(bare[..4], [0xFF, 0x4F, 0xFF, 0x51]);
    let decoded = decode(Jpeg2000, &bare).unwrap();
    assert_eq!((decoded.dpi, &decoded.pixels), ((96.0, 96.0), &picture.pixels));
}

#[test]
fn parts_of_a_frame_in_tiles() {
    let picture = Picture::test(P::Rgb48, 131, 77);
    let options = [("Lossless", V::Bool(true)), ("TileWidth", V::I32(48)), ("TileHeight", V::I32(32))];
    let file = encode(Jpeg2000, &picture, &options).unwrap();
    let decoder = open(Jpeg2000, &file).unwrap();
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
