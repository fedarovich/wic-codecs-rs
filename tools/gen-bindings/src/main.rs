//! Generates `crates/sys/<name>-sys/src/bindings.rs` from the headers vcpkg installed.
//!
//! Run it through `cargo xtask bindgen` after `cargo xtask deps`. It needs libclang: install LLVM and, when it is
//! not found, point `LIBCLANG_PATH` at its `bin` directory. The output is committed, so building the codecs needs
//! neither this tool nor clang.
//!
//! The declarations are the same for x86, x64 and arm64: layout tests are off, enumerations become plain
//! constants, and nothing the libraries declare here depends on the pointer size beyond `size_t`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use bindgen::{Abi, EnumVariation, RustEdition};

/// How the declarations of one library are generated.
struct Library {
    /// The directory name of the crate below `crates/sys`.
    crate_name: &'static str,
    /// The C source that includes the headers.
    header: &'static str,
    /// Include directories below `include/` of the installed tree, besides `include/` itself.
    include_dirs: &'static [&'static str],
    /// Preprocessor definitions: the ones a static build of the library needs.
    defines: &'static [&'static str],
    /// A regular expression for the functions, types and constants to declare.
    allow: &'static str,
    /// Functions to leave out.
    block_functions: &'static [&'static str],
    /// Whether the functions may unwind: the error handler of libjpeg leaves through a Rust panic.
    unwind: bool,
}

const LIBRARIES: &[Library] = &[
    Library {
        crate_name: "jpeg-sys",
        header: "#include <stddef.h>\n#include <stdio.h>\n#include <jpeglib.h>\n#include <jerror.h>\n",
        include_dirs: &[],
        defines: &[],
        allow: "^(jpeg|JPEG|j12|j16|J12|J16|jinit|j_|JCS|JDCT|JDITHER|JMSG|JERR|JWRN|JTRC|JPOOL|JBUF|DCTSIZE|NUM_|MAX_COMPS|\
                C_MAX|D_MAX|BITS_IN|J_|JSAMP|JBLOCK|JCOEF|JDIMENSION|JOCTET|JHUFF|JQUANT|jvirt|boolean|LIBJPEG_TURBO).*",
        block_functions: &["jpeg_stdio_.*"],
        unwind: true,
    },
    Library {
        crate_name: "webp-sys",
        header: "#include <webp/decode.h>\n#include <webp/encode.h>\n#include <webp/demux.h>\n#include <webp/mux.h>\n",
        include_dirs: &[],
        defines: &[],
        allow: "^(WebP|WEBP|VP8|MODE_).*",
        block_functions: &[],
        unwind: false,
    },
    Library {
        crate_name: "jxl-sys",
        header: "#include <jxl/decode.h>\n#include <jxl/encode.h>\n#include <jxl/thread_parallel_runner.h>\n\
                 #include <jxl/resizable_parallel_runner.h>\n#include <jxl/version.h>\n",
        include_dirs: &[],
        defines: &["JXL_STATIC_DEFINE", "JXL_THREADS_STATIC_DEFINE", "JXL_CMS_STATIC_DEFINE"],
        allow: "^(Jxl|JXL|JPEGXL).*",
        block_functions: &[],
        unwind: false,
    },
    Library {
        crate_name: "openjpeg-sys",
        header: "#include <openjpeg.h>\n",
        include_dirs: &["openjpeg-2.5"],
        defines: &["OPJ_STATIC"],
        allow: "^(opj|OPJ).*",
        block_functions: &[],
        unwind: false,
    },
    Library {
        crate_name: "jxr-sys",
        header: "#define WIN32 1\n#include <sal.h>\n#include <specstrings.h>\n#include <JXRGlue.h>\n",
        include_dirs: &["jxrlib"],
        defines: &[],
        allow: "^(PK|WMP|CWMI|CWMD|CWMT|CreateWS_|CloseWS_|PixelFormatLookup|GetPixelFormatFromHash|GetImageEncodeIID|\
                GetImageDecodeIID|GetIIDInfo|LOOKUP_|ERR|WMP_err|BITDEPTH|COLORFORMAT|ORIENTATION|SUBBAND|BITSTREAMFORMAT|\
                OVERLAP|SB_|BD_|Y_ONLY|YUV_|CMYK|CF_|NCOMPONENT|SPATIAL|FREQUENCY|OL_|O_|PROGRESSIVE|SEQUENTIAL|\
                ImageStr|Descriptive|DPK|WmpDE|tagWmp|tagPK|PixelInfo).*",
        block_functions: &[],
        unwind: false,
    },
    Library {
        crate_name: "avif-sys",
        header: "#include <avif/avif.h>\n",
        include_dirs: &[],
        defines: &[],
        allow: "^(avif|AVIF).*",
        block_functions: &[],
        unwind: false,
    },
    Library {
        crate_name: "heif-sys",
        header: "#include <libheif/heif.h>\n#include <libheif/heif_sequences.h>\n#include <libheif/heif_properties.h>\n\
                 #include <libheif/heif_items.h>\n",
        include_dirs: &[],
        defines: &["LIBHEIF_STATIC_BUILD"],
        allow: "^(heif|LIBHEIF).*",
        block_functions: &[],
        unwind: false,
    },
];

fn generate(library: &Library, installed: &Path, root: &Path) -> Result<(), String> {
    let include = installed.join("include");
    let mut builder = bindgen::Builder::default()
        .header_contents("wrapper.h", library.header)
        .clang_arg("--target=x86_64-pc-windows-msvc")
        .clang_arg(format!("-I{}", include.display()))
        .use_core()
        .layout_tests(false)
        .generate_comments(false)
        .derive_default(true)
        .derive_debug(false)
        .default_enum_style(EnumVariation::Consts)
        .prepend_enum_name(false)
        .rust_target(bindgen::RustTarget::stable(85, 0).map_err(|error| format!("{error:?}"))?)
        .rust_edition(RustEdition::Edition2024)
        .wrap_unsafe_ops(true)
        .rustfmt_configuration_file(Some(root.join("rustfmt.toml")))
        .allowlist_function(library.allow)
        .allowlist_type(library.allow)
        .allowlist_var(library.allow);
    for directory in library.include_dirs {
        builder = builder.clang_arg(format!("-I{}", include.join(directory).display()));
    }
    for define in library.defines {
        builder = builder.clang_arg(format!("-D{define}"));
    }
    for function in library.block_functions {
        builder = builder.blocklist_function(function);
    }
    if library.unwind {
        builder = builder.override_abi(Abi::CUnwind, ".*");
    }
    let bindings = builder.generate().map_err(|error| format!("{}: {error}", library.crate_name))?;
    let target = root.join("crates").join("sys").join(library.crate_name).join("src").join("bindings.rs");
    let text = format!(
        "// Generated by tools/gen-bindings (cargo xtask bindgen) from the headers of the library. Do not edit.\n\n{bindings}"
    );
    std::fs::write(&target, text.replace("\r\n", "\n"))
        .map_err(|error| format!("{}: {error}", target.display()))?;
    println!("wrote {}", target.display());
    Ok(())
}

fn main() -> ExitCode {
    // tools/gen-bindings -> the root of the repository
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the tool lies inside the repository");
    let mut arguments = std::env::args().skip(1);
    let installed = arguments.next().map_or_else(
        || root.join("vcpkg_installed").join("x64").join("x64-windows-static-release"),
        PathBuf::from,
    );
    let only: Vec<String> = arguments.collect();
    if !installed.join("include").is_dir() {
        eprintln!("error: {} has no include directory: run cargo xtask deps --arch x64", installed.display());
        return ExitCode::FAILURE;
    }
    for library in LIBRARIES {
        if !only.is_empty() && !only.iter().any(|name| name == library.crate_name) {
            continue;
        }
        // The headers of the HEIC libraries are only there after a build with them
        if library.crate_name == "heif-sys" && !installed.join("include").join("libheif").is_dir() {
            println!("skipped {}: the libraries were built without HEIC", library.crate_name);
            continue;
        }
        if let Err(error) = generate(library, &installed, root) {
            eprintln!("error: {error}");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
