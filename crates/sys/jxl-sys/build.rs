//! Links the static libraries vcpkg built.

include!("../build_common.rs");

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../build_common.rs");
    link_native(&["jxl", "jxl_threads", "jxl_cms", "hwy", "lcms2", "brotlienc", "brotlidec", "brotlicommon"]);
}
