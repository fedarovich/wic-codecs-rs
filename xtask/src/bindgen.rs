//! `cargo xtask bindgen`: regenerates the FFI declarations of the `*-sys` crates.
//!
//! The work is done by `tools/gen-bindings`, which needs libclang; this task finds an installed LLVM and the
//! headers `cargo xtask deps` installed, and runs it. The generated files are committed.

use std::path::{Path, PathBuf};
use std::process::Command;

use clap::Args;

use crate::Arch;
use crate::deps::installed_dir;
use crate::util::{TaskResult, repo_root, run as run_command};

/// Arguments of `cargo xtask bindgen`.
#[derive(Args)]
pub(crate) struct BindgenArgs {
    /// The `*-sys` crates to generate for, by directory name (`jpeg-sys`). Default: all of them.
    pub(crate) crates: Vec<String>,
}

/// Runs the task.
pub(crate) fn run(args: &BindgenArgs) -> TaskResult {
    // The declarations do not depend on the architecture: any installed set of headers will do
    let installed = [Arch::host(), Arch::X64, Arch::X86, Arch::Arm64]
        .into_iter()
        .map(installed_dir)
        .find(|directory| directory.join("include").is_dir())
        .ok_or("the headers of the native libraries are missing: run cargo xtask deps")?;
    let mut command = Command::new(env!("CARGO"));
    command
        .current_dir(repo_root())
        .args(["run", "--quiet", "--package", "gen-bindings", "--"])
        .arg(&installed)
        .args(&args.crates);
    if std::env::var_os("LIBCLANG_PATH").is_none() {
        match find_libclang() {
            Some(directory) => {
                command.env("LIBCLANG_PATH", directory);
            }
            None => eprintln!(
                "note: LLVM was not found in Program Files; set LIBCLANG_PATH if libclang is not found"
            ),
        }
    }
    run_command(&mut command)
}

/// Looks for `libclang.dll` where the LLVM installer puts it.
fn find_libclang() -> Option<PathBuf> {
    ["ProgramFiles", "ProgramW6432"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(|program_files| Path::new(&program_files).join("LLVM").join("bin"))
        .find(|directory| directory.join("libclang.dll").is_file())
}
