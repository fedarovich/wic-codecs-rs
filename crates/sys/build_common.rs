// Shared by the build scripts of the `*-sys` crates (through `include!`): finds the native libraries vcpkg built
// and tells rustc to link them.
//
// The libraries are expected where `cargo xtask deps` puts them: `vcpkg_installed/<arch>/<triplet>` at the root of
// the repository. `WIC_CODECS_NATIVE_DIR` names another installed tree (the directory that holds `lib` and
// `include`).

use std::env;
use std::path::PathBuf;

/// Emits the link directives for static libraries, in link order, and returns the installed tree.
fn link_native(libraries: &[&str]) -> PathBuf {
    println!("cargo:rerun-if-env-changed=WIC_CODECS_NATIVE_DIR");
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86") => "x86",
        Ok("x86_64") => "x64",
        Ok("aarch64") => "arm64",
        other => panic!("the native libraries are not built for the architecture {other:?}"),
    };
    let installed = match env::var_os("WIC_CODECS_NATIVE_DIR") {
        Some(directory) => PathBuf::from(directory),
        None => {
            let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
            // crates/sys/<name>-sys -> the root of the repository
            let root = manifest.ancestors().nth(3).expect("the crate lies three levels below the root");
            root.join("vcpkg_installed").join(arch).join(format!("{arch}-windows-static-release"))
        }
    };
    let lib = installed.join("lib");
    for library in libraries {
        let file = lib.join(format!("{library}.lib"));
        if !file.is_file() {
            panic!(
                "{} was not found. Build the native libraries first: cargo xtask deps --arch {arch}",
                file.display()
            );
        }
        println!("cargo:rerun-if-changed={}", file.display());
    }
    println!("cargo:rustc-link-search=native={}", lib.display());
    for library in libraries {
        // -bundle: the libraries stay where they are instead of being copied into every rlib
        println!("cargo:rustc-link-lib=static:-bundle={library}");
    }
    installed
}
