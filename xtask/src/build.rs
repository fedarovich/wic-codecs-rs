//! `cargo xtask build` and `cargo xtask forwarder`: the DLLs an installer holds.
//!
//! The codec DLL of every architecture is built in release mode and copied to
//! `artifacts/<flavor>/bin/<arch>/WicCodecsRs.dll`, where the flavor is `heic` or `noheic`. Its symbols go to
//! `artifacts/<flavor>/symbols/<arch>`. The forwarder of Windows on ARM goes to `artifacts/<flavor>/bin/arm64x`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use clap::Args;

use crate::Arch;
use crate::util::{TaskResult, repo_root, run as run_command, visual_studio};

/// The file name of the codec DLL, and of the forwarder that stands in for it on Windows on ARM.
pub(crate) const DLL: &str = "WicCodecsRs.dll";

/// The prefixes of the functions of the libraries only the HEIC codec uses: libheif, libde265 and Kvazaar.
const HEIC_SYMBOLS: [&str; 3] = ["heif_", "de265_", "kvz_"];

/// Arguments of `cargo xtask build`.
#[derive(Args)]
pub(crate) struct BuildArgs {
    /// Architectures to build the codec DLL for. Default: the architecture of this machine.
    #[arg(long, value_enum, value_delimiter = ',')]
    pub(crate) arch: Vec<Arch>,

    /// Builds the flavor without the HEIC codec.
    #[arg(long)]
    pub(crate) no_heic: bool,
}

/// Arguments of `cargo xtask forwarder`.
#[derive(Args)]
pub(crate) struct ForwarderArgs {
    /// Names the flavor whose directory receives the forwarder.
    #[arg(long)]
    pub(crate) no_heic: bool,
}

/// Returns the name of a flavor: the directory below `artifacts` its files go to.
pub(crate) fn flavor(no_heic: bool) -> &'static str {
    if no_heic { "noheic" } else { "heic" }
}

/// Returns the directory the files of a flavor are collected in.
pub(crate) fn artifacts(no_heic: bool) -> PathBuf {
    repo_root().join("artifacts").join(flavor(no_heic))
}

/// Runs `cargo xtask build`.
pub(crate) fn run(args: &BuildArgs) -> TaskResult {
    let architectures = if args.arch.is_empty() { vec![Arch::host()] } else { args.arch.clone() };
    for arch in architectures {
        let dll = build(arch, args.no_heic)?;
        eprintln!("Built {}", dll.display());
    }
    Ok(())
}

/// Runs `cargo xtask forwarder`.
pub(crate) fn run_forwarder(args: &ForwarderArgs) -> TaskResult {
    let dll = forwarder(args.no_heic)?;
    eprintln!("Built {}", dll.display());
    Ok(())
}

/// Builds the codec DLL of an architecture and returns the path of its copy among the artifacts.
pub(crate) fn build(arch: Arch, no_heic: bool) -> TaskResult<PathBuf> {
    let root = repo_root();
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command.current_dir(&root).args([
        "build",
        "--release",
        "--locked",
        "--package",
        "wic-codecs",
        "--target",
        arch.rust_target(),
    ]);
    if no_heic {
        command.arg("--no-default-features");
    }
    run_command(&mut command)?;

    let output = root.join("target").join(arch.rust_target()).join("release");
    let map = map_of(&output.join(DLL), &output, "WicCodecsRs.map", 5)?;
    check_flavor(&map, no_heic)?;

    let artifacts = artifacts(no_heic);
    let bin = artifacts.join("bin").join(arch.name());
    fs::create_dir_all(&bin)?;
    let dll = bin.join(DLL);
    fs::copy(output.join(DLL), &dll)?;
    let symbols = output.join("WicCodecsRs.pdb");
    if symbols.is_file() {
        let directory = artifacts.join("symbols").join(arch.name());
        fs::create_dir_all(&directory)?;
        fs::copy(symbols, directory.join("WicCodecsRs.pdb"))?;
    }
    Ok(dll)
}

/// Returns the map file the linker wrote for a DLL: the file of a name, in a directory or the directories below
/// it down to a depth, that carries the time stamp of the DLL.
///
/// Cargo puts the output of the linker into a directory whose name holds a hash, and keeps the ones of earlier
/// builds, those of the other flavor among them. A build that finds the DLL up to date writes no map, so the
/// newest map is not always the one of the DLL.
fn map_of(dll: &Path, directory: &Path, name: &str, depth: usize) -> TaskResult<PathBuf> {
    let header = start_of(dll, 4096).map_err(|error| format!("{} cannot be read: {error}", dll.display()))?;
    let stamp = pe_time_stamp(&header).ok_or_else(|| format!("{} is not a DLL", dll.display()))?;
    let mut pending = vec![(directory.to_path_buf(), depth)];
    while let Some((directory, depth)) = pending.pop() {
        for entry in fs::read_dir(&directory).into_iter().flatten().flatten() {
            let path = entry.path();
            let Ok(metadata) = entry.metadata() else { continue };
            if metadata.is_dir() {
                if depth > 0 {
                    pending.push((path, depth - 1));
                }
            } else if entry.file_name().to_string_lossy() == name && map_time_stamp(&path) == Some(stamp) {
                return Ok(path);
            }
        }
    }
    Err(format!("the linker wrote no {name} for {} below {}", dll.display(), directory.display()).into())
}

/// Returns the time stamp the linker wrote into the header of an executable file.
fn pe_time_stamp(file: &[u8]) -> Option<u32> {
    let word = |at: usize| Some(u32::from_le_bytes(file.get(at..at.checked_add(4)?)?.try_into().ok()?));
    // The DOS header names the place of the PE header, which starts with its signature and the COFF header:
    // the machine and the number of sections, two bytes each, then the time stamp
    let header = usize::try_from(word(0x3C)?).ok()?;
    (file.starts_with(b"MZ") && file.get(header..header.checked_add(4)?)? == b"PE\0\0").then_some(())?;
    word(header.checked_add(8)?)
}

/// Returns the time stamp a map file of the linker gives for the file it describes, from a line at its start
/// such as ` Timestamp is 69000000 (Mon Jan  1 00:00:00 2026)`.
fn map_time_stamp(map: &Path) -> Option<u32> {
    parse_map_time_stamp(&String::from_utf8_lossy(&start_of(map, 1024).ok()?))
}

/// Reads the start of a file: so many bytes of it, or all it has.
fn start_of(file: &Path, length: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read;

    let mut start = Vec::new();
    fs::File::open(file)?.take(length).read_to_end(&mut start)?;
    Ok(start)
}

/// Reads the time stamp from the start of a map file.
fn parse_map_time_stamp(start: &str) -> Option<u32> {
    let digits = start.split_once("Timestamp is ")?.1.get(..8)?;
    u32::from_str_radix(digits, 16).ok()
}

/// Checks the map file the linker wrote for the DLL: the flavor without HEIC must hold nothing of libheif,
/// libde265 and Kvazaar, and the flavor with HEIC all three.
fn check_flavor(map: &Path, no_heic: bool) -> TaskResult {
    let text = fs::read(map).map_err(|error| format!("{} cannot be read: {error}", map.display()))?;
    let text = String::from_utf8_lossy(&text);
    for prefix in HEIC_SYMBOLS {
        let found = symbols(&text).find(|symbol| symbol.trim_start_matches('_').starts_with(prefix));
        match (found, no_heic) {
            (Some(symbol), true) => {
                return Err(format!(
                    "the DLL without HEIC holds {symbol}: a library of the HEIC codec was linked into it"
                )
                .into());
            }
            (None, false) => {
                return Err(format!("the DLL with HEIC holds no function named {prefix}*").into());
            }
            _ => {}
        }
    }
    Ok(())
}

/// Returns the names of the public symbols of a linker map file: the second column of the lines that start
/// with a `section:offset` address.
fn symbols(map: &str) -> impl Iterator<Item = &str> {
    map.lines().filter_map(|line| {
        let mut columns = line.split_whitespace();
        let address = columns.next()?;
        let (section, offset) = address.split_once(':')?;
        let is_address = section.len() == 4
            && offset.len() == 8
            && section.chars().chain(offset.chars()).all(|character| character.is_ascii_hexdigit());
        if is_address { columns.next() } else { None }
    })
}

/// Builds the ARM64X forwarder and returns its path: `artifacts/<flavor>/bin/arm64x/WicCodecsRs.dll`.
///
/// The steps are the ones of
/// <https://learn.microsoft.com/windows/arm/arm64x-build#building-an-arm64x-pure-forwarder-dll>.
pub(crate) fn forwarder(no_heic: bool) -> TaskResult<PathBuf> {
    const COMPONENTS: [&str; 2] = [
        "Microsoft.VisualStudio.Component.VC.Tools.ARM64",
        "Microsoft.VisualStudio.Component.VC.Tools.ARM64EC",
    ];
    let mut visual_studio_path = None;
    for component in COMPONENTS {
        let path = visual_studio(Some(component)).map_err(|error| {
            format!("the Visual Studio components \"MSVC ARM64/ARM64EC build tools\" are required: {error}")
        })?;
        visual_studio_path.get_or_insert(path);
    }
    let Some(visual_studio_path) = visual_studio_path else { unreachable!("there are two components") };
    let vcvars = visual_studio_path.join(r"VC\Auxiliary\Build\vcvarsall.bat");
    let environment = if Arch::host() == Arch::Arm64 { "arm64" } else { "x64_arm64" };

    let source = repo_root().join("forwarder");
    let output = artifacts(no_heic).join("bin").join("arm64x");
    let work = output.join("obj");
    fs::create_dir_all(&work)?;
    let dll = output.join(DLL);

    let (source, work_text, dll_text) = (source.display(), work.display(), dll.display());
    // LNK4104: the linker wants the COM exports PRIVATE, but then they would be missing from the import
    // libraries the forwarder is linked against
    let commands = [
        format!(r#"call "{}" {environment} >nul 2>&1"#, vcvars.display()),
        format!(r#"cl /nologo /c /Fo"{work_text}\empty_arm64.obj" "{source}\empty.c""#),
        format!(r#"cl /nologo /c /arm64EC /Fo"{work_text}\empty_x64.obj" "{source}\empty.c""#),
        format!(
            r#"link /lib /nologo /ignore:4104 /machine:x64 /def:"{source}\forwarder-x64.def" /out:"{work_text}\WicCodecsRs_x64.lib""#
        ),
        format!(
            r#"link /lib /nologo /ignore:4104 /machine:arm64 /def:"{source}\forwarder-arm64.def" /out:"{work_text}\WicCodecsRs_arm64.lib""#
        ),
        format!(
            r#"link /nologo /ignore:4104 /dll /noentry /machine:arm64x /defArm64Native:"{source}\forwarder-arm64.def" /def:"{source}\forwarder-x64.def" "{work_text}\empty_arm64.obj" "{work_text}\empty_x64.obj" /out:"{dll_text}" "{work_text}\WicCodecsRs_arm64.lib" "{work_text}\WicCodecsRs_x64.lib""#
        ),
    ];
    let mut script = String::from("@echo off\r\n");
    for command in commands {
        script.push_str(&command);
        script.push_str(" || exit /b 1\r\n");
    }
    let script_path = work.join("build.cmd");
    fs::write(&script_path, script)?;
    run_command(Command::new("cmd.exe").args(["/d", "/c"]).arg(&script_path))?;

    // The linker writes an import library and export files for the forwarder itself: nobody links against it
    let _ = fs::remove_dir_all(&work);
    for extension in ["exp", "lib", "a64n.exp"] {
        let _ = fs::remove_file(dll.with_extension(extension));
    }
    Ok(dll)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbols_are_read_from_a_map_file() {
        let map = " WicCodecsRs\n\n Timestamp is 69000000\n\n Start         Length     Name                   Class\n \
                   0001:00000000 00a3f2d0H .text                   CODE\n\n  Address         Publics by Value              \
                   Rva+Base               Lib:Object\n\n 0000:00000000       __guard_flags              0000000000000000     \
                   <absolute>\n 0001:00001230       heif_context_alloc         0000000180002230 f   heif:context.cc.obj\n \
                   0001:00004560       _de265_new_decoder@0       0000000180005560 f   de265:de265.cc.obj\n";
        let names: Vec<&str> = symbols(map).collect();
        assert_eq!(names, ["00a3f2d0H", "__guard_flags", "heif_context_alloc", "_de265_new_decoder@0"]);
    }

    #[test]
    fn the_time_stamps_of_a_dll_and_of_its_map_are_read() {
        let mut dll = vec![0u8; 0x100];
        dll[..2].copy_from_slice(b"MZ");
        dll[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        dll[0x80..0x84].copy_from_slice(b"PE\0\0");
        dll[0x88..0x8C].copy_from_slice(&0x6B37_41F1u32.to_le_bytes());
        assert_eq!(pe_time_stamp(&dll), Some(0x6B37_41F1));
        assert_eq!(pe_time_stamp(&dll[..0x8A]), None);
        assert_eq!(pe_time_stamp(b"not a DLL"), None);

        let map =
            " WicCodecsRs\n\n Timestamp is 6b3741f1 (Thu Dec 31 23:04:33 2026)\n\n Preferred load address";
        assert_eq!(parse_map_time_stamp(map), Some(0x6B37_41F1));
        assert_eq!(parse_map_time_stamp(" WicCodecsRs\n\n Start"), None);
    }
}
