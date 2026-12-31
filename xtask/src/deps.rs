//! `cargo xtask deps`: builds the native image libraries with vcpkg.
//!
//! The libraries are described by `vcpkg.json` at the root of the repository and built for the triplets in
//! `triplets/`: static libraries with the static C runtime. They are installed into `vcpkg_installed/<arch>/<triplet>`,
//! where the build scripts of the `*-sys` crates look for them.

use std::path::PathBuf;
use std::process::Command;

use clap::Args;

use crate::Arch;
use crate::util::{TaskResult, repo_root, run as run_command, visual_studio};

/// Arguments of `cargo xtask deps`.
#[derive(Args)]
pub(crate) struct DepsArgs {
    /// Architectures to build the libraries for. Default: the architecture of this machine.
    #[arg(long, value_enum, value_delimiter = ',')]
    pub(crate) arch: Vec<Arch>,

    /// Leaves out libheif, libde265 and Kvazaar: the libraries of the HEIC codec.
    #[arg(long)]
    pub(crate) no_heic: bool,
}

/// Runs the task.
pub(crate) fn run_task(architectures: &[Arch], no_heic: bool) -> TaskResult {
    let vcpkg = find_vcpkg()?;
    let root = repo_root();
    let host = Arch::host().triplet();
    for arch in architectures {
        let mut command = Command::new(&vcpkg);
        command
            .current_dir(&root)
            .arg("install")
            .arg(format!("--triplet={}", arch.triplet()))
            // Build tools that run on this machine use the same kind of triplet, so nothing is built twice
            .arg(format!("--host-triplet={host}"))
            // One install root per architecture: in manifest mode vcpkg removes from a root whatever the
            // triplet it is asked for does not need, the libraries of the other architectures included
            .arg(format!("--x-install-root=vcpkg_installed/{}", arch.name()));
        if !no_heic {
            command.arg("--x-feature=heic");
        }
        run_command(&mut command)?;
    }
    Ok(())
}

/// Runs the task from its command line arguments.
pub(crate) fn run(args: &DepsArgs) -> TaskResult {
    let architectures = if args.arch.is_empty() { vec![Arch::host()] } else { args.arch.clone() };
    run_task(&architectures, args.no_heic)
}

/// Returns the directory the libraries of an architecture are installed into.
#[allow(dead_code, reason = "used by the tasks that follow")]
pub(crate) fn installed_dir(arch: Arch) -> PathBuf {
    repo_root().join("vcpkg_installed").join(arch.name()).join(arch.triplet())
}

/// Finds vcpkg: `%VCPKG_ROOT%`, `%VCPKG_INSTALLATION_ROOT%` (GitHub runners), then the copy that comes with
/// Visual Studio.
fn find_vcpkg() -> TaskResult<PathBuf> {
    for variable in ["VCPKG_ROOT", "VCPKG_INSTALLATION_ROOT"] {
        if let Some(root) = std::env::var_os(variable) {
            let candidate = PathBuf::from(root).join("vcpkg.exe");
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    if let Ok(visual_studio) = visual_studio(None) {
        let candidate = visual_studio.join(r"VC\vcpkg\vcpkg.exe");
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err("vcpkg was not found: set VCPKG_ROOT to a vcpkg checkout (https://github.com/microsoft/vcpkg), or install \
         the Visual Studio component \"vcpkg package manager\""
        .into())
}
