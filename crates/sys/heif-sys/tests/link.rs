//! Proves the libraries link and answer.

use core::ffi::CStr;

use heif_sys::*;

#[test]
fn has_the_codecs_the_build_asks_for() {
    // SAFETY: the version is a static string; the context is freed.
    unsafe {
        let version = CStr::from_ptr(heif_get_version()).to_str().unwrap();
        assert!(version.starts_with("1."), "{version}");
        let error = heif_init(core::ptr::null_mut());
        assert_eq!(error.code, heif_error_Ok);
        assert_ne!(heif_have_decoder_for_format(heif_compression_HEVC), 0, "libde265");
        assert_ne!(heif_have_encoder_for_format(heif_compression_HEVC), 0, "Kvazaar");
        assert_ne!(heif_have_decoder_for_format(heif_compression_JPEG), 0);
        assert_ne!(heif_have_encoder_for_format(heif_compression_JPEG), 0);
        assert_ne!(heif_have_decoder_for_format(heif_compression_JPEG2000), 0);
        assert_ne!(heif_have_encoder_for_format(heif_compression_JPEG2000), 0);
        assert_ne!(heif_have_decoder_for_format(heif_compression_uncompressed), 0);
        assert_ne!(heif_have_encoder_for_format(heif_compression_uncompressed), 0);
        // No AV1 or VVC through libheif: AVIF has its own codec
        assert_eq!(heif_have_encoder_for_format(heif_compression_AV1), 0);
        let context = heif_context_alloc();
        assert!(!context.is_null());
        heif_context_free(context);
    }
}
