# libjpeg-turbo 3.1.0 (8-bit Decoder + ARMv7 NEON Subset)

- Upstream project: `https://github.com/libjpeg-turbo/libjpeg-turbo`
- Upstream release: `3.1.0`
- Licenses: Independent JPEG Group (IJG) License (`README.ijg`), Modified 3-Clause BSD License (`LICENSE.md`), and zlib License for the NEON SIMD intrinsics (subsumed by IJG in the libjpeg API library).
- Vendored scope: 8-bit lossy JPEG decompression core (`src/jd*.c`, `src/jidct*.c`, `src/jquant*.c`, `src/jmem*.c`, `src/jerror.c`, `src/jutils.c`, `src/jcomapi.c`, `src/jaricom.c`, `src/jpeg_nbits.c`) and pure-C ARMv7 NEON decompression intrinsics (`simd/arm/jd*.c`, `simd/arm/jidct*.c`).
- Exclusions: Encoder sources, TurboJPEG wrapper, 12-bit/16-bit lossless codecs, Java bindings, CLI tools, and test media are omitted; unsupported JPEG formats (such as 12-bit, lossless, or CMYK/YCCK) fall back cleanly to Rust's `image` crate.
