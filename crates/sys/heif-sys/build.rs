//! Links the static libraries vcpkg built.

include!("../build_common.rs");

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../build_common.rs");
    link_native(&[
        "heif",
        "libde265",
        "libkvazaar",
        "jpeg",
        "openjp2",
        "brotlienc",
        "brotlidec",
        "brotlicommon",
        "libzs",
    ]);
}
