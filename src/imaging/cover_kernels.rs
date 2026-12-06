//! Optional ARM NEON acceleration for bit-exact grayscale conversion and
//! vertical row accumulation in covers and the reader raster pipeline.

use anyhow::Result;
use image::{GrayImage, RgbImage};

#[derive(Clone, Copy)]
pub(super) struct Kernels {
    weighted_rows_strided:
        unsafe extern "C" fn(*mut f32, *const u8, usize, usize, *const f32, usize),
    weighted_rows_init_strided:
        unsafe extern "C" fn(*mut f32, *const u8, usize, usize, *const f32, usize),
    rgb8_luma: unsafe extern "C" fn(*mut u8, *const u8, usize),
    reader_rgb8_luma: unsafe extern "C" fn(*mut u8, *const u8, usize),
    vert_q8_strided:
        unsafe extern "C" fn(*mut u16, *const u8, usize, usize, *const u16, usize),
    horiz_q8_tri2_lut8: unsafe extern "C" fn(
        *mut u8,
        *const u16,
        *const u32,
        *const u16,
        *const u16,
        usize,
        *const *const u8,
    ),
    horiz_q8_tri3_lut8: unsafe extern "C" fn(
        *mut u8,
        *const u16,
        *const u32,
        *const u16,
        *const u16,
        *const u16,
        usize,
        *const *const u8,
    ),
    horiz_q8_tri4_lut8: unsafe extern "C" fn(
        *mut u8,
        *const u16,
        *const u32,
        *const u16,
        *const u16,
        *const u16,
        *const u16,
        usize,
        *const *const u8,
    ),
    horiz_q8_general_lut8: unsafe extern "C" fn(
        *mut u8,
        *const u16,
        *const u32,
        *const u32,
        *const u16,
        *const u16,
        usize,
        *const *const u8,
    ),
}

#[cfg(all(feature = "kindle", target_os = "linux", target_arch = "arm"))]
pub(super) fn available() -> Option<Kernels> {
    use std::sync::OnceLock;

    unsafe extern "C" {
        fn kindle_neon_weighted_rows_f32(
            out: *mut f32,
            source: *const u8,
            width: usize,
            stride: usize,
            weights: *const f32,
            taps: usize,
        );
        fn kindle_neon_weighted_rows_init_f32(
            out: *mut f32,
            source: *const u8,
            width: usize,
            stride: usize,
            weights: *const f32,
            taps: usize,
        );
        fn kindle_neon_rgb8_luma_exact(out: *mut u8, source: *const u8, count: usize);
        fn kindle_neon_rgb8_luma_rec709(out: *mut u8, source: *const u8, count: usize);
        fn kindle_neon_vert_q8_strided(
            out: *mut u16,
            source: *const u8,
            width: usize,
            stride: usize,
            weights: *const u16,
            taps: usize,
        );
        fn aidoku_reader_horiz_q8_tri2_lut8(
            out: *mut u8,
            row: *const u16,
            first: *const u32,
            w0: *const u16,
            w1: *const u16,
            count: usize,
            luts: *const *const u8,
        );
        fn aidoku_reader_horiz_q8_tri3_lut8(
            out: *mut u8,
            row: *const u16,
            first: *const u32,
            w0: *const u16,
            w1: *const u16,
            w2: *const u16,
            count: usize,
            luts: *const *const u8,
        );
        fn aidoku_reader_horiz_q8_tri4_lut8(
            out: *mut u8,
            row: *const u16,
            first: *const u32,
            w0: *const u16,
            w1: *const u16,
            w2: *const u16,
            w3: *const u16,
            count: usize,
            luts: *const *const u8,
        );
        fn aidoku_reader_horiz_q8_general_lut8(
            out: *mut u8,
            row: *const u16,
            first: *const u32,
            offset: *const u32,
            len: *const u16,
            weights: *const u16,
            count: usize,
            luts: *const *const u8,
        );
    }
    const HWCAP_NEON: libc::c_ulong = 1 << 12;
    static DISPATCH: OnceLock<Option<Kernels>> = OnceLock::new();
    *DISPATCH.get_or_init(|| {
        // SAFETY: this reads the calling process's Linux auxiliary vector only.
        let hwcap = unsafe { libc::getauxval(libc::AT_HWCAP) };
        (hwcap & HWCAP_NEON != 0).then_some(Kernels {
            weighted_rows_strided: kindle_neon_weighted_rows_f32,
            weighted_rows_init_strided: kindle_neon_weighted_rows_init_f32,
            rgb8_luma: kindle_neon_rgb8_luma_exact,
            reader_rgb8_luma: kindle_neon_rgb8_luma_rec709,
            vert_q8_strided: kindle_neon_vert_q8_strided,
            horiz_q8_tri2_lut8: aidoku_reader_horiz_q8_tri2_lut8,
            horiz_q8_tri3_lut8: aidoku_reader_horiz_q8_tri3_lut8,
            horiz_q8_tri4_lut8: aidoku_reader_horiz_q8_tri4_lut8,
            horiz_q8_general_lut8: aidoku_reader_horiz_q8_general_lut8,
        })
    })
}

#[cfg(not(all(feature = "kindle", target_os = "linux", target_arch = "arm")))]
pub(super) fn available() -> Option<Kernels> {
    None
}

impl Kernels {
    pub(super) fn grayscale(self, source: RgbImage) -> Result<GrayImage> {
        self.rgb8_with_kernel(source, self.rgb8_luma)
    }

    pub(super) fn reader_grayscale(self, source: RgbImage) -> Result<GrayImage> {
        self.rgb8_with_kernel(source, self.reader_rgb8_luma)
    }

    pub(super) fn reader_rgb8_luma_row(self, dst: &mut [u8], src: &[u8]) {
        assert!(src.len() >= dst.len() * 3);
        // SAFETY: `src` has three bytes per output byte, does not alias `dst`,
        // and `available` verified NEON.
        unsafe { (self.reader_rgb8_luma)(dst.as_mut_ptr(), src.as_ptr(), dst.len()) };
    }

    fn rgb8_with_kernel(
        self,
        source: RgbImage,
        kernel: unsafe extern "C" fn(*mut u8, *const u8, usize),
    ) -> Result<GrayImage> {
        let (width, height) = source.dimensions();
        let mut gray = GrayImage::new(width, height);
        let len = gray.as_raw().len();
        for (src, dst) in source.as_raw()[..3 * len]
            .chunks(3 * 16384)
            .zip(gray.as_mut().chunks_mut(16384))
        {
            super::check_decode_cancelled()?;
            // SAFETY: there are three source bytes per unique output byte and
            // `available` verifies the required ISA before providing the kernels.
            unsafe { kernel(dst.as_mut_ptr(), src.as_ptr(), dst.len()) };
        }
        Ok(gray)
    }

    pub(super) fn accumulate_init_strided(
        self,
        out: &mut [f32],
        source: &[u8],
        stride: usize,
        weights: &[f32],
    ) -> Result<()> {
        self.accumulate_inner(out, source, stride, weights, true)
    }

    fn accumulate_inner(
        self,
        out: &mut [f32],
        source: &[u8],
        stride: usize,
        weights: &[f32],
        init_first: bool,
    ) -> Result<()> {
        let width = out.len();
        assert!(width > 0 && stride >= width);
        if weights.is_empty() {
            if init_first {
                out.fill(0.0);
            }
            return Ok(());
        }
        assert!(source.len() >= (weights.len() - 1) * stride + width);
        // Bound time between cancellation checks on very tall or wide images.
        let batch = (32768 / width).clamp(1, 32);
        for (n, taps) in weights.chunks(batch).enumerate() {
            super::check_decode_cancelled()?;
            let start = n * batch * stride;
            let needed = (taps.len() - 1) * stride + width;
            let rows = &source[start..start + needed];
            let kernel = if init_first && n == 0 {
                self.weighted_rows_init_strided
            } else {
                self.weighted_rows_strided
            };
            // SAFETY: `rows` covers `taps.len()` rows of `width` bytes spaced by
            // `stride` bytes and does not alias `out`. Accumulate in source-y order.
            unsafe {
                kernel(
                    out.as_mut_ptr(),
                    rows.as_ptr(),
                    width,
                    stride,
                    taps.as_ptr(),
                    taps.len(),
                )
            };
        }
        Ok(())
    }

    pub(super) fn vert_q8_strided(
        self,
        out: &mut [u16],
        source: &[u8],
        stride: usize,
        weights: &[u16],
    ) {
        let width = out.len();
        debug_assert!(width > 0 && stride >= width);
        if weights.is_empty() {
            out.fill(0);
            return;
        }
        debug_assert!(source.len() >= (weights.len() - 1) * stride + width);
        // SAFETY: `source` covers `weights.len()` rows of `width` bytes spaced by
        // `stride`, and `weights` sum to 256 (verified by caller).
        unsafe {
            (self.vert_q8_strided)(
                out.as_mut_ptr(),
                source.as_ptr(),
                width,
                stride,
                weights.as_ptr(),
                weights.len(),
            )
        };
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn horiz_q8_tri2_lut8(
        self,
        out: &mut [u8],
        padded_row: &[u16],
        first: &[u32],
        w0: &[u16],
        w1: &[u16],
        luts: Option<[&[u8; 256]; 8]>,
    ) {
        let count = out.len();
        debug_assert!(first.len() >= count && w0.len() >= count && w1.len() >= count);
        let ptrs: [*const u8; 8];
        let lut_ptr = match luts {
            Some(tables) => {
                ptrs = tables.map(|t| t.as_ptr());
                ptrs.as_ptr()
            }
            None => std::ptr::null(),
        };
        // SAFETY: `padded_row` has 2 trailing zero elements beyond max `first[i]`,
        // all slices cover `count` elements, and `available` verified NEON.
        unsafe {
            (self.horiz_q8_tri2_lut8)(
                out.as_mut_ptr(),
                padded_row.as_ptr(),
                first.as_ptr(),
                w0.as_ptr(),
                w1.as_ptr(),
                count,
                lut_ptr,
            )
        };
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn horiz_q8_tri3_lut8(
        self,
        out: &mut [u8],
        padded_row: &[u16],
        first: &[u32],
        w0: &[u16],
        w1: &[u16],
        w2: &[u16],
        luts: Option<[&[u8; 256]; 8]>,
    ) {
        let count = out.len();
        debug_assert!(
            first.len() >= count && w0.len() >= count && w1.len() >= count && w2.len() >= count
        );
        let ptrs: [*const u8; 8];
        let lut_ptr = match luts {
            Some(tables) => {
                ptrs = tables.map(|t| t.as_ptr());
                ptrs.as_ptr()
            }
            None => std::ptr::null(),
        };
        // SAFETY: `padded_row` has 2 trailing zero elements beyond max `first[i]`,
        // all slices cover `count` elements, and `available` verified NEON.
        unsafe {
            (self.horiz_q8_tri3_lut8)(
                out.as_mut_ptr(),
                padded_row.as_ptr(),
                first.as_ptr(),
                w0.as_ptr(),
                w1.as_ptr(),
                w2.as_ptr(),
                count,
                lut_ptr,
            )
        };
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn horiz_q8_tri4_lut8(
        self,
        out: &mut [u8],
        padded_row: &[u16],
        first: &[u32],
        w0: &[u16],
        w1: &[u16],
        w2: &[u16],
        w3: &[u16],
        luts: Option<[&[u8; 256]; 8]>,
    ) {
        let count = out.len();
        debug_assert!(
            first.len() >= count
                && w0.len() >= count
                && w1.len() >= count
                && w2.len() >= count
                && w3.len() >= count
        );
        let ptrs: [*const u8; 8];
        let lut_ptr = match luts {
            Some(tables) => {
                ptrs = tables.map(|t| t.as_ptr());
                ptrs.as_ptr()
            }
            None => std::ptr::null(),
        };
        // SAFETY: `padded_row` has 3 trailing zero elements beyond max `first[i]`,
        // all slices cover `count` elements, and `available` verified NEON.
        unsafe {
            (self.horiz_q8_tri4_lut8)(
                out.as_mut_ptr(),
                padded_row.as_ptr(),
                first.as_ptr(),
                w0.as_ptr(),
                w1.as_ptr(),
                w2.as_ptr(),
                w3.as_ptr(),
                count,
                lut_ptr,
            )
        };
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn horiz_q8_general_lut8(
        self,
        out: &mut [u8],
        padded_row: &[u16],
        first: &[u32],
        offset: &[u32],
        len: &[u16],
        weights: &[u16],
        luts: Option<[&[u8; 256]; 8]>,
    ) {
        let count = out.len();
        debug_assert!(first.len() >= count && offset.len() >= count && len.len() >= count);
        let ptrs: [*const u8; 8];
        let lut_ptr = match luts {
            Some(tables) => {
                ptrs = tables.map(|t| t.as_ptr());
                ptrs.as_ptr()
            }
            None => std::ptr::null(),
        };
        // SAFETY: each `first[i] + len[i]` stays within `padded_row`, each
        // `offset[i] + len[i]` stays within `weights`, all per-pixel slices cover
        // `count` elements, and `available` verified NEON.
        unsafe {
            (self.horiz_q8_general_lut8)(
                out.as_mut_ptr(),
                padded_row.as_ptr(),
                first.as_ptr(),
                offset.as_ptr(),
                len.as_ptr(),
                weights.as_ptr(),
                count,
                lut_ptr,
            )
        };
    }
}

/// Expand grayscale bytes into interleaved RGB8 bytes via `kindle-imaging`.
pub(crate) fn expand_gray8_to_rgb8(dst: &mut [u8], src: &[u8]) {
    kindle_imaging::gray8_to_rgb8_into(dst, src);
}

/// Apply 4-phase Bayer binary thresholding to a grayscale row (Gray8 -> Gray8).
pub(crate) fn bayer4_threshold_gray8(dst: &mut [u8], src: &[u8], thresholds4: &[u8; 4]) {
    kindle_imaging::bayer4_threshold_gray8_custom(dst, src, thresholds4);
}

/// Apply 4-phase Bayer binary thresholding to a grayscale row (Gray8 -> RGB8).
pub(crate) fn bayer4_threshold_rgb8(dst: &mut [u8], src: &[u8], thresholds4: &[u8; 4]) {
    kindle_imaging::bayer4_threshold_rgb8_custom(dst, src, thresholds4);
}
