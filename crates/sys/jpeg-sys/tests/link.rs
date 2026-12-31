//! Proves the library links and answers.

use jpeg_sys::*;

#[test]
fn creates_a_compressor_and_a_decompressor() {
    // SAFETY: the structures are zero-initialized as libjpeg expects and destroyed before they go out of scope.
    unsafe {
        let mut errors: jpeg_error_mgr = core::mem::zeroed();
        let mut compress: jpeg_compress_struct = core::mem::zeroed();
        compress.err = jpeg_std_error(&mut errors);
        jpeg_CreateCompress(&mut compress, JPEG_LIB_VERSION as i32, size_of::<jpeg_compress_struct>());
        jpeg_destroy_compress(&mut compress);
        let mut decompress: jpeg_decompress_struct = core::mem::zeroed();
        decompress.err = jpeg_std_error(&mut errors);
        jpeg_CreateDecompress(&mut decompress, JPEG_LIB_VERSION as i32, size_of::<jpeg_decompress_struct>());
        jpeg_destroy_decompress(&mut decompress);
    }
    assert!(LIBJPEG_TURBO_VERSION_NUMBER >= 3_000_000);
}
