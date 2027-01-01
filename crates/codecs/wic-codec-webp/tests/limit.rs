//! The memory limit, in a test program of its own: the settings of a process are set once.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use wic_codec_webp::{create, open};
use wic_codecs_core::formats::options::WEBP;
use wic_codecs_core::testing::{decode_frame, encode_frames, image, options};
use wic_codecs_core::{Error, FrameParams, Metadata, OptionValue as V, PixelFormat as P, Settings};

const LIMIT: u64 = 8 << 20;
const SIDE: u32 = 64;

#[test]
fn an_animation_that_claims_an_enormous_canvas_is_refused() {
    Settings::init(Settings { memory_limit: LIMIT, ..Settings::default() });
    assert_eq!(Settings::get().memory_limit, LIMIT);
    // Two pictures that differ: the library makes one frame of frames that are the same
    let first = image(P::Bgra32, SIDE, SIDE);
    let mut second = first.clone();
    second.rotate_left(SIDE as usize * 4 * 7);
    let set = options(WEBP, &[("Lossless", V::Bool(true)), ("FrameDuration", V::U32(40))]);
    let params = FrameParams {
        width: SIDE,
        height: SIDE,
        format: P::Bgra32,
        dpi: (96.0, 96.0),
        metadata: Metadata::default(),
    };
    let list = [(params.clone(), &first[..], &set), (params, &second[..], &set)];
    let mut file = encode_frames(create, &list, 16).unwrap();
    assert!(decode_frame(open, &file, 1, Some(P::Bgra32)).is_ok());
    // The header of the container: flags, then the width and the height of the canvas, each less one, in
    // three bytes. The frames stay where they are, in a corner of a canvas of 64 MB.
    assert_eq!(&file[12..16], b"VP8X");
    for size in [24, 27] {
        file[size..size + 3].copy_from_slice(&[0xFF, 0x0F, 0x00]);
    }
    let mut decoder = open(Box::new(std::io::Cursor::new(file.clone()))).unwrap();
    let info = decoder.frame_info(0).unwrap();
    assert_eq!((info.width, info.height), (4096, 4096));
    let result = decode_frame(open, &file, 1, Some(P::Bgra32));
    assert!(matches!(result, Err(Error::OutOfMemory(_))), "{:?}", result.map(|(info, _)| info));
}
