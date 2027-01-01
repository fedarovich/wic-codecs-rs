//! The memory limit: with `WICCODECSRS_MEMORY_LIMIT_MB` set, a picture that needs more is refused with an
//! error, or read and written a slower way that needs less, and the process lives on either way.
//!
//! The settings are read once in the life of a process, so the test runs itself again as a process of its
//! own, with the limit in its environment, on files it wrote without the limit.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use std::path::PathBuf;
use std::process::Command;

use wic_codecs_core::formats::FormatId;
use wic_codecs_tests::{Stripes, available, encode_source, measure_memory, quick, read_stripes_in_bands};
use windows::Win32::Foundation::{
    E_OUTOFMEMORY, WINCODEC_ERR_IMAGESIZEOUTOFRANGE as IMAGE_SIZE_OUT_OF_RANGE,
};

/// Where the process without the limit leaves the files for the one with it.
const FILES_VARIABLE: &str = "WICCODECSRS_TEST_LIMIT_FILES";
const LIMIT_VARIABLE: &str = "WICCODECSRS_MEMORY_LIMIT_MB";
const LIMIT_MB: u64 = 16;
/// A picture of 48 MB: three times the limit.
const SIDE: u32 = 4096;

fn path(directory: &std::path::Path, id: FormatId) -> PathBuf {
    directory.join(format!("{id:?}.bin"))
}

#[test]
fn a_memory_limit_is_kept_or_the_picture_refused() {
    if std::env::var_os(LIMIT_VARIABLE).is_some() {
        eprintln!("{LIMIT_VARIABLE} is set already: this test sets it itself, and is skipped");
        return;
    }
    let directory = std::env::temp_dir().join(format!("wiccodecsrs-limits-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let source = Stripes::source(SIDE, SIDE);
    for format in available() {
        let file = encode_source(format.id, &source, &quick(format.id)).unwrap();
        std::fs::write(path(&directory, format.id), file).unwrap();
    }
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "under_the_limit", "--ignored", "--no-capture", "--test-threads=1"])
        .env(LIMIT_VARIABLE, LIMIT_MB.to_string())
        .env(FILES_VARIABLE, &directory)
        .output();
    let _ = std::fs::remove_dir_all(&directory);
    let child = child.unwrap();
    let report = String::from_utf8_lossy(&child.stderr);
    eprint!("{report}");
    assert!(child.status.success(), "the process with the limit ended with {}", child.status);
    // The process did run the test, and every format had its turn
    for format in available() {
        assert!(report.contains(&format!("{}: read", format.key)), "{} had no turn", format.key);
    }
}

fn outcome(result: &windows_core::Result<u32>, memory: u64) -> String {
    match result {
        Ok(_) => format!("with {} MB", memory >> 20),
        Err(error) => format!("refused ({:#010X})", error.code().0),
    }
}

/// The part of the test that runs in the process with the limit; on its own it has nothing to do.
#[test]
#[ignore = "run by a_memory_limit_is_kept_or_the_picture_refused, in a process with a memory limit"]
fn under_the_limit() {
    let Some(directory) = std::env::var_os(FILES_VARIABLE).map(PathBuf::from) else { return };
    assert_eq!(std::env::var(LIMIT_VARIABLE).unwrap(), LIMIT_MB.to_string());
    let stripes = Stripes::new(SIDE, SIDE);
    let source = Stripes::source(SIDE, SIDE);
    let pixels = u64::from(SIDE) * u64::from(SIDE) * 3;
    for format in available() {
        let key = format.key;
        let file = std::fs::read(path(&directory, format.id)).unwrap();
        let (read, reading) = measure_memory(|| read_stripes_in_bands(format.id, &file, &stripes));
        let (written, writing) = measure_memory(|| {
            encode_source(format.id, &source, &quick(format.id)).map(|file| file.len() as u32)
        });
        eprintln!("{key}: read {}, written {}", outcome(&read, reading), outcome(&written, writing));
        for (what, result) in [("read", &read), ("written", &written)] {
            match result {
                Ok(worst) if what == "read" => assert!(*worst < 48, "{key}: a pixel is off by {worst}"),
                Ok(_) => {}
                // A picture too large for the limit is said to be just that
                Err(error) => assert!(
                    [E_OUTOFMEMORY, IMAGE_SIZE_OUT_OF_RANGE].contains(&error.code()),
                    "{key}: {what} failed with {error}"
                ),
            }
        }
        // JPEG needs no more than a few rows at a time, whatever the limit
        if format.id == FormatId::Jpeg {
            assert!(read.is_ok() && written.is_ok(), "{key}");
            assert!(reading < pixels / 2 && writing < pixels / 2, "{key}");
        }
        // Reading a picture whole, into memory that is the caller's, is no matter of the limit for a format
        // whose library gives the pixels as it decodes them
        if matches!(format.id, FormatId::Jpeg | FormatId::JpegXr | FormatId::Jpeg2000) {
            let decoded = wic_codecs_tests::decode(format.id, &file);
            assert!(decoded.is_ok(), "{key}: {:?}", decoded.err());
        }
    }
}
