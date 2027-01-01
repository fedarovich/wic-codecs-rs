//! The table of the formats.
//!
//! Everything that is a fact about a format rather than code lives here: its name, file extensions, MIME types,
//! signatures, identifiers, pixel formats and encoder options. Registration, the installer and the documentation
//! are generated from this table.

pub mod options;

use crate::{Guid, OptionDescriptor, PixelFormat};

/// The name of the product, which the names of the codecs end in.
pub const PRODUCT: &str = "WIC Codecs RS";

/// The name the codecs give as their author, and the installers as their manufacturer.
pub const AUTHOR: &str = "Pavel Fedarovich";

/// The version the codecs register, taken from the package.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

// Every identifier of the project is one GUID whose third and fourth byte say what it names:
// 5752KKFF-C462-495D-95EB-C7EB4D4158AB, KK the kind and FF the number of the format.
const GUID_BASE: u128 = 0x57520000_C462_495D_95EB_C7EB4D4158AB;

const KIND_DECODER: u8 = 0x01;
const KIND_ENCODER: u8 = 0x02;
const KIND_CONTAINER: u8 = 0x03;

const fn project_guid(kind: u8, number: u8) -> Guid {
    Guid(GUID_BASE | ((kind as u128) << 104) | ((number as u128) << 96))
}

/// The vendor GUID every codec registers.
pub const VENDOR: Guid = project_guid(0x00, 0x00);

/// The upgrade code of the installer.
pub const UPGRADE_CODE: Guid = project_guid(0xEE, 0x00);

/// The ETW provider the codecs log to.
pub const ETW_PROVIDER: Guid = project_guid(0xFF, 0x00);

/// The component category WIC lists bitmap decoders in.
pub const CATID_WIC_BITMAP_DECODERS: Guid = Guid(0x7ED96837_96F0_4812_B211_F13C24117ED3);

/// The component category WIC lists bitmap encoders in.
pub const CATID_WIC_BITMAP_ENCODERS: Guid = Guid(0xAC757296_3522_4E11_9862_C17BE5A1767E);

/// A byte pattern WIC looks for to recognize a file.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Pattern {
    /// The offset of the pattern in the file.
    pub position: u32,
    /// The bytes.
    pub bytes: &'static [u8],
    /// The bits of each byte that are compared; as long as [`Pattern::bytes`].
    pub mask: &'static [u8],
}

impl Pattern {
    /// Returns whether the start of a file matches the pattern.
    #[must_use]
    pub fn matches(&self, header: &[u8]) -> bool {
        let start = self.position as usize;
        header.get(start..start + self.bytes.len()).is_some_and(|window| {
            window
                .iter()
                .zip(self.bytes)
                .zip(self.mask)
                .all(|((&byte, &expected), &mask)| byte & mask == expected & mask)
        })
    }
}

/// A format the codecs read and write.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum FormatId {
    /// JPEG.
    Jpeg,
    /// WebP.
    WebP,
    /// JPEG XL.
    JpegXl,
    /// JPEG 2000.
    Jpeg2000,
    /// JPEG XR.
    JpegXr,
    /// AVIF.
    Avif,
    /// HEIC and the other HEIF payloads.
    Heic,
}

/// Everything that is known about a format without running its code.
#[derive(Debug)]
pub struct Format {
    /// The format.
    pub id: FormatId,
    /// The name that selects the format in the installer (`Format<Key>`) and in `WICCODECSRS_FORMATS`.
    pub key: &'static str,
    /// The name shown to people.
    pub display_name: &'static str,
    /// The number of the format in the identifiers of the project.
    pub number: u8,
    /// The file extensions, with their dot, lower case.
    pub extensions: &'static [&'static str],
    /// The MIME types.
    pub mime_types: &'static [&'static str],
    /// The signatures a decoder is found by.
    pub patterns: &'static [Pattern],
    /// The container format GUID of WIC when WIC defines one for the format.
    pub wic_container: Option<Guid>,
    /// The pixel formats the decoder hands out.
    pub decoder_formats: &'static [PixelFormat],
    /// The pixel formats the encoder takes.
    pub encoder_formats: &'static [PixelFormat],
    /// The options of the encoder.
    pub options: &'static [OptionDescriptor],
    /// Whether a file can hold an animation.
    pub animation: bool,
    /// Whether the format can store pixels without loss.
    pub lossless: bool,
    /// Whether Windows has a codec of its own for the format; such a format is not registered unless asked for.
    pub inbox: bool,
    /// Whether the format is only there in builds with HEIC support.
    pub requires_heic: bool,
    /// The libraries the codec is built on, for the documentation.
    pub libraries: &'static str,
}

impl Format {
    /// Returns the class identifier of the decoder.
    #[must_use]
    pub const fn decoder_clsid(&self) -> Guid {
        project_guid(KIND_DECODER, self.number)
    }

    /// Returns the class identifier of the encoder.
    #[must_use]
    pub const fn encoder_clsid(&self) -> Guid {
        project_guid(KIND_ENCODER, self.number)
    }

    /// Returns the container format GUID: the one of WIC where there is one, so that applications asking for
    /// "the JPEG codec" find it, and one of the project otherwise.
    #[must_use]
    pub const fn container_format(&self) -> Guid {
        match self.wic_container {
            Some(guid) => guid,
            None => project_guid(KIND_CONTAINER, self.number),
        }
    }

    /// Returns whether any decoder format has an alpha channel.
    #[must_use]
    pub fn supports_alpha(&self) -> bool {
        self.decoder_formats.iter().any(|format| format.has_alpha())
    }

    /// Returns whether the start of a file matches a signature of the format.
    #[must_use]
    pub fn matches(&self, header: &[u8]) -> bool {
        self.patterns.iter().any(|pattern| pattern.matches(header))
    }
}

const fn exact(position: u32, bytes: &'static [u8]) -> Pattern {
    // A mask of all ones, as long as any signature here
    const ONES: [u8; 16] = [0xFF; 16];
    let (mask, _) = ONES.split_at(bytes.len());
    Pattern { position, bytes, mask }
}

use PixelFormat as P;

static FORMATS: [Format; 7] = [
    Format {
        id: FormatId::Jpeg,
        key: "Jpeg",
        display_name: "JPEG",
        number: 0x01,
        extensions: &[".jpg", ".jpeg", ".jpe", ".jfif"],
        mime_types: &["image/jpeg"],
        patterns: &[exact(0, &[0xFF, 0xD8, 0xFF])],
        wic_container: Some(Guid(0x19e4a5aa_5662_4fc5_a0c0_1758028e1057)),
        decoder_formats: &[
            P::Bgr24,
            P::Rgb24,
            P::Bgra32,
            P::Rgba32,
            P::Gray8,
            P::Cmyk32,
            P::Rgb48,
            P::Gray16,
            P::Cmyk64,
        ],
        encoder_formats: &[
            P::Bgr24,
            P::Rgb24,
            P::Bgr32,
            P::Bgra32,
            P::Rgba32,
            P::Gray8,
            P::Cmyk32,
            P::Rgb48,
            P::Gray16,
            P::Cmyk64,
        ],
        options: options::JPEG,
        animation: false,
        lossless: true,
        inbox: true,
        requires_heic: false,
        libraries: "libjpeg-turbo",
    },
    Format {
        id: FormatId::WebP,
        key: "WebP",
        display_name: "WebP",
        number: 0x02,
        extensions: &[".webp"],
        mime_types: &["image/webp"],
        patterns: &[Pattern {
            position: 0,
            bytes: b"RIFF\0\0\0\0WEBP",
            mask: &[0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF],
        }],
        wic_container: Some(Guid(0xe094b0e2_67f2_45b3_b0ea_115337ca7cf3)),
        decoder_formats: &[P::Bgra32, P::Bgr24, P::Rgba32, P::Rgb24, P::Pbgra32, P::Prgba32],
        encoder_formats: &[P::Bgra32, P::Bgr24, P::Rgba32, P::Rgb24, P::Bgr32],
        options: options::WEBP,
        animation: true,
        lossless: true,
        inbox: false,
        requires_heic: false,
        libraries: "libwebp",
    },
    Format {
        id: FormatId::JpegXl,
        key: "JpegXl",
        display_name: "JPEG XL",
        number: 0x03,
        extensions: &[".jxl"],
        mime_types: &["image/jxl"],
        patterns: &[
            exact(0, &[0xFF, 0x0A]),
            exact(0, &[0x00, 0x00, 0x00, 0x0C, 0x4A, 0x58, 0x4C, 0x20, 0x0D, 0x0A, 0x87, 0x0A]),
        ],
        wic_container: Some(Guid(0xfec14e3f_427a_4736_aae6_27ed84f69322)),
        decoder_formats: &[
            P::Bgra32,
            P::Bgr24,
            P::Rgba32,
            P::Rgb24,
            P::Gray8,
            P::Rgba64,
            P::Rgb48,
            P::Gray16,
            P::Rgba64Half,
            P::Rgb48Half,
            P::Gray16Half,
            P::Rgba128Float,
            P::Rgb96Float,
            P::Gray32Float,
        ],
        encoder_formats: &[
            P::Bgra32,
            P::Bgr24,
            P::Rgba32,
            P::Rgb24,
            P::Bgr32,
            P::Gray8,
            P::Rgba64,
            P::Rgb48,
            P::Gray16,
            P::Rgba64Half,
            P::Rgb48Half,
            P::Gray16Half,
            P::Rgba128Float,
            P::Rgb96Float,
            P::Gray32Float,
        ],
        options: options::JPEG_XL,
        animation: true,
        lossless: true,
        inbox: false,
        requires_heic: false,
        libraries: "libjxl",
    },
    Format {
        id: FormatId::Jpeg2000,
        key: "Jpeg2000",
        display_name: "JPEG 2000",
        number: 0x04,
        extensions: &[".jp2", ".j2k", ".j2c", ".jpc", ".jpf", ".jpx", ".jph", ".jhc"],
        mime_types: &["image/jp2", "image/jpx", "image/j2c", "image/jph"],
        patterns: &[
            exact(0, &[0x00, 0x00, 0x00, 0x0C, 0x6A, 0x50, 0x20, 0x20, 0x0D, 0x0A, 0x87, 0x0A]),
            exact(0, &[0xFF, 0x4F, 0xFF, 0x51]),
        ],
        wic_container: None,
        decoder_formats: &[
            P::Bgra32,
            P::Bgr24,
            P::Rgba32,
            P::Rgb24,
            P::Gray8,
            P::Rgba64,
            P::Rgb48,
            P::Gray16,
            P::Cmyk32,
            P::Cmyk64,
        ],
        encoder_formats: &[
            P::Bgra32,
            P::Bgr24,
            P::Rgba32,
            P::Rgb24,
            P::Bgr32,
            P::Gray8,
            P::Rgba64,
            P::Rgb48,
            P::Gray16,
            P::Cmyk32,
            P::Cmyk64,
        ],
        options: options::JPEG_2000,
        animation: false,
        lossless: true,
        inbox: false,
        requires_heic: false,
        libraries: "OpenJPEG",
    },
    Format {
        id: FormatId::JpegXr,
        key: "JpegXr",
        display_name: "JPEG XR",
        number: 0x05,
        extensions: &[".jxr", ".wdp", ".hdp"],
        mime_types: &["image/vnd.ms-photo", "image/jxr"],
        patterns: &[exact(0, &[0x49, 0x49, 0xBC])],
        wic_container: Some(Guid(0x57a37caa_367a_4540_916b_f183c5093a4b)),
        decoder_formats: JXR_FORMATS,
        encoder_formats: JXR_FORMATS,
        options: options::JPEG_XR,
        animation: false,
        lossless: true,
        inbox: true,
        requires_heic: false,
        libraries: "jxrlib",
    },
    Format {
        id: FormatId::Avif,
        key: "Avif",
        display_name: "AVIF",
        number: 0x06,
        extensions: &[".avif", ".avifs"],
        mime_types: &["image/avif", "image/avif-sequence"],
        patterns: &[
            exact(4, b"ftypavif"),
            exact(4, b"ftypavis"),
            exact(4, b"ftypmif1"),
            exact(4, b"ftypmsf1"),
        ],
        wic_container: None,
        decoder_formats: &[
            P::Bgra32,
            P::Bgr24,
            P::Rgba32,
            P::Rgb24,
            P::Pbgra32,
            P::Prgba32,
            P::Gray8,
            P::Rgba64,
            P::Rgb48,
            P::Prgba64,
            P::Gray16,
        ],
        encoder_formats: &[
            P::Bgra32,
            P::Bgr24,
            P::Rgba32,
            P::Rgb24,
            P::Bgr32,
            P::Pbgra32,
            P::Prgba32,
            P::Gray8,
            P::Rgba64,
            P::Rgb48,
            P::Prgba64,
            P::Gray16,
        ],
        options: options::AVIF,
        animation: true,
        lossless: true,
        inbox: false,
        requires_heic: false,
        libraries: "libavif, dav1d, libaom",
    },
    Format {
        id: FormatId::Heic,
        key: "Heic",
        display_name: "HEIC",
        number: 0x07,
        extensions: &[".heic", ".heif", ".heics", ".heifs", ".hif"],
        mime_types: &["image/heic", "image/heif", "image/heic-sequence", "image/heif-sequence"],
        patterns: &[
            exact(4, b"ftypheic"),
            exact(4, b"ftypheix"),
            exact(4, b"ftypheim"),
            exact(4, b"ftypheis"),
            exact(4, b"ftyphevc"),
            exact(4, b"ftyphevx"),
            exact(4, b"ftyphevm"),
            exact(4, b"ftyphevs"),
            exact(4, b"ftypmif1"),
            exact(4, b"ftypmsf1"),
            exact(4, b"ftypmif2"),
            exact(4, b"ftypmiaf"),
            exact(4, b"ftypj2ki"),
            exact(4, b"ftypj2is"),
            exact(4, b"ftypjpeg"),
            exact(4, b"ftypjpgs"),
        ],
        wic_container: Some(Guid(0xe1e62521_6787_405b_a339_500715b5763f)),
        decoder_formats: &[
            P::Bgra32,
            P::Bgr24,
            P::Rgba32,
            P::Rgb24,
            P::Gray8,
            P::Rgba64,
            P::Rgb48,
            P::Gray16,
        ],
        encoder_formats: &[
            P::Bgra32,
            P::Bgr24,
            P::Rgba32,
            P::Rgb24,
            P::Bgr32,
            P::Gray8,
            P::Rgba64,
            P::Rgb48,
            P::Gray16,
        ],
        options: options::HEIC,
        animation: true,
        lossless: true,
        inbox: false,
        requires_heic: true,
        libraries: "libheif, libde265, Kvazaar",
    },
];

// JPEG XR stores the pixel format of WIC itself, so the codec hands out and takes what the file names
static JXR_FORMATS: &[PixelFormat] = &[
    P::Bgr24,
    P::Rgb24,
    P::Bgr32,
    P::Bgra32,
    P::Pbgra32,
    P::Rgba32,
    P::Prgba32,
    P::Gray8,
    P::BlackWhite,
    P::Bgr555,
    P::Bgr565,
    P::Bgr101010,
    P::Gray16,
    P::Rgb48,
    P::Rgba64,
    P::Prgba64,
    P::Gray16Half,
    P::Rgb48Half,
    P::Rgb64Half,
    P::Rgba64Half,
    P::Gray32Float,
    P::Rgb96Float,
    P::Rgb128Float,
    P::Rgba128Float,
    P::Prgba128Float,
    P::Gray16Fixed,
    P::Gray32Fixed,
    P::Rgb48Fixed,
    P::Rgb64Fixed,
    P::Rgba64Fixed,
    P::Rgb96Fixed,
    P::Rgb128Fixed,
    P::Rgba128Fixed,
    P::Rgbe32,
    P::Cmyk32,
    P::Cmyk64,
    P::CmykAlpha40,
    P::CmykAlpha80,
];

/// Returns every format, whether or not this build has its codec.
#[must_use]
pub fn all() -> &'static [Format] {
    &FORMATS
}

/// Returns the formats of a build with or without HEIC support.
pub fn available(heic: bool) -> impl Iterator<Item = &'static Format> {
    FORMATS.iter().filter(move |format| heic || !format.requires_heic)
}

/// Returns the description of a format.
#[must_use]
pub fn get(id: FormatId) -> &'static Format {
    FORMATS.iter().find(|format| format.id == id).expect("every format is in the table")
}

/// Finds a format by its key, without regard to case.
#[must_use]
pub fn find(key: &str) -> Option<&'static Format> {
    FORMATS.iter().find(|format| format.key.eq_ignore_ascii_case(key))
}

/// Finds the format a decoder class identifier belongs to.
#[must_use]
pub fn by_decoder_clsid(clsid: Guid) -> Option<&'static Format> {
    FORMATS.iter().find(|format| format.decoder_clsid() == clsid)
}

/// Finds the format an encoder class identifier belongs to.
#[must_use]
pub fn by_encoder_clsid(clsid: Guid) -> Option<&'static Format> {
    FORMATS.iter().find(|format| format.encoder_clsid() == clsid)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn identifiers_follow_the_scheme_and_are_unique() {
        assert_eq!(VENDOR.to_string(), "{57520000-C462-495D-95EB-C7EB4D4158AB}");
        assert_eq!(ETW_PROVIDER.to_string(), "{5752FF00-C462-495D-95EB-C7EB4D4158AB}");
        let jpeg = get(FormatId::Jpeg);
        assert_eq!(jpeg.decoder_clsid().to_string(), "{57520101-C462-495D-95EB-C7EB4D4158AB}");
        assert_eq!(jpeg.encoder_clsid().to_string(), "{57520201-C462-495D-95EB-C7EB4D4158AB}");
        let jp2 = get(FormatId::Jpeg2000);
        assert_eq!(jp2.container_format().to_string(), "{57520304-C462-495D-95EB-C7EB4D4158AB}");

        let mut seen = HashSet::new();
        for format in all() {
            assert!(seen.insert(format.decoder_clsid()));
            assert!(seen.insert(format.encoder_clsid()));
            assert!(seen.insert(format.container_format()));
            assert!(seen.insert(Guid(u128::from(format.number))), "number of {}", format.key);
        }
    }

    #[test]
    fn keys_and_extensions_are_well_formed() {
        let mut extensions = HashSet::new();
        for format in all() {
            assert!(format.key.chars().all(|c| c.is_ascii_alphanumeric()), "{}", format.key);
            assert!(!format.decoder_formats.is_empty() && !format.encoder_formats.is_empty());
            assert!(!format.patterns.is_empty() && !format.mime_types.is_empty());
            for extension in format.extensions {
                assert!(extension.starts_with('.') && *extension == extension.to_ascii_lowercase());
                assert!(extensions.insert(*extension), "{extension} belongs to two formats");
            }
            for pattern in format.patterns {
                assert_eq!(pattern.bytes.len(), pattern.mask.len());
            }
        }
    }

    #[test]
    fn option_names_are_unique_within_a_format() {
        for format in all() {
            let mut names = HashSet::new();
            for option in format.options {
                assert!(names.insert(option.name.to_ascii_lowercase()), "{}: {}", format.key, option.name);
                assert!(!option.doc.is_empty());
            }
        }
    }

    #[test]
    fn signatures_recognize_files() {
        assert!(get(FormatId::Jpeg).matches(&[0xFF, 0xD8, 0xFF, 0xE0]));
        assert!(get(FormatId::WebP).matches(b"RIFF\x24\x00\x00\x00WEBPVP8 "));
        assert!(!get(FormatId::WebP).matches(b"RIFF\x24\x00\x00\x00WAVEfmt "));
        assert!(get(FormatId::JpegXl).matches(&[0xFF, 0x0A, 0x00]));
        assert!(get(FormatId::Avif).matches(b"\0\0\0\x1Cftypavif\0\0\0\0"));
        assert!(get(FormatId::Heic).matches(b"\0\0\0\x18ftypheic\0\0\0\0"));
        assert!(!get(FormatId::Heic).matches(b"\0\0\0\x18ftypavif\0\0\0\0"));
        assert!(get(FormatId::JpegXr).matches(&[0x49, 0x49, 0xBC, 0x01]));
        assert!(!get(FormatId::Jpeg).matches(&[0xFF]));
    }

    #[test]
    fn lookup() {
        assert_eq!(find("jpegxl").map(|format| format.id), Some(FormatId::JpegXl));
        assert!(find("Png").is_none());
        assert_eq!(available(false).count(), 6);
        assert_eq!(available(true).count(), 7);
        let heic = get(FormatId::Heic);
        assert_eq!(by_decoder_clsid(heic.decoder_clsid()).map(|format| format.id), Some(FormatId::Heic));
        assert_eq!(by_encoder_clsid(heic.encoder_clsid()).map(|format| format.id), Some(FormatId::Heic));
        assert!(by_encoder_clsid(heic.decoder_clsid()).is_none());
    }
}
