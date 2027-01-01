//! `cargo xtask notices`: the licences of everything that is linked into the codec DLL.
//!
//! The installers put the file next to the DLL. The native libraries come with the licence file vcpkg installs
//! for every port (`share/<port>/copyright`); the Rust crates with the licence files of their packages.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use clap::Args;
use serde_json::Value;

use crate::Arch;
use crate::build::artifacts;
use crate::deps::installed_dir;
use crate::util::{TaskResult, capture, repo_root};

/// The ports only the HEIC codec needs: the flavor without HEIC does not link them, even when they are installed.
const HEIC_PORTS: [&str; 4] = ["libheif", "libde265", "kvazaar", "zlib"];

const RULE: &str = "================================================================================";

/// Arguments of `cargo xtask notices`.
#[derive(Args)]
pub(crate) struct NoticesArgs {
    /// The architecture whose installed libraries are read. Default: the architecture of this machine.
    #[arg(long, value_enum)]
    pub(crate) arch: Option<Arch>,

    /// Leaves out the libraries of the HEIC codec.
    #[arg(long)]
    pub(crate) no_heic: bool,

    /// The file to write. Default: `artifacts/<flavor>/generated/THIRD-PARTY-NOTICES.txt`.
    #[arg(long)]
    pub(crate) output: Option<PathBuf>,
}

/// A native library vcpkg installed.
pub(crate) struct Port {
    /// The name of the port.
    pub(crate) name: String,
    /// The version of the port.
    pub(crate) version: String,
    /// The licence file of the port.
    pub(crate) copyright: PathBuf,
}

/// Runs `cargo xtask notices`.
pub(crate) fn run(args: &NoticesArgs) -> TaskResult {
    let path = write(args.arch.unwrap_or_else(Arch::host), args.no_heic, args.output.clone())?;
    eprintln!("Wrote {}", path.display());
    Ok(())
}

/// Writes the notices of a flavor and returns the path of the file.
pub(crate) fn write(arch: Arch, no_heic: bool, output: Option<PathBuf>) -> TaskResult<PathBuf> {
    let path = output.unwrap_or_else(|| artifacts(no_heic).join("generated").join("THIRD-PARTY-NOTICES.txt"));
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut text = String::from(
        "THIRD-PARTY NOTICES\r\n\r\nWIC Codecs RS (https://github.com/fedarovich/wic-codecs-rs) is distributed under the \
         MIT licence.\r\nIts DLL holds the code of the libraries below, each under the licence that follows its \
         name.\r\n",
    );
    if !no_heic {
        text.push_str(
            "\r\nThe sources of the libraries under the GNU Lesser General Public License (libheif, libde265) are \
             the ones vcpkg\r\ndownloads for the versions named here; the repository above holds everything \
             needed to build the DLL again\r\nwith changed versions of them.\r\n",
        );
    }
    for port in ports(arch, no_heic)? {
        let licence = fs::read_to_string(&port.copyright)
            .map_err(|error| format!("{} cannot be read: {error}", port.copyright.display()))?;
        section(&mut text, &format!("{} {}", port.name, port.version), &licence);
    }
    for (name, licence) in crates(arch, no_heic)? {
        section(&mut text, &name, &licence);
    }
    fs::write(&path, text)?;
    Ok(path)
}

fn section(text: &mut String, title: &str, body: &str) {
    let _ = write!(text, "\r\n{RULE}\r\n{title}\r\n{RULE}\r\n\r\n");
    for line in body.trim().lines() {
        text.push_str(line.trim_end());
        text.push_str("\r\n");
    }
}

/// Returns the native libraries that are linked into the DLL of a flavor, by name.
///
/// # Errors
///
/// The libraries of the architecture are not installed.
pub(crate) fn ports(arch: Arch, no_heic: bool) -> TaskResult<Vec<Port>> {
    let installed = installed_dir(arch);
    let share = installed.join("share");
    let versions = versions(&installed, &arch.triplet());
    let mut ports = Vec::new();
    let entries = fs::read_dir(&share).map_err(|error| {
        format!("{} cannot be read ({error}): run cargo xtask deps --arch {}", share.display(), arch.name())
    })?;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let copyright = entry.path().join("copyright");
        // The vcpkg-* ports are build scripts: nothing of them is linked
        if name.starts_with("vcpkg-")
            || !copyright.is_file()
            || (no_heic && HEIC_PORTS.contains(&name.as_str()))
        {
            continue;
        }
        let version = versions.get(&name).cloned().unwrap_or_default();
        ports.push(Port { name, version, copyright });
    }
    ports.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(ports)
}

/// Reads the versions of the installed ports of a triplet from the status file of vcpkg.
fn versions(installed: &Path, triplet: &str) -> HashMap<String, String> {
    let status = installed.parent().map(|root| root.join("vcpkg").join("status"));
    let text = status.and_then(|path| fs::read_to_string(path).ok()).unwrap_or_default();
    let mut versions = HashMap::new();
    for block in text.replace("\r\n", "\n").split("\n\n") {
        let field = |name: &str| {
            block.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(": ")).map(str::to_owned)
        };
        if field("Architecture").as_deref() != Some(triplet) || field("Feature").is_some() {
            continue;
        }
        if let (Some(package), Some(version)) = (field("Package"), field("Version")) {
            versions.insert(package, version);
        }
    }
    versions
}

/// Returns the Rust crates that are linked into the DLL, each with the text of its licence files: the packages
/// the DLL depends on for the target, without the ones of this workspace and without procedural macros, which
/// only run in the compiler.
fn crates(arch: Arch, no_heic: bool) -> TaskResult<BTreeMap<String, String>> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command.current_dir(repo_root()).args([
        "metadata",
        "--format-version",
        "1",
        "--locked",
        "--filter-platform",
        arch.rust_target(),
    ]);
    if no_heic {
        command.arg("--no-default-features");
    }
    let metadata: Value = serde_json::from_str(&capture(&mut command)?)?;

    let packages: HashMap<&str, &Value> = metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|package| Some((package["id"].as_str()?, package)))
        .collect();
    let nodes: HashMap<&str, &Value> = metadata["resolve"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| Some((node["id"].as_str()?, node)))
        .collect();
    let root = packages
        .iter()
        .find(|(_, package)| package["name"] == "wic-codecs")
        .map(|(id, _)| *id)
        .ok_or("cargo metadata does not list the package wic-codecs")?;

    let is_macro =
        |package: &Value| {
            package["targets"].as_array().into_iter().flatten().any(|target| {
                target["kind"].as_array().into_iter().flatten().any(|kind| kind == "proc-macro")
            })
        };
    let mut seen = BTreeSet::new();
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        let dependencies = nodes.get(id).and_then(|node| node["deps"].as_array());
        for dependency in dependencies.into_iter().flatten() {
            // Kind null is a normal dependency; build and development dependencies are not linked
            let normal =
                dependency["dep_kinds"].as_array().into_iter().flatten().any(|kind| kind["kind"].is_null());
            let Some(package) = dependency["pkg"].as_str() else { continue };
            if normal && packages.get(package).is_some_and(|package| !is_macro(package)) {
                pending.push(package);
            }
        }
    }

    let mut crates = BTreeMap::new();
    for id in seen {
        let package = packages[id];
        // The crates of this workspace have no source: they are the product
        if package["source"].is_null() {
            continue;
        }
        let name = package["name"].as_str().unwrap_or_default();
        let version = package["version"].as_str().unwrap_or_default();
        let licence = package["license"].as_str().unwrap_or("see below");
        let directory = package["manifest_path"].as_str().map(Path::new).and_then(Path::parent);
        let mut text = String::new();
        if let Some(repository) = package["repository"].as_str() {
            let _ = writeln!(text, "{repository}\n");
        }
        for file in directory.map(licence_files).unwrap_or_default() {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            let _ = writeln!(text, "--- {name} ---\n\n{}\n", fs::read_to_string(&file)?.trim());
        }
        crates.insert(format!("{name} {version} (Rust crate, {licence})"), text);
    }
    Ok(crates)
}

/// Returns the licence files in the directory of a package.
fn licence_files(directory: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
            path.is_file()
                && ["license", "licence", "copying", "notice"].iter().any(|start| name.starts_with(start))
        })
        .collect();
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_read_from_the_status_file() {
        let directory = std::env::temp_dir().join(format!("wcr-notices-{}", std::process::id()));
        let installed = directory.join("x64-windows-static-release");
        fs::create_dir_all(directory.join("vcpkg")).expect("the directory can be made");
        fs::write(
            directory.join("vcpkg").join("status"),
            "Package: zlib\nVersion: 1.4\nArchitecture: x64-windows-static-release\nStatus: install ok installed\n\n\
             Package: libheif\nVersion: 1.23.7\nPort-Version: 1\nArchitecture: x64-windows-static-release\n\n\
             Package: libheif\nFeature: jpeg\nArchitecture: x64-windows-static-release\n\n\
             Package: zlib\nVersion: 9.9\nArchitecture: arm64-windows-static-release\n",
        )
        .expect("the file can be written");
        let versions = versions(&installed, "x64-windows-static-release");
        let _ = fs::remove_dir_all(&directory);
        assert_eq!(versions.len(), 2);
        assert_eq!(versions["zlib"], "1.4");
        assert_eq!(versions["libheif"], "1.23.7");
    }
}
