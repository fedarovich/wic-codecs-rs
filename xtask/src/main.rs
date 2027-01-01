//! Build tasks of the WIC codecs.
//!
//! Run them with `cargo xtask <task>`; `cargo xtask --help` lists them.

mod bench;
mod bindgen;
mod build;
mod deps;
mod dist;
mod notices;
mod readme;
mod test;
mod util;
mod wxs;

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
    /// Writes the WiX source that registers the codecs, from the format table.
    Wxs(wxs::WxsArgs),
    /// Writes the licences of the libraries that are linked into the codec DLL.
    Notices(notices::NoticesArgs),
    /// Builds the installers: the DLLs they hold, the generated sources, and the MSI files.
    Dist(dist::DistArgs),
    /// Writes the tables of the README that come from the format table; `--check` only compares.
    Readme(readme::ReadmeArgs),
    /// Runs the tests of an architecture and flavor, and with `--dll` the integration tests against the built DLL.
    Test(test::TestArgs),
    /// Builds the test programs and copies them to `artifacts/<flavor>/tests/<arch>`, to run on another machine.
    TestBundle(test::TestArgs),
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
        Task::Wxs(args) => wxs::run(&args),
        Task::Notices(args) => notices::run(&args),
        Task::Dist(args) => dist::run(&args),
        Task::Readme(args) => readme::run(&args),
        Task::Test(args) => test::run(&args),
        Task::TestBundle(args) => test::bundle(&args),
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
