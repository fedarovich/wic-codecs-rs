//! The JPEG XL decoder.

use std::ffi::{c_int, c_void};
use std::io::SeekFrom;

use jxl_sys::*;
use wic_codecs_core::convert::swap_red_blue_8;
use wic_codecs_core::{
    Access, AnimationInfo, ContainerInfo, DecodeRequest, Decoder, Error, FrameInfo, Metadata, PixelFormat,
    Rect, Result, Scaling, Settings, Source,
};

use crate::common::{Runner, layout};

/// The size the input buffer starts with.
const INPUT_CHUNK: usize = 256 * 1024;

/// The most of a file the library is given at a time while it decodes pixels on several threads. It decodes
/// the groups of a frame in parallel, but only those of the piece it has: of a large lossless file a piece
/// of the first size holds four or five, and most threads have nothing to do.
const PIXEL_CHUNK: usize = 8 * 1024 * 1024;

/// Every format the decoder produces, in the order of preference after the one closest to the file.
const FORMATS: [PixelFormat; 14] = [
    PixelFormat::Bgra32,
    PixelFormat::Bgr24,
    PixelFormat::Rgba32,
    PixelFormat::Rgb24,
    PixelFormat::Gray8,
    PixelFormat::Rgba64,
    PixelFormat::Rgb48,
    PixelFormat::Gray16,
    PixelFormat::Rgba64Half,
    PixelFormat::Rgb48Half,
    PixelFormat::Gray16Half,
    PixelFormat::Rgba128Float,
    PixelFormat::Rgb96Float,
    PixelFormat::Gray32Float,
];

fn damaged() -> Error {
    Error::bad_image("libjxl: the file is damaged")
}

/// The decoder of the library and the stream it is fed from.
struct Session {
    decoder: *mut JxlDecoder,
    /// Declared after the decoder is destroyed in `drop`, which is what the order of destruction needs.
    runner: Option<Runner>,
    source: Box<dyn Source>,
    /// The bytes the library is working on. It keeps a pointer to them from `JxlDecoderSetInput` until
    /// `JxlDecoderReleaseInput`, so the buffer is changed only between those.
    buffer: Vec<u8>,
    /// The number of bytes of the buffer handed to the library; 0 when it holds none of them.
    given: usize,
    end: bool,
    /// The size the buffer grows to before more of the file is read into it.
    chunk: usize,
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: the decoder was created by the library and is destroyed once, before its thread pool.
        unsafe { JxlDecoderDestroy(self.decoder) };
    }
}

impl Session {
    fn new(source: Box<dyn Source>) -> Result<Self> {
        // SAFETY: a null memory manager selects the default one.
        let decoder = unsafe { JxlDecoderCreate(std::ptr::null()) };
        if decoder.is_null() {
            return Err(Error::OutOfMemory("libjxl cannot create a decoder".into()));
        }
        Ok(Self {
            decoder,
            runner: None,
            source,
            buffer: Vec::new(),
            given: 0,
            end: false,
            chunk: INPUT_CHUNK,
        })
    }

    /// Starts over from the beginning of the file, with the events to be told about. `pixels` is the number
    /// of pixels of the frames that will be decoded, which the threads are started for: none for 0.
    fn start(&mut self, events: JxlDecoderStatus, pixels: u64) -> Result<()> {
        if pixels > 0 && self.runner.is_none() {
            self.runner = Runner::new(pixels);
        }
        // SAFETY: the decoder is valid; resetting it drops its hold on the input buffer. The runner lives
        // as long as the decoder.
        unsafe {
            JxlDecoderReset(self.decoder);
            if let Some(runner) = &self.runner {
                JxlDecoderSetParallelRunner(self.decoder, Some(JxlThreadParallelRunner), runner.opaque());
            }
            if JxlDecoderSubscribeEvents(self.decoder, events as c_int) != JXL_DEC_SUCCESS
                || JxlDecoderSetUnpremultiplyAlpha(self.decoder, JXL_TRUE as c_int) != JXL_DEC_SUCCESS
            {
                return Err(Error::Internal("libjxl refuses the decoder settings".into()));
            }
        }
        (self.given, self.end) = (0, false);
        self.chunk = INPUT_CHUNK;
        if pixels > 0 && self.runner.is_some() {
            // No more than the file holds: a small file does not get a large buffer
            let length = self.source.seek(SeekFrom::End(0)).map_err(Error::from_read)?;
            self.chunk = usize::try_from(length).unwrap_or(usize::MAX).clamp(INPUT_CHUNK, PIXEL_CHUNK);
        }
        self.source.seek(SeekFrom::Start(0)).map_err(Error::from_read)?;
        Ok(())
    }

    /// Gives the library the next piece of the file.
    fn feed(&mut self) -> Result<()> {
        if self.end {
            return Err(Error::bad_image("libjxl: the file ends before the image does"));
        }
        // SAFETY: the decoder is valid; after this call it holds no pointer into the buffer.
        let kept = if self.given > 0 { unsafe { JxlDecoderReleaseInput(self.decoder) } } else { 0 };
        let kept = kept.min(self.given);
        self.buffer.copy_within(self.given - kept..self.given, 0);
        if self.buffer.len() < self.chunk || kept == self.buffer.len() {
            // When the library took nothing, it needs more at once than the buffer holds
            let size =
                if kept == self.buffer.len() { (self.buffer.len() * 2).max(self.chunk) } else { self.chunk };
            self.buffer.try_reserve_exact(size - self.buffer.len())?;
            self.buffer.resize(size, 0);
        }
        let read = loop {
            match self.source.read(&mut self.buffer[kept..]) {
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                result => break result.map_err(Error::from_read)?,
            }
        };
        self.given = kept + read;
        // SAFETY: the bytes handed over stay where they are until they are released above or the decoder
        // is reset or destroyed.
        unsafe {
            if self.given > 0
                && JxlDecoderSetInput(self.decoder, self.buffer.as_ptr(), self.given) != JXL_DEC_SUCCESS
            {
                return Err(Error::Internal("libjxl refuses its input".into()));
            }
            if read == 0 {
                self.end = true;
                JxlDecoderCloseInput(self.decoder);
            }
        }
        Ok(())
    }

    /// Runs the library until it has something to say other than that it needs more of the file.
    fn step(&mut self) -> Result<JxlDecoderStatus> {
        loop {
            // SAFETY: the decoder is valid, and so is everything it was given pointers to.
            match unsafe { JxlDecoderProcessInput(self.decoder) } {
                JXL_DEC_NEED_MORE_INPUT => self.feed()?,
                JXL_DEC_ERROR => return Err(damaged()),
                status => return Ok(status),
            }
        }
    }
}

/// Where the pixels of a frame go: a rectangle of the frame, into rows of `stride` bytes.
struct Target {
    out: *mut u8,
    length: usize,
    stride: usize,
    rect: Rect,
    pixel: usize,
    /// The target wants blue first; the library gives red first.
    swap: bool,
}

/// Takes a run of pixels of a row from the library, which may call from several threads at a time, each
/// with pixels of its own.
unsafe extern "C" fn take_pixels(
    opaque: *mut c_void,
    x: usize,
    y: usize,
    count: usize,
    pixels: *const c_void,
) {
    // SAFETY: the opaque pointer is the target, which outlives the decoding of the frame.
    let target = unsafe { &*opaque.cast::<Target>() };
    let (left, top) = (target.rect.x as usize, target.rect.y as usize);
    let (right, bottom) = (left + target.rect.width as usize, top + target.rect.height as usize);
    let (from, to) = (x.max(left), x.saturating_add(count).min(right));
    if y < top || y >= bottom || from >= to {
        return;
    }
    let offset = (y - top) * target.stride + (from - left) * target.pixel;
    let length = (to - from) * target.pixel;
    if offset + length > target.length {
        return;
    }
    // SAFETY: the run lies inside the buffer of the caller, as checked; the library gives `count` pixels of
    // the layout it was asked for; and no other thread has the same pixels.
    unsafe {
        let out = std::slice::from_raw_parts_mut(target.out.add(offset), length);
        out.copy_from_slice(std::slice::from_raw_parts(
            pixels.cast::<u8>().add((from - x) * target.pixel),
            length,
        ));
        if target.swap {
            swap_red_blue_8(out, target.pixel);
        }
    }
}

/// The metadata that is stored in boxes of the container.
#[derive(Clone, Default)]
struct Boxes {
    exif: Option<Vec<u8>>,
    xmp: Option<Vec<u8>>,
}

/// A decoder of one JPEG XL file.
pub struct JpegXlDecoder {
    session: Session,
    info: JxlBasicInfo,
    container: ContainerInfo,
    /// The time each frame of an animation is shown, in milliseconds.
    durations: Vec<u32>,
    icc: Option<Vec<u8>>,
    /// EXIF and XMP, once the boxes of the file have been read.
    boxes: Option<Boxes>,
    /// The frame the session produces next when it is decoding pixels.
    next: Option<u32>,
}

// SAFETY: the pointers are to objects of the library that this decoder alone owns; the decoder is used by one
// thread at a time.
unsafe impl Send for JpegXlDecoder {}

impl JpegXlDecoder {
    /// Opens a file.
    ///
    /// # Errors
    ///
    /// [`Error::BadImage`] for a file the library does not parse, or the error of the stream.
    pub fn new(source: Box<dyn Source>) -> Result<Self> {
        let mut session = Session::new(source)?;
        session.start(JXL_DEC_BASIC_INFO | JXL_DEC_COLOR_ENCODING | JXL_DEC_FRAME, 0)?;
        let mut info = None;
        let mut icc = None;
        let mut durations = Vec::new();
        loop {
            match session.step()? {
                JXL_DEC_BASIC_INFO => {
                    let mut basic = JxlBasicInfo::default();
                    // SAFETY: the decoder has read the header it reports.
                    if unsafe { JxlDecoderGetBasicInfo(session.decoder, &mut basic) } != JXL_DEC_SUCCESS {
                        return Err(damaged());
                    }
                    info = Some(basic);
                }
                JXL_DEC_COLOR_ENCODING => {
                    icc = Self::profile(&session);
                    // A still image has one frame, and the file need not be read to its end to know
                    if info.is_some_and(|info| info.have_animation == 0) {
                        break;
                    }
                }
                JXL_DEC_FRAME => {
                    let mut header = JxlFrameHeader::default();
                    // SAFETY: the decoder is at a frame header.
                    if unsafe { JxlDecoderGetFrameHeader(session.decoder, &mut header) } != JXL_DEC_SUCCESS {
                        return Err(damaged());
                    }
                    let animation = info.map(|info| info.animation).unwrap_or_default();
                    let ticks = u64::from(header.duration) * 1000 * u64::from(animation.tps_denominator);
                    let milliseconds = ticks / u64::from(animation.tps_numerator.max(1));
                    durations.push(u32::try_from(milliseconds).unwrap_or(u32::MAX));
                    if info.is_none_or(|info| info.have_animation == 0) {
                        break;
                    }
                }
                JXL_DEC_SUCCESS => break,
                _ => return Err(damaged()),
            }
        }
        let Some(info) = info else {
            return Err(Error::bad_image("libjxl: the file has no image header"));
        };
        if info.xsize == 0 || info.ysize == 0 {
            return Err(Error::bad_image("a JPEG XL file without pixels"));
        }
        let container = if info.have_animation == 0 {
            ContainerInfo { frame_count: 1, animation: None }
        } else if durations.is_empty() {
            return Err(Error::bad_image("a JPEG XL animation without frames"));
        } else {
            ContainerInfo {
                frame_count: durations.len() as u32,
                animation: Some(AnimationInfo { loop_count: info.animation.num_loops }),
            }
        };
        Ok(Self { session, info, container, durations, icc, boxes: None, next: None })
    }

    /// Returns the ICC profile of the pixels as they are decoded.
    fn profile(session: &Session) -> Option<Vec<u8>> {
        let mut size = 0;
        // SAFETY: the decoder has read the color encoding; the buffer has the size it asked for.
        unsafe {
            if JxlDecoderGetICCProfileSize(session.decoder, JXL_COLOR_PROFILE_TARGET_DATA, &mut size)
                != JXL_DEC_SUCCESS
                || size == 0
            {
                return None;
            }
            let mut icc = vec![0u8; size];
            let status = JxlDecoderGetColorAsICCProfile(
                session.decoder,
                JXL_COLOR_PROFILE_TARGET_DATA,
                icc.as_mut_ptr(),
                size,
            );
            (status == JXL_DEC_SUCCESS).then_some(icc)
        }
    }

    fn formats(&self) -> Vec<PixelFormat> {
        use PixelFormat as P;
        let gray = self.info.num_color_channels == 1;
        let alpha = self.info.alpha_bits > 0;
        let choose = |with_alpha: P, color: P, gray_only: P| {
            if alpha {
                with_alpha
            } else if gray {
                gray_only
            } else {
                color
            }
        };
        let native = if self.info.exponent_bits_per_sample > 0 {
            if self.info.bits_per_sample <= 16 {
                choose(P::Rgba64Half, P::Rgb48Half, P::Gray16Half)
            } else {
                choose(P::Rgba128Float, P::Rgb96Float, P::Gray32Float)
            }
        } else if self.info.bits_per_sample <= 8 {
            choose(P::Bgra32, P::Bgr24, P::Gray8)
        } else {
            choose(P::Rgba64, P::Rgb48, P::Gray16)
        };
        let mut formats = vec![native];
        // The library makes color of gray, and not gray of color
        formats.extend(
            FORMATS.into_iter().filter(|format| *format != native && (gray || format.channels() > 1)),
        );
        formats
    }

    fn check(&self, index: u32) -> Result<()> {
        if index < self.container.frame_count { Ok(()) } else { Err(Error::FrameMissing(index)) }
    }

    /// Reads the EXIF and XMP boxes of the file.
    fn read_boxes(&mut self) -> Result<Boxes> {
        self.next = None;
        self.session.start(JXL_DEC_BOX, 0)?;
        let decoder = self.session.decoder;
        // Boxes that are compressed are read as what they hold. This is said before the first of them.
        // SAFETY: the decoder is valid.
        unsafe { JxlDecoderSetDecompressBoxes(decoder, JXL_TRUE as c_int) };
        let limit = usize::try_from(Settings::get().memory_limit.min(1 << 30)).unwrap_or(1 << 30);
        let mut boxes = Boxes::default();
        // The box that is being read: whether it is the EXIF one, its bytes, and how many of them are filled
        let mut current: Option<(bool, Vec<u8>, usize)> = None;
        loop {
            let status = self.session.step()?;
            if let Some((is_exif, mut bytes, filled)) = current.take() {
                // SAFETY: the decoder was given a buffer, which it lets go of here.
                let left = unsafe { JxlDecoderReleaseBoxBuffer(decoder) };
                let filled = bytes.len() - left.min(bytes.len() - filled);
                if status == JXL_DEC_BOX_NEED_MORE_OUTPUT {
                    if bytes.len() >= limit {
                        return Err(Error::TooLarge("a metadata box of a JPEG XL file".into()));
                    }
                    bytes.try_reserve_exact(bytes.len())?;
                    bytes.resize(bytes.len() * 2, 0);
                    // SAFETY: the rest of the buffer is given; the buffer is not touched until the decoder
                    // lets go of it, above, and moving the vector does not move its bytes.
                    unsafe {
                        JxlDecoderSetBoxBuffer(decoder, bytes.as_mut_ptr().add(filled), bytes.len() - filled)
                    };
                    current = Some((is_exif, bytes, filled));
                    continue;
                }
                bytes.truncate(filled);
                if is_exif {
                    // The box starts with the offset of the TIFF structure in what follows
                    let offset =
                        bytes.first_chunk::<4>().map_or(0, |offset| u32::from_be_bytes(*offset)) as usize;
                    let tiff = bytes.get(4usize.saturating_add(offset)..).filter(|tiff| !tiff.is_empty());
                    boxes.exif = boxes.exif.or_else(|| tiff.map(<[u8]>::to_vec));
                } else if !bytes.is_empty() {
                    boxes.xmp = boxes.xmp.or(Some(bytes));
                }
            }
            match status {
                JXL_DEC_BOX => {
                    let mut kind = [0; 4];
                    // SAFETY: the decoder is at a box, and the type has room for four characters. It is
                    // the type under the compression, when the box is compressed.
                    let known =
                        unsafe { JxlDecoderGetBoxType(decoder, kind.as_mut_ptr(), JXL_TRUE as c_int) };
                    let kind = kind.map(|byte| byte as u8);
                    let is_exif = &kind == b"Exif";
                    let wanted =
                        (is_exif && boxes.exif.is_none()) || (&kind == b"xml " && boxes.xmp.is_none());
                    if known == JXL_DEC_SUCCESS && wanted {
                        let mut bytes = vec![0u8; 64 * 1024];
                        // SAFETY: as for the rest of a buffer, above.
                        unsafe { JxlDecoderSetBoxBuffer(decoder, bytes.as_mut_ptr(), bytes.len()) };
                        current = Some((is_exif, bytes, 0));
                    }
                }
                JXL_DEC_SUCCESS => return Ok(boxes),
                _ => return Err(damaged()),
            }
        }
    }
}

impl Decoder for JpegXlDecoder {
    fn container(&self) -> &ContainerInfo {
        &self.container
    }

    fn frame_info(&mut self, index: u32) -> Result<FrameInfo> {
        self.check(index)?;
        let formats = self.formats();
        Ok(FrameInfo {
            width: self.info.xsize,
            height: self.info.ysize,
            format: formats[0],
            formats,
            dpi: (96.0, 96.0),
            scaling: Scaling::None,
            // The pixels of a rectangle are taken as the frame is decoded, without a copy of the frame
            access: Access::Whole,
            duration_ms: self
                .container
                .animation
                .map(|_| self.durations.get(index as usize).copied().unwrap_or(0)),
        })
    }

    fn decode(&mut self, index: u32, request: &DecodeRequest, out: &mut [u8], stride: usize) -> Result<()> {
        self.check(index)?;
        let (width, height) = (self.info.xsize, self.info.ysize);
        let format = request.format;
        let Some(layout) = layout(format).filter(|_| self.formats().contains(&format)) else {
            return Err(Error::UnsupportedPixelFormat);
        };
        if (request.scaled_width, request.scaled_height) != (width, height) {
            return Err(Error::invalid_argument("the JPEG XL decoder does not scale"));
        }
        let rect = request.rect;
        let row = format.row_bytes(rect.width);
        if !rect.fits(width, height) || rect.width == 0 || rect.height == 0 {
            return Err(Error::invalid_argument("the rectangle is not inside the frame"));
        }
        if stride < row || out.len() < stride * (rect.height as usize - 1) + row {
            return Err(Error::invalid_argument("the buffer is smaller than the rectangle"));
        }
        // The library decodes a frame whole, whatever part of it is asked for
        let whole = (format.row_bytes(width) as u64).saturating_mul(u64::from(height));
        if whole > Settings::get().memory_limit {
            return Err(Error::TooLarge(format!(
                "a JPEG XL frame of {width}x{height} takes more than the memory limit"
            )));
        }
        if self.next.is_none_or(|next| next > index) {
            self.next = None;
            let pixels = u64::from(self.info.xsize) * u64::from(self.info.ysize);
            self.session.start(JXL_DEC_FRAME | JXL_DEC_FULL_IMAGE, pixels.max(1))?;
            self.next = Some(0);
        }
        let skip = index - self.next.unwrap_or(0);
        // Until the frame is out, the session is in the middle of something
        self.next = None;
        let target = Target {
            out: out.as_mut_ptr(),
            length: out.len(),
            stride,
            rect,
            pixel: format.bytes_per_pixel(),
            swap: matches!(format, PixelFormat::Bgra32 | PixelFormat::Bgr24),
        };
        if skip > 0 {
            // SAFETY: the decoder is between frames.
            unsafe { JxlDecoderSkipFrames(self.session.decoder, skip as usize) };
        }
        loop {
            match self.session.step()? {
                JXL_DEC_FRAME => {}
                JXL_DEC_NEED_IMAGE_OUT_BUFFER => {
                    let mut size = 0;
                    // SAFETY: the decoder is at a frame; the target outlives the decoding of the frame,
                    // which ends in this loop, and `out` is borrowed for as long.
                    unsafe {
                        // The size of the frame as the library will hand it over: that of the header,
                        // turned as the orientation says
                        if JxlDecoderImageOutBufferSize(self.session.decoder, &layout, &mut size)
                            != JXL_DEC_SUCCESS
                            || size != format.row_bytes(width).saturating_mul(height as usize)
                        {
                            return Err(Error::bad_image("libjxl: a frame of another size than the image"));
                        }
                        let opaque = (&raw const target).cast_mut().cast::<c_void>();
                        if JxlDecoderSetImageOutCallback(
                            self.session.decoder,
                            &layout,
                            Some(take_pixels),
                            opaque,
                        ) != JXL_DEC_SUCCESS
                        {
                            return Err(Error::UnsupportedPixelFormat);
                        }
                    }
                }
                JXL_DEC_FULL_IMAGE => break,
                JXL_DEC_SUCCESS => {
                    return Err(Error::bad_image("libjxl: the file has fewer frames than it says"));
                }
                _ => return Err(damaged()),
            }
        }
        self.next = Some(index + 1);
        Ok(())
    }

    fn metadata(&mut self, index: u32) -> Result<Metadata> {
        self.check(index)?;
        if self.boxes.is_none() {
            let boxes = if self.info.have_container == 0 { Boxes::default() } else { self.read_boxes()? };
            self.boxes = Some(boxes);
        }
        let Boxes { exif, xmp } = self.boxes.clone().unwrap_or_default();
        Ok(Metadata { icc: self.icc.clone(), exif, xmp })
    }
}
