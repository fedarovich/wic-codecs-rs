//! What the decoder and the encoder share.

use std::ffi::c_void;

use jxl_sys::*;
use wic_codecs_core::{PixelFormat, Sample, Settings};

/// The thread pool of the library, when more than one thread may be used.
pub(crate) struct Runner(*mut c_void);

impl Runner {
    /// Creates a pool with as many threads as the settings allow for an image of so many pixels; `None` for
    /// one thread, where the library works on the thread that calls it.
    pub(crate) fn new(pixels: u64) -> Option<Self> {
        // From about a quarter of a megapixel on the threads gain more than it takes to start them
        let threads = Settings::get().threads_for(pixels, 1 << 16) as usize;
        if threads < 2 {
            return None;
        }
        // SAFETY: a null memory manager selects the default one.
        let runner = unsafe { JxlThreadParallelRunnerCreate(std::ptr::null(), threads) };
        (!runner.is_null()).then_some(Self(runner))
    }

    /// Returns the pointer the library is given together with [`JxlThreadParallelRunner`].
    pub(crate) fn opaque(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        // SAFETY: the runner was created by the library and is destroyed once, after its user.
        unsafe { JxlThreadParallelRunnerDestroy(self.0) };
    }
}

/// Returns how the library is told about the samples of a pixel format: its channels in the order red, green,
/// blue, alpha.
pub(crate) fn layout(format: PixelFormat) -> Option<JxlPixelFormat> {
    let data_type = match format.sample() {
        Sample::U8 => JXL_TYPE_UINT8,
        Sample::U16 => JXL_TYPE_UINT16,
        Sample::F16 => JXL_TYPE_FLOAT16,
        Sample::F32 => JXL_TYPE_FLOAT,
        _ => return None,
    };
    Some(JxlPixelFormat {
        num_channels: format.channels(),
        data_type,
        endianness: JXL_NATIVE_ENDIAN,
        align: 0,
    })
}
