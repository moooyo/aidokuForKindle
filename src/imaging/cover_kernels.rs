//! Optional ARM NEON acceleration for bit-exact grayscale conversion and
//! vertical row accumulation in covers and the reader raster pipeline.

use anyhow::Result;
use image::{GrayImage, RgbImage};

#[derive(Clone, Copy)]
pub(super) struct Kernels {
    weighted_rows: unsafe extern "C" fn(*mut f32, *const u8, usize, *const f32, usize),
    weighted_rows_init: unsafe extern "C" fn(*mut f32, *const u8, usize, *const f32, usize),
    rgb8_luma: unsafe extern "C" fn(*mut u8, *const u8, usize),
    reader_rgb8_luma: unsafe extern "C" fn(*mut u8, *const u8, usize),
    horiz_triangle3_lut: unsafe extern "C" fn(
        *mut u8,
        *const f32,
        *const u32,
        *const f32,
        *const f32,
        *const f32,
        usize,
        *const u8,
        *const u8,
        *const u8,
        *const u8,
    ),
    gray8_to_rgb8: unsafe extern "C" fn(*mut u8, *const u8, usize),
}

#[cfg(all(feature = "kindle", target_os = "linux", target_arch = "arm"))]
pub(super) fn available() -> Option<Kernels> {
    use std::sync::OnceLock;

    unsafe extern "C" {
        fn aidoku_cover_weighted_rows(
            out: *mut f32,
            source: *const u8,
            width: usize,
            weights: *const f32,
            taps: usize,
        );
        fn aidoku_cover_weighted_rows_init(
            out: *mut f32,
            source: *const u8,
            width: usize,
            weights: *const f32,
            taps: usize,
        );
        fn aidoku_cover_rgb8_luma(out: *mut u8, source: *const u8, count: usize);
        fn aidoku_reader_rgb8_luma(out: *mut u8, source: *const u8, count: usize);
        fn aidoku_reader_horiz_triangle3_lut(
            out: *mut u8,
            row: *const f32,
            first: *const u32,
            w0: *const f32,
            w1: *const f32,
            w2: *const f32,
            count: usize,
            t0: *const u8,
            t1: *const u8,
            t2: *const u8,
            t3: *const u8,
        );
        fn aidoku_gray8_to_rgb8(dst: *mut u8, src: *const u8, count: usize);
    }
    const HWCAP_NEON: libc::c_ulong = 1 << 12;
    static DISPATCH: OnceLock<Option<Kernels>> = OnceLock::new();
    *DISPATCH.get_or_init(|| {
        // SAFETY: this reads the calling process's Linux auxiliary vector only.
        let hwcap = unsafe { libc::getauxval(libc::AT_HWCAP) };
        (hwcap & HWCAP_NEON != 0).then_some(Kernels {
            weighted_rows: aidoku_cover_weighted_rows,
            weighted_rows_init: aidoku_cover_weighted_rows_init,
            rgb8_luma: aidoku_cover_rgb8_luma,
            reader_rgb8_luma: aidoku_reader_rgb8_luma,
            horiz_triangle3_lut: aidoku_reader_horiz_triangle3_lut,
            gray8_to_rgb8: aidoku_gray8_to_rgb8,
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
        self.accumulate_inner(out, source, weights, false)
    }

    pub(super) fn accumulate_init(
        self,
        out: &mut [f32],
        source: &[u8],
        weights: &[f32],
    ) -> Result<()> {
        self.accumulate_inner(out, source, weights, true)
    }

    fn accumulate_inner(
        self,
        out: &mut [f32],
        source: &[u8],
        weights: &[f32],
        init_first: bool,
    ) -> Result<()> {
        let width = out.len();
        assert!(width > 0 && source.len() / width >= weights.len());
        // Bound time between cancellation checks on very tall or wide images.
        let batch = (32768 / width).clamp(1, 32);
        for (n, taps) in weights.chunks(batch).enumerate() {
            super::check_decode_cancelled()?;
            let rows = &source[n * batch * width..][..taps.len() * width];
            let kernel = if init_first && n == 0 {
                self.weighted_rows_init
            } else {
                self.weighted_rows
            };
            // SAFETY: the source has exactly `taps.len()` complete `width`-
            // pixel rows and does not alias `out`. Accumulate in source-y order.
            unsafe {
                kernel(
                    out.as_mut_ptr(),
                    rows.as_ptr(),
                    width,
                    taps.as_ptr(),
                    taps.len(),
                )
            };
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn horiz_triangle3_lut(
        self,
        out: &mut [u8],
        padded_row: &[f32],
        first: &[u32],
        w0: &[f32],
        w1: &[f32],
        w2: &[f32],
        luts: Option<[&[u8; 256]; 4]>,
    ) {
        let count = out.len();
        debug_assert!(
            first.len() >= count && w0.len() >= count && w1.len() >= count && w2.len() >= count
        );
        let (t0, t1, t2, t3) = match luts {
            Some([a, b, c, d]) => (a.as_ptr(), b.as_ptr(), c.as_ptr(), d.as_ptr()),
            None => (
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
            ),
        };
        // SAFETY: `padded_row` has 2 trailing zero elements beyond max `first[i]`,
        // all slices cover `count` elements, and `available` verified NEON.
        unsafe {
            (self.horiz_triangle3_lut)(
                out.as_mut_ptr(),
                padded_row.as_ptr(),
                first.as_ptr(),
                w0.as_ptr(),
                w1.as_ptr(),
                w2.as_ptr(),
                count,
                t0,
                t1,
                t2,
                t3,
            )
        };
    }

    pub(super) fn expand_gray8_to_rgb8(self, dst: &mut [u8], src: &[u8]) {
        assert!(dst.len() >= src.len() * 3);
        // SAFETY: `dst` has at least `3 * src.len()` writable bytes and does not alias `src`.
        unsafe { (self.gray8_to_rgb8)(dst.as_mut_ptr(), src.as_ptr(), src.len()) };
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
