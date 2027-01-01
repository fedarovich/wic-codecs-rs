//! Files that are not what they should be: cut short, damaged, or not images at all. A codec runs inside the
//! programs of other people, so whatever a file holds, the answer is a picture or an error.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use wic_codecs_core::formats::Format;
use wic_codecs_core::{OptionValue as V, PixelFormat as P};
use wic_codecs_tests::{Encoding, Picture, available, encode, open, quick, read_rect, rect};
use windows::Win32::Graphics::Imaging::{IWICBitmapDecoder, IWICBitmapSource, IWICMetadataBlockReader};
use windows_core::{HRESULT, Interface};

/// The largest picture a damaged file may claim to hold and still be decoded by the test.
const MOST_PIXELS: u64 = 1 << 22;

/// Numbers that look random and are the same in every run.
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit.max(1) as u64) as usize
    }
}

/// Does with a file what an application does with a picture: everything a decoder offers is asked for, and
/// whatever fails is let fail. Returns the error the file was refused with, if it was.
fn read_everything(format: &Format, file: &[u8]) -> Result<u32, HRESULT> {
    let decoder: IWICBitmapDecoder = open(format.id, file).map_err(|error| error.code())?;
    let mut decoded = 0;
    // SAFETY: plain calls; the buffers have the sizes passed.
    unsafe {
        let count = decoder.GetFrameCount().map_err(|error| error.code())?;
        let _ = decoder.GetMetadataQueryReader();
        for index in 0..count.min(4) {
            let Ok(frame) = decoder.GetFrame(index) else { continue };
            let (mut width, mut height) = (0, 0);
            frame.GetSize(&mut width, &mut height).map_err(|error| error.code())?;
            assert!(width > 0 && height > 0, "{}: a frame without a size", format.key);
            let _ = frame.GetThumbnail();
            let _ = frame.GetMetadataQueryReader();
            let _ = frame.GetColorContexts(&mut [], &mut 0);
            if let Ok(blocks) = frame.cast::<IWICMetadataBlockReader>() {
                let _ = blocks.GetCount();
            }
            if u64::from(width) * u64::from(height) > MOST_PIXELS {
                // The claim is believed as far as a corner of the picture
                let _ = read_rect(&frame.cast().unwrap(), &rect(0, 0, 16, 16));
                continue;
            }
            let source: IWICBitmapSource = frame.cast().unwrap();
            if read_rect(&source, &rect(0, 0, width as i32, height as i32)).is_ok() {
                decoded += 1;
            }
            // And a part, which some formats reach another way
            let _ = read_rect(&source, &rect(width as i32 / 2, height as i32 / 2, 1, 1));
        }
    }
    Ok(decoded)
}

/// The files the tests damage: a picture of each format, and an animation of those that have them.
fn samples() -> Vec<(&'static Format, Vec<u8>)> {
    let mut samples = Vec::new();
    for format in available() {
        let options = quick(format.id);
        samples.push((format, encode(format.id, &Picture::test(P::Bgra32, 160, 120), &options).unwrap()));
        let lossless = [options.clone(), vec![("Lossless", V::Bool(true))]].concat();
        if format.lossless {
            samples.push((format, encode(format.id, &Picture::test(P::Bgr24, 96, 64), &lossless).unwrap()));
        }
        if format.animation {
            let encoding = Encoding::new(format.id).unwrap();
            for index in 0..3usize {
                let mut picture = Picture::test(P::Bgra32, 96, 64);
                let shift = picture.stride() * index * 9;
                picture.pixels.rotate_left(shift);
                encoding.write(&picture, &options).unwrap();
            }
            samples.push((format, encoding.finish().unwrap()));
        }
    }
    samples
}

#[test]
fn files_cut_short_are_refused_or_read_as_far_as_they_go() {
    for (format, file) in samples() {
        assert!(read_everything(format, &file).unwrap() >= 1, "{}", format.key);
        let length = file.len();
        let mut cuts: Vec<usize> = (0..64.min(length)).collect();
        cuts.extend((1..32).map(|part| length * part / 32));
        cuts.extend((1..16.min(length)).map(|short| length - short));
        // Refused when opened, opened without pixels to be had, and read
        let mut outcomes = [0, 0, 0];
        for cut in cuts {
            let outcome = read_everything(format, &file[..cut]);
            if let Err(code) = outcome {
                assert!(code.is_err(), "{}: cut at {cut}, refused with a success", format.key);
            }
            // A file may say its size in its first few bytes, but those are not a picture; further on, a
            // format may show what it has
            assert!(cut >= 16 || outcome.unwrap_or(0) == 0, "{}: {cut} bytes are a picture", format.key);
            outcomes[match outcome {
                Err(_) => 0,
                Ok(0) => 1,
                Ok(_) => 2,
            }] += 1;
        }
        let [refused, empty, read] = outcomes;
        eprintln!("{}: {length} bytes: {refused} refused, {empty} without pixels, {read} read", format.key);
        assert!(refused + empty >= 16, "{}", format.key);
    }
}

#[test]
fn damaged_files_are_refused_or_read() {
    let mut numbers = Numbers(0x2545_F491_4F6C_DD1D);
    for (format, file) in samples() {
        let mut outcomes = [0, 0, 0];
        for round in 0..300 {
            let mut damaged = file.clone();
            // Half of the damage is to the beginning, where what is said is said about the whole file
            let reach = if round % 2 == 0 { damaged.len().min(512) } else { damaged.len() };
            match round % 5 {
                // A run of bytes is overwritten
                0 => {
                    let start = numbers.below(reach);
                    let end = (start + 1 + numbers.below(16)).min(damaged.len());
                    let value = numbers.next() as u8;
                    damaged[start..end].fill(value);
                }
                // A number becomes very large or very small
                1 => {
                    let start = numbers.below(reach.saturating_sub(4));
                    let value = [0xFF, 0x00, 0x7F, 0x80][numbers.below(4)];
                    let end = (start + 4).min(damaged.len());
                    damaged[start..end].fill(value);
                }
                // A piece goes missing
                2 => {
                    let start = numbers.below(reach);
                    let end = (start + 1 + numbers.below(64)).min(damaged.len());
                    damaged.drain(start..end);
                }
                // A piece is there twice
                3 => {
                    let start = numbers.below(reach);
                    let end = (start + 1 + numbers.below(64)).min(damaged.len());
                    let piece = damaged[start..end].to_vec();
                    damaged.splice(start..start, piece);
                }
                // Single bits flip
                _ => {
                    for _ in 0..1 + numbers.below(4) {
                        let at = numbers.below(reach);
                        damaged[at] ^= 1 << numbers.below(8);
                    }
                }
            }
            let outcome = read_everything(format, &damaged);
            if let Err(code) = outcome {
                assert!(code.is_err(), "{}: round {round} refused with a success", format.key);
            }
            outcomes[match outcome {
                Err(_) => 0,
                Ok(0) => 1,
                Ok(_) => 2,
            }] += 1;
        }
        let [refused, empty, read] = outcomes;
        eprintln!(
            "{}: {} bytes: {refused} refused, {empty} without pixels, {read} read",
            format.key,
            file.len()
        );
    }
}

#[test]
fn what_is_no_image_is_refused() {
    let mut numbers = Numbers(0x9E37_79B9_7F4A_7C15);
    let noise: Vec<u8> = (0..4096).map(|_| numbers.next() as u8).collect();
    let samples = samples();
    for format in available() {
        let key = format.key;
        for junk in [&[][..], &[0][..], &[0; 4096][..], &[0xFF; 4096][..], &noise[..], b"<html></html>"] {
            assert!(read_everything(format, junk).is_err(), "{key} reads {} bytes of nothing", junk.len());
        }
        // The first bytes of a real file, and then nothing that belongs to it
        for (_, file) in samples.iter().filter(|(of, _)| of.id == format.id) {
            for kept in [12, 16, 32, 64, 128] {
                let mut started = file[..kept.min(file.len())].to_vec();
                started.extend_from_slice(&noise);
                let _ = read_everything(format, &started);
                started.truncate(kept);
                started.extend_from_slice(&[0; 4096]);
                let _ = read_everything(format, &started);
            }
        }
    }
}
