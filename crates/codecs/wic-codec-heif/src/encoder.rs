//! The HEIF encoder.

use std::ffi::{CString, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};

use heif_sys::*;
use wic_codecs_core::formats::options::{FRAME_DURATION, LOOP_COUNT};
use wic_codecs_core::{
    Alpha, Encoder, Error, FrameParams, Metadata, OptionSet, PixelFormat, Result, Sample, Settings, Sink,
    tiff,
};

use crate::common::{
    Coder, Context, EncodingOptions, Handle, Image, Nclx, SequenceOptions, Track, message, ok, write_error,
};

/// The side beyond which an image becomes a grid of tiles, and the side of the tiles then.
const GRID_FROM: u32 = 8192;
const TILE_SIDE: u32 = 2048;

/// The smallest side of a tile, and the largest side of a picture of a sequence.
const MIN_TILE: u32 = 64;
const MAX_SEQUENCE_SIDE: u32 = 0xFFFF;

/// The codecs a picture can be written with.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Compression {
    Hevc,
    Jpeg,
    Jpeg2000,
    Uncompressed,
}

/// How the pixels of a format are handed to the library.
#[derive(Copy, Clone, Debug)]
struct Layout {
    format: PixelFormat,
    gray: bool,
    /// Whether alpha is stored.
    alpha: bool,
    /// The bits of a stored sample.
    depth: u32,
}

impl Layout {
    fn channels(self) -> usize {
        if self.gray { 1 } else { 3 + usize::from(self.alpha) }
    }

    fn pixel_bytes(self) -> usize {
        self.channels() * if self.depth > 8 { 2 } else { 1 }
    }
}

/// What the options of the first frame make of the file.
struct State {
    coder: Coder,
    options: EncodingOptions,
    sequence: SequenceOptions,
    /// The colors the pictures are coded in; the options refer to them.
    nclx: Nclx,
    /// The same for the pictures of a sequence: the options of the sequence refer to them.
    #[expect(dead_code, reason = "kept for the pointer the options of the sequence hold")]
    sequence_nclx: Nclx,
    compression: Compression,
    /// The bits of a sample the options ask for; 0 for what suits the pixels.
    depth: u32,
    save_alpha: bool,
    premultiply: bool,
    /// The orientation the options give the pictures; `None` for that of their EXIF data.
    orientation: Option<heif_orientation>,
    /// The side of the tiles of a grid the options ask for; 0 to choose.
    tile_side: u32,
    /// Whether several frames are still images, not a sequence.
    collection: bool,
    timescale: u32,
    repetitions: u32,
    /// The size and the format of the first frame: those of every frame of a sequence.
    first: (u32, u32, PixelFormat),
}

/// The tiles of a grid that is being written.
struct Grid {
    handle: Handle,
    columns: u32,
    tile_width: u32,
    tile_height: u32,
    /// The tiles of the row that is being filled.
    tiles: Vec<Image>,
}

/// Where the rows of a frame go.
enum Target {
    Whole(Image),
    Grid(Grid),
}

/// A frame that is being written, or is complete and waits to be coded.
struct Frame {
    target: Target,
    layout: Layout,
    width: u32,
    height: u32,
    row: u32,
    /// How long the frame is shown, in units of the time scale.
    duration: u32,
    metadata: Metadata,
    orientation: heif_orientation,
}

/// What the library writes the file to.
struct Output<'a> {
    sink: &'a mut dyn Sink,
    error: Option<std::io::Error>,
}

unsafe extern "C" fn write(
    _: *mut heif_context,
    data: *const c_void,
    size: usize,
    userdata: *mut c_void,
) -> heif_error {
    // SAFETY: the library passes the pointer it was given with the writer, and `size` bytes.
    let (output, data) =
        unsafe { (&mut *userdata.cast::<Output>(), std::slice::from_raw_parts(data.cast::<u8>(), size)) };
    let result =
        catch_unwind(AssertUnwindSafe(|| output.sink.write_all(data).and_then(|()| output.sink.flush())));
    match result {
        Ok(Ok(())) => {
            heif_error { code: heif_error_Ok, subcode: heif_suberror_Unspecified, message: c"".as_ptr() }
        }
        failure => {
            output.error = Some(match failure {
                Ok(Err(error)) => error,
                _ => std::io::Error::other("the stream panicked"),
            });
            heif_error {
                code: heif_error_Encoding_error,
                subcode: heif_suberror_Cannot_write_output_data,
                message: c"the stream cannot be written".as_ptr(),
            }
        }
    }
}

/// An encoder of the still images or of the image sequence of a HEIF file.
pub struct HeifEncoder {
    // The fields are dropped in this order: pictures and the track before the encoder and the file they
    // belong to
    frame: Option<Frame>,
    /// The first frame of what may become a sequence: it is coded when it is known whether another follows.
    pending: Option<Frame>,
    track: Option<Track>,
    state: Option<State>,
    context: Context,
    sink: Box<dyn Sink>,
    count: u32,
    finished: bool,
}

// SAFETY: the encoder owns the sink and the objects of the library, which are bound to no thread; it is used
// by one thread at a time.
unsafe impl Send for HeifEncoder {}

fn invalid(name: &'static str, message: impl Into<String>) -> Error {
    Error::InvalidOption { name, message: message.into() }
}

/// Maps a sample of one depth to another, rounding.
fn rescale(value: u32, from: u32, to: u32) -> u32 {
    if from == to {
        return value;
    }
    let (from, to) = ((1u64 << from) - 1, (1u64 << to) - 1);
    ((u64::from(value) * to + from / 2) / from) as u32
}

/// Converts a row of pixels of the layout's format to what the library stores: red, green, blue and alpha, or
/// gray, of the depth of the layout. Returns nothing: both rows have the pixels the caller counted.
fn convert(layout: Layout, premultiply: bool, source: &[u8], target: &mut [u8]) {
    let format = layout.format;
    let size = format.bytes_per_pixel();
    let sample = if format.sample() == Sample::U16 { 2 } else { 1 };
    let from_bits = 8 * sample as u32;
    let blue_first = matches!(format, PixelFormat::Bgr24 | PixelFormat::Bgra32 | PixelFormat::Bgr32);
    let channels = layout.channels();
    let straight = !(premultiply && layout.alpha);
    if sample == 1 && layout.depth == 8 && straight {
        if size == channels && !blue_first {
            target.copy_from_slice(source);
            return;
        }
        for (to, from) in target.chunks_exact_mut(channels).zip(source.chunks_exact(size)) {
            to.copy_from_slice(&from[..channels]);
            if blue_first {
                to.swap(0, 2);
            }
        }
        return;
    }
    let read = |pixel: &[u8], channel: usize| {
        if sample == 2 {
            u32::from(u16::from_le_bytes([pixel[channel * 2], pixel[channel * 2 + 1]]))
        } else {
            u32::from(pixel[channel])
        }
    };
    let full = (1u32 << from_bits) - 1;
    for (to, from) in target.chunks_exact_mut(layout.pixel_bytes()).zip(source.chunks_exact(size)) {
        let alpha = if layout.alpha { read(from, 3) } else { full };
        for channel in 0..channels {
            let place = if blue_first && channel < 3 { 2 - channel } else { channel };
            let mut value = read(from, place);
            if !straight && channel < 3 {
                value =
                    ((u64::from(value) * u64::from(alpha) + u64::from(full / 2)) / u64::from(full)) as u32;
            }
            let value = rescale(value, from_bits, layout.depth);
            if layout.depth > 8 {
                to[channel * 2..channel * 2 + 2].copy_from_slice(&(value as u16).to_le_bytes());
            } else {
                to[channel] = value as u8;
            }
        }
    }
}

impl HeifEncoder {
    /// Creates an encoder that writes to a sink.
    ///
    /// # Errors
    ///
    /// [`Error::OutOfMemory`] when the library cannot create its context.
    pub fn new(sink: Box<dyn Sink>) -> Result<Self> {
        Ok(Self {
            frame: None,
            pending: None,
            track: None,
            state: None,
            context: Context::new()?,
            sink,
            count: 0,
            finished: false,
        })
    }

    /// Creates the encoder of the library from the options of the first frame.
    fn start(&mut self, params: &FrameParams, options: &OptionSet) -> Result<State> {
        let compression = match options.u8_max("Compression", 3)? {
            0 => Compression::Hevc,
            1 => Compression::Jpeg,
            2 => Compression::Jpeg2000,
            _ => Compression::Uncompressed,
        };
        let format = match compression {
            Compression::Hevc => heif_compression_HEVC,
            Compression::Jpeg => heif_compression_JPEG,
            Compression::Jpeg2000 => heif_compression_JPEG2000,
            Compression::Uncompressed => heif_compression_uncompressed,
        };
        let lossless = options.bool("Lossless");
        let quality = (options.f32_in("ImageQuality", 0.0, 1.0)? * 100.0).round() as i32;
        let eight_bits_only = matches!(compression, Compression::Hevc | Compression::Jpeg);
        let depth = match options.i32("BitDepth") {
            0 => 0,
            8 => 8,
            depth @ 9..=16 if !eight_bits_only => depth as u32,
            9..=16 => return Err(invalid("BitDepth", "this compression stores 8 bits")),
            _ => return Err(invalid("BitDepth", "8 to 16 bits are expected")),
        };
        let chroma = match options.u8_max("ChromaSubsampling", 3)? {
            // What is exact has its chroma at the full resolution, where the encoder can be told
            0 if lossless && compression == Compression::Jpeg2000 => Some(c"444"),
            0 => None,
            1 => Some(c"420"),
            2 => Some(c"422"),
            _ => Some(c"444"),
        };
        let code_point = |name| options.i32_in(name, 0, 255).map(|value| value as heif_color_primaries);
        // A profile says what the colors are: the code points then say that they do not
        let described = params.metadata.icc.is_some();
        let unless_described = |name: &'static str| {
            if described && !options.is_set(name) { Ok(2) } else { code_point(name) }
        };
        let primaries = unless_described("ColorPrimaries")?;
        let transfer = unless_described("TransferCharacteristics")?;
        let mut matrix = if compression == Compression::Jpeg && !options.is_set("MatrixCoefficients") {
            // A JPEG picture is BT.601 to everything that reads JPEG, whatever a box around it says
            6
        } else {
            code_point("MatrixCoefficients")?
        };
        let full_chroma = chroma == Some(c"444") || compression == Compression::Uncompressed;
        if lossless && full_chroma {
            // Only the identity keeps the colors as they are
            matrix = 0;
        } else if matrix == 0 && !full_chroma {
            return Err(invalid("MatrixCoefficients", "the identity needs chroma at the full resolution"));
        }
        let full_range = lossless || options.bool("FullRange");
        let orientation = match options.u8_max("Orientation", 8)? {
            0 => None,
            orientation => Some(heif_orientation::from(orientation)),
        };
        let tile_side = options.u32("TileSize");
        if tile_side != 0 && (tile_side < MIN_TILE || tile_side % 2 == 1) {
            return Err(invalid(
                "TileSize",
                format!("an even size of at least {MIN_TILE} pixels is expected"),
            ));
        }
        let timescale = options.u32("Timescale");
        if timescale == 0 {
            return Err(invalid("Timescale", "at least one unit a second is expected"));
        }
        let keyframes = options.i32_in("KeyframeInterval", 0, i32::MAX)?;
        let gop = options.u8_max("GopStructure", 1)?;
        let mut parameters = Vec::new();
        for item in
            options.string("EncoderParameters").split(';').map(str::trim).filter(|item| !item.is_empty())
        {
            let (key, value) = item.split_once('=').unwrap_or((item, ""));
            let text = |text: &str| {
                CString::new(text.trim()).map_err(|_| {
                    invalid("EncoderParameters", "key=value pairs separated by semicolons are expected")
                })
            };
            parameters.push((text(key)?, text(value)?));
        }

        // SAFETY: the context is valid; the library returns the objects or errors, and copies the strings it
        // is given. The options refer to the colors, which are kept with them.
        unsafe {
            let mut coder = Coder(std::ptr::null_mut());
            let error = heif_context_get_encoder_for_format(self.context.0, format, &mut coder.0);
            if !ok(&error) || coder.0.is_null() {
                return Err(Error::unsupported(format!(
                    "libheif has no encoder for this compression: {}",
                    message(&error)
                )));
            }
            let error = heif_encoder_set_lossy_quality(coder.0, quality);
            if !ok(&error) {
                return Err(invalid("ImageQuality", message(&error)));
            }
            if lossless && compression == Compression::Jpeg {
                return Err(invalid("Lossless", "JPEG pictures of a HEIF file are not lossless"));
            }
            if lossless && compression != Compression::Uncompressed {
                let error = heif_encoder_set_lossless(coder.0, 1);
                if !ok(&error) {
                    return Err(invalid("Lossless", message(&error)));
                }
            }
            if let Some(chroma) = chroma {
                let error = heif_encoder_set_parameter_string(coder.0, c"chroma".as_ptr(), chroma.as_ptr());
                // The encoders that cannot be told have one layout: half the resolution, or, without
                // compression, the full one
                let only = if compression == Compression::Uncompressed { c"444" } else { c"420" };
                if !ok(&error) && (chroma != only || compression == Compression::Jpeg2000) {
                    return Err(invalid(
                        "ChromaSubsampling",
                        format!("this compression has one chroma layout: {}", message(&error)),
                    ));
                }
            }
            for (key, value) in &parameters {
                let error = heif_encoder_set_parameter(coder.0, key.as_ptr(), value.as_ptr());
                if !ok(&error) {
                    return Err(invalid(
                        "EncoderParameters",
                        format!("{}: {}", key.to_string_lossy(), message(&error)),
                    ));
                }
            }
            let nclx = Nclx(heif_nclx_color_profile_alloc());
            let sequence_nclx = Nclx(heif_nclx_color_profile_alloc());
            let encoding = EncodingOptions(heif_encoding_options_alloc());
            let sequence = SequenceOptions(heif_sequence_encoding_options_alloc());
            if nclx.0.is_null() || sequence_nclx.0.is_null() || encoding.0.is_null() || sequence.0.is_null() {
                return Err(Error::OutOfMemory("libheif cannot create options".into()));
            }
            (*nclx.0).color_primaries = primaries;
            (*nclx.0).transfer_characteristics = transfer as heif_transfer_characteristics;
            (*nclx.0).matrix_coefficients = matrix as heif_matrix_coefficients;
            (*nclx.0).full_range_flag = u8::from(full_range);
            *sequence_nclx.0 = *nclx.0;
            if compression == Compression::Jpeg2000 {
                // The library reads the JPEG 2000 pictures of a sequence as full-range BT.601, whatever the
                // file says: they are written as that
                (*sequence_nclx.0).matrix_coefficients = 6;
                (*sequence_nclx.0).full_range_flag = 1;
            }
            let save_alpha = options.bool("SaveAlpha");
            (*encoding.0).save_alpha_channel = u8::from(save_alpha);
            (*encoding.0).output_nclx_profile = nclx.0;
            (*sequence.0).output_nclx_profile = sequence_nclx.0;
            (*sequence.0).save_alpha_channel = i32::from(save_alpha);
            (*sequence.0).keyframe_distance_max = keyframes;
            // Pictures that refer to later ones come out of the decoders of the library in the wrong order:
            // that structure is not offered
            (*sequence.0).gop_structure = if gop == 0 {
                heif_sequence_gop_structure_intra_only
            } else {
                heif_sequence_gop_structure_lowdelay
            };
            Ok(State {
                coder,
                options: encoding,
                sequence,
                nclx,
                sequence_nclx,
                compression,
                depth,
                save_alpha,
                // Pictures without compression have no place to say that their colors are multiplied
                premultiply: options.bool("PremultiplyAlpha") && compression != Compression::Uncompressed,
                orientation,
                tile_side,
                collection: options.u8_max("MultiFrameMode", 1)? == 1,
                timescale,
                repetitions: options.u32(LOOP_COUNT),
                first: (params.width, params.height, params.format),
            })
        }
    }

    /// Says how the pixels of a format are stored.
    fn layout(state: &State, format: PixelFormat) -> Result<Layout> {
        use PixelFormat as P;
        if !matches!(
            format,
            P::Bgra32
                | P::Bgr24
                | P::Rgba32
                | P::Rgb24
                | P::Bgr32
                | P::Gray8
                | P::Rgba64
                | P::Rgb48
                | P::Gray16
        ) {
            return Err(Error::UnsupportedPixelFormat);
        }
        let deep = format.sample() == Sample::U16;
        let depth = match (state.depth, state.compression) {
            (0, Compression::Hevc | Compression::Jpeg) => 8,
            (0, _) if deep => 16,
            (0, _) => 8,
            (depth, _) => depth,
        };
        Ok(Layout {
            format,
            gray: format.channels() == 1,
            alpha: format.alpha() == Alpha::Straight && state.save_alpha,
            depth,
        })
    }

    /// Creates an image of the library for pixels of a layout.
    fn image(state: &State, layout: Layout, width: u32, height: u32, icc: Option<&[u8]>) -> Result<Image> {
        let (colorspace, chroma, channel) = match (layout.gray, layout.depth > 8, layout.alpha) {
            (true, ..) => (heif_colorspace_monochrome, heif_chroma_planar, heif_channel_Y),
            (_, false, false) => (heif_colorspace_RGB, heif_chroma_interleaved_RGB, heif_channel_interleaved),
            (_, false, true) => (heif_colorspace_RGB, heif_chroma_interleaved_RGBA, heif_channel_interleaved),
            (_, true, false) => {
                (heif_colorspace_RGB, heif_chroma_interleaved_RRGGBB_LE, heif_channel_interleaved)
            }
            (_, true, true) => {
                (heif_colorspace_RGB, heif_chroma_interleaved_RRGGBBAA_LE, heif_channel_interleaved)
            }
        };
        let (Ok(wide), Ok(high)) = (i32::try_from(width), i32::try_from(height)) else {
            return Err(Error::TooLarge(format!("{width}x{height} is too large for HEIF")));
        };
        let bytes = u64::from(width) * u64::from(height) * layout.pixel_bytes() as u64;
        if bytes > Settings::get().memory_limit {
            return Err(Error::TooLarge(format!("{width}x{height} does not fit the memory limit")));
        }
        let mut image = Image(std::ptr::null_mut());
        // SAFETY: the library creates the image and its plane, or returns errors; it copies the profiles.
        unsafe {
            let mut error = heif_image_create(wide, high, colorspace, chroma, &mut image.0);
            if ok(&error) && !image.0.is_null() {
                error = heif_image_add_plane(image.0, channel, wide, high, layout.depth as i32);
            }
            if ok(&error) {
                error = heif_image_set_nclx_color_profile(image.0, state.nclx.0);
            }
            if let (true, Some(icc)) = (ok(&error), icc) {
                error = heif_image_set_raw_color_profile(
                    image.0,
                    c"prof".as_ptr(),
                    icc.as_ptr().cast::<c_void>(),
                    icc.len(),
                );
            }
            if !ok(&error) || image.0.is_null() {
                return Err(write_error(&error));
            }
            if layout.alpha && state.premultiply {
                heif_image_set_premultiplied_alpha(image.0, 1);
            }
        }
        Ok(image)
    }

    /// Returns the rows of an image the library writes to: where they start and how far apart they are.
    fn plane(image: &Image, layout: Layout) -> Result<(*mut u8, usize)> {
        let channel = if layout.gray { heif_channel_Y } else { heif_channel_interleaved };
        let mut stride = 0usize;
        // SAFETY: the image is valid and has the plane it was created with.
        let plane = unsafe { heif_image_get_plane2(image.0, channel, &mut stride) };
        if plane.is_null() {
            return Err(Error::Internal("libheif returned an image without pixels".into()));
        }
        Ok((plane, stride))
    }

    /// Attaches the metadata of a frame to its picture, and makes the first picture the one the file is for.
    fn describe(&self, handle: &Handle, metadata: &Metadata) -> Result<()> {
        // SAFETY: the context and the handle are valid; the library copies the data.
        unsafe {
            let mut error =
                heif_error { code: heif_error_Ok, subcode: heif_suberror_Unspecified, message: c"".as_ptr() };
            if let Some(exif) = metadata.exif.as_deref().filter(|exif| i32::try_from(exif.len()).is_ok()) {
                error = heif_context_add_exif_metadata(
                    self.context.0,
                    handle.0,
                    exif.as_ptr().cast::<c_void>(),
                    exif.len() as i32,
                );
            }
            if let (true, Some(xmp)) =
                (ok(&error), metadata.xmp.as_deref().filter(|xmp| i32::try_from(xmp.len()).is_ok()))
            {
                error = heif_context_add_XMP_metadata(
                    self.context.0,
                    handle.0,
                    xmp.as_ptr().cast::<c_void>(),
                    xmp.len() as i32,
                );
            }
            if ok(&error) && self.count == 0 {
                error = heif_context_set_primary_image(self.context.0, handle.0);
            }
            if ok(&error) { Ok(()) } else { Err(write_error(&error)) }
        }
    }

    /// Codes a complete frame as a still image.
    fn code_still(&mut self, frame: &Frame) -> Result<()> {
        let (Some(state), Target::Whole(image)) = (&self.state, &frame.target) else { return Ok(()) };
        let mut handle = Handle(std::ptr::null_mut());
        // SAFETY: the objects are valid; the library codes the image before it returns.
        let error = unsafe {
            (*state.options.0).image_orientation = frame.orientation;
            heif_context_encode_image(self.context.0, image.0, state.coder.0, state.options.0, &mut handle.0)
        };
        if !ok(&error) || handle.0.is_null() {
            return Err(write_error(&error));
        }
        self.describe(&handle, &frame.metadata)
    }

    /// Codes a complete frame as the next picture of the sequence, which is started with the first.
    fn code_of_sequence(&mut self, frame: &Frame) -> Result<()> {
        let (Some(state), Target::Whole(image)) = (&self.state, &frame.target) else { return Ok(()) };
        // SAFETY: the objects are valid; the library copies the options of the track, and codes the image
        // before it returns.
        unsafe {
            if self.track.is_none() {
                let (Ok(width), Ok(height)) = (u16::try_from(frame.width), u16::try_from(frame.height))
                else {
                    return Err(Error::unsupported(format!(
                        "the pictures of a HEIF sequence are {MAX_SEQUENCE_SIDE} pixels a side at most"
                    )));
                };
                heif_context_set_sequence_timescale(self.context.0, state.timescale);
                // No count is the most there is: for ever
                heif_context_set_number_of_sequence_repetitions(self.context.0, state.repetitions);
                let options = heif_track_options_alloc();
                if options.is_null() {
                    return Err(Error::OutOfMemory("libheif cannot create options".into()));
                }
                heif_track_options_set_timescale(options, state.timescale);
                let mut track = Track(std::ptr::null_mut());
                let error = heif_context_add_visual_sequence_track(
                    self.context.0,
                    width,
                    height,
                    heif_track_type_image_sequence as heif_track_type,
                    options,
                    state.sequence.0,
                    &mut track.0,
                );
                heif_track_options_release(options);
                if !ok(&error) || track.0.is_null() {
                    return Err(write_error(&error));
                }
                self.track = Some(track);
            }
            let Some(track) = &self.track else { return Ok(()) };
            heif_image_set_duration(image.0, frame.duration);
            let error = heif_track_encode_sequence_image(track.0, image.0, state.coder.0, state.sequence.0);
            if ok(&error) { Ok(()) } else { Err(write_error(&error)) }
        }
    }

    /// Codes the tiles of the row of a grid that is filled, all of them or down to a row of the frame.
    fn code_tiles(&self, frame: &mut Frame) -> Result<()> {
        let (Some(state), Target::Grid(grid)) = (&self.state, &mut frame.target) else { return Ok(()) };
        let filled = frame.row % grid.tile_height;
        let tile_row = (frame.row - 1) / grid.tile_height;
        for (column, tile) in (0u32..).zip(&grid.tiles) {
            if filled != 0 {
                // Below the picture, a tile repeats its last row: that costs the fewest bits
                let (plane, stride) = Self::plane(tile, frame.layout)?;
                let row = grid.tile_width as usize * frame.layout.pixel_bytes();
                // SAFETY: the plane has `tile_height` rows of `row` bytes, `stride` bytes apart; the rows
                // copied to lie below the row copied from.
                unsafe {
                    let last = plane.add((filled as usize - 1) * stride);
                    for below in filled as usize..grid.tile_height as usize {
                        std::ptr::copy_nonoverlapping(last, plane.add(below * stride), row);
                    }
                }
            }
            // SAFETY: the objects are valid; the library codes the tile before it returns.
            let error = unsafe {
                heif_context_add_image_tile(
                    self.context.0,
                    grid.handle.0,
                    column,
                    tile_row,
                    tile.0,
                    state.coder.0,
                )
            };
            if !ok(&error) {
                return Err(write_error(&error));
            }
        }
        Ok(())
    }
}

impl Encoder for HeifEncoder {
    fn begin_frame(&mut self, params: &FrameParams, options: &OptionSet) -> Result<()> {
        if self.finished {
            return Err(Error::WrongState("the file is complete"));
        }
        if self.frame.is_some() {
            return Err(Error::WrongState("a frame is being written"));
        }
        if params.width == 0 || params.height == 0 {
            return Err(Error::invalid_argument("a frame has at least one pixel"));
        }
        if self.state.is_none() {
            let state = self.start(params, options)?;
            // The format is checked before the encoder is kept
            Self::layout(&state, params.format)?;
            self.state = Some(state);
        }
        let Some(state) = &self.state else {
            return Err(Error::Internal("the encoder was not created".into()));
        };
        let layout = Self::layout(state, params.format)?;
        let (width, height) = (params.width, params.height);
        let moving = !state.collection && self.count > 0;
        if moving && state.first != (width, height, params.format) {
            return Err(Error::invalid_argument(
                "the frames of a HEIF sequence have one size and one pixel format",
            ));
        }
        let tile_side = match state.tile_side {
            0 if width > GRID_FROM || height > GRID_FROM => TILE_SIDE,
            side => side,
        };
        let grid = tile_side != 0 && (width > tile_side || height > tile_side);
        if moving && (grid || (self.pending.is_none() && self.track.is_none())) {
            return Err(Error::unsupported("a HEIF sequence cannot be made of grids of tiles"));
        }
        if let Some(pending) = self.pending.take() {
            // The frame before this one is not the only one
            self.code_of_sequence(&pending)?;
        }
        let Some(state) = &self.state else {
            return Err(Error::Internal("the encoder was not created".into()));
        };
        let icc = params.metadata.icc.as_deref();
        let orientation = state
            .orientation
            .or_else(|| {
                params.metadata.exif.as_deref().and_then(tiff::orientation).map(heif_orientation::from)
            })
            .unwrap_or(heif_orientation_normal);
        let target = if grid {
            let (columns, rows) = (width.div_ceil(tile_side), height.div_ceil(tile_side));
            let mut handle = Handle(std::ptr::null_mut());
            // SAFETY: the objects are valid; the library creates the picture the tiles are added to.
            let error = unsafe {
                (*state.options.0).image_orientation = orientation;
                heif_context_add_grid_image(
                    self.context.0,
                    width,
                    height,
                    columns,
                    rows,
                    state.options.0,
                    &mut handle.0,
                )
            };
            if !ok(&error) || handle.0.is_null() {
                return Err(write_error(&error));
            }
            let tiles = (0..columns)
                .map(|_| Self::image(state, layout, tile_side, tile_side, icc))
                .collect::<Result<Vec<Image>>>()?;
            Target::Grid(Grid { handle, columns, tile_width: tile_side, tile_height: tile_side, tiles })
        } else {
            Target::Whole(Self::image(state, layout, width, height, icc)?)
        };
        let duration = u64::from(options.u32(FRAME_DURATION)) * u64::from(state.timescale) / 1000;
        self.frame = Some(Frame {
            target,
            layout,
            width,
            height,
            row: 0,
            duration: u32::try_from(duration).unwrap_or(u32::MAX).max(1),
            metadata: Metadata { icc: None, ..params.metadata.clone() },
            orientation,
        });
        Ok(())
    }

    fn write_rows(&mut self, data: &[u8], stride: usize, rows: u32) -> Result<()> {
        let (Some(frame), Some(state)) = (self.frame.as_ref(), self.state.as_ref()) else {
            return Err(Error::WrongState("no frame has been started"));
        };
        if rows == 0 {
            return Ok(());
        }
        let layout = frame.layout;
        let row_bytes = layout.format.row_bytes(frame.width);
        if rows > frame.height - frame.row {
            return Err(Error::invalid_argument("more rows than the frame has"));
        }
        if stride < row_bytes || data.len() < stride * (rows as usize - 1) + row_bytes {
            return Err(Error::invalid_argument("the buffer is smaller than the rows"));
        }
        let (source_pixel, stored_pixel) = (layout.format.bytes_per_pixel(), layout.pixel_bytes());
        let premultiply = state.premultiply;
        // From here on, a frame that cannot be written is given up
        let Some(mut frame) = self.frame.take() else { return Ok(()) };
        for row in data.chunks(stride).take(rows as usize) {
            let row = &row[..row_bytes];
            match &frame.target {
                Target::Whole(image) => {
                    let (plane, plane_stride) = Self::plane(image, layout)?;
                    // SAFETY: the plane has the rows of the frame, `plane_stride` bytes apart, each of at
                    // least the pixels of the frame.
                    let target = unsafe {
                        let start = plane.add(frame.row as usize * plane_stride);
                        std::slice::from_raw_parts_mut(start, frame.width as usize * stored_pixel)
                    };
                    convert(layout, premultiply, row, target);
                }
                Target::Grid(grid) => {
                    let line = (frame.row % grid.tile_height) as usize;
                    for (column, tile) in (0u32..).zip(&grid.tiles) {
                        let left = column * grid.tile_width;
                        let pixels = grid.tile_width.min(frame.width - left) as usize;
                        let (plane, plane_stride) = Self::plane(tile, layout)?;
                        // SAFETY: the plane has the rows of a tile, `plane_stride` bytes apart, each of
                        // the pixels of a tile.
                        let target = unsafe {
                            let start = plane.add(line * plane_stride);
                            std::slice::from_raw_parts_mut(start, grid.tile_width as usize * stored_pixel)
                        };
                        let from = &row[left as usize * source_pixel..][..pixels * source_pixel];
                        let (inside, beside) = target.split_at_mut(pixels * stored_pixel);
                        convert(layout, premultiply, from, inside);
                        // Beside the picture, a tile repeats its last pixel
                        let last = inside[inside.len() - stored_pixel..].to_vec();
                        for pixel in beside.chunks_exact_mut(stored_pixel) {
                            pixel.copy_from_slice(&last);
                        }
                    }
                }
            }
            frame.row += 1;
            let complete = match &frame.target {
                Target::Grid(grid) => frame.row % grid.tile_height == 0 || frame.row == frame.height,
                Target::Whole(_) => false,
            };
            if complete {
                self.code_tiles(&mut frame)?;
            }
        }
        self.frame = Some(frame);
        Ok(())
    }

    fn end_frame(&mut self) -> Result<()> {
        let (Some(frame), Some(state)) = (self.frame.as_ref(), self.state.as_ref()) else {
            return Err(Error::WrongState("no frame has been started"));
        };
        if frame.row != frame.height {
            return Err(Error::WrongState("the frame has rows missing"));
        }
        let collection = state.collection;
        let Some(frame) = self.frame.take() else { return Ok(()) };
        match &frame.target {
            Target::Grid(grid) => {
                debug_assert!(grid.columns as usize == grid.tiles.len());
                self.describe(&grid.handle, &frame.metadata)?;
            }
            Target::Whole(_) if collection => self.code_still(&frame)?,
            Target::Whole(_) if self.track.is_some() => self.code_of_sequence(&frame)?,
            Target::Whole(_) => self.pending = Some(frame),
        }
        self.count += 1;
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if self.finished || self.frame.is_some() || self.count == 0 {
            return Err(Error::WrongState("no frame is ready to be written"));
        }
        if let Some(pending) = self.pending.take() {
            // The only frame there is: a still image
            self.code_still(&pending)?;
        }
        if let (Some(track), Some(state)) = (&self.track, &self.state) {
            // SAFETY: the objects are valid.
            let error = unsafe { heif_track_encode_end_of_sequence(track.0, state.coder.0) };
            if !ok(&error) {
                return Err(write_error(&error));
            }
        }
        let mut writer = heif_writer { writer_api_version: 1, write: Some(write) };
        let mut output = Output { sink: &mut *self.sink, error: None };
        // SAFETY: the context is valid; the writer and what it writes to outlive the call.
        let error = unsafe {
            heif_context_write(self.context.0, &mut writer, std::ptr::from_mut(&mut output).cast::<c_void>())
        };
        if let Some(error) = output.error.take() {
            return Err(Error::StreamWrite(error));
        }
        if !ok(&error) {
            return Err(write_error(&error));
        }
        self.finished = true;
        Ok(())
    }
}
