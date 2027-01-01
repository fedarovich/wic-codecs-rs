//! The options of the encoders.
//!
//! Each table lists the properties of the bag `IWICBitmapEncoder::CreateNewFrame` returns for a format. The names
//! WIC defines for its own encoders (`ImageQuality`, `Lossless`, `JpegYCrCbSubsampling`, ...) are used where they
//! fit; everything else is the setting of the library under the name the library gives it, in Pascal case.
//!
//! In many options `-1` (or `0` where the description says so) means "what the library chooses".

use crate::OptionDescriptor as O;

/// The name of the option that holds the time a frame of an animation is shown.
pub const FRAME_DURATION: &str = "FrameDuration";

/// The name of the option that holds the number of times an animation plays.
pub const LOOP_COUNT: &str = "LoopCount";

const FRAME_DURATION_OPTION: O =
    O::u32(FRAME_DURATION, 100, "Time the frame is shown in an animation, in milliseconds.");
const LOOP_COUNT_OPTION: O =
    O::u32(LOOP_COUNT, 0, "Number of times an animation plays, read from the first frame; 0 = forever.");

/// The options of the JPEG encoder (libjpeg-turbo).
pub static JPEG: &[O] = &[
    O::f32("ImageQuality", 0.9, "Quality of lossy compression, 0 to 1."),
    O::u8(
        "JpegYCrCbSubsampling",
        0,
        "Chroma subsampling (0 = default of the encoder: 4:2:0, 1 = 4:2:0, 2 = 4:2:2, 3 = 4:4:4, 4 = 4:4:0, 5 = 4:1:1).",
    ),
    O::bool("SuppressApp0", false, "Leaves out the JFIF APP0 segment."),
    O::bool("Progressive", false, "Progressive JPEG."),
    O::bool(
        "OptimizeCoding",
        false,
        "Computes Huffman tables for the image instead of using the standard ones: smaller files, but the whole image is held in memory.",
    ),
    O::bool("ArithmeticCoding", false, "Arithmetic entropy coding instead of Huffman coding."),
    O::i32("RestartInterval", 0, "MCUs between restart markers; 0 = none."),
    O::i32(
        "RestartInRows",
        0,
        "MCU rows between restart markers; 0 = none. Takes precedence over RestartInterval.",
    ),
    O::i32("SmoothingFactor", 0, "Input smoothing, 0 (off) to 100."),
    O::u8("DctMethod", 0, "Forward DCT (0 = accurate integer, 1 = fast integer, 2 = floating point)."),
    O::bool(
        "ForceBaseline",
        true,
        "Limits quantization values to 8 bits so that the file stays baseline JPEG.",
    ),
    O::bool("Lossless", false, "Lossless JPEG (predictive, ITU-T T.81 process 14)."),
    O::i32("LosslessPredictor", 1, "Predictor of lossless JPEG, 1 to 7."),
    O::i32("LosslessPointTransform", 0, "Point transform of lossless JPEG: low bits dropped, 0 to 15."),
    O::i32(
        "BitDepth",
        0,
        "Sample precision. 0 = 8 for 8-bit pixels and 12 for 16-bit pixels (16 when lossless); lossless JPEG takes 2 to 16.",
    ),
    O::u8(
        "ColorSpace",
        0,
        "Color space of the file (0 = chosen by the encoder: YCbCr for RGB, YCCK for CMYK; 1 = that of the pixels, no transform).",
    ),
    O::bool("WriteAdobeMarker", false, "Writes an Adobe APP14 segment; always written for CMYK."),
];

/// The options of the WebP encoder (libwebp, `WebPConfig` and `WebPAnimEncoderOptions`).
pub static WEBP: &[O] = &[
    O::bool("Lossless", false, "Lossless compression."),
    O::f32(
        "ImageQuality",
        0.75,
        "Quality of lossy compression, 0 to 1. For lossless compression: the effort, 0 (fastest) to 1 (smallest).",
    ),
    O::u8(
        "Preset",
        0,
        "Preset applied before the other options (0 = default, 1 = picture, 2 = photo, 3 = drawing, 4 = icon, 5 = text).",
    ),
    O::i32(
        "LosslessLevel",
        -1,
        "Lossless preset, 0 (fastest) to 9 (smallest): sets Method and ImageQuality for lossless compression; -1 = none.",
    ),
    O::i32("Method", 4, "Quality/speed trade-off, 0 (fast) to 6 (slower, better)."),
    O::u8("ImageHint", 0, "Hint for the kind of image (0 = default, 1 = picture, 2 = photo, 3 = graph)."),
    O::i32(
        "TargetSize",
        0,
        "Target size in bytes; 0 = none. Unless Pass is set, six passes are made to approach it.",
    ),
    O::f32(
        "TargetPsnr",
        0.0,
        "Minimal distortion to achieve, in dB; 0 = none. Takes precedence over TargetSize.",
    ),
    O::i32("Segments", 4, "Maximum number of segments, 1 to 4."),
    O::i32("SnsStrength", 50, "Spatial noise shaping, 0 (off) to 100."),
    O::i32("FilterStrength", 60, "Deblocking filter strength, 0 (off) to 100."),
    O::i32("FilterSharpness", 0, "Deblocking filter sharpness, 0 (off) to 7 (least sharp)."),
    O::i32("FilterType", 1, "Deblocking filter (0 = simple, 1 = strong)."),
    O::bool("AutoFilter", false, "Adjusts the filter strength automatically."),
    O::i32("AlphaCompression", 1, "Compression of the alpha plane (0 = none, 1 = WebP lossless)."),
    O::i32("AlphaFiltering", 1, "Predictive filtering of the alpha plane (0 = none, 1 = fast, 2 = best)."),
    O::i32("AlphaQuality", 100, "Quality of the alpha plane, 0 (smallest) to 100 (lossless)."),
    O::i32("Pass", 1, "Entropy-analysis passes, 1 to 10."),
    O::i32(
        "Preprocessing",
        0,
        "Preprocessing filter, a sum of 1 = segment-smooth, 2 = pseudo-random dithering and 4 = sharp RGB to YUV conversion.",
    ),
    O::i32("Partitions", 0, "log2 of the number of token partitions, 0 to 3."),
    O::i32(
        "PartitionLimit",
        0,
        "Quality degradation allowed to fit the 512k limit of the first partition, 0 to 100.",
    ),
    O::bool(
        "EmulateJpegSize",
        false,
        "Remaps the parameters so that the size matches a JPEG of the same quality.",
    ),
    O::bool("MultiThreaded", true, "Encodes on more than one thread when the Threads setting allows it."),
    O::bool("LowMemory", false, "Uses less memory and more processor time."),
    O::i32(
        "NearLossless",
        100,
        "Near-lossless preprocessing, 0 (most loss) to 100 (off). A value below 100 selects lossless compression.",
    ),
    O::bool("Exact", false, "Keeps the color values of fully transparent pixels."),
    O::bool("UseSharpYuv", false, "Sharp (and slow) RGB to YUV conversion."),
    O::i32("QMin", 0, "Smallest permitted quality factor, 0 to 100."),
    O::i32("QMax", 100, "Largest permitted quality factor, 0 to 100."),
    FRAME_DURATION_OPTION,
    LOOP_COUNT_OPTION,
    O::u32(
        "AnimBackgroundColor",
        0xFFFF_FFFF,
        "Background color of the animation canvas, 0xAARRGGBB; read from the first frame.",
    ),
    O::bool(
        "AnimMinimizeSize",
        false,
        "Tries harder to make the animation small (slow); read from the first frame.",
    ),
    O::i32(
        "AnimKeyframeMin",
        -1,
        "Smallest distance between key frames; -1 = chosen by the library. Read from the first frame.",
    ),
    O::i32(
        "AnimKeyframeMax",
        -1,
        "Largest distance between key frames; -1 = chosen by the library. Read from the first frame.",
    ),
    O::bool(
        "AnimAllowMixed",
        false,
        "Lets each frame be lossy or lossless, whichever is smaller; read from the first frame.",
    ),
];

/// The options of the JPEG XL encoder (libjxl, `JxlEncoderFrameSettings`).
pub static JPEG_XL: &[O] = &[
    O::bool("Lossless", false, "Lossless compression."),
    O::f32(
        "ImageQuality",
        0.9,
        "Quality of lossy compression, 0 to 1; 0.9 is distance 1.0 (visually lossless).",
    ),
    O::f32("Distance", -1.0, "Butteraugli distance, 0 (lossless) to 25; -1 = from ImageQuality."),
    O::f32("AlphaDistance", 0.0, "Distance of the alpha channel; 0 = lossless."),
    O::i32("Effort", 7, "Encoder effort, 1 (lightning) to 10 (glacier)."),
    O::i32("DecodingSpeed", 0, "Decoding speed tier, 0 (best quality) to 4 (fastest decoding)."),
    O::i32("BrotliEffort", -1, "Brotli effort for metadata boxes, 0 to 11; -1 = default."),
    O::i32("BitDepth", 0, "Bits per sample stored in the file; 0 = that of the pixels."),
    O::u8(
        "UseContainer",
        0,
        "ISO BMFF container (0 = when needed for metadata, 1 = always, 2 = never: bare codestream, metadata is dropped).",
    ),
    O::i32("CodestreamLevel", -1, "Codestream level, 5 or 10; -1 = chosen by the encoder."),
    O::u8(
        "ColorEncoding",
        0,
        "Color encoding of the file (0 = chosen by the encoder: XYB when lossy, the original when lossless; 1 = always the original).",
    ),
    O::i32("Resampling", -1, "Resampling of the color channels (1, 2, 4 or 8); -1 = default."),
    O::i32("ExtraChannelResampling", -1, "Resampling of the extra channels (1, 2, 4 or 8); -1 = default."),
    O::f32("PhotonNoise", 0.0, "Adds noise like that of a camera at this ISO value; 0 = none."),
    O::i32("Noise", -1, "Adaptive noise generation (-1 = default, 0 = off, 1 = on)."),
    O::i32("Dots", -1, "Dots generation (-1 = default, 0 = off, 1 = on)."),
    O::i32("Patches", -1, "Patches generation (-1 = default, 0 = off, 1 = on)."),
    O::i32("Epf", -1, "Edge-preserving filter level, 0 to 3; -1 = default."),
    O::i32("Gaborish", -1, "Gaborish filter (-1 = default, 0 = off, 1 = on)."),
    O::i32("Modular", -1, "Modular mode (-1 = chosen by the encoder, 0 = VarDCT, 1 = modular)."),
    O::i32(
        "KeepInvisible",
        -1,
        "Keeps the color of fully transparent pixels (-1 = default, 0 = no, 1 = yes).",
    ),
    O::i32(
        "GroupOrder",
        -1,
        "Order of the groups in the file (-1 = default, 0 = scan line, 1 = from the center).",
    ),
    O::i32("GroupOrderCenterX", -1, "Horizontal center of the center-first group order; -1 = the middle."),
    O::i32("GroupOrderCenterY", -1, "Vertical center of the center-first group order; -1 = the middle."),
    O::i32("Responsive", -1, "Progressive mode for modular encoding (-1 = default, 0 = off, 1 = on)."),
    O::i32(
        "ProgressiveAc",
        -1,
        "Spectral progression of the AC coefficients (-1 = default, 0 = off, 1 = on).",
    ),
    O::i32(
        "QProgressiveAc",
        -1,
        "Quantization progression of the AC coefficients (-1 = default, 0 = off, 1 = on).",
    ),
    O::i32("ProgressiveDc", -1, "Progressive DC levels, 0 to 2; -1 = default."),
    O::f32(
        "ChannelColorsGlobalPercent",
        -1.0,
        "Global channel palette when the colors of a channel use less than this percent of its range; -1 = default.",
    ),
    O::f32(
        "ChannelColorsGroupPercent",
        -1.0,
        "Per-group channel palette threshold in percent; -1 = default.",
    ),
    O::i32(
        "PaletteColors",
        -1,
        "Uses a color palette when the image has at most this many colors; -1 = default.",
    ),
    O::i32("LossyPalette", -1, "Lossy palette (delta palette) mode (-1 = default, 0 = off, 1 = on)."),
    O::i32("ColorTransform", -1, "Color transform (-1 = default, 0 = XYB, 1 = none, 2 = YCbCr)."),
    O::i32("ModularColorSpace", -1, "Reversible color transform of modular encoding, 0 to 41; -1 = default."),
    O::i32(
        "ModularGroupSize",
        -1,
        "Group size of modular encoding (0 = 128, 1 = 256, 2 = 512, 3 = 1024); -1 = default.",
    ),
    O::i32("ModularPredictor", -1, "Predictor of modular encoding, 0 to 15; -1 = default."),
    O::f32(
        "ModularMaTreeLearningPercent",
        -1.0,
        "Fraction of the pixels used to learn the MA trees, in percent; -1 = default.",
    ),
    O::i32(
        "ModularNbPrevChannels",
        -1,
        "Previous channels modular encoding may reference, 0 to 11; -1 = default.",
    ),
    O::i32(
        "Buffering",
        -1,
        "Buffering of the encoder, 0 (all in memory) to 3 (streaming); -1 = chosen by the encoder.",
    ),
    O::i32(
        "UseFullImageHeuristics",
        -1,
        "Uses the heuristics of non-streaming encoding even when streaming (-1 = default, 0 = off, 1 = on).",
    ),
    O::i32(
        "DisablePerceptualHeuristics",
        -1,
        "Turns off perceptual optimizations (-1 = default, 0 = off, 1 = on). On in the first frame, it stores the original colors as ColorEncoding = 1 does.",
    ),
    O::i32(
        "FrameIndexBox",
        -1,
        "Stores an index of the frames, for seeking in an animation (-1 = default, 0 = off, 1 = on).",
    ),
    O::f32(
        "IntensityTarget",
        0.0,
        "Brightness of the brightest pixel in nits, read from the first frame; 0 = chosen by the encoder.",
    ),
    O::bool(
        "CompressBoxes",
        false,
        "Compresses the EXIF and XMP boxes with Brotli; read from the first frame.",
    ),
    FRAME_DURATION_OPTION,
    LOOP_COUNT_OPTION,
    O::str("FrameName", "", "Name stored with the frame."),
];

/// The options of the JPEG 2000 encoder (OpenJPEG, `opj_cparameters_t`).
pub static JPEG_2000: &[O] = &[
    O::bool(
        "Lossless",
        false,
        "Reversible compression (5/3 wavelet), exact unless CompressionRatios or QualityLayers leave part of it out.",
    ),
    O::f32(
        "ImageQuality",
        0.9,
        "Quality of lossy compression, 0 to 1, when Lossless is false and no layers are given: the signal-to-noise ratio aimed at goes from 24 dB to 48 dB, and 1 keeps all the wavelet gives.",
    ),
    O::str(
        "CompressionRatios",
        "",
        "Compression ratio per quality layer, decreasing, separated by commas (\"20,10,1\"; 1 = lossless).",
    ),
    O::str(
        "QualityLayers",
        "",
        "PSNR in dB per quality layer, increasing, separated by commas (\"30,40,50\"; 0 = lossless). Takes precedence over CompressionRatios.",
    ),
    O::u8("Container", 0, "File format (0 = JP2 file, 1 = bare codestream; metadata needs JP2)."),
    O::i32(
        "NumResolutions",
        6,
        "Number of resolution levels (wavelet decompositions + 1), 1 to 32; fewer by default for tiles too small for 6.",
    ),
    O::i32("CodeBlockWidth", 64, "Code-block width, a power of two from 4 to 1024."),
    O::i32(
        "CodeBlockHeight",
        64,
        "Code-block height, a power of two from 4 to 1024; width * height at most 4096.",
    ),
    O::u8("ProgressionOrder", 0, "Progression order (0 = LRCP, 1 = RLCP, 2 = RPCL, 3 = PCRL, 4 = CPRL)."),
    O::i32(
        "TileWidth",
        0,
        "Tile width; 0 = one tile for images up to 16 megapixels, tiles of 2048 otherwise. Tiles bound the memory encoding takes.",
    ),
    O::i32("TileHeight", 0, "Tile height; 0 = as TileWidth."),
    O::str(
        "PrecinctSizes",
        "",
        "Precinct sizes from the highest resolution, as WxH separated by commas (\"256x256,128x128\"); empty = maximal precincts.",
    ),
    O::i32(
        "CodeBlockStyle",
        0,
        "Mode switches as a sum (1 = BYPASS, 2 = RESET, 4 = RESTART, 8 = VSC, 16 = ERTERM, 32 = SEGMARK).",
    ),
    O::bool("Sop", false, "Writes SOP markers before each packet."),
    O::bool("Eph", false, "Writes EPH markers after each packet header."),
    O::i32("MultiComponentTransform", -1, "Multi-component transform (-1 = on for RGB, 0 = off, 1 = on)."),
    O::i32(
        "SubsamplingX",
        1,
        "Horizontal step of the samples on the image grid, 1 to 255; tile sizes are in units of the grid.",
    ),
    O::i32("SubsamplingY", 1, "Vertical step of the samples on the image grid, 1 to 255."),
    O::u8(
        "TilePartDivision",
        0,
        "Division of tiles into tile-parts (0 = none, 1 = by resolution, 2 = by layer, 3 = by component).",
    ),
    O::bool("Tlm", false, "Writes TLM markers (tile-part lengths)."),
    O::bool("Plt", false, "Writes PLT markers (packet lengths)."),
    O::i32("GuardBits", 2, "Guard bits, 0 to 7."),
    O::i32(
        "Profile",
        0,
        "Rsiz capabilities (0 = none, 3 = Cinema 2K, 4 = Cinema 4K, ...: the OPJ_PROFILE_* values).",
    ),
    O::i32(
        "BitDepth",
        0,
        "Bits of a sample in the file, 1 to 16; 0 = those of the pixel format. Samples are scaled to it.",
    ),
    O::i32("RoiComponent", -1, "Component of the region of interest; -1 = none."),
    O::i32("RoiShift", 0, "Upshift of the region of interest, 0 to 37."),
    O::i32("MaxComponentSize", 0, "Most bytes of a component in the codestream; 0 = no limit."),
    O::i32("MaxCodestreamSize", 0, "Most bytes of the codestream; 0 = no limit."),
    O::str("Comment", "", "Comment stored in the codestream; empty = that of the library."),
];

/// The options of the JPEG XR encoder (jxrlib, `CWMIStrCodecParam`), under the names of the Windows encoder.
pub static JPEG_XR: &[O] = &[
    O::f32("ImageQuality", 0.9, "Quality, 0 to 1; 1 is lossless."),
    O::bool("Lossless", false, "Lossless compression."),
    O::bool(
        "UseCodecOptions",
        false,
        "Uses Quality, Overlap and Subsampling below instead of deriving them from ImageQuality.",
    ),
    O::u8("Quality", 1, "Quantization, 1 (lossless) to 255; used with UseCodecOptions."),
    O::u8(
        "Overlap",
        1,
        "Overlap filtering (0 = none, 1 = one level, 2 = two levels); used with UseCodecOptions.",
    ),
    O::u8(
        "Subsampling",
        3,
        "Chroma subsampling (0 = 4:0:0, 1 = 4:2:0, 2 = 4:2:2, 3 = 4:4:4); used with UseCodecOptions.",
    ),
    O::i32(
        "HorizontalTileSlices",
        0,
        "Number of horizontal divisions into tiles, 0 to 4095; when not set, one for every 256 rows.",
    ),
    O::i32(
        "VerticalTileSlices",
        0,
        "Number of vertical divisions into tiles, 0 to 4095; when not set, one for every 256 columns.",
    ),
    O::bool("FrequencyOrder", true, "Orders the file by frequency band (progressive) instead of spatially."),
    O::bool(
        "InterleavedAlpha",
        false,
        "Encodes the alpha channel with the color channels instead of as a separate plane.",
    ),
    O::u8("AlphaQuality", 1, "Quantization of a separate alpha plane, 1 (lossless) to 255."),
    O::u8(
        "BandsPresent",
        0,
        "Frequency bands stored (0 = all, 1 = no flexbits, 2 = no high-pass, 3 = DC only).",
    ),
    O::u8("TrimFlexBits", 0, "Flexbits dropped, 0 to 15."),
    O::bool(
        "ProgressiveMode",
        false,
        "With FrequencyOrder, writes each frequency band of a tile as a packet of its own.",
    ),
    O::u8(
        "QualityLowPass",
        0,
        "Quantization of the low-pass band of the luma; 0 = as Quality. With UseCodecOptions.",
    ),
    O::u8(
        "QualityHighPass",
        0,
        "Quantization of the high-pass band of the luma; 0 = as Quality. With UseCodecOptions.",
    ),
    O::u8("QualityU", 0, "Quantization of the first chroma channel; 0 = as Quality. With UseCodecOptions."),
    O::u8("QualityULowPass", 0, "Quantization of its low-pass band; 0 = as QualityU. With UseCodecOptions."),
    O::u8(
        "QualityUHighPass",
        0,
        "Quantization of its high-pass band; 0 = as QualityU. With UseCodecOptions.",
    ),
    O::u8("QualityV", 0, "Quantization of the second chroma channel; 0 = as Quality. With UseCodecOptions."),
    O::u8("QualityVLowPass", 0, "Quantization of its low-pass band; 0 = as QualityV. With UseCodecOptions."),
    O::u8(
        "QualityVHighPass",
        0,
        "Quantization of its high-pass band; 0 = as QualityV. With UseCodecOptions.",
    ),
    O::str(
        "TileColumnWidths",
        "",
        "Widths of the tile columns in macroblocks of 16 pixels, separated by commas; the last column takes \
         what is left. Instead of VerticalTileSlices.",
    ),
    O::str(
        "TileRowHeights",
        "",
        "Heights of the tile rows in macroblocks of 16 pixels, separated by commas; the last row takes what \
         is left. Instead of HorizontalTileSlices.",
    ),
    O::bool(
        "HardTileBoundaries",
        false,
        "Does not filter across the edges of tiles. The JPEG XR decoder of Windows does not read such files exactly.",
    ),
    O::u8(
        "FloatMantissaBits",
        13,
        "Bits of the mantissa kept of 32-bit float samples, 1 to 23; they are never stored whole.",
    ),
    O::i32("FloatExponentBias", 4, "Exponent bias of 32-bit float samples, -127 to 127."),
    O::u8(
        "FixedPointShift",
        0,
        "Low bits dropped from 16 and 32-bit fixed-point samples, 0 to 31; 0 = none of 16-bit samples and \
         10 of 32-bit ones, which are never stored whole.",
    ),
    O::bool("UnscaledArithmetic", false, "Keeps the library from scaling samples up before the transform."),
];

/// The options of the AVIF encoder (libavif, `avifEncoder`, with libaom).
pub static AVIF: &[O] = &[
    O::bool("Lossless", false, "Lossless compression (4:4:4, identity matrix, quantizer 0)."),
    O::f32("ImageQuality", 0.6, "Quality of the color planes, 0 to 1."),
    O::f32("AlphaQuality", 1.0, "Quality of the alpha plane, 0 to 1; 1 is lossless."),
    O::i32("Speed", 6, "Encoder speed, 0 (slowest, best) to 10 (fastest); -1 = default of the codec."),
    O::u8(
        "ChromaSubsampling",
        0,
        "Chroma subsampling (0 = 4:4:4, 1 = 4:2:2, 2 = 4:2:0, 3 = 4:0:0 monochrome).",
    ),
    O::i32(
        "BitDepth",
        0,
        "Bits per sample: 8, 10 or 12. 0 = 8 for 8-bit pixels; for 16-bit pixels 10, or 12 when lossless.",
    ),
    O::bool("FullRange", true, "Full-range YUV instead of limited (studio) range."),
    O::i32(
        "ColorPrimaries",
        1,
        "CICP color primaries stored in the file (1 = BT.709/sRGB, 2 = unspecified, 9 = BT.2020, 12 = Display P3).",
    ),
    O::i32(
        "TransferCharacteristics",
        13,
        "CICP transfer characteristics (13 = sRGB, 2 = unspecified, 16 = PQ, 18 = HLG).",
    ),
    O::i32(
        "MatrixCoefficients",
        1,
        "CICP matrix coefficients (1 = BT.709, 6 = BT.601, 9 = BT.2020). The AVIF decoder of Windows reads \
         every file as 1, whatever the file says: hence the default.",
    ),
    O::u8(
        "ChromaDownsampling",
        0,
        "RGB to YUV chroma downsampling (0 = automatic, 1 = fastest, 2 = best quality, 3 = average).",
    ),
    O::bool("AutoTiling", true, "Lets the encoder choose the AV1 tiles."),
    O::i32("TileRowsLog2", 0, "log2 of the number of AV1 tile rows, 0 to 6; used when AutoTiling is false."),
    O::i32(
        "TileColsLog2",
        0,
        "log2 of the number of AV1 tile columns, 0 to 6; used when AutoTiling is false.",
    ),
    O::i32(
        "GridCols",
        0,
        "Columns of a grid image, 1 to 256: the image is split into cells that are coded on their own. \
         0 = one, or cells of 4096 pixels at most for an image wider than 8192.",
    ),
    O::i32("GridRows", 0, "Rows of a grid image, 1 to 256; 0 = automatic, as for GridCols."),
    O::bool("PremultiplyAlpha", false, "Stores premultiplied alpha."),
    O::i32("KeyframeInterval", 0, "Largest distance between key frames of an animation; 0 = no limit."),
    O::u32("Timescale", 1000, "Time units per second of an animation; read from the first frame."),
    O::i32("MinQuantizer", 0, "Smallest quantizer of the color planes, 0 (best) to 63."),
    O::i32("MaxQuantizer", 63, "Largest quantizer of the color planes, 0 to 63 (worst)."),
    O::i32("MinQuantizerAlpha", 0, "Smallest quantizer of the alpha plane, 0 (best) to 63."),
    O::i32("MaxQuantizerAlpha", 63, "Largest quantizer of the alpha plane, 0 to 63 (worst)."),
    O::u8(
        "ChromaSamplePosition",
        0,
        "Position of subsampled chroma samples (0 = unknown, 1 = vertical, 2 = colocated).",
    ),
    O::i32("MaxContentLightLevel", 0, "Content light level (MaxCLL) in cd/m2, 0 to 65535; 0 = not stored."),
    O::i32(
        "MaxPicAverageLightLevel",
        0,
        "Frame-average light level (MaxPALL) in cd/m2, 0 to 65535; 0 = not stored.",
    ),
    O::u8("Rotation", 0, "Quarter turns anti-clockwise a reader applies to the image, 0 to 3."),
    O::u8(
        "Mirror",
        0,
        "Mirroring a reader applies after the rotation (0 = none, 1 = top and bottom exchanged, 2 = left and right).",
    ),
    O::str(
        "CodecSpecificOptions",
        "",
        "Options passed to libaom, as key=value separated by semicolons (\"tune=ssim;enable-chroma-deltaq=1\").",
    ),
    FRAME_DURATION_OPTION,
    LOOP_COUNT_OPTION,
];

/// The options of the HEIC encoder (libheif with Kvazaar, libjpeg-turbo and OpenJPEG).
pub static HEIC: &[O] = &[
    O::u8(
        "Compression",
        0,
        "Codec of the pictures (0 = HEVC, 1 = JPEG, 2 = JPEG 2000, 3 = uncompressed). HEVC and JPEG store 8 bits \
         with the chroma at half the resolution.",
    ),
    O::bool(
        "Lossless",
        false,
        "Lossless compression. Exact with JPEG 2000 and without compression; with HEVC exact for gray pixels, \
         since the chroma of colors is stored at half the resolution.",
    ),
    O::f32("ImageQuality", 0.5, "Quality of lossy HEVC and JPEG pictures, 0 to 1."),
    O::u8(
        "ChromaSubsampling",
        0,
        "Chroma subsampling of JPEG 2000 pictures (0 = default of the encoder, 1 = 4:2:0, 2 = 4:2:2, 3 = 4:4:4).",
    ),
    O::i32(
        "BitDepth",
        0,
        "Bits per sample, 8 to 16, of JPEG 2000 and uncompressed pictures; 0 = those of the pixels.",
    ),
    O::bool("PremultiplyAlpha", false, "Stores colors multiplied by alpha, in HEVC and JPEG 2000 pictures."),
    O::bool("SaveAlpha", true, "Stores the alpha channel of pixels that have one."),
    O::i32(
        "ColorPrimaries",
        1,
        "CICP color primaries stored in the file (1 = BT.709/sRGB, 2 = unspecified, 9 = BT.2020, 12 = Display P3).",
    ),
    O::i32(
        "TransferCharacteristics",
        13,
        "CICP transfer characteristics (13 = sRGB, 2 = unspecified, 16 = PQ, 18 = HLG).",
    ),
    O::i32(
        "MatrixCoefficients",
        1,
        "CICP matrix coefficients (1 = BT.709, 6 = BT.601, 9 = BT.2020, 0 = identity). The HEIC decoder of \
         Windows reads every HEVC picture as 1, whatever the file says: hence the default. JPEG compression \
         takes 6 while the option is not set, which is what JPEG decoders assume.",
    ),
    O::bool("FullRange", true, "Full-range YUV instead of limited (studio) range."),
    O::u8(
        "MultiFrameMode",
        0,
        "What several frames become (0 = an image sequence, 1 = a collection of still images).",
    ),
    O::u32("Timescale", 1000, "Time units per second of an image sequence; read from the first frame."),
    O::i32(
        "KeyframeInterval",
        0,
        "Largest distance between the key frames of an image sequence; 0 = the choice of the encoder.",
    ),
    O::u8(
        "GopStructure",
        1,
        "How the pictures of an image sequence refer to each other (0 = not at all, 1 = to earlier ones).",
    ),
    O::u32(
        "TileSize",
        0,
        "Side of the tiles of a grid image, even and at least 64: an image larger than a tile is coded as a grid, \
         tile row by tile row. 0 = tiles of 2048 pixels for images larger than 8192.",
    ),
    O::u8(
        "Orientation",
        0,
        "Orientation a reader applies, as in EXIF (1 = upright ... 8); 0 = that of the EXIF data of the frame.",
    ),
    O::str(
        "EncoderParameters",
        "",
        "Parameters passed to the encoder plugin of libheif, as key=value separated by semicolons (\"chroma=444\").",
    ),
    FRAME_DURATION_OPTION,
    LOOP_COUNT_OPTION,
];
