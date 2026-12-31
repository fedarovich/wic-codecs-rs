//! Proves the libraries link and answer.

use jxr_sys::*;

#[test]
fn creates_the_factories() {
    // SAFETY: the factories are created into valid pointers and released through their own methods.
    unsafe {
        let mut factory: *mut PKFactory = core::ptr::null_mut();
        assert_eq!(PKCreateFactory(&mut factory, PK_SDK_VERSION), 0);
        assert!(!factory.is_null());
        assert_eq!(PKCreateFactory_Release(&mut factory), 0);
        let mut codecs: *mut PKCodecFactory = core::ptr::null_mut();
        assert_eq!(PKCreateCodecFactory(&mut codecs, WMP_SDK_VERSION), 0);
        assert!(!codecs.is_null());
        assert_eq!(PKCreateCodecFactory_Release(&mut codecs), 0);
    }
}
