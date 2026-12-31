//! The JPEG 2000 encoder.

use std::ffi::{CString, c_char};
use std::io::{Seek, Write};

use openjpeg_sys::*;
use wic_codecs_core::convert::scale_from_16;
use wic_codecs_core::{
    Encoder, Error, FrameParams, OptionSet, PixelFormat, Result, Sample, Settings, Sink, try_zeroed,
};

use crate::container::{Colors, Header, finish_codestream, write_header};
use crate::stream::{Codec, Image, Io, Output, Stream};

/// The most pixels an image has to be written as one tile when the tile size is left to the encoder.
const SINGLE_TILE_PIXELS: u64 = 16 << 20;

/// The side of the tiles of a larger image.
const DEFAULT_TILE: u64 = 2048;

/// The most tiles a codestream holds.
const MAX_TILES: u64 = 65535;

/// The most resolution levels the encoder chooses by itself.
const DEFAULT_RESOLUTIONS: u32 = 6;

/// How the pixels of the caller become the samples of the library.
struct Layout {
    /// For each component, the channel of the pixel it is taken from.
    channels: [usize; 4],
    components: usize,
    /// The bytes of a pixel of the caller, and whether its channels have 16 bits.
    pixel: usize,
    wide: bool,
    /// The bits of a sample in the file, and the bytes of one as the library takes it.
    depth: u32,
    sample: usize,
    colors: Colors,
    alpha: bool,
}

fn layout(format: PixelFormat, depth: u32) -> Result<Layout> {
    use PixelFormat as P;
    let (channels, components, colors, alpha) = match format {
        P::Gray8 | P::Gray16 => ([0; 4], 1, Colors::Gray, false),
        P::Bgr24 | P::Bgr32 => ([2, 1, 0, 0], 3, Colors::Rgb, false),
        P::Rgb24 | P::Rgb48 => ([0, 1, 2, 0], 3, Colors::Rgb, false),
        P::Bgra32 => ([2, 1, 0, 3], 4, Colors::Rgb, true),
        P::Rgba32 | P::Rgba64 => ([0, 1, 2, 3], 4, Colors::Rgb, true),
        P::Cmyk32 | P::Cmyk64 => ([0, 1, 2, 3], 4, Colors::Cmyk, false),
        _ => return Err(Error::UnsupportedPixelFormat),
    };
    let wide = format.sample() == Sample::U16;
    let depth = match depth {
        0 if wide => 16,
        0 => 8,
        depth => depth,
    };
    Ok(Layout {
        channels,
        components,
        pixel: format.bytes_per_pixel(),
        wide,
        depth,
        sample: if depth > 8 { 2 } else { 1 },
        colors,
        alpha,
    })
}

/// Parses a list of numbers separated by commas.
fn numbers(options: &OptionSet, name: &'static str) -> Result<Vec<f32>> {
    let text = options.string(name);
    let invalid = |message: &str| Error::InvalidOption { name, message: message.to_owned() };
    let mut list = Vec::new();
    for item in text.split(',').map(str::trim).filter(|item| !item.is_empty()) {
        let number: f32 =
            item.parse().map_err(|_| invalid("a list of numbers separated by commas is expected"))?;
        if !number.is_finite() || number < 0.0 {
            return Err(invalid("the numbers cannot be negative"));
        }
        list.push(number);
    }
    if list.len() > 100 {
        return Err(invalid("a codestream holds at most 100 quality layers"));
    }
    Ok(list)
}

/// Parses a list of precinct sizes: `WxH` separated by commas.
fn precincts(options: &OptionSet) -> Result<Vec<(i32, i32)>> {
    let name = "PrecinctSizes";
    let invalid =
        || Error::InvalidOption { name, message: "sizes as WxH separated by commas are expected".into() };
    let mut list = Vec::new();
    for item in options.string(name).split(',').map(str::trim).filter(|item| !item.is_empty()) {
        let (width, height) = item.split_once(['x', 'X']).ok_or_else(invalid)?;
        let side = |text: &str| text.trim().parse::<i32>().ok().filter(|side| (1..=32768).contains(side));
        list.push((side(width).ok_or_else(invalid)?, side(height).ok_or_else(invalid)?));
    }
    if list.len() > OPJ_J2K_MAXRLVLS as usize {
        return Err(invalid());
    }
    Ok(list)
}

/// The grid of an image: its size and that of its tiles in units of the grid, and the steps of the samples.
#[derive(Copy, Clone)]
struct Grid {
    size: (u64, u64),
    tile: (u64, u64),
    step: (u64, u64),
}

impl Grid {
    /// Returns the samples a tile, or a row of tiles, covers along one axis.
    fn span(size: u64, tile: u64, step: u64, index: u32) -> (usize, usize) {
        let start = u64::from(index) * tile;
        let end = (start + tile).min(size);
        (start.div_ceil(step) as usize, end.div_ceil(step) as usize)
    }

    fn columns(&self, tile: u32) -> (usize, usize) {
        Self::span(self.size.0, self.tile.0, self.step.0, tile)
    }

    fn rows(&self, band: u32) -> (usize, usize) {
        Self::span(self.size.1, self.tile.1, self.step.1, band)
    }

    fn tiles(&self) -> (u64, u64) {
        (self.size.0.div_ceil(self.tile.0), self.size.1.div_ceil(self.tile.1))
    }

    /// Returns how many times the samples of every tile can be halved, along both axes, with samples left:
    /// a level of the wavelet of a tile is the samples of the tile at the multiples of a power of two.
    ///
    /// The library does not write a tile with an empty level right (its wavelet stores a sample for a row
    /// that has none), so the encoder keeps to the levels every tile has.
    fn halvings(&self) -> u32 {
        let axis = |size: u64, tile: u64, step: u64| {
            let mut most = 32;
            for index in 0..size.div_ceil(tile) as u32 {
                let (start, end) = Self::span(size, tile, step, index);
                let mut halvings = 0;
                while halvings < most
                    && (start as u64).div_ceil(2 << halvings) < (end as u64).div_ceil(2 << halvings)
                {
                    halvings += 1;
                }
                most = most.min(if start < end { halvings } else { 0 });
            }
            most
        };
        axis(self.size.0, self.tile.0, self.step.0).min(axis(self.size.1, self.tile.1, self.step.1))
    }
}

/// A frame that is being written.
struct Frame {
    // The codec and the stream are dropped before the image they were set up with
    codec: Codec,
    stream: Stream,
    _image: Image,
    layout: Layout,
    width: usize,
    height: usize,
    grid: Grid,
    tiles_across: u32,
    /// The row of tiles being filled, the next row of the image, and the next tile to write.
    band: u32,
    row: usize,
    tile: u32,
    /// The tiles of the band, one after another, each as the planes of its components.
    planes: Vec<u8>,
    /// Where the header of the codestream box is, in a JP2 file.
    codestream_box: Option<u64>,
}

impl Frame {
    /// Puts a row of the image into the planes of the tiles it crosses.
    fn store(&mut self, row: &[u8]) {
        let (first, end) = self.grid.rows(self.band);
        let (rows, line) = (end - first, self.row - first);
        let layout = &self.layout;
        let (sample, pixel) = (layout.sample, layout.pixel);
        let direct = layout.depth == if layout.wide { 16 } else { 8 };
        for tile in 0..self.tiles_across {
            let (left, right) = self.grid.columns(tile);
            let width = right - left;
            let source = &row[left * pixel..right * pixel];
            let base = left * rows * layout.components * sample;
            for (component, &channel) in layout.channels.iter().take(layout.components).enumerate() {
                let offset = base + (component * rows + line) * width * sample;
                let target = &mut self.planes[offset..offset + width * sample];
                match (direct, layout.wide) {
                    (true, false) => {
                        for (sample, pixel) in target.iter_mut().zip(source.chunks_exact(pixel)) {
                            *sample = pixel[channel];
                        }
                    }
                    (true, true) => {
                        for (sample, pixel) in target.chunks_exact_mut(2).zip(source.chunks_exact(pixel)) {
                            sample.copy_from_slice(&pixel[channel * 2..channel * 2 + 2]);
                        }
                    }
                    (false, wide) => {
                        for (target, pixel) in target.chunks_exact_mut(sample).zip(source.chunks_exact(pixel))
                        {
                            let value = if wide {
                                u16::from_ne_bytes([pixel[channel * 2], pixel[channel * 2 + 1]])
                            } else {
                                u16::from(pixel[channel]) * 257
                            };
                            let value = scale_from_16(value, layout.depth);
                            if sample == 1 {
                                target[0] = value as u8;
                            } else {
                                target.copy_from_slice(&value.to_ne_bytes());
                            }
                        }
                    }
                }
            }
        }
    }

    /// Hands the tiles of the band that is full to the library.
    fn write_band(&mut self) -> bool {
        let (first, end) = self.grid.rows(self.band);
        let rows = end - first;
        for tile in 0..self.tiles_across {
            let (left, right) = self.grid.columns(tile);
            let per_column = rows * self.layout.components * self.layout.sample;
            let data = &mut self.planes[left * per_column..right * per_column];
            // SAFETY: the codec and the stream are valid and the compression has started; the data is that
            // of the next tile, of the size the library computes for it (it checks), which fits in 32 bits
            // (checked when the frame began).
            let written = unsafe {
                opj_write_tile(self.codec.raw, self.tile, data.as_mut_ptr(), data.len() as u32, self.stream.0)
            };
            if written == 0 {
                return false;
            }
            self.tile += 1;
        }
        self.band += 1;
        true
    }
}

/// An encoder of one JPEG 2000 image.
pub struct Jpeg2000Encoder {
    // The frame refers to the output: it is dropped first
    frame: Option<Box<Frame>>,
    /// On the heap: the stream of the library keeps a pointer to it.
    output: Box<Output>,
    written: bool,
}

// SAFETY: the encoder owns the sink and the objects of the library, which are bound to no thread; it is used
// by one thread at a time.
unsafe impl Send for Jpeg2000Encoder {}

impl Jpeg2000Encoder {
    /// Creates an encoder that writes to a sink.
    #[must_use]
    pub fn new(sink: Box<dyn Sink>) -> Self {
        Self { frame: None, output: Box::new(Io { base: 0, error: None, inner: sink }), written: false }
    }

    /// Makes the error of a call of the library that failed.
    fn failure(output: &mut Output, codec: &mut Codec, doing: &str) -> Error {
        match output.error.take() {
            Some(error) => Error::StreamWrite(error),
            None => Error::library("OpenJPEG", codec.message(doing)),
        }
    }
}

impl Encoder for Jpeg2000Encoder {
    fn begin_frame(&mut self, params: &FrameParams, options: &OptionSet) -> Result<()> {
        if self.written || self.frame.is_some() {
            return Err(Error::unsupported("a JPEG 2000 file holds one frame"));
        }
        if params.width == 0 || params.height == 0 {
            return Err(Error::invalid_argument("a frame has at least one pixel"));
        }
        let layout = layout(params.format, options.i32_in("BitDepth", 0, 16)? as u32)?;
        let lossless = options.bool("Lossless");
        let quality = options.f32_in("ImageQuality", 0.0, 1.0)?;
        let jp2 = options.u8_max("Container", 1)? == 0;
        let step =
            (options.i32_in("SubsamplingX", 1, 255)? as u64, options.i32_in("SubsamplingY", 1, 255)? as u64);
        let size = ((u64::from(params.width) - 1) * step.0 + 1, (u64::from(params.height) - 1) * step.1 + 1);
        if size.0 > i32::MAX as u64 || size.1 > i32::MAX as u64 {
            return Err(Error::TooLarge(
                "the grid of a JPEG 2000 image has at most 2^31 - 1 points a side".into(),
            ));
        }

        // The tiles: what is asked for, or one tile for an image of a moderate size and squares for a larger
        // one, so that neither this encoder nor the library holds all of it
        let mut tile = (
            options.i32_in("TileWidth", 0, i32::MAX)? as u64,
            options.i32_in("TileHeight", 0, i32::MAX)? as u64,
        );
        let large = u64::from(params.width) * u64::from(params.height) > SINGLE_TILE_PIXELS;
        let chosen = tile.0 == 0;
        if chosen {
            tile.0 = if large { DEFAULT_TILE * step.0 } else { size.0 };
        }
        if tile.1 == 0 {
            tile.1 = match (chosen, large) {
                (false, _) => tile.0,
                (true, true) => DEFAULT_TILE * step.1,
                (true, false) => size.1,
            };
        }
        let mut grid = Grid { size, tile, step };
        while chosen && grid.tiles().0 * grid.tiles().1 > MAX_TILES {
            grid.tile = (grid.tile.0 * 2, grid.tile.1 * 2);
        }
        let tiles = grid.tiles();
        if tiles.0 * tiles.1 > MAX_TILES {
            return Err(Error::InvalidOption {
                name: "TileWidth",
                message: format!("{} x {} tiles: a codestream holds at most {MAX_TILES}", tiles.0, tiles.1),
            });
        }
        if grid.tile.0 > i32::MAX as u64 || grid.tile.1 > i32::MAX as u64 {
            return Err(Error::TooLarge("the tiles of the image are too large".into()));
        }
        let (columns, rows) = (grid.columns(0), grid.rows(0));
        let per_sample = (layout.components * layout.sample) as u64;
        let tile_bytes = (columns.1 - columns.0) as u64 * (rows.1 - rows.0) as u64 * per_sample;
        let band_bytes = u64::from(params.width) * (rows.1 - rows.0) as u64 * per_sample;
        if tile_bytes > u64::from(u32::MAX) || band_bytes > Settings::get().memory_limit {
            return Err(Error::TooLarge(format!(
                "a row of tiles of {band_bytes} bytes; smaller tiles (TileWidth, TileHeight) take less memory"
            )));
        }

        // A tile is halved at most as many times as its side allows, and as leaves samples in every tile
        let smallest = grid.tile.0.min(grid.tile.1);
        let most = grid.halvings() + 1;
        let resolutions = if options.is_set("NumResolutions") {
            let resolutions = options.i32_in("NumResolutions", 1, 32)?;
            if resolutions as u32 > most {
                return Err(Error::InvalidOption {
                    name: "NumResolutions",
                    message: format!(
                        "the tiles at the edges of the image are too small for more than {most} levels"
                    ),
                });
            }
            resolutions
        } else {
            (smallest.ilog2() + 1).min(DEFAULT_RESOLUTIONS).min(most) as i32
        };
        let block = (options.i32_in("CodeBlockWidth", 4, 1024)?, options.i32_in("CodeBlockHeight", 4, 1024)?);
        if !(block.0 as u32).is_power_of_two()
            || !(block.1 as u32).is_power_of_two()
            || block.0 * block.1 > 4096
        {
            return Err(Error::InvalidOption {
                name: "CodeBlockWidth",
                message: "the sides of a code-block are powers of two from 4 to 1024, with a product of at most 4096"
                    .into(),
            });
        }
        let rates = numbers(options, "CompressionRatios")?;
        let qualities = numbers(options, "QualityLayers")?;
        let precincts = precincts(options)?;
        let transform = options.i32_in("MultiComponentTransform", -1, 1)?;
        let comment = options.string("Comment");
        let comment = if comment.is_empty() {
            None
        } else {
            Some(CString::new(comment).map_err(|_| Error::InvalidOption {
                name: "Comment",
                message: "the comment cannot hold a zero character".into(),
            })?)
        };

        // SAFETY: the parameters are plain data, which the library fills with its defaults.
        let mut parameters: opj_cparameters_t = unsafe {
            let mut parameters = std::mem::zeroed();
            opj_set_default_encoder_parameters(&mut parameters);
            parameters
        };
        parameters.tile_size_on = OPJ_TRUE as OPJ_BOOL;
        (parameters.cp_tdx, parameters.cp_tdy) = (grid.tile.0 as i32, grid.tile.1 as i32);
        (parameters.subsampling_dx, parameters.subsampling_dy) = (step.0 as i32, step.1 as i32);
        parameters.numresolution = resolutions;
        (parameters.cblockw_init, parameters.cblockh_init) = block;
        parameters.mode = options.i32_in("CodeBlockStyle", 0, 63)?;
        parameters.prog_order = OPJ_PROG_ORDER::from(options.u8_max("ProgressionOrder", 4)?);
        parameters.csty = i32::from(options.bool("Sop")) << 1 | i32::from(options.bool("Eph")) << 2;
        if !precincts.is_empty() {
            parameters.csty |= 1;
            parameters.res_spec = precincts.len() as i32;
            for (index, &(width, height)) in precincts.iter().enumerate() {
                (parameters.prcw_init[index], parameters.prch_init[index]) = (width, height);
            }
        }
        parameters.irreversible = i32::from(!lossless);
        if !qualities.is_empty() {
            parameters.cp_fixed_quality = 1;
            parameters.tcp_numlayers = qualities.len() as i32;
            parameters.tcp_distoratio[..qualities.len()].copy_from_slice(&qualities);
        } else if !rates.is_empty() {
            parameters.cp_disto_alloc = 1;
            parameters.tcp_numlayers = rates.len() as i32;
            parameters.tcp_rates[..rates.len()].copy_from_slice(&rates);
        } else if lossless || quality >= 1.0 {
            // One layer with everything the wavelet gives
            parameters.cp_disto_alloc = 1;
            parameters.tcp_numlayers = 1;
            parameters.tcp_rates[0] = 0.0;
        } else {
            parameters.cp_fixed_quality = 1;
            parameters.tcp_numlayers = 1;
            parameters.tcp_distoratio[0] = quality_to_decibels(quality);
        }
        parameters.tcp_mct = match transform {
            _ if layout.components < 3 => 0,
            -1 => c_char::from(layout.colors == Colors::Rgb),
            other => other as c_char,
        };
        let division = options.u8_max("TilePartDivision", 3)?;
        if division > 0 {
            parameters.tp_on = 1;
            parameters.tp_flag = b"RLC"[usize::from(division) - 1] as c_char;
        }
        parameters.rsiz = options.i32_in("Profile", 0, 65535)? as u16;
        parameters.max_comp_size = options.i32_in("MaxComponentSize", 0, i32::MAX)?;
        parameters.max_cs_size = options.i32_in("MaxCodestreamSize", 0, i32::MAX)?;
        parameters.roi_compno = options.i32_in("RoiComponent", -1, layout.components as i32 - 1)?;
        parameters.roi_shift = options.i32_in("RoiShift", 0, 37)?;
        if let Some(comment) = &comment {
            // The library copies the comment while it is set up
            parameters.cp_comment = comment.as_ptr().cast_mut();
        }
        let mut extra = Vec::new();
        for (name, option) in [("Plt", "PLT=YES"), ("Tlm", "TLM=YES")] {
            if options.bool(name) {
                extra.push(CString::new(option).unwrap_or_default());
            }
        }
        if options.is_set("GuardBits") {
            let bits = options.i32_in("GuardBits", 0, 7)?;
            extra.push(CString::new(format!("GUARD_BITS={bits}")).unwrap_or_default());
        }

        let planes = try_zeroed(band_bytes as usize)?;

        // The boxes of a JP2 file come first; the library then writes the codestream as if it were alone
        let sink = &mut *self.output.inner;
        let origin = sink.stream_position().map_err(Error::StreamWrite)?;
        let mut codestream_box = None;
        if jp2 {
            let metadata = &params.metadata;
            let header = Header {
                // The size of the grid, which is that of the image unless the samples are spread over it
                width: size.0 as u32,
                height: size.1 as u32,
                components: layout.components as u16,
                depth: layout.depth as u8,
                colors: layout.colors,
                alpha: layout.alpha,
                icc: metadata.icc.as_deref(),
                dpi: params.dpi,
                exif: metadata.exif.as_deref(),
                xmp: metadata.xmp.as_deref(),
            };
            let position = write_header(sink, &header).map_err(Error::StreamWrite)?;
            codestream_box = Some(origin + position);
        }
        self.output.base = self.output.inner.stream_position().map_err(Error::StreamWrite)?;
        self.output.error = None;

        let color_space = match layout.colors {
            Colors::Gray => OPJ_CLRSPC_GRAY,
            Colors::Rgb => OPJ_CLRSPC_SRGB,
            Colors::Cmyk => OPJ_CLRSPC_CMYK,
        };
        let mut components = [opj_image_cmptparm_t {
            dx: step.0 as u32,
            dy: step.1 as u32,
            w: params.width,
            h: params.height,
            x0: 0,
            y0: 0,
            prec: layout.depth,
            bpp: layout.depth,
            sgnd: 0,
        }; 4];
        // SAFETY: the output is on the heap and outlives the stream, which is kept in the frame, dropped
        // before it; the image, the parameters and the options are valid for the calls that read them, and
        // the image outlives the codec.
        let (codec, stream, image) = unsafe {
            let stream = Stream::output(&raw mut *self.output)?;
            let mut codec = Codec::new(opj_create_compress(OPJ_CODEC_J2K))?;
            let image =
                Image(opj_image_tile_create(layout.components as u32, components.as_mut_ptr(), color_space));
            if image.0.is_null() {
                return Err(Error::OutOfMemory("OpenJPEG cannot create an image".into()));
            }
            ((*image.0).x0, (*image.0).y0) = (0, 0);
            ((*image.0).x1, (*image.0).y1) = (size.0 as u32, size.1 as u32);
            if opj_setup_encoder(codec.raw, &mut parameters, image.0) == 0 {
                return Err(Self::failure(&mut self.output, &mut codec, "the encoder cannot be set up"));
            }
            if !extra.is_empty() {
                let mut list: Vec<*const c_char> = extra.iter().map(|option| option.as_ptr()).collect();
                list.push(std::ptr::null());
                if opj_encoder_set_extra_options(codec.raw, list.as_ptr()) == 0 {
                    return Err(Self::failure(&mut self.output, &mut codec, "an option is refused"));
                }
            }
            let threads = Settings::get().threads;
            if threads > 1 {
                opj_codec_set_threads(codec.raw, threads as i32);
            }
            if opj_start_compress(codec.raw, image.0, stream.0) == 0 {
                return Err(Self::failure(&mut self.output, &mut codec, "the compression cannot be started"));
            }
            (codec, stream, image)
        };
        self.frame = Some(Box::new(Frame {
            codec,
            stream,
            _image: image,
            layout,
            width: params.width as usize,
            height: params.height as usize,
            grid,
            tiles_across: tiles.0 as u32,
            band: 0,
            row: 0,
            tile: 0,
            planes,
            codestream_box,
        }));
        Ok(())
    }

    fn write_rows(&mut self, data: &[u8], stride: usize, rows: u32) -> Result<()> {
        let Some(frame) = self.frame.as_deref_mut() else {
            return Err(Error::WrongState("no frame has been started"));
        };
        let (rows, row_bytes) = (rows as usize, frame.width * frame.layout.pixel);
        if rows == 0 {
            return Ok(());
        }
        if rows > frame.height - frame.row {
            return Err(Error::invalid_argument("more rows than the frame has"));
        }
        if stride < row_bytes || data.len() < stride * (rows - 1) + row_bytes {
            return Err(Error::invalid_argument("the buffer is smaller than the rows"));
        }
        for row in data.chunks(stride).take(rows) {
            frame.store(&row[..row_bytes]);
            frame.row += 1;
            if frame.row == frame.grid.rows(frame.band).1 && !frame.write_band() {
                return Err(Self::failure(&mut self.output, &mut frame.codec, "a tile cannot be written"));
            }
        }
        Ok(())
    }

    fn end_frame(&mut self) -> Result<()> {
        let Some(mut frame) = self.frame.take() else {
            return Err(Error::WrongState("no frame has been started"));
        };
        if frame.row != frame.height {
            return Err(Error::WrongState("the frame has rows missing"));
        }
        // SAFETY: the codec and the stream are valid, and every tile has been written.
        if unsafe { opj_end_compress(frame.codec.raw, frame.stream.0) } == 0 {
            return Err(Self::failure(
                &mut self.output,
                &mut frame.codec,
                "the codestream cannot be finished",
            ));
        }
        let position = frame.codestream_box;
        drop(frame);
        if let Some(error) = self.output.error.take() {
            return Err(Error::StreamWrite(error));
        }
        if let Some(position) = position {
            finish_codestream(&mut *self.output.inner, position).map_err(Error::StreamWrite)?;
        }
        self.written = true;
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if !self.written {
            return Err(Error::WrongState("no frame has been written"));
        }
        self.output.inner.flush().map_err(Error::StreamWrite)
    }
}

/// Maps a quality from 0 to 1 to the signal-to-noise ratio the encoder aims at, in decibels.
fn quality_to_decibels(quality: f32) -> f32 {
    24.0 + 24.0 * quality
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_partition_the_samples() {
        for (size, tile, step) in [(100, 32, 1), (100, 100, 1), (199, 64, 2), (1, 7, 1), (301, 50, 3)] {
            let count = u64::div_ceil(size, tile) as u32;
            let mut next = 0;
            for index in 0..count {
                let (start, end) = Grid::span(size, tile, step, index);
                assert_eq!(start, next);
                assert!(end > start || step > tile, "tile {index} of {size}/{tile}/{step} is empty");
                next = end;
            }
            assert_eq!(next as u64, size.div_ceil(step));
        }
    }
}
