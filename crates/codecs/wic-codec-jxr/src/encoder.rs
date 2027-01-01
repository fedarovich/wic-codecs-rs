//! The JPEG XR encoder.

use jxr_sys::*;
use wic_codecs_core::tiff::{Directory, EXIF_DIRECTORY, GPS_DIRECTORY, INTEROPERABILITY_DIRECTORY, Value};
use wic_codecs_core::{Encoder, Error, FrameParams, OptionSet, Result, Settings, Sink, try_zeroed};

use crate::glue::{DESCRIPTIONS, describe, description, guid, write_error};
use crate::stream::{Memory, Stream, Writer};

/// The rows of a macroblock: the library takes rows in multiples of it until the last ones.
const MACROBLOCK: usize = 16;

/// About how many bytes of rows are handed to the library at a time.
const BAND_BYTES: usize = 1 << 20;

/// The most pixels a side of an image has.
const MAX_SIDE: u32 = 1 << 28;

/// The quantizers of the luma, the two chromas, and the high-pass band of each, for qualities from 0 to 1 in
/// steps of a tenth: the ones the encoder of the library and that of Windows use.
type Quantizers = [[u8; 6]; 12];

/// For 8-bit channels with subsampled chroma.
const QUANTIZERS_420: Quantizers = [
    [67, 77, 80, 75, 82, 86],
    [58, 67, 71, 63, 74, 78],
    [50, 60, 64, 54, 66, 69],
    [46, 55, 59, 49, 60, 63],
    [41, 48, 53, 43, 52, 56],
    [35, 43, 48, 36, 44, 49],
    [29, 37, 41, 30, 38, 41],
    [22, 29, 33, 22, 29, 33],
    [15, 20, 26, 14, 20, 25],
    [9, 14, 18, 8, 14, 17],
    [4, 6, 7, 3, 5, 5],
    [4, 6, 7, 3, 5, 5],
];

/// For 8-bit channels; the last two rows are for qualities stretched beyond 1.
const QUANTIZERS_8: Quantizers = [
    [67, 93, 98, 71, 98, 104],
    [59, 83, 88, 61, 89, 95],
    [50, 76, 81, 53, 85, 90],
    [46, 71, 77, 47, 79, 85],
    [41, 67, 71, 42, 75, 78],
    [34, 59, 65, 35, 66, 72],
    [30, 54, 60, 29, 60, 66],
    [24, 48, 53, 22, 53, 58],
    [18, 39, 45, 17, 43, 48],
    [13, 34, 38, 11, 35, 38],
    [8, 20, 24, 7, 22, 25],
    [2, 5, 6, 2, 5, 6],
];

/// For 16-bit integer channels.
const QUANTIZERS_16: Quantizers = [
    [197, 203, 210, 202, 207, 213],
    [174, 188, 193, 180, 189, 196],
    [152, 167, 173, 156, 169, 174],
    [135, 152, 157, 137, 153, 158],
    [119, 137, 141, 119, 138, 142],
    [102, 120, 125, 100, 120, 124],
    [82, 98, 104, 79, 98, 103],
    [60, 76, 81, 58, 76, 81],
    [39, 52, 58, 36, 52, 58],
    [16, 27, 33, 14, 27, 33],
    [5, 8, 9, 4, 7, 8],
    [5, 8, 9, 4, 7, 8],
];

/// For half-precision channels.
const QUANTIZERS_16F: Quantizers = [
    [148, 177, 171, 165, 187, 191],
    [133, 155, 153, 147, 172, 181],
    [114, 133, 138, 130, 157, 167],
    [97, 118, 120, 109, 137, 144],
    [76, 98, 103, 85, 115, 121],
    [63, 86, 91, 62, 96, 99],
    [46, 68, 71, 43, 73, 75],
    [29, 48, 52, 27, 48, 51],
    [16, 30, 35, 14, 29, 34],
    [8, 14, 17, 7, 13, 17],
    [3, 5, 7, 3, 5, 6],
    [3, 5, 7, 3, 5, 6],
];

/// For 32-bit channels.
const QUANTIZERS_32: Quantizers = [
    [194, 206, 209, 204, 211, 217],
    [175, 187, 196, 186, 193, 205],
    [157, 170, 177, 167, 180, 190],
    [133, 152, 156, 144, 163, 168],
    [116, 138, 142, 117, 143, 148],
    [98, 120, 123, 96, 123, 126],
    [80, 99, 102, 78, 99, 102],
    [65, 79, 84, 63, 79, 84],
    [48, 61, 67, 45, 60, 66],
    [27, 41, 46, 24, 40, 45],
    [3, 22, 24, 2, 21, 22],
    [3, 22, 24, 2, 21, 22],
];

/// An encoder object of the library.
struct Object(*mut PKImageEncode);

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: the object was created by the library and is released once, through its own function,
        // which closes a stream that has nothing to close.
        unsafe {
            if let Some(release) = self.0.as_ref().and_then(|object| object.Release) {
                release(&mut self.0);
            }
        }
    }
}

/// A frame that is being written.
struct Frame {
    // The object is dropped before the memory it writes the alpha plane to
    object: Object,
    _alpha: Option<Box<Stream<Memory>>>,
    /// Rows that wait for the library, which takes them 16 at a time; they start `offset` bytes in.
    band: Vec<u8>,
    offset: usize,
    row_bytes: usize,
    band_rows: usize,
    filled: usize,
    height: usize,
    row: usize,
    /// The library has been given rows, so it holds a codestream that must be brought to its end.
    started: bool,
    failed: bool,
}

impl Frame {
    /// Hands the rows that wait to the library.
    fn flush(&mut self) -> ERR {
        let last = self.row == self.height;
        // SAFETY: the object is valid and was told that bands follow; the buffer holds the rows, 16 times
        // a whole number of them unless they are the last.
        let code = unsafe {
            match (*self.object.0).WritePixelsBanded {
                Some(write) => write(
                    self.object.0,
                    self.filled as u32,
                    self.band.as_mut_ptr().add(self.offset),
                    self.row_bytes as u32,
                    Bool::from(last),
                ),
                None => WMP_errAbstractMethod as ERR,
            }
        };
        self.started = true;
        self.failed |= code < 0;
        self.filled = 0;
        code
    }

    /// Ends the codestream and writes what the container says about it.
    fn end(&mut self) -> ERR {
        // SAFETY: the object is valid and has been given every row.
        let code = unsafe {
            match (*self.object.0).WritePixelsBandedEnd {
                Some(end) => end(self.object.0),
                None => WMP_errAbstractMethod as ERR,
            }
        };
        self.started = false;
        self.failed |= code < 0;
        code
    }
}

/// An encoder of one JPEG XR image.
pub struct JpegXrEncoder {
    // The frame refers to the stream: it is dropped first
    frame: Option<Frame>,
    /// On the heap: the object of the library keeps its address.
    stream: Box<Stream<Writer>>,
    written: bool,
}

// SAFETY: the encoder owns the sink and the object of the library, which is bound to no thread; it is used
// by one thread at a time.
unsafe impl Send for JpegXrEncoder {}

impl JpegXrEncoder {
    /// Creates an encoder that writes to a sink.
    #[must_use]
    pub fn new(sink: Box<dyn Sink>) -> Self {
        Self { frame: None, stream: Stream::new(Writer { sink, base: 0, discard: false }), written: false }
    }

    /// Gives up a frame that is not complete. The library frees a codestream only when it ends, so one that
    /// was begun is ended with empty rows that go nowhere.
    fn abandon(&mut self) {
        let Some(mut frame) = self.frame.take() else { return };
        if frame.started && !frame.failed {
            self.stream.io.discard = true;
            frame.band.fill(0);
            while frame.row < frame.height && !frame.failed {
                frame.filled = frame.band_rows.min(frame.height - frame.row);
                frame.row += frame.filled;
                frame.flush();
            }
            if !frame.failed {
                frame.end();
            }
        }
        drop(frame);
        self.stream.io.discard = false;
        self.stream.error = None;
    }
}

impl Drop for JpegXrEncoder {
    fn drop(&mut self) {
        self.abandon();
    }
}

/// Blends the rows of a table of quantizers around a quality.
fn quantizers(table: &Quantizers, quality: f32) -> [u8; 6] {
    let scaled = (quality * 10.0).clamp(0.0, 10.999);
    let (row, part) = (scaled as usize, scaled.fract());
    std::array::from_fn(|index| {
        (0.5 + f32::from(table[row][index]) * (1.0 - part)
            + f32::from(table[(row + 1).min(11)][index]) * part) as u8
    })
}

/// Reads the sizes of the tiles along a side, in macroblocks, into the table of the library. Returns the
/// number of divisions when the option is set.
fn tiles(options: &OptionSet, name: &'static str, side: u32, table: &mut [u32]) -> Result<Option<u32>> {
    let invalid = || Error::InvalidOption {
        name,
        message: "up to 4095 sizes from 1 to 65535, separated by commas, are expected".into(),
    };
    let text = options.string(name);
    let mut count = 0;
    let mut total = 0u32;
    for item in text.split(',').map(str::trim).filter(|item| !item.is_empty()) {
        let size = item.parse::<u32>().ok().filter(|size| (1..=65535).contains(size)).ok_or_else(invalid)?;
        // What reaches the end of the side ends the list
        total = total.saturating_add(size);
        if total >= side.div_ceil(MACROBLOCK as u32) {
            break;
        }
        *table.get_mut(count).filter(|_| count < 4095).ok_or_else(invalid)? = size;
        count += 1;
    }
    Ok((!text.trim().is_empty()).then_some(count as u32))
}

/// Makes the parameters of the codestream from the options.
fn parameters(info: &PKPixelInfo, width: u32, height: u32, options: &OptionSet) -> Result<CWMIStrCodecParam> {
    let quality = options.f32_in("ImageQuality", 0.0, 1.0)?;
    let lossless = options.bool("Lossless") || (quality >= 1.0 && !options.bool("UseCodecOptions"));
    let chosen = options.bool("UseCodecOptions") && !lossless;
    let quantizer = options.u8("Quality");
    let alpha_quantizer = options.u8("AlphaQuality");
    if quantizer == 0 || alpha_quantizer == 0 {
        let name = if quantizer == 0 { "Quality" } else { "AlphaQuality" };
        return Err(Error::InvalidOption { name, message: "a quantizer is at least 1".into() });
    }
    let overlap = options.u8_max("Overlap", 2)?;
    let subsampling = options.u8_max("Subsampling", 3)?;
    // SAFETY: the parameters are plain data, and all zeros are the defaults of the library.
    let mut parameters: CWMIStrCodecParam = unsafe { std::mem::zeroed() };
    parameters.bdBitDepth = BD_LONG;
    parameters.bfBitstreamFormat = if options.bool("FrequencyOrder") { FREQUENCY } else { SPATIAL };
    parameters.bProgressiveMode = Bool::from(options.bool("ProgressiveMode"));
    parameters.sbSubband = if lossless { SB_ALL } else { SUBBAND::from(options.u8_max("BandsPresent", 3)?) };
    parameters.uiTrimFlexBits = if lossless { 0 } else { options.u8_max("TrimFlexBits", 15)? };
    // Tiles of 256 pixels a side unless told otherwise, as the encoder of Windows makes them: a region is
    // decoded from the tiles it touches
    let slices = |name: &'static str, side: u32| -> Result<u32> {
        let macroblocks = side.div_ceil(MACROBLOCK as u32);
        let divisions =
            if options.is_set(name) { options.i32_in(name, 0, 4095)? as u32 } else { (side - 1) >> 8 };
        Ok(divisions.min(4095).min(macroblocks - 1))
    };
    parameters.cNumOfSliceMinus1H = slices("HorizontalTileSlices", height)?;
    parameters.cNumOfSliceMinus1V = slices("VerticalTileSlices", width)?;
    if let Some(count) = tiles(options, "TileColumnWidths", width, &mut parameters.uiTileX)? {
        parameters.cNumOfSliceMinus1V = count;
    }
    if let Some(count) = tiles(options, "TileRowHeights", height, &mut parameters.uiTileY)? {
        parameters.cNumOfSliceMinus1H = count;
    }
    parameters.bUseHardTileBoundaries = Bool::from(options.bool("HardTileBoundaries"));
    parameters.bUnscaledArith = Bool::from(options.bool("UnscaledArithmetic"));
    match info.bdBitDepth {
        BD_32F => {
            let bits = options.u8("FloatMantissaBits");
            if !(1..=23).contains(&bits) {
                let message = "1 to 23 bits are expected".into();
                return Err(Error::InvalidOption { name: "FloatMantissaBits", message });
            }
            parameters.nLenMantissaOrShift = bits;
            // The library takes the bias 128 higher, in 8 bits, and 0 as its default of 4
            parameters.nExpBias = (options.i32_in("FloatExponentBias", -127, 127)? + 128) as u8 as i8;
        }
        BD_16 | BD_16S => parameters.nLenMantissaOrShift = options.u8_max("FixedPointShift", 15)?,
        BD_32 | BD_32S => parameters.nLenMantissaOrShift = options.u8_max("FixedPointShift", 31)?,
        _ => {}
    }
    if info.grBit & PK_pixfmtHasAlpha != 0 {
        // 2 is a plane of its own after the image, 3 a channel among the colors
        parameters.uAlphaMode = if options.bool("InterleavedAlpha") { 3 } else { 2 };
        parameters.uiDefaultQPIndexAlpha = alpha_quantizer;
    }

    // Colors are coded as luma and chroma, and only 8-bit integers with the chroma at a lower resolution
    let colors = !matches!(info.cfColorFormat, Y_ONLY | CMYK | NCOMPONENT);
    let small = width < 2 * MACROBLOCK as u32 || height < 2 * MACROBLOCK as u32;
    let subsample = colors && info.cfColorFormat == CF_RGB && info.bdBitDepth == BD_8 && !small;
    let internal = |subsampling: u8| match (info.cfColorFormat, subsampling) {
        (Y_ONLY, _) | (_, 0) if info.cfColorFormat == Y_ONLY || colors => Y_ONLY,
        (CMYK, _) => CMYK,
        (NCOMPONENT, _) => NCOMPONENT,
        (_, 1) if subsample => YUV_420,
        (_, 2) if subsample => YUV_422,
        _ => YUV_444,
    };
    if lossless {
        parameters.cfColorFormat = internal(3);
        parameters.olOverlap = OL_NONE;
        parameters.uiDefaultQPIndex = 1;
    } else if chosen {
        parameters.cfColorFormat = internal(subsampling);
        parameters.olOverlap = OVERLAP::from(if small { overlap.min(1) } else { overlap });
        parameters.uiDefaultQPIndex = quantizer;
        parameters.uiDefaultQPIndexYLP = options.u8("QualityLowPass");
        parameters.uiDefaultQPIndexYHP = options.u8("QualityHighPass");
        parameters.uiDefaultQPIndexU = options.u8("QualityU");
        parameters.uiDefaultQPIndexULP = options.u8("QualityULowPass");
        parameters.uiDefaultQPIndexUHP = options.u8("QualityUHighPass");
        parameters.uiDefaultQPIndexV = options.u8("QualityV");
        parameters.uiDefaultQPIndexVLP = options.u8("QualityVLowPass");
        parameters.uiDefaultQPIndexVHP = options.u8("QualityVHighPass");
    } else {
        // Quality   Subsampling   Overlap
        // below 0.5 4:2:0         two levels
        // from 0.5  4:4:4         one level
        let low = quality < 0.5;
        parameters.cfColorFormat = internal(if low { 1 } else { 3 });
        parameters.olOverlap = if low && !small { OL_TWO } else { OL_ONE };
        if info.bdBitDepth == BD_1 {
            parameters.uiDefaultQPIndex = (8.0 - 5.0 * quality + 0.5) as u8;
        } else {
            let subsampled = matches!(parameters.cfColorFormat, YUV_420 | YUV_422);
            let (table, quality) = match info.bdBitDepth {
                _ if subsampled => (&QUANTIZERS_420, quality),
                // The top of the range of 8-bit channels is stretched over finer quantizers
                BD_8 if quality > 0.8 => (&QUANTIZERS_8, 0.8 + (quality - 0.8) * 1.5),
                BD_8 | BD_5 | BD_565 | BD_10 => (&QUANTIZERS_8, quality),
                BD_16 | BD_16S => (&QUANTIZERS_16, quality),
                BD_16F => (&QUANTIZERS_16F, quality),
                _ => (&QUANTIZERS_32, quality),
            };
            let [luma, blue, red, luma_high, blue_high, red_high] = quantizers(table, quality);
            parameters.uiDefaultQPIndex = luma;
            parameters.uiDefaultQPIndexU = blue;
            parameters.uiDefaultQPIndexV = red;
            parameters.uiDefaultQPIndexYHP = luma_high;
            parameters.uiDefaultQPIndexUHP = blue_high;
            parameters.uiDefaultQPIndexVHP = red_high;
        }
    }
    Ok(parameters)
}

impl Encoder for JpegXrEncoder {
    fn begin_frame(&mut self, params: &FrameParams, options: &OptionSet) -> Result<()> {
        if self.written || self.frame.is_some() {
            return Err(Error::unsupported("a JPEG XR file holds one frame"));
        }
        let (width, height) = (params.width, params.height);
        if width == 0 || height == 0 {
            return Err(Error::invalid_argument("a frame has at least one pixel"));
        }
        if width > MAX_SIDE || height > MAX_SIDE {
            return Err(Error::TooLarge(format!(
                "{width}x{height}: JPEG XR holds at most 2^28 pixels a side"
            )));
        }
        let info = describe(params.format).ok_or(Error::UnsupportedPixelFormat)?;
        let mut parameters = parameters(&info, width, height, options)?;
        let row_bytes = params.format.row_bytes(width);
        if row_bytes > u32::MAX as usize {
            return Err(Error::TooLarge("the rows of the image are too long".into()));
        }
        let band_rows = (BAND_BYTES / row_bytes.max(1) / MACROBLOCK).max(1) * MACROBLOCK;
        let band_rows = band_rows.min((height as usize).next_multiple_of(MACROBLOCK));
        let length =
            row_bytes.checked_mul(band_rows).filter(|length| (*length as u64) < Settings::get().memory_limit);
        let Some(length) = length else {
            return Err(Error::TooLarge("the rows of the image are too long".into()));
        };
        // The library takes a buffer at an address that is a multiple of 128 as one it may treat as its
        // own; the rows are kept at an address that is not
        let band = try_zeroed(length + 128)?;
        let offset = (64usize.wrapping_sub(band.as_ptr() as usize)) % 128;

        // The directories of an EXIF block become directories of the file
        let metadata = &params.metadata;
        let first = metadata.exif.as_deref().and_then(Directory::from_tiff);
        let directory = |tag: u16| {
            let mut directory = first.as_ref()?.directory(tag)?.clone();
            // The library puts the directory in its place, and loses the place of one inside it
            directory.remove(INTEROPERABILITY_DIRECTORY);
            Some(directory.serialize(0)).filter(|bytes| u32::try_from(bytes.len()).is_ok())
        };
        let (exif, gps) = (directory(EXIF_DIRECTORY), directory(GPS_DIRECTORY));
        // The texts of the first directory are entries of the directory of the file
        let texts: Vec<(u16, std::ffi::CString)> = DESCRIPTIONS
            .iter()
            .filter_map(|&tag| {
                let entry = first.as_ref()?.entry(tag)?;
                let Value::Data(text) = &entry.value else { return None };
                let text = text
                    .split(|byte| *byte == 0)
                    .next()
                    .filter(|text| entry.kind == 2 && !text.is_empty())?;
                Some((tag, std::ffi::CString::new(text).ok()?))
            })
            .collect();
        let mut described = DESCRIPTIVEMETADATA::default();
        for (tag, text) in &texts {
            if let Some(place) = description(&mut described, *tag) {
                place.vt = DPKVT_LPSTR;
                place.VT.pszVal = text.as_ptr().cast_mut();
            }
        }
        let size = |bytes: &[u8]| u32::try_from(bytes.len()).ok();

        let sink = &mut self.stream.io;
        sink.base = sink.sink.stream_position().map_err(Error::StreamWrite)?;
        self.stream.error = None;
        let raw = self.stream.raw();
        let alpha = (parameters.uAlphaMode == 2).then(|| Stream::new(Memory::default()));
        let mut frame = Frame {
            object: Object(std::ptr::null_mut()),
            _alpha: alpha,
            band,
            offset,
            row_bytes,
            band_rows,
            filled: 0,
            height: height as usize,
            row: 0,
            started: false,
            failed: false,
        };
        // SAFETY: the streams are on the heap and outlive the object, which is kept in the frame and
        // dropped before them; the calls follow the order the library asks for, and it copies what it is
        // given.
        let code = unsafe {
            if PKImageEncode_Create_WMP(&mut frame.object.0) < 0 || frame.object.0.is_null() {
                return Err(Error::OutOfMemory("jxrlib cannot create an encoder".into()));
            }
            let object = frame.object.0;
            let methods = *object;
            let (
                Some(initialize),
                Some(set_format),
                Some(set_size),
                Some(set_resolution),
                Some(set_profile),
                Some(set_texts),
                Some(begin),
            ) = (
                methods.Initialize,
                methods.SetPixelFormat,
                methods.SetSize,
                methods.SetResolution,
                methods.SetColorContext,
                methods.SetDescriptiveMetadata,
                methods.WritePixelsBandedBegin,
            )
            else {
                return Err(Error::library("jxrlib", "the encoder lacks a method"));
            };
            let mut code =
                initialize(object, raw, (&raw mut parameters).cast(), size_of::<CWMIStrCodecParam>());
            if code >= 0 {
                (*object).WMP.wmiSCP_Alpha.uiDefaultQPIndex = parameters.uiDefaultQPIndexAlpha.max(1);
                code = set_format(object, guid(params.format));
            }
            if code >= 0 {
                code = set_size(object, width as i32, height as i32);
            }
            if code >= 0 {
                code = set_resolution(object, params.dpi.0 as f32, params.dpi.1 as f32);
            }
            if let (true, Some(icc)) = (code >= 0, metadata.icc.as_deref()) {
                if let Some(length) = size(icc).filter(|length| *length > 0) {
                    code = set_profile(object, icc.as_ptr(), length);
                }
            }
            if let (true, Some(xmp)) = (code >= 0, metadata.xmp.as_deref()) {
                if let Some(length) = size(xmp).filter(|length| *length > 0) {
                    code = PKImageEncode_SetXMPMetadata_WMP(object, xmp.as_ptr(), length);
                }
            }
            if let (true, Some(exif)) = (code >= 0, exif.as_deref()) {
                code = PKImageEncode_SetEXIFMetadata_WMP(object, exif.as_ptr(), exif.len() as u32);
            }
            if let (true, Some(gps)) = (code >= 0, gps.as_deref()) {
                code = PKImageEncode_SetGPSInfoMetadata_WMP(object, gps.as_ptr(), gps.len() as u32);
            }
            if code >= 0 && !texts.is_empty() {
                code = set_texts(object, &described);
            }
            if code >= 0 {
                let alpha = frame._alpha.as_mut().map_or(std::ptr::null_mut(), Stream::raw);
                code = begin(object, alpha);
            }
            code
        };
        if code < 0 {
            return Err(write_error(code, self.stream.error.take(), "the encoder cannot be set up"));
        }
        self.frame = Some(frame);
        Ok(())
    }

    fn write_rows(&mut self, data: &[u8], stride: usize, rows: u32) -> Result<()> {
        let Some(frame) = self.frame.as_mut() else {
            return Err(Error::WrongState("no frame has been started"));
        };
        let (rows, row_bytes) = (rows as usize, frame.row_bytes);
        if rows == 0 {
            return Ok(());
        }
        if frame.failed {
            return Err(Error::WrongState("the frame has failed"));
        }
        if rows > frame.height - frame.row {
            return Err(Error::invalid_argument("more rows than the frame has"));
        }
        if stride < row_bytes || data.len() < stride * (rows - 1) + row_bytes {
            return Err(Error::invalid_argument("the buffer is smaller than the rows"));
        }
        for row in data.chunks(stride).take(rows) {
            let start = frame.offset + frame.filled * row_bytes;
            frame.band[start..start + row_bytes].copy_from_slice(&row[..row_bytes]);
            frame.filled += 1;
            frame.row += 1;
            if frame.filled == frame.band_rows || frame.row == frame.height {
                let code = frame.flush();
                if code < 0 {
                    return Err(write_error(code, self.stream.error.take(), "the rows cannot be encoded"));
                }
            }
        }
        Ok(())
    }

    fn end_frame(&mut self) -> Result<()> {
        let Some(frame) = self.frame.as_mut() else {
            return Err(Error::WrongState("no frame has been started"));
        };
        if frame.row != frame.height || frame.failed {
            return Err(Error::WrongState("the frame has rows missing"));
        }
        let code = frame.end();
        self.frame = None;
        if let Some(error) = self.stream.error.take() {
            return Err(Error::StreamWrite(error));
        }
        if code < 0 {
            return Err(write_error(code, None, "the file cannot be finished"));
        }
        self.written = true;
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if !self.written {
            return Err(Error::WrongState("no frame has been written"));
        }
        self.stream.io.sink.flush().map_err(Error::StreamWrite)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantizers_follow_the_quality() {
        assert_eq!(quantizers(&QUANTIZERS_8, 0.0), QUANTIZERS_8[0]);
        assert_eq!(quantizers(&QUANTIZERS_8, 0.5), QUANTIZERS_8[5]);
        assert_eq!(quantizers(&QUANTIZERS_16, 0.95)[0], 11);
        assert_eq!(quantizers(&QUANTIZERS_8, 1.1), QUANTIZERS_8[11]);
        for table in [&QUANTIZERS_420, &QUANTIZERS_8, &QUANTIZERS_16, &QUANTIZERS_16F, &QUANTIZERS_32] {
            let mut last = [255; 6];
            for step in 0..=20 {
                let now = quantizers(table, step as f32 / 20.0);
                assert!(
                    now.iter().zip(&last).all(|(now, last)| now <= last),
                    "{step}: {now:?} after {last:?}"
                );
                last = now;
            }
        }
    }
}
