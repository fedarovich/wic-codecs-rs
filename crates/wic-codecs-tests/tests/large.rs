//! Large images: what the codecs need in memory to write and to read one.
//!
//! The picture comes from a source that makes its rows as they are asked for, and is read back in bands, so
//! the test holds no picture: what the process commits meanwhile is what the codec needs, plus the file, which
//! the test keeps in memory. Everything is in one test, because what is measured is the whole process.
//!
//! The formats fall into two kinds. JPEG, JPEG XR when writing and JPEG 2000 in tiles go through a picture a
//! few rows at a time and need the same memory however large it is. The libraries of the others hold the
//! whole picture, some of them several times over.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use std::time::Instant;

use wic_codecs_core::OptionValue as V;
use wic_codecs_core::formats::FormatId;
use wic_codecs_tests::{Stripes, encode_source, measure_memory, read_stripes_in_bands};

const MB: u64 = 1 << 20;

/// The most memory an operation may take: so many times the pixels of the picture, and so much on top.
#[derive(Copy, Clone)]
struct Ceiling {
    pictures: f64,
    fixed: u64,
}

impl Ceiling {
    /// The memory of a codec that goes through the picture without holding it.
    const fn flat(megabytes: u64) -> Self {
        Self { pictures: 0.0, fixed: megabytes * MB }
    }

    /// The memory of a codec that holds the picture, maybe more than once.
    const fn pictures(pictures: f64, megabytes: u64) -> Self {
        Self { pictures, fixed: megabytes * MB }
    }

    fn bytes(self, pixels: u64) -> u64 {
        (self.pictures * pixels as f64) as u64 + self.fixed
    }
}

struct Case {
    id: FormatId,
    side: u32,
    options: Vec<(&'static str, V)>,
    writing: Ceiling,
    reading: Ceiling,
}

#[test]
fn large_images_stay_within_their_memory() {
    let mut cases = vec![
        // Rows go in and out as they come
        Case {
            id: FormatId::Jpeg,
            side: 16384,
            options: vec![("ImageQuality", V::F32(0.5))],
            writing: Ceiling::flat(128),
            reading: Ceiling::flat(128),
        },
        // Written in rows of macroblocks; read whole, and kept for the bands that follow the first
        Case {
            id: FormatId::JpegXr,
            side: 8192,
            options: vec![],
            writing: Ceiling::flat(96),
            reading: Ceiling::pictures(1.5, 64),
        },
        // A tile at a time, both ways
        Case {
            id: FormatId::Jpeg2000,
            side: 8192,
            options: vec![("TileWidth", V::I32(1024)), ("TileHeight", V::I32(1024))],
            writing: Ceiling::flat(128),
            reading: Ceiling::flat(128),
        },
        // The frame is kept until the library asks for its parts, which it then codes group by group
        Case {
            id: FormatId::JpegXl,
            side: 4096,
            options: vec![("Effort", V::I32(1))],
            writing: Ceiling::pictures(1.5, 448),
            reading: Ceiling::pictures(3.0, 64),
        },
        Case {
            id: FormatId::WebP,
            side: 4096,
            options: vec![("Method", V::I32(0))],
            writing: Ceiling::pictures(2.5, 64),
            reading: Ceiling::pictures(1.5, 64),
        },
        // The AV1 encoder keeps a great deal about every block of the picture
        Case {
            id: FormatId::Avif,
            side: 4096,
            options: vec![("Speed", V::I32(10))],
            writing: Ceiling::pictures(16.0, 128),
            reading: Ceiling::pictures(2.0, 64),
        },
    ];
    if cfg!(feature = "heic") {
        cases.push(Case {
            id: FormatId::Heic,
            side: 4096,
            options: vec![],
            writing: Ceiling::pictures(4.5, 128),
            reading: Ceiling::pictures(2.5, 64),
        });
    }
    let mut failures = Vec::new();
    for Case { id, side, options, writing, reading } in cases {
        let pixels = u64::from(side) * u64::from(side) * 3;
        let source = Stripes::source(side, side);
        let started = Instant::now();
        let (file, written) = measure_memory(|| encode_source(id, &source, &options).unwrap());
        let wrote = started.elapsed();
        drop(source);

        let stripes = Stripes::new(side, side);
        let started = Instant::now();
        let (worst, read) = measure_memory(|| read_stripes_in_bands(id, &file, &stripes).unwrap());
        eprintln!(
            "{id:?} {side}x{side}, {} MB of pixels in a file of {} KB: written with {} MB in {:.1} s, read with {} MB in {:.1} s",
            pixels / MB,
            file.len() >> 10,
            written / MB,
            wrote.as_secs_f64(),
            read / MB,
            started.elapsed().as_secs_f64(),
        );
        assert!(worst < 48, "{id:?}: a pixel is off by {worst}");
        for (what, used, ceiling) in [("writing", written, writing), ("reading", read, reading)] {
            if used > ceiling.bytes(pixels) {
                failures.push(format!(
                    "{id:?}: {what} took {} MB, more than the {} MB it should",
                    used / MB,
                    ceiling.bytes(pixels) / MB
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
