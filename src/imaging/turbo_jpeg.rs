//! Fast 8-bit JPEG-to-grayscale decoding backed by vendored libjpeg-turbo 3.1.0
//! with ARMv7 NEON SIMD on Kindle and strip-streaming RGB-to-luma conversion.

use std::ffi::c_void;

use anyhow::{Result, bail, ensure};
use image::GrayImage;

const STATUS_OK: libc::c_int = 0;
const STATUS_UNSUPPORTED: libc::c_int = 1;
const STATUS_LIMIT: libc::c_int = 2;
const STATUS_CANCELLED: libc::c_int = 3;

unsafe extern "C" {
    fn aidoku_turbo_jpeg_decode_gray(
        src: *const u8,
        src_len: usize,
        max_w: u32,
        max_h: u32,
        max_pixels: u64,
        reader_luma: libc::c_int,
        alloc_cb: unsafe extern "C" fn(*mut c_void, u32, u32) -> *mut u8,
        alloc_ctx: *mut c_void,
        cancel_cb: unsafe extern "C" fn(*mut c_void) -> libc::c_int,
        cancel_ctx: *mut c_void,
    ) -> libc::c_int;
}

struct GrayBuffer {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

unsafe extern "C" fn alloc_gray(ctx: *mut c_void, width: u32, height: u32) -> *mut u8 {
    let buffer = unsafe { &mut *(ctx as *mut GrayBuffer) };
    let Some(length) = (width as usize).checked_mul(height as usize) else {
        return std::ptr::null_mut();
    };
    buffer.width = width;
    buffer.height = height;
    buffer.pixels = vec![0_u8; length];
    buffer.pixels.as_mut_ptr()
}

unsafe extern "C" fn is_cancelled(_ctx: *mut c_void) -> libc::c_int {
    libc::c_int::from(super::check_decode_cancelled().is_err())
}

fn neon_ready() -> bool {
    #[cfg(all(feature = "kindle", target_os = "linux", target_arch = "arm"))]
    {
        super::cover_kernels::available().is_some()
    }
    #[cfg(not(all(feature = "kindle", target_os = "linux", target_arch = "arm")))]
    {
        true
    }
}

/// Attempt to decode an 8-bit JPEG directly to a `GrayImage` using
/// libjpeg-turbo. Returns `Ok(None)` for non-JPEG inputs or unsupported JPEG
/// encodings (e.g. CMYK, 12-bit, lossless, or malformed streams) so the
/// existing `image` decoder handles fallback and error reporting uniformly.
pub(super) fn try_decode_grayscale(bytes: &[u8], reader_luma: bool) -> Result<Option<GrayImage>> {
    if bytes.len() < 2 || bytes[0] != 0xFF || bytes[1] != 0xD8 || !neon_ready() {
        return Ok(None);
    }
    super::check_decode_cancelled()?;
    ensure!(
        bytes.len() as u64 <= super::MAX_PAGE_BYTES,
        "The compressed page is empty or exceeds 32 MiB"
    );

    let mut buffer = GrayBuffer {
        width: 0,
        height: 0,
        pixels: Vec::new(),
    };
    // SAFETY: `bytes` is valid for `bytes.len()` bytes, `alloc_gray` writes
    // exclusively into `buffer`, and `neon_ready()` verifies HWCAP_NEON on
    // ARMv7 before calling the NEON-enabled decoder.
    let status = unsafe {
        aidoku_turbo_jpeg_decode_gray(
            bytes.as_ptr(),
            bytes.len(),
            super::MAX_SOURCE_WIDTH,
            super::MAX_SOURCE_HEIGHT,
            super::MAX_PAGE_PIXELS,
            libc::c_int::from(reader_luma),
            alloc_gray,
            (&mut buffer as *mut GrayBuffer).cast(),
            is_cancelled,
            std::ptr::null_mut(),
        )
    };

    match status {
        STATUS_OK => {
            super::check_decode_cancelled()?;
            #[cfg(test)]
            super::record_bitmap_decode();
            Ok(GrayImage::from_raw(
                buffer.width,
                buffer.height,
                buffer.pixels,
            ))
        }
        STATUS_CANCELLED => {
            super::check_decode_cancelled()?;
            Ok(None)
        }
        STATUS_LIMIT => bail!("The source dimensions or pixel count exceed the decoder limit"),
        STATUS_UNSUPPORTED => Ok(None),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
    use std::io::Cursor;

    #[test]
    fn turbo_jpeg_decodes_rgb_and_grayscale_jpegs_close_to_reference() {
        let rgb = RgbImage::from_fn(96, 64, |x, y| {
            Rgb([(x * 2 + 10) as u8, (y * 3 + 20) as u8, ((x + y) & 255) as u8])
        });
        let mut encoded = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(rgb)
            .write_to(&mut encoded, ImageFormat::Jpeg)
            .unwrap();
        let bytes = encoded.into_inner();

        // Reader YCbCr JPEG decodes straight to the JPEG BT.601 Y channel.
        let decoded_rgb = image::load_from_memory(&bytes).unwrap().to_rgb8();
        let actual_reader = try_decode_grayscale(&bytes, true).unwrap().unwrap();
        assert_eq!(actual_reader.dimensions(), decoded_rgb.dimensions());
        let max_diff = actual_reader
            .as_raw()
            .iter()
            .zip(decoded_rgb.pixels())
            .map(|(&actual, px)| {
                let y601 = ((77 * u32::from(px[0])
                    + 150 * u32::from(px[1])
                    + 29 * u32::from(px[2])
                    + 128)
                    >> 8) as u8;
                actual.abs_diff(y601)
            })
            .max()
            .unwrap_or(0);
        assert!(
            max_diff <= 2,
            "reader Y-channel JPEG max luma diff {max_diff} exceeded 2"
        );

        // Neutral/B&W YCbCr JPEG matches BT.709 reader luma within +/-1 LSB.
        let neutral = RgbImage::from_fn(64, 48, |x, y| {
            let v = ((x * 3 + y * 5) & 255) as u8;
            Rgb([v, v, v])
        });
        let mut neutral_enc = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(neutral)
            .write_to(&mut neutral_enc, ImageFormat::Jpeg)
            .unwrap();
        let neutral_bytes = neutral_enc.into_inner();
        let expected_neutral = super::super::grayscale::into_reader_grayscale(
            image::load_from_memory(&neutral_bytes).unwrap(),
        )
        .unwrap();
        let actual_neutral = try_decode_grayscale(&neutral_bytes, true).unwrap().unwrap();
        let max_neutral_diff = actual_neutral
            .as_raw()
            .iter()
            .zip(expected_neutral.as_raw())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert!(
            max_neutral_diff <= 1,
            "neutral reader JPEG max luma diff {max_neutral_diff} exceeded 1"
        );

        let expected_cover =
            super::super::grayscale::into_grayscale(image::load_from_memory(&bytes).unwrap());
        let actual_cover = try_decode_grayscale(&bytes, false).unwrap().unwrap();
        assert_eq!(actual_cover.dimensions(), expected_cover.dimensions());
        let max_diff = actual_cover
            .as_raw()
            .iter()
            .zip(expected_cover.as_raw())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert!(
            max_diff <= 2,
            "cover JPEG max luma diff {max_diff} exceeded 2"
        );
    }

    #[test]
    fn turbo_jpeg_returns_none_for_non_jpeg_and_corrupt_streams() {
        assert!(try_decode_grayscale(b"\x89PNG\r\n\x1a\n", true).unwrap().is_none());
        assert!(try_decode_grayscale(b"\xff\xd8\xff\x00broken", true).unwrap().is_none());
    }

    #[test]
    fn turbo_jpeg_observes_cancellation() {
        let rgb = RgbImage::from_pixel(64, 64, Rgb([120, 140, 160]));
        let mut encoded = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(rgb)
            .write_to(&mut encoded, ImageFormat::Jpeg)
            .unwrap();
        let bytes = encoded.into_inner();

        let cancel = super::super::DecodeCancellation::new();
        cancel.cancel();
        let err = super::super::with_background_decode(Some(&cancel), || {
            try_decode_grayscale(&bytes, true)
        })
        .unwrap_err();
        assert!(super::super::is_decode_cancelled(&err));
    }
}
