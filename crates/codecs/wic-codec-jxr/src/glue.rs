//! What the decoder and the encoder share: pixel formats and errors.

use std::io;

use jxr_sys::*;
use wic_codecs_core::{Error, Guid, PixelFormat};

/// Returns the identifier of a pixel format, which is the same for the library as for Windows.
pub(crate) fn guid(format: PixelFormat) -> GUID {
    let (data1, data2, data3, data4) = format.guid().fields();
    GUID { Data1: data1, Data2: data2, Data3: data3, Data4: data4 }
}

/// Returns the pixel format with an identifier.
pub(crate) fn format(guid: &GUID) -> Option<PixelFormat> {
    let value = u128::from(guid.Data1) << 96
        | u128::from(guid.Data2) << 80
        | u128::from(guid.Data3) << 64
        | u128::from(u64::from_be_bytes(guid.Data4));
    PixelFormat::from_guid(Guid(value))
}

/// Returns what the library knows about a pixel format, when it knows it.
pub(crate) fn describe(format: PixelFormat) -> Option<PKPixelInfo> {
    let guid = guid(format);
    // SAFETY: the description is plain data; the library reads the identifier and fills the rest in from
    // its table, leaving a pointer to its own copy of the identifier.
    unsafe {
        let mut info: PKPixelInfo = std::mem::zeroed();
        info.pGUIDPixFmt = &guid;
        (PixelFormatLookup(&mut info, LOOKUP_FORWARD as u8) >= 0).then_some(info)
    }
}

/// Says what an error code of the library means.
#[allow(non_upper_case_globals, reason = "the constants have the names the library gives them")]
fn meaning(code: ERR) -> &'static str {
    match code {
        WMP_errOutOfMemory => "out of memory",
        WMP_errFileIO => "the stream cannot be read or written",
        WMP_errBufferOverflow => "a buffer is too small",
        WMP_errInvalidParameter | WMP_errInvalidArgument => "a parameter is not valid",
        WMP_errUnsupportedFormat => "the format is not supported",
        WMP_errIncorrectCodecVersion | WMP_errIncorrectCodecSubVersion => {
            "the version of the codestream is not supported"
        }
        WMP_errIndexNotFound => "the index table is missing",
        _ => "the operation failed",
    }
}

/// Makes the error of a call of the library that failed while reading.
pub(crate) fn read_error(code: ERR, stream: Option<io::Error>, doing: &str) -> Error {
    match stream {
        Some(error) => Error::from_read(error),
        None if code == WMP_errOutOfMemory => Error::OutOfMemory(format!("jxrlib: {doing}")),
        None => Error::bad_image(format!("jxrlib: {doing}: {} ({code})", meaning(code))),
    }
}

/// Makes the error of a call of the library that failed while writing.
pub(crate) fn write_error(code: ERR, stream: Option<io::Error>, doing: &str) -> Error {
    match stream {
        Some(error) => Error::StreamWrite(error),
        None if code == WMP_errOutOfMemory => Error::OutOfMemory(format!("jxrlib: {doing}")),
        None => Error::library("jxrlib", format!("{doing}: {} ({code})", meaning(code))),
    }
}

/// The tags of the first directory of an EXIF block that the library keeps as text of its own, each with
/// the place it has there: what describes the picture, who made it and with what.
pub(crate) const DESCRIPTIONS: [u16; 10] = [269, 270, 271, 272, 285, 305, 306, 315, 316, 33432];

/// Returns the place the library keeps the text of a tag at.
pub(crate) fn description(texts: &mut DESCRIPTIVEMETADATA, tag: u16) -> Option<&mut DPKPROPVARIANT> {
    Some(match tag {
        269 => &mut texts.pvarDocumentName,
        270 => &mut texts.pvarImageDescription,
        271 => &mut texts.pvarCameraMake,
        272 => &mut texts.pvarCameraModel,
        285 => &mut texts.pvarPageName,
        305 => &mut texts.pvarSoftware,
        306 => &mut texts.pvarDateTime,
        315 => &mut texts.pvarArtist,
        316 => &mut texts.pvarHostComputer,
        33432 => &mut texts.pvarCopyright,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use wic_codecs_core::formats::{self, FormatId};

    use super::*;

    #[test]
    fn the_library_knows_every_format_of_the_codec() {
        let codec = formats::all().iter().find(|format| format.id == FormatId::JpegXr);
        let formats = codec.map(|codec| codec.encoder_formats).unwrap_or_default();
        assert!(formats.len() > 30);
        for &pixel in formats {
            let info = describe(pixel).unwrap_or_else(|| panic!("{pixel:?} is unknown to jxrlib"));
            assert_eq!(info.cbitUnit, pixel.bits_per_pixel(), "{pixel:?}");
            assert_eq!(info.grBit & PK_pixfmtHasAlpha != 0, pixel.has_alpha(), "{pixel:?}");
            // SAFETY: the library left a pointer to the identifier in its table.
            assert_eq!(format(unsafe { &*info.pGUIDPixFmt }), Some(pixel));
        }
    }
}
