//! Proves the libraries link and answer.

use core::ffi::CStr;

use avif_sys::*;

#[test]
fn has_a_decoder_and_an_encoder() {
    // SAFETY: the names are static strings or null; the objects are destroyed.
    unsafe {
        let version = CStr::from_ptr(avifVersion()).to_str().unwrap();
        assert!(version.starts_with("1."), "{version}");
        let decoder = avifCodecName(AVIF_CODEC_CHOICE_AUTO, AVIF_CODEC_FLAG_CAN_DECODE as avifCodecFlags);
        assert_eq!(CStr::from_ptr(decoder).to_str().unwrap(), "dav1d");
        let encoder = avifCodecName(AVIF_CODEC_CHOICE_AUTO, AVIF_CODEC_FLAG_CAN_ENCODE as avifCodecFlags);
        assert_eq!(CStr::from_ptr(encoder).to_str().unwrap(), "aom");
        let object = avifDecoderCreate();
        assert!(!object.is_null());
        avifDecoderDestroy(object);
        let object = avifEncoderCreate();
        assert!(!object.is_null());
        avifEncoderDestroy(object);
    }
}
