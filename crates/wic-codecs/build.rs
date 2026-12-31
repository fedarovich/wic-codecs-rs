//! Linker settings of the codec DLL.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // rustc exports the four COM entry points by name, which is what COM looks for; the linker would rather
    // have them marked PRIVATE in a module definition file, which only keeps them out of an import library
    // nobody links against
    println!("cargo:rustc-cdylib-link-arg=/IGNORE:4104");
}
