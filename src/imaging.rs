//! Thin Aidoku imaging facade delegating all grayscale conversion, border
//! cropping, Q15 Triangle resizing, contrast LUTs, spatial dithering, and
//! direct-luma JPEG/WebP/PNG decoding directly to `kindle-imaging`.

use std::fs;
use std::io::Cursor;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use image::{GrayImage, ImageReader, Limits};
use kindle_imaging::{
    FitMode, FitOptions, ImageAdmissionLimits, PixelBufferPool, PngDecodeError, SourceRect,
    TurboJpegError, apply_lut_inplace, apply_spatial_dither, build_linear_contrast_lut,
    decode_png_direct_luma_with_cancel, decode_turbo_jpeg_gray_with_cancel,
    decode_webp_direct_luma_pooled, detect_content_crop_box, luma_a8_to_gray_with_cancel,
    plan_image_fit, resize_gray_triangle_q15, rgb8_to_gray_with_cancel, rgba8_to_gray_with_cancel,
    validate_dimensions, validate_encoded_len,
};

pub use kindle_imaging::SpatialDither;
pub use kindle_imaging::decode_scheduler::{
    DecodeCancellation, DecodeCancelled, DecodePermit, WorkContext, current_work_context,
    try_spare_decode_permit,
};

/// Compressed and decoded limits keep a malformed page from exhausting Kindle RAM.
pub const MAX_PAGE_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_PAGE_PIXELS: u64 = 16 * 1024 * 1024;
pub const MAX_DECODE_BYTES: u64 = 96 * 1024 * 1024;
const MAX_SOURCE_WIDTH: u32 = 32_768;
const MAX_SOURCE_HEIGHT: u32 = 262_144;
const MAX_TARGET_SIDE: u32 = 8_192;

static DECODE_BUFFER_POOL: PixelBufferPool =
    PixelBufferPool::new(4, 32 * 1024 * 1024, 256 * 1024);

pub const fn page_admission_limits() -> ImageAdmissionLimits {
    ImageAdmissionLimits {
        max_encoded_bytes: MAX_PAGE_BYTES as usize,
        max_width: MAX_SOURCE_WIDTH,
        max_height: MAX_SOURCE_HEIGHT,
        max_pixels: MAX_PAGE_PIXELS,
        max_decoded_bytes: MAX_DECODE_BYTES as usize,
    }
}

pub fn is_decode_cancelled(error: &anyhow::Error) -> bool {
    error.downcast_ref::<DecodeCancelled>().is_some()
}

pub fn check_decode_cancelled() -> Result<()> {
    kindle_imaging::decode_scheduler::check_decode_cancelled().map_err(Into::into)
}

pub fn with_background_decode<T>(
    cancellation: Option<&DecodeCancellation>,
    operation: impl FnOnce() -> Result<T>,
) -> Result<T> {
    kindle_imaging::decode_scheduler::with_background_decode(cancellation, operation)
}

#[allow(dead_code)]
pub(crate) fn without_decode_cancellation<T>(operation: impl FnOnce() -> Result<T>) -> Result<T> {
    kindle_imaging::decode_scheduler::without_decode_cancellation(operation)
}

pub(crate) fn decode_permit() -> Result<DecodePermit<'static>> {
    kindle_imaging::decode_scheduler::decode_permit().map_err(Into::into)
}

/// Reader page fitting modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReaderFit {
    Original,
    Page,
    Height,
    Width,
}

impl ReaderFit {
    pub fn from_key(key: &str) -> Self {
        match key {
            "original" => Self::Original,
            "height" => Self::Height,
            "width" => Self::Width,
            _ => Self::Page,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Original => "original",
            Self::Page => "page",
            Self::Height => "height",
            Self::Width => "width",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageOptions {
    pub width: u32,
    pub height: u32,
    pub crop_borders: bool,
    pub dither: bool,
    pub hardware_dither: bool,
    pub spatial_dither: Option<SpatialDither>,
    pub contrast: i32,
}

impl Default for ImageOptions {
    fn default() -> Self {
        Self {
            width: 1_236,
            height: 1_648,
            crop_borders: true,
            dither: true,
            hardware_dither: false,
            spatial_dither: None,
            contrast: 0,
        }
    }
}

fn check_options(options: &ImageOptions) -> Result<()> {
    ensure!(
        options.width > 0
            && options.height > 0
            && options.width <= MAX_TARGET_SIDE
            && options.height <= MAX_TARGET_SIDE,
        "The target image dimensions are out of range"
    );
    Ok(())
}

/// Decode an encoded manga/cover image (JPEG, WebP, PNG, GIF) directly into an
/// 8-bit canonical grayscale buffer `(width, height, pixels)` using `kindle-imaging`'s
/// fast direct-luma codecs and memory-bounded admission limits.
pub fn decode_gray_raw(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    decode_gray_raw_with_cancel(bytes, || {
        kindle_imaging::decode_scheduler::check_decode_cancelled().is_err()
    })
}

/// Decode an encoded image into Gray8 while polling an explicit cancellation predicate.
pub fn decode_gray_raw_with_cancel(
    bytes: &[u8],
    cancelled: impl Fn() -> bool,
) -> Result<(u32, u32, Vec<u8>)> {
    let limits = page_admission_limits();
    validate_encoded_len(bytes.len(), limits.max_encoded_bytes)
        .map_err(|err| anyhow::anyhow!("{err}"))?;
    if cancelled() {
        return Err(DecodeCancelled.into());
    }

    // 1. Fast direct-luma JPEG path via vendored libjpeg-turbo (ARMv7 NEON IDCT).
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        match decode_turbo_jpeg_gray_with_cancel(
            bytes,
            limits,
            true,
            Some(&DECODE_BUFFER_POOL),
            &cancelled,
        ) {
            Ok(decoded) => return Ok(decoded),
            Err(TurboJpegError::Cancelled) => return Err(DecodeCancelled.into()),
            Err(TurboJpegError::LimitExceeded(msg)) => anyhow::bail!("{msg}"),
            Err(TurboJpegError::Unsupported | TurboJpegError::Invalid(_)) => {}
        }
    }

    // 2. Fast direct-luma WebP path via vendored image-webp.
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        if let Some(decoded) = decode_webp_direct_luma_pooled(
            bytes,
            limits.max_width as usize,
            limits.max_height as usize,
            limits.max_decoded_bytes,
            Some(&DECODE_BUFFER_POOL),
        )
        .map_err(|err| anyhow::anyhow!("{err}"))?
        {
            return Ok(decoded);
        }
    }

    // 3. Fast row-streaming 8-bit PNG-to-Gray8 path.
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        match decode_png_direct_luma_with_cancel(
            bytes,
            limits,
            Some(&DECODE_BUFFER_POOL),
            &cancelled,
        ) {
            Ok(decoded) => return Ok(decoded),
            Err(PngDecodeError::Cancelled) => return Err(DecodeCancelled.into()),
            Err(PngDecodeError::LimitExceeded(msg)) => anyhow::bail!("{msg}"),
            Err(PngDecodeError::Unsupported | PngDecodeError::Invalid(_)) => {}
        }
    }

    // 4. General fallback (GIF, interlaced/indexed/16-bit PNG, CMYK JPEG).
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .context("Recognize image format")?;
    let mut img_limits = Limits::default();
    img_limits.max_image_width = Some(MAX_SOURCE_WIDTH);
    img_limits.max_image_height = Some(MAX_SOURCE_HEIGHT);
    img_limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(img_limits);
    let dyn_img = reader.decode().context("Decode manga image")?;
    let (w, h) = (dyn_img.width(), dyn_img.height());
    validate_dimensions(w, h, 1, &limits).map_err(|err| anyhow::anyhow!("{err}"))?;
    let cancel_check = || if cancelled() { Err(DecodeCancelled) } else { Ok(()) };

    let pixel_count = (w as usize).saturating_mul(h as usize);
    let pixels = match dyn_img {
        image::DynamicImage::ImageLuma8(gray) => gray.into_raw(),
        image::DynamicImage::ImageLumaA8(la) => {
            luma_a8_to_gray_with_cancel(la.as_raw(), pixel_count, cancel_check)
                .map_err(|_| anyhow::Error::from(DecodeCancelled))?
        }
        image::DynamicImage::ImageRgb8(rgb) => {
            rgb8_to_gray_with_cancel(rgb.as_raw(), pixel_count, cancel_check)
                .map_err(|_| anyhow::Error::from(DecodeCancelled))?
        }
        image::DynamicImage::ImageRgba8(rgba) => {
            rgba8_to_gray_with_cancel(rgba.as_raw(), pixel_count, cancel_check)
                .map_err(|_| anyhow::Error::from(DecodeCancelled))?
        }
        other => {
            let rgba = other.into_rgba8();
            rgba8_to_gray_with_cancel(rgba.as_raw(), pixel_count, cancel_check)
                .map_err(|_| anyhow::Error::from(DecodeCancelled))?
        }
    };
    Ok((w, h, pixels))
}

/// Validate compressed page bytes within Kindle's memory and dimension budgets.
pub fn validate_page(bytes: &[u8]) -> Result<()> {
    let _permit = decode_permit()?;
    let _ = decode_gray_raw(bytes)?;
    Ok(())
}

/// Validate a local image file on disk within Kindle's memory and dimension budgets.
pub fn validate_file(path: impl AsRef<Path>) -> Result<()> {
    let path = path.as_ref();
    let meta = fs::metadata(path).with_context(|| format!("Inspect image: {}", path.display()))?;
    ensure!(
        meta.is_file() && meta.len() > 0 && meta.len() <= MAX_PAGE_BYTES,
        "The image file is empty or exceeds the 32 MiB page limit"
    );
    let file = fs::File::open(path).with_context(|| format!("Open image: {}", path.display()))?;
    let bytes = kindle_hw::read_bounded_stream(file, MAX_PAGE_BYTES as usize)
        .with_context(|| format!("Read image: {}", path.display()))?;
    validate_page(&bytes)
}

/// Decode, optionally border-crop, fit/resize via `kindle-imaging` Q15 Triangle,
/// apply contrast LUT, and spatially dither a page into `GrayImage`.
pub fn decode_page(bytes: &[u8], options: &ImageOptions) -> Result<GrayImage> {
    decode_fitted_reader_raster(bytes, options, ReaderFit::Page)
}

/// Decode and fit a manga page into `(options.width, options.height)` honoring
/// `fit`, border cropping, linear contrast, and spatial dithering via `kindle-imaging`.
pub fn decode_fitted_reader_raster(
    bytes: &[u8],
    options: &ImageOptions,
    fit: ReaderFit,
) -> Result<GrayImage> {
    let _permit = decode_permit()?;
    check_options(options)?;
    check_decode_cancelled()?;

    let (src_w, src_h, src_gray) = decode_gray_raw(bytes)?;
    let (crop_x, crop_y, crop_w, crop_h) = if options.crop_borders {
        detect_content_crop_box(&src_gray, src_w, src_h, 247, 2)
    } else {
        (0, 0, src_w, src_h)
    };

    let (fit_mode, allow_upscale) = match fit {
        ReaderFit::Page => (FitMode::Contain, true),
        ReaderFit::Original => (FitMode::Contain, false),
        ReaderFit::Width => (FitMode::FitWidth, true),
        ReaderFit::Height => (FitMode::FitHeight, true),
    };
    let plan = plan_image_fit(
        crop_w,
        crop_h,
        options.width,
        options.height,
        fit_mode,
        FitOptions { allow_upscale },
    )
    .context("Plan manga page fit")?;

    let src_rect = SourceRect {
        x: crop_x.saturating_add(plan.src_crop.x),
        y: crop_y.saturating_add(plan.src_crop.y),
        width: plan.src_crop.width.min(src_w.saturating_sub(crop_x.saturating_add(plan.src_crop.x))),
        height: plan.src_crop.height.min(src_h.saturating_sub(crop_y.saturating_add(plan.src_crop.y))),
    };

    let mut resized = resize_gray_triangle_q15(
        &src_gray,
        src_w,
        src_h,
        src_rect,
        plan.dst_width,
        plan.dst_height,
    )
    .map_err(|err| anyhow::anyhow!("{err}"))?;

    if options.contrast != 0 {
        let lut = build_linear_contrast_lut(options.contrast);
        apply_lut_inplace(&mut resized, &lut);
    }

    if !options.hardware_dither {
        let dither = options.spatial_dither.unwrap_or(if options.dither {
            SpatialDither::Bayer8
        } else {
            SpatialDither::Off
        });
        apply_spatial_dither(
            &mut resized,
            plan.dst_width as usize,
            plan.dst_height as usize,
            dither,
        )
        .map_err(|err| anyhow::anyhow!("{err}"))?;
    }

    GrayImage::from_raw(plan.dst_width, plan.dst_height, resized)
        .context("Construct resized GrayImage")
}

/// Apply `SpatialDither` to an upright `GrayImage` in place via `kindle-imaging`.
pub fn apply_dither_inplace(image: &mut GrayImage, dither: SpatialDither) -> Result<()> {
    let (w, h) = image.dimensions();
    apply_spatial_dither(image.as_mut(), w as usize, h as usize, dither)
        .map_err(|err| anyhow::anyhow!("{err}"))
}
