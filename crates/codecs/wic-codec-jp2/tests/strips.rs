//! Decoding in strips: what happens when the planes of samples the library makes of a whole frame are more
//! than the memory limit allows. The limit is one of the process, so this test has a process of its own.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use wic_codec_jp2::{create, open};
use wic_codecs_core::formats::options::JPEG_2000;
use wic_codecs_core::testing::{check_partial_decoding, decode_frame, encode_image, image, options, psnr};
use wic_codecs_core::{OptionValue as V, PixelFormat as P, Settings};

const WIDTH: u32 = 1100;
const HEIGHT: u32 = 700;

#[test]
fn frames_over_the_budget_are_decoded_in_strips() {
    // A quarter of the limit, and at least a megabyte, goes to the planes: about 80 rows of three components
    Settings::init(Settings { threads: 2, memory_limit: 4 << 20 });
    assert_eq!(Settings::get().memory_limit, 4 << 20);
    // One tile, tiles higher than a strip, and tiles that strips are made of whole rows of
    for (format, tile) in [(P::Bgr24, 0), (P::Bgr24, 256), (P::Rgb48, 32), (P::Gray8, 0)] {
        let chosen = options(JPEG_2000, &[("Lossless", V::Bool(true)), ("TileWidth", V::I32(tile))]);
        let file = encode_image(create, format, WIDTH, HEIGHT, &chosen).unwrap();
        let (_, pixels) = decode_frame(open, &file, 0, Some(format)).unwrap();
        assert!(pixels == image(format, WIDTH, HEIGHT), "{format:?} in tiles of {tile}");
    }
    // The strips of a lossy frame are the rows the whole frame would have: no seams
    let lossy = options(JPEG_2000, &[("ImageQuality", V::F32(0.8))]);
    let file = encode_image(create, P::Bgr24, WIDTH, HEIGHT, &lossy).unwrap();
    let (_, pixels) = decode_frame(open, &file, 0, Some(P::Bgr24)).unwrap();
    let stride = P::Bgr24.row_bytes(WIDTH);
    let close = psnr(P::Bgr24, &image(P::Bgr24, WIDTH, HEIGHT), stride, &pixels, stride, WIDTH, HEIGHT);
    assert!(close > 40.0, "{close:.1} dB");
    check_partial_decoding(open, &file, 0, P::Bgr24);
}
