//! `cargo xtask dist`: the installers.
//!
//! An installer holds the codec DLL of its architecture and the DLLs other programs on such a system load:
//!
//! | Installer | DLLs |
//! |---|---|
//! | x86 | x86 |
//! | x64 | x64, and x86 for 32-bit programs |
//! | arm64 | arm64 and x64 behind the ARM64X forwarder, and x86 for 32-bit programs |
//!
//! The task builds them, generates the registration (`cargo xtask wxs`) and the licence notices
//! (`cargo xtask notices`), and builds `installer/WicCodecsRs.Installer.wixproj` with the .NET SDK. Everything goes
//! to `artifacts/<flavor>`; the installers to `artifacts/<flavor>/msi`.

use std::collections::BTreeSet;
use std::fs;
use std::process::Command;

use clap::Args;
use wic_codecs_core::formats;

use crate::Arch;
use crate::util::{TaskResult, repo_root, run as run_command};
use crate::{build, notices, wxs};

/// Arguments of `cargo xtask dist`.
#[derive(Args)]
pub(crate) struct DistArgs {
    /// Architectures to build installers for. Default: the architecture of this machine.
    #[arg(long, value_enum, value_delimiter = ',')]
    pub(crate) arch: Vec<Arch>,

    /// Builds the flavor without the HEIC codec.
    #[arg(long)]
    pub(crate) no_heic: bool,

    /// The version the installers are expected to get: the task fails when the workspace has another one. A
    /// release passes the version of its tag.
    #[arg(long)]
    pub(crate) version: Option<String>,

    /// States that you accept the licence of WiX Toolset 7 (the Open Source Maintenance Fee EULA,
    /// <https://docs.firegiant.com/wix/osmf/>) and passes `AcceptEula=wix7` to the build of the installer.
    /// Without it the installer only builds when the licence was accepted for your user account before
    /// (`wix eula accept wix7`).
    #[arg(long)]
    pub(crate) accept_wix_eula: bool,

    /// Builds the DLLs and the generated sources, and leaves out the installers.
    #[arg(long)]
    pub(crate) no_installer: bool,

    /// Also builds each installer a second time as a version later than any release, into
    /// `artifacts/<flavor>/upgrade`: what `tools/test-installer.ps1 -Upgrade` replaces the real one with.
    /// Such an installer is for that test only.
    #[arg(long)]
    pub(crate) upgrade_installer: bool,

    /// Takes the DLLs, the forwarder and the licence notices as they lie in `artifacts/<flavor>`, built by
    /// `cargo xtask build`, `forwarder` and `notices` before, perhaps on another machine.
    #[arg(long)]
    pub(crate) no_build: bool,
}

/// Returns the architectures whose DLLs the installer of an architecture holds, its own first.
fn contents(arch: Arch) -> &'static [Arch] {
    match arch {
        Arch::X86 => &[Arch::X86],
        Arch::X64 => &[Arch::X64, Arch::X86],
        Arch::Arm64 => &[Arch::Arm64, Arch::X64, Arch::X86],
    }
}

/// The version of the installers that only exist to replace another one in a test.
const UPGRADE_VERSION: &str = "99.0.0";

/// Returns the file name of the installer of an architecture, flavor and version.
fn installer_name(arch: Arch, no_heic: bool, version: &str) -> String {
    let flavor = if no_heic { "NoHeic-" } else { "" };
    format!("WicCodecsRs-{flavor}{version}-{}.msi", arch.name())
}

/// Runs `cargo xtask dist`.
pub(crate) fn run(args: &DistArgs) -> TaskResult {
    if let Some(version) = &args.version {
        let version = version.trim_start_matches('v');
        if version != formats::VERSION {
            return Err(format!(
                "the version asked for is {version}, and the version of the workspace (Cargo.toml) is {}",
                formats::VERSION
            )
            .into());
        }
    }
    let installers = if args.arch.is_empty() { vec![Arch::host()] } else { args.arch.clone() };
    let no_heic = args.no_heic;

    let needed: BTreeSet<&'static str> =
        installers.iter().flat_map(|arch| contents(*arch)).map(|arch| arch.name()).collect();
    let artifacts = build::artifacts(no_heic);
    let notices = artifacts.join("generated").join("THIRD-PARTY-NOTICES.txt");
    if args.no_build {
        let mut files: Vec<_> =
            needed.iter().map(|arch| artifacts.join("bin").join(arch).join(build::DLL)).collect();
        if installers.contains(&Arch::Arm64) {
            files.push(artifacts.join("bin").join("arm64x").join(build::DLL));
        }
        files.push(notices.clone());
        if let Some(missing) = files.iter().find(|file| !file.is_file()) {
            return Err(format!("{} does not exist, and --no-build builds nothing", missing.display()).into());
        }
    } else {
        for arch in Arch::ALL.into_iter().filter(|arch| needed.contains(arch.name())) {
            build::build(arch, no_heic)?;
        }
        if installers.contains(&Arch::Arm64) {
            build::forwarder(no_heic)?;
        }
        // The same libraries are linked for every architecture: the notices of the first installer serve all
        notices::write(installers[0], no_heic, Some(notices.clone()))?;
    }
    let generated = wxs::write(no_heic, None)?;
    fs::copy(repo_root().join("LICENSE"), artifacts.join("generated").join("LICENSE.txt"))?;

    if args.no_installer {
        eprintln!("Done: {}", artifacts.display());
        return Ok(());
    }
    // The installers, and with the option the ones of a later version that a test replaces them with
    let mut builds = vec![(formats::VERSION, "msi", "obj")];
    if args.upgrade_installer {
        builds.push((UPGRADE_VERSION, "upgrade", "obj-upgrade"));
    }
    let list = installers.iter().flat_map(|arch| builds.iter().map(move |build| (*arch, *build)));
    for (arch, (version, folder, intermediate)) in list {
        let output = artifacts.join(folder);
        let mut command = Command::new("dotnet");
        command
            .current_dir(repo_root())
            .arg("build")
            .arg(repo_root().join("installer").join("WicCodecsRs.Installer.wixproj"))
            .args(["--configuration", "Release", "--nologo"])
            .arg(format!("-p:Platform={}", arch.name()))
            .arg(format!("-p:NoHeic={no_heic}"))
            .arg(format!("-p:Version={version}"))
            .arg(format!("-p:CodecBinRoot={}", artifacts.join("bin").display()))
            .arg(format!("-p:GeneratedWxs={}", generated.display()))
            .arg(format!("-p:NoticesFile={}", notices.display()))
            .arg(format!("-p:LicenseFile={}", artifacts.join("generated").join("LICENSE.txt").display()))
            .arg(format!(
                "-p:IntermediateOutputPath={}\\",
                artifacts.join(intermediate).join(arch.name()).display()
            ))
            .arg(format!("-p:OutputPath={}\\", output.display()));
        if args.accept_wix_eula {
            command.arg("-p:AcceptEula=wix7");
        }
        run_command(&mut command)?;
        let installer = output.join(installer_name(arch, no_heic, version));
        if !installer.is_file() {
            return Err(format!("the build did not write {}", installer.display()).into());
        }
        eprintln!("Built {}", installer.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installers_are_named_after_flavor_version_and_architecture() {
        let version = formats::VERSION;
        assert_eq!(installer_name(Arch::X64, false, version), format!("WicCodecsRs-{version}-x64.msi"));
        assert_eq!(
            installer_name(Arch::Arm64, true, version),
            format!("WicCodecsRs-NoHeic-{version}-arm64.msi")
        );
    }

    #[test]
    fn a_64_bit_installer_holds_the_dll_for_32_bit_programs() {
        assert_eq!(contents(Arch::X86), [Arch::X86]);
        assert!(contents(Arch::X64).contains(&Arch::X86));
        assert_eq!(contents(Arch::Arm64), [Arch::Arm64, Arch::X64, Arch::X86]);
    }
}
