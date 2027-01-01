//! The benchmarks: getting the release of WicCodecsSharp they compare with, and making the tables of the README
//! from what they measured.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::Args;
use wic_codecs_core::formats::{self, Format};

use crate::Arch;
use crate::util::{TaskResult, capture, repo_root, run};

/// Where the releases of WicCodecsSharp are.
const RELEASES: &str = "https://github.com/fedarovich/wic-codecs-sharp/releases";

/// The lines of the README the tables stand between.
const MARKERS: (&str, &str) = ("<!-- benchmarks:begin -->", "<!-- benchmarks:end -->");

/// The side of the reduced pictures of the thumbnail benchmark.
const THUMBNAIL: u32 = 256;

/// Arguments of `cargo xtask bench-fetch`.
#[derive(Args)]
pub(crate) struct FetchArgs {
    /// The release to get, such as `v0.9.1`; the latest one by default.
    #[arg(long)]
    tag: Option<String>,
    /// The architecture of the DLL; that of this machine by default.
    #[arg(long, value_enum)]
    arch: Option<Arch>,
    /// Gets the flavor without HEIC.
    #[arg(long)]
    no_heic: bool,
}

/// Arguments of `cargo xtask bench-report`.
#[derive(Args)]
pub(crate) struct ReportArgs {
    /// Puts the tables into README.md too, between the two lines that mark their place.
    #[arg(long)]
    readme: bool,
}

/// Gets the installer of a release of WicCodecsSharp, checks it against the checksums of the release, and
/// unpacks its DLLs, without installing anything, to where the benchmarks look for them.
pub(crate) fn fetch(args: &FetchArgs) -> TaskResult {
    let arch = args.arch.unwrap_or_else(Arch::host);
    let root = repo_root().join("target").join("wic-codecs-sharp");
    let downloads = root.join("download");
    std::fs::create_dir_all(&downloads)?;

    let tag = match &args.tag {
        Some(tag) => tag.clone(),
        None => {
            // The page of the latest release redirects to the page of its tag
            let latest = format!("{RELEASES}/latest");
            let url =
                capture(Command::new("curl").args(["-sSL", "-o", "NUL", "-w", "%{url_effective}", &latest]))?;
            let (_, tag) = url.rsplit_once("/tag/").ok_or("WicCodecsSharp has no published release")?;
            tag.to_owned()
        }
    };
    let flavor = if args.no_heic { "NoHeic-" } else { "" };
    let name = format!("WicCodecsSharp-{flavor}{}-{}.msi", tag.trim_start_matches('v'), arch.name());
    let (installer, sums) = (downloads.join(&name), downloads.join("SHA256SUMS.txt"));
    for (file, path) in [(name.as_str(), &installer), ("SHA256SUMS.txt", &sums)] {
        let url = format!("{RELEASES}/download/{tag}/{file}");
        run(Command::new("curl").args(["-fsSL", "-o"]).arg(path).arg(&url))?;
    }

    let expected = std::fs::read_to_string(&sums)?
        .lines()
        .find_map(|line| line.trim().strip_suffix(name.as_str()).map(|hash| hash.trim().to_lowercase()))
        .ok_or_else(|| format!("the checksums of {tag} do not list {name}"))?;
    let hashed = capture(Command::new("certutil").arg("-hashfile").arg(&installer).arg("SHA256"))?;
    let actual = hashed.lines().nth(1).unwrap_or_default().replace(' ', "").to_lowercase();
    if actual != expected {
        return Err(format!("{name} has the SHA-256 {actual}, and the release says {expected}").into());
    }

    // An administrative installation only copies the files out
    let unpacked = root.join("extract").join(arch.name());
    if unpacked.exists() {
        std::fs::remove_dir_all(&unpacked)?;
    }
    let mut target = std::ffi::OsString::from("TARGETDIR=");
    target.push(&unpacked);
    run(Command::new("msiexec").arg("/a").arg(&installer).arg("/qn").arg(target))?;

    // The DLL for this architecture lies above the ones for the others
    let mut found = Vec::new();
    find(&unpacked, "WicCodecsSharp.dll", &mut found)?;
    let dll = found
        .into_iter()
        .min_by_key(|path| path.components().count())
        .ok_or_else(|| format!("{name} holds no WicCodecsSharp.dll"))?;
    let destination = root.join(arch.name());
    std::fs::create_dir_all(&destination)?;
    for entry in std::fs::read_dir(dll.parent().ok_or("the DLL has no directory")?)? {
        let path = entry?.path();
        if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("dll")) {
            std::fs::copy(&path, destination.join(path.file_name().ok_or("a file without a name")?))?;
        }
    }
    std::fs::write(destination.join("version.txt"), &tag)?;
    println!("WicCodecsSharp {tag} ({}) is in {}", arch.name(), destination.display());
    Ok(())
}

fn find(directory: &Path, name: &str, found: &mut Vec<PathBuf>) -> TaskResult {
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            find(&path, name, found)?;
        } else if path.file_name().is_some_and(|file| file.eq_ignore_ascii_case(name)) {
            found.push(path);
        }
    }
    Ok(())
}

/// What one codec did with one format in one mode at one size: a line of `records.json`.
struct Record {
    format: String,
    mode: String,
    codec: String,
    size: u32,
    bytes: Option<u64>,
    exact: bool,
    psnr: Option<f64>,
    encode_peak: Option<u64>,
    decode_peak: Option<u64>,
    decoded: String,
}

impl Record {
    fn parse(line: &str) -> Option<Self> {
        fn field<'a>(line: &'a str, name: &str) -> Option<&'a str> {
            let rest = &line[line.find(&format!("\"{name}\":"))? + name.len() + 3..];
            match rest.strip_prefix('"') {
                Some(text) => Some(&text[..text.find('"')?]),
                None => Some(rest[..rest.find([',', '}'])?].trim()),
            }
        }
        Some(Self {
            format: field(line, "format")?.to_owned(),
            mode: field(line, "mode")?.to_owned(),
            codec: field(line, "codec")?.to_owned(),
            size: field(line, "size")?.parse().ok()?,
            bytes: field(line, "bytes")?.parse().ok(),
            exact: field(line, "exact")? == "true",
            psnr: field(line, "psnr")?.parse().ok(),
            encode_peak: field(line, "encode_peak")?.parse().ok(),
            decode_peak: field(line, "decode_peak")?.parse().ok(),
            decoded: field(line, "decoded")?.to_owned(),
        })
    }
}

/// An operation that is timed.
#[derive(Copy, Clone, Eq, PartialEq)]
enum Operation {
    Encode,
    Decode,
    Thumbnail,
}

impl Operation {
    fn name(self) -> &'static str {
        match self {
            Operation::Encode => "encode",
            Operation::Decode => "decode",
            Operation::Thumbnail => "thumbnail",
        }
    }
}

/// Everything the benchmarks left behind.
struct Results {
    records: Vec<Record>,
    criterion: PathBuf,
    sizes: Vec<u32>,
}

/// A format in a mode: a row of a table.
type Row = (&'static Format, &'static str);

impl Results {
    fn record(&self, (format, mode): Row, codec: &str, size: u32) -> Option<&Record> {
        self.records.iter().find(|record| {
            record.format == format.key && record.mode == mode && record.codec == codec && record.size == size
        })
    }

    /// The mean time of an operation in nanoseconds, if the last run of the benchmarks measured it.
    fn time(&self, operation: Operation, row: Row, codec: &str, size: u32) -> Option<f64> {
        let record = self.record(row, codec, size)?;
        match operation {
            Operation::Encode => record.bytes.map(drop)?,
            Operation::Decode => record.decode_peak.map(drop)?,
            Operation::Thumbnail => record.decode_peak.filter(|_| size > THUMBNAIL).map(drop)?,
        }
        let name = format!("{}-{}-{codec}", row.0.key, row.1).to_lowercase();
        let path = self
            .criterion
            .join(operation.name())
            .join(name)
            .join(size.to_string())
            .join("new/estimates.json");
        let text = std::fs::read_to_string(path).ok()?;
        let mean = &text[text.find("\"mean\"")?..];
        let value = &mean[mean.find("\"point_estimate\":")? + 17..];
        value[..value.find([',', '}'])?].trim().parse().ok()
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for format in formats::all() {
            for mode in ["lossy", "lossless"] {
                if self.records.iter().any(|record| record.format == format.key && record.mode == mode) {
                    rows.push((format, mode));
                }
            }
        }
        rows
    }

    /// The sizes an operation is measured at.
    fn sizes(&self, operation: Option<Operation>) -> Vec<u32> {
        let least = if operation == Some(Operation::Thumbnail) { THUMBNAIL + 1 } else { 0 };
        self.sizes.iter().copied().filter(|size| *size >= least).collect()
    }

    /// The table of one operation of the codecs of this project.
    fn alone(&self, out: &mut String, operation: Operation) {
        let sizes = self.sizes(Some(operation));
        let cells = |row: Row| -> Vec<String> {
            sizes
                .iter()
                .map(|size| self.time(operation, row, "codec", *size).map_or(dash(), time_text))
                .collect()
        };
        table(
            out,
            "Format",
            &sizes.iter().map(|size| format!("{size}²")).collect::<Vec<_>>(),
            &self.rows(),
            cells,
        );
    }

    /// The table of the files the codecs of this project write.
    fn files(&self, out: &mut String) {
        let sizes = self.sizes(None);
        let cells = |row: Row| -> Vec<String> {
            sizes
                .iter()
                .map(|size| self.record(row, "codec", *size).and_then(file_text).unwrap_or_else(dash))
                .collect()
        };
        table(
            out,
            "Format",
            &sizes.iter().map(|size| format!("{size}²")).collect::<Vec<_>>(),
            &self.rows(),
            cells,
        );
    }

    /// The table of the memory the codecs of this project take for the largest picture.
    fn memory(&self, out: &mut String, size: u32) {
        let megabytes =
            |bytes: Option<u64>| bytes.map_or(dash(), |bytes| format!("{} MB", bytes.div_ceil(1 << 20)));
        let cells = |row: Row| -> Vec<String> {
            let record = self.record(row, "codec", size);
            vec![
                megabytes(record.and_then(|record| record.encode_peak)),
                megabytes(record.and_then(|record| record.decode_peak)),
            ]
        };
        table(out, "Format", &["Encoding".to_owned(), "Decoding".to_owned()], &self.rows(), cells);
    }

    /// The tables that set the codecs of this project against those of another, and whether there were any.
    fn against(&self, out: &mut String, rival: &str, title: &str) -> bool {
        let mut any = false;
        for (heading, operation) in [
            ("Decoding", Some(Operation::Decode)),
            ("Encoding", Some(Operation::Encode)),
            ("The files they write", None),
            ("Thumbnails", Some(Operation::Thumbnail)),
        ] {
            let sizes = self.sizes(operation);
            let pair = |row: Row, size: u32| -> (Option<String>, Option<String>) {
                match operation {
                    Some(operation) => {
                        let theirs = self.time(operation, row, rival, size);
                        let ours = self.time(operation, row, "codec", size);
                        let ratio = theirs.zip(ours).map(|(theirs, ours)| ours / theirs);
                        (theirs.map(time_text), ours.map(|ours| with_ratio(time_text(ours), ratio)))
                    }
                    None => {
                        let theirs = self.record(row, rival, size).filter(|record| record.bytes.is_some());
                        let ours = self.record(row, "codec", size).filter(|record| record.bytes.is_some());
                        let ratio = theirs
                            .zip(ours)
                            .and_then(|(theirs, ours)| Some(ours.bytes? as f64 / theirs.bytes? as f64));
                        (
                            theirs.and_then(file_text),
                            ours.and_then(file_text).map(|ours| with_ratio(ours, ratio)),
                        )
                    }
                }
            };
            let rows: Vec<Row> = self
                .rows()
                .into_iter()
                .filter(|row| sizes.iter().any(|size| matches!(pair(*row, *size), (Some(_), Some(_)))))
                .collect();
            if rows.is_empty() {
                continue;
            }
            any = true;
            let columns: Vec<String> = sizes
                .iter()
                .flat_map(|size| [format!("{size}² {title}"), format!("{size}² codec")])
                .collect();
            let cells = |row: Row| -> Vec<String> {
                sizes
                    .iter()
                    .flat_map(|size| {
                        let (theirs, ours) = pair(row, *size);
                        [theirs.unwrap_or_else(dash), ours.unwrap_or_else(dash)]
                    })
                    .collect()
            };
            let _ = writeln!(out, "{heading}:\n");
            table(out, "Format", &columns, &rows, cells);
        }
        any
    }

    /// The rows whose decoders read a file another codec wrote, with the codec that wrote it.
    fn borrowed(&self) -> BTreeSet<(String, String)> {
        let mut notes = BTreeSet::new();
        for row in self.rows() {
            for record in &self.records {
                if record.format == row.0.key && record.mode == row.1 && record.decoded != "codec" {
                    notes.insert((label(row), record.decoded.clone()));
                }
            }
        }
        notes
    }
}

fn dash() -> String {
    "–".to_owned()
}

fn label((format, mode): Row) -> String {
    format!("{}, {mode}", format.display_name)
}

/// Three significant digits of a value.
fn digits(value: f64) -> String {
    if value >= 100.0 {
        format!("{value:.0}")
    } else if value >= 10.0 {
        format!("{value:.1}")
    } else {
        format!("{value:.2}")
    }
}

fn time_text(nanoseconds: f64) -> String {
    let (value, unit) = match nanoseconds {
        time if time < 999.5 => (time, "ns"),
        time if time < 999.5e3 => (time / 1e3, "µs"),
        time if time < 999.5e6 => (time / 1e6, "ms"),
        time => (time / 1e9, "s"),
    };
    format!("{} {unit}", digits(value))
}

fn size_text(bytes: u64) -> String {
    let bytes = bytes as f64;
    let (value, unit) = match bytes {
        size if size < 1000.0 => return format!("{size:.0} B"),
        size if size < 999.5 * 1024.0 => (size / 1024.0, "KB"),
        size => (size / (1024.0 * 1024.0), "MB"),
    };
    format!("{} {unit}", digits(value))
}

/// The size of a file, and how far it is from the picture unless it is the picture.
fn file_text(record: &Record) -> Option<String> {
    let size = size_text(record.bytes?);
    Some(match record.psnr {
        Some(psnr) if !record.exact => format!("{size}, {psnr:.1} dB"),
        _ => size,
    })
}

fn with_ratio(text: String, ratio: Option<f64>) -> String {
    match ratio {
        Some(ratio) => format!("{text} ({ratio:.2}×)"),
        None => text,
    }
}

fn table(
    out: &mut String,
    first: &str,
    columns: &[String],
    rows: &[Row],
    cells: impl Fn(Row) -> Vec<String>,
) {
    let _ = writeln!(out, "| {first} | {} |", columns.join(" | "));
    let _ = writeln!(out, "|---|{}", "---:|".repeat(columns.len()));
    for row in rows {
        let _ = writeln!(out, "| {} | {} |", label(*row), cells(*row).join(" | "));
    }
    out.push('\n');
}

/// The date of today, in UTC.
fn today() -> String {
    let days = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs() / 86_400) as i64;
    // The civil calendar from a count of days, after Howard Hinnant
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The processor and the Windows of this machine.
fn machine() -> String {
    let processor = capture(Command::new("reg").args([
        "query",
        r"HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0",
        "/v",
        "ProcessorNameString",
    ]))
    .ok()
    .and_then(|text| text.split_once("REG_SZ").map(|(_, name)| name.trim().to_owned()))
    .unwrap_or_else(|| "an unknown processor".to_owned());
    let threads = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let windows = capture(Command::new("cmd").args(["/c", "ver"]))
        .ok()
        .and_then(|text| Some(text[text.find("[Version ")? + 9..text.find(']')?].to_owned()))
        .unwrap_or_default();
    format!("{processor} ({threads} logical processors) with Windows {windows}, {}", Arch::host().name())
}

/// Makes the tables of the README from the results of `cargo bench -p wic-codecs-bench`.
pub(crate) fn report(args: &ReportArgs) -> TaskResult {
    let root = repo_root();
    let directory = root.join("target").join("wic-codecs-bench");
    let path = directory.join("records.json");
    let text = std::fs::read_to_string(&path).map_err(|error| {
        format!("{}: {error}; run `cargo bench -p wic-codecs-bench` first", path.display())
    })?;
    let records: Vec<Record> = text.lines().filter_map(Record::parse).collect();
    if !records.iter().any(|record| record.codec == "codec") {
        return Err(format!("{} holds nothing of the codecs of this project", path.display()).into());
    }
    let sizes: Vec<u32> =
        records.iter().map(|record| record.size).collect::<BTreeSet<_>>().into_iter().collect();
    let results = Results { records, criterion: root.join("target").join("criterion"), sizes };
    let largest = results.sizes.last().copied().unwrap_or_default();

    let mut out = String::new();
    let _ = writeln!(
        out,
        "<!-- Made by `cargo xtask bench-report --readme` from a run of the benchmarks: not written by hand. -->\n"
    );
    let _ = writeln!(out, "Measured on {} on an {}.\n", today(), machine());

    let _ = writeln!(out, "#### The codecs of this project\n");
    let _ = writeln!(out, "Encoding:\n");
    results.alone(&mut out, Operation::Encode);
    let _ = writeln!(
        out,
        "The files, with the distance of a file that is not the picture from the picture (PSNR):\n"
    );
    results.files(&mut out);
    let _ = writeln!(out, "Decoding:\n");
    results.alone(&mut out, Operation::Decode);
    if results.sizes.iter().any(|size| *size > THUMBNAIL) {
        let _ = writeln!(out, "Decoding to {THUMBNAIL} by {THUMBNAIL} pixels:\n");
        results.alone(&mut out, Operation::Thumbnail);
    }
    let megabytes = (u64::from(largest) * u64::from(largest) * 3).div_ceil(1 << 20);
    let _ = writeln!(
        out,
        "The most memory the process takes beyond what it had, for the picture of {largest}² pixels, whose pixels are {megabytes} MB:\n"
    );
    results.memory(&mut out, largest);

    let mut section = String::new();
    if results.against(&mut section, "windows", "Windows") {
        let _ = writeln!(out, "#### Against the codecs of Windows\n\n{section}");
    }
    let mut section = String::new();
    if results.against(&mut section, "sharp", "Sharp") {
        let version = std::fs::read_to_string(directory.join("sharp.txt"))
            .ok()
            .and_then(|dll| std::fs::read_to_string(Path::new(dll.trim()).parent()?.join("version.txt")).ok())
            .map_or("a build of its sources".to_owned(), |tag| format!("release {}", tag.trim()));
        let _ = writeln!(out, "#### Against WicCodecsSharp\n\nWicCodecsSharp is {version}.\n\n{section}");
    }
    let borrowed = results.borrowed();
    if !borrowed.is_empty() {
        let _ = writeln!(
            out,
            "Where a decoder does not read the file of this project, every decoder reads the file of another codec:\n"
        );
        for (row, codec) in borrowed {
            let writer = if codec == "sharp" { "WicCodecsSharp" } else { "Windows" };
            let _ = writeln!(out, "- {row}: the file {writer} wrote.");
        }
        out.push('\n');
    }
    let out = format!("{}\n", out.trim_end());

    let file = directory.join("report.md");
    std::fs::write(&file, &out)?;
    println!("the tables are in {}", file.display());
    if args.readme {
        let readme = root.join("README.md");
        let text = std::fs::read_to_string(&readme)?;
        let (Some(begin), Some(end)) = (text.find(MARKERS.0), text.find(MARKERS.1)) else {
            return Err(format!("README.md has no lines {} and {}", MARKERS.0, MARKERS.1).into());
        };
        let spliced = format!("{}\n\n{out}\n{}", &text[..begin + MARKERS.0.len()], &text[end..]);
        std::fs::write(&readme, spliced)?;
        println!("README.md has the tables");
    }
    Ok(())
}
