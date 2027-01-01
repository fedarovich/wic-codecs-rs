//! The benchmarks: encoding, decoding and reduced decoding of every format, lossy and lossless, with the codec
//! of this project, the codec of Windows and the codec of WicCodecsSharp.
//!
//! ```text
//! cargo bench -p wic-codecs-bench                    # everything
//! cargo bench -p wic-codecs-bench -- decode/Jpeg     # what the name contains
//! ```
//!
//! A benchmark is named `<operation>/<Format>-<mode>-<codec>/<side>`. Environment variables narrow a run:
//!
//! | Variable | Meaning |
//! |---|---|
//! | `WICCODECSRS_BENCH_SIZES` | The sides of the square pictures, such as `256,1024`. Default: 256, 1024 and 4096. |
//! | `WICCODECSRS_BENCH_FORMATS` | The keys of the formats, such as `Jpeg,Avif`. Default: all. |
//! | `WICCODECSRS_BENCH_CODECS` | The codecs: `codec`, `windows`, `sharp`. Default: all. |
//! | `WICCODECSSHARP_NATIVE_DLL` | The DLL of WicCodecsSharp, in place of the one `cargo xtask bench-fetch` gets. |
//! | `WICCODECSRS_DLL` | A built DLL of this project to measure, in place of the code linked into the benchmark. |
//! What the times do not say (the sizes of
//! the files the encoders write, how far those are from the picture, and the memory the codecs take) is
//! recorded in `target/wic-codecs-bench/records.json`; `cargo xtask bench-report` makes the tables of the
//! README from both.

#![allow(clippy::unwrap_used, reason = "a benchmark fails by panicking")]
#![allow(missing_docs, reason = "the macros of criterion make items without")]

use std::hint::black_box;
use std::time::Duration;

use criterion::{BenchmarkId, Criterion, SamplingMode, criterion_group, criterion_main};
use wic_codecs_bench::{
    Codec, Mode, Pixels, Record, decode, decoder, distance, encode, encode_file, encoder, prepare, sample,
    save, sharp_path, sizes, thumbnail,
};
use wic_codecs_core::formats::Format;
use wic_codecs_tests::{Picture, available, measure_memory, stream};

/// One format in one mode at one size.
struct Case {
    format: &'static Format,
    mode: Mode,
    size: u32,
    /// What each codec that writes the format this way is given to write.
    writers: Vec<(Codec, Pixels)>,
    /// The file the decoders read.
    file: Vec<u8>,
    /// The codecs that read the file.
    readers: Vec<Codec>,
}

impl Case {
    fn name(&self, codec: Codec) -> String {
        format!("{}-{}-{}", self.format.key, self.mode.name(), codec.name())
    }
}

/// Rows long enough for any pixel format a decoder may choose.
fn buffer(size: u32) -> Vec<u8> {
    vec![0u8; size as usize * size as usize * 16]
}

fn reads(codec: Codec, format: &Format, file: &[u8], size: u32, pixels: &mut [u8]) -> bool {
    decoder(codec, format).is_some_and(|decoder| decode(&decoder, &stream(file), size, pixels).is_ok())
}

/// Writes the files of one case with every codec that can, checks them, and chooses the file to decode.
fn case(format: &'static Format, mode: Mode, picture: &Picture, records: &mut Vec<Record>) -> Case {
    let size = picture.width;
    let mut pixels = buffer(size);
    let name = |codec: Codec| format!("{} {} {size} of {}", format.key, mode.name(), codec.name());

    // (codec, what it is given, its file, how far the file is from the picture, the memory it took)
    let mut written = Vec::new();
    for codec in Codec::measured() {
        let Some(prepared) = prepare(codec, format, picture, mode) else { continue };
        // Once to have the pools and tables of the library, once to see what the work itself takes
        if encode_file(codec, format, &prepared, mode).is_none() {
            eprintln!("{}: the encoder does not write the picture", name(codec));
            continue;
        }
        let (file, peak) = measure_memory(|| encode_file(codec, format, &prepared, mode).unwrap());
        // A file counts when the codec of this project reads it or, failing that, the codec that wrote it
        let psnr = [Codec::Ours, codec]
            .into_iter()
            .find_map(|reader| distance(&decoder(reader, format)?, &file, picture));
        let Some(psnr) = psnr else {
            eprintln!("{}: no decoder reads the file, which is left out", name(codec));
            continue;
        };
        written.push((codec, prepared, file, psnr, peak));
    }

    // The decoders read one file: the one most of them read, of this project if that is one of them
    let chosen = written
        .iter()
        .max_by_key(|(_, _, file, ..)| {
            Codec::measured().filter(|reader| reads(*reader, format, file, size, &mut pixels)).count()
        })
        .unwrap_or_else(|| panic!("{} cannot be written {}", format.key, mode.name()));
    let (decoded, file) = (chosen.0, chosen.2.clone());
    let mut readers = Vec::new();
    for codec in Codec::measured() {
        if decoder(codec, format).is_none() {
            continue;
        }
        if !reads(codec, format, &file, size, &mut pixels) {
            eprintln!("{}: the decoder does not read the file of {}", name(codec), decoded.name());
            continue;
        }
        let (_, peak) = measure_memory(|| reads(codec, format, &file, size, &mut pixels));
        readers.push((codec, peak));
    }

    for codec in Codec::measured() {
        let writer = written.iter().find(|(writer, ..)| *writer == codec);
        let reader = readers.iter().find(|(reader, _)| *reader == codec);
        if writer.is_none() && reader.is_none() {
            continue;
        }
        records.push(Record {
            format: format.key,
            mode,
            codec,
            size,
            bytes: writer.map(|(_, _, file, ..)| file.len()),
            psnr: writer.map(|(_, _, _, psnr, _)| *psnr),
            encode_peak: writer.map(|(.., peak)| *peak),
            decode_peak: reader.map(|(_, peak)| *peak),
            decoded,
        });
    }
    Case {
        format,
        mode,
        size,
        writers: written.into_iter().map(|(codec, prepared, ..)| (codec, prepared)).collect(),
        file,
        readers: readers.into_iter().map(|(codec, _)| codec).collect(),
    }
}

/// Writes every file once, before anything is measured, and records what the times do not say.
fn cases() -> Vec<Case> {
    match sharp_path() {
        Some(path) => eprintln!("WicCodecsSharp: {}", path.display()),
        None => eprintln!(
            "WicCodecsSharp is not here, and is not measured: name its DLL in {}, or get its release with `cargo xtask bench-fetch`",
            wic_codecs_bench::SHARP_VARIABLE
        ),
    }
    let mut cases = Vec::new();
    let mut records = Vec::new();
    for size in sizes() {
        let picture = sample(size);
        for format in available().filter(|format| wic_codecs_bench::selected(format)) {
            for mode in Mode::of(format) {
                cases.push(case(format, mode, &picture, &mut records));
            }
        }
    }
    let path = save(&records).unwrap();
    wic_codecs_bench::note_sharp().unwrap();
    eprintln!("the sizes of the files and the memory are in {}", path.display());
    cases
}

fn configure(group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>) {
    // An encoder may take seconds for a picture: each is run as often as the time allows, ten times at least
    group.sampling_mode(SamplingMode::Flat);
    group.sample_size(10);
    group.warm_up_time(Duration::from_millis(500));
    group.measurement_time(Duration::from_secs(3));
}

fn benchmarks(criterion: &mut Criterion) {
    wic_codecs_tests::init();
    let cases = cases();

    let mut group = criterion.benchmark_group("encode");
    configure(&mut group);
    for case in &cases {
        for (codec, pixels) in &case.writers {
            group.bench_with_input(
                BenchmarkId::new(case.name(*codec), case.size),
                pixels,
                |bencher, pixels| {
                    bencher.iter(|| {
                        let encoder = encoder(*codec, case.format).unwrap();
                        black_box(encode(&encoder, pixels, case.mode).unwrap())
                    });
                },
            );
        }
    }
    group.finish();

    let mut group = criterion.benchmark_group("decode");
    configure(&mut group);
    for case in &cases {
        let file = stream(&case.file);
        let mut pixels = buffer(case.size);
        for codec in &case.readers {
            group.bench_function(BenchmarkId::new(case.name(*codec), case.size), |bencher| {
                bencher.iter(|| {
                    let decoder = decoder(*codec, case.format).unwrap();
                    decode(&decoder, &file, case.size, &mut pixels).unwrap()
                });
            });
        }
    }
    group.finish();

    // A picture that is no larger than its thumbnail is not reduced
    let mut group = criterion.benchmark_group("thumbnail");
    configure(&mut group);
    for case in cases.iter().filter(|case| case.size > wic_codecs_bench::THUMBNAIL) {
        let file = stream(&case.file);
        let mut pixels = buffer(case.size);
        for codec in &case.readers {
            let first = decoder(*codec, case.format).unwrap();
            if let Err(error) = thumbnail(&first, &file, case.size, &mut pixels) {
                eprintln!("{} {}: no thumbnail: {error}", case.name(*codec), case.size);
                continue;
            }
            group.bench_function(BenchmarkId::new(case.name(*codec), case.size), |bencher| {
                bencher.iter(|| {
                    let decoder = decoder(*codec, case.format).unwrap();
                    thumbnail(&decoder, &file, case.size, &mut pixels).unwrap();
                });
            });
        }
    }
    group.finish();
}

criterion_group!(codecs, benchmarks);
criterion_main!(codecs);
