//! Proves the libraries link and answer.

use webp_sys::*;

#[test]
fn reports_versions() {
    // SAFETY: the functions take no arguments and only read constants.
    unsafe {
        assert!(WebPGetDecoderVersion() >= 0x010600);
        assert!(WebPGetEncoderVersion() >= 0x010600);
        assert!(WebPGetDemuxVersion() >= 0x010600);
        assert!(WebPGetMuxVersion() >= 0x010600);
    }
}

#[test]
fn initializes_a_configuration() {
    let mut config = WebPConfig::default();
    // SAFETY: the configuration is a valid structure of the size the ABI version stands for.
    let ok = unsafe {
        WebPConfigInitInternal(&mut config, WEBP_PRESET_DEFAULT, 75.0, WEBP_ENCODER_ABI_VERSION as i32)
    };
    assert_ne!(ok, 0);
    assert_eq!(config.quality, 75.0);
}
