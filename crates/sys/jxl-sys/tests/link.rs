//! Proves the libraries link and answer.

use jxl_sys::*;

#[test]
fn creates_a_decoder_an_encoder_and_a_runner() {
    // SAFETY: a null memory manager selects the default allocator; every object is destroyed.
    unsafe {
        assert!(JxlDecoderVersion() >= 13_000);
        assert!(JxlEncoderVersion() >= 13_000);
        let decoder = JxlDecoderCreate(core::ptr::null());
        assert!(!decoder.is_null());
        JxlDecoderDestroy(decoder);
        let encoder = JxlEncoderCreate(core::ptr::null());
        assert!(!encoder.is_null());
        JxlEncoderDestroy(encoder);
        let runner = JxlThreadParallelRunnerCreate(core::ptr::null(), 2);
        assert!(!runner.is_null());
        JxlThreadParallelRunnerDestroy(runner);
    }
}
