//! The streams and the codec of the library, over the stream of the caller.

use std::ffi::{CStr, c_char, c_void};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};

use openjpeg_sys::*;
use wic_codecs_core::{Error, Sink, Source};

/// The size of the buffer the library reads and writes through.
const BUFFER: usize = 256 * 1024;

/// What the callbacks of a stream of the library work on.
pub(crate) struct Io<T: ?Sized> {
    /// Where position 0 of the library is in the stream.
    pub(crate) base: u64,
    pub(crate) error: Option<io::Error>,
    pub(crate) inner: T,
}

impl<T: ?Sized> Io<T> {
    /// Runs an operation on the stream, keeping the first error and stopping panics at the boundary.
    fn run<R>(&mut self, operation: impl FnOnce(&mut T, u64) -> io::Result<R>) -> Option<R> {
        if self.error.is_some() {
            return None;
        }
        let base = self.base;
        match catch_unwind(AssertUnwindSafe(|| operation(&mut self.inner, base))) {
            Ok(Ok(value)) => Some(value),
            Ok(Err(error)) => {
                self.error = Some(error);
                None
            }
            Err(_) => {
                self.error = Some(io::Error::other("the stream panicked"));
                None
            }
        }
    }
}

/// The stream a file is read from.
pub(crate) type Input = Io<Box<dyn Source>>;
/// The stream a file is written to.
pub(crate) type Output = Io<Box<dyn Sink>>;

unsafe extern "C" fn read(buffer: *mut c_void, size: usize, data: *mut c_void) -> usize {
    // SAFETY: the user data is the input, and the buffer is valid for `size` bytes.
    let (input, buffer) =
        unsafe { (&mut *data.cast::<Input>(), std::slice::from_raw_parts_mut(buffer.cast::<u8>(), size)) };
    let read = input.run(|source, _| {
        let mut filled = 0;
        while filled < buffer.len() {
            match source.read(&mut buffer[filled..]) {
                Ok(0) => break,
                Ok(count) => filled += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(filled)
    });
    // The end of the stream and an error are both "nothing read"
    read.filter(|read| *read > 0).unwrap_or(usize::MAX)
}

unsafe extern "C" fn skip_input(count: i64, data: *mut c_void) -> i64 {
    // SAFETY: the user data is the input.
    let input = unsafe { &mut *data.cast::<Input>() };
    input.run(|source, _| source.seek(SeekFrom::Current(count))).map_or(-1, |_| count)
}

unsafe extern "C" fn seek_input(position: i64, data: *mut c_void) -> OPJ_BOOL {
    // SAFETY: the user data is the input.
    let input = unsafe { &mut *data.cast::<Input>() };
    let moved = input.run(|source, base| source.seek(SeekFrom::Start(base.saturating_add_signed(position))));
    OPJ_BOOL::from(moved.is_some())
}

unsafe extern "C" fn write(buffer: *mut c_void, size: usize, data: *mut c_void) -> usize {
    // SAFETY: the user data is the output, and the buffer holds `size` bytes.
    let (output, buffer) =
        unsafe { (&mut *data.cast::<Output>(), std::slice::from_raw_parts(buffer.cast::<u8>(), size)) };
    output.run(|sink, _| sink.write_all(buffer)).map_or(usize::MAX, |()| size)
}

unsafe extern "C" fn skip_output(count: i64, data: *mut c_void) -> i64 {
    // SAFETY: the user data is the output.
    let output = unsafe { &mut *data.cast::<Output>() };
    output.run(|sink, _| sink.seek(SeekFrom::Current(count))).map_or(-1, |_| count)
}

unsafe extern "C" fn seek_output(position: i64, data: *mut c_void) -> OPJ_BOOL {
    // SAFETY: the user data is the output.
    let output = unsafe { &mut *data.cast::<Output>() };
    let moved = output.run(|sink, base| sink.seek(SeekFrom::Start(base.saturating_add_signed(position))));
    OPJ_BOOL::from(moved.is_some())
}

/// A stream of the library. It refers to an [`Io`] that must outlive it.
pub(crate) struct Stream(pub(crate) *mut opj_stream_t);

impl Stream {
    /// Makes a stream that reads `length` bytes of a source from its `base`.
    ///
    /// # Safety
    ///
    /// The input must stay where it is, and unused otherwise, for as long as the stream lives.
    pub(crate) unsafe fn input(input: *mut Input, length: u64) -> Result<Self, Error> {
        // SAFETY: the stream is created by the library and given callbacks that match what it is told to
        // pass them.
        unsafe {
            let stream = opj_stream_create(BUFFER, OPJ_TRUE as OPJ_BOOL);
            if stream.is_null() {
                return Err(Error::OutOfMemory("OpenJPEG cannot create a stream".into()));
            }
            opj_stream_set_user_data(stream, input.cast(), None);
            opj_stream_set_user_data_length(stream, length);
            opj_stream_set_read_function(stream, Some(read));
            opj_stream_set_skip_function(stream, Some(skip_input));
            opj_stream_set_seek_function(stream, Some(seek_input));
            Ok(Self(stream))
        }
    }

    /// Makes a stream that writes to a sink from its `base`.
    ///
    /// # Safety
    ///
    /// The output must stay where it is, and unused otherwise, for as long as the stream lives.
    pub(crate) unsafe fn output(output: *mut Output) -> Result<Self, Error> {
        // SAFETY: as for an input.
        unsafe {
            let stream = opj_stream_create(BUFFER, OPJ_FALSE as OPJ_BOOL);
            if stream.is_null() {
                return Err(Error::OutOfMemory("OpenJPEG cannot create a stream".into()));
            }
            opj_stream_set_user_data(stream, output.cast(), None);
            opj_stream_set_write_function(stream, Some(write));
            opj_stream_set_skip_function(stream, Some(skip_output));
            opj_stream_set_seek_function(stream, Some(seek_output));
            Ok(Self(stream))
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: the stream was created by the library and is destroyed once.
        unsafe { opj_stream_destroy(self.0) };
    }
}

/// A compressor or decompressor of the library, with the errors it reports.
pub(crate) struct Codec {
    pub(crate) raw: *mut opj_codec_t,
    /// On the heap: the library keeps a pointer to it.
    messages: Box<Messages>,
}

/// What a codec has reported and nobody has asked for yet.
#[derive(Default)]
struct Messages(String);

unsafe extern "C" fn on_error(message: *const c_char, data: *mut c_void) {
    // SAFETY: the user data is the string of the codec, and the message is a C string.
    let (Messages(messages), message) = unsafe { (&mut *data.cast::<Messages>(), CStr::from_ptr(message)) };
    if messages.len() < 2000 {
        if !messages.is_empty() {
            messages.push_str("; ");
        }
        messages.push_str(message.to_string_lossy().trim_end());
    }
}

impl Codec {
    /// Wraps a codec the library has just created.
    pub(crate) fn new(raw: *mut opj_codec_t) -> Result<Self, Error> {
        if raw.is_null() {
            return Err(Error::OutOfMemory("OpenJPEG cannot create a codec".into()));
        }
        let mut codec = Self { raw, messages: Box::default() };
        // SAFETY: the codec is valid, and the string it reports to lives as long as it does, on the heap.
        unsafe { opj_set_error_handler(raw, Some(on_error), (&raw mut *codec.messages).cast()) };
        Ok(codec)
    }

    /// Returns what the library has reported since the last call, or a default.
    pub(crate) fn message(&mut self, default: &str) -> String {
        let message = std::mem::take(&mut self.messages.0);
        if message.is_empty() { default.to_owned() } else { message }
    }
}

impl Drop for Codec {
    fn drop(&mut self) {
        // SAFETY: the codec was created by the library and is destroyed once.
        unsafe { opj_destroy_codec(self.raw) };
    }
}

/// An image of the library: the description of the components, with or without their samples.
pub(crate) struct Image(pub(crate) *mut opj_image_t);

impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: the image was created by the library and is destroyed once; null is allowed.
        unsafe { opj_image_destroy(self.0) };
    }
}
