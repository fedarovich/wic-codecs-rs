//! Build tasks of the WIC codecs.
//!
//! Run them with `cargo xtask <task>`; `cargo xtask --help` lists them.

mod bench;
mod bindgen;
mod build;
mod deps;
mod util;

use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};

/// Build tasks of the WIC codecs.
#[derive(Parser)]
#[command(name = "cargo xtask", version, about)]
struct Cli {
    #[command(subcommand)]
    task: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Builds the native image libraries with vcpkg into `vcpkg_installed/<arch>/<triplet>`.
    Deps(deps::DepsArgs),
    /// Regenerates the FFI declarations of the `*-sys` crates from the headers of the native libraries.
    Bindgen(bindgen::BindgenArgs),
    /// Builds the codec DLL in release mode into `artifacts/<flavor>/bin/<arch>`.
    Build(build::BuildArgs),
    /// Builds the ARM64X forwarder of Windows on ARM into `artifacts/<flavor>/bin/arm64x`.
    Forwarder(build::ForwarderArgs),
    /// Gets the release of WicCodecsSharp the benchmarks compare with into `target/wic-codecs-sharp`.
    BenchFetch(bench::FetchArgs),
    /// Makes the result tables of the README from the last run of the benchmarks.
    BenchReport(bench::ReportArgs),
}

/// A processor architecture the codecs are built for.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, ValueEnum)]
pub(crate) enum Arch {
    /// 32-bit x86.
    X86,
    /// 64-bit x86.
    X64,
    /// 64-bit ARM.
    Arm64,
}

impl Arch {
    /// Every architecture, in the order they are built.
    #[allow(dead_code, reason = "used by the tasks that follow")]
    pub(crate) const ALL: [Arch; 3] = [Arch::X86, Arch::X64, Arch::Arm64];

    /// The name used in file names, vcpkg triplets and installer platforms.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Arch::X86 => "x86",
            Arch::X64 => "x64",
            Arch::Arm64 => "arm64",
        }
    }

    /// The Rust target triple.
    pub(crate) fn rust_target(self) -> &'static str {
        match self {
            Arch::X86 => "i686-pc-windows-msvc",
            Arch::X64 => "x86_64-pc-windows-msvc",
            Arch::Arm64 => "aarch64-pc-windows-msvc",
        }
    }

    /// The vcpkg triplet of the native libraries.
    pub(crate) fn triplet(self) -> String {
        format!("{}-windows-static-release", self.name())
    }

    /// The architecture of the machine the build runs on.
    pub(crate) fn host() -> Arch {
        match std::env::consts::ARCH {
            "x86" => Arch::X86,
            "aarch64" => Arch::Arm64,
            _ => Arch::X64,
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.task {
        Task::Deps(args) => deps::run(&args),
        Task::Bindgen(args) => bindgen::run(&args),
        Task::Build(args) => build::run(&args),
        Task::Forwarder(args) => build::run_forwarder(&args),
        Task::BenchFetch(args) => bench::fetch(&args),
        Task::BenchReport(args) => bench::report(&args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
