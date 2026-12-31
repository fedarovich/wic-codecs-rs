//! The streams of the library, over the stream of the caller.

use std::ffi::c_void;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};

use jxr_sys::*;
use wic_codecs_core::{Sink, Source};

/// What a stream of the library is made of.
pub(crate) trait Io {
    /// Reads as many of the bytes as there are, and returns how many.
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize>;
    fn write(&mut self, buffer: &[u8]) -> io::Result<()>;
    fn seek(&mut self, position: u64) -> io::Result<()>;
    fn position(&mut self) -> io::Result<u64>;
}

fn read_all(source: &mut (impl Read + ?Sized), buffer: &mut [u8]) -> io::Result<usize> {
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
}

/// The file a decoder reads.
pub(crate) struct Reader(pub(crate) Box<dyn Source>);

impl Io for Reader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        read_all(&mut self.0, buffer)
    }

    fn write(&mut self, _: &[u8]) -> io::Result<()> {
        Err(io::Error::other("the stream is read only"))
    }

    fn seek(&mut self, position: u64) -> io::Result<()> {
        self.0.seek(SeekFrom::Start(position)).map(|_| ())
    }

    fn position(&mut self) -> io::Result<u64> {
        self.0.stream_position()
    }
}

/// The file an encoder writes, which for the library starts where the sink was when the frame began.
pub(crate) struct Writer {
    pub(crate) sink: Box<dyn Sink>,
    pub(crate) base: u64,
    /// What the library writes goes nowhere: an encoding that is given up is only run to its end.
    pub(crate) discard: bool,
}

impl Io for Writer {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("the stream is write only"))
    }

    fn write(&mut self, buffer: &[u8]) -> io::Result<()> {
        if self.discard { Ok(()) } else { self.sink.write_all(buffer) }
    }

    fn seek(&mut self, position: u64) -> io::Result<()> {
        if self.discard {
            return Ok(());
        }
        self.sink.seek(SeekFrom::Start(self.base + position)).map(|_| ())
    }

    fn position(&mut self) -> io::Result<u64> {
        Ok(self.sink.stream_position()?.saturating_sub(self.base))
    }
}

/// Memory the library writes the alpha plane to until the image before it is complete.
#[derive(Default)]
pub(crate) struct Memory(Cursor<Vec<u8>>);

impl Io for Memory {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        read_all(&mut self.0, buffer)
    }

    fn write(&mut self, buffer: &[u8]) -> io::Result<()> {
        self.0
            .get_mut()
            .try_reserve(buffer.len())
            .map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
        self.0.write_all(buffer)
    }

    fn seek(&mut self, position: u64) -> io::Result<()> {
        self.0.set_position(position);
        Ok(())
    }

    fn position(&mut self) -> io::Result<u64> {
        Ok(self.0.position())
    }
}

/// A stream of the library: its structure of callbacks, then what they work on.
#[repr(C)]
pub(crate) struct Stream<T: Io> {
    raw: WMPStream,
    pub(crate) io: T,
    /// The first error of the stream since it was last taken.
    pub(crate) error: Option<io::Error>,
}

impl<T: Io> Stream<T> {
    /// Makes a stream, on the heap: the library keeps its address.
    pub(crate) fn new(io: T) -> Box<Self> {
        Box::new(Self {
            raw: WMPStream {
                // SAFETY: the state of the stream is for the streams of the library, which this is not; all
                // zeros is a valid value of it.
                state: unsafe { std::mem::zeroed() },
                fMem: 0,
                Close: Some(close),
                EOS: Some(at_end),
                Read: Some(read::<T>),
                Write: Some(write::<T>),
                SetPos: Some(set_position::<T>),
                GetPos: Some(get_position::<T>),
            },
            io,
            error: None,
        })
    }

    /// Returns the stream as the library takes it. The pointer is good for the whole of the stream.
    pub(crate) fn raw(self: &mut Box<Self>) -> *mut WMPStream {
        (&raw mut **self).cast()
    }

    /// Runs an operation on the stream, keeping the first error and stopping panics at the boundary.
    fn run<R>(&mut self, operation: impl FnOnce(&mut T) -> io::Result<R>) -> Option<R> {
        if self.error.is_some() {
            return None;
        }
        match catch_unwind(AssertUnwindSafe(|| operation(&mut self.io))) {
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

const FAILED: ERR = WMP_errFileIO as ERR;

// The streams are owned on this side: there is nothing for the library to close
unsafe extern "C" fn close(_: *mut *mut WMPStream) -> ERR {
    0
}

unsafe extern "C" fn at_end(_: *mut WMPStream) -> Bool {
    0
}

unsafe extern "C" fn read<T: Io>(me: *mut WMPStream, buffer: *mut c_void, size: usize) -> ERR {
    // SAFETY: the stream is the first field of a `Stream<T>`, which the pointer was made from, and the
    // buffer is valid for `size` bytes.
    let (stream, buffer) =
        unsafe { (&mut *me.cast::<Stream<T>>(), std::slice::from_raw_parts_mut(buffer.cast::<u8>(), size)) };
    let read = stream.run(|io| io.read(buffer)).unwrap_or(0);
    // The library reads ahead past the end of a file, and then takes what there is
    buffer[read..].fill(0);
    if read == size { 0 } else { FAILED }
}

unsafe extern "C" fn write<T: Io>(me: *mut WMPStream, buffer: *const c_void, size: usize) -> ERR {
    // SAFETY: as for reading; the buffer holds `size` bytes.
    let (stream, buffer) =
        unsafe { (&mut *me.cast::<Stream<T>>(), std::slice::from_raw_parts(buffer.cast::<u8>(), size)) };
    stream.run(|io| io.write(buffer)).map_or(FAILED, |()| 0)
}

unsafe extern "C" fn set_position<T: Io>(me: *mut WMPStream, position: usize) -> ERR {
    // SAFETY: as for reading.
    let stream = unsafe { &mut *me.cast::<Stream<T>>() };
    stream.run(|io| io.seek(position as u64)).map_or(FAILED, |()| 0)
}

unsafe extern "C" fn get_position<T: Io>(me: *mut WMPStream, position: *mut usize) -> ERR {
    // SAFETY: as for reading; the library passes a place for the position.
    let (stream, position) = unsafe { (&mut *me.cast::<Stream<T>>(), &mut *position) };
    match stream.run(Io::position).map(usize::try_from) {
        Some(Ok(value)) => {
            *position = value;
            0
        }
        _ => FAILED,
    }
}
