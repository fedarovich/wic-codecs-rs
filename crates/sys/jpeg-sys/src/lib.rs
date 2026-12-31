//! Raw bindings to libjpeg-turbo (the libjpeg API, 8-, 12- and 16-bit samples).
//!
//! The declarations in `bindings.rs` are generated from the headers of the library by `cargo xtask bindgen`;
//! see `tools/gen-bindings`.

#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, missing_docs, unreachable_pub)]
#![allow(clippy::all, clippy::undocumented_unsafe_blocks, clippy::missing_safety_doc, unsafe_op_in_unsafe_fn)]
#![allow(rustdoc::all)]

mod bindings;

pub use bindings::*;
