# WIC Codecs RS

Codecs for the [Windows Imaging Component](https://learn.microsoft.com/windows/win32/wic/-wic-about-windows-imaging-codec)
(WIC), written in Rust on the reference libraries of the formats. Once they are installed, every application
that reads and writes images through WIC (Explorer, Photos, Paint, Office, WPF, WinUI and Direct2D applications,
anything that calls `IWICImagingFactory`) can open and save JPEG XL, AVIF, HEIC, JPEG 2000, WebP, JPEG and
JPEG XR files, and Explorer shows their thumbnails.

- Decoders **and** encoders for every format, with every setting of the underlying libraries as an encoder option.
- Animations and image sequences in the formats that have them (WebP, JPEG XL, AVIF, HEIC).
- High bit depths, floating point, CMYK and alpha wherever the format has them.
- ICC profiles, EXIF and XMP, read and written through the metadata queries of WIC.
- Large images are decoded and encoded in pieces where the format allows it, with a limit on what a codec may
  allocate.
- One DLL per architecture (x86, x64, ARM64) with no dependencies beyond Windows. Installers for one user or for
  the machine, with a choice of formats, and a flavor without HEIC.

## Formats

<!-- generated:formats -->
| Format | Key | File extensions | Built on | Animation | Lossless | Registered by default |
|---|---|---|---|---|---|---|
| JPEG | `Jpeg` | `.jpg` `.jpeg` `.jpe` `.jfif` | libjpeg-turbo | no | yes | no: Windows has a codec |
| WebP | `WebP` | `.webp` | libwebp | yes | yes | yes |
| JPEG XL | `JpegXl` | `.jxl` | libjxl | yes | yes | yes |
| JPEG 2000 | `Jpeg2000` | `.jp2` `.j2k` `.j2c` `.jpc` `.jpf` `.jpx` `.jph` `.jhc` | OpenJPEG | no | yes | yes |
| JPEG XR | `JpegXr` | `.jxr` `.wdp` `.hdp` | jxrlib | no | yes | no: Windows has a codec |
| AVIF | `Avif` | `.avif` `.avifs` | libavif, dav1d, libaom | yes | yes | yes |
| HEIC ¹ | `Heic` | `.heic` `.heif` `.heics` `.heifs` `.hif` | libheif, libde265, Kvazaar | yes | yes | yes |

¹ Not in the flavor without HEIC.
<!-- /generated:formats -->

What the codecs read and write:

- **JPEG**: baseline, extended, progressive, arithmetic-coded and lossless JPEG with 8-bit, 12-bit and (lossless)
  2 to 16-bit samples, in gray, YCbCr/RGB and CMYK/YCCK. Decodes at 1/2, 1/4 and 1/8 of the size without decoding
  the whole picture.
- **WebP**: lossy, lossless and near-lossless, still and animated, with and without alpha.
- **JPEG XL**: lossy and lossless, still and animated, gray or color with or without alpha, with 8-bit, 16-bit,
  half and float samples.
- **JPEG 2000**: JP2 files and bare codestreams with up to 16 bits, in gray, RGB, YCbCr and CMYK, with or without
  alpha. HTJ2K is read and not written. The resolution levels of a file give smaller sizes for less work.
- **JPEG XR**: every pixel format of the library that Windows has too: 8 and 16-bit integers, half and float,
  fixed point, packed 5, 6 and 10-bit channels, black and white, RGBE, CMYK, with or without alpha.
- **AVIF**: still images, grids and image sequences of 8, 10 and 12 bits in any chroma layout, with alpha.
- **HEIC**: the still images, grids, collections and sequences of HEIF files whose pictures are coded as HEVC,
  JPEG, JPEG 2000 or without compression, of 8 to 16 bits, with alpha. The encoder option `Compression` chooses
  between them when writing.

The pixel formats are listed under [Pixel formats](#pixel-formats).

## Install

### Installer

Download the MSI for your system from the [releases](https://github.com/fedarovich/wic-codecs-rs/releases):

| Package | For | Contains |
|---|---|---|
| `WicCodecsRs-<version>-x64.msi` | 64-bit Windows on Intel/AMD | x64 and x86 codecs |
| `WicCodecsRs-<version>-arm64.msi` | Windows on ARM | ARM64, x64 and x86 codecs |
| `WicCodecsRs-<version>-x86.msi` | 32-bit Windows | x86 codec |
| `WicCodecsRs-NoHeic-<version>-<arch>.msi` | the same, without HEIC | |

Each package holds the codec for every kind of program that runs on its system, so 32-bit and emulated
applications see the formats too. A package refuses a system it is not for: the x86 package 64-bit Windows, the
x64 package Windows on ARM.

The installer asks two things:

1. **Who the codecs are installed for**: only you (no administrator rights needed; files go to
   `%LocalAppData%\Apps\WIC Codecs RS`, registration to `HKEY_CURRENT_USER`) or everyone on the machine
   (`Program Files`, `HKEY_LOCAL_MACHINE`).
2. **Which formats to register**: one entry per format in the feature tree. The formats Windows has no codec of
   its own for are selected; JPEG and JPEG XR, which Windows reads and writes itself, can be added.

Run the installer again (or *Change* in *Installed apps*) to add or remove formats later. The flavor with HEIC
and the flavor without replace each other, and a newer version replaces an older one.

Without user interface:

```powershell
msiexec /i WicCodecsRs-27.1.100-x64.msi /qn
```

installs the default formats for the current user. `ALLUSERS=1` installs for all users (from an elevated prompt),
and `ADDLOCAL` selects formats, by feature name: `Codecs` (the DLLs, always needed) and `Format<Key>` per format,
with the keys of the [table of formats](#formats).

```powershell
msiexec /i WicCodecsRs-27.1.100-x64.msi /qn ALLUSERS=1 ADDLOCAL=Codecs,FormatJpegXl,FormatAvif,FormatWebP
```

```powershell
msiexec /i WicCodecsRs-27.1.100-x64.msi /qn ADDLOCAL=ALL
```

Two more properties store [settings](#settings) with the installation: `THREADS` and `MEMORYLIMITMB`. A later
version that replaces the installation keeps them, unless it is given other values.

```powershell
msiexec /i WicCodecsRs-27.1.100-x64.msi /qn THREADS=4 MEMORYLIMITMB=2048
```

Things to know:

- A process that runs elevated ("as administrator") does not see COM classes registered for one user. Install for
  all users if such applications must see the codecs.
- An installation for one user and an installation for all users are independent; neither upgrades or removes
  the other.
- Explorer thumbnails are registered per file extension, and only for an extension nothing else provides
  thumbnails for. The installer never changes a thumbnail handler that belongs to Windows or to another
  application, and removes only what it wrote.
- Applications load codecs when they start: restart them after installing. Explorer caches thumbnails; files it
  has already shown without a thumbnail may keep their icon until the thumbnail cache is cleared (*Disk Cleanup*).
- The installers are not signed.

### Without the installer

The DLL registers itself:

```powershell
regsvr32 WicCodecsRs.dll
```

From an elevated prompt this registers for all users, otherwise for the current user. The formats Windows has no
codec for are registered; the environment variable `WICCODECSRS_FORMATS` chooses others, as a list of keys
separated by `;` or `,`, or `all`:

```powershell
$env:WICCODECSRS_FORMATS = 'JpegXl;Avif;Heic'; regsvr32 WicCodecsRs.dll
```

```powershell
regsvr32 /u WicCodecsRs.dll
```

`regsvr32 /u` removes the registration of every format, for the user and (when elevated) for the machine. Use the
`regsvr32.exe` of the architecture of the DLL (`%WinDir%\SysWOW64\regsvr32.exe` for the x86 DLL on 64-bit
Windows), and register each architecture you need: 64-bit and 32-bit applications have separate registrations.

On Windows on ARM, native and emulated x64 programs share one registration. There the registered file is a small
ARM64X forwarder, `WicCodecsRs.dll`, that hands ARM64 programs `WicCodecsRs_arm64.dll` and x64 programs
`WicCodecsRs_x64.dll`: keep the three files in one folder and register the forwarder. [`cargo xtask dist`](#build)
lays them out like that.

## Use

Nothing in an application changes: it asks WIC for a decoder or an encoder and gets one of these.

```powershell
Add-Type -AssemblyName PresentationCore
$decoder = [Windows.Media.Imaging.BitmapDecoder]::Create([Uri] 'C:\Pictures\photo.jxl', 'None', 'OnLoad')
'{0} x {1}, {2}' -f $decoder.Frames[0].PixelWidth, $decoder.Frames[0].PixelHeight, $decoder.Frames[0].Format
```

In C++, converting a file to lossless JPEG XL with an encoder option:

```cpp
#include <wincodec.h>
#include <wrl/client.h>

using Microsoft::WRL::ComPtr;

// From the table of identifiers below: the container format of JPEG XL, and the vendor of this project.
// Naming the vendor gets the encoder of this project where Windows has an encoder for the format too.
static const GUID ContainerFormatJpegXl =
    { 0xFEC14E3F, 0x427A, 0x4736, { 0xAA, 0xE6, 0x27, 0xED, 0x84, 0xF6, 0x93, 0x22 } };
static const GUID VendorWicCodecsRs =
    { 0x57520000, 0xC462, 0x495D, { 0x95, 0xEB, 0xC7, 0xEB, 0x4D, 0x41, 0x58, 0xAB } };

HRESULT ToJpegXl(IWICImagingFactory* factory, PCWSTR from, PCWSTR to)
{
    ComPtr<IWICBitmapDecoder> decoder;
    ComPtr<IWICBitmapFrameDecode> source;
    ComPtr<IWICStream> stream;
    ComPtr<IWICBitmapEncoder> encoder;
    ComPtr<IWICBitmapFrameEncode> frame;
    ComPtr<IPropertyBag2> options;
    HRESULT hr = factory->CreateDecoderFromFilename(
        from, nullptr, GENERIC_READ, WICDecodeMetadataCacheOnDemand, &decoder);
    if (SUCCEEDED(hr)) hr = decoder->GetFrame(0, &source);
    if (SUCCEEDED(hr)) hr = factory->CreateStream(&stream);
    if (SUCCEEDED(hr)) hr = stream->InitializeFromFilename(to, GENERIC_WRITE);
    if (SUCCEEDED(hr)) hr = factory->CreateEncoder(ContainerFormatJpegXl, &VendorWicCodecsRs, &encoder);
    if (SUCCEEDED(hr)) hr = encoder->Initialize(stream.Get(), WICBitmapEncoderNoCache);
    if (SUCCEEDED(hr)) hr = encoder->CreateNewFrame(&frame, &options);
    if (SUCCEEDED(hr))
    {
        PROPBAG2 option = {};
        option.pstrName = const_cast<LPOLESTR>(L"Lossless");
        VARIANT value;
        VariantInit(&value);
        value.vt = VT_BOOL;
        value.boolVal = VARIANT_TRUE;
        hr = options->Write(1, &option, &value);
    }
    if (SUCCEEDED(hr)) hr = frame->Initialize(options.Get());
    if (SUCCEEDED(hr)) hr = frame->WriteSource(source.Get(), nullptr);
    if (SUCCEEDED(hr)) hr = frame->Commit();
    if (SUCCEEDED(hr)) hr = encoder->Commit();
    return hr;
}
```

What the codecs implement:

| Object | Interfaces |
|---|---|
| decoder | `IWICBitmapDecoder`, `IWICMetadataBlockReader` |
| decoder frame | `IWICBitmapFrameDecode`, `IWICBitmapSourceTransform`, `IWICMetadataBlockReader` |
| encoder | `IWICBitmapEncoder` |
| encoder frame | `IWICBitmapFrameEncode`, `IWICMetadataBlockWriter` |
| encoder options | `IPropertyBag2` |

- **Options.** The property bag `CreateNewFrame` returns lists every option of the format with its default; write
  the ones to change and pass the bag to `IWICBitmapFrameEncode::Initialize`. The bag converts between numeric
  types, so a quality written as `VT_R8` or a flag written as `VT_I4` is taken. The tables are under
  [Encoder options](#encoder-options).
- **Animations.** `GetFrameCount` and `GetFrame` give the frames. The timing is told with the names the WebP
  codec of Windows uses, whatever the format: the metadata query `/ANIM/LoopCount` on the decoder and
  `/ANMF/FrameDuration` (milliseconds) on a frame. An encoder takes one frame after another; the options
  `FrameDuration` of each frame and `LoopCount` of the first give the timing.
- **Metadata.** EXIF and XMP are read with `GetMetadataQueryReader` and written with `GetMetadataQueryWriter`,
  through the metadata handlers of Windows: `/app1/ifd/...` and `/xmp/...` in JPEG, `/ifd/...` and `/xmp/...` in
  every other format. ICC profiles are the color contexts of a frame (`GetColorContexts`, `SetColorContexts`).
- **Smaller sizes.** `IWICBitmapSourceTransform` decodes a frame at a reduced size and in another pixel format
  where the format can do that for less work than a full decode (`GetClosestSize`, `GetClosestPixelFormat`).
  `GetThumbnail` of a frame uses it: it gives the frame reduced to at most 256 pixels on its longer side.
- **Threads.** The objects are free-threaded (`ThreadingModel=Both`); a decoder and its frames may be used from
  several threads.

## Pixel formats

The names are those of WIC, without the `GUID_WICPixelFormat` prefix. A decoder hands a frame out in the format
closest to what the file holds; `IWICBitmapSourceTransform` and `WICConvertBitmapSource` give the others. An
encoder takes the format passed to `SetPixelFormat` when it is in its list and answers with the closest one
otherwise, as WIC encoders do.

<!-- generated:pixel-formats -->
| Format | The decoder hands out | The encoder takes |
|---|---|---|
| JPEG | `24bppBGR`, `24bppRGB`, `32bppBGRA`, `32bppRGBA`, `8bppGray`, `32bppCMYK`, `48bppRGB`, `16bppGray`, `64bppCMYK` | `24bppBGR`, `24bppRGB`, `32bppBGR`, `32bppBGRA`, `32bppRGBA`, `8bppGray`, `32bppCMYK`, `48bppRGB`, `16bppGray`, `64bppCMYK` |
| WebP | `32bppBGRA`, `24bppBGR`, `32bppRGBA`, `24bppRGB`, `32bppPBGRA`, `32bppPRGBA` | `32bppBGRA`, `24bppBGR`, `32bppRGBA`, `24bppRGB`, `32bppBGR` |
| JPEG XL | `32bppBGRA`, `24bppBGR`, `32bppRGBA`, `24bppRGB`, `8bppGray`, `64bppRGBA`, `48bppRGB`, `16bppGray`, `64bppRGBAHalf`, `48bppRGBHalf`, `16bppGrayHalf`, `128bppRGBAFloat`, `96bppRGBFloat`, `32bppGrayFloat` | `32bppBGRA`, `24bppBGR`, `32bppRGBA`, `24bppRGB`, `32bppBGR`, `8bppGray`, `64bppRGBA`, `48bppRGB`, `16bppGray`, `64bppRGBAHalf`, `48bppRGBHalf`, `16bppGrayHalf`, `128bppRGBAFloat`, `96bppRGBFloat`, `32bppGrayFloat` |
| JPEG 2000 | `32bppBGRA`, `24bppBGR`, `32bppRGBA`, `24bppRGB`, `8bppGray`, `64bppRGBA`, `48bppRGB`, `16bppGray`, `32bppCMYK`, `64bppCMYK` | `32bppBGRA`, `24bppBGR`, `32bppRGBA`, `24bppRGB`, `32bppBGR`, `8bppGray`, `64bppRGBA`, `48bppRGB`, `16bppGray`, `32bppCMYK`, `64bppCMYK` |
| JPEG XR | `24bppBGR`, `24bppRGB`, `32bppBGR`, `32bppBGRA`, `32bppPBGRA`, `32bppRGBA`, `32bppPRGBA`, `8bppGray`, `BlackWhite`, `16bppBGR555`, `16bppBGR565`, `32bppBGR101010`, `16bppGray`, `48bppRGB`, `64bppRGBA`, `64bppPRGBA`, `16bppGrayHalf`, `48bppRGBHalf`, `64bppRGBHalf`, `64bppRGBAHalf`, `32bppGrayFloat`, `96bppRGBFloat`, `128bppRGBFloat`, `128bppRGBAFloat`, `128bppPRGBAFloat`, `16bppGrayFixedPoint`, `32bppGrayFixedPoint`, `48bppRGBFixedPoint`, `64bppRGBFixedPoint`, `64bppRGBAFixedPoint`, `96bppRGBFixedPoint`, `128bppRGBFixedPoint`, `128bppRGBAFixedPoint`, `32bppRGBE`, `32bppCMYK`, `64bppCMYK`, `40bppCMYKAlpha`, `80bppCMYKAlpha` | `24bppBGR`, `24bppRGB`, `32bppBGR`, `32bppBGRA`, `32bppPBGRA`, `32bppRGBA`, `32bppPRGBA`, `8bppGray`, `BlackWhite`, `16bppBGR555`, `16bppBGR565`, `32bppBGR101010`, `16bppGray`, `48bppRGB`, `64bppRGBA`, `64bppPRGBA`, `16bppGrayHalf`, `48bppRGBHalf`, `64bppRGBHalf`, `64bppRGBAHalf`, `32bppGrayFloat`, `96bppRGBFloat`, `128bppRGBFloat`, `128bppRGBAFloat`, `128bppPRGBAFloat`, `16bppGrayFixedPoint`, `32bppGrayFixedPoint`, `48bppRGBFixedPoint`, `64bppRGBFixedPoint`, `64bppRGBAFixedPoint`, `96bppRGBFixedPoint`, `128bppRGBFixedPoint`, `128bppRGBAFixedPoint`, `32bppRGBE`, `32bppCMYK`, `64bppCMYK`, `40bppCMYKAlpha`, `80bppCMYKAlpha` |
| AVIF | `32bppBGRA`, `24bppBGR`, `32bppRGBA`, `24bppRGB`, `32bppPBGRA`, `32bppPRGBA`, `8bppGray`, `64bppRGBA`, `48bppRGB`, `64bppPRGBA`, `16bppGray` | `32bppBGRA`, `24bppBGR`, `32bppRGBA`, `24bppRGB`, `32bppBGR`, `32bppPBGRA`, `32bppPRGBA`, `8bppGray`, `64bppRGBA`, `48bppRGB`, `64bppPRGBA`, `16bppGray` |
| HEIC | `32bppBGRA`, `24bppBGR`, `32bppRGBA`, `24bppRGB`, `8bppGray`, `64bppRGBA`, `48bppRGB`, `16bppGray` | `32bppBGRA`, `24bppBGR`, `32bppRGBA`, `24bppRGB`, `32bppBGR`, `8bppGray`, `64bppRGBA`, `48bppRGB`, `16bppGray` |
<!-- /generated:pixel-formats -->

## Encoder options

The names WIC defines for its own encoders (`ImageQuality`, `Lossless`, `JpegYCrCbSubsampling`, ...) are used
where they fit; everything else is the setting of the library under the name the library gives it. In many
options `-1` (or `0` where the description says so) means "what the library chooses".

<!-- generated:options -->
#### JPEG

| Option | Type | Default | Meaning |
|---|---|---|---|
| `ImageQuality` | `VT_R4` | `0.9` | Quality of lossy compression, 0 to 1. |
| `JpegYCrCbSubsampling` | `VT_UI1` | `0` | Chroma subsampling (0 = default of the encoder: 4:2:0, 1 = 4:2:0, 2 = 4:2:2, 3 = 4:4:4, 4 = 4:4:0, 5 = 4:1:1). |
| `SuppressApp0` | `VT_BOOL` | `false` | Leaves out the JFIF APP0 segment. |
| `Progressive` | `VT_BOOL` | `false` | Progressive JPEG. |
| `OptimizeCoding` | `VT_BOOL` | `false` | Computes Huffman tables for the image instead of using the standard ones: smaller files, but the whole image is held in memory. |
| `ArithmeticCoding` | `VT_BOOL` | `false` | Arithmetic entropy coding instead of Huffman coding. |
| `RestartInterval` | `VT_I4` | `0` | MCUs between restart markers; 0 = none. |
| `RestartInRows` | `VT_I4` | `0` | MCU rows between restart markers; 0 = none. Takes precedence over RestartInterval. |
| `SmoothingFactor` | `VT_I4` | `0` | Input smoothing, 0 (off) to 100. |
| `DctMethod` | `VT_UI1` | `0` | Forward DCT (0 = accurate integer, 1 = fast integer, 2 = floating point). |
| `ForceBaseline` | `VT_BOOL` | `true` | Limits quantization values to 8 bits so that the file stays baseline JPEG. |
| `Lossless` | `VT_BOOL` | `false` | Lossless JPEG (predictive, ITU-T T.81 process 14). |
| `LosslessPredictor` | `VT_I4` | `1` | Predictor of lossless JPEG, 1 to 7. |
| `LosslessPointTransform` | `VT_I4` | `0` | Point transform of lossless JPEG: low bits dropped, 0 to 15. |
| `BitDepth` | `VT_I4` | `0` | Sample precision. 0 = 8 for 8-bit pixels and 12 for 16-bit pixels (16 when lossless); lossless JPEG takes 2 to 16. |
| `ColorSpace` | `VT_UI1` | `0` | Color space of the file (0 = chosen by the encoder: YCbCr for RGB, YCCK for CMYK; 1 = that of the pixels, no transform). |
| `WriteAdobeMarker` | `VT_BOOL` | `false` | Writes an Adobe APP14 segment; always written for CMYK. |

#### WebP

| Option | Type | Default | Meaning |
|---|---|---|---|
| `Lossless` | `VT_BOOL` | `false` | Lossless compression. |
| `ImageQuality` | `VT_R4` | `0.75` | Quality of lossy compression, 0 to 1. For lossless compression: the effort, 0 (fastest) to 1 (smallest). |
| `Preset` | `VT_UI1` | `0` | Preset applied before the other options (0 = default, 1 = picture, 2 = photo, 3 = drawing, 4 = icon, 5 = text). |
| `LosslessLevel` | `VT_I4` | `-1` | Lossless preset, 0 (fastest) to 9 (smallest): sets Method and ImageQuality for lossless compression; -1 = none. |
| `Method` | `VT_I4` | `4` | Quality/speed trade-off, 0 (fast) to 6 (slower, better). |
| `ImageHint` | `VT_UI1` | `0` | Hint for the kind of image (0 = default, 1 = picture, 2 = photo, 3 = graph). |
| `TargetSize` | `VT_I4` | `0` | Target size in bytes; 0 = none. Unless Pass is set, six passes are made to approach it. |
| `TargetPsnr` | `VT_R4` | `0` | Minimal distortion to achieve, in dB; 0 = none. Takes precedence over TargetSize. |
| `Segments` | `VT_I4` | `4` | Maximum number of segments, 1 to 4. |
| `SnsStrength` | `VT_I4` | `50` | Spatial noise shaping, 0 (off) to 100. |
| `FilterStrength` | `VT_I4` | `60` | Deblocking filter strength, 0 (off) to 100. |
| `FilterSharpness` | `VT_I4` | `0` | Deblocking filter sharpness, 0 (off) to 7 (least sharp). |
| `FilterType` | `VT_I4` | `1` | Deblocking filter (0 = simple, 1 = strong). |
| `AutoFilter` | `VT_BOOL` | `false` | Adjusts the filter strength automatically. |
| `AlphaCompression` | `VT_I4` | `1` | Compression of the alpha plane (0 = none, 1 = WebP lossless). |
| `AlphaFiltering` | `VT_I4` | `1` | Predictive filtering of the alpha plane (0 = none, 1 = fast, 2 = best). |
| `AlphaQuality` | `VT_I4` | `100` | Quality of the alpha plane, 0 (smallest) to 100 (lossless). |
| `Pass` | `VT_I4` | `1` | Entropy-analysis passes, 1 to 10. |
| `Preprocessing` | `VT_I4` | `0` | Preprocessing filter, a sum of 1 = segment-smooth, 2 = pseudo-random dithering and 4 = sharp RGB to YUV conversion. |
| `Partitions` | `VT_I4` | `0` | log2 of the number of token partitions, 0 to 3. |
| `PartitionLimit` | `VT_I4` | `0` | Quality degradation allowed to fit the 512k limit of the first partition, 0 to 100. |
| `EmulateJpegSize` | `VT_BOOL` | `false` | Remaps the parameters so that the size matches a JPEG of the same quality. |
| `MultiThreaded` | `VT_BOOL` | `true` | Encodes on more than one thread when the Threads setting allows it. |
| `LowMemory` | `VT_BOOL` | `false` | Uses less memory and more processor time. |
| `NearLossless` | `VT_I4` | `100` | Near-lossless preprocessing, 0 (most loss) to 100 (off). A value below 100 selects lossless compression. |
| `Exact` | `VT_BOOL` | `false` | Keeps the color values of fully transparent pixels. |
| `UseSharpYuv` | `VT_BOOL` | `false` | Sharp (and slow) RGB to YUV conversion. |
| `QMin` | `VT_I4` | `0` | Smallest permitted quality factor, 0 to 100. |
| `QMax` | `VT_I4` | `100` | Largest permitted quality factor, 0 to 100. |
| `FrameDuration` | `VT_UI4` | `100` | Time the frame is shown in an animation, in milliseconds. |
| `LoopCount` | `VT_UI4` | `0` | Number of times an animation plays, read from the first frame; 0 = forever. |
| `AnimBackgroundColor` | `VT_UI4` | `4294967295` | Background color of the animation canvas, 0xAARRGGBB; read from the first frame. |
| `AnimMinimizeSize` | `VT_BOOL` | `false` | Tries harder to make the animation small (slow); read from the first frame. |
| `AnimKeyframeMin` | `VT_I4` | `-1` | Smallest distance between key frames; -1 = chosen by the library. Read from the first frame. |
| `AnimKeyframeMax` | `VT_I4` | `-1` | Largest distance between key frames; -1 = chosen by the library. Read from the first frame. |
| `AnimAllowMixed` | `VT_BOOL` | `false` | Lets each frame be lossy or lossless, whichever is smaller; read from the first frame. |

#### JPEG XL

| Option | Type | Default | Meaning |
|---|---|---|---|
| `Lossless` | `VT_BOOL` | `false` | Lossless compression. |
| `ImageQuality` | `VT_R4` | `0.9` | Quality of lossy compression, 0 to 1; 0.9 is distance 1.0 (visually lossless). |
| `Distance` | `VT_R4` | `-1` | Butteraugli distance, 0 (lossless) to 25; -1 = from ImageQuality. |
| `AlphaDistance` | `VT_R4` | `0` | Distance of the alpha channel; 0 = lossless. |
| `Effort` | `VT_I4` | `7` | Encoder effort, 1 (lightning) to 10 (glacier). |
| `DecodingSpeed` | `VT_I4` | `0` | Decoding speed tier, 0 (best quality) to 4 (fastest decoding). |
| `BrotliEffort` | `VT_I4` | `-1` | Brotli effort for metadata boxes, 0 to 11; -1 = default. |
| `BitDepth` | `VT_I4` | `0` | Bits per sample stored in the file; 0 = that of the pixels. |
| `UseContainer` | `VT_UI1` | `0` | ISO BMFF container (0 = when needed for metadata, 1 = always, 2 = never: bare codestream, metadata is dropped). |
| `CodestreamLevel` | `VT_I4` | `-1` | Codestream level, 5 or 10; -1 = chosen by the encoder. |
| `ColorEncoding` | `VT_UI1` | `0` | Color encoding of the file (0 = chosen by the encoder: XYB when lossy, the original when lossless; 1 = always the original). |
| `Resampling` | `VT_I4` | `-1` | Resampling of the color channels (1, 2, 4 or 8); -1 = default. |
| `ExtraChannelResampling` | `VT_I4` | `-1` | Resampling of the extra channels (1, 2, 4 or 8); -1 = default. |
| `PhotonNoise` | `VT_R4` | `0` | Adds noise like that of a camera at this ISO value; 0 = none. |
| `Noise` | `VT_I4` | `-1` | Adaptive noise generation (-1 = default, 0 = off, 1 = on). |
| `Dots` | `VT_I4` | `-1` | Dots generation (-1 = default, 0 = off, 1 = on). |
| `Patches` | `VT_I4` | `-1` | Patches generation (-1 = default, 0 = off, 1 = on). |
| `Epf` | `VT_I4` | `-1` | Edge-preserving filter level, 0 to 3; -1 = default. |
| `Gaborish` | `VT_I4` | `-1` | Gaborish filter (-1 = default, 0 = off, 1 = on). |
| `Modular` | `VT_I4` | `-1` | Modular mode (-1 = chosen by the encoder, 0 = VarDCT, 1 = modular). |
| `KeepInvisible` | `VT_I4` | `-1` | Keeps the color of fully transparent pixels (-1 = default, 0 = no, 1 = yes). |
| `GroupOrder` | `VT_I4` | `-1` | Order of the groups in the file (-1 = default, 0 = scan line, 1 = from the center). |
| `GroupOrderCenterX` | `VT_I4` | `-1` | Horizontal center of the center-first group order; -1 = the middle. |
| `GroupOrderCenterY` | `VT_I4` | `-1` | Vertical center of the center-first group order; -1 = the middle. |
| `Responsive` | `VT_I4` | `-1` | Progressive mode for modular encoding (-1 = default, 0 = off, 1 = on). |
| `ProgressiveAc` | `VT_I4` | `-1` | Spectral progression of the AC coefficients (-1 = default, 0 = off, 1 = on). |
| `QProgressiveAc` | `VT_I4` | `-1` | Quantization progression of the AC coefficients (-1 = default, 0 = off, 1 = on). |
| `ProgressiveDc` | `VT_I4` | `-1` | Progressive DC levels, 0 to 2; -1 = default. |
| `ChannelColorsGlobalPercent` | `VT_R4` | `-1` | Global channel palette when the colors of a channel use less than this percent of its range; -1 = default. |
| `ChannelColorsGroupPercent` | `VT_R4` | `-1` | Per-group channel palette threshold in percent; -1 = default. |
| `PaletteColors` | `VT_I4` | `-1` | Uses a color palette when the image has at most this many colors; -1 = default. |
| `LossyPalette` | `VT_I4` | `-1` | Lossy palette (delta palette) mode (-1 = default, 0 = off, 1 = on). |
| `ColorTransform` | `VT_I4` | `-1` | Color transform (-1 = default, 0 = XYB, 1 = none, 2 = YCbCr). |
| `ModularColorSpace` | `VT_I4` | `-1` | Reversible color transform of modular encoding, 0 to 41; -1 = default. |
| `ModularGroupSize` | `VT_I4` | `-1` | Group size of modular encoding (0 = 128, 1 = 256, 2 = 512, 3 = 1024); -1 = default. |
| `ModularPredictor` | `VT_I4` | `-1` | Predictor of modular encoding, 0 to 15; -1 = default. |
| `ModularMaTreeLearningPercent` | `VT_R4` | `-1` | Fraction of the pixels used to learn the MA trees, in percent; -1 = default. |
| `ModularNbPrevChannels` | `VT_I4` | `-1` | Previous channels modular encoding may reference, 0 to 11; -1 = default. |
| `Buffering` | `VT_I4` | `-1` | Buffering of the encoder, 0 (all in memory) to 3 (streaming); -1 = chosen by the encoder. |
| `UseFullImageHeuristics` | `VT_I4` | `-1` | Uses the heuristics of non-streaming encoding even when streaming (-1 = default, 0 = off, 1 = on). |
| `DisablePerceptualHeuristics` | `VT_I4` | `-1` | Turns off perceptual optimizations (-1 = default, 0 = off, 1 = on). On in the first frame, it stores the original colors as ColorEncoding = 1 does. |
| `FrameIndexBox` | `VT_I4` | `-1` | Stores an index of the frames, for seeking in an animation (-1 = default, 0 = off, 1 = on). |
| `IntensityTarget` | `VT_R4` | `0` | Brightness of the brightest pixel in nits, read from the first frame; 0 = chosen by the encoder. |
| `CompressBoxes` | `VT_BOOL` | `false` | Compresses the EXIF and XMP boxes with Brotli; read from the first frame. |
| `FrameDuration` | `VT_UI4` | `100` | Time the frame is shown in an animation, in milliseconds. |
| `LoopCount` | `VT_UI4` | `0` | Number of times an animation plays, read from the first frame; 0 = forever. |
| `FrameName` | `VT_BSTR` | empty | Name stored with the frame. |

#### JPEG 2000

| Option | Type | Default | Meaning |
|---|---|---|---|
| `Lossless` | `VT_BOOL` | `false` | Reversible compression (5/3 wavelet), exact unless CompressionRatios or QualityLayers leave part of it out. |
| `ImageQuality` | `VT_R4` | `0.9` | Quality of lossy compression, 0 to 1, when Lossless is false and no layers are given: the signal-to-noise ratio aimed at goes from 24 dB to 48 dB, and 1 keeps all the wavelet gives. |
| `CompressionRatios` | `VT_BSTR` | empty | Compression ratio per quality layer, decreasing, separated by commas ("20,10,1"; 1 = lossless). |
| `QualityLayers` | `VT_BSTR` | empty | PSNR in dB per quality layer, increasing, separated by commas ("30,40,50"; 0 = lossless). Takes precedence over CompressionRatios. |
| `Container` | `VT_UI1` | `0` | File format (0 = JP2 file, 1 = bare codestream; metadata needs JP2). |
| `NumResolutions` | `VT_I4` | `6` | Number of resolution levels (wavelet decompositions + 1), 1 to 32; fewer by default for tiles too small for 6. |
| `CodeBlockWidth` | `VT_I4` | `64` | Code-block width, a power of two from 4 to 1024. |
| `CodeBlockHeight` | `VT_I4` | `64` | Code-block height, a power of two from 4 to 1024; width * height at most 4096. |
| `ProgressionOrder` | `VT_UI1` | `0` | Progression order (0 = LRCP, 1 = RLCP, 2 = RPCL, 3 = PCRL, 4 = CPRL). |
| `TileWidth` | `VT_I4` | `0` | Tile width; 0 = one tile for images up to 16 megapixels, tiles of 2048 otherwise. Tiles bound the memory encoding takes. |
| `TileHeight` | `VT_I4` | `0` | Tile height; 0 = as TileWidth. |
| `PrecinctSizes` | `VT_BSTR` | empty | Precinct sizes from the highest resolution, as WxH separated by commas ("256x256,128x128"); empty = maximal precincts. |
| `CodeBlockStyle` | `VT_I4` | `0` | Mode switches as a sum (1 = BYPASS, 2 = RESET, 4 = RESTART, 8 = VSC, 16 = ERTERM, 32 = SEGMARK). |
| `Sop` | `VT_BOOL` | `false` | Writes SOP markers before each packet. |
| `Eph` | `VT_BOOL` | `false` | Writes EPH markers after each packet header. |
| `MultiComponentTransform` | `VT_I4` | `-1` | Multi-component transform (-1 = on for RGB, 0 = off, 1 = on). |
| `SubsamplingX` | `VT_I4` | `1` | Horizontal step of the samples on the image grid, 1 to 255; tile sizes are in units of the grid. |
| `SubsamplingY` | `VT_I4` | `1` | Vertical step of the samples on the image grid, 1 to 255. |
| `TilePartDivision` | `VT_UI1` | `0` | Division of tiles into tile-parts (0 = none, 1 = by resolution, 2 = by layer, 3 = by component). |
| `Tlm` | `VT_BOOL` | `false` | Writes TLM markers (tile-part lengths). |
| `Plt` | `VT_BOOL` | `false` | Writes PLT markers (packet lengths). |
| `GuardBits` | `VT_I4` | `2` | Guard bits, 0 to 7. |
| `Profile` | `VT_I4` | `0` | Rsiz capabilities (0 = none, 3 = Cinema 2K, 4 = Cinema 4K, ...: the OPJ_PROFILE_* values). |
| `BitDepth` | `VT_I4` | `0` | Bits of a sample in the file, 1 to 16; 0 = those of the pixel format. Samples are scaled to it. |
| `RoiComponent` | `VT_I4` | `-1` | Component of the region of interest; -1 = none. |
| `RoiShift` | `VT_I4` | `0` | Upshift of the region of interest, 0 to 37. |
| `MaxComponentSize` | `VT_I4` | `0` | Most bytes of a component in the codestream; 0 = no limit. |
| `MaxCodestreamSize` | `VT_I4` | `0` | Most bytes of the codestream; 0 = no limit. |
| `Comment` | `VT_BSTR` | empty | Comment stored in the codestream; empty = that of the library. |

#### JPEG XR

| Option | Type | Default | Meaning |
|---|---|---|---|
| `ImageQuality` | `VT_R4` | `0.9` | Quality, 0 to 1; 1 is lossless. |
| `Lossless` | `VT_BOOL` | `false` | Lossless compression. |
| `UseCodecOptions` | `VT_BOOL` | `false` | Uses Quality, Overlap and Subsampling below instead of deriving them from ImageQuality. |
| `Quality` | `VT_UI1` | `1` | Quantization, 1 (lossless) to 255; used with UseCodecOptions. |
| `Overlap` | `VT_UI1` | `1` | Overlap filtering (0 = none, 1 = one level, 2 = two levels); used with UseCodecOptions. |
| `Subsampling` | `VT_UI1` | `3` | Chroma subsampling (0 = 4:0:0, 1 = 4:2:0, 2 = 4:2:2, 3 = 4:4:4); used with UseCodecOptions. |
| `HorizontalTileSlices` | `VT_I4` | `0` | Number of horizontal divisions into tiles, 0 to 4095; when not set, one for every 256 rows. |
| `VerticalTileSlices` | `VT_I4` | `0` | Number of vertical divisions into tiles, 0 to 4095; when not set, one for every 256 columns. |
| `FrequencyOrder` | `VT_BOOL` | `true` | Orders the file by frequency band (progressive) instead of spatially. |
| `InterleavedAlpha` | `VT_BOOL` | `false` | Encodes the alpha channel with the color channels instead of as a separate plane. |
| `AlphaQuality` | `VT_UI1` | `1` | Quantization of a separate alpha plane, 1 (lossless) to 255. |
| `BandsPresent` | `VT_UI1` | `0` | Frequency bands stored (0 = all, 1 = no flexbits, 2 = no high-pass, 3 = DC only). |
| `TrimFlexBits` | `VT_UI1` | `0` | Flexbits dropped, 0 to 15. |
| `ProgressiveMode` | `VT_BOOL` | `false` | With FrequencyOrder, writes each frequency band of a tile as a packet of its own. |
| `QualityLowPass` | `VT_UI1` | `0` | Quantization of the low-pass band of the luma; 0 = as Quality. With UseCodecOptions. |
| `QualityHighPass` | `VT_UI1` | `0` | Quantization of the high-pass band of the luma; 0 = as Quality. With UseCodecOptions. |
| `QualityU` | `VT_UI1` | `0` | Quantization of the first chroma channel; 0 = as Quality. With UseCodecOptions. |
| `QualityULowPass` | `VT_UI1` | `0` | Quantization of its low-pass band; 0 = as QualityU. With UseCodecOptions. |
| `QualityUHighPass` | `VT_UI1` | `0` | Quantization of its high-pass band; 0 = as QualityU. With UseCodecOptions. |
| `QualityV` | `VT_UI1` | `0` | Quantization of the second chroma channel; 0 = as Quality. With UseCodecOptions. |
| `QualityVLowPass` | `VT_UI1` | `0` | Quantization of its low-pass band; 0 = as QualityV. With UseCodecOptions. |
| `QualityVHighPass` | `VT_UI1` | `0` | Quantization of its high-pass band; 0 = as QualityV. With UseCodecOptions. |
| `TileColumnWidths` | `VT_BSTR` | empty | Widths of the tile columns in macroblocks of 16 pixels, separated by commas; the last column takes what is left. Instead of VerticalTileSlices. |
| `TileRowHeights` | `VT_BSTR` | empty | Heights of the tile rows in macroblocks of 16 pixels, separated by commas; the last row takes what is left. Instead of HorizontalTileSlices. |
| `HardTileBoundaries` | `VT_BOOL` | `false` | Does not filter across the edges of tiles. The JPEG XR decoder of Windows does not read such files exactly. |
| `FloatMantissaBits` | `VT_UI1` | `13` | Bits of the mantissa kept of 32-bit float samples, 1 to 23; they are never stored whole. |
| `FloatExponentBias` | `VT_I4` | `4` | Exponent bias of 32-bit float samples, -127 to 127. |
| `FixedPointShift` | `VT_UI1` | `0` | Low bits dropped from 16 and 32-bit fixed-point samples, 0 to 31; 0 = none of 16-bit samples and 10 of 32-bit ones, which are never stored whole. |
| `UnscaledArithmetic` | `VT_BOOL` | `false` | Keeps the library from scaling samples up before the transform. |

#### AVIF

| Option | Type | Default | Meaning |
|---|---|---|---|
| `Lossless` | `VT_BOOL` | `false` | Lossless compression (4:4:4, identity matrix, quantizer 0). |
| `ImageQuality` | `VT_R4` | `0.6` | Quality of the color planes, 0 to 1. |
| `AlphaQuality` | `VT_R4` | `1` | Quality of the alpha plane, 0 to 1; 1 is lossless. |
| `Speed` | `VT_I4` | `6` | Encoder speed, 0 (slowest, best) to 10 (fastest); -1 = default of the codec. |
| `ChromaSubsampling` | `VT_UI1` | `0` | Chroma subsampling (0 = 4:4:4, 1 = 4:2:2, 2 = 4:2:0, 3 = 4:0:0 monochrome). |
| `BitDepth` | `VT_I4` | `0` | Bits per sample: 8, 10 or 12. 0 = 8 for 8-bit pixels; for 16-bit pixels 10, or 12 when lossless. |
| `FullRange` | `VT_BOOL` | `true` | Full-range YUV instead of limited (studio) range. |
| `ColorPrimaries` | `VT_I4` | `1` | CICP color primaries stored in the file (1 = BT.709/sRGB, 2 = unspecified, 9 = BT.2020, 12 = Display P3). |
| `TransferCharacteristics` | `VT_I4` | `13` | CICP transfer characteristics (13 = sRGB, 2 = unspecified, 16 = PQ, 18 = HLG). |
| `MatrixCoefficients` | `VT_I4` | `1` | CICP matrix coefficients (1 = BT.709, 6 = BT.601, 9 = BT.2020). The AVIF decoder of Windows reads every file as 1, whatever the file says: hence the default. |
| `ChromaDownsampling` | `VT_UI1` | `0` | RGB to YUV chroma downsampling (0 = automatic, 1 = fastest, 2 = best quality, 3 = average). |
| `AutoTiling` | `VT_BOOL` | `true` | Lets the encoder choose the AV1 tiles. |
| `TileRowsLog2` | `VT_I4` | `0` | log2 of the number of AV1 tile rows, 0 to 6; used when AutoTiling is false. |
| `TileColsLog2` | `VT_I4` | `0` | log2 of the number of AV1 tile columns, 0 to 6; used when AutoTiling is false. |
| `GridCols` | `VT_I4` | `0` | Columns of a grid image, 1 to 256: the image is split into cells that are coded on their own. 0 = one, or cells of 4096 pixels at most for an image wider than 8192. |
| `GridRows` | `VT_I4` | `0` | Rows of a grid image, 1 to 256; 0 = automatic, as for GridCols. |
| `PremultiplyAlpha` | `VT_BOOL` | `false` | Stores premultiplied alpha. |
| `KeyframeInterval` | `VT_I4` | `0` | Largest distance between key frames of an animation; 0 = no limit. |
| `Timescale` | `VT_UI4` | `1000` | Time units per second of an animation; read from the first frame. |
| `MinQuantizer` | `VT_I4` | `0` | Smallest quantizer of the color planes, 0 (best) to 63. |
| `MaxQuantizer` | `VT_I4` | `63` | Largest quantizer of the color planes, 0 to 63 (worst). |
| `MinQuantizerAlpha` | `VT_I4` | `0` | Smallest quantizer of the alpha plane, 0 (best) to 63. |
| `MaxQuantizerAlpha` | `VT_I4` | `63` | Largest quantizer of the alpha plane, 0 to 63 (worst). |
| `ChromaSamplePosition` | `VT_UI1` | `0` | Position of subsampled chroma samples (0 = unknown, 1 = vertical, 2 = colocated). |
| `MaxContentLightLevel` | `VT_I4` | `0` | Content light level (MaxCLL) in cd/m2, 0 to 65535; 0 = not stored. |
| `MaxPicAverageLightLevel` | `VT_I4` | `0` | Frame-average light level (MaxPALL) in cd/m2, 0 to 65535; 0 = not stored. |
| `Rotation` | `VT_UI1` | `0` | Quarter turns anti-clockwise a reader applies to the image, 0 to 3. |
| `Mirror` | `VT_UI1` | `0` | Mirroring a reader applies after the rotation (0 = none, 1 = top and bottom exchanged, 2 = left and right). |
| `CodecSpecificOptions` | `VT_BSTR` | empty | Options passed to libaom, as key=value separated by semicolons ("tune=ssim;enable-chroma-deltaq=1"). |
| `FrameDuration` | `VT_UI4` | `100` | Time the frame is shown in an animation, in milliseconds. |
| `LoopCount` | `VT_UI4` | `0` | Number of times an animation plays, read from the first frame; 0 = forever. |

#### HEIC

| Option | Type | Default | Meaning |
|---|---|---|---|
| `Compression` | `VT_UI1` | `0` | Codec of the pictures (0 = HEVC, 1 = JPEG, 2 = JPEG 2000, 3 = uncompressed). HEVC and JPEG store 8 bits with the chroma at half the resolution. |
| `Lossless` | `VT_BOOL` | `false` | Lossless compression. Exact with JPEG 2000 and without compression; with HEVC exact for gray pixels, since the chroma of colors is stored at half the resolution. |
| `ImageQuality` | `VT_R4` | `0.5` | Quality of lossy HEVC and JPEG pictures, 0 to 1. |
| `ChromaSubsampling` | `VT_UI1` | `0` | Chroma subsampling of JPEG 2000 pictures (0 = default of the encoder, 1 = 4:2:0, 2 = 4:2:2, 3 = 4:4:4). |
| `BitDepth` | `VT_I4` | `0` | Bits per sample, 8 to 16, of JPEG 2000 and uncompressed pictures; 0 = those of the pixels. |
| `PremultiplyAlpha` | `VT_BOOL` | `false` | Stores colors multiplied by alpha, in HEVC and JPEG 2000 pictures. |
| `SaveAlpha` | `VT_BOOL` | `true` | Stores the alpha channel of pixels that have one. |
| `ColorPrimaries` | `VT_I4` | `1` | CICP color primaries stored in the file (1 = BT.709/sRGB, 2 = unspecified, 9 = BT.2020, 12 = Display P3). |
| `TransferCharacteristics` | `VT_I4` | `13` | CICP transfer characteristics (13 = sRGB, 2 = unspecified, 16 = PQ, 18 = HLG). |
| `MatrixCoefficients` | `VT_I4` | `1` | CICP matrix coefficients (1 = BT.709, 6 = BT.601, 9 = BT.2020, 0 = identity). The HEIC decoder of Windows reads every HEVC picture as 1, whatever the file says: hence the default. JPEG compression takes 6 while the option is not set, which is what JPEG decoders assume. |
| `FullRange` | `VT_BOOL` | `true` | Full-range YUV instead of limited (studio) range. |
| `MultiFrameMode` | `VT_UI1` | `0` | What several frames become (0 = an image sequence, 1 = a collection of still images). |
| `Timescale` | `VT_UI4` | `1000` | Time units per second of an image sequence; read from the first frame. |
| `KeyframeInterval` | `VT_I4` | `0` | Largest distance between the key frames of an image sequence; 0 = the choice of the encoder. |
| `GopStructure` | `VT_UI1` | `1` | How the pictures of an image sequence refer to each other (0 = not at all, 1 = to earlier ones). |
| `TileSize` | `VT_UI4` | `0` | Side of the tiles of a grid image, even and at least 64: an image larger than a tile is coded as a grid, tile row by tile row. 0 = tiles of 2048 pixels for images larger than 8192. |
| `Orientation` | `VT_UI1` | `0` | Orientation a reader applies, as in EXIF (1 = upright ... 8); 0 = that of the EXIF data of the frame. |
| `EncoderParameters` | `VT_BSTR` | empty | Parameters passed to the encoder plugin of libheif, as key=value separated by semicolons ("chroma=444"). |
| `FrameDuration` | `VT_UI4` | `100` | Time the frame is shown in an animation, in milliseconds. |
| `LoopCount` | `VT_UI4` | `0` | Number of times an animation plays, read from the first frame; 0 = forever. |
<!-- /generated:options -->

## Identifiers

Every GUID of the project ends in `-C462-495D-95EB-C7EB4D4158AB`. A container format "of WIC" is the GUID
`wincodec.h` defines for the format, which the codec of Windows for that format uses too.

<!-- generated:identifiers -->
| What | GUID |
|---|---|
| Vendor (`Vendor` of every codec) | `{57520000-C462-495D-95EB-C7EB4D4158AB}` |
| Upgrade code of the installers | `{5752EE00-C462-495D-95EB-C7EB4D4158AB}` |
| ETW provider `WicCodecsRs` | `{5752FF00-C462-495D-95EB-C7EB4D4158AB}` |

| Format | Decoder CLSID | Encoder CLSID | Container format |
|---|---|---|---|
| JPEG | `{57520101-C462-495D-95EB-C7EB4D4158AB}` | `{57520201-C462-495D-95EB-C7EB4D4158AB}` | `{19E4A5AA-5662-4FC5-A0C0-1758028E1057}` (of WIC) |
| WebP | `{57520102-C462-495D-95EB-C7EB4D4158AB}` | `{57520202-C462-495D-95EB-C7EB4D4158AB}` | `{E094B0E2-67F2-45B3-B0EA-115337CA7CF3}` (of WIC) |
| JPEG XL | `{57520103-C462-495D-95EB-C7EB4D4158AB}` | `{57520203-C462-495D-95EB-C7EB4D4158AB}` | `{FEC14E3F-427A-4736-AAE6-27ED84F69322}` (of WIC) |
| JPEG 2000 | `{57520104-C462-495D-95EB-C7EB4D4158AB}` | `{57520204-C462-495D-95EB-C7EB4D4158AB}` | `{57520304-C462-495D-95EB-C7EB4D4158AB}` |
| JPEG XR | `{57520105-C462-495D-95EB-C7EB4D4158AB}` | `{57520205-C462-495D-95EB-C7EB4D4158AB}` | `{57A37CAA-367A-4540-916B-F183C5093A4B}` (of WIC) |
| AVIF | `{57520106-C462-495D-95EB-C7EB4D4158AB}` | `{57520206-C462-495D-95EB-C7EB4D4158AB}` | `{57520306-C462-495D-95EB-C7EB4D4158AB}` |
| HEIC | `{57520107-C462-495D-95EB-C7EB4D4158AB}` | `{57520207-C462-495D-95EB-C7EB4D4158AB}` | `{E1E62521-6787-405B-A339-500715B5763F}` (of WIC) |
<!-- /generated:identifiers -->

## Settings

Two settings apply to every codec in a process. They are read once, when the first codec is created: from the
environment, else from the registry value of the user, else from that of the machine.

| Setting | Environment variable | Registry value | Installer property | Default |
|---|---|---|---|---|
| Threads one image may use | `WICCODECSRS_THREADS` | `Threads` | `THREADS` | one per two logical processors, at most 8 |
| Memory limit, in MiB | `WICCODECSRS_MEMORY_LIMIT_MB` | `MemoryLimitMB` | `MEMORYLIMITMB` | half of the physical memory; at most 1024 in a 32-bit process |

The registry values are numbers (`REG_DWORD`, or `REG_SZ`) under `HKEY_CURRENT_USER\Software\WicCodecsRs` and
`HKEY_LOCAL_MACHINE\Software\WicCodecsRs`. 32-bit programs read the same keys as 64-bit ones, not the ones under
`WOW6432Node`.

- **Threads.** The libraries decode and encode one image on several threads. The default stops at 8 because the
  formats gain little beyond it and the codecs run inside programs that often open several images at a time. A
  small image gets fewer threads than the setting allows: starting the threads of a library takes longer than
  decoding it on one.
- **Memory limit.** The most the codecs allocate for the pixels of one image. An image that needs more is refused
  with `E_OUTOFMEMORY` before anything is allocated, which is how a damaged or hostile file that claims an
  enormous size fails instead of taking the process down.

## Memory and large images

The codecs read a file through the stream of the application and never load it whole, except WebP, whose library
decodes from memory. How much of the pixels a codec holds depends on the format:

| Format | Decoding | Encoding |
|---|---|---|
| JPEG | row by row: the same memory at any size; the library holds a progressive file as its coefficients, two bytes a sample | row by row |
| JPEG 2000 | a strip or the tiles a request touches | a row of tiles at a time (set `TileWidth` and `TileHeight`) |
| JPEG XR | the region and size asked for | bands of 16 rows |
| JPEG XL | the library holds the frame | in groups, through the chunked interface of the library |
| WebP | the library holds the frame | the library holds the frame |
| AVIF | the library holds the frame; grids cell by cell | the library holds the frame; very large images are split into a grid |
| HEIC | only the tiles a request touches, once an image is large | a grid, one row of tiles at a time |

A whole-frame `CopyPixels` decodes straight into the buffer of the caller. Reading a frame in bands from top to
bottom keeps the state of the decoder between the calls. A test (`large.rs`) encodes and decodes images of up
to 16384 x 16384 pixels and fails when a codec takes more memory than its format should need.

## Color

The decoders hand pixels out as the file stores them and give the ICC profile of the file as a color context;
they do not convert between color spaces. The encoders store the profile they are given.

AVIF and HEIC files say how their YCbCr samples turn into RGB (`MatrixCoefficients`). The decoders of Windows for
both formats do not go by what the file says and use BT.709 for every picture: a file written with the BT.601
matrix, as many encoders do by default, is shown with slightly wrong colors by Windows itself (about 30 dB from
the picture where a right reading gives 40), and right by decoders that go by the file, as the ones of this
project do. That is why the encoders of this project write BT.709 (`MatrixCoefficients` = 1) unless told
otherwise: such a file is read the same by everything. JPEG pictures in HEIF files stay BT.601, which is what
everything that reads JPEG takes them for.

## When Windows has a codec too

When two decoders recognize a file, WIC asks each what it can do with that file (`QueryCapability`) and keeps the
one that answers the most; only between equal answers does the vendor an application prefers decide. The decoders
of this project declare everything they do: they decode every frame, enumerate metadata and give a thumbnail of
each frame. So **a format you register is decoded by this project**, with one exception. Observed on Windows 11
(build 26300, on ARM, with the HEIF, HEVC, AV1 and WebP extensions of the Microsoft Store), from ARM64, x64 and
x86 programs, with every format registered:

| File | Application without a preference | Application that prefers Microsoft (WPF does) |
|---|---|---|
| JPEG, JPEG XR, WebP, JPEG XL, JPEG 2000 | this project | this project |
| AVIF, HEIC | this project | HEIF Image Extension of Windows, where installed |

- JPEG and JPEG XR are not registered unless you select them: Windows reads and writes them itself, and its
  decoders are the ones applications have been tested with. Select them for what the codecs of Windows do not do:
  12-bit, lossless and arithmetic-coded JPEG, CMYK with every application, the encoder options.
- Deselect a format in the installer to keep the decoder of Windows for it.

Encoders are chosen differently: an application names a container format and may name a vendor, and WIC does not
ask the encoders anything. Observed on the same system:

| Format | Application that names no vendor | Application that names the vendor of this project |
|---|---|---|
| WebP, JPEG 2000, AVIF | this project | this project |
| JPEG, JPEG XR, HEIC, JPEG XL | the encoder of Windows | this project |

- Where Windows has an encoder for a container format, an application that names no vendor keeps getting it. To
  write a file with the encoder of this project and its options, name the vendor of the
  [identifiers](#identifiers) in `CreateEncoder`, as the [example](#use) does, or create the encoder by its class
  identifier.
- Windows registers its JPEG XL codec whether or not the JPEG XL Image Extension it needs is installed. Without
  the extension, `CreateEncoder` for JPEG XL without a vendor fails (`WINCODEC_ERR_COMPONENTINITIALIZEFAILURE`)
  although the encoder of this project is there; decoding is not affected.
- AVIF has no container format in WIC: the encoder of this project has its own, and the HEIF encoder of Windows
  writes AVIF under the container format of HEIF.

How WIC chooses is not documented beyond "the best match"; the above is what was observed, and it may differ in
other versions of Windows.

## Logging

The DLL logs through Event Tracing for Windows: the provider `WicCodecsRs`,
`{5752FF00-C462-495D-95EB-C7EB4D4158AB}`. Codecs created, files opened, frames decoded and encoded with the time
they took, registrations, and every failure with its `HRESULT` and message are events. Nothing is formatted or
sent while no session listens.

```powershell
tracelog -start wic -guid "#5752FF00-C462-495D-95EB-C7EB4D4158AB" -f wic.etl
```

```powershell
tracelog -stop wic
```

## Build

What is needed:

- Windows 10 or 11 on x64, with Visual Studio 2022 or later: the *Desktop development with C++* workload, and the
  *ARM64/ARM64EC build tools* for the ARM64 codec and the forwarder.
- [Rust](https://rustup.rs). `rust-toolchain.toml` names the version and the three targets; `rustup` installs
  them on the first build.
- [vcpkg](https://github.com/microsoft/vcpkg), which builds the native libraries: the copy that comes with
  Visual Studio is found by itself, any other through `VCPKG_ROOT`. vcpkg fetches the tools the libraries need
  (CMake, Ninja, NASM, Meson).
- The [.NET SDK](https://dotnet.microsoft.com/download) for the installers, which are built with the
  [WiX Toolset](https://wixtoolset.org) 7. It is restored from NuGet.

Everything is driven by `cargo xtask`:

```powershell
cargo xtask deps --arch x64
```

builds the native libraries for an architecture (`x86`, `x64`, `arm64`, or several separated by commas) into
`vcpkg_installed/`. This takes a while the first time. The libraries are the ports of vcpkg at the baseline of
`vcpkg.json`, except libaom: its port in `vcpkg-overlay/` builds the ARM64 code of the AV1 encoder, which the port
of vcpkg turns off on Windows. Then the usual commands work:

```powershell
cargo build --release -p wic-codecs
```

```powershell
cargo xtask dist --arch x64 --accept-wix-eula
```

builds everything an installer holds and the installer itself into `artifacts/<flavor>/`:

| Directory | Holds |
|---|---|
| `bin/<arch>/WicCodecsRs.dll` | the codec of an architecture |
| `bin/arm64x/WicCodecsRs.dll` | the ARM64X forwarder of Windows on ARM |
| `symbols/<arch>/` | the PDB files |
| `generated/` | the WiX source of the registration, and the licences of what the DLL links |
| `msi/` | the installers |

- `--no-heic` builds the flavor without HEIC, here and in every other task (`artifacts/noheic`). In plain Cargo
  commands it is `--no-default-features`, and the HEIC crates are left out:
  `cargo build --workspace --exclude wic-codec-heif --exclude wcr-heif-sys --no-default-features`. The build of
  that flavor fails when a symbol of libheif, libde265 or Kvazaar is found in the DLL.
- `--no-installer` stops before the installer; `--no-build` makes the installers from DLLs that are already in
  `artifacts/`.
- **WiX Toolset 7 only builds once you have accepted its licence, the
  [Open Source Maintenance Fee EULA](https://docs.firegiant.com/wix/osmf/).** `--accept-wix-eula` states that you
  do; without it the installer is not built. In GitHub Actions the repository variable `WIX_ACCEPT_EULA` with the value `wix7` does
  the same; without it the workflows build and test everything but the installers.
- The libraries are linked statically, with the static C runtime: the DLL needs nothing installed.
- The FFI declarations of the `*-sys` crates are committed. `cargo xtask bindgen` regenerates them after a change
  of library versions, and needs LLVM (`winget install LLVM.LLVM`).
- `cargo xtask readme` rewrites the tables of this file that come from the format table of the code; the CI fails
  when they are out of date.

### GitHub Actions

| Workflow | Runs on | Does |
|---|---|---|
| `ci.yml` | pushes and pull requests | formatting, Clippy, tests and release DLLs for three architectures and two flavors; the ARM64 DLL and the forwarder are tested on an ARM runner; the installers are built and installed where the EULA variable is set |
| `release.yml` | tags `v*` | the same, then a GitHub release with the six installers and `SHA256SUMS.txt` |
| `bench.yml` | by hand | the benchmarks, with their report as an artifact |

## Test and benchmark

```powershell
cargo xtask test --arch x64
```

runs the tests of the workspace: unit tests of every crate, round trips of every backend, and integration tests
that drive the codecs through the WIC factory of Windows, as an application does: every pixel format, lossless
and lossy, animations, options, metadata, reduced sizes, regions, damaged files, many threads, large images, and
files exchanged with the codecs of Windows. No test writes to the registry of the machine: the registration is
tested in a redirected hive.

```powershell
cargo xtask test --arch x64 --dll
```

runs the integration tests against the release DLL in `artifacts/` instead of the code linked into the tests.
`cargo xtask test-bundle` copies the test programs to `artifacts/<flavor>/tests/<arch>` for a machine without
Rust, where `tools/run-tests.ps1` runs them; `tools/test-installer.ps1` installs an MSI, checks what it
registered, removes it and checks that nothing is left. Given a second MSI of a later version (`-Upgrade`; `cargo
xtask dist --upgrade-installer` builds one), it also checks that replacing an installation keeps its settings.

```powershell
cargo bench -p wic-codecs-bench
```

measures encoding, decoding and reduced decoding of every format, lossy and lossless, with the codec of this
project, the codec of Windows for the format where there is one, and the codec of
[WIC Codecs Sharp](https://github.com/fedarovich/wic-codecs-sharp), which `cargo xtask bench-fetch` downloads from
its latest release. A benchmark is named `<operation>/<Format>-<mode>-<codec>/<side>`; environment variables
narrow a run:

| Variable | Meaning |
|---|---|
| `WICCODECSRS_BENCH_SIZES` | The sides of the square pictures, such as `256,1024`. Default: 256, 1024 and 4096. |
| `WICCODECSRS_BENCH_FORMATS` | The keys of the formats, such as `Jpeg,Avif`. Default: all. |
| `WICCODECSRS_BENCH_CODECS` | The codecs: `codec`, `windows`, `sharp`. Default: all. |
| `WICCODECSSHARP_NATIVE_DLL` | The DLL of WIC Codecs Sharp, in place of the one `bench-fetch` gets. |
| `WICCODECSRS_DLL` | A built DLL of this project to measure, in place of the code linked into the benchmark. |

`cargo xtask bench-report --readme` makes the tables below from the last run.

### Benchmark results

<!-- benchmarks:begin -->

<!-- Made by `cargo xtask bench-report --readme` from a run of the benchmarks: not written by hand. -->

Measured on 2027-01-01 on an AMD Ryzen 7 3700X 8-Core Processor (16 logical processors) with Windows 10.0.26300.10251, x64.

#### The codecs of this project

Encoding:

| Format | 256² | 1024² | 4096² |
|---|---:|---:|---:|
| JPEG, lossy | 175 µs | 2.34 ms | 38.3 ms |
| JPEG, lossless | 3.62 ms | 50.4 ms | 753 ms |
| WebP, lossy | 7.59 ms | 118 ms | 1.89 s |
| WebP, lossless | 75.8 ms | 522 ms | 8.44 s |
| JPEG XL, lossy | 16.1 ms | 112 ms | 1.77 s |
| JPEG XL, lossless | 62.9 ms | 154 ms | 3.00 s |
| JPEG 2000, lossy | 2.96 ms | 24.1 ms | 447 ms |
| JPEG 2000, lossless | 2.97 ms | 24.9 ms | 461 ms |
| JPEG XR, lossy | 1.83 ms | 29.0 ms | 464 ms |
| JPEG XR, lossless | 2.54 ms | 37.2 ms | 470 ms |
| AVIF, lossy | 10.9 ms | 50.7 ms | 696 ms |
| AVIF, lossless | 37.5 ms | 141 ms | 1.57 s |
| HEIC, lossy | 10.3 ms | 48.4 ms | 366 ms |
| HEIC, lossless | 16.4 ms | 87.2 ms | 697 ms |

The files, with the distance of a file that is not the picture from the picture (PSNR):

| Format | 256² | 1024² | 4096² |
|---|---:|---:|---:|
| JPEG, lossy | 9.66 KB, 40.8 dB | 128 KB, 40.7 dB | 1.91 MB, 40.7 dB |
| JPEG, lossless | 97.3 KB | 1.51 MB | 24.2 MB |
| WebP, lossy | 992 B, 36.3 dB | 9.75 KB, 37.3 dB | 122 KB, 36.0 dB |
| WebP, lossless | 44.4 KB | 629 KB | 8.27 MB |
| JPEG XL, lossy | 5.62 KB, 41.2 dB | 76.1 KB, 41.1 dB | 1.15 MB, 41.1 dB |
| JPEG XL, lossless | 29.1 KB | 453 KB | 16.4 MB |
| JPEG 2000, lossy | 14.0 KB, 45.0 dB | 223 KB, 45.0 dB | 3.51 MB, 45.1 dB |
| JPEG 2000, lossless | 41.6 KB | 598 KB | 8.37 MB |
| JPEG XR, lossy | 23.1 KB, 48.1 dB | 364 KB, 47.9 dB | 5.64 MB, 48.0 dB |
| JPEG XR, lossless | 62.5 KB | 800 KB | 9.33 MB |
| AVIF, lossy | 1.47 KB, 39.5 dB | 14.5 KB, 38.9 dB | 203 KB, 38.8 dB |
| AVIF, lossless | 85.9 KB | 1.31 MB | 20.9 MB |
| HEIC, lossy | 1.37 KB, 38.7 dB | 7.36 KB, 38.7 dB | 76.5 KB, 38.8 dB |
| HEIC, lossless | 38.4 KB, 45.5 dB | 546 KB, 44.8 dB | 7.83 MB, 44.7 dB |

Decoding:

| Format | 256² | 1024² | 4096² |
|---|---:|---:|---:|
| JPEG, lossy | 210 µs | 2.64 ms | 40.6 ms |
| JPEG, lossless | 1.25 ms | 18.4 ms | 286 ms |
| WebP, lossy | 655 µs | 9.03 ms | 136 ms |
| WebP, lossless | 914 µs | 13.5 ms | 237 ms |
| JPEG XL, lossy | 2.44 ms | 8.44 ms | 68.8 ms |
| JPEG XL, lossless | 9.38 ms | 30.7 ms | 230 ms |
| JPEG 2000, lossy | 2.99 ms | 22.5 ms | 377 ms |
| JPEG 2000, lossless | 3.67 ms | 27.3 ms | 425 ms |
| JPEG XR, lossy | 1.61 ms | 25.6 ms | 429 ms |
| JPEG XR, lossless | 2.21 ms | 30.5 ms | 415 ms |
| AVIF, lossy | 345 µs | 2.30 ms | 22.6 ms |
| AVIF, lossless | 5.10 ms | 23.0 ms | 197 ms |
| HEIC, lossy | 1.50 ms | 13.1 ms | 127 ms |
| HEIC, lossless | 4.69 ms | 46.7 ms | 421 ms |

Decoding to 256 by 256 pixels:

| Format | 1024² | 4096² |
|---|---:|---:|
| JPEG, lossy | 1.65 ms | 21.1 ms |
| JPEG, lossless | 19.5 ms | 294 ms |
| WebP, lossy | 3.46 ms | 29.9 ms |
| WebP, lossless | 17.3 ms | 272 ms |
| JPEG XL, lossy | 10.2 ms | 85.9 ms |
| JPEG XL, lossless | 31.0 ms | 251 ms |
| JPEG 2000, lossy | 3.33 ms | 7.45 ms |
| JPEG 2000, lossless | 3.73 ms | 8.54 ms |
| JPEG XR, lossy | 2.63 ms | 15.2 ms |
| JPEG XR, lossless | 3.95 ms | 15.2 ms |
| AVIF, lossy | 3.60 ms | 32.3 ms |
| AVIF, lossless | 24.3 ms | 220 ms |
| HEIC, lossy | 14.3 ms | 133 ms |
| HEIC, lossless | 47.9 ms | 440 ms |

The most memory the process takes beyond what it had, for the picture of 4096² pixels, whose pixels are 48 MB:

| Format | Encoding | Decoding |
|---|---:|---:|
| JPEG, lossy | 2 MB | 4 MB |
| JPEG, lossless | 96 MB | 49 MB |
| WebP, lossy | 98 MB | 2 MB |
| WebP, lossless | 438 MB | 90 MB |
| JPEG XL, lossy | 414 MB | 50 MB |
| JPEG XL, lossless | 192 MB | 54 MB |
| JPEG 2000, lossy | 481 MB | 204 MB |
| JPEG 2000, lossless | 577 MB | 218 MB |
| JPEG XR, lossy | 13 MB | 14 MB |
| JPEG XR, lossless | 26 MB | 22 MB |
| AVIF, lossy | 595 MB | 63 MB |
| AVIF, lossless | 598 MB | 145 MB |
| HEIC, lossy | 145 MB | 81 MB |
| HEIC, lossless | 141 MB | 191 MB |

#### Against the codecs of Windows

Decoding:

| Format | 256² Windows | 256² codec | 1024² Windows | 1024² codec | 4096² Windows | 4096² codec |
|---|---:|---:|---:|---:|---:|---:|
| JPEG, lossy | 209 µs | 210 µs (1.01×) | 2.79 ms | 2.64 ms (0.95×) | 43.3 ms | 40.6 ms (0.94×) |
| JPEG, lossless | 1.25 ms | 1.25 ms (1.00×) | 18.5 ms | 18.4 ms (0.99×) | 289 ms | 286 ms (0.99×) |
| WebP, lossy | 726 µs | 655 µs (0.90×) | 10.4 ms | 9.03 ms (0.86×) | 165 ms | 136 ms (0.82×) |
| WebP, lossless | 1.02 ms | 914 µs (0.90×) | 13.7 ms | 13.5 ms (0.98×) | 251 ms | 237 ms (0.95×) |
| JPEG XR, lossy | 2.43 ms | 1.61 ms (0.67×) | 38.3 ms | 25.6 ms (0.67×) | 596 ms | 429 ms (0.72×) |
| JPEG XR, lossless | 4.30 ms | 2.21 ms (0.51×) | 68.0 ms | 30.5 ms (0.45×) | 777 ms | 415 ms (0.53×) |

Encoding:

| Format | 256² Windows | 256² codec | 1024² Windows | 1024² codec | 4096² Windows | 4096² codec |
|---|---:|---:|---:|---:|---:|---:|
| JPEG, lossy | 170 µs | 175 µs (1.03×) | 2.42 ms | 2.34 ms (0.97×) | 39.9 ms | 38.3 ms (0.96×) |
| JPEG XR, lossy | 909 µs | 1.83 ms (2.01×) | 14.0 ms | 29.0 ms (2.07×) | 224 ms | 464 ms (2.08×) |
| JPEG XR, lossless | 2.33 ms | 2.54 ms (1.09×) | 35.0 ms | 37.2 ms (1.06×) | 442 ms | 470 ms (1.06×) |
| HEIC, lossless | 4.29 ms | 16.4 ms (3.81×) | 71.3 ms | 87.2 ms (1.22×) | 1.01 s | 697 ms (0.69×) |

The files they write:

| Format | 256² Windows | 256² codec | 1024² Windows | 1024² codec | 4096² Windows | 4096² codec |
|---|---:|---:|---:|---:|---:|---:|
| JPEG, lossy | 9.66 KB, 40.8 dB | 9.66 KB, 40.8 dB (1.00×) | 128 KB, 40.7 dB | 128 KB, 40.7 dB (1.00×) | 1.91 MB, 40.7 dB | 1.91 MB, 40.7 dB (1.00×) |
| JPEG XR, lossy | 8.69 KB, 42.6 dB | 23.1 KB, 48.1 dB (2.66×) | 119 KB, 43.0 dB | 364 KB, 47.9 dB (3.06×) | 1.81 MB, 43.1 dB | 5.64 MB, 48.0 dB (3.12×) |
| JPEG XR, lossless | 62.5 KB | 62.5 KB (1.00×) | 800 KB | 800 KB (1.00×) | 9.33 MB | 9.33 MB (1.00×) |
| HEIC, lossless | 154 KB | 38.4 KB, 45.5 dB (0.25×) | 1.82 MB | 546 KB, 44.8 dB (0.29×) | 23.6 MB | 7.83 MB, 44.7 dB (0.33×) |

Thumbnails:

| Format | 1024² Windows | 1024² codec | 4096² Windows | 4096² codec |
|---|---:|---:|---:|---:|
| JPEG, lossy | 1.78 ms | 1.65 ms (0.92×) | 23.4 ms | 21.1 ms (0.90×) |
| WebP, lossy | 11.5 ms | 3.46 ms (0.30×) | 173 ms | 29.9 ms (0.17×) |
| WebP, lossless | 14.8 ms | 17.3 ms (1.16×) | 256 ms | 272 ms (1.06×) |
| JPEG XR, lossy | 5.58 ms | 2.63 ms (0.47×) | 6.46 ms | 15.2 ms (2.36×) |
| JPEG XR, lossless | 9.48 ms | 3.95 ms (0.42×) | 6.47 ms | 15.2 ms (2.35×) |


#### Against WicCodecsSharp

WicCodecsSharp is release v27.1.100.

Decoding:

| Format | 256² Sharp | 256² codec | 1024² Sharp | 1024² codec | 4096² Sharp | 4096² codec |
|---|---:|---:|---:|---:|---:|---:|
| JPEG, lossy | 221 µs | 210 µs (0.95×) | 2.50 ms | 2.64 ms (1.06×) | 36.7 ms | 40.6 ms (1.11×) |
| JPEG, lossless | 1.38 ms | 1.25 ms (0.91×) | 20.9 ms | 18.4 ms (0.88×) | 342 ms | 286 ms (0.84×) |
| WebP, lossy | 254 µs | 655 µs (2.58×) | 3.22 ms | 9.03 ms (2.80×) | 50.8 ms | 136 ms (2.68×) |
| WebP, lossless | 569 µs | 914 µs (1.61×) | 6.84 ms | 13.5 ms (1.97×) | 112 ms | 237 ms (2.11×) |
| JPEG XL, lossy | 1.26 ms | 2.44 ms (1.93×) | 6.74 ms | 8.44 ms (1.25×) | 75.4 ms | 68.8 ms (0.91×) |
| JPEG XL, lossless | 7.72 ms | 9.38 ms (1.22×) | 23.9 ms | 30.7 ms (1.29×) | 197 ms | 230 ms (1.17×) |
| JPEG 2000, lossy | 806 µs | 2.99 ms (3.71×) | 8.58 ms | 22.5 ms (2.62×) | 164 ms | 377 ms (2.30×) |
| JPEG 2000, lossless | 1.15 ms | 3.67 ms (3.19×) | 14.9 ms | 27.3 ms (1.83×) | 260 ms | 425 ms (1.63×) |
| AVIF, lossy | 927 µs | 345 µs (0.37×) | 3.98 ms | 2.30 ms (0.58×) | 49.7 ms | 22.6 ms (0.45×) |
| AVIF, lossless | 9.03 ms | 5.10 ms (0.57×) | 38.4 ms | 23.0 ms (0.60×) | 353 ms | 197 ms (0.56×) |
| HEIC, lossy | 737 µs | 1.50 ms (2.03×) | 7.70 ms | 13.1 ms (1.70×) | 71.4 ms | 127 ms (1.77×) |
| HEIC, lossless | 2.41 ms | 4.69 ms (1.94×) | 22.3 ms | 46.7 ms (2.10×) | 202 ms | 421 ms (2.09×) |

Encoding:

| Format | 256² Sharp | 256² codec | 1024² Sharp | 1024² codec | 4096² Sharp | 4096² codec |
|---|---:|---:|---:|---:|---:|---:|
| JPEG, lossy | 294 µs | 175 µs (0.60×) | 2.33 ms | 2.34 ms (1.01×) | 34.4 ms | 38.3 ms (1.11×) |
| WebP, lossy | 3.58 ms | 7.59 ms (2.12×) | 53.9 ms | 118 ms (2.20×) | 828 ms | 1.89 s (2.28×) |
| WebP, lossless | 57.3 ms | 75.8 ms (1.32×) | 418 ms | 522 ms (1.25×) | 5.48 s | 8.44 s (1.54×) |
| JPEG XL, lossy | 3.65 ms | 16.1 ms (4.41×) | 19.3 ms | 112 ms (5.80×) | 241 ms | 1.77 s (7.35×) |
| JPEG XL, lossless | 101 ms | 62.9 ms (0.63×) | 129 ms | 154 ms (1.19×) | 888 ms | 3.00 s (3.37×) |
| JPEG 2000, lossy | 953 µs | 2.96 ms (3.11×) | 7.05 ms | 24.1 ms (3.42×) | 120 ms | 447 ms (3.71×) |
| JPEG 2000, lossless | 2.11 ms | 2.97 ms (1.41×) | 20.6 ms | 24.9 ms (1.21×) | 315 ms | 461 ms (1.46×) |
| AVIF, lossy | 121 ms | 10.9 ms (0.09×) | 555 ms | 50.7 ms (0.09×) | 5.08 s | 696 ms (0.14×) |
| AVIF, lossless | 246 ms | 37.5 ms (0.15×) | 955 ms | 141 ms (0.15×) | 8.12 s | 1.57 s (0.19×) |
| HEIC, lossy | 47.8 ms | 10.3 ms (0.21×) | 206 ms | 48.4 ms (0.23×) | 1.74 s | 366 ms (0.21×) |
| HEIC, lossless | 65.7 ms | 16.4 ms (0.25×) | 278 ms | 87.2 ms (0.31×) | 2.37 s | 697 ms (0.29×) |

The files they write:

| Format | 256² Sharp | 256² codec | 1024² Sharp | 1024² codec | 4096² Sharp | 4096² codec |
|---|---:|---:|---:|---:|---:|---:|
| JPEG, lossy | 6.95 KB, 40.9 dB | 9.66 KB, 40.8 dB (1.39×) | 88.0 KB, 40.9 dB | 128 KB, 40.7 dB (1.45×) | 1.27 MB, 40.9 dB | 1.91 MB, 40.7 dB (1.51×) |
| WebP, lossy | 868 B, 38.2 dB | 992 B, 36.3 dB (1.14×) | 7.54 KB, 38.9 dB | 9.75 KB, 37.3 dB (1.29×) | 87.1 KB, 39.1 dB | 122 KB, 36.0 dB (1.40×) |
| WebP, lossless | 43.5 KB | 44.4 KB (1.02×) | 604 KB | 629 KB (1.04×) | 7.71 MB | 8.27 MB (1.07×) |
| JPEG XL, lossy | 1.31 KB, 40.4 dB | 5.62 KB, 41.2 dB (4.29×) | 10.2 KB, 40.3 dB | 76.1 KB, 41.1 dB (7.46×) | 187 KB, 40.2 dB | 1.15 MB, 41.1 dB (6.31×) |
| JPEG XL, lossless | 27.5 KB | 29.1 KB (1.06×) | 428 KB | 453 KB (1.06×) | 6.57 MB | 16.4 MB (2.49×) |
| JPEG 2000, lossy | 5.57 KB, 40.4 dB | 14.0 KB, 45.0 dB (2.52×) | 84.5 KB, 40.4 dB | 223 KB, 45.0 dB (2.64×) | 1.32 MB, 40.2 dB | 3.51 MB, 45.1 dB (2.67×) |
| JPEG 2000, lossless | 41.5 KB | 41.6 KB (1.00×) | 598 KB | 598 KB (1.00×) | 8.37 MB | 8.37 MB (1.00×) |
| AVIF, lossy | 1.04 KB, 39.6 dB | 1.47 KB, 39.5 dB (1.40×) | 14.4 KB, 39.7 dB | 14.5 KB, 38.9 dB (1.01×) | 214 KB, 39.6 dB | 203 KB, 38.8 dB (0.95×) |
| AVIF, lossless | 68.2 KB | 85.9 KB (1.26×) | 932 KB | 1.31 MB (1.44×) | 13.4 MB | 20.9 MB (1.56×) |
| HEIC, lossy | 15.8 KB, 43.4 dB | 1.37 KB, 38.7 dB (0.09×) | 242 KB, 43.0 dB | 7.36 KB, 38.7 dB (0.03×) | 3.70 MB, 43.1 dB | 76.5 KB, 38.8 dB (0.02×) |
| HEIC, lossless | 93.1 KB | 38.4 KB, 45.5 dB (0.41×) | 1.41 MB | 546 KB, 44.8 dB (0.38×) | 22.3 MB | 7.83 MB, 44.7 dB (0.35×) |

Thumbnails:

| Format | 1024² Sharp | 1024² codec | 4096² Sharp | 4096² codec |
|---|---:|---:|---:|---:|
| JPEG, lossy | 2.25 ms | 1.65 ms (0.73×) | 31.8 ms | 21.1 ms (0.66×) |
| JPEG, lossless | 22.5 ms | 19.5 ms (0.87×) | 346 ms | 294 ms (0.85×) |
| WebP, lossy | 4.67 ms | 3.46 ms (0.74×) | 73.8 ms | 29.9 ms (0.40×) |
| WebP, lossless | 8.35 ms | 17.3 ms (2.07×) | 126 ms | 272 ms (2.15×) |
| JPEG XL, lossy | 8.78 ms | 10.2 ms (1.16×) | 34.9 ms | 85.9 ms (2.46×) |
| JPEG XL, lossless | 26.1 ms | 31.0 ms (1.19×) | 203 ms | 251 ms (1.24×) |
| JPEG 2000, lossy | 1.30 ms | 3.33 ms (2.57×) | 4.21 ms | 7.45 ms (1.77×) |
| JPEG 2000, lossless | 1.59 ms | 3.73 ms (2.35×) | 6.03 ms | 8.54 ms (1.42×) |
| AVIF, lossy | 5.85 ms | 3.60 ms (0.62×) | 60.8 ms | 32.3 ms (0.53×) |
| AVIF, lossless | 40.5 ms | 24.3 ms (0.60×) | 356 ms | 220 ms (0.62×) |
| HEIC, lossy | 9.65 ms | 14.3 ms (1.48×) | 90.8 ms | 133 ms (1.46×) |
| HEIC, lossless | 24.3 ms | 47.9 ms (1.97×) | 216 ms | 440 ms (2.04×) |


Where a decoder does not read the file of this project, every decoder reads the file of another codec:

- HEIC, lossless: the file WicCodecsSharp wrote.
- HEIC, lossy: the file WicCodecsSharp wrote.

<!-- benchmarks:end -->

## Limitations

- The thumbnail of a frame is the frame itself, reduced; thumbnails and previews stored in a file are not read.
  Decoders have no container thumbnail, preview or palette (`WINCODEC_ERR_CODECNOTHUMBNAIL`,
  `WINCODEC_ERR_UNSUPPORTEDOPERATION`, `WINCODEC_ERR_PALETTEUNAVAILABLE`), and encoders take none.
- Rotation and mirroring that are part of an image (AVIF, HEIC, JPEG XL) are applied by the decoder. The EXIF
  orientation of a file is not: it is available through the metadata query reader, as with the codecs of Windows.
- `IWICBitmapSourceTransform` scales and converts; it does not rotate or flip.
- HEVC pictures are written with 8 bits and the chroma at half the resolution, which is what the HEVC encoder
  (Kvazaar) does. The `Compression` option of the HEIC encoder writes JPEG 2000 or uncompressed pictures with
  more bits and every chroma layout, and without loss; other software rarely reads those.
- A WebP file is read into memory whole before it is decoded.

## Licence

[MIT](LICENSE), copyright (c) Pavel Fedarovich, 2026-2027. The libraries the DLL links have licences of their
own: see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md). The flavor with HEIC links libheif and libde265, which
are under the LGPL; the flavor without links only permissively licensed code.
