//! The file, as the library reads it.

use std::ffi::{c_int, c_void};
use std::io::{self, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};

use heif_sys::*;
use wic_codecs_core::Source;

/// A stream and where the library is in it.
pub(crate) struct Input {
    pub(crate) source: Box<dyn Source>,
    pub(crate) length: u64,
    position: u64,
    /// Why the stream could not be read, when it could not.
    pub(crate) error: Option<io::Error>,
}

impl Input {
    pub(crate) fn new(source: Box<dyn Source>, length: u64) -> Self {
        Self { source, length, position: 0, error: None }
    }

    /// Starts over, for a file that is read again.
    pub(crate) fn rewind(&mut self) {
        self.position = 0;
        self.error = None;
    }
}

unsafe extern "C" fn get_position(userdata: *mut c_void) -> i64 {
    // SAFETY: the library passes the pointer it was given with the reader: an `Input` that outlives it.
    let input = unsafe { &*userdata.cast::<Input>() };
    input.position as i64
}

unsafe extern "C" fn read(data: *mut c_void, size: usize, userdata: *mut c_void) -> c_int {
    // SAFETY: as above; the library passes a buffer of `size` bytes.
    let (input, out) =
        unsafe { (&mut *userdata.cast::<Input>(), std::slice::from_raw_parts_mut(data.cast::<u8>(), size)) };
    if input.error.is_some() || size as u64 > input.length.saturating_sub(input.position) {
        out.fill(0);
        return 1;
    }
    let position = input.position;
    let result = catch_unwind(AssertUnwindSafe(|| {
        input.source.seek(SeekFrom::Start(position))?;
        input.source.read_exact(out)
    }));
    match result {
        Ok(Ok(())) => {
            input.position += size as u64;
            0
        }
        failure => {
            out.fill(0);
            input.error = Some(match failure {
                Ok(Err(error)) => error,
                _ => io::Error::other("the stream panicked"),
            });
            1
        }
    }
}

unsafe extern "C" fn seek(position: i64, userdata: *mut c_void) -> c_int {
    // SAFETY: as above.
    let input = unsafe { &mut *userdata.cast::<Input>() };
    match u64::try_from(position) {
        Ok(position) if position <= input.length => {
            input.position = position;
            0
        }
        _ => 1,
    }
}

unsafe extern "C" fn wait_for_file_size(target: i64, userdata: *mut c_void) -> heif_reader_grow_status {
    // SAFETY: as above.
    let input = unsafe { &*userdata.cast::<Input>() };
    // The file is complete: it has the size, or it never will
    if u64::try_from(target).is_ok_and(|target| target <= input.length) {
        heif_reader_grow_status_size_reached
    } else {
        heif_reader_grow_status_size_beyond_eof
    }
}

/// The reader the library is given with an [`Input`].
pub(crate) static READER: heif_reader = heif_reader {
    reader_api_version: 1,
    get_position: Some(get_position),
    read: Some(read),
    seek: Some(seek),
    wait_for_file_size: Some(wait_for_file_size),
    request_range: None,
    preload_range_hint: None,
    release_file_range: None,
    release_error_msg: None,
};
