# Third-party notices

WIC Codecs RS is distributed under the [MIT licence](LICENSE). Its DLL links the libraries below statically, each
under its own licence. The full texts go into every installer as `THIRD-PARTY-NOTICES.txt`, which
`cargo xtask notices` writes from the licence files of exactly the versions that were built; this file is the
overview.

## Image libraries

| Library | Used for | Licence |
|---|---|---|
| [libjpeg-turbo](https://github.com/libjpeg-turbo/libjpeg-turbo) | JPEG | IJG and BSD-3-Clause (and zlib for its SIMD code) |
| [libwebp](https://chromium.googlesource.com/webm/libwebp) | WebP | BSD-3-Clause |
| [libjxl](https://github.com/libjxl/libjxl) | JPEG XL | BSD-3-Clause |
| [Highway](https://github.com/google/highway) | SIMD of libjxl | Apache-2.0 or BSD-3-Clause |
| [Brotli](https://github.com/google/brotli) | compression in libjxl | MIT |
| [Little CMS](https://github.com/mm2/Little-CMS) | color management in libjxl | MIT |
| [OpenJPEG](https://github.com/uclouvain/openjpeg) | JPEG 2000 | BSD-2-Clause |
| [jxrlib](https://github.com/mircomir/jxrlib) | JPEG XR | BSD-2-Clause |
| [libavif](https://github.com/AOMediaCodec/libavif) | AVIF | BSD-2-Clause |
| [dav1d](https://code.videolan.org/videolan/dav1d) | AV1 decoding | BSD-2-Clause |
| [libaom](https://aomedia.googlesource.com/aom) | AV1 encoding | BSD-2-Clause, with the Alliance for Open Media Patent License 1.0 |
| [libyuv](https://chromium.googlesource.com/libyuv/libyuv) | color conversion in libavif | BSD-3-Clause |

## Only in the flavor with HEIC

| Library | Used for | Licence |
|---|---|---|
| [libheif](https://github.com/strukturag/libheif) | HEIF files | LGPL-3.0-or-later |
| [libde265](https://github.com/strukturag/libde265) | HEVC decoding | LGPL-3.0-or-later |
| [Kvazaar](https://github.com/ultravideo/kvazaar) | HEVC encoding | BSD-3-Clause |
| [zlib](https://github.com/madler/zlib) | compression in libheif | Zlib |

libheif and libde265 are under the GNU Lesser General Public License. Their sources are the ones vcpkg downloads
for the versions named in `THIRD-PARTY-NOTICES.txt`, unchanged, and this repository holds everything needed to
build the DLL again with other versions of them: see [Build](README.md#build). The flavor without HEIC
(`--no-heic`, the `NoHeic` installers) links none of the four.

HEVC is covered by patents in many countries. Whether you need a licence to use the HEIC codec depends on where
and how you use it; the flavor without HEIC is there for those who would rather not find out.

## Rust crates

| Crate | Licence |
|---|---|
| [windows, windows-core](https://github.com/microsoft/windows-rs) and the crates they are built on | MIT or Apache-2.0 |
| [thiserror](https://github.com/dtolnay/thiserror) | MIT or Apache-2.0 |
| [tracelogging](https://github.com/microsoft/tracelogging) | MIT |
