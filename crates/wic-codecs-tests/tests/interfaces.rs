//! What every codec does the same way, whatever its format: the interfaces of WIC as an application uses them.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use wic_codecs_core::formats::Format;
use wic_codecs_core::{OptionType, OptionValue as V, PixelFormat as P};
use wic_codecs_tests::{
    Encoding, Picture, available, bitmap, convert, decode, encode, factory, guid, new_decoder, new_encoder,
    open, quick, read_rect, read_source, rect, stream, write_options,
};
use windows::Win32::Foundation::{VARIANT_BOOL, VARIANT_TRUE};
use windows::Win32::Foundation::{
    WINCODEC_ERR_FRAMEMISSING as FRAME_MISSING, WINCODEC_ERR_PROPERTYNOTSUPPORTED as PROPERTY_NOT_SUPPORTED,
    WINCODEC_ERR_PROPERTYUNEXPECTEDTYPE as PROPERTY_UNEXPECTED_TYPE, WINCODEC_ERR_WRONGSTATE as WRONG_STATE,
};
use windows::Win32::Graphics::Imaging::{
    GUID_WICPixelFormat8bppIndexed, IWICBitmapFrameEncode, IWICBitmapSource, IWICBitmapSourceTransform,
    WICBitmapEncoderNoCache, WICBitmapInterpolationModeFant, WICBitmapTransformRotate0,
    WICBitmapTransformRotate90, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::{IPropertyBag2, PROPBAG2};
use windows::Win32::System::Variant::{
    VARIANT, VT_BOOL, VT_BSTR, VT_I4, VT_R4, VT_UI1, VT_UI4, VariantClear,
};
use windows_core::{HRESULT, Interface, PWSTR};

/// A new frame of an encoder and its options, neither initialized.
fn new_frame(encoding: &Encoding) -> (IWICBitmapFrameEncode, IPropertyBag2) {
    let (mut frame, mut bag) = (None, None);
    // SAFETY: a plain call with valid out-pointers.
    unsafe { encoding.encoder.CreateNewFrame(&mut frame, &mut bag) }.unwrap();
    (frame.unwrap(), bag.unwrap())
}

/// The pixels of a picture made smaller by Windows.
fn scaled(picture: &Picture, width: u32, height: u32) -> Picture {
    // SAFETY: plain calls on objects of Windows.
    unsafe {
        let scaler = factory().CreateBitmapScaler().unwrap();
        scaler.Initialize(&bitmap(picture), width, height, WICBitmapInterpolationModeFant).unwrap();
        read_source(&scaler.cast().unwrap()).unwrap()
    }
}

#[test]
fn every_pixel_format_an_encoder_takes_comes_back() {
    for format in available() {
        for &pixels in format.encoder_formats {
            let name = format!("{} {pixels:?}", format.key);
            let picture = Picture::test(pixels, 67, 41);
            let file =
                encode(format.id, &picture, &quick(format.id)).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(format.matches(&file), "{name}: the file is not known by its first bytes");
            let decoder = open(format.id, &file).unwrap_or_else(|e| panic!("{name}: {e}"));
            // SAFETY: plain calls.
            let frame: IWICBitmapSource = unsafe {
                assert_eq!(decoder.GetFrameCount().unwrap(), 1, "{name}");
                assert_eq!(decoder.GetContainerFormat().unwrap(), guid(format.container_format()), "{name}");
                decoder.GetFrame(0).unwrap().cast().unwrap()
            };
            let decoded = read_source(&frame).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!((decoded.width, decoded.height), (67, 41), "{name}");
            assert!(
                format.decoder_formats.contains(&decoded.format),
                "{name} came back as {:?}",
                decoded.format
            );
            // The file may keep the pixels in another layout, or less of them: Windows says what the picture
            // is in the layout it came back in
            let same = if decoded.format == pixels {
                Some(picture.clone())
            } else {
                convert(&bitmap(&picture).cast().unwrap(), decoded.format)
            };
            let Some(same) = same else {
                eprintln!("{name}: Windows does not convert to {:?}, not compared", decoded.format);
                continue;
            };
            let distance = same.psnr(&decoded);
            // A pixel of one bit that a lossy format gets wrong is as wrong as a pixel gets
            let least = if pixels.sample() == wic_codecs_core::Sample::Bit { 10.0 } else { 26.0 };
            assert!(distance > least, "{name}: {distance:.1} dB, decoded as {:?}", decoded.format);
        }
    }
}

#[test]
fn the_property_bag_lists_every_option() {
    for format in available() {
        let encoding = Encoding::new(format.id).unwrap();
        let (frame, bag) = new_frame(&encoding);
        let schema = format.options;
        // SAFETY: plain calls; the buffers have the sizes passed, and what the bag allocates is freed.
        unsafe {
            assert_eq!(bag.CountProperties().unwrap(), schema.len() as u32, "{}", format.key);
            let mut listed = vec![PROPBAG2::default(); schema.len() + 2];
            let mut count = 0;
            bag.GetPropertyInfo(0, &mut listed, &mut count).unwrap();
            assert_eq!(count as usize, schema.len(), "{}", format.key);
            for (property, option) in listed.iter().zip(schema) {
                let name = format!("{}.{}", format.key, option.name);
                assert_eq!(property.pstrName.to_string().unwrap(), option.name);
                let expected = match option.option_type() {
                    OptionType::Bool => VT_BOOL,
                    OptionType::U8 => VT_UI1,
                    OptionType::I32 => VT_I4,
                    OptionType::U32 => VT_UI4,
                    OptionType::F32 => VT_R4,
                    OptionType::Str => VT_BSTR,
                };
                assert_eq!(property.vt, expected, "{name}");
                // What is read before anything is written is the default, in the type of the option
                let mut value = VARIANT::default();
                let mut status = HRESULT(-1);
                bag.Read(1, property, None, &mut value, &mut status).unwrap();
                assert!(status.is_ok(), "{name}");
                let inner = &value.Anonymous.Anonymous;
                assert_eq!(inner.vt, expected, "{name}");
                match option.default.value() {
                    V::Bool(default) => {
                        assert_eq!(inner.Anonymous.boolVal != VARIANT_BOOL(0), default, "{name}");
                    }
                    V::U8(default) => assert_eq!(inner.Anonymous.bVal, default, "{name}"),
                    V::I32(default) => assert_eq!(inner.Anonymous.lVal, default, "{name}"),
                    V::U32(default) => assert_eq!(inner.Anonymous.ulVal, default, "{name}"),
                    V::F32(default) => assert_eq!(inner.Anonymous.fltVal, default, "{name}"),
                    V::Str(default) => {
                        assert_eq!(String::from_utf16_lossy(&inner.Anonymous.bstrVal), default, "{name}")
                    }
                }
                // The default can be written back, and a value of a kind the option is not is refused
                bag.Write(1, property, &value).unwrap();
                // (a number is taken for a text, and a text that says a number for a number)
                let wrong = if expected == VT_BSTR {
                    VARIANT::default()
                } else {
                    VARIANT::from(windows_core::BSTR::from("not a number"))
                };
                let refused = bag.Write(1, property, &wrong).unwrap_err();
                assert_eq!(refused.code(), PROPERTY_UNEXPECTED_TYPE, "{name}");
                VariantClear(&mut value).unwrap();
            }
            // A part of the list, and a part past its end
            let mut few = [PROPBAG2::default(); 2];
            bag.GetPropertyInfo(schema.len() as u32 - 1, &mut few, &mut count).unwrap();
            assert_eq!(count, 1);
            assert_eq!(few[0].pstrName.to_string().unwrap(), schema[schema.len() - 1].name);
            assert!(bag.GetPropertyInfo(schema.len() as u32 + 1, &mut few[..1], &mut count).is_err());
            for property in listed.iter().chain(&few) {
                CoTaskMemFree(Some(property.pstrName.0.cast()));
            }
            // Names are found whatever their case; a name that is none of the options is refused
            let mut name: Vec<u16> = schema[0].name.to_uppercase().encode_utf16().chain([0]).collect();
            let property = PROPBAG2 { pstrName: PWSTR(name.as_mut_ptr()), ..Default::default() };
            let mut value = VARIANT::default();
            bag.Read(1, &property, None, &mut value, std::ptr::null_mut()).unwrap();
            VariantClear(&mut value).unwrap();
            let unknown = write_options(&bag, &[("NoSuchOption", V::I32(1))]).unwrap_err();
            assert_eq!(unknown.code(), PROPERTY_NOT_SUPPORTED, "{}", format.key);
            // A bag with the defaults makes a frame; so does no bag at all
            frame.Initialize(&bag).unwrap();
            let (frame, _) = new_frame(&Encoding::new(format.id).unwrap());
            frame.Initialize(None).unwrap();
        }
    }
    assert_eq!(VARIANT_TRUE, VARIANT_BOOL(-1));
}

#[test]
fn write_source_writes_what_write_pixels_writes() {
    for format in available() {
        let key = format.key;
        let options = quick(format.id);
        let picture = Picture::test(P::Bgr24, 131, 77);
        let expected = decode(format.id, &encode(format.id, &picture, &options).unwrap()).unwrap();

        // The rows in bands of uneven heights
        let encoding = Encoding::new(format.id).unwrap();
        let frame = encoding.frame(&options).unwrap();
        // SAFETY: plain calls; each buffer holds the rows passed.
        unsafe {
            frame.SetSize(131, 77).unwrap();
            let mut chosen = guid(P::Bgr24.guid());
            frame.SetPixelFormat(&mut chosen).unwrap();
            assert_eq!(chosen, guid(P::Bgr24.guid()), "{key}");
            let stride = picture.stride();
            let mut row = 0;
            for rows in [1usize, 30, 17, 29] {
                let band = &picture.pixels[row * stride..(row + rows) * stride];
                frame.WritePixels(rows as u32, stride as u32, band).unwrap();
                row += rows;
            }
            frame.Commit().unwrap();
        }
        assert_eq!(decode(format.id, &encoding.finish().unwrap()).unwrap(), expected, "{key}: bands");

        // A source, which also says the size, the format and the resolution
        let source: IWICBitmapSource = bitmap(&picture).cast().unwrap();
        let encoding = Encoding::new(format.id).unwrap();
        let frame = encoding.frame(&options).unwrap();
        // SAFETY: plain calls.
        unsafe {
            frame.WriteSource(&source, std::ptr::null()).unwrap();
            frame.Commit().unwrap();
        }
        assert_eq!(decode(format.id, &encoding.finish().unwrap()).unwrap(), expected, "{key}: a source");

        // A part of a source
        let area = rect(17, 5, 40, 30);
        let mut part = Picture::test(P::Bgr24, 40, 30);
        part.pixels = read_rect(&source, &area).unwrap();
        let expected = decode(format.id, &encode(format.id, &part, &options).unwrap()).unwrap();
        let encoding = Encoding::new(format.id).unwrap();
        let frame = encoding.frame(&options).unwrap();
        // SAFETY: plain calls with a valid rectangle.
        unsafe {
            frame.WriteSource(&source, &area).unwrap();
            frame.Commit().unwrap();
        }
        assert_eq!(decode(format.id, &encoding.finish().unwrap()).unwrap(), expected, "{key}: a part");

        // A source in a format no encoder takes is converted to the closest the encoder has
        let indexed: IWICBitmapSource = {
            // SAFETY: plain calls on objects of Windows.
            unsafe {
                let converter = factory().CreateFormatConverter().unwrap();
                let palette = factory().CreatePalette().unwrap();
                palette
                    .InitializePredefined(
                        windows::Win32::Graphics::Imaging::WICBitmapPaletteTypeFixedHalftone256,
                        false,
                    )
                    .unwrap();
                converter
                    .Initialize(
                        &source,
                        &GUID_WICPixelFormat8bppIndexed,
                        windows::Win32::Graphics::Imaging::WICBitmapDitherTypeNone,
                        &palette,
                        0.0,
                        windows::Win32::Graphics::Imaging::WICBitmapPaletteTypeCustom,
                    )
                    .unwrap();
                converter.cast().unwrap()
            }
        };
        let encoding = Encoding::new(format.id).unwrap();
        let frame = encoding.frame(&options).unwrap();
        // SAFETY: plain calls.
        unsafe {
            frame.WriteSource(&indexed, std::ptr::null()).unwrap();
            frame.Commit().unwrap();
        }
        let decoder = open(format.id, &encoding.finish().unwrap()).unwrap();
        // SAFETY: a plain call.
        let frame: IWICBitmapSource = unsafe { decoder.GetFrame(0) }.unwrap().cast().unwrap();
        let colors = convert(&frame, P::Bgr24).unwrap();
        assert_eq!((colors.width, colors.height), (131, 77));
        // A palette of 256 colors is a coarse picture of the image, but the image
        assert!(colors.psnr(&picture) > 15.0, "{key}: {:.1} dB from a palette", colors.psnr(&picture));
    }
}

#[test]
fn thumbnails_and_smaller_sizes() {
    for format in available() {
        let key = format.key;
        let picture = Picture::test(P::Bgr24, 1000, 600);
        let file = encode(format.id, &picture, &quick(format.id)).unwrap();
        let decoder = open(format.id, &file).unwrap();
        // SAFETY: plain calls; the buffers have the sizes passed.
        unsafe {
            assert!(decoder.GetThumbnail().is_err());
            assert!(decoder.GetPreview().is_err());
            let frame = decoder.GetFrame(0).unwrap();
            let whole = convert(&frame.cast().unwrap(), P::Bgr24).unwrap();

            // The thumbnail is the frame, made to fit a square of 256 pixels
            let thumbnail = frame.GetThumbnail().unwrap();
            let thumbnail = convert(&thumbnail, P::Bgr24).unwrap();
            assert_eq!((thumbnail.width, thumbnail.height), (256, 154), "{key}");
            let distance = thumbnail.psnr(&scaled(&whole, 256, 154));
            assert!(distance > 30.0, "{key}: the thumbnail is {distance:.1} dB from the frame");

            // The sizes the decoder decodes to by itself
            let transform: IWICBitmapSourceTransform = frame.cast().unwrap();
            assert!(transform.DoesSupportTransform(WICBitmapTransformRotate0).unwrap().as_bool());
            assert!(!transform.DoesSupportTransform(WICBitmapTransformRotate90).unwrap().as_bool());
            let (mut width, mut height) = (1000, 600);
            transform.GetClosestSize(&mut width, &mut height).unwrap();
            assert_eq!((width, height), (1000, 600), "{key}");
            let (mut width, mut height) = (200, 120);
            transform.GetClosestSize(&mut width, &mut height).unwrap();
            assert!(
                (200..=1000).contains(&width) && (120..=600).contains(&height),
                "{key}: {width}x{height}"
            );
            let native = frame.GetPixelFormat().unwrap();
            let mut pixels = GUID_WICPixelFormat8bppIndexed;
            transform.GetClosestPixelFormat(&mut pixels).unwrap();
            assert_eq!(pixels, native, "{key}");
            let native = P::from_guid(wic_codecs_core::Guid(native.to_u128())).unwrap();
            let stride = native.row_bytes(width);
            let mut small = Picture {
                width,
                height,
                format: native,
                dpi: (96.0, 96.0),
                pixels: vec![0u8; stride * height as usize],
            };
            transform
                .CopyPixels(
                    std::ptr::null(),
                    width,
                    height,
                    std::ptr::null(),
                    WICBitmapTransformRotate0,
                    stride as u32,
                    &mut small.pixels,
                )
                .unwrap_or_else(|e| panic!("{key}: {width}x{height}: {e}"));
            let small = convert(&bitmap(&small).cast().unwrap(), P::Bgr24).unwrap();
            let distance = small.psnr(&scaled(&whole, width, height));
            assert!(distance > 28.0, "{key}: {width}x{height} is {distance:.1} dB from the frame");
            // A size the decoder does not decode to, and a turn it does not make
            if (width, height) != (333, 211) {
                let mut buffer = vec![0u8; native.row_bytes(333) * 211];
                let (none, stride) = (std::ptr::null(), native.row_bytes(333) as u32);
                let refused = transform.CopyPixels(
                    none,
                    333,
                    211,
                    none.cast(),
                    WICBitmapTransformRotate0,
                    stride,
                    &mut buffer,
                );
                let mut closest = (333, 211);
                transform.GetClosestSize(&mut closest.0, &mut closest.1).unwrap();
                assert_eq!(refused.is_err(), closest != (333, 211), "{key}");
            }
            let turned = transform.CopyPixels(
                std::ptr::null(),
                width,
                height,
                std::ptr::null(),
                WICBitmapTransformRotate90,
                stride as u32,
                &mut vec![0u8; stride * height as usize],
            );
            assert!(turned.is_err(), "{key}");
        }
        // A picture that is small already has no thumbnail
        let small = encode(format.id, &Picture::test(P::Bgr24, 200, 100), &quick(format.id)).unwrap();
        // SAFETY: plain calls.
        unsafe { assert!(open(format.id, &small).unwrap().GetFrame(0).unwrap().GetThumbnail().is_err()) };
    }
}

fn misuse_of_the_decoder(format: &Format, file: &[u8]) {
    let key = format.key;
    // SAFETY: plain calls; the buffers have the sizes passed.
    unsafe {
        let decoder = new_decoder(format.id).unwrap();
        assert!(decoder.GetFrameCount().is_err(), "{key}");
        assert!(decoder.GetFrame(0).is_err(), "{key}");
        assert!(decoder.GetMetadataQueryReader().is_err(), "{key}");
        assert!(decoder.Initialize(None, WICDecodeMetadataCacheOnDemand).is_err(), "{key}");
        decoder.Initialize(&stream(file), WICDecodeMetadataCacheOnDemand).unwrap();
        let again = decoder.Initialize(&stream(file), WICDecodeMetadataCacheOnDemand).unwrap_err();
        assert_eq!(again.code(), WRONG_STATE, "{key}");
        assert_eq!(decoder.GetFrame(1).unwrap_err().code(), FRAME_MISSING, "{key}");
        assert_eq!(decoder.GetFrame(u32::MAX).unwrap_err().code(), FRAME_MISSING, "{key}");
        assert!(decoder.CopyPalette(&factory().CreatePalette().unwrap()).is_err(), "{key}");
        let frame = decoder.GetFrame(0).unwrap();
        assert!(frame.CopyPalette(&factory().CreatePalette().unwrap()).is_err(), "{key}");
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height).unwrap();
        let native = P::from_guid(wic_codecs_core::Guid(frame.GetPixelFormat().unwrap().to_u128())).unwrap();
        let stride = native.row_bytes(width);
        let mut pixels = vec![0u8; stride * height as usize];
        // A buffer too small for the rows, rows too short for the pixels, and places outside the frame
        assert!(frame.CopyPixels(std::ptr::null(), stride as u32, &mut pixels[1..]).is_err(), "{key}");
        assert!(frame.CopyPixels(std::ptr::null(), stride as u32 - 1, &mut pixels).is_err(), "{key}");
        assert!(frame.CopyPixels(std::ptr::null(), stride as u32, &mut []).is_err(), "{key}");
        for area in [
            rect(0, 0, width as i32 + 1, 1),
            rect(0, height as i32, 1, 1),
            rect(-1, 0, 1, 1),
            rect(0, 0, 0, 1),
            rect(0, 0, 1, -1),
            rect(i32::MAX, i32::MAX, i32::MAX, i32::MAX),
        ] {
            assert!(frame.CopyPixels(&area, stride as u32, &mut pixels).is_err(), "{key}: {area:?}");
        }
        // After all of which the frame still decodes
        frame.CopyPixels(std::ptr::null(), stride as u32, &mut pixels).unwrap();
        // Rows wider than their pixels are left alone between the pixels
        let wide = stride + 5;
        let mut padded = vec![0xA5u8; wide * height as usize];
        frame.CopyPixels(std::ptr::null(), wide as u32, &mut padded).unwrap();
        for (row, line) in padded.chunks(wide).enumerate() {
            assert!(line[..stride] == pixels[row * stride..(row + 1) * stride], "{key}: row {row}");
            assert_eq!(line[stride..], [0xA5; 5], "{key}: row {row}");
        }
    }
}

fn misuse_of_the_encoder(format: &Format) {
    let key = format.key;
    let picture = Picture::test(format.encoder_formats[0], 40, 30);
    let options = quick(format.id);
    // SAFETY: plain calls; the buffers hold the rows passed.
    unsafe {
        // Nothing works before the encoder has a stream, and it takes one stream
        let encoder = new_encoder(format.id).unwrap();
        let (mut frame, mut bag) = (None, None);
        assert!(encoder.CreateNewFrame(&mut frame, &mut bag).is_err(), "{key}");
        assert!(encoder.Commit().is_err(), "{key}");
        assert!(encoder.Initialize(None, WICBitmapEncoderNoCache).is_err(), "{key}");
        encoder.Initialize(&stream(&[]), WICBitmapEncoderNoCache).unwrap();
        assert!(encoder.Initialize(&stream(&[]), WICBitmapEncoderNoCache).is_err(), "{key}");
        assert_eq!(encoder.GetContainerFormat().unwrap(), guid(format.container_format()), "{key}");
        assert!(encoder.SetPalette(&factory().CreatePalette().unwrap()).is_err(), "{key}");
        // A file without a frame is no file
        assert!(encoder.Commit().is_err(), "{key}");

        // A frame wants its options, then its size and format, then all of its rows, then its end
        let encoding = Encoding::new(format.id).unwrap();
        let (frame, bag) = new_frame(&encoding);
        let stride = picture.stride() as u32;
        assert!(frame.SetSize(40, 30).is_err(), "{key}");
        assert!(frame.WritePixels(30, stride, &picture.pixels).is_err(), "{key}");
        assert!(frame.Commit().is_err(), "{key}");
        write_options(&bag, &options).unwrap();
        frame.Initialize(&bag).unwrap();
        assert!(frame.Initialize(&bag).is_err(), "{key}");
        assert!(frame.WritePixels(30, stride, &picture.pixels).is_err(), "{key}: rows before the size");
        assert!(frame.SetSize(0, 30).is_err(), "{key}");
        assert!(frame.SetSize(40, 0).is_err(), "{key}");
        assert!(frame.SetResolution(0.0, 96.0).is_err(), "{key}");
        assert!(frame.SetResolution(f64::NAN, 96.0).is_err(), "{key}");
        frame.SetSize(40, 30).unwrap();
        assert!(frame.WritePixels(30, stride, &picture.pixels).is_err(), "{key}: rows before the format");
        let mut chosen = guid(picture.format.guid());
        frame.SetPixelFormat(&mut chosen).unwrap();
        assert!(frame.Commit().is_err(), "{key}: a frame without rows");
        assert!(frame.WritePixels(0, stride, &picture.pixels).is_err(), "{key}");
        assert!(
            frame
                .WritePixels(31, stride, &[picture.pixels.clone(), picture.pixels.clone()].concat())
                .is_err()
        );
        assert!(frame.WritePixels(30, stride - 1, &picture.pixels).is_err(), "{key}");
        assert!(frame.WritePixels(30, stride, &picture.pixels[1..]).is_err(), "{key}");
        frame.WritePixels(10, stride, &picture.pixels).unwrap();
        // Once the rows have begun, the frame is what it is
        assert_eq!(frame.SetSize(50, 30).unwrap_err().code(), WRONG_STATE, "{key}");
        assert_eq!(frame.SetPixelFormat(&mut chosen).unwrap_err().code(), WRONG_STATE, "{key}");
        assert!(frame.Commit().is_err(), "{key}: a frame short of rows");
        assert!(encoding.encoder.Commit().is_err(), "{key}: a file with an open frame");
        let rest = &picture.pixels[10 * stride as usize..];
        assert!(frame.WritePixels(21, stride, &picture.pixels).is_err(), "{key}: a row too many");
        frame.WritePixels(20, stride, rest).unwrap();
        assert!(frame.WritePixels(1, stride, rest).is_err(), "{key}: a row too many");
        frame.Commit().unwrap();
        assert!(frame.Commit().is_err(), "{key}");
        assert!(frame.WritePixels(1, stride, rest).is_err(), "{key}");
        // Formats of one picture take one frame
        if !format.animation && format.key != "Heic" {
            assert!(encoding.encoder.CreateNewFrame(&mut None, &mut None).is_err(), "{key}: a second frame");
        }
        encoding.encoder.Commit().unwrap();
        assert!(encoding.encoder.Commit().is_err(), "{key}");
        assert!(encoding.encoder.CreateNewFrame(&mut None, &mut None).is_err(), "{key}");
        // And the file is whole
        let file = wic_codecs_tests::stream_bytes(&encoding.stream);
        let decoded = decode(format.id, &file).unwrap();
        assert_eq!((decoded.width, decoded.height), (40, 30), "{key}");

        // An encoder that is let go in the middle of a frame lets go of everything
        let encoding = Encoding::new(format.id).unwrap();
        let frame = encoding.frame(&options).unwrap();
        frame.SetSize(40, 30).unwrap();
        frame.SetPixelFormat(&mut chosen).unwrap();
        frame.WritePixels(10, stride, &picture.pixels).unwrap();
        drop(encoding);
        // Whether the frame still takes rows is its own affair; that nothing breaks is the test's
        let _ = frame.WritePixels(20, stride, rest);
        drop(frame);
    }
}

#[test]
fn misuse_is_refused() {
    for format in available() {
        let picture = Picture::test(P::Bgr24, 64, 48);
        let file = encode(format.id, &picture, &quick(format.id)).unwrap();
        misuse_of_the_decoder(format, &file);
        misuse_of_the_encoder(format);
        // A frame outlives its decoder, and a decoder its stream
        let decoder = open(format.id, &file).unwrap();
        // SAFETY: a plain call.
        let frame = unsafe { decoder.GetFrame(0) }.unwrap();
        drop(decoder);
        let decoded = read_source(&frame.cast().unwrap()).unwrap();
        assert_eq!((decoded.width, decoded.height), (64, 48));
        // A file of another format is not this decoder's
        for other in available().filter(|other| other.id != format.id) {
            let foreign = encode(other.id, &picture, &quick(other.id)).unwrap();
            assert!(open(format.id, &foreign).is_err(), "{} opens a file of {}", format.key, other.key);
        }
    }
}

/// A pointer to an object of the codecs, which are free-threaded, for the threads of a test.
struct Shared<T>(T);
// SAFETY: the objects of the codecs take calls from any thread, which is what the test is about.
unsafe impl<T> Send for Shared<T> {}
// SAFETY: see above.
unsafe impl<T> Sync for Shared<T> {}

#[test]
fn the_codecs_work_on_many_threads_at_once() {
    let picture = Picture::test(P::Bgr24, 160, 120);
    let cases: Vec<(&Format, Vec<u8>, Picture)> = available()
        .map(|format| {
            let file = encode(format.id, &picture, &quick(format.id)).unwrap();
            let decoded = decode(format.id, &file).unwrap();
            (format, file, decoded)
        })
        .collect();
    // Each thread with decoders and encoders of its own
    std::thread::scope(|scope| {
        for thread in 0..8usize {
            let (cases, picture) = (&cases, &picture);
            scope.spawn(move || {
                wic_codecs_tests::init();
                for round in 0..3 {
                    for step in 0..cases.len() {
                        let (format, file, expected) = &cases[(step + thread) % cases.len()];
                        let decoded = decode(format.id, file).unwrap();
                        assert!(&decoded == expected, "{} on thread {thread}", format.key);
                        if (round + thread) % 3 == 0 {
                            let again = encode(format.id, picture, &quick(format.id)).unwrap();
                            let decoded = decode(format.id, &again).unwrap();
                            assert!(&decoded == expected, "{} encoded on thread {thread}", format.key);
                        }
                    }
                }
            });
        }
    });
    // All threads with one frame
    for (format, file, expected) in &cases {
        let decoder = open(format.id, file).unwrap();
        // SAFETY: a plain call.
        let frame = Shared(unsafe { decoder.GetFrame(0) }.unwrap().cast::<IWICBitmapSource>().unwrap());
        let stride = expected.stride();
        let pixel = expected.format.row_bytes(1);
        std::thread::scope(|scope| {
            for thread in 0..8i32 {
                let frame = &frame;
                scope.spawn(move || {
                    wic_codecs_tests::init();
                    for round in 0..6 {
                        let area = match (thread + round) % 3 {
                            0 => rect(0, 0, 160, 120),
                            1 => rect(0, 10 * ((thread + round) % 11), 160, 10),
                            _ => rect(7 * thread, 5 * round, 40, 30),
                        };
                        let pixels = read_rect(&frame.0, &area).unwrap();
                        let mut wanted = Vec::with_capacity(pixels.len());
                        for row in area.Y..area.Y + area.Height {
                            let start = row as usize * stride + area.X as usize * pixel;
                            wanted.extend_from_slice(
                                &expected.pixels[start..start + area.Width as usize * pixel],
                            );
                        }
                        assert!(pixels == wanted, "{}: {area:?} on thread {thread}", format.key);
                    }
                });
            }
        });
    }
}
