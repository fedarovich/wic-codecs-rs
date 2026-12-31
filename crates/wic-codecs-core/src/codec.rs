//! The traits a format backend implements, and the data they exchange with the COM layer.

use std::io::{Read, Seek, Write};

use crate::{OptionSet, PixelFormat, Result};

/// The stream a decoder reads: the stream of the host behind a buffer.
///
/// A source is only ever used on the thread that called the codec.
pub trait Source: Read + Seek + Send {}

impl<T: Read + Seek + Send> Source for T {}

/// The stream an encoder writes: the stream of the host behind a buffer.
pub trait Sink: Write + Seek + Send {}

impl<T: Write + Seek + Send> Sink for T {}

/// A rectangle of pixels.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Rect {
    /// The left edge.
    pub x: u32,
    /// The top edge.
    pub y: u32,
    /// The width.
    pub width: u32,
    /// The height.
    pub height: u32,
}

impl Rect {
    /// Returns the rectangle that covers an image of a size.
    #[must_use]
    pub const fn full(width: u32, height: u32) -> Self {
        Self { x: 0, y: 0, width, height }
    }

    /// Returns whether the rectangle is not empty and lies inside an image of a size.
    #[must_use]
    pub const fn fits(&self, width: u32, height: u32) -> bool {
        self.width > 0
            && self.height > 0
            && self.x as u64 + self.width as u64 <= width as u64
            && self.y as u64 + self.height as u64 <= height as u64
    }
}

/// The animation a file holds.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct AnimationInfo {
    /// The number of times the animation plays; 0 means forever.
    pub loop_count: u32,
}

/// What a decoder knows about a file once it is opened.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContainerInfo {
    /// The number of frames; at least 1.
    pub frame_count: u32,
    /// The animation, when the frames are the frames of one.
    pub animation: Option<AnimationInfo>,
}

/// The sizes a decoder can decode a frame to without a scaler.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Scaling {
    /// Only the size of the frame.
    None,
    /// The size divided by 2, 4, ... up to `2^max_shift`, rounded up.
    PowersOfTwo {
        /// The largest shift.
        max_shift: u8,
    },
    /// Any size not larger than the frame.
    Any,
}

impl Scaling {
    /// Returns the smallest size the decoder can produce that is at least as large as the desired size.
    #[must_use]
    pub fn closest(self, width: u32, height: u32, desired_width: u32, desired_height: u32) -> (u32, u32) {
        let (desired_width, desired_height) =
            (desired_width.clamp(1, width), desired_height.clamp(1, height));
        match self {
            Scaling::None => (width, height),
            Scaling::Any => (desired_width, desired_height),
            Scaling::PowersOfTwo { max_shift } => {
                let mut best = (width, height);
                for shift in 1..=u32::from(max_shift) {
                    let scaled = (scale_down(width, shift), scale_down(height, shift));
                    if scaled.0 < desired_width || scaled.1 < desired_height {
                        break;
                    }
                    best = scaled;
                }
                best
            }
        }
    }

    /// Returns whether the decoder can produce a size.
    #[must_use]
    pub fn supports(self, width: u32, height: u32, scaled_width: u32, scaled_height: u32) -> bool {
        if (scaled_width, scaled_height) == (width, height) {
            return true;
        }
        match self {
            Scaling::None => false,
            Scaling::Any => (1..=width).contains(&scaled_width) && (1..=height).contains(&scaled_height),
            Scaling::PowersOfTwo { max_shift } => (1..=u32::from(max_shift)).any(|shift| {
                (scale_down(width, shift), scale_down(height, shift)) == (scaled_width, scaled_height)
            }),
        }
    }

    /// Returns the shift that produces a size; 0 for the size of the frame.
    #[must_use]
    pub fn shift_for(self, width: u32, height: u32, scaled_width: u32, scaled_height: u32) -> Option<u8> {
        if (scaled_width, scaled_height) == (width, height) {
            return Some(0);
        }
        match self {
            Scaling::PowersOfTwo { max_shift } => (1..=max_shift).find(|&shift| {
                (scale_down(width, u32::from(shift)), scale_down(height, u32::from(shift)))
                    == (scaled_width, scaled_height)
            }),
            _ => None,
        }
    }
}

/// Divides a dimension by a power of two, rounding up, as the codecs with reduced-size decoding do.
#[must_use]
pub const fn scale_down(size: u32, shift: u32) -> u32 {
    let scaled = ((size as u64 + (1u64 << shift) - 1) >> shift) as u32;
    if scaled == 0 { 1 } else { scaled }
}

/// How cheaply a decoder reaches the pixels of a part of a frame.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Access {
    /// Any rectangle costs about what its pixels cost (tiles, regions of interest).
    Random,
    /// Rows come cheaply from the top down; going back up starts the frame over.
    Sequential,
    /// Any rectangle costs the whole frame.
    Whole,
}

/// What a decoder knows about one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameInfo {
    /// The width in pixels.
    pub width: u32,
    /// The height in pixels.
    pub height: u32,
    /// The pixel format closest to what the file stores: the one the frame reports.
    pub format: PixelFormat,
    /// Every pixel format [`Decoder::decode`] produces for this frame, [`FrameInfo::format`] first.
    pub formats: Vec<PixelFormat>,
    /// The horizontal and vertical resolution in dots per inch.
    pub dpi: (f64, f64),
    /// The sizes the decoder can decode to.
    pub scaling: Scaling,
    /// How cheaply the decoder reaches a part of the frame.
    pub access: Access,
    /// The time the frame is shown in an animation, in milliseconds.
    pub duration_ms: Option<u32>,
}

/// What to decode.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct DecodeRequest {
    /// The size the whole frame is decoded to: the size of the frame, or one [`FrameInfo::scaling`] allows.
    pub scaled_width: u32,
    /// See [`DecodeRequest::scaled_width`].
    pub scaled_height: u32,
    /// The part of the scaled frame to return.
    pub rect: Rect,
    /// The pixel format, one of [`FrameInfo::formats`].
    pub format: PixelFormat,
}

/// The metadata of a frame that travels with its pixels.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Metadata {
    /// The ICC profile.
    pub icc: Option<Vec<u8>>,
    /// The EXIF data: a TIFF structure, from its byte-order mark on, without the `Exif\0\0` prefix.
    pub exif: Option<Vec<u8>>,
    /// The XMP packet.
    pub xmp: Option<Vec<u8>>,
}

impl Metadata {
    /// Returns whether there is no metadata at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.icc.is_none() && self.exif.is_none() && self.xmp.is_none()
    }
}

/// A decoder of one opened file.
///
/// A decoder reads the header when it is created and pixels when they are asked for. The COM layer serializes
/// the calls; a decoder need not be reentrant.
pub trait Decoder: Send {
    /// Returns what is known about the file.
    fn container(&self) -> &ContainerInfo;

    /// Returns what is known about a frame.
    ///
    /// # Errors
    ///
    /// [`crate::Error::FrameMissing`] when the file has no such frame, or an error of reading its header.
    fn frame_info(&mut self, index: u32) -> Result<FrameInfo>;

    /// Decodes a part of a frame into `out`, which holds `request.rect.height` rows of `stride` bytes; the last
    /// row may end after its pixels.
    ///
    /// # Errors
    ///
    /// Any error of reading or decoding. What `out` holds after an error is unspecified.
    fn decode(&mut self, index: u32, request: &DecodeRequest, out: &mut [u8], stride: usize) -> Result<()>;

    /// Returns the metadata of a frame.
    ///
    /// # Errors
    ///
    /// Any error of reading the file.
    fn metadata(&mut self, index: u32) -> Result<Metadata>;
}

/// What an encoder is told about a frame before it gets the pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameParams {
    /// The width in pixels.
    pub width: u32,
    /// The height in pixels.
    pub height: u32,
    /// The pixel format of the rows that follow: one of the formats the encoder declared.
    pub format: PixelFormat,
    /// The horizontal and vertical resolution in dots per inch.
    pub dpi: (f64, f64),
    /// The metadata to store with the frame.
    pub metadata: Metadata,
}

/// An encoder of one file.
///
/// The calls come in the order `begin_frame`, `write_rows` until the frame is complete, `end_frame`, and so on
/// for every frame, then `finish`.
pub trait Encoder: Send {
    /// Starts a frame. Options that describe the whole file are taken from the first frame.
    ///
    /// # Errors
    ///
    /// [`crate::Error::InvalidOption`], [`crate::Error::Unsupported`] (a second frame in a format that holds one),
    /// or any error of the library.
    fn begin_frame(&mut self, params: &FrameParams, options: &OptionSet) -> Result<()>;

    /// Takes the next rows of the frame, top down. `data` holds `rows` rows of `stride` bytes; the last row may
    /// end after its pixels.
    ///
    /// # Errors
    ///
    /// Any error of encoding or writing.
    fn write_rows(&mut self, data: &[u8], stride: usize, rows: u32) -> Result<()>;

    /// Completes the frame.
    ///
    /// # Errors
    ///
    /// Any error of encoding or writing.
    fn end_frame(&mut self) -> Result<()>;

    /// Completes the file and flushes the sink.
    ///
    /// # Errors
    ///
    /// Any error of encoding or writing.
    fn finish(&mut self) -> Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_fits_checks_bounds_without_overflow() {
        assert!(Rect::full(10, 10).fits(10, 10));
        assert!(!Rect { x: 1, y: 0, width: 10, height: 10 }.fits(10, 10));
        assert!(!Rect { x: 0, y: 0, width: 0, height: 1 }.fits(10, 10));
        assert!(!Rect { x: u32::MAX, y: 0, width: 2, height: 1 }.fits(10, 10));
    }

    #[test]
    fn powers_of_two_pick_the_smallest_size_that_is_large_enough() {
        let scaling = Scaling::PowersOfTwo { max_shift: 3 };
        assert_eq!(scaling.closest(4000, 3000, 256, 256), (500, 375));
        assert_eq!(scaling.closest(4000, 3000, 600, 400), (1000, 750));
        assert_eq!(scaling.closest(4000, 3000, 4000, 3000), (4000, 3000));
        assert_eq!(scaling.closest(4000, 3000, 9000, 9000), (4000, 3000));
        assert_eq!(scaling.closest(4001, 3001, 2000, 1500), (2001, 1501));
        assert_eq!(scaling.shift_for(4000, 3000, 500, 375), Some(3));
        assert_eq!(scaling.shift_for(4000, 3000, 501, 375), None);
        assert!(scaling.supports(4000, 3000, 2000, 1500));
        assert!(!scaling.supports(4000, 3000, 250, 188));
    }

    #[test]
    fn other_scalings() {
        assert_eq!(Scaling::None.closest(100, 50, 10, 5), (100, 50));
        assert_eq!(Scaling::Any.closest(100, 50, 10, 5), (10, 5));
        assert_eq!(Scaling::Any.closest(100, 50, 0, 500), (1, 50));
        assert!(Scaling::Any.supports(100, 50, 33, 7));
        assert!(!Scaling::None.supports(100, 50, 50, 25));
        assert_eq!(scale_down(1, 3), 1);
    }
}
