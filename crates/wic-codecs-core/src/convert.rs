//! The few pixel conversions the backends need around their libraries.
//!
//! WIC converts between pixel formats for applications. What is here closes the gaps between the layouts a
//! library produces or takes and the layouts WIC names: channel order, sample depth, a missing alpha channel.
//! The loops are written over fixed-size chunks so that the compiler vectorizes them.

/// Swaps the first and third byte of every pixel: RGB to BGR and back, for 3 or 4 bytes per pixel.
///
/// # Panics
///
/// When `bytes_per_pixel` is not 3 or 4.
pub fn swap_red_blue_8(pixels: &mut [u8], bytes_per_pixel: usize) {
    match bytes_per_pixel {
        3 => {
            for pixel in pixels.chunks_exact_mut(3) {
                pixel.swap(0, 2);
            }
        }
        4 => {
            for pixel in pixels.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
        }
        other => panic!("{other} bytes per pixel cannot be swapped"),
    }
}

/// Swaps the first and third 16-bit sample of every pixel, for 3 or 4 samples per pixel.
///
/// # Panics
///
/// When `samples_per_pixel` is not 3 or 4.
pub fn swap_red_blue_16(pixels: &mut [u8], samples_per_pixel: usize) {
    assert!(
        samples_per_pixel == 3 || samples_per_pixel == 4,
        "{samples_per_pixel} samples cannot be swapped"
    );
    for pixel in pixels.chunks_exact_mut(samples_per_pixel * 2) {
        pixel.swap(0, 4);
        pixel.swap(1, 5);
    }
}

/// Copies 3-byte pixels to 4-byte pixels with an opaque fourth byte, optionally swapping the first and third.
///
/// Converts as many pixels as both slices hold.
pub fn expand_3_to_4(source: &[u8], target: &mut [u8], swap: bool) {
    let (first, third) = if swap { (2, 0) } else { (0, 2) };
    for (input, output) in source.chunks_exact(3).zip(target.chunks_exact_mut(4)) {
        output[0] = input[first];
        output[1] = input[1];
        output[2] = input[third];
        output[3] = 0xFF;
    }
}

/// Copies 4-byte pixels to 3-byte pixels, dropping the fourth byte, optionally swapping the first and third.
///
/// Converts as many pixels as both slices hold.
pub fn drop_4_to_3(source: &[u8], target: &mut [u8], swap: bool) {
    let (first, third) = if swap { (2, 0) } else { (0, 2) };
    for (input, output) in source.chunks_exact(4).zip(target.chunks_exact_mut(3)) {
        output[0] = input[first];
        output[1] = input[1];
        output[2] = input[third];
    }
}

/// Sets the fourth byte of every 4-byte pixel to opaque.
pub fn fill_alpha_8(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        pixel[3] = 0xFF;
    }
}

/// Multiplies the color bytes of every 4-byte pixel by its alpha, rounding to nearest.
pub fn premultiply_8(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        if alpha != 0xFF {
            for channel in &mut pixel[..3] {
                let product = u32::from(*channel) * alpha + 128;
                *channel = ((product + (product >> 8)) >> 8) as u8;
            }
        }
    }
}

/// Divides the color bytes of every 4-byte pixel by its alpha, rounding to nearest.
pub fn unpremultiply_8(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        if alpha != 0xFF && alpha != 0 {
            for channel in &mut pixel[..3] {
                *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
}

/// Widens a sample of `depth` bits to 16 bits so that the largest value becomes 65535.
///
/// # Panics
///
/// When `depth` is not between 1 and 16 (debug builds).
#[inline]
#[must_use]
pub const fn scale_to_16(value: u16, depth: u32) -> u16 {
    debug_assert!(depth >= 1 && depth <= 16);
    if depth >= 16 {
        return value;
    }
    // Replicate the bits: exact for every depth that divides 16 and off by at most one otherwise
    let mut result = (value as u32) << (16 - depth);
    let mut shift = depth;
    while shift < 16 {
        result |= result >> shift;
        shift *= 2;
    }
    result as u16
}

/// Narrows a 16-bit sample to `depth` bits, rounding to nearest.
#[inline]
#[must_use]
pub const fn scale_from_16(value: u16, depth: u32) -> u16 {
    if depth >= 16 {
        return value;
    }
    let max = (1u32 << depth) - 1;
    ((value as u32 * max + 32767) / 65535) as u16
}

/// Widens every 16-bit sample of `depth` significant bits in place to the full 16-bit range.
pub fn widen_samples_16(samples: &mut [u8], depth: u32) {
    if depth >= 16 {
        return;
    }
    for sample in samples.chunks_exact_mut(2) {
        let value = u16::from_ne_bytes([sample[0], sample[1]]);
        sample.copy_from_slice(&scale_to_16(value, depth).to_ne_bytes());
    }
}

/// Reads the 16-bit sample at a sample index of a byte slice.
#[inline]
#[must_use]
pub fn read_u16(bytes: &[u8], index: usize) -> u16 {
    u16::from_ne_bytes([bytes[index * 2], bytes[index * 2 + 1]])
}

/// Writes the 16-bit sample at a sample index of a byte slice.
#[inline]
pub fn write_u16(bytes: &mut [u8], index: usize, value: u16) {
    bytes[index * 2..index * 2 + 2].copy_from_slice(&value.to_ne_bytes());
}

/// Converts a quality of the WIC convention, 0 to 1, to the 0 to 100 scale most libraries use.
#[must_use]
pub fn quality_to_percent(quality: f32) -> f32 {
    (quality * 100.0).clamp(0.0, 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swaps_and_expansions() {
        let mut rgb = [1u8, 2, 3, 4, 5, 6];
        swap_red_blue_8(&mut rgb, 3);
        assert_eq!(rgb, [3, 2, 1, 6, 5, 4]);

        let mut rgba = [1u8, 2, 3, 9, 4, 5, 6, 9];
        swap_red_blue_8(&mut rgba, 4);
        assert_eq!(rgba, [3, 2, 1, 9, 6, 5, 4, 9]);

        let mut wide = [1u8, 0, 2, 0, 3, 0];
        swap_red_blue_16(&mut wide, 3);
        assert_eq!(wide, [3, 0, 2, 0, 1, 0]);

        let mut four = [0u8; 8];
        expand_3_to_4(&[1, 2, 3, 4, 5, 6], &mut four, true);
        assert_eq!(four, [3, 2, 1, 255, 6, 5, 4, 255]);

        let mut three = [0u8; 6];
        drop_4_to_3(&four, &mut three, true);
        assert_eq!(three, [1, 2, 3, 4, 5, 6]);

        let mut alpha = [1u8, 2, 3, 0];
        fill_alpha_8(&mut alpha);
        assert_eq!(alpha[3], 255);
    }

    #[test]
    fn premultiplication_round_trips_at_the_ends() {
        let mut pixels = [255u8, 128, 0, 255, 255, 128, 0, 0, 200, 100, 50, 128];
        premultiply_8(&mut pixels);
        assert_eq!(&pixels[..8], &[255, 128, 0, 255, 0, 0, 0, 0]);
        assert_eq!(&pixels[8..], &[100, 50, 25, 128]);
        unpremultiply_8(&mut pixels);
        assert_eq!(&pixels[8..11], &[199, 100, 50]);
    }

    #[test]
    fn depth_scaling_keeps_the_ends() {
        for depth in 1..=16 {
            let max = ((1u32 << depth) - 1) as u16;
            assert_eq!(scale_to_16(0, depth), 0, "depth {depth}");
            assert_eq!(scale_to_16(max, depth), 65535, "depth {depth}");
            assert_eq!(scale_from_16(65535, depth), max, "depth {depth}");
            assert_eq!(scale_from_16(scale_to_16(max / 2, depth), depth), max / 2, "depth {depth}");
        }
        let mut samples = 1023u16.to_ne_bytes();
        widen_samples_16(&mut samples, 10);
        assert_eq!(u16::from_ne_bytes(samples), 65535);
    }

    #[test]
    fn sample_access() {
        let mut bytes = [0u8; 6];
        write_u16(&mut bytes, 2, 0xABCD);
        assert_eq!(read_u16(&bytes, 2), 0xABCD);
        assert_eq!(quality_to_percent(0.75), 75.0);
        assert_eq!(quality_to_percent(7.0), 100.0);
    }
}
