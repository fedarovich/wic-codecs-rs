//! The HEIC codec through WIC.

#![cfg(feature = "heic")]
#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use wic_codecs_core::OptionValue as V;
use wic_codecs_core::PixelFormat as P;
use wic_codecs_core::formats::FormatId::Heic;
use wic_codecs_tests::{
    Encoding, Picture, decode, decode_frame, encode, format, open, read_rect, rect, system_decode,
    system_encode,
};
use windows::Win32::Graphics::Imaging::{GUID_ContainerFormatHeif, IWICBitmapSource};
use windows_core::Interface;

const JPEG_2000: &[(&str, V)] = &[("Compression", V::U8(2)), ("Lossless", V::Bool(true))];
const UNCOMPRESSED: &[(&str, V)] = &[("Compression", V::U8(3))];

#[test]
fn round_trip() {
    let picture = Picture::test(P::Bgra32, 320, 200);
    let file = encode(Heic, &picture, &[("ImageQuality", V::F32(0.9))]).unwrap();
    assert_eq!(&file[4..12], b"ftypheic");
    let decoded = decode(Heic, &file).unwrap();
    assert!(decoded.psnr(&picture) > 36.0, "{:.1} dB", decoded.psnr(&picture));
    // The defaults of the encoder
    let file = encode(Heic, &picture, &[]).unwrap();
    let decoded = decode(Heic, &file).unwrap();
    assert!(decoded.psnr(&picture) > 30.0, "{:.1} dB", decoded.psnr(&picture));
}

#[test]
fn lossless_round_trip() {
    for options in [JPEG_2000, UNCOMPRESSED] {
        for pixels in [P::Bgra32, P::Bgr24, P::Gray8, P::Rgba64, P::Rgb48, P::Gray16] {
            let picture = Picture::test(pixels, 131, 77);
            let file = encode(Heic, &picture, options).unwrap();
            assert!(format(Heic).matches(&file), "{:?} is not known", &file[4..12]);
            assert_eq!(decode(Heic, &file).unwrap(), picture, "{pixels:?} with {options:?}");
        }
    }
    // Gray has no chroma for HEVC to halve
    let picture = Picture::test(P::Gray8, 131, 77);
    let file = encode(Heic, &picture, &[("Lossless", V::Bool(true))]).unwrap();
    assert_eq!(decode(Heic, &file).unwrap(), picture);
}

#[test]
fn every_kind_of_file_is_known_by_its_first_bytes() {
    let picture = Picture::test(P::Bgr24, 64, 64);
    for compression in 0..4u8 {
        for frames in [1, 2] {
            let encoding = Encoding::new(Heic).unwrap();
            for _ in 0..frames {
                encoding.write(&picture, &[("Compression", V::U8(compression))]).unwrap();
            }
            let file = encoding.finish().unwrap();
            let brand = String::from_utf8_lossy(&file[4..12]).into_owned();
            assert!(format(Heic).matches(&file), "{brand} of compression {compression}, {frames} frame(s)");
            let decoder = open(Heic, &file).unwrap();
            // SAFETY: a plain call.
            assert_eq!(unsafe { decoder.GetFrameCount() }.unwrap(), frames, "{brand}");
            let decoded = decode_frame(Heic, &file, frames - 1).unwrap();
            assert!(decoded.psnr(&picture) > 30.0, "{brand}: {:.1} dB", decoded.psnr(&picture));
        }
    }
}

#[test]
fn windows_reads_what_this_codec_writes() {
    let picture = Picture::test(P::Bgr24, 256, 160);
    for options in
        [&[("ImageQuality", V::F32(0.95))][..], &[("ImageQuality", V::F32(0.95)), ("TileSize", V::U32(128))]]
    {
        let file = encode(Heic, &picture, options).unwrap();
        let ours = decode(Heic, &file).unwrap();
        let Some(decoded) = system_decode(&file, 0, P::Bgr24) else {
            eprintln!("this Windows has no HEIC codec: not compared");
            return;
        };
        assert_eq!((decoded.width, decoded.height), (256, 160));
        let close = decoded.psnr(&ours);
        assert!(close > 36.0, "{close:.1} dB between the decoders with {options:?}");
    }
}

#[test]
fn this_codec_reads_what_windows_writes() {
    let picture = Picture::test(P::Bgr24, 256, 160);
    let Some(file) = system_encode(GUID_ContainerFormatHeif, &picture) else {
        eprintln!("this Windows has no HEIC encoder: not compared");
        return;
    };
    let ours = decode(Heic, &file).unwrap();
    assert_eq!((ours.width, ours.height), (256, 160));
    let theirs = system_decode(&file, 0, ours.format).unwrap();
    let close = ours.psnr(&theirs);
    assert!(close > 36.0, "{close:.1} dB between the decoders");
}

#[test]
fn parts_of_a_frame() {
    let picture = Picture::test(P::Bgra32, 131, 77);
    for tile in [0u32, 64] {
        let mut options = UNCOMPRESSED.to_vec();
        options.push(("TileSize", V::U32(tile)));
        let file = encode(Heic, &picture, &options).unwrap();
        let decoder = open(Heic, &file).unwrap();
        // SAFETY: a plain call.
        let frame: IWICBitmapSource = unsafe { decoder.GetFrame(0) }.unwrap().cast().unwrap();
        for area in [
            rect(0, 0, 131, 10),
            rect(0, 10, 131, 67),
            rect(17, 5, 40, 30),
            rect(60, 60, 10, 10),
            rect(130, 76, 1, 1),
        ] {
            let pixels = read_rect(&frame, &area).unwrap();
            let mut expected = Vec::new();
            for row in area.Y..area.Y + area.Height {
                let start = row as usize * picture.stride() + area.X as usize * 4;
                expected.extend_from_slice(&picture.pixels[start..start + area.Width as usize * 4]);
            }
            assert!(pixels == expected, "{area:?} with tiles of {tile}");
        }
        assert!(read_rect(&frame, &rect(100, 0, 40, 10)).is_err());
    }
}

fn frames(count: u32) -> Vec<Picture> {
    (0..count)
        .map(|index| {
            let mut picture = Picture::test(P::Bgra32, 96, 64);
            let shift = picture.stride() * index as usize * 9;
            picture.pixels.rotate_left(shift);
            picture
        })
        .collect()
}

#[test]
fn sequence() {
    let frames = frames(3);
    let encoding = Encoding::new(Heic).unwrap();
    for (index, picture) in frames.iter().enumerate() {
        let mut options = UNCOMPRESSED.to_vec();
        options.push(("FrameDuration", V::U32(50 * (index as u32 + 1))));
        if index == 0 {
            options.push(("LoopCount", V::U32(2)));
        }
        encoding.write(picture, &options).unwrap();
    }
    let file = encoding.finish().unwrap();
    let decoder = open(Heic, &file).unwrap();
    // SAFETY: a plain call.
    assert_eq!(unsafe { decoder.GetFrameCount() }.unwrap(), 3);
    for index in [0, 1, 2, 0, 2, 1] {
        assert_eq!(decode_frame(Heic, &file, index).unwrap(), frames[index as usize], "frame {index}");
    }
    // SAFETY: a plain call.
    assert!(unsafe { decoder.GetFrame(3) }.is_err());
    // Through HEVC, whose pictures refer to each other
    let encoding = Encoding::new(Heic).unwrap();
    for picture in &frames {
        encoding.write(picture, &[("ImageQuality", V::F32(0.9)), ("FrameDuration", V::U32(40))]).unwrap();
    }
    let file = encoding.finish().unwrap();
    assert_eq!(&file[4..12], b"ftyphevc");
    for index in [2, 0, 1] {
        let decoded = decode_frame(Heic, &file, index).unwrap();
        let close = decoded.psnr(&frames[index as usize]);
        assert!(close > 33.0, "frame {index}: {close:.1} dB");
    }
}

#[test]
fn collection() {
    let pictures =
        [Picture::test(P::Bgra32, 96, 64), Picture::test(P::Gray8, 40, 90), Picture::test(P::Rgb48, 150, 20)];
    let encoding = Encoding::new(Heic).unwrap();
    for picture in &pictures {
        let mut options = UNCOMPRESSED.to_vec();
        options.push(("MultiFrameMode", V::U8(1)));
        encoding.write(picture, &options).unwrap();
    }
    let file = encoding.finish().unwrap();
    let decoder = open(Heic, &file).unwrap();
    // SAFETY: a plain call.
    assert_eq!(unsafe { decoder.GetFrameCount() }.unwrap(), 3);
    for (index, picture) in pictures.iter().enumerate().rev() {
        assert_eq!(decode_frame(Heic, &file, index as u32).unwrap(), *picture, "picture {index}");
    }
}

#[test]
fn a_rotated_picture_has_the_size_it_is_shown_at() {
    let picture = Picture::test(P::Bgr24, 120, 70);
    let mut options = UNCOMPRESSED.to_vec();
    options.push(("Orientation", V::U8(6)));
    let file = encode(Heic, &picture, &options).unwrap();
    let decoded = decode(Heic, &file).unwrap();
    assert_eq!((decoded.width, decoded.height), (70, 120));
    // A quarter turn clockwise brings the left edge to the top
    for (x, y) in [(0usize, 0usize), (69, 0), (0, 119), (33, 57)] {
        let turned = &decoded.pixels[y * decoded.stride() + x * 3..][..3];
        let original = &picture.pixels[(69 - x) * picture.stride() + y * 3..][..3];
        assert_eq!(turned, original, "({x}, {y})");
    }
}
