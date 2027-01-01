//! `cargo xtask test` and `cargo xtask test-bundle`: the tests of a flavor and architecture.
//!
//! `test` runs the tests of the workspace; with `--dll` it runs the integration tests against the release DLL
//! `cargo xtask build` made, which is the DLL that ships.
//!
//! `test-bundle` builds the test programs without running them and copies them to
//! `artifacts/<flavor>/tests/<arch>`, named `<package>__<target>.exe`: this is how the tests get to a machine
//! without a Rust toolchain, such as one with an ARM64 processor. `tools/run-tests.ps1` runs them there.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use clap::Args;
use serde_json::Value;

use crate::Arch;
use crate::build::{DLL, artifacts};
use crate::util::{TaskResult, repo_root, run as run_command};

/// The packages that only exist for the HEIC codec: the flavor without HEIC neither builds nor tests them.
const HEIC_PACKAGES: [&str; 2] = ["wic-codec-heif", "wcr-heif-sys"];

/// The packages whose tests are about this repository and not about the codecs: they stay where the sources are.
const LOCAL_PACKAGES: [&str; 3] = ["xtask", "gen-bindings", "wic-codecs-bench"];

/// The package of the integration tests.
const INTEGRATION: &str = "wic-codecs-tests";

/// Arguments of `cargo xtask test` and `cargo xtask test-bundle`.
#[derive(Args)]
pub(crate) struct TestArgs {
    /// The architecture to test. Default: the architecture of this machine.
    #[arg(long, value_enum)]
    pub(crate) arch: Option<Arch>,

    /// Tests the flavor without the HEIC codec.
    #[arg(long)]
    pub(crate) no_heic: bool,

    /// Runs the integration tests against `artifacts/<flavor>/bin/<arch>/WicCodecsRs.dll`, the release build
    /// `cargo xtask build` made, in place of the tests of the workspace.
    #[arg(long)]
    pub(crate) dll: bool,
}

fn cargo(arch: Arch, no_heic: bool) -> Command {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command.current_dir(repo_root()).args(["test", "--locked", "--target", arch.rust_target()]);
    if no_heic {
        command.arg("--no-default-features");
    }
    command
}

fn workspace(command: &mut Command, no_heic: bool) {
    command.arg("--workspace");
    if no_heic {
        for package in HEIC_PACKAGES {
            command.args(["--exclude", package]);
        }
    }
}

/// Runs `cargo xtask test`.
pub(crate) fn run(args: &TestArgs) -> TaskResult {
    let arch = args.arch.unwrap_or_else(Arch::host);
    if args.dll {
        let dll = artifacts(args.no_heic).join("bin").join(arch.name()).join(DLL);
        if !dll.is_file() {
            return Err(format!("{} does not exist: run cargo xtask build first", dll.display()).into());
        }
        let mut command = cargo(arch, args.no_heic);
        command.args(["--package", INTEGRATION]).env("WICCODECSRS_DLL", &dll);
        run_command(&mut command)?;
        return Ok(());
    }
    let mut command = cargo(arch, args.no_heic);
    workspace(&mut command, args.no_heic);
    run_command(&mut command)
}

/// Runs `cargo xtask test-bundle`.
pub(crate) fn bundle(args: &TestArgs) -> TaskResult {
    let arch = args.arch.unwrap_or_else(Arch::host);
    let mut command = cargo(arch, args.no_heic);
    workspace(&mut command, args.no_heic);
    for package in LOCAL_PACKAGES {
        command.args(["--exclude", package]);
    }
    command.args(["--no-run", "--message-format", "json-render-diagnostics"]).stdout(Stdio::piped());
    eprintln!("> cargo test --no-run ({}, {})", arch.name(), crate::build::flavor(args.no_heic));
    let output = command.spawn()?.wait_with_output()?;
    if !output.status.success() {
        return Err(format!("cargo test --no-run failed: {}", output.status).into());
    }

    let directory = artifacts(args.no_heic).join("tests").join(arch.name());
    if directory.is_dir() {
        fs::remove_dir_all(&directory)?;
    }
    fs::create_dir_all(&directory)?;
    let mut count = 0;
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let Ok(message) = serde_json::from_str::<Value>(line) else { continue };
        let Some((name, executable)) = test_program(&message) else { continue };
        fs::copy(executable, directory.join(format!("{name}.exe")))?;
        count += 1;
    }
    if count == 0 {
        return Err("cargo built no test programs".into());
    }
    eprintln!("Copied {count} test programs to {}", directory.display());
    Ok(())
}

/// Returns the name to give a test program and its path, from a message of cargo about a finished artifact;
/// `None` for the messages about everything else.
fn test_program(message: &Value) -> Option<(String, PathBuf)> {
    if message["reason"] != "compiler-artifact" || message["profile"]["test"] != true {
        return None;
    }
    let executable = message["executable"].as_str()?;
    let target = message["target"]["name"].as_str()?;
    let package = package_name(message["package_id"].as_str()?);
    Some((format!("{package}__{target}"), PathBuf::from(executable)))
}

/// Returns the name of a package from its identifier: `path+file:///…/wic-codec-jpeg#0.1.0` names it by its
/// directory, `path+file:///…/jpeg-sys#wcr-jpeg-sys@0.1.0` spells it out.
fn package_name(id: &str) -> &str {
    let (path, fragment) = id.rsplit_once('#').unwrap_or((id, ""));
    match fragment.split_once('@') {
        Some((name, _)) => name,
        None => path.rsplit('/').next().unwrap_or(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_are_named_by_their_identifiers() {
        assert_eq!(package_name("path+file:///C:/r/crates/codecs/wic-codec-jpeg#0.1.0"), "wic-codec-jpeg");
        assert_eq!(package_name("path+file:///C:/r/crates/sys/jpeg-sys#wcr-jpeg-sys@0.1.0"), "wcr-jpeg-sys");
        assert_eq!(package_name("registry+https://github.com/rust-lang/crates.io-index#syn@2.0.1"), "syn");
    }

    #[test]
    fn only_test_programs_are_bundled() {
        let program: Value = serde_json::from_str(
            r#"{"reason":"compiler-artifact","package_id":"path+file:///C:/r/crates/wic-codecs-tests#0.1.0",
                "target":{"kind":["test"],"name":"avif"},"profile":{"test":true},
                "executable":"C:\\r\\target\\debug\\deps\\avif-0123.exe"}"#,
        )
        .expect("the message is JSON");
        let (name, path) = test_program(&program).expect("a test program");
        assert_eq!(name, "wic-codecs-tests__avif");
        assert_eq!(path, PathBuf::from(r"C:\r\target\debug\deps\avif-0123.exe"));

        let library: Value = serde_json::from_str(
            r#"{"reason":"compiler-artifact","package_id":"path+file:///C:/r/crates/wic-codecs-core#0.1.0",
                "target":{"kind":["lib"],"name":"wic_codecs_core"},"profile":{"test":false},"executable":null}"#,
        )
        .expect("the message is JSON");
        assert!(test_program(&library).is_none());
    }
}
