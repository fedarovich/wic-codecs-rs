//! The pixel formats the codecs exchange with WIC.

use crate::Guid;

/// How one sample of a pixel is stored.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum Sample {
    /// One bit per pixel.
    Bit,
    /// Unsigned 8-bit integer.
    U8,
    /// Unsigned 16-bit integer, native byte order.
    U16,
    /// IEEE half-precision float.
    F16,
    /// IEEE single-precision float.
    F32,
    /// Signed 16-bit fixed point with 13 fractional bits (scRGB).
    Fixed16,
    /// Signed 32-bit fixed point with 24 fractional bits (scRGB).
    Fixed32,
    /// Several channels packed into one 16-bit or 32-bit word.
    Packed,
}

impl Sample {
    /// Returns the size of one sample in bytes; 0 for [`Sample::Bit`] and [`Sample::Packed`].
    #[must_use]
    pub const fn bytes(self) -> usize {
        match self {
            Sample::Bit | Sample::Packed => 0,
            Sample::U8 => 1,
            Sample::U16 | Sample::F16 | Sample::Fixed16 => 2,
            Sample::F32 | Sample::Fixed32 => 4,
        }
    }
}

/// The color channels of a pixel and their order in memory.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum ColorModel {
    /// One luminance channel.
    Gray,
    /// Red, green, blue.
    Rgb,
    /// Blue, green, red.
    Bgr,
    /// Cyan, magenta, yellow, black.
    Cmyk,
    /// Red, green, blue mantissas and a shared exponent (Radiance).
    Rgbe,
}

/// The fourth (or fifth) channel of a pixel.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum Alpha {
    /// The pixel has no such channel.
    None,
    /// Alpha; the color channels are not multiplied by it.
    Straight,
    /// Alpha; the color channels are multiplied by it.
    Premultiplied,
    /// Padding: the channel is there but means nothing.
    Ignored,
}

macro_rules! pixel_formats {
    ($( $(#[$doc:meta])* $variant:ident = $guid:literal, $name:literal, $bits:literal, $channels:literal,
        $sample:ident, $color:ident, $alpha:ident; )+) => {
        /// A pixel format of WIC that at least one codec reads or writes.
        ///
        /// The variants are named after the WIC formats (`GUID_WICPixelFormat32bppBGRA` is [`PixelFormat::Bgra32`]);
        /// channel order is the order in memory.
        #[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
        pub enum PixelFormat {
            $( $(#[$doc])* $variant, )+
        }

        impl PixelFormat {
            /// Every pixel format.
            pub const ALL: &'static [PixelFormat] = &[ $( PixelFormat::$variant, )+ ];

            /// Returns the WIC GUID of the format.
            #[must_use]
            pub const fn guid(self) -> Guid {
                match self { $( PixelFormat::$variant => Guid($guid), )+ }
            }

            /// Returns the name of the format as WIC spells it, without the `GUID_WICPixelFormat` prefix.
            #[must_use]
            pub const fn wic_name(self) -> &'static str {
                match self { $( PixelFormat::$variant => $name, )+ }
            }

            /// Returns the number of bits one pixel takes.
            #[must_use]
            pub const fn bits_per_pixel(self) -> u32 {
                match self { $( PixelFormat::$variant => $bits, )+ }
            }

            /// Returns the number of channels, the alpha or padding channel included.
            #[must_use]
            pub const fn channels(self) -> u32 {
                match self { $( PixelFormat::$variant => $channels, )+ }
            }

            /// Returns how a sample is stored.
            #[must_use]
            pub const fn sample(self) -> Sample {
                match self { $( PixelFormat::$variant => Sample::$sample, )+ }
            }

            /// Returns the color channels and their order.
            #[must_use]
            pub const fn color(self) -> ColorModel {
                match self { $( PixelFormat::$variant => ColorModel::$color, )+ }
            }

            /// Returns what the last channel means.
            #[must_use]
            pub const fn alpha(self) -> Alpha {
                match self { $( PixelFormat::$variant => Alpha::$alpha, )+ }
            }
        }
    };
}

pixel_formats! {
    /// 1 bit per pixel, 0 is black.
    BlackWhite = 0x6fddc324_4e03_4bfe_b185_3d77768dc905, "BlackWhite", 1, 1, Bit, Gray, None;
    /// 8-bit gray.
    Gray8 = 0x6fddc324_4e03_4bfe_b185_3d77768dc908, "8bppGray", 8, 1, U8, Gray, None;
    /// 16-bit gray.
    Gray16 = 0x6fddc324_4e03_4bfe_b185_3d77768dc90b, "16bppGray", 16, 1, U16, Gray, None;
    /// Half-float gray.
    Gray16Half = 0x6fddc324_4e03_4bfe_b185_3d77768dc93e, "16bppGrayHalf", 16, 1, F16, Gray, None;
    /// Float gray.
    Gray32Float = 0x6fddc324_4e03_4bfe_b185_3d77768dc911, "32bppGrayFloat", 32, 1, F32, Gray, None;
    /// 16-bit fixed-point gray.
    Gray16Fixed = 0x6fddc324_4e03_4bfe_b185_3d77768dc913, "16bppGrayFixedPoint", 16, 1, Fixed16, Gray, None;
    /// 32-bit fixed-point gray.
    Gray32Fixed = 0x6fddc324_4e03_4bfe_b185_3d77768dc93f, "32bppGrayFixedPoint", 32, 1, Fixed32, Gray, None;
    /// 5 bits per channel in a 16-bit word.
    Bgr555 = 0x6fddc324_4e03_4bfe_b185_3d77768dc909, "16bppBGR555", 16, 3, Packed, Bgr, None;
    /// 5, 6 and 5 bits in a 16-bit word.
    Bgr565 = 0x6fddc324_4e03_4bfe_b185_3d77768dc90a, "16bppBGR565", 16, 3, Packed, Bgr, None;
    /// 10 bits per channel in a 32-bit word.
    Bgr101010 = 0x6fddc324_4e03_4bfe_b185_3d77768dc914, "32bppBGR101010", 32, 3, Packed, Bgr, None;
    /// 10 bits per color channel and 2 bits of alpha in a 32-bit word.
    Rgba1010102 = 0x25238d72_fcf9_4522_b514_5578e5ad55e0, "32bppRGBA1010102", 32, 4, Packed, Rgb, Straight;
    /// 8-bit blue, green, red.
    Bgr24 = 0x6fddc324_4e03_4bfe_b185_3d77768dc90c, "24bppBGR", 24, 3, U8, Bgr, None;
    /// 8-bit red, green, blue.
    Rgb24 = 0x6fddc324_4e03_4bfe_b185_3d77768dc90d, "24bppRGB", 24, 3, U8, Rgb, None;
    /// 8-bit blue, green, red and a padding byte.
    Bgr32 = 0x6fddc324_4e03_4bfe_b185_3d77768dc90e, "32bppBGR", 32, 4, U8, Bgr, Ignored;
    /// 8-bit blue, green, red, alpha.
    Bgra32 = 0x6fddc324_4e03_4bfe_b185_3d77768dc90f, "32bppBGRA", 32, 4, U8, Bgr, Straight;
    /// 8-bit blue, green, red, alpha, premultiplied.
    Pbgra32 = 0x6fddc324_4e03_4bfe_b185_3d77768dc910, "32bppPBGRA", 32, 4, U8, Bgr, Premultiplied;
    /// 8-bit red, green, blue, alpha.
    Rgba32 = 0xf5c7ad2d_6a8d_43dd_a7a8_a29935261ae9, "32bppRGBA", 32, 4, U8, Rgb, Straight;
    /// 8-bit red, green, blue, alpha, premultiplied.
    Prgba32 = 0x3cc4a650_a527_4d37_a916_3142c7ebedba, "32bppPRGBA", 32, 4, U8, Rgb, Premultiplied;
    /// 16-bit red, green, blue.
    Rgb48 = 0x6fddc324_4e03_4bfe_b185_3d77768dc915, "48bppRGB", 48, 3, U16, Rgb, None;
    /// 16-bit blue, green, red.
    Bgr48 = 0xe605a384_b468_46ce_bb2e_36f180e64313, "48bppBGR", 48, 3, U16, Bgr, None;
    /// 16-bit red, green, blue, alpha.
    Rgba64 = 0x6fddc324_4e03_4bfe_b185_3d77768dc916, "64bppRGBA", 64, 4, U16, Rgb, Straight;
    /// 16-bit red, green, blue, alpha, premultiplied.
    Prgba64 = 0x6fddc324_4e03_4bfe_b185_3d77768dc917, "64bppPRGBA", 64, 4, U16, Rgb, Premultiplied;
    /// 16-bit blue, green, red, alpha.
    Bgra64 = 0x1562ff7c_d352_46f9_979e_42976b792246, "64bppBGRA", 64, 4, U16, Bgr, Straight;
    /// 16-bit blue, green, red, alpha, premultiplied.
    Pbgra64 = 0x8c518e8e_a4ec_468b_ae70_c9a35a9c5530, "64bppPBGRA", 64, 4, U16, Bgr, Premultiplied;
    /// Half-float red, green, blue.
    Rgb48Half = 0x6fddc324_4e03_4bfe_b185_3d77768dc93b, "48bppRGBHalf", 48, 3, F16, Rgb, None;
    /// Half-float red, green, blue and a padding sample.
    Rgb64Half = 0x6fddc324_4e03_4bfe_b185_3d77768dc942, "64bppRGBHalf", 64, 4, F16, Rgb, Ignored;
    /// Half-float red, green, blue, alpha.
    Rgba64Half = 0x6fddc324_4e03_4bfe_b185_3d77768dc93a, "64bppRGBAHalf", 64, 4, F16, Rgb, Straight;
    /// Half-float red, green, blue, alpha, premultiplied.
    Prgba64Half = 0x58ad26c2_c623_4d9d_b320_387e49f8c442, "64bppPRGBAHalf", 64, 4, F16, Rgb, Premultiplied;
    /// Float red, green, blue.
    Rgb96Float = 0xe3fed78f_e8db_4acf_84c1_e97f6136b327, "96bppRGBFloat", 96, 3, F32, Rgb, None;
    /// Float red, green, blue and a padding sample.
    Rgb128Float = 0x6fddc324_4e03_4bfe_b185_3d77768dc91b, "128bppRGBFloat", 128, 4, F32, Rgb, Ignored;
    /// Float red, green, blue, alpha.
    Rgba128Float = 0x6fddc324_4e03_4bfe_b185_3d77768dc919, "128bppRGBAFloat", 128, 4, F32, Rgb, Straight;
    /// Float red, green, blue, alpha, premultiplied.
    Prgba128Float = 0x6fddc324_4e03_4bfe_b185_3d77768dc91a, "128bppPRGBAFloat", 128, 4, F32, Rgb, Premultiplied;
    /// 16-bit fixed-point red, green, blue.
    Rgb48Fixed = 0x6fddc324_4e03_4bfe_b185_3d77768dc912, "48bppRGBFixedPoint", 48, 3, Fixed16, Rgb, None;
    /// 16-bit fixed-point red, green, blue and a padding sample.
    Rgb64Fixed = 0x6fddc324_4e03_4bfe_b185_3d77768dc940, "64bppRGBFixedPoint", 64, 4, Fixed16, Rgb, Ignored;
    /// 16-bit fixed-point red, green, blue, alpha.
    Rgba64Fixed = 0x6fddc324_4e03_4bfe_b185_3d77768dc91d, "64bppRGBAFixedPoint", 64, 4, Fixed16, Rgb, Straight;
    /// 32-bit fixed-point red, green, blue.
    Rgb96Fixed = 0x6fddc324_4e03_4bfe_b185_3d77768dc918, "96bppRGBFixedPoint", 96, 3, Fixed32, Rgb, None;
    /// 32-bit fixed-point red, green, blue and a padding sample.
    Rgb128Fixed = 0x6fddc324_4e03_4bfe_b185_3d77768dc941, "128bppRGBFixedPoint", 128, 4, Fixed32, Rgb, Ignored;
    /// 32-bit fixed-point red, green, blue, alpha.
    Rgba128Fixed = 0x6fddc324_4e03_4bfe_b185_3d77768dc91e, "128bppRGBAFixedPoint", 128, 4, Fixed32, Rgb, Straight;
    /// Radiance RGBE.
    Rgbe32 = 0x6fddc324_4e03_4bfe_b185_3d77768dc93d, "32bppRGBE", 32, 4, U8, Rgbe, None;
    /// 8-bit cyan, magenta, yellow, black.
    Cmyk32 = 0x6fddc324_4e03_4bfe_b185_3d77768dc91c, "32bppCMYK", 32, 4, U8, Cmyk, None;
    /// 16-bit cyan, magenta, yellow, black.
    Cmyk64 = 0x6fddc324_4e03_4bfe_b185_3d77768dc91f, "64bppCMYK", 64, 4, U16, Cmyk, None;
    /// 8-bit cyan, magenta, yellow, black, alpha.
    CmykAlpha40 = 0x6fddc324_4e03_4bfe_b185_3d77768dc92c, "40bppCMYKAlpha", 40, 5, U8, Cmyk, Straight;
    /// 16-bit cyan, magenta, yellow, black, alpha.
    CmykAlpha80 = 0x6fddc324_4e03_4bfe_b185_3d77768dc92d, "80bppCMYKAlpha", 80, 5, U16, Cmyk, Straight;
}

impl PixelFormat {
    /// Finds the format with a WIC GUID.
    #[must_use]
    pub fn from_guid(guid: Guid) -> Option<PixelFormat> {
        Self::ALL.iter().copied().find(|format| format.guid() == guid)
    }

    /// Returns the number of bytes one pixel takes; 0 for [`PixelFormat::BlackWhite`].
    #[must_use]
    pub const fn bytes_per_pixel(self) -> usize {
        (self.bits_per_pixel() / 8) as usize
    }

    /// Returns the number of bytes a row of `width` pixels takes, without padding.
    ///
    /// A row that does not fit the address space (possible in a 32-bit process) counts as `usize::MAX` bytes,
    /// so that every check of a size against a buffer or a limit fails instead of wrapping around.
    #[must_use]
    pub const fn row_bytes(self, width: u32) -> usize {
        let bytes = (width as u64 * self.bits_per_pixel() as u64).div_ceil(8);
        if bytes > usize::MAX as u64 { usize::MAX } else { bytes as usize }
    }

    /// Returns whether the format has an alpha channel.
    #[must_use]
    pub const fn has_alpha(self) -> bool {
        matches!(self.alpha(), Alpha::Straight | Alpha::Premultiplied)
    }

    /// Returns the format with the same samples and channel order but straight, premultiplied or no alpha.
    ///
    /// `None` when WIC has no such format.
    #[must_use]
    pub fn with_alpha(self, alpha: Alpha) -> Option<PixelFormat> {
        Self::ALL.iter().copied().find(|other| {
            other.alpha() == alpha
                && other.color() == self.color()
                && other.sample() == self.sample()
                && (other.sample() != Sample::Packed || other.bits_per_pixel() == self.bits_per_pixel())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn guids_and_names_are_unique() {
        let guids: HashSet<_> = PixelFormat::ALL.iter().map(|format| format.guid()).collect();
        let names: HashSet<_> = PixelFormat::ALL.iter().map(|format| format.wic_name()).collect();
        assert_eq!(guids.len(), PixelFormat::ALL.len());
        assert_eq!(names.len(), PixelFormat::ALL.len());
    }

    #[test]
    fn bits_follow_from_channels_and_samples() {
        for &format in PixelFormat::ALL {
            let sample = format.sample().bytes() as u32;
            if sample > 0 {
                assert_eq!(format.bits_per_pixel(), format.channels() * sample * 8, "{format:?}");
            }
            assert!(
                format.wic_name().starts_with(&format.bits_per_pixel().to_string())
                    || format.bits_per_pixel() == 1
            );
        }
    }

    #[test]
    fn from_guid_round_trips() {
        for &format in PixelFormat::ALL {
            assert_eq!(PixelFormat::from_guid(format.guid()), Some(format));
        }
        assert_eq!(PixelFormat::from_guid(Guid(1)), None);
    }

    #[test]
    fn row_bytes_round_up() {
        assert_eq!(PixelFormat::BlackWhite.row_bytes(9), 2);
        assert_eq!(PixelFormat::Bgr24.row_bytes(5), 15);
        assert_eq!(PixelFormat::Rgba128Float.row_bytes(2), 32);
    }

    #[test]
    fn with_alpha_finds_the_sibling_format() {
        assert_eq!(PixelFormat::Bgra32.with_alpha(Alpha::Premultiplied), Some(PixelFormat::Pbgra32));
        assert_eq!(PixelFormat::Rgba64.with_alpha(Alpha::None), Some(PixelFormat::Rgb48));
        assert_eq!(PixelFormat::Bgr24.with_alpha(Alpha::Straight), Some(PixelFormat::Bgra32));
        assert_eq!(PixelFormat::Cmyk32.with_alpha(Alpha::Premultiplied), None);
    }
}
