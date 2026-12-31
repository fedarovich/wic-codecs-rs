//! Small helpers of the COM objects.

use wic_codecs_core::{Guid, PixelFormat, Rect};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory, WICRect};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows_core::GUID;

use crate::error::{ComResult, Failure, INSUFFICIENT_BUFFER};

/// Converts a GUID of the format table to the GUID type of the `windows` crate.
pub(crate) const fn to_guid(guid: Guid) -> GUID {
    GUID::from_u128(guid.0)
}

/// Converts a GUID of the `windows` crate to the GUID type of the format table.
pub(crate) const fn from_guid(guid: &GUID) -> Guid {
    Guid(guid.to_u128())
}

/// Creates the imaging factory of Windows.
pub(crate) fn imaging_factory() -> ComResult<IWICImagingFactory> {
    // SAFETY: a plain COM activation; the host has initialized COM on the thread it calls the codec from.
    Ok(unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }?)
}

/// Reads the rectangle of a `CopyPixels` call: null means the whole image.
///
/// # Safety
///
/// A pointer that is not null must point to a `WICRect`.
pub(crate) unsafe fn read_rect(rect: *const WICRect, width: u32, height: u32) -> ComResult<Rect> {
    // SAFETY: the caller guarantees that a non-null pointer is valid.
    let Some(rect) = (unsafe { rect.as_ref() }) else {
        return Ok(Rect::full(width, height));
    };
    let convert = |value: i32| u32::try_from(value).map_err(|_| Failure::Com(E_INVALIDARG));
    let rect = Rect {
        x: convert(rect.X)?,
        y: convert(rect.Y)?,
        width: convert(rect.Width)?,
        height: convert(rect.Height)?,
    };
    if rect.fits(width, height) { Ok(rect) } else { Err(E_INVALIDARG.into()) }
}

/// Checks the buffer of a pixel copy and returns the number of bytes the rows take in it: full strides for
/// all rows but the last, which may end with its last pixel.
pub(crate) fn rows_size(
    format: PixelFormat,
    width: u32,
    rows: u32,
    stride: u32,
    buffer_size: u32,
) -> ComResult<usize> {
    let row = format.row_bytes(width);
    let stride = stride as usize;
    if stride < row || rows == 0 {
        return Err(E_INVALIDARG.into());
    }
    let needed = stride
        .checked_mul(rows as usize - 1)
        .and_then(|size| size.checked_add(row))
        .ok_or(Failure::Com(E_INVALIDARG))?;
    if needed > buffer_size as usize { Err(INSUFFICIENT_BUFFER.into()) } else { Ok(needed) }
}

/// Copies a rectangle out of rows of pixels that are `source_stride` bytes apart.
pub(crate) fn copy_rect(
    format: PixelFormat,
    source: &[u8],
    source_stride: usize,
    rect: Rect,
    out: &mut [u8],
    stride: usize,
) {
    let bits = format.bits_per_pixel() as usize;
    let row_bytes = format.row_bytes(rect.width);
    for row in 0..rect.height as usize {
        let line = &source[(rect.y as usize + row) * source_stride..];
        let target = &mut out[row * stride..row * stride + row_bytes];
        if bits % 8 == 0 {
            let start = rect.x as usize * (bits / 8);
            target.copy_from_slice(&line[start..start + row_bytes]);
        } else {
            // Pixels smaller than a byte: the most significant bits come first
            target.fill(0);
            let first = rect.x as usize * bits;
            for bit in 0..rect.width as usize * bits {
                let from = first + bit;
                if line[from / 8] & (0x80 >> (from % 8)) != 0 {
                    target[bit / 8] |= 0x80 >> (bit % 8);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guids_convert_both_ways() {
        let guid = Guid(0x57520107_C462_495D_95EB_C7EB4D4158AB);
        assert_eq!(from_guid(&to_guid(guid)), guid);
        assert_eq!(format!("{:?}", to_guid(guid)), "57520107-C462-495D-95EB-C7EB4D4158AB");
    }

    #[test]
    fn every_pixel_format_has_the_guid_windows_gives_it() {
        use windows::Win32::Graphics::Imaging::*;
        let expected = [
            (PixelFormat::BlackWhite, GUID_WICPixelFormatBlackWhite),
            (PixelFormat::Gray8, GUID_WICPixelFormat8bppGray),
            (PixelFormat::Gray16, GUID_WICPixelFormat16bppGray),
            (PixelFormat::Gray16Half, GUID_WICPixelFormat16bppGrayHalf),
            (PixelFormat::Gray32Float, GUID_WICPixelFormat32bppGrayFloat),
            (PixelFormat::Gray16Fixed, GUID_WICPixelFormat16bppGrayFixedPoint),
            (PixelFormat::Gray32Fixed, GUID_WICPixelFormat32bppGrayFixedPoint),
            (PixelFormat::Bgr555, GUID_WICPixelFormat16bppBGR555),
            (PixelFormat::Bgr565, GUID_WICPixelFormat16bppBGR565),
            (PixelFormat::Bgr101010, GUID_WICPixelFormat32bppBGR101010),
            (PixelFormat::Rgba1010102, GUID_WICPixelFormat32bppRGBA1010102),
            (PixelFormat::Bgr24, GUID_WICPixelFormat24bppBGR),
            (PixelFormat::Rgb24, GUID_WICPixelFormat24bppRGB),
            (PixelFormat::Bgr32, GUID_WICPixelFormat32bppBGR),
            (PixelFormat::Bgra32, GUID_WICPixelFormat32bppBGRA),
            (PixelFormat::Pbgra32, GUID_WICPixelFormat32bppPBGRA),
            (PixelFormat::Rgba32, GUID_WICPixelFormat32bppRGBA),
            (PixelFormat::Prgba32, GUID_WICPixelFormat32bppPRGBA),
            (PixelFormat::Rgb48, GUID_WICPixelFormat48bppRGB),
            (PixelFormat::Bgr48, GUID_WICPixelFormat48bppBGR),
            (PixelFormat::Rgba64, GUID_WICPixelFormat64bppRGBA),
            (PixelFormat::Prgba64, GUID_WICPixelFormat64bppPRGBA),
            (PixelFormat::Bgra64, GUID_WICPixelFormat64bppBGRA),
            (PixelFormat::Pbgra64, GUID_WICPixelFormat64bppPBGRA),
            (PixelFormat::Rgb48Half, GUID_WICPixelFormat48bppRGBHalf),
            (PixelFormat::Rgb64Half, GUID_WICPixelFormat64bppRGBHalf),
            (PixelFormat::Rgba64Half, GUID_WICPixelFormat64bppRGBAHalf),
            (PixelFormat::Prgba64Half, GUID_WICPixelFormat64bppPRGBAHalf),
            (PixelFormat::Rgb96Float, GUID_WICPixelFormat96bppRGBFloat),
            (PixelFormat::Rgb128Float, GUID_WICPixelFormat128bppRGBFloat),
            (PixelFormat::Rgba128Float, GUID_WICPixelFormat128bppRGBAFloat),
            (PixelFormat::Prgba128Float, GUID_WICPixelFormat128bppPRGBAFloat),
            (PixelFormat::Rgb48Fixed, GUID_WICPixelFormat48bppRGBFixedPoint),
            (PixelFormat::Rgb64Fixed, GUID_WICPixelFormat64bppRGBFixedPoint),
            (PixelFormat::Rgba64Fixed, GUID_WICPixelFormat64bppRGBAFixedPoint),
            (PixelFormat::Rgb96Fixed, GUID_WICPixelFormat96bppRGBFixedPoint),
            (PixelFormat::Rgb128Fixed, GUID_WICPixelFormat128bppRGBFixedPoint),
            (PixelFormat::Rgba128Fixed, GUID_WICPixelFormat128bppRGBAFixedPoint),
            (PixelFormat::Rgbe32, GUID_WICPixelFormat32bppRGBE),
            (PixelFormat::Cmyk32, GUID_WICPixelFormat32bppCMYK),
            (PixelFormat::Cmyk64, GUID_WICPixelFormat64bppCMYK),
            (PixelFormat::CmykAlpha40, GUID_WICPixelFormat40bppCMYKAlpha),
            (PixelFormat::CmykAlpha80, GUID_WICPixelFormat80bppCMYKAlpha),
        ];
        for (format, guid) in expected {
            assert_eq!(to_guid(format.guid()), guid, "{format:?}");
        }
    }

    #[test]
    fn the_container_formats_of_windows_are_reused() {
        use wic_codecs_core::formats::{self, FormatId};
        use windows::Win32::Graphics::Imaging::*;
        let expected = [
            (FormatId::Jpeg, GUID_ContainerFormatJpeg),
            (FormatId::WebP, GUID_ContainerFormatWebp),
            (FormatId::JpegXr, GUID_ContainerFormatWmp),
            (FormatId::Heic, GUID_ContainerFormatHeif),
        ];
        for (id, guid) in expected {
            assert_eq!(to_guid(formats::get(id).container_format()), guid, "{id:?}");
        }
        assert_eq!(to_guid(formats::CATID_WIC_BITMAP_DECODERS), CATID_WICBitmapDecoders);
        assert_eq!(to_guid(formats::CATID_WIC_BITMAP_ENCODERS), CATID_WICBitmapEncoders);
    }

    #[test]
    fn rectangles_are_copied_at_any_bit_depth() {
        let source = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let mut out = [0u8; 4];
        copy_rect(PixelFormat::Gray8, &source, 4, Rect { x: 1, y: 1, width: 2, height: 2 }, &mut out, 2);
        assert_eq!(out, [6, 7, 10, 11]);
        let bits = [0b1010_1010u8, 0b0000_1111];
        let mut out = [0u8; 2];
        copy_rect(PixelFormat::BlackWhite, &bits, 1, Rect { x: 3, y: 0, width: 4, height: 2 }, &mut out, 1);
        assert_eq!(out, [0b0101_0000, 0b0111_0000]);
    }

    #[test]
    fn buffers_are_checked() {
        assert_eq!(rows_size(PixelFormat::Bgr24, 10, 3, 32, 94).ok(), Some(94));
        assert!(rows_size(PixelFormat::Bgr24, 10, 3, 32, 93).is_err());
        assert!(rows_size(PixelFormat::Bgr24, 10, 3, 29, 1000).is_err());
    }
}
