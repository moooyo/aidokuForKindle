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
    find_first_below: unsafe extern "C" fn(*const u8, usize, u8) -> usize,
    find_last_below: unsafe extern "C" fn(*const u8, usize, u8) -> usize,
    gray8_to_rgb8: unsafe extern "C" fn(*mut u8, *const u8, usize),
    bayer4_threshold_gray8: unsafe extern "C" fn(*mut u8, *const u8, usize, *const u8),
    bayer4_threshold_rgb8: unsafe extern "C" fn(*mut u8, *const u8, usize, *const u8),
}

#[cfg(all(feature = "kindle", target_os = "linux", target_arch = "arm"))]
pub(super) fn available() -> Option<Kernels> {
    use std::sync::OnceLock;

    unsafe extern "C" {
        fn aidoku_cover_weighted_rows_strided(
            out: *mut f32,
            source: *const u8,
            width: usize,
            stride: usize,
            weights: *const f32,
            taps: usize,
        );
        fn aidoku_cover_weighted_rows_init_strided(
            out: *mut f32,
            source: *const u8,
            width: usize,
            stride: usize,
            weights: *const f32,
            taps: usize,
        );
        fn aidoku_cover_rgb8_luma(out: *mut u8, source: *const u8, count: usize);
        fn aidoku_reader_rgb8_luma(out: *mut u8, source: *const u8, count: usize);
        fn aidoku_reader_vert_q8_strided(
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
        fn aidoku_find_first_below(row: *const u8, len: usize, threshold: u8) -> usize;
        fn aidoku_find_last_below(row: *const u8, len: usize, threshold: u8) -> usize;
        fn aidoku_gray8_to_rgb8(dst: *mut u8, src: *const u8, count: usize);
        fn aidoku_bayer4_threshold_gray8(
            dst: *mut u8,
            src: *const u8,
            count: usize,
            thresholds4: *const u8,
        );
        fn aidoku_bayer4_threshold_rgb8(
            dst: *mut u8,
            src: *const u8,
            count: usize,
            thresholds4: *const u8,
        );
    }
    const HWCAP_NEON: libc::c_ulong = 1 << 12;
    static DISPATCH: OnceLock<Option<Kernels>> = OnceLock::new();
    *DISPATCH.get_or_init(|| {
        // SAFETY: this reads the calling process's Linux auxiliary vector only.
        let hwcap = unsafe { libc::getauxval(libc::AT_HWCAP) };
        (hwcap & HWCAP_NEON != 0).then_some(Kernels {
            weighted_rows_strided: aidoku_cover_weighted_rows_strided,
            weighted_rows_init_strided: aidoku_cover_weighted_rows_init_strided,
            rgb8_luma: aidoku_cover_rgb8_luma,
            reader_rgb8_luma: aidoku_reader_rgb8_luma,
            vert_q8_strided: aidoku_reader_vert_q8_strided,
            horiz_q8_tri2_lut8: aidoku_reader_horiz_q8_tri2_lut8,
            horiz_q8_tri3_lut8: aidoku_reader_horiz_q8_tri3_lut8,
            horiz_q8_tri4_lut8: aidoku_reader_horiz_q8_tri4_lut8,
            horiz_q8_general_lut8: aidoku_reader_horiz_q8_general_lut8,
            find_first_below: aidoku_find_first_below,
            find_last_below: aidoku_find_last_below,
            gray8_to_rgb8: aidoku_gray8_to_rgb8,
            bayer4_threshold_gray8: aidoku_bayer4_threshold_gray8,
            bayer4_threshold_rgb8: aidoku_bayer4_threshold_rgb8,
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

    pub(super) fn accumulate(self, out: &mut [f32], source: &[u8], weights: &[f32]) -> Result<()> {
        self.accumulate_inner(out, source, out.len(), weights, false)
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

    pub(super) fn find_first_below(self, row: &[u8], threshold: u8) -> Option<usize> {
        // SAFETY: `row` is valid for `row.len()` bytes and NEON is verified.
        let pos = unsafe { (self.find_first_below)(row.as_ptr(), row.len(), threshold) };
        (pos < row.len()).then_some(pos)
    }

    pub(super) fn find_last_below(self, row: &[u8], threshold: u8) -> Option<usize> {
        // SAFETY: `row` is valid for `row.len()` bytes and NEON is verified.
        let pos = unsafe { (self.find_last_below)(row.as_ptr(), row.len(), threshold) };
        (pos < row.len()).then_some(pos)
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

    pub(super) fn expand_gray8_to_rgb8(self, dst: &mut [u8], src: &[u8]) {
        assert!(dst.len() >= src.len() * 3);
        // SAFETY: `dst` has at least `3 * src.len()` writable bytes and does not alias `src`.
        unsafe { (self.gray8_to_rgb8)(dst.as_mut_ptr(), src.as_ptr(), src.len()) };
    }

    pub(super) fn bayer4_threshold_gray8(self, dst: &mut [u8], src: &[u8], thresholds4: &[u8; 4]) {
        assert!(dst.len() >= src.len());
        // SAFETY: `dst` has at least `src.len()` writable bytes and `thresholds4` has 4 bytes.
        unsafe {
            (self.bayer4_threshold_gray8)(
                dst.as_mut_ptr(),
                src.as_ptr(),
                src.len(),
                thresholds4.as_ptr(),
            );
        }
    }

    pub(super) fn bayer4_threshold_rgb8(self, dst: &mut [u8], src: &[u8], thresholds4: &[u8; 4]) {
        assert!(dst.len() >= src.len() * 3);
        // SAFETY: `dst` has at least `3 * src.len()` writable bytes and `thresholds4` has 4 bytes.
        unsafe {
            (self.bayer4_threshold_rgb8)(
                dst.as_mut_ptr(),
                src.as_ptr(),
                src.len(),
                thresholds4.as_ptr(),
            );
        }
    }
}

/// Expand grayscale bytes into interleaved RGB8 bytes, using ARMv7 NEON `vst3q_u8`
/// when available and a clean scalar fallback otherwise.
pub(crate) fn expand_gray8_to_rgb8(dst: &mut [u8], src: &[u8]) {
    if let Some(kernels) = available() {
        kernels.expand_gray8_to_rgb8(dst, src);
        return;
    }
    for (rgb, &gray) in dst[..src.len() * 3].chunks_exact_mut(3).zip(src) {
        rgb[0] = gray;
        rgb[1] = gray;
        rgb[2] = gray;
    }
}

/// Apply 4-phase Bayer binary thresholding to a grayscale row (Gray8 -> Gray8),
/// using ARMv7 NEON `vcgtq_u8` when available and an unrolled fallback otherwise.
pub(crate) fn bayer4_threshold_gray8(dst: &mut [u8], src: &[u8], thresholds4: &[u8; 4]) {
    if let Some(kernels) = available() {
        kernels.bayer4_threshold_gray8(dst, src, thresholds4);
        return;
    }
    let [t0, t1, t2, t3] = *thresholds4;
    let mut dst_chunks = dst[..src.len()].chunks_exact_mut(4);
    let mut src_chunks = src.chunks_exact(4);
    for (d, s) in (&mut dst_chunks).zip(&mut src_chunks) {
        d[0] = if s[0] > t0 { 255 } else { 0 };
        d[1] = if s[1] > t1 { 255 } else { 0 };
        d[2] = if s[2] > t2 { 255 } else { 0 };
        d[3] = if s[3] > t3 { 255 } else { 0 };
    }
    for (i, (d, &s)) in dst_chunks
        .into_remainder()
        .iter_mut()
        .zip(src_chunks.remainder())
        .enumerate()
    {
        *d = if s > thresholds4[i] { 255 } else { 0 };
    }
}

/// Apply 4-phase Bayer binary thresholding to a grayscale row (Gray8 -> RGB8),
/// using ARMv7 NEON `vcgtq_u8` + `vst3q_u8` when available and a fallback otherwise.
pub(crate) fn bayer4_threshold_rgb8(dst: &mut [u8], src: &[u8], thresholds4: &[u8; 4]) {
    if let Some(kernels) = available() {
        kernels.bayer4_threshold_rgb8(dst, src, thresholds4);
        return;
    }
    for (x, (rgb, &v)) in dst[..src.len() * 3]
        .chunks_exact_mut(3)
        .zip(src)
        .enumerate()
    {
        let out = if v > thresholds4[x & 3] { 255 } else { 0 };
        rgb[0] = out;
        rgb[1] = out;
        rgb[2] = out;
    }
}
