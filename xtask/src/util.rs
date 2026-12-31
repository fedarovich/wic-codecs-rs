//! Helpers shared by the tasks.

use std::error::Error;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The result of a task.
pub(crate) type TaskResult<T = ()> = Result<T, Box<dyn Error>>;

/// Returns the root of the repository: the directory that holds the workspace manifest.
pub(crate) fn repo_root() -> PathBuf {
    // xtask/ lies directly below the root
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("xtask lies inside the repository").to_path_buf()
}

/// Runs a command, echoing it first, and fails when it does not exit successfully.
pub(crate) fn run(command: &mut Command) -> TaskResult {
    let program = command.get_program().to_string_lossy().into_owned();
    let arguments: Vec<_> = command.get_args().map(OsStr::to_string_lossy).collect();
    eprintln!("> {program} {}", arguments.join(" "));
    let status = command.status().map_err(|error| format!("{program} could not be started: {error}"))?;
    if status.success() { Ok(()) } else { Err(format!("{program} failed: {status}").into()) }
}

/// Runs a command and returns what it wrote to standard output, trimmed.
pub(crate) fn capture(command: &mut Command) -> TaskResult<String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = command.output().map_err(|error| format!("{program} could not be started: {error}"))?;
    if !output.status.success() {
        return Err(format!("{program} failed: {}", output.status).into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Returns the installation directory of the newest Visual Studio (or Build Tools) that has the given component.
pub(crate) fn visual_studio(component: Option<&str>) -> TaskResult<PathBuf> {
    let program_files = std::env::var_os("ProgramFiles(x86)").ok_or("%ProgramFiles(x86)% is not set")?;
    let vswhere = Path::new(&program_files).join(r"Microsoft Visual Studio\Installer\vswhere.exe");
    if !vswhere.is_file() {
        return Err("vswhere.exe was not found: install Visual Studio or the Build Tools".into());
    }
    let mut command = Command::new(vswhere);
    command.args(["-latest", "-prerelease", "-products", "*", "-property", "installationPath"]);
    if let Some(component) = component {
        command.args(["-requires", component]);
    }
    let path = capture(&mut command)?;
    match path.lines().next() {
        Some(line) if !line.is_empty() => Ok(PathBuf::from(line)),
        _ => Err(match component {
            Some(component) => format!("no Visual Studio installation has the component {component}").into(),
            None => "no Visual Studio installation was found".into(),
        }),
    }
}
