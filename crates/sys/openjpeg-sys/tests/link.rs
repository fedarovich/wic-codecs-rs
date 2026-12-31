//! Proves the library links and answers.

use core::ffi::CStr;

use openjpeg_sys::*;

#[test]
fn creates_codecs() {
    // SAFETY: the version is a static string; the codecs are destroyed.
    unsafe {
        let version = CStr::from_ptr(opj_version()).to_str().unwrap();
        assert!(version.starts_with("2."), "{version}");
        assert_ne!(opj_has_thread_support(), 0);
        let decoder = opj_create_decompress(OPJ_CODEC_JP2);
        assert!(!decoder.is_null());
        opj_destroy_codec(decoder);
        let encoder = opj_create_compress(OPJ_CODEC_J2K);
        assert!(!encoder.is_null());
        opj_destroy_codec(encoder);
    }
}
