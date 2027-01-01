//! Metadata through WIC: query readers and writers, color contexts and the timing of animations.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use wic_codecs_core::OptionValue as V;
use wic_codecs_core::PixelFormat as P;
use wic_codecs_core::formats::{self, FormatId};
use wic_codecs_tests::{
    Encoding, Item, Picture, factory, open, profile, query, query_paths, set_profile, set_query, stream,
    write_frame,
};
use windows::Win32::Foundation::{S_FALSE, S_OK};
use windows::Win32::Graphics::Imaging::{
    GUID_MetadataFormatWebpANIM, GUID_VendorMicrosoft, IWICMetadataBlockReader, IWICMetadataBlockWriter,
    IWICMetadataReader, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows_core::Interface;

/// Every format of this build.
fn all() -> impl Iterator<Item = FormatId> {
    formats::available(cfg!(feature = "heic")).map(|format| format.id)
}

/// The options that keep a test quick.
fn quick(id: FormatId) -> Vec<(&'static str, V)> {
    match id {
        FormatId::Avif => vec![("Speed", V::I32(10))],
        FormatId::JpegXl => vec![("Effort", V::I32(1))],
        _ => Vec::new(),
    }
}

/// Where the directory of EXIF is in the files of a format.
fn ifd(id: FormatId) -> &'static str {
    if id == FormatId::Jpeg { "/app1/ifd" } else { "/ifd" }
}

/// The values the tests write, below the directory and in the XMP packet.
fn values(id: FormatId) -> Vec<(String, Item)> {
    vec![
        (format!("{}/{{ushort=271}}", ifd(id)), Item::Ascii("A maker of cameras".into())),
        (format!("{}/{{ushort=305}}", ifd(id)), Item::Ascii("wic-codecs-rs".into())),
        (format!("{}/exif/{{ushort=34855}}", ifd(id)), Item::U16(400)),
        ("/xmp/xmp:CreatorTool".into(), Item::Text("A tool that makes pictures".into())),
    ]
}

#[test]
fn what_the_query_writer_takes_the_query_reader_gives() {
    for id in all() {
        let picture = Picture::test(P::Bgr24, 64, 48);
        let encoding = Encoding::new(id).unwrap();
        let frame = encoding.frame(&quick(id)).unwrap();
        // SAFETY: a plain call.
        let writer = unsafe { frame.GetMetadataQueryWriter() }.unwrap();
        for (path, item) in values(id) {
            set_query(&writer, &path, &item).unwrap_or_else(|error| panic!("{id:?}: {path}: {error}"));
        }
        write_frame(&frame, &picture).unwrap();
        let file = encoding.finish().unwrap();

        let decoder = open(id, &file).unwrap();
        // SAFETY: plain calls.
        let reader = unsafe { decoder.GetFrame(0).unwrap().GetMetadataQueryReader() }.unwrap();
        for (path, item) in values(id) {
            assert_eq!(query(&reader, &path), Some(item), "{id:?}: {path}");
        }
        let mut paths = query_paths(&reader);
        paths.sort();
        assert_eq!(
            paths,
            [ifd(id).split('/').nth(1).map(|name| format!("/{name}")).unwrap(), "/xmp".to_owned()]
        );
        assert_eq!(query(&reader, "/xmp"), Some(Item::Block));
        assert_eq!(query(&reader, "/ifd/{ushort=1}"), None);
        assert_eq!(query(&reader, "/nothing"), None);
        // The decoder has nothing to say of a still image as a whole
        // SAFETY: a plain call.
        assert!(unsafe { decoder.GetMetadataQueryReader() }.is_err(), "{id:?}");

        // A codec of Windows for the format finds the same
        // SAFETY: plain calls with valid arguments.
        let theirs = unsafe {
            factory()
                .CreateDecoderFromStream(
                    &stream(&file),
                    &GUID_VendorMicrosoft,
                    WICDecodeMetadataCacheOnDemand,
                )
                .and_then(|decoder| decoder.GetFrame(0))
                .and_then(|frame| frame.GetMetadataQueryReader())
        };
        if let Ok(theirs) = theirs
            && matches!(id, FormatId::Jpeg | FormatId::JpegXr)
        {
            for (path, item) in values(id) {
                let path = if id == FormatId::JpegXr { path.replace("/xmp/", "/ifd/xmp/") } else { path };
                assert_eq!(query(&theirs, &path), Some(item), "{id:?} read by Windows: {path}");
            }
        }
    }
}

#[test]
fn the_metadata_of_a_decoded_frame_is_handed_to_an_encoder() {
    // A file of the JPEG codec of Windows, with what an application would put there
    let picture = Picture::test(P::Bgr24, 64, 48);
    // SAFETY: plain calls with valid arguments.
    let source = unsafe {
        let encoder = factory().CreateEncoder(
            &windows::Win32::Graphics::Imaging::GUID_ContainerFormatJpeg,
            &GUID_VendorMicrosoft,
        );
        let encoder = encoder.unwrap();
        let target = stream(&[]);
        encoder.Initialize(&target, windows::Win32::Graphics::Imaging::WICBitmapEncoderNoCache).unwrap();
        let (mut frame, mut bag) = (None, None);
        encoder.CreateNewFrame(&mut frame, &mut bag).unwrap();
        let frame = frame.unwrap();
        frame.Initialize(bag.as_ref()).unwrap();
        let writer = frame.GetMetadataQueryWriter().unwrap();
        for (path, item) in values(FormatId::Jpeg) {
            set_query(&writer, &path, &item).unwrap();
        }
        write_frame(&frame, &picture).unwrap();
        encoder.Commit().unwrap();
        wic_codecs_tests::stream_bytes(&target)
    };
    // SAFETY: plain calls with valid arguments.
    let blocks: IWICMetadataBlockReader = unsafe {
        factory()
            .CreateDecoderFromStream(&stream(&source), &GUID_VendorMicrosoft, WICDecodeMetadataCacheOnDemand)
            .unwrap()
            .GetFrame(0)
            .unwrap()
            .cast()
            .unwrap()
    };
    for id in all() {
        let encoding = Encoding::new(id).unwrap();
        let frame = encoding.frame(&quick(id)).unwrap();
        let writer: IWICMetadataBlockWriter = frame.cast().unwrap();
        // SAFETY: a plain call with a valid block reader.
        unsafe { writer.InitializeFromBlockReader(&blocks) }.unwrap();
        write_frame(&frame, &picture).unwrap();
        let file = encoding.finish().unwrap();
        // SAFETY: plain calls.
        let reader =
            unsafe { open(id, &file).unwrap().GetFrame(0).unwrap().GetMetadataQueryReader() }.unwrap();
        for ((_, item), (path, _)) in values(FormatId::Jpeg).into_iter().zip(values(id)) {
            assert_eq!(query(&reader, &path), Some(item), "{id:?}: {path}");
        }
        // And from one of these codecs to another
        // SAFETY: plain calls.
        let ours: IWICMetadataBlockReader =
            unsafe { open(id, &file).unwrap().GetFrame(0) }.unwrap().cast().unwrap();
        let target = if id == FormatId::WebP { FormatId::Jpeg } else { FormatId::WebP };
        let encoding = Encoding::new(target).unwrap();
        let frame = encoding.frame(&[]).unwrap();
        // SAFETY: a plain call with a valid block reader.
        unsafe { frame.cast::<IWICMetadataBlockWriter>().unwrap().InitializeFromBlockReader(&ours) }.unwrap();
        write_frame(&frame, &picture).unwrap();
        let file = encoding.finish().unwrap();
        // SAFETY: plain calls.
        let reader =
            unsafe { open(target, &file).unwrap().GetFrame(0).unwrap().GetMetadataQueryReader() }.unwrap();
        for (path, item) in values(target) {
            assert_eq!(query(&reader, &path), Some(item), "{id:?} to {target:?}: {path}");
        }
    }
}

#[test]
fn color_profiles_travel_as_color_contexts() {
    let Ok(icc) = std::fs::read(r"C:\Windows\System32\spool\drivers\color\sRGB Color Space Profile.icm")
    else {
        eprintln!("this Windows has no sRGB profile file: not tested");
        return;
    };
    for id in all() {
        let picture = Picture::test(P::Bgr24, 64, 48);
        let encoding = Encoding::new(id).unwrap();
        let frame = encoding.frame(&quick(id)).unwrap();
        set_profile(&frame, &icc).unwrap();
        write_frame(&frame, &picture).unwrap();
        let file = encoding.finish().unwrap();
        // SAFETY: a plain call.
        let frame = unsafe { open(id, &file).unwrap().GetFrame(0) }.unwrap();
        let found = profile(&frame).unwrap_or_else(|| panic!("{id:?} has no profile"));
        // JPEG XL knows the color space the profile describes, and describes it with a profile of its own
        let own = id == FormatId::JpegXl;
        assert!(if own { found.get(36..40) == Some(b"acsp") } else { found == icc }, "{id:?}");
        // A file without a profile has none
        let encoding = Encoding::new(id).unwrap();
        encoding.write(&picture, &quick(id)).unwrap();
        let file = encoding.finish().unwrap();
        // SAFETY: a plain call.
        let frame = unsafe { open(id, &file).unwrap().GetFrame(0) }.unwrap();
        assert_eq!(profile(&frame).is_some(), own, "{id:?}");
        // SAFETY: a plain call.
        let reader = unsafe { frame.GetMetadataQueryReader() }.unwrap();
        assert!(query_paths(&reader).is_empty(), "{id:?}");
    }
}

#[test]
fn animations_tell_their_timing() {
    for format in formats::available(cfg!(feature = "heic")).filter(|format| format.animation) {
        let id = format.id;
        let encoding = Encoding::new(id).unwrap();
        for index in 0..3u32 {
            let mut picture = Picture::test(P::Bgra32, 64, 48);
            picture.pixels.rotate_left(256 * 7 * index as usize);
            let mut options = quick(id);
            options.push(("FrameDuration", V::U32(70 * (index + 1))));
            if index == 0 {
                options.push(("LoopCount", V::U32(5)));
            }
            encoding.write(&picture, &options).unwrap();
        }
        let file = encoding.finish().unwrap();
        let decoder = open(id, &file).unwrap();
        // SAFETY: plain calls.
        unsafe {
            let reader = decoder.GetMetadataQueryReader().unwrap();
            assert_eq!(query(&reader, "/ANIM/LoopCount"), Some(Item::U16(5)), "{id:?}");
            assert_eq!(query_paths(&reader), ["/ANIM"], "{id:?}");
            assert_eq!(query(&reader, "/ANIM/FrameDuration"), None);
            // The blocks themselves, as an application that copies metadata walks them
            let blocks: IWICMetadataBlockReader = decoder.cast().unwrap();
            assert_eq!(blocks.GetCount().unwrap(), 1);
            assert!(blocks.GetReaderByIndex(1).is_err());
            let block = blocks.GetReaderByIndex(0).unwrap();
            assert_eq!(block.GetMetadataFormat().unwrap(), GUID_MetadataFormatWebpANIM);
            assert_eq!(block.GetCount().unwrap(), 1);
            assert_eq!(
                block.GetMetadataHandlerInfo().unwrap().GetMetadataFormat().unwrap(),
                GUID_MetadataFormatWebpANIM
            );
            let all = blocks.GetEnumerator().unwrap();
            let mut found = [None, None];
            let mut fetched = 0;
            assert_eq!(all.Next(&mut found, Some(&mut fetched)), S_FALSE);
            assert_eq!(fetched, 1);
            assert!(found[0].take().unwrap().cast::<IWICMetadataReader>().is_ok());
            assert_eq!(all.Next(&mut found, Some(&mut fetched)), S_FALSE);
            assert_eq!(fetched, 0);
            all.Reset().unwrap();
            assert_eq!(all.Clone().unwrap().Next(&mut found[..1], Some(&mut fetched)), S_OK);
            let items = block.GetEnumerator().unwrap();
            let (mut schema, mut name, mut value) =
                (PROPVARIANT::default(), PROPVARIANT::default(), PROPVARIANT::default());
            assert!(items.Next(1, &mut schema, &mut name, &mut value, &mut fetched).is_ok());
            assert_eq!(
                (fetched, name.Anonymous.Anonymous.vt, value.Anonymous.Anonymous.Anonymous.uiVal),
                (1, VT_LPWSTR, 5)
            );
            assert_eq!(name.Anonymous.Anonymous.Anonymous.pwszVal.to_string().unwrap(), "LoopCount");
            let _ = PropVariantClear(&mut name);
            assert!(items.Next(1, &mut schema, &mut name, &mut value, &mut fetched).is_ok());
            assert_eq!(fetched, 0);
            for index in [2u32, 0, 1] {
                let reader = decoder.GetFrame(index).unwrap().GetMetadataQueryReader().unwrap();
                let duration = Item::U32(70 * (index + 1));
                assert_eq!(query(&reader, "/ANMF/FrameDuration"), Some(duration), "{id:?} frame {index}");
                assert_eq!(query(&reader, "/anmf/frameduration"), query(&reader, "/ANMF/FrameDuration"));
                assert_eq!(query_paths(&reader), ["/ANMF"], "{id:?}");
                assert_eq!(query(&reader, "/ANMF"), Some(Item::Block));
            }
        }
    }
}

#[test]
fn metadata_comes_before_the_pixels() {
    let picture = Picture::test(P::Bgr24, 64, 48);
    let encoding = Encoding::new(FormatId::WebP).unwrap();
    let frame = encoding.frame(&[]).unwrap();
    // SAFETY: plain calls; the pixel buffer holds the rows passed.
    unsafe {
        let blocks: IWICMetadataBlockWriter = frame.cast().unwrap();
        assert_eq!(blocks.GetCount().unwrap(), 0);
        let writer = frame.GetMetadataQueryWriter().unwrap();
        set_query(&writer, "/xmp/xmp:CreatorTool", &Item::Text("first".into())).unwrap();
        assert_eq!(blocks.GetCount().unwrap(), 1);
        assert!(blocks.GetWriterByIndex(1).is_err());
        blocks.RemoveWriterByIndex(0).unwrap();
        assert!(blocks.RemoveWriterByIndex(0).is_err());
        set_query(&writer, "/xmp/xmp:CreatorTool", &Item::Text("second".into())).unwrap();
        frame.SetSize(picture.width, picture.height).unwrap();
        let mut format = wic_codecs_tests::guid(picture.format.guid());
        frame.SetPixelFormat(&mut format).unwrap();
        frame.WritePixels(10, picture.stride() as u32, &picture.pixels[..picture.stride() * 10]).unwrap();
        // The file has its metadata ahead of the pixels: now it is too late
        assert!(frame.GetMetadataQueryWriter().is_err());
        assert!(blocks.RemoveWriterByIndex(0).is_err());
        assert!(frame.SetColorContexts(&[]).is_err());
        frame.WritePixels(38, picture.stride() as u32, &picture.pixels[picture.stride() * 10..]).unwrap();
        frame.Commit().unwrap();
    }
    let file = encoding.finish().unwrap();
    // SAFETY: plain calls.
    let reader =
        unsafe { open(FormatId::WebP, &file).unwrap().GetFrame(0).unwrap().GetMetadataQueryReader() };
    assert_eq!(query(&reader.unwrap(), "/xmp/xmp:CreatorTool"), Some(Item::Text("second".into())));
}
