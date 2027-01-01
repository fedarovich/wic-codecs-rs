# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

A Windows Imaging Component (WIC) codec DLL, `WicCodecsRs.dll`, written in Rust on top of the reference C/C++
libraries of the formats: JPEG, WebP, JPEG XL, JPEG 2000, JPEG XR, AVIF and HEIC, each with a decoder and an
encoder. It is an in-process COM server that other programs load, shipped as MSI installers for x86, x64 and
ARM64. Windows only; the development machine is x64.

`README.md` is the user documentation (formats, options, identifiers, settings, build) and is the place to look
up how a feature is meant to behave.

## Commands

Everything beyond plain Cargo is a `cargo xtask <task>` (`xtask/src/`); `cargo xtask --help` lists the tasks.

The native libraries must be built once per architecture before anything compiles. The `*-sys` build scripts
fail with a message that names this command when they are missing:

```powershell
cargo xtask deps --arch x64
```

Plain Cargo commands build for the host (x64) and link `vcpkg_installed/x64`. Another architecture needs
`--target i686-pc-windows-msvc` or `aarch64-pc-windows-msvc`, or the `--arch x86|x64|arm64` option of an xtask.

| Purpose | Command |
|---|---|
| Format check | `cargo fmt --all --check` |
| Lint (CI fails on warnings) | `cargo clippy --workspace --all-targets --locked -- -D warnings` |
| All tests of an architecture | `cargo xtask test --arch x64` |
| Tests of one crate | `cargo test -p wic-codec-jxl` |
| One integration test file | `cargo test -p wic-codecs-tests --test jxl` |
| One test | `cargo test -p wic-codecs-tests --test jxl round_trip -- --exact` |
| Release DLL into `artifacts/<flavor>/bin/<arch>` | `cargo xtask build --arch x64` |
| Integration tests against that DLL | `cargo xtask test --arch x64 --dll` |
| Generated README sections up to date? | `cargo xtask readme --check` (`cargo xtask readme` rewrites them) |
| DLLs, forwarder and installers | `cargo xtask dist --arch x86,x64,arm64` |
| Benchmarks | `cargo bench -p wic-codecs-bench` |

- **Two flavors.** HEIC is the default feature `heic`. The flavor without it is `--no-heic` on every xtask
  (output under `artifacts/noheic` instead of `artifacts/heic`). In plain Cargo it is
  `--workspace --exclude wic-codec-heif --exclude wcr-heif-sys --no-default-features`. vcpkg removes the HEIC
  libraries from `vcpkg_installed/` when the other flavor is built, so switching flavors means running
  `cargo xtask deps` again with or without `--no-heic` (fast: restored from vcpkg's cache).
- **Installers** need the .NET SDK and WiX Toolset 7, which only builds once its licence (the OSMF EULA) is
  accepted. `cargo xtask dist --accept-wix-eula` states that acceptance: do not pass it unless the user has
  accepted the licence. `--no-installer` stops before the MSI. In GitHub Actions the repository variable
  `WIX_ACCEPT_EULA=wix7` does the same.
- **ARM64** is cross-built here but cannot run here: `cargo xtask test-bundle --arch arm64` copies the test
  programs to `artifacts/<flavor>/tests/arm64`, and `tools/run-tests.ps1` runs them on an ARM64 machine (CI does
  this on a `windows-11-arm` runner). `tools/test-installer.ps1` installs an MSI, checks the registration and
  removes it; with `-Upgrade` and the MSI of a later version (`cargo xtask dist --upgrade-installer`) it also
  replaces an installation and checks that its settings are kept.
- `cargo xtask bindgen` regenerates the committed FFI declarations (`crates/sys/*/src/bindings.rs`) after a
  change of library versions; it needs LLVM.

## Architecture

Three layers, each a group of crates:

1. **`crates/sys/*-sys`** (packages `wcr-<name>-sys`): committed bindgen output plus a build script that links
   the static libraries from `vcpkg_installed/<arch>/<arch>-windows-static-release`. The scripts share
   `crates/sys/build_common.rs` through `include!`.
2. **`crates/codecs/wic-codec-<format>`**: one backend per format. Each exposes `open(Box<dyn Source>)` and
   `create(Box<dyn Sink>)` and implements the `Decoder` and `Encoder` traits of `wic-codecs-core`
   (`src/codec.rs`). Backends know nothing about COM.
3. **`crates/wic-codecs`** (library name `WicCodecsRs`, `cdylib` + `rlib`): the COM layer. It implements the WIC
   interfaces (decoder, frame, encoder, property bag, metadata block reader/writer) over the traits, and
   `backends.rs` is the only place that maps a format to its backend.

**`wic-codecs-core` holds the format table** (`src/formats/mod.rs`, encoder options in `src/formats/options.rs`):
extensions, MIME types, signatures, GUIDs, pixel formats and options of every format. It is the single source of
truth, and these are all derived from it and never edited by hand:

- the registry content (`registration.rs`), used by `DllRegisterServer` and by the installer;
- the WiX source of the registration (`cargo xtask wxs`, written to `artifacts/<flavor>/generated/`);
- the README sections between `<!-- generated:<name> -->` markers (`cargo xtask readme`);
- every GUID: `5752KKFF-C462-495D-95EB-C7EB4D4158AB`, `KK` the kind (decoder, encoder, container…) and `FF`
  the number of the format.

So adding a format or an encoder option means changing the table, the backend and `backends.rs`, then running
`cargo xtask readme`. The version comes from `[workspace.package]` in `Cargo.toml` (`formats::VERSION`).

**Native libraries** are vcpkg ports in manifest mode (`vcpkg.json`, pinned baseline) built with the overlay
triplets in `triplets/`: static libraries, static C runtime, release only. `.cargo/config.toml` sets `crt-static`
to match, so the DLL depends on nothing but Windows. `vcpkg-overlay/aom` replaces vcpkg's libaom port to build
its ARM64 (NEON) code. `cargo xtask notices` collects the licences of what was actually linked.

**The build task checks what was linked.** `crates/wic-codecs/build.rs` makes the linker write a map file;
`cargo xtask build` reads the map that belongs to the DLL (matched by PE time stamp) and fails when the flavor
without HEIC holds a symbol of libheif, libde265 or Kvazaar, or the flavor with HEIC holds none.

**Windows on ARM.** 64-bit ARM64 and emulated x64 processes read the same registry path, so the registered
`WicCodecsRs.dll` there is a code-free ARM64X forwarder (`forwarder/`, `cargo xtask forwarder`) to
`WicCodecsRs_arm64.dll` or `WicCodecsRs_x64.dll` next to it. See `forwarder/README.md`.

**Installer** (`installer/`): `Package.wxs` is written by hand; the per-format registration is the generated
`Formats.g.wxs`. One MSI per architecture and flavor, per-user or per-machine, with a feature per format
(`Format<Key>`).

**Tests.** Backend crates have their own round-trip tests. `crates/wic-codecs-tests` drives the codecs through
the WIC factory of Windows as an application does. Its harness (`src/lib.rs`) uses the codecs linked into the
test program, or, when `WICCODECSRS_DLL` names a built DLL, loads that DLL through `DllGetClassObject`:
`cargo xtask test --dll` sets it. `wic_codecs_core::testing` has the shared test images and comparisons.

## Rules of this codebase

- **No panic or foreign exception may leave the DLL.** It runs inside other programs: every COM method runs
  inside `error::guard` (`crates/wic-codecs/src/error.rs`), and the release profile keeps `panic = "unwind"`
  for that reason.
- **Tests never write to the registry of the machine.** Registration is tested in a redirected hive
  (`tests/registration.rs`). `tests/registered.rs` only reads, is `#[ignore]`, and is for a machine where an
  installer was run.
- Workspace lints (`Cargo.toml`): `missing_docs`, `unsafe_op_in_unsafe_fn`, `undocumented_unsafe_blocks` and
  `missing_safety_doc` are denied, so every item has a doc comment and every `unsafe` block a `// SAFETY:`
  comment. `unwrap_used` warns outside tests. Lines are 110 wide (`rustfmt.toml`).
- Memory matters more than convenience: images are large, so backends stream rows and allocate through the
  checked helpers of `wic-codecs-core` (`memory.rs`) instead of holding extra copies.
- A change to the format table, the options or the identifiers needs `cargo xtask readme`; CI fails when the
  README is out of date. The benchmark tables of the README are made by `cargo xtask bench-report --readme`.
- Commits: one per major feature or change, and no `Co-Authored-By` or similar attribution lines in commit
  messages.

## Releases

`release.yml` runs on a tag `v<version>`, runs all of `ci.yml`, and publishes a GitHub release with the six
installers and `SHA256SUMS.txt`. The tag must equal the workspace version or the build fails. Setting a version
touches four places: `version` in `Cargo.toml`, `Cargo.lock`, the default `ProductVersion` in
`installer/WicCodecsRs.Installer.wixproj`, and the `msiexec` examples in `README.md`.
