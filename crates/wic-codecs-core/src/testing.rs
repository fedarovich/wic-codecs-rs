//! Helpers for the tests and benchmarks of the codecs: a sink that keeps what an encoder writes, test images
//! in every pixel format, and a measure of how far two images are apart.

use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::{
    Alpha, ColorModel, DecodeRequest, Decoder, Encoder, FrameInfo, FrameParams, Metadata, OptionDescriptor,
    OptionSet, OptionValue, PixelFormat, Rect, Result, Sample, Sink, Source,
};

/// A sink that writes to memory and can be read while the encoder still owns a clone of it.
#[derive(Clone, Debug, Default)]
pub struct MemorySink(Arc<Mutex<Cursor<Vec<u8>>>>);

impl MemorySink {
    /// Creates an empty sink.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a copy of everything written so far.
    #[must_use]
    pub fn bytes(&self) -> Vec<u8> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).get_ref().clone()
    }
}

impl Write for MemorySink {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for MemorySink {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).seek(position)
    }
}

/// A file whose bytes from a position on cannot be read while a switch is on: a stream that fails half way,
/// as a file on a network share does.
#[derive(Debug)]
pub struct FailingSource {
    file: Cursor<Vec<u8>>,
    from: u64,
    failing: Arc<AtomicBool>,
}

impl FailingSource {
    /// Wraps a file. Returns the source and its switch, which is off.
    #[must_use]
    pub fn new(file: Vec<u8>, from: u64) -> (Self, Arc<AtomicBool>) {
        let failing = Arc::new(AtomicBool::new(false));
        (Self { file: Cursor::new(file), from, failing: Arc::clone(&failing) }, failing)
    }
}

impl Read for FailingSource {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if !self.failing.load(Ordering::Relaxed) {
            return self.file.read(buffer);
        }
        // The bytes before the position are read as they are; the first one beyond them is an error
        let left = self.from.saturating_sub(self.file.position());
        if left == 0 && !buffer.is_empty() {
            return Err(io::Error::other("the stream failed"));
        }
        let count = buffer.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        self.file.read(&mut buffer[..count])
    }
}

impl Seek for FailingSource {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.file.seek(position)
    }
}

/// Converts a half-precision float to single precision.
#[must_use]
pub fn half_to_f32(half: u16) -> f32 {
    let sign = u32::from(half >> 15) << 31;
    let exponent = u32::from(half >> 10) & 0x1F;
    let mantissa = u32::from(half) & 0x3FF;
    let bits = match exponent {
        0 if mantissa == 0 => sign,
        0 => {
            // Subnormal: shift the mantissa up until its leading bit is the implicit one
            let shift = mantissa.leading_zeros() - 21;
            sign | ((113 - shift) << 23) | ((mantissa << shift) & 0x3FF) << 13
        }
        0x1F => sign | 0x7F80_0000 | (mantissa << 13),
        _ => sign | ((exponent + 112) << 23) | (mantissa << 13),
    };
    f32::from_bits(bits)
}

/// Converts a single-precision float to half precision, rounding to nearest.
#[must_use]
pub fn f32_to_half(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xFF) as i32 - 127;
    let mantissa = bits & 0x7F_FFFF;
    if exponent == 128 {
        return sign | 0x7C00 | if mantissa != 0 { 0x200 } else { 0 };
    }
    if exponent > 15 {
        return sign | 0x7C00;
    }
    if exponent >= -14 {
        let half = (((exponent + 15) as u32) << 10) | (mantissa >> 13);
        // Round to nearest, ties to even; a carry out of the mantissa rightly bumps the exponent
        let rest = mantissa & 0x1FFF;
        let round = u32::from(rest > 0x1000 || (rest == 0x1000 && half & 1 == 1));
        return sign | (half + round) as u16;
    }
    if exponent >= -25 {
        let full = mantissa | 0x80_0000;
        let shift = (-1 - exponent) as u32;
        let half = full >> shift;
        let rest = full & ((1 << shift) - 1);
        let middle = 1 << (shift - 1);
        let round = u32::from(rest > middle || (rest == middle && half & 1 == 1));
        return sign | (half + round) as u16;
    }
    sign
}

/// Reads the channels of pixels as numbers: the channels in the order they have in memory, colors and alpha
/// from 0 to 1 for the integer formats and as stored for the float and fixed-point formats.
///
/// `pixels` holds rows `stride` bytes apart.
///
/// # Panics
///
/// When `pixels` is too short for the image.
#[must_use]
pub fn unpack(format: PixelFormat, pixels: &[u8], stride: usize, width: u32, height: u32) -> Vec<f64> {
    let channels = format.channels() as usize;
    let mut values = Vec::with_capacity(width as usize * height as usize * channels);
    for row in 0..height as usize {
        let line = &pixels[row * stride..row * stride + format.row_bytes(width)];
        for x in 0..width as usize {
            if format.color() == ColorModel::Rgbe {
                unpack_word(format, &line[x * 4..], &mut values);
                continue;
            }
            match format.sample() {
                Sample::Bit => values.push(f64::from((line[x / 8] >> (7 - x % 8)) & 1)),
                Sample::U8 => {
                    values.extend(line[x * channels..][..channels].iter().map(|&v| f64::from(v) / 255.0))
                }
                Sample::U16 => values
                    .extend(words(&line[x * channels * 2..][..channels * 2]).map(|v| f64::from(v) / 65535.0)),
                Sample::F16 => {
                    values.extend(
                        words(&line[x * channels * 2..][..channels * 2]).map(|v| f64::from(half_to_f32(v))),
                    );
                }
                Sample::Fixed16 => values.extend(
                    words(&line[x * channels * 2..][..channels * 2]).map(|v| f64::from(v as i16) / 8192.0),
                ),
                Sample::F32 => {
                    values.extend(
                        dwords(&line[x * channels * 4..][..channels * 4])
                            .map(|v| f64::from(f32::from_bits(v))),
                    );
                }
                Sample::Fixed32 => values.extend(
                    dwords(&line[x * channels * 4..][..channels * 4])
                        .map(|v| f64::from(v as i32) / 16_777_216.0),
                ),
                Sample::Packed => unpack_word(format, &line[x * format.bytes_per_pixel()..], &mut values),
            }
        }
    }
    values
}

fn words(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
    bytes.chunks_exact(2).map(|pair| u16::from_ne_bytes([pair[0], pair[1]]))
}

fn dwords(bytes: &[u8]) -> impl Iterator<Item = u32> + '_ {
    bytes.chunks_exact(4).map(|quad| u32::from_ne_bytes([quad[0], quad[1], quad[2], quad[3]]))
}

/// The bit fields of the packed formats, lowest bits first, in the order of [`unpack`].
fn fields(format: PixelFormat) -> &'static [u32] {
    match format {
        PixelFormat::Bgr555 => &[5, 5, 5],
        PixelFormat::Bgr565 => &[5, 6, 5],
        PixelFormat::Bgr101010 => &[10, 10, 10],
        PixelFormat::Rgba1010102 => &[10, 10, 10, 2],
        _ => &[],
    }
}

fn unpack_word(format: PixelFormat, bytes: &[u8], values: &mut Vec<f64>) {
    if format.color() == ColorModel::Rgbe {
        let scale = if bytes[3] == 0 { 0.0 } else { 2f64.powi(i32::from(bytes[3]) - 136) };
        values.extend(bytes[..3].iter().map(|&mantissa| f64::from(mantissa) * scale));
        // The exponent is not a channel: it counts as one that is always the same
        values.push(0.0);
        return;
    }
    let mut word = if format.bytes_per_pixel() == 2 {
        u32::from(u16::from_ne_bytes([bytes[0], bytes[1]]))
    } else {
        u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    };
    for &bits in fields(format) {
        let max = (1u32 << bits) - 1;
        values.push(f64::from(word & max) / f64::from(max));
        word >>= bits;
    }
}

/// Writes pixels from numbers: the opposite of [`unpack`]. The rows are packed without padding.
///
/// # Panics
///
/// When `values` does not hold the channels of `width * height` pixels.
#[must_use]
pub fn pack(format: PixelFormat, values: &[f64], width: u32, height: u32) -> Vec<u8> {
    let channels = format.channels() as usize;
    let stride = format.row_bytes(width);
    let mut pixels = vec![0u8; stride * height as usize];
    let quantize = |value: f64, max: f64| (value.clamp(0.0, 1.0) * max).round();
    for row in 0..height as usize {
        let line = &mut pixels[row * stride..(row + 1) * stride];
        for x in 0..width as usize {
            let pixel = &values[(row * width as usize + x) * channels..][..channels];
            if format.color() == ColorModel::Rgbe {
                pack_word(format, pixel, &mut line[x * 4..]);
                continue;
            }
            match format.sample() {
                Sample::Bit => line[x / 8] |= u8::from(pixel[0] >= 0.5) << (7 - x % 8),
                Sample::U8 => {
                    for (out, &value) in line[x * channels..][..channels].iter_mut().zip(pixel) {
                        *out = quantize(value, 255.0) as u8;
                    }
                }
                Sample::U16 | Sample::F16 | Sample::Fixed16 => {
                    for (out, &value) in
                        line[x * channels * 2..][..channels * 2].chunks_exact_mut(2).zip(pixel)
                    {
                        let word = match format.sample() {
                            Sample::U16 => quantize(value, 65535.0) as u16,
                            Sample::F16 => f32_to_half(value as f32),
                            _ => (value * 8192.0).round().clamp(-32768.0, 32767.0) as i16 as u16,
                        };
                        out.copy_from_slice(&word.to_ne_bytes());
                    }
                }
                Sample::F32 | Sample::Fixed32 => {
                    for (out, &value) in
                        line[x * channels * 4..][..channels * 4].chunks_exact_mut(4).zip(pixel)
                    {
                        let dword = match format.sample() {
                            Sample::F32 => (value as f32).to_bits(),
                            _ => (value * 16_777_216.0).round().clamp(-2_147_483_648.0, 2_147_483_647.0)
                                as i32 as u32,
                        };
                        out.copy_from_slice(&dword.to_ne_bytes());
                    }
                }
                Sample::Packed => pack_word(format, pixel, &mut line[x * format.bytes_per_pixel()..]),
            }
        }
    }
    pixels
}

fn pack_word(format: PixelFormat, pixel: &[f64], out: &mut [u8]) {
    if format.color() == ColorModel::Rgbe {
        let largest = pixel[..3].iter().copied().fold(0.0, f64::max);
        if largest < 1e-32 {
            out[..4].fill(0);
            return;
        }
        // The largest channel gets a mantissa in 128..=255
        let exponent = largest.log2().floor() as i32 + 1;
        let scale = 2f64.powi(8 - exponent);
        for (byte, &value) in out[..3].iter_mut().zip(pixel) {
            *byte = (value.max(0.0) * scale).min(255.0) as u8;
        }
        out[3] = (exponent + 128) as u8;
        return;
    }
    let mut word = 0u32;
    let mut shift = 0;
    for (&bits, &value) in fields(format).iter().zip(pixel) {
        let max = (1u32 << bits) - 1;
        word |= ((value.clamp(0.0, 1.0) * f64::from(max)).round() as u32) << shift;
        shift += bits;
    }
    if format.bytes_per_pixel() == 2 {
        out[..2].copy_from_slice(&(word as u16).to_ne_bytes());
    } else {
        out[..4].copy_from_slice(&word.to_ne_bytes());
    }
}

/// The value of a color channel of the test image at a position: channel 0 is red (or cyan), 1 green, 2 blue,
/// 3 black.
fn wave(channel: usize, x: f64, y: f64) -> f64 {
    let c = channel as f64;
    let wave = (x * (0.031 + 0.011 * c) + y * (0.023 + 0.007 * (3.0 - c))).sin();
    let texture = ((x * 0.9 + c).sin() * (y * 0.7 - c).cos()) * 0.04;
    (0.5 + 0.42 * wave + texture).clamp(0.0, 1.0)
}

/// Makes a test image: smooth color gradients with some texture, a different one in every channel, and an
/// alpha channel that goes from a quarter to fully opaque. The rows are packed without padding.
///
/// Every format shows the same picture, as far as it can: the RGB and BGR formats the same colors, the gray
/// formats their luminance.
///
/// Smooth images are what lossy codecs are made for, so the distance between such an image and its decoded
/// copy says something about the codec and not about the test image.
#[must_use]
pub fn image(format: PixelFormat, width: u32, height: u32) -> Vec<u8> {
    let channels = format.channels() as usize;
    let colors = channels - usize::from(format.alpha() != Alpha::None);
    let mut values = Vec::with_capacity(width as usize * height as usize * channels);
    for y in 0..height {
        for x in 0..width {
            let (fx, fy) = (f64::from(x), f64::from(y));
            let alpha = 0.25 + 0.75 * (fx + fy) / f64::from((width + height).max(2) - 1).max(1.0);
            let alpha = if format.has_alpha() { alpha.min(1.0) } else { 1.0 };
            if format.sample() == Sample::Bit {
                values.push(f64::from(((x / 3 + y / 5) % 2) as u8));
                continue;
            }
            for channel in 0..colors {
                let mut value = match (format.color(), channel) {
                    (ColorModel::Gray, _) => {
                        0.299 * wave(0, fx, fy) + 0.587 * wave(1, fx, fy) + 0.114 * wave(2, fx, fy)
                    }
                    // The same picture whatever the order of the channels in memory
                    (ColorModel::Bgr, 0 | 2) => wave(2 - channel, fx, fy),
                    _ => wave(channel, fx, fy),
                };
                if format.alpha() == Alpha::Premultiplied {
                    value *= alpha;
                }
                values.push(value);
            }
            match format.alpha() {
                Alpha::None => {}
                Alpha::Ignored => values.push(1.0),
                Alpha::Straight | Alpha::Premultiplied => values.push(alpha),
            }
        }
    }
    pack(format, &values, width, height)
}

/// Returns the peak signal-to-noise ratio between two images of the same format and size, in decibels, with
/// 1.0 as the peak: infinite for equal images, above 40 for images hard to tell apart.
///
/// A padding channel does not count.
///
/// # Panics
///
/// When a buffer is too short for the image.
#[must_use]
pub fn psnr(
    format: PixelFormat,
    a: &[u8],
    a_stride: usize,
    b: &[u8],
    b_stride: usize,
    width: u32,
    height: u32,
) -> f64 {
    let (a, b) = (unpack(format, a, a_stride, width, height), unpack(format, b, b_stride, width, height));
    let channels = format.channels() as usize;
    let counted = channels - usize::from(format.alpha() == Alpha::Ignored);
    let mut sum = 0.0;
    let mut count = 0usize;
    for (pixel_a, pixel_b) in a.chunks_exact(channels).zip(b.chunks_exact(channels)) {
        for (value_a, value_b) in pixel_a[..counted].iter().zip(&pixel_b[..counted]) {
            sum += (value_a - value_b).powi(2);
            count += 1;
        }
    }
    if sum == 0.0 { f64::INFINITY } else { 10.0 * (count as f64 / sum).log10() }
}

/// A function that creates an encoder over a sink: the `create` of a backend.
pub type CreateEncoder = fn(Box<dyn Sink>) -> Result<Box<dyn Encoder>>;

/// A function that opens a file with a decoder: the `open` of a backend.
pub type OpenDecoder = fn(Box<dyn Source>) -> Result<Box<dyn Decoder>>;

/// Makes the options of a schema from names and values.
///
/// # Panics
///
/// When the schema has no such option or the value does not fit its type.
#[must_use]
pub fn options(schema: &'static [OptionDescriptor], values: &[(&str, OptionValue)]) -> OptionSet {
    let mut options = OptionSet::new(schema);
    for (name, value) in values {
        options.set(name, value).unwrap_or_else(|error| panic!("{name}: {error}"));
    }
    options
}

/// Encodes frames and returns the file. Each frame is the description of the frame and its rows, packed
/// without padding; the rows are handed to the encoder in bands of `band` rows.
///
/// # Errors
///
/// The error of the encoder.
pub fn encode_frames(
    create: CreateEncoder,
    frames: &[(FrameParams, &[u8], &OptionSet)],
    band: u32,
) -> Result<Vec<u8>> {
    let sink = MemorySink::new();
    let mut encoder = create(Box::new(sink.clone()))?;
    for (params, pixels, options) in frames {
        encoder.begin_frame(params, options)?;
        let stride = params.format.row_bytes(params.width);
        let mut row = 0;
        while row < params.height {
            let rows = band.clamp(1, params.height - row);
            let start = row as usize * stride;
            encoder.write_rows(&pixels[start..start + rows as usize * stride], stride, rows)?;
            row += rows;
        }
        encoder.end_frame()?;
    }
    encoder.finish()?;
    drop(encoder);
    Ok(sink.bytes())
}

/// Encodes the test image of a format and size with options, and returns the file.
///
/// # Errors
///
/// The error of the encoder.
pub fn encode_image(
    create: CreateEncoder,
    format: PixelFormat,
    width: u32,
    height: u32,
    options: &OptionSet,
) -> Result<Vec<u8>> {
    let params = FrameParams { width, height, format, dpi: (96.0, 96.0), metadata: Metadata::default() };
    encode_frames(create, &[(params, &image(format, width, height), options)], 16)
}

/// Decodes a whole frame of a file: in the given format, or in the one the frame reports. Returns what the
/// decoder says about the frame and the pixels, the rows packed without padding.
///
/// # Errors
///
/// The error of the decoder.
pub fn decode_frame(
    open: OpenDecoder,
    file: &[u8],
    index: u32,
    format: Option<PixelFormat>,
) -> Result<(FrameInfo, Vec<u8>)> {
    let mut decoder = open(Box::new(Cursor::new(file.to_vec())))?;
    let info = decoder.frame_info(index)?;
    let format = format.unwrap_or(info.format);
    let stride = format.row_bytes(info.width);
    let mut pixels = vec![0u8; stride * info.height as usize];
    let request = DecodeRequest {
        scaled_width: info.width,
        scaled_height: info.height,
        rect: Rect::full(info.width, info.height),
        format,
    };
    decoder.decode(index, &request, &mut pixels, stride)?;
    Ok((info, pixels))
}

/// Checks that a decoder returns the same pixels whichever way they are asked for: as a whole, in bands from
/// the top down, as a rectangle from the middle, with a stride wider than the row, and going back up.
///
/// # Panics
///
/// When the answers differ or the decoder fails.
pub fn check_partial_decoding(open: OpenDecoder, file: &[u8], index: u32, format: PixelFormat) {
    let (info, whole) =
        decode_frame(open, file, index, Some(format)).unwrap_or_else(|error| panic!("{error}"));
    let (width, height) = (info.width, info.height);
    let row_bytes = format.row_bytes(width);
    let mut decoder = open(Box::new(Cursor::new(file.to_vec()))).unwrap_or_else(|error| panic!("{error}"));
    let mut read = |rect: Rect, padding: usize| {
        let stride = format.row_bytes(rect.width) + padding;
        let mut out = vec![0xA5u8; stride * rect.height as usize];
        let request = DecodeRequest { scaled_width: width, scaled_height: height, rect, format };
        let length = out.len() - padding;
        decoder
            .decode(index, &request, &mut out[..length], stride)
            .unwrap_or_else(|error| panic!("{rect:?}: {error}"));
        (out, stride)
    };
    let expected = |rect: Rect| {
        let mut pixels = Vec::new();
        for row in rect.y..rect.y + rect.height {
            // Rectangles start at pixels that start at a byte
            let start = row as usize * row_bytes + format.row_bytes(rect.x);
            pixels.extend_from_slice(&whole[start..start + format.row_bytes(rect.width)]);
        }
        pixels
    };
    let compact = |(out, stride): (Vec<u8>, usize), rect: Rect| {
        let row = format.row_bytes(rect.width);
        out.chunks(stride).flat_map(|line| line[..row].to_vec()).collect::<Vec<u8>>()
    };
    // Bands from the top down
    let band = (height / 5).max(1);
    let mut row = 0;
    while row < height {
        let rect = Rect { x: 0, y: row, width, height: band.min(height - row) };
        assert_eq!(compact(read(rect, 0), rect), expected(rect), "band at row {row}");
        row += band;
    }
    // A rectangle from the middle, into rows wider than the pixels; x is a multiple of 8 so that formats
    // with pixels smaller than a byte start at a byte
    let x = (width / 3) & !7;
    let mut rect = Rect { x, y: height / 3, width: (width - x).div_ceil(2), height: (height / 2).max(1) };
    if format.bytes_per_pixel() == 0 && rect.width > 8 {
        // And end at one: the bits after the last pixel of a row belong to nobody
        rect.width &= !7;
    }
    let (out, stride) = read(rect, 5);
    for line in out.chunks(stride).take(rect.height as usize - 1) {
        assert_eq!(&line[format.row_bytes(rect.width)..], &[0xA5; 5], "the padding of a row was written to");
    }
    assert_eq!(compact((out, stride), rect), expected(rect), "rectangle {rect:?}");
    // Back to the top, and the last row alone
    let rect = Rect { x: 0, y: 0, width, height: 1 };
    assert_eq!(compact(read(rect, 0), rect), expected(rect), "first row after later ones");
    let rect = Rect { x: 0, y: height - 1, width, height: 1 };
    assert_eq!(compact(read(rect, 0), rect), expected(rect), "last row");
    let rect = Rect::full(width, height);
    assert_eq!(compact(read(rect, 0), rect), whole, "whole frame after parts");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_convert_both_ways() {
        for (value, half) in [(0.0f32, 0u16), (1.0, 0x3C00), (-2.0, 0xC000), (0.5, 0x3800), (65504.0, 0x7BFF)]
        {
            assert_eq!(f32_to_half(value), half, "{value}");
            assert_eq!(half_to_f32(half), value, "{half:#x}");
        }
        assert_eq!(f32_to_half(f32::INFINITY), 0x7C00);
        assert_eq!(f32_to_half(1e10), 0x7C00);
        assert!(half_to_f32(0x7E00).is_nan());
        // The smallest subnormal, and every half survives the round trip
        assert_eq!(half_to_f32(1), 2f32.powi(-24));
        for half in (0..0x7C00u16).step_by(7) {
            assert_eq!(f32_to_half(half_to_f32(half)), half);
        }
    }

    #[test]
    fn every_format_packs_what_it_unpacks() {
        for &format in PixelFormat::ALL {
            let (width, height) = (13, 5);
            let pixels = image(format, width, height);
            let stride = format.row_bytes(width);
            assert_eq!(pixels.len(), stride * height as usize, "{format:?}");
            let values = unpack(format, &pixels, stride, width, height);
            assert_eq!(values.len(), (width * height * format.channels()) as usize, "{format:?}");
            assert_eq!(pack(format, &values, width, height), pixels, "{format:?}");
            assert_eq!(psnr(format, &pixels, stride, &pixels, stride, width, height), f64::INFINITY);
        }
    }

    #[test]
    fn the_distance_between_images_is_measured() {
        let format = PixelFormat::Bgr24;
        let a = image(format, 16, 16);
        let mut b = a.clone();
        for byte in &mut b {
            *byte = byte.saturating_add(1);
        }
        let distance = psnr(format, &a, 48, &b, 48, 16, 16);
        assert!((47.0..49.0).contains(&distance), "{distance}");
    }

    #[test]
    fn the_sink_keeps_what_is_written() {
        let mut sink = MemorySink::new();
        let reader = sink.clone();
        sink.write_all(b"abcdef").unwrap();
        sink.seek(SeekFrom::Start(2)).unwrap();
        sink.write_all(b"XY").unwrap();
        assert_eq!(reader.bytes(), b"abXYef");
    }
}
