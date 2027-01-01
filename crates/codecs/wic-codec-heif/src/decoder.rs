//! The HEIF decoder.

use std::ffi::{CStr, c_void};
use std::io::{Read, Seek, SeekFrom};

use heif_sys::*;
use wic_codecs_core::{
    Access, AnimationInfo, ContainerInfo, DecodeRequest, Decoder, Error, FrameInfo, Metadata, PixelFormat,
    Result, Sample, Scaling, Settings, Source, tiff,
};

use crate::boxes::{self, Timing};
use crate::common::{Context, DecodingOptions, Handle, Image, Track, ok, read_error};
use crate::convert;
use crate::reader::{Input, READER};

/// A tiled image of at least this many pixels is decoded tile by tile, as its parts are asked for; a
/// smaller one as a whole, which the library does on all threads, and once.
const TILES_FROM: u64 = 64 << 20;

/// The most pictures of a file that are frames, and the most bytes of a block of metadata.
const MAX_FRAMES: usize = 1 << 16;
const MAX_METADATA: usize = 256 << 20;

/// The main brands of files whose pictures are still images, whatever else they hold.
const STILL_BRANDS: [&[u8; 4]; 10] =
    [b"heic", b"heix", b"heim", b"heis", b"mif1", b"mif2", b"mif3", b"miaf", b"jpeg", b"j2ki"];

/// How an image is split into tiles that are decoded on their own.
#[derive(Copy, Clone, Debug)]
struct Tiling {
    columns: u32,
    tile_width: u32,
    tile_height: u32,
}

/// A still image of a file.
struct Still {
    handle: Handle,
    width: u32,
    height: u32,
    alpha: bool,
    /// Whether its samples have more than eight bits.
    deep: bool,
    gray: bool,
    tiling: Option<Tiling>,
}

/// The pictures of a file.
enum Pictures {
    Stills(Vec<Still>),
    Sequence {
        track: Track,
        timing: Timing,
        /// The picture the track decodes next: it decodes them in their order only.
        next: u32,
        width: u32,
        height: u32,
        alpha: bool,
        /// Whether the samples have more than eight bits: known once a picture has been decoded.
        deep: Option<bool>,
    },
}

/// What the library is asked to make of a picture.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
struct Shape {
    gray: bool,
    alpha: bool,
    /// Samples of sixteen bits, of which the picture uses some; of eight bits otherwise.
    wide: bool,
    /// Blue before red, as the formats that are asked for most have them: the library makes red first, so
    /// this is had only of pixels that are converted here.
    blue_first: bool,
}

impl Shape {
    fn request(self) -> (heif_colorspace, heif_chroma) {
        match (self.gray, self.wide, self.alpha) {
            (true, ..) => (heif_colorspace_monochrome, heif_chroma_planar),
            (_, false, false) => (heif_colorspace_RGB, heif_chroma_interleaved_RGB),
            (_, false, true) => (heif_colorspace_RGB, heif_chroma_interleaved_RGBA),
            (_, true, false) => (heif_colorspace_RGB, heif_chroma_interleaved_RRGGBB_LE),
            (_, true, true) => (heif_colorspace_RGB, heif_chroma_interleaved_RRGGBBAA_LE),
        }
    }
}

/// Pixels the library decoded, kept for the requests that follow.
struct Cached {
    frame: u32,
    /// The tile, for a picture that is decoded by its tiles.
    tile: Option<(u32, u32)>,
    /// What was wanted, and what the library made: it does not make gray of every picture.
    shape: Shape,
    made: Shape,
    image: Image,
}

/// A decoder of the still images or of the image sequence of a HEIF file.
pub struct HeifDecoder {
    // The fields are dropped in this order: pixels and pictures before the file they are of, and the file
    // before the stream it reads
    cache: Vec<Cached>,
    pictures: Pictures,
    context: Context,
    input: Box<Input>,
    container: ContainerInfo,
    tiles_from: u64,
}

// SAFETY: the decoder owns the objects of the library, which are bound to no thread; it is used by one
// thread at a time.
unsafe impl Send for HeifDecoder {}

/// Has the library parse the file behind an input.
fn load(input: &mut Input) -> Result<Context> {
    let context = Context::new()?;
    let settings = Settings::get();
    input.rewind();
    // SAFETY: the context is valid; its limits are its own; the reader is static, and the input outlives
    // the context, which the decoder drops first.
    let error = unsafe {
        heif_context_set_max_decoding_threads(context.0, settings.threads.clamp(1, 64) as i32);
        let limits = heif_context_get_security_limits(context.0);
        if !limits.is_null() && settings.memory_limit != u64::MAX {
            (*limits).max_total_memory = settings.memory_limit;
            (*limits).max_memory_block_size = (*limits).max_memory_block_size.min(settings.memory_limit);
        }
        heif_context_read_from_reader(
            context.0,
            &READER,
            std::ptr::from_mut(input).cast::<c_void>(),
            std::ptr::null(),
        )
    };
    if !ok(&error) {
        return Err(read_error(&error, input.error.take()));
    }
    Ok(context)
}

/// Describes a still image of a file.
/// Returns whether the library of this build decodes pictures coded as an item type or a sample entry says.
/// What is not a coding of video is left to the library.
fn decodes(coding: u32) -> bool {
    let format = match &coding.to_be_bytes() {
        b"hvc1" | b"hev1" => heif_compression_HEVC,
        b"avc1" | b"avc3" => heif_compression_AVC,
        b"av01" => heif_compression_AV1,
        b"vvc1" | b"vvi1" => heif_compression_VVC,
        b"evc1" => heif_compression_EVC,
        _ => return true,
    };
    // SAFETY: a plain call.
    unsafe { heif_have_decoder_for_format(format) != 0 }
}

/// What a file with pictures of another codec is refused with: an AVIF file is a HEIF file too.
fn foreign() -> Error {
    Error::unsupported("the pictures of the HEIF file are coded in a way this codec does not decode")
}

fn still(handle: Handle) -> Result<Still> {
    // SAFETY: the handle is valid; the tiling is plain data the library fills in.
    unsafe {
        let (width, height) = (heif_image_handle_get_width(handle.0), heif_image_handle_get_height(handle.0));
        let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
            return Err(Error::bad_image("a picture of the HEIF file has no size"));
        };
        if width == 0 || height == 0 {
            return Err(Error::bad_image("a picture of the HEIF file has no size"));
        }
        let (mut colorspace, mut chroma) = (heif_colorspace_undefined, heif_chroma_undefined);
        let preferred =
            heif_image_handle_get_preferred_decoding_colorspace(handle.0, &mut colorspace, &mut chroma);
        let mut tiles: heif_image_tiling = std::mem::zeroed();
        tiles.version = 1;
        let tiled = ok(&heif_image_handle_get_image_tiling(handle.0, 1, &mut tiles));
        // Tiles that start outside the picture, as those of a cropped one do, are left to the library
        let tiling = (tiled
            && u64::from(tiles.num_columns) * u64::from(tiles.num_rows) > 1
            && (tiles.left_offset, tiles.top_offset) == (0, 0)
            && (tiles.image_width, tiles.image_height) == (width, height)
            && tiles.tile_width > 0
            && tiles.tile_height > 0
            && u64::from(tiles.num_columns) * u64::from(tiles.tile_width) >= u64::from(width)
            && u64::from(tiles.num_rows) * u64::from(tiles.tile_height) >= u64::from(height))
        .then_some(Tiling {
            columns: tiles.num_columns,
            tile_width: tiles.tile_width,
            tile_height: tiles.tile_height,
        });
        Ok(Still {
            width,
            height,
            alpha: heif_image_handle_has_alpha_channel(handle.0) != 0,
            deep: heif_image_handle_get_luma_bits_per_pixel(handle.0) > 8,
            // Of JPEG 2000 the library says that it has colors whatever it has: one without bits of chroma
            // is gray
            gray: (ok(&preferred) && colorspace == heif_colorspace_monochrome)
                || (heif_image_handle_get_luma_bits_per_pixel(handle.0) > 0
                    && heif_image_handle_get_chroma_bits_per_pixel(handle.0) < 0),
            tiling,
            handle,
        })
    }
}

/// Returns the formats a picture is offered in, the one closest to it first.
fn formats(deep: bool, alpha: bool, gray: bool) -> Vec<PixelFormat> {
    use PixelFormat as P;
    let native = match (deep, alpha, gray) {
        (false, true, _) => P::Bgra32,
        (false, false, true) => P::Gray8,
        (false, false, false) => P::Bgr24,
        (true, true, _) => P::Rgba64,
        (true, false, true) => P::Gray16,
        (true, false, false) => P::Rgb48,
    };
    let all = [P::Bgra32, P::Bgr24, P::Rgba32, P::Rgb24, P::Gray8, P::Rgba64, P::Rgb48, P::Gray16];
    std::iter::once(native).chain(all.into_iter().filter(|format| *format != native)).collect()
}

/// Makes the options of a decoding.
fn options(shape: Shape, threads: u32) -> Result<DecodingOptions> {
    // SAFETY: a plain call; the options are the library's, with its defaults.
    let options = DecodingOptions(unsafe { heif_decoding_options_alloc() });
    if options.0.is_null() {
        return Err(Error::OutOfMemory("libheif cannot create options".into()));
    }
    // SAFETY: the options are valid.
    unsafe {
        (*options.0).convert_hdr_to_8bit = u8::from(!shape.wide);
        // A picture of which parts are missing is not given out as if it were whole
        (*options.0).strict_decoding = 1;
        // A sequence is decoded once through; how often it is shown is told apart
        (*options.0).ignore_sequence_editlist = 1;
        // Without this the HEVC decoder works on one thread
        (*options.0).num_codec_threads = threads.clamp(1, 32) as i32;
    }
    Ok(options)
}

/// Copies a rectangle of decoded pixels into rows of a format: `size` pixels from `from` in the image, to
/// the pixel `to` of rows `stride` bytes apart.
fn copy(
    cached: &Cached,
    format: PixelFormat,
    from: (u32, u32),
    size: (u32, u32),
    out: &mut [u8],
    stride: usize,
    to: (u32, u32),
) -> Result<()> {
    let (image, shape) = (&cached.image, cached.made);
    // Gray the library did not make is made of the colors here
    let mix = format.channels() == 1 && !shape.gray;
    let channel = if shape.gray { heif_channel_Y } else { heif_channel_interleaved };
    let channels: usize = if shape.gray { 1 } else { 3 + usize::from(shape.alpha) };
    let mut source_stride = 0usize;
    // SAFETY: the image is valid; the library returns its plane, the rows of which are `source_stride` bytes
    // apart, or null when it has no such plane.
    let (plane, width, height, bits, stored, premultiplied) = unsafe {
        (
            heif_image_get_plane_readonly2(image.0, channel, &mut source_stride),
            heif_image_get_width(image.0, channel),
            heif_image_get_height(image.0, channel),
            heif_image_get_bits_per_pixel_range(image.0, channel),
            heif_image_get_bits_per_pixel(image.0, channel),
            shape.alpha && heif_image_is_premultiplied_alpha(image.0) != 0,
        )
    };
    let (Ok(width), Ok(height), Ok(bits)) =
        (u32::try_from(width), u32::try_from(height), u32::try_from(bits))
    else {
        return Err(Error::Internal("libheif returned pixels without a size".into()));
    };
    // What the library was asked for is what the copy relies on
    let sample = if bits > 8 { 2usize } else { 1 };
    if plane.is_null()
        || !(8..=16).contains(&bits)
        || stored as usize != channels * sample * 8
        || source_stride < width as usize * channels * sample
    {
        return Err(Error::Internal("libheif returned pixels of another layout than was asked for".into()));
    }
    if u64::from(from.0) + u64::from(size.0) > u64::from(width)
        || u64::from(from.1) + u64::from(size.1) > u64::from(height)
    {
        return Err(Error::bad_image("a picture of the HEIF file is smaller than the file says"));
    }
    let wide = format.sample() == Sample::U16;
    let pixel = format.bytes_per_pixel();
    let swap = matches!(format, PixelFormat::Bgr24 | PixelFormat::Bgra32) != shape.blue_first;
    let count = size.0 as usize * channels;
    let mut colors =
        if mix { vec![0u8; size.0 as usize * channels * if wide { 2 } else { 1 }] } else { Vec::new() };
    for row in 0..size.1 as usize {
        // SAFETY: the row lies in the plane: the rectangle was checked against its size.
        let source = unsafe {
            let start =
                plane.add((from.1 as usize + row) * source_stride + from.0 as usize * channels * sample);
            std::slice::from_raw_parts(start, count * sample)
        };
        let start = (to.1 as usize + row) * stride + to.0 as usize * pixel;
        let gray = &mut out[start..start + size.0 as usize * pixel];
        let target = if mix { &mut colors[..] } else { &mut *gray };
        match (sample, wide) {
            (1, false) if swap => {
                for (to, from) in target.chunks_exact_mut(channels).zip(source.chunks_exact(channels)) {
                    to.copy_from_slice(from);
                    to.swap(0, 2);
                }
            }
            (1, false) => target.copy_from_slice(source),
            (1, true) => {
                for (to, from) in target.chunks_exact_mut(2).zip(source) {
                    to.copy_from_slice(&[*from, *from]);
                }
            }
            (_, true) => {
                for (to, from) in target.chunks_exact_mut(2).zip(source.chunks_exact(2)) {
                    let value = u32::from(u16::from_le_bytes([from[0], from[1]])).min((1 << bits) - 1);
                    // The bits of the sample, repeated to fill sixteen
                    let full = (value << (16 - bits)) | (value >> (2 * bits - 16));
                    to.copy_from_slice(&(full as u16).to_le_bytes());
                }
            }
            (_, false) => {
                for (to, from) in target.iter_mut().zip(source.chunks_exact(2)) {
                    *to = (u16::from_le_bytes([from[0], from[1]]) >> (bits - 8)).min(255) as u8;
                }
            }
        }
        if premultiplied {
            straighten(target, wide);
        }
        if mix {
            // The weights of the luma of BT.601, in 256ths
            let weigh = |red: u32, green: u32, blue: u32| (77 * red + 150 * green + 29 * blue + 128) >> 8;
            if wide {
                for (to, from) in gray.chunks_exact_mut(2).zip(colors.chunks_exact(channels * 2)) {
                    let sample = |at: usize| u32::from(u16::from_le_bytes([from[at], from[at + 1]]));
                    to.copy_from_slice(&(weigh(sample(0), sample(2), sample(4)) as u16).to_le_bytes());
                }
            } else {
                for (to, from) in gray.iter_mut().zip(colors.chunks_exact(channels)) {
                    *to = weigh(u32::from(from[0]), u32::from(from[1]), u32::from(from[2])) as u8;
                }
            }
        }
    }
    Ok(())
}

/// Divides the colors of pixels by their alpha: the formats of the decoder have alpha that is straight.
fn straighten(pixels: &mut [u8], wide: bool) {
    if wide {
        for pixel in pixels.chunks_exact_mut(8) {
            let alpha = u32::from(u16::from_le_bytes([pixel[6], pixel[7]]));
            for color in pixel[..6].chunks_exact_mut(2).filter(|_| alpha != 0 && alpha != 0xFFFF) {
                let value = u32::from(u16::from_le_bytes([color[0], color[1]]));
                let straight = ((value * 0xFFFF + alpha / 2) / alpha).min(0xFFFF) as u16;
                color.copy_from_slice(&straight.to_le_bytes());
            }
        }
    } else {
        for pixel in pixels.chunks_exact_mut(4) {
            let alpha = u32::from(pixel[3]);
            for color in pixel[..3].iter_mut().filter(|_| alpha != 0 && alpha != 0xFF) {
                *color = ((u32::from(*color) * 0xFF + alpha / 2) / alpha).min(0xFF) as u8;
            }
        }
    }
}

impl HeifDecoder {
    /// Opens a file.
    ///
    /// # Errors
    ///
    /// [`Error::BadImage`] for a file the library does not parse, [`Error::Unsupported`] for one it cannot
    /// decode, [`Error::TooLarge`] for one beyond the memory limit, or the error of the stream.
    pub fn new(source: Box<dyn Source>) -> Result<Self> {
        Self::with_tiles_from(source, TILES_FROM)
    }

    /// Opens a file whose tiled images are decoded tile by tile from a number of pixels on.
    #[doc(hidden)]
    pub fn with_tiles_from(mut source: Box<dyn Source>, tiles_from: u64) -> Result<Self> {
        let length = source.seek(SeekFrom::End(0)).map_err(Error::from_read)?;
        let mut brand = [0u8; 4];
        let branded = source.seek(SeekFrom::Start(8)).and_then(|_| source.read_exact(&mut brand)).is_ok();
        // What cannot be read here fails again, and is reported, when the library reads the file
        let timing = boxes::timing(&mut *source, length).ok().flatten().filter(|timing| timing.count > 0);
        let mut input = Box::new(Input::new(source, length));
        let context = load(&mut input)?;
        let mut stills = Vec::new();
        // SAFETY: the context has parsed the file; the list holds as many identifiers as are asked for.
        unsafe {
            let count = usize::try_from(heif_context_get_number_of_top_level_images(context.0)).unwrap_or(0);
            let mut identifiers = vec![0 as heif_item_id; count.min(MAX_FRAMES)];
            let count = heif_context_get_list_of_top_level_image_IDs(
                context.0,
                identifiers.as_mut_ptr(),
                identifiers.len() as i32,
            );
            identifiers.truncate(usize::try_from(count).unwrap_or(0));
            let mut primary = 0 as heif_item_id;
            if ok(&heif_context_get_primary_image_ID(context.0, &mut primary)) {
                // The picture a file is known by is its first frame
                identifiers.sort_by_key(|identifier| *identifier != primary);
            }
            for (index, identifier) in identifiers.into_iter().enumerate() {
                let mut handle = Handle(std::ptr::null_mut());
                let error = heif_context_get_image_handle(context.0, identifier, &mut handle.0);
                if ok(&error) && !handle.0.is_null() {
                    // A grid is coded as its tiles are
                    let mut coded = identifier;
                    if heif_item_get_item_type(context.0, identifier) == u32::from_be_bytes(*b"grid") {
                        let tile = heif_image_handle_get_grid_image_tile_id(handle.0, 0, 0, 0, &mut coded);
                        if !ok(&tile) {
                            coded = identifier;
                        }
                    }
                    if !decodes(heif_item_get_item_type(context.0, coded)) {
                        if index == 0 {
                            return Err(foreign());
                        }
                        continue;
                    }
                }
                match (ok(&error) && !handle.0.is_null()).then_some(handle).map(still) {
                    Some(Ok(still)) => stills.push(still),
                    // A picture that cannot be had leaves the others, unless it is the one the file is for
                    Some(Err(error)) if index == 0 => return Err(error),
                    None if index == 0 => return Err(read_error(&error, input.error.take())),
                    _ => {}
                }
            }
        }
        // SAFETY: the context is valid.
        let moving = unsafe { heif_context_has_sequence(context.0) } != 0;
        let still_file = branded && STILL_BRANDS.contains(&&brand);
        let (pictures, container) = match timing {
            Some(timing) if moving && (stills.is_empty() || !still_file) => {
                drop(stills);
                let track = Self::track(&context, &timing)?;
                // SAFETY: the track is valid.
                if !decodes(unsafe { heif_track_get_sample_entry_type_of_first_cluster(track.0) }) {
                    return Err(foreign());
                }
                let (mut width, mut height) = (0u16, 0u16);
                // SAFETY: the track is valid.
                let (sized, alpha, repetitions) = unsafe {
                    (
                        heif_track_get_image_resolution(track.0, &mut width, &mut height),
                        heif_track_has_alpha_channel(track.0) != 0,
                        heif_track_get_number_of_repetitions(track.0),
                    )
                };
                if !ok(&sized) || width == 0 || height == 0 {
                    return Err(Error::bad_image("the sequence of the HEIF file has no size"));
                }
                let loop_count = if repetitions == heif_sequence_track_number_of_repetitions_infinite {
                    0
                } else {
                    // A pattern of repetition the library does not know is shown once
                    repetitions.max(1)
                };
                let container = ContainerInfo {
                    frame_count: timing.count,
                    animation: (timing.count > 1).then_some(AnimationInfo { loop_count }),
                };
                let (width, height) = (u32::from(width), u32::from(height));
                (Pictures::Sequence { track, timing, next: 0, width, height, alpha, deep: None }, container)
            }
            _ if stills.is_empty() => return Err(Error::bad_image("a HEIF file without a picture")),
            _ => {
                let container = ContainerInfo { frame_count: stills.len() as u32, animation: None };
                (Pictures::Stills(stills), container)
            }
        };
        Ok(Self { cache: Vec::new(), pictures, context, input, container, tiles_from })
    }

    /// Returns the track of pictures of a file.
    fn track(context: &Context, timing: &Timing) -> Result<Track> {
        // SAFETY: the context is valid; zero asks for the first track of pictures.
        let track = unsafe {
            let track = heif_context_get_track(context.0, timing.track);
            if track.is_null() { heif_context_get_track(context.0, 0) } else { track }
        };
        if track.is_null() {
            return Err(Error::bad_image("the sequence of the HEIF file has no track of pictures"));
        }
        Ok(Track(track))
    }

    fn check(&self, index: u32) -> Result<()> {
        if index < self.container.frame_count { Ok(()) } else { Err(Error::FrameMissing(index)) }
    }

    /// Decodes the next picture of the sequence: into pixels of a shape, or, with none, as the pictures are
    /// coded, which is all it takes to pass one by.
    fn next_of_sequence(&mut self, shape: Option<Shape>) -> Result<Image> {
        let Pictures::Sequence { track, next, .. } = &mut self.pictures else {
            return Err(Error::Internal("the file has no sequence".into()));
        };
        let (colorspace, chroma) =
            shape.map_or((heif_colorspace_undefined, heif_chroma_undefined), Shape::request);
        let options = options(
            shape.unwrap_or(Shape { gray: false, alpha: false, wide: true, blue_first: false }),
            Settings::get().threads,
        )?;
        let mut image = Image(std::ptr::null_mut());
        // SAFETY: the track and the options are valid; the library returns an image or an error.
        let error =
            unsafe { heif_track_decode_next_image(track.0, &mut image.0, colorspace, chroma, options.0) };
        if !ok(&error) || image.0.is_null() {
            return Err(read_error(&error, self.input.error.take()));
        }
        *next += 1;
        Ok(image)
    }

    /// Learns how many bits the pictures of the sequence have, from the first of them.
    fn probe(&mut self) -> Result<bool> {
        if let Pictures::Sequence { deep: Some(deep), .. } = self.pictures {
            return Ok(deep);
        }
        self.rewind()?;
        let image = self.next_of_sequence(None)?;
        // SAFETY: the image is valid.
        let (bits, size, with_alpha) = unsafe {
            let interleaved = heif_image_get_chroma_format(image.0) >= heif_chroma_interleaved_RGB;
            let channel = match (heif_image_get_colorspace(image.0) == heif_colorspace_RGB, interleaved) {
                (true, true) => heif_channel_interleaved,
                (true, false) => heif_channel_R,
                _ => heif_channel_Y,
            };
            let size = (heif_image_get_primary_width(image.0), heif_image_get_primary_height(image.0));
            let with_alpha = heif_image_has_channel(image.0, heif_channel_Alpha) != 0;
            (heif_image_get_bits_per_pixel_range(image.0, channel), size, with_alpha)
        };
        if let Pictures::Sequence { deep, width, height, alpha, .. } = &mut self.pictures {
            *deep = Some(bits > 8);
            // The track does not know of alpha that is stored with the colors
            *alpha |= with_alpha;
            // An encoder may code more than the picture, to fill its blocks, and say so only in the size of
            // the track: the pictures are that part of what is decoded
            let decoded = (u32::try_from(size.0).unwrap_or(0), u32::try_from(size.1).unwrap_or(0));
            (*width, *height) = ((*width).min(decoded.0), (*height).min(decoded.1));
            if *width == 0 || *height == 0 {
                return Err(Error::bad_image("the pictures of the HEIF sequence have no size"));
            }
        }
        Ok(bits > 8)
    }

    /// Starts the sequence over: the library decodes it from its first picture only.
    fn rewind(&mut self) -> Result<()> {
        let Pictures::Sequence { track, timing, next, .. } = &mut self.pictures else { return Ok(()) };
        if *next == 0 {
            return Ok(());
        }
        self.cache.clear();
        // The file is read again before the track that is in use is given up: a stream that fails here
        // leaves the decoder as it was, with a track that is valid
        let context = load(&mut self.input)?;
        let fresh = Self::track(&context, timing)?;
        // The old track is released here, before the file it is of
        *track = fresh;
        self.context = context;
        *next = 0;
        Ok(())
    }

    /// Has the pixels of a picture of the sequence decoded, unless they are at hand.
    fn load_of_sequence(&mut self, index: u32, shape: Shape) -> Result<()> {
        if self.cache.iter().any(|cached| cached.frame == index && cached.shape == shape) {
            return Ok(());
        }
        self.cache.clear();
        let Pictures::Sequence { next, .. } = self.pictures else { return Ok(()) };
        if next > index {
            self.rewind()?;
        }
        loop {
            let Pictures::Sequence { next, .. } = self.pictures else { return Ok(()) };
            if next >= index {
                break;
            }
            self.next_of_sequence(None)?;
        }
        let image = self.next_of_sequence(Some(shape))?;
        let made = Shape { blue_first: false, ..shape };
        self.cache.push(Cached { frame: index, tile: None, shape, made, image });
        Ok(())
    }

    /// Has the pixels of a still image, or of one of its tiles, decoded, unless they are at hand.
    fn load_still(&mut self, index: u32, tile: Option<(u32, u32)>, shape: Shape) -> Result<usize> {
        let at_hand = |cached: &Cached| cached.frame == index && cached.tile == tile && cached.shape == shape;
        if let Some(position) = self.cache.iter().position(at_hand) {
            return Ok(position);
        }
        // Of a picture that is decoded by its tiles, the tiles of one row are kept; of others, the picture
        self.cache.retain(|cached| {
            cached.frame == index
                && cached.shape == shape
                && matches!((cached.tile, tile), (Some((_, kept)), Some((_, wanted))) if kept == wanted)
        });
        let Pictures::Stills(stills) = &self.pictures else {
            return Err(Error::Internal("the file has no still images".into()));
        };
        let still = &stills[index as usize];
        let handle = &still.handle;
        // The tiles of a picture that is decoded as a whole are decoded side by side by the library, each
        // on one thread; a picture of one piece, or one tile, is what the threads of the decoder share
        let threads = if tile.is_none() && still.tiling.is_some() { 1 } else { Settings::get().threads };
        if !shape.gray {
            // Colors coded as YCbCr are made RGB here, faster than the library makes them
            let wanted = convert::Wanted {
                alpha: shape.alpha,
                wide: shape.wide,
                blue_first: shape.blue_first,
                threads: Settings::get().threads,
            };
            if let Some(image) = convert::decode(handle, tile, &options(shape, threads)?, wanted) {
                self.cache.push(Cached { frame: index, tile, shape, made: shape, image });
                return Ok(self.cache.len() - 1);
            }
        }
        let options = options(shape, threads)?;
        let decode = |made: Shape| {
            let (colorspace, chroma) = made.request();
            let mut image = Image(std::ptr::null_mut());
            // SAFETY: the handle and the options are valid; the library returns an image or an error.
            let error = unsafe {
                match tile {
                    Some((column, row)) => heif_image_handle_decode_image_tile(
                        handle.0,
                        &mut image.0,
                        colorspace,
                        chroma,
                        options.0,
                        column,
                        row,
                    ),
                    None => heif_decode_image(handle.0, &mut image.0, colorspace, chroma, options.0),
                }
            };
            (ok(&error) && !image.0.is_null()).then_some(image).ok_or(error)
        };
        // The library makes red first, whatever is wanted
        let (made, image) = match decode(shape) {
            Ok(image) => (Shape { blue_first: false, ..shape }, image),
            // The library does not make gray of every picture: colors are had, and mixed here
            Err(error) if shape.gray && self.input.error.is_none() => {
                let colors = Shape { gray: false, blue_first: false, ..shape };
                match decode(colors) {
                    Ok(image) => (colors, image),
                    Err(_) => return Err(read_error(&error, self.input.error.take())),
                }
            }
            Err(error) => return Err(read_error(&error, self.input.error.take())),
        };
        self.cache.push(Cached { frame: index, tile, shape, made, image });
        Ok(self.cache.len() - 1)
    }

    /// Reads a block of data the library has the size of.
    fn block(size: usize, read: impl FnOnce(*mut c_void) -> heif_error) -> Option<Vec<u8>> {
        if size == 0 || size > MAX_METADATA {
            return None;
        }
        let mut data = Vec::new();
        data.try_reserve_exact(size).ok()?;
        data.resize(size, 0);
        ok(&read(data.as_mut_ptr().cast::<c_void>())).then_some(data)
    }
}

impl Decoder for HeifDecoder {
    fn container(&self) -> &ContainerInfo {
        &self.container
    }

    fn frame_info(&mut self, index: u32) -> Result<FrameInfo> {
        self.check(index)?;
        let (width, height, formats, duration_ms) = match &self.pictures {
            Pictures::Stills(stills) => {
                let still = &stills[index as usize];
                (still.width, still.height, formats(still.deep, still.alpha, still.gray), None)
            }
            Pictures::Sequence { .. } => {
                let deep = self.probe()?;
                let Pictures::Sequence { timing, width, height, alpha, .. } = &self.pictures else {
                    return Err(Error::Internal("the file has no sequence".into()));
                };
                let duration = self.container.animation.map(|_| timing.duration_ms(index));
                (*width, *height, formats(deep, *alpha, false), duration)
            }
        };
        Ok(FrameInfo {
            width,
            height,
            format: formats[0],
            formats,
            dpi: (96.0, 96.0),
            scaling: Scaling::None,
            // The pixels the library decoded last are kept: any part of them is at hand
            access: Access::Random,
            duration_ms,
        })
    }

    fn decode(&mut self, index: u32, request: &DecodeRequest, out: &mut [u8], stride: usize) -> Result<()> {
        let info = self.frame_info(index)?;
        let format = request.format;
        if !info.formats.contains(&format) {
            return Err(Error::UnsupportedPixelFormat);
        }
        if (request.scaled_width, request.scaled_height) != (info.width, info.height) {
            return Err(Error::invalid_argument("the decoder does not scale"));
        }
        let rect = request.rect;
        if !rect.fits(info.width, info.height) {
            return Err(Error::invalid_argument("the rectangle is not inside the frame"));
        }
        let row = format.row_bytes(rect.width);
        if stride < row || out.len() < stride * (rect.height as usize - 1) + row {
            return Err(Error::invalid_argument("the buffer is smaller than the rectangle"));
        }
        let deep = info.format.sample() == Sample::U16;
        let shape = Shape {
            gray: format.channels() == 1,
            alpha: format.has_alpha(),
            wide: deep && format.sample() == Sample::U16,
            blue_first: matches!(format, PixelFormat::Bgr24 | PixelFormat::Bgra32),
        };
        let size = (rect.width, rect.height);
        let tiling = match &self.pictures {
            Pictures::Sequence { .. } => {
                self.load_of_sequence(index, shape)?;
                return copy(&self.cache[0], format, (rect.x, rect.y), size, out, stride, (0, 0));
            }
            Pictures::Stills(stills) => stills[index as usize]
                .tiling
                .filter(|_| u64::from(info.width) * u64::from(info.height) >= self.tiles_from),
        };
        let Some(tiling) = tiling else {
            let cached = self.load_still(index, None, shape)?;
            return copy(&self.cache[cached], format, (rect.x, rect.y), size, out, stride, (0, 0));
        };
        let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
        for tile_row in rect.y / tiling.tile_height..=(bottom - 1) / tiling.tile_height {
            for column in (rect.x / tiling.tile_width..=(right - 1) / tiling.tile_width)
                .filter(|column| *column < tiling.columns)
            {
                // The part of the rectangle that lies in the tile
                let (left, top) = (column * tiling.tile_width, tile_row * tiling.tile_height);
                let (x, y) = (rect.x.max(left), rect.y.max(top));
                let part =
                    (right.min(left + tiling.tile_width) - x, bottom.min(top + tiling.tile_height) - y);
                let cached = self.load_still(index, Some((column, tile_row)), shape)?;
                let image = &self.cache[cached];
                copy(image, format, (x - left, y - top), part, out, stride, (x - rect.x, y - rect.y))?;
            }
        }
        Ok(())
    }

    fn metadata(&mut self, index: u32) -> Result<Metadata> {
        self.check(index)?;
        let Pictures::Stills(stills) = &self.pictures else { return Ok(Metadata::default()) };
        let handle = stills[index as usize].handle.0;
        let mut metadata = Metadata::default();
        // SAFETY: the handle is valid; every block is read into a buffer of the size the library gave for it,
        // and the names it returns end with a zero and live as long as the handle.
        unsafe {
            let size = heif_image_handle_get_raw_color_profile_size(handle);
            metadata.icc = Self::block(size, |data| heif_image_handle_get_raw_color_profile(handle, data));
            let count = heif_image_handle_get_number_of_metadata_blocks(handle, std::ptr::null());
            let mut identifiers = vec![0 as heif_item_id; usize::try_from(count).unwrap_or(0).min(256)];
            let count = heif_image_handle_get_list_of_metadata_block_IDs(
                handle,
                std::ptr::null(),
                identifiers.as_mut_ptr(),
                identifiers.len() as i32,
            );
            identifiers.truncate(usize::try_from(count).unwrap_or(0));
            for identifier in identifiers {
                let name = |text: *const std::ffi::c_char| {
                    if text.is_null() { Vec::new() } else { CStr::from_ptr(text).to_bytes().to_vec() }
                };
                let kind = name(heif_image_handle_get_metadata_type(handle, identifier));
                let content = name(heif_image_handle_get_metadata_content_type(handle, identifier));
                let size = heif_image_handle_get_metadata_size(handle, identifier);
                let read = |data| heif_image_handle_get_metadata(handle, identifier, data);
                if kind == b"Exif" && metadata.exif.is_none() {
                    // The data starts with the place of the TIFF structure in what follows
                    metadata.exif = Self::block(size, read).and_then(|data| {
                        let offset =
                            u32::from_be_bytes([*data.first()?, *data.get(1)?, *data.get(2)?, *data.get(3)?]);
                        let mut exif = data.get(4usize.checked_add(offset as usize)?..)?.to_vec();
                        // The picture comes out of the decoder as the file wants it shown
                        tiff::set_upright(&mut exif);
                        matches!(exif.get(..4), Some(b"II*\0" | b"MM\0*")).then_some(exif)
                    });
                } else if kind == b"mime" && content == b"application/rdf+xml" && metadata.xmp.is_none() {
                    metadata.xmp = Self::block(size, read);
                }
            }
        }
        self.input.error = None;
        Ok(metadata)
    }
}
