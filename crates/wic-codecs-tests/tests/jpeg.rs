//! The JPEG codec through WIC.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use wic_codecs_core::OptionValue as V;
use wic_codecs_core::PixelFormat as P;
use wic_codecs_core::formats::FormatId::Jpeg;
use wic_codecs_tests::{Picture, decode, encode};

#[test]
fn round_trip() {
    let picture = Picture::test(P::Bgr24, 320, 200);
    let file = encode(Jpeg, &picture, &[]).unwrap();
    assert_eq!(&file[..3], [0xFF, 0xD8, 0xFF]);
    let decoded = decode(Jpeg, &file).unwrap();
    assert!(decoded.psnr(&picture) > 36.0, "{:.1} dB", decoded.psnr(&picture));
}

#[test]
fn lossless_round_trip() {
    let picture = Picture::test(P::Rgb48, 131, 77);
    let file = encode(Jpeg, &picture, &[("Lossless", V::Bool(true))]).unwrap();
    assert_eq!(decode(Jpeg, &file).unwrap(), picture);
}
