//! Pixel memory that is allocated without aborting and stays inside the memory limit.

use crate::{Error, PixelFormat, Result, Settings};

/// Returns the number of bytes the pixels of an image take, after checking it against the memory limit.
///
/// # Errors
///
/// [`Error::TooLarge`] when the size does not fit the address space, [`Error::OutOfMemory`] when it exceeds
/// [`Settings::memory_limit`].
pub fn checked_image_size(width: u32, height: u32, format: PixelFormat) -> Result<usize> {
    let row = format.row_bytes(width);
    let size = row
        .checked_mul(height as usize)
        .filter(|&size| size <= isize::MAX as usize)
        .ok_or_else(|| Error::TooLarge(format!("{width} x {height} pixels do not fit the address space")))?;
    let limit = Settings::get().memory_limit;
    if size as u64 > limit {
        return Err(Error::OutOfMemory(format!(
            "{width} x {height} pixels need {size} bytes, more than the limit of {limit} bytes"
        )));
    }
    Ok(size)
}

/// Allocates a zeroed byte buffer, failing instead of aborting when there is no memory.
///
/// # Errors
///
/// [`Error::OutOfMemory`].
pub fn try_zeroed(len: usize) -> Result<Vec<u8>> {
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(len).map_err(|error| Error::OutOfMemory(format!("{len} bytes: {error}")))?;
    buffer.resize(len, 0);
    Ok(buffer)
}

/// The pixels of an image in memory of its own: rows of `stride` bytes, aligned for any sample type.
#[derive(Debug)]
pub struct PixelBuffer {
    // u64 elements give the bytes an alignment that suits 16-bit, float and 64-bit access
    words: Vec<u64>,
    len: usize,
    stride: usize,
    height: u32,
}

impl PixelBuffer {
    /// Allocates the zeroed pixels of an image.
    ///
    /// # Errors
    ///
    /// The errors of [`checked_image_size`], and [`Error::OutOfMemory`] when the allocation fails.
    pub fn new(width: u32, height: u32, format: PixelFormat) -> Result<Self> {
        let len = checked_image_size(width, height, format)?;
        let stride = format.row_bytes(width);
        let mut words = Vec::new();
        let count = len.div_ceil(8);
        words
            .try_reserve_exact(count)
            .map_err(|error| Error::OutOfMemory(format!("{len} bytes: {error}")))?;
        words.resize(count, 0u64);
        Ok(Self { words, len, stride, height })
    }

    /// Returns the number of bytes in a row.
    #[must_use]
    pub fn stride(&self) -> usize {
        self.stride
    }

    /// Returns the number of rows.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Returns the pixels.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        // SAFETY: the vector owns at least `len` initialized bytes, and u8 has no alignment or validity
        // requirement.
        unsafe { std::slice::from_raw_parts(self.words.as_ptr().cast::<u8>(), self.len) }
    }

    /// Returns the pixels for writing.
    #[must_use]
    pub fn as_bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: as in `as_bytes`; the borrow of `self` is exclusive.
        unsafe { std::slice::from_raw_parts_mut(self.words.as_mut_ptr().cast::<u8>(), self.len) }
    }

    /// Returns the rows `first..first + count`.
    ///
    /// # Panics
    ///
    /// When the rows lie outside the image.
    #[must_use]
    pub fn rows(&self, first: u32, count: u32) -> &[u8] {
        let start = first as usize * self.stride;
        &self.as_bytes()[start..start + count as usize * self.stride]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_checked() {
        assert_eq!(checked_image_size(10, 4, PixelFormat::Bgra32).unwrap(), 160);
        assert_eq!(checked_image_size(9, 2, PixelFormat::BlackWhite).unwrap(), 4);
        let huge = checked_image_size(u32::MAX, u32::MAX, PixelFormat::Rgba128Float);
        assert!(matches!(huge, Err(Error::TooLarge(_) | Error::OutOfMemory(_))));
        // A row alone that is larger than a 32-bit address space
        let wide = checked_image_size(u32::MAX, 1, PixelFormat::Rgba128Float);
        if cfg!(target_pointer_width = "32") {
            assert!(matches!(wide, Err(Error::TooLarge(_) | Error::OutOfMemory(_))));
        } else {
            assert_eq!(wide.ok().map(|size| size as u64), Some(u64::from(u32::MAX) * 16));
        }
        assert!(PixelFormat::Rgba128Float.row_bytes(u32::MAX) >= u32::MAX as usize);
    }

    #[test]
    fn pixel_buffers_are_zeroed_and_aligned() {
        let mut buffer = PixelBuffer::new(3, 5, PixelFormat::Rgb48).unwrap();
        assert_eq!(buffer.stride(), 18);
        assert_eq!(buffer.as_bytes().len(), 90);
        assert!(buffer.as_bytes().iter().all(|&byte| byte == 0));
        assert_eq!(buffer.as_bytes().as_ptr() as usize % 8, 0);
        buffer.as_bytes_mut()[89] = 7;
        assert_eq!(buffer.rows(4, 1)[17], 7);
    }

    #[test]
    fn try_zeroed_fails_cleanly() {
        assert_eq!(try_zeroed(16).unwrap(), vec![0u8; 16]);
        assert!(try_zeroed(usize::MAX / 2).is_err());
    }
}
