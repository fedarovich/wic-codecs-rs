//! The memory limit, in a test program of its own: the settings of a process are set once.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use std::io::Cursor;

use wic_codec_jpeg::{create, open};
use wic_codecs_core::formats::options::JPEG;
use wic_codecs_core::testing::{decode_frame, encode_image, options};
use wic_codecs_core::{DecodeRequest, Error, OptionValue as V, PixelFormat as P, Rect, Settings};

const LIMIT: u64 = 8 << 20;

/// Sets the limit of this program. Every test starts with it: the first call decides.
fn limit() {
    Settings::init(Settings { memory_limit: LIMIT, ..Settings::default() });
    assert_eq!(Settings::get().memory_limit, LIMIT);
}

fn encode(width: u32, height: u32, progressive: bool) -> Vec<u8> {
    let set = options(JPEG, &[("Progressive", V::Bool(progressive))]);
    encode_image(create, P::Bgr24, width, height, &set).unwrap()
}

#[test]
fn a_progressive_file_that_claims_an_enormous_size_is_refused() {
    limit();
    let mut file = encode(64, 64, true);
    // The frame header of a progressive file: marker, length, precision, then the height and the width
    let header = file.windows(2).position(|pair| pair == [0xFF, 0xC2]).unwrap();
    // The library reads no picture of more than 65500 pixels a side
    file[header + 5..header + 9].copy_from_slice(&[0xFF, 0xDC, 0xFF, 0xDC]);
    let mut decoder = open(Box::new(Cursor::new(file))).unwrap();
    let info = decoder.frame_info(0).unwrap();
    assert_eq!((info.width, info.height), (65500, 65500));
    // The library would hold the coefficients of the whole picture, some gigabytes, before the first row,
    // at any scale
    for (scaled, side) in [(65500, 16), (8188, 8188)] {
        let stride = P::Bgr24.row_bytes(side);
        let mut pixels = vec![0u8; stride * 16];
        let request = DecodeRequest {
            scaled_width: scaled,
            scaled_height: scaled,
            rect: Rect { x: 0, y: 0, width: side, height: 16 },
            format: P::Bgr24,
        };
        let result = decoder.decode(0, &request, &mut pixels, stride);
        assert!(matches!(result, Err(Error::OutOfMemory(_))), "{scaled}: {result:?}");
    }
}

#[test]
fn only_files_of_several_scans_are_a_matter_of_the_limit() {
    limit();
    // The coefficients of a progressive file take two bytes a sample: 3 MB here
    let small = encode(1024, 1024, true);
    assert!(decode_frame(open, &small, 0, Some(P::Bgr24)).is_ok());
    // And 12 MB here, more than the limit; the same picture in one scan is decoded row by row
    let large = encode(2048, 2048, true);
    assert!(matches!(decode_frame(open, &large, 0, Some(P::Bgr24)), Err(Error::OutOfMemory(_))));
    let baseline = encode(2048, 2048, false);
    assert!(decode_frame(open, &baseline, 0, Some(P::Bgr24)).is_ok());
}
