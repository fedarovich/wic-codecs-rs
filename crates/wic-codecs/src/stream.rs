//! The stream of the host as a [`std::io`] stream, behind a buffer.
//!
//! Every call into an `IStream` crosses a COM boundary and often a process boundary as well, and the libraries
//! read and write in small pieces. The buffer turns those into calls of 64 KB.

use std::io::{self, Read, Seek, SeekFrom, Write};

use windows::Win32::Foundation::{S_FALSE, S_OK};
use windows::Win32::System::Com::{IStream, STREAM_SEEK_CUR, STREAM_SEEK_END, STREAM_SEEK_SET};

/// The size of the read-ahead and write-behind buffers.
const BUFFER_SIZE: usize = 64 * 1024;

/// An `IStream` that moves between threads with the codec that owns it.
struct HostStream(IStream);

// SAFETY: the codecs are registered with `ThreadingModel=Both`, so the host hands them a stream it lets them
// call on whatever thread it calls the codec on. The stream is only used under the lock of the codec, one call
// at a time.
unsafe impl Send for HostStream {}

impl HostStream {
    fn seek(&self, offset: i64, origin: windows::Win32::System::Com::STREAM_SEEK) -> io::Result<u64> {
        let mut position = 0u64;
        // SAFETY: `position` is valid for the write of the new position.
        unsafe { self.0.Seek(offset, origin, Some(&mut position)) }.map_err(io::Error::other)?;
        Ok(position)
    }

    fn read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        let length = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        let mut read = 0u32;
        // SAFETY: the buffer is valid for writes of `length` bytes and `read` for the count.
        let result = unsafe { self.0.Read(buffer.as_mut_ptr().cast(), length, Some(&mut read)) };
        // S_FALSE reports the end of the stream: fewer bytes than asked for
        if result == S_OK || result == S_FALSE {
            Ok((read as usize).min(buffer.len()))
        } else {
            Err(io::Error::other(windows_core::Error::from_hresult(result)))
        }
    }

    fn write_all(&self, mut data: &[u8]) -> io::Result<()> {
        while !data.is_empty() {
            let length = u32::try_from(data.len()).unwrap_or(u32::MAX);
            let mut written = 0u32;
            // SAFETY: the data is valid for reads of `length` bytes and `written` for the count.
            let result = unsafe { self.0.Write(data.as_ptr().cast(), length, Some(&mut written)) };
            if result.is_err() {
                return Err(io::Error::other(windows_core::Error::from_hresult(result)));
            }
            if written == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            data = &data[(written as usize).min(data.len())..];
        }
        Ok(())
    }
}

/// Reads the stream of the host from its beginning.
pub(crate) struct StreamReader {
    stream: HostStream,
    buffer: Box<[u8]>,
    /// The position in the stream of the first byte of the buffer.
    start: u64,
    /// The number of bytes in the buffer.
    filled: usize,
    /// The read position inside the buffer.
    offset: usize,
    /// Where the stream of the host stands, when that is known.
    physical: Option<u64>,
    /// The length of the stream, once asked for.
    length: Option<u64>,
}

impl StreamReader {
    /// Wraps a stream. Reading starts at the beginning of the stream, wherever the stream stands.
    pub(crate) fn new(stream: IStream) -> Self {
        Self {
            stream: HostStream(stream),
            buffer: vec![0; BUFFER_SIZE].into_boxed_slice(),
            start: 0,
            filled: 0,
            offset: 0,
            physical: None,
            length: None,
        }
    }

    fn position(&self) -> u64 {
        self.start + self.offset as u64
    }

    fn length(&mut self) -> io::Result<u64> {
        if let Some(length) = self.length {
            return Ok(length);
        }
        let length = self.stream.seek(0, STREAM_SEEK_END)?;
        self.physical = Some(length);
        self.length = Some(length);
        Ok(length)
    }

    /// Reads from the stream of the host at the logical position.
    fn read_host(
        stream: &HostStream,
        physical: &mut Option<u64>,
        position: u64,
        buffer: &mut [u8],
    ) -> io::Result<usize> {
        if *physical != Some(position) {
            let offset = i64::try_from(position).map_err(|_| io::ErrorKind::InvalidInput)?;
            stream.seek(offset, STREAM_SEEK_SET)?;
        }
        // Unknown until the read has succeeded: a failed read leaves the stream anywhere
        *physical = None;
        let read = stream.read(buffer)?;
        *physical = Some(position + read as u64);
        Ok(read)
    }
}

impl Read for StreamReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.offset == self.filled {
            let position = self.position();
            if out.len() >= self.buffer.len() {
                // A large read goes around the buffer
                let read = Self::read_host(&self.stream, &mut self.physical, position, out)?;
                self.start = position + read as u64;
                self.filled = 0;
                self.offset = 0;
                return Ok(read);
            }
            self.start = position;
            self.filled = 0;
            self.offset = 0;
            self.filled = Self::read_host(&self.stream, &mut self.physical, position, &mut self.buffer)?;
        }
        let count = out.len().min(self.filled - self.offset);
        out[..count].copy_from_slice(&self.buffer[self.offset..self.offset + count]);
        self.offset += count;
        Ok(count)
    }
}

impl Seek for StreamReader {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        let position = match target {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::Current(delta) => self.position().checked_add_signed(delta),
            SeekFrom::End(delta) => self.length()?.checked_add_signed(delta),
        }
        .ok_or(io::ErrorKind::InvalidInput)?;
        if position >= self.start && position <= self.start + self.filled as u64 {
            // Inside the buffer: nothing to ask the host
            self.offset = (position - self.start) as usize;
        } else {
            self.start = position;
            self.filled = 0;
            self.offset = 0;
        }
        Ok(position)
    }

    fn stream_position(&mut self) -> io::Result<u64> {
        Ok(self.position())
    }
}

/// Writes to the stream of the host, from where the stream stood when the encoder got it.
pub(crate) struct StreamWriter {
    stream: HostStream,
    buffer: Vec<u8>,
    /// The position in the stream of the host that the encoder sees as 0.
    origin: u64,
    /// The position, relative to the origin, of the first byte of the buffer.
    start: u64,
    /// The largest position written so far, relative to the origin.
    length: u64,
    /// Where the stream of the host stands relative to the origin, when that is known.
    physical: Option<u64>,
}

impl StreamWriter {
    /// Wraps a stream.
    ///
    /// # Errors
    ///
    /// The error of asking the stream where it stands.
    pub(crate) fn new(stream: IStream) -> io::Result<Self> {
        let stream = HostStream(stream);
        let origin = stream.seek(0, STREAM_SEEK_CUR)?;
        Ok(Self {
            stream,
            buffer: Vec::with_capacity(BUFFER_SIZE),
            origin,
            start: 0,
            length: 0,
            physical: Some(0),
        })
    }

    fn write_host(&mut self, position: u64, data: &[u8]) -> io::Result<()> {
        if self.physical != Some(position) {
            let offset = self.origin.checked_add(position).and_then(|offset| i64::try_from(offset).ok());
            self.stream.seek(offset.ok_or(io::ErrorKind::InvalidInput)?, STREAM_SEEK_SET)?;
        }
        self.physical = None;
        self.stream.write_all(data)?;
        self.physical = Some(position + data.len() as u64);
        self.length = self.length.max(position + data.len() as u64);
        Ok(())
    }

    fn flush_buffer(&mut self) -> io::Result<()> {
        if !self.buffer.is_empty() {
            let buffer = std::mem::take(&mut self.buffer);
            let result = self.write_host(self.start, &buffer);
            self.start += buffer.len() as u64;
            self.buffer = buffer;
            self.buffer.clear();
            result?;
        }
        Ok(())
    }
}

impl Write for StreamWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.buffer.len() + data.len() > BUFFER_SIZE {
            self.flush_buffer()?;
        }
        if data.len() >= BUFFER_SIZE {
            // A large write goes around the buffer
            self.write_host(self.start, data)?;
            self.start += data.len() as u64;
        } else {
            self.buffer.extend_from_slice(data);
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_buffer()
    }
}

impl Seek for StreamWriter {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        let current = self.start + self.buffer.len() as u64;
        let position = match target {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::Current(delta) => current.checked_add_signed(delta),
            SeekFrom::End(delta) => self.length.max(current).checked_add_signed(delta),
        }
        .ok_or(io::ErrorKind::InvalidInput)?;
        if position != current {
            self.flush_buffer()?;
            self.start = position;
        }
        Ok(position)
    }

    fn stream_position(&mut self) -> io::Result<u64> {
        Ok(self.start + self.buffer.len() as u64)
    }
}

impl Drop for StreamWriter {
    fn drop(&mut self) {
        // An encoder that fails drops its sink without finishing: what it wrote is written, as far as it goes
        let _ = self.flush_buffer();
    }
}
