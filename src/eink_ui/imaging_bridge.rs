//! Manga cover and full-screen page decoding bridge atop `crate::imaging` and
//! `kindle_hw::epdc::FrameRenderSpec`.
//!
//! Produces:
//! - Cover thumbnails as [`GrayImageRef`] (`SurfaceClass::PhotoRaw`).
//! - Full-screen reader pages pre-encoded into the exact native framebuffer
//!   layout (`FrameRenderSpec`: `fb_width x fb_height`, `rotation`, `Y8`/`Y8INV`
//!   polarity) so `PhysicalSurface::blit_image` takes its zero-copy scanline
//!   fast path for sub-3 ms full-screen page turns.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use image::GrayImage;
use kindle_eink_ui::{GrayImageRef, Rotation, SurfaceClass, SurfaceGeometry};
use kindle_hw::epdc::{FrameRenderSpec, encode_native_gray, encode_native_gray_span};

use crate::imaging::{ImageOptions, ReaderFit, SpatialDither, decode_fitted_reader_raster, decode_page};

const MAX_CACHED_COVERS: usize = 32;
const MAX_CACHED_PAGES: usize = 6;

/// Key uniquely identifying a pre-encoded manga reader page buffer.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct PageCacheKey {
    pub chapter_id: String,
    pub page_index: usize,
    pub fb_width: u32,
    pub fb_height: u32,
    pub rotation: u32,
    pub invert: bool,
    pub fit_key: &'static str,
    pub dither: SpatialDither,
    pub crop_borders: bool,
    pub contrast: i32,
}

const COVER_THUMB_MAGIC: &[u8; 4] = b"KTHM";

fn cover_thumb_cache_path(
    dir: &Path,
    src_path: &Path,
    target_w: u32,
    target_h: u32,
) -> Option<std::path::PathBuf> {
    let meta = fs::metadata(src_path).ok()?;
    let len = meta.len();
    let mtime_secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0u64, |d| d.as_secs());
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let feed = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    feed(&mut hash, src_path.to_string_lossy().as_bytes());
    feed(&mut hash, &len.to_le_bytes());
    feed(&mut hash, &mtime_secs.to_le_bytes());
    feed(&mut hash, &target_w.to_le_bytes());
    feed(&mut hash, &target_h.to_le_bytes());
    Some(dir.join(format!("{hash:016x}_{target_w}x{target_h}.g8")))
}

fn read_cached_cover_thumb(path: &Path, gen_id: u64) -> Option<GrayImageRef> {
    let bytes = fs::read(path).ok()?;
    if bytes.len() < 12 || &bytes[..4] != COVER_THUMB_MAGIC {
        return None;
    }
    let w = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let h = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let expected = (w as usize).checked_mul(h as usize)?;
    if w == 0 || h == 0 || bytes.len() != 12 + expected {
        return None;
    }
    Some(GrayImageRef::from_vec(
        bytes[12..].to_vec(),
        w,
        h,
        gen_id,
        SurfaceClass::PhotoRaw,
    ))
}

fn write_cached_cover_thumb(cache_path: &Path, img: &GrayImageRef) {
    if let Some(parent) = cache_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut buf = Vec::with_capacity(12 + img.pixels.len());
    buf.extend_from_slice(COVER_THUMB_MAGIC);
    buf.extend_from_slice(&img.width.to_le_bytes());
    buf.extend_from_slice(&img.height.to_le_bytes());
    buf.extend_from_slice(&img.pixels);
    let tmp = cache_path.with_extension("g8.tmp");
    if fs::write(&tmp, &buf).is_ok() {
        let _ = fs::rename(&tmp, cache_path);
    }
}

/// Bounded in-memory cache of decoded cover thumbnails and pre-encoded
/// full-screen reader pages.
pub struct MangaImageCache {
    next_generation: u64,
    cover_thumb_dir: Option<std::path::PathBuf>,
    covers: HashMap<String, GrayImageRef>,
    cover_order: VecDeque<String>,
    pages: HashMap<PageCacheKey, GrayImageRef>,
    page_order: VecDeque<PageCacheKey>,
}

impl Default for MangaImageCache {
    fn default() -> Self {
        Self::new()
    }
}

impl MangaImageCache {
    pub fn new() -> Self {
        Self {
            next_generation: 1,
            cover_thumb_dir: None,
            covers: HashMap::new(),
            cover_order: VecDeque::new(),
            pages: HashMap::new(),
            page_order: VecDeque::new(),
        }
    }

    pub fn with_cover_thumb_dir(mut self, dir: std::path::PathBuf) -> Self {
        self.cover_thumb_dir = Some(dir);
        self
    }

    #[inline]
    pub fn alloc_generation(&mut self) -> u64 {
        let gen_id = self.next_generation;
        self.next_generation = self.next_generation.saturating_add(1);
        gen_id
    }

    /// Fast Frame #1 cover lookup: checks RAM and pre-resized `.g8` disk cache
    /// only, never running synchronous PNG/JPEG decoding on the startup path.
    pub fn get_or_load_cached_cover_only(
        &mut self,
        cache_key: &str,
        path: &Path,
        target_w: u32,
        target_h: u32,
    ) -> Option<GrayImageRef> {
        if let Some(existing) = self.covers.get(cache_key) {
            return Some(existing.clone());
        }
        let dir = self.cover_thumb_dir.as_deref()?;
        let cache_path = cover_thumb_cache_path(dir, path, target_w, target_h)?;
        let gen_id = self.alloc_generation();
        let img = read_cached_cover_thumb(&cache_path, gen_id)?;
        self.insert_cover(cache_key.to_owned(), img.clone());
        Some(img)
    }

    /// Look up or decode a book cover thumbnail from a local path into a
    /// [`GrayImageRef`] (`SurfaceClass::PhotoRaw`).
    pub fn get_or_load_cover(
        &mut self,
        cache_key: &str,
        path: &Path,
        target_w: u32,
        target_h: u32,
    ) -> Option<GrayImageRef> {
        if let Some(existing) =
            self.get_or_load_cached_cover_only(cache_key, path, target_w, target_h)
        {
            return Some(existing);
        }
        let bytes = fs::read(path).ok()?;
        let img = self.decode_cover_bytes(&bytes, target_w, target_h)?;
        if let Some(dir) = self.cover_thumb_dir.as_deref()
            && let Some(cache_path) = cover_thumb_cache_path(dir, path, target_w, target_h)
        {
            write_cached_cover_thumb(&cache_path, &img);
        }
        self.insert_cover(cache_key.to_owned(), img.clone());
        Some(img)
    }

    /// Decode raw cover bytes (PNG/JPEG/WebP/GIF) via `crate::imaging::decode_page`.
    pub fn decode_cover_bytes(
        &mut self,
        bytes: &[u8],
        target_w: u32,
        target_h: u32,
    ) -> Option<GrayImageRef> {
        let options = ImageOptions {
            width: target_w.max(32),
            height: target_h.max(32),
            crop_borders: false,
            dither: true,
            hardware_dither: false,
            spatial_dither: Some(SpatialDither::Bayer8),
            contrast: 0,
        };
        let gray = decode_page(bytes, &options).ok()?;
        let (w, h) = gray.dimensions();
        let gen_id = self.alloc_generation();
        Some(GrayImageRef::from_vec(
            gray.into_raw(),
            w,
            h,
            gen_id,
            SurfaceClass::PhotoRaw,
        ))
    }

    pub fn get_cached_cover(&self, cache_key: &str) -> Option<GrayImageRef> {
        self.covers.get(cache_key).cloned()
    }

    fn insert_cover(&mut self, key: String, img: GrayImageRef) {
        if self.covers.contains_key(&key) {
            self.covers.insert(key, img);
            return;
        }
        while self.cover_order.len() >= MAX_CACHED_COVERS {
            if let Some(evicted) = self.cover_order.pop_front() {
                self.covers.remove(&evicted);
            }
        }
        self.cover_order.push_back(key.clone());
        self.covers.insert(key, img);
    }

    pub fn get_cached_page(&self, key: &PageCacheKey) -> Option<GrayImageRef> {
        self.pages.get(key).cloned()
    }

    pub fn insert_page(&mut self, key: PageCacheKey, img: GrayImageRef) {
        if self.pages.contains_key(&key) {
            self.pages.insert(key, img);
            return;
        }
        while self.page_order.len() >= MAX_CACHED_PAGES {
            if let Some(evicted) = self.page_order.pop_front() {
                self.pages.remove(&evicted);
            }
        }
        self.page_order.push_back(key.clone());
        self.pages.insert(key, img);
    }

    pub fn clear_pages(&mut self) {
        self.pages.clear();
        self.page_order.clear();
    }

    pub fn page_cache_len(&self) -> usize {
        self.pages.len()
    }

    pub fn cover_cache_len(&self) -> usize {
        self.covers.len()
    }
}

/// Build a [`FrameRenderSpec`] matching the active [`SurfaceGeometry`].
#[inline]
pub const fn spec_from_geometry(geom: SurfaceGeometry) -> FrameRenderSpec {
    FrameRenderSpec {
        width: geom.fb_width,
        height: geom.fb_height,
        rotation: geom.rotation.degrees(),
        invert: geom.inverted_gray8,
        black_and_white: false,
    }
}

/// Decode a manga page through `aidokuForKindle`'s real imaging pipeline
/// (`turbo-jpeg`, `webp-luma`, `png-luma`, border crop, `ReaderFit`,
/// `SpatialDither`) and pre-encode it into the exact native framebuffer
/// scanout buffer described by `fb_spec` (`SurfaceClass::PhotoRaw`).
#[allow(clippy::too_many_arguments)]
pub fn prepare_manga_page_preencoded(
    bytes: &[u8],
    fb_spec: FrameRenderSpec,
    fit: ReaderFit,
    dither: SpatialDither,
    crop_borders: bool,
    contrast: i32,
    generation: u64,
) -> Result<GrayImageRef> {
    let rotation = Rotation::from_degrees(fb_spec.rotation);
    let (canvas_w, canvas_h) = match rotation {
        Rotation::Deg0 | Rotation::Deg180 => (fb_spec.width, fb_spec.height),
        Rotation::Deg90 | Rotation::Deg270 => (fb_spec.height, fb_spec.width),
    };

    let options = ImageOptions {
        width: canvas_w,
        height: canvas_h,
        crop_borders,
        dither: dither != SpatialDither::Off,
        hardware_dither: false,
        spatial_dither: Some(dither),
        contrast,
    };

    let upright = decode_fitted_reader_raster(bytes, &options, fit)?;
    Ok(preencode_upright_gray_image(
        &upright, fb_spec, generation,
    ))
}

/// Center/pack an upright canonical Gray8 image onto the full `(canvas_w, canvas_h)`
/// white paper canvas and rotate + polarity-encode it into exact `fb_spec`
/// framebuffer scanout order (`fb_width * fb_height` bytes).
pub fn preencode_upright_gray_image(
    upright: &GrayImage,
    fb_spec: FrameRenderSpec,
    generation: u64,
) -> GrayImageRef {
    let rotation = Rotation::from_degrees(fb_spec.rotation);
    let fb_w = fb_spec.width as usize;
    let fb_h = fb_spec.height as usize;
    let (canvas_w, canvas_h) = match rotation {
        Rotation::Deg0 | Rotation::Deg180 => (fb_w, fb_h),
        Rotation::Deg90 | Rotation::Deg270 => (fb_h, fb_w),
    };

    let src_w = upright.width() as usize;
    let src_h = upright.height() as usize;
    let src_raw = upright.as_raw();
    let paper_byte = encode_native_gray(0xFF, fb_spec.invert);

    // Fast path: upright image already matches exact canvas dimensions & Deg0.
    if rotation == Rotation::Deg0 && src_w == fb_w && src_h == fb_h {
        let mut out = vec![paper_byte; fb_w * fb_h];
        encode_native_gray_span(&mut out, src_raw, fb_spec.invert);
        return GrayImageRef::from_preencoded(
            Arc::from(out),
            fb_spec,
            generation,
            SurfaceClass::PhotoRaw,
        );
    }

    let mut out = vec![paper_byte; fb_w * fb_h];
    let ox = canvas_w.saturating_sub(src_w) / 2;
    let oy = canvas_h.saturating_sub(src_h) / 2;
    let copy_w = src_w.min(canvas_w);
    let copy_h = src_h.min(canvas_h);

    match rotation {
        Rotation::Deg0 => {
            for sy in 0..copy_h {
                let src_row = &src_raw[sy * src_w..sy * src_w + copy_w];
                let dst_off = (oy + sy) * fb_w + ox;
                encode_native_gray_span(&mut out[dst_off..dst_off + copy_w], src_row, fb_spec.invert);
            }
        }
        Rotation::Deg180 => {
            for sy in 0..copy_h {
                let cy = oy + sy;
                let fy = fb_h - 1 - cy;
                let dst_row = fy * fb_w;
                let src_row = sy * src_w;
                for sx in 0..copy_w {
                    let cx = ox + sx;
                    let fx = fb_w - 1 - cx;
                    out[dst_row + fx] = encode_native_gray(src_raw[src_row + sx], fb_spec.invert);
                }
            }
        }
        Rotation::Deg90 => {
            for sy in 0..copy_h {
                let cy = oy + sy;
                let fx = fb_w - 1 - cy;
                let src_row = sy * src_w;
                for sx in 0..copy_w {
                    let cx = ox + sx;
                    let fy = cx;
                    out[fy * fb_w + fx] = encode_native_gray(src_raw[src_row + sx], fb_spec.invert);
                }
            }
        }
        Rotation::Deg270 => {
            for sy in 0..copy_h {
                let cy = oy + sy;
                let fx = cy;
                let src_row = sy * src_w;
                for sx in 0..copy_w {
                    let cx = ox + sx;
                    let fy = fb_h - 1 - cx;
                    out[fy * fb_w + fx] = encode_native_gray(src_raw[src_row + sx], fb_spec.invert);
                }
            }
        }
    }

    GrayImageRef::from_preencoded(Arc::from(out), fb_spec, generation, SurfaceClass::PhotoRaw)
}

/// Deterministic fallback synthetic manga page pre-encoded to `fb_spec` when
/// no local image file is available on disk (e.g. offline stub chapters).
pub fn make_synthetic_manga_page(
    page_index: usize,
    total_pages: usize,
    fb_spec: FrameRenderSpec,
    dither: SpatialDither,
    generation: u64,
) -> GrayImageRef {
    let rotation = Rotation::from_degrees(fb_spec.rotation);
    let (cw, ch) = match rotation {
        Rotation::Deg0 | Rotation::Deg180 => (fb_spec.width, fb_spec.height),
        Rotation::Deg90 | Rotation::Deg270 => (fb_spec.height, fb_spec.width),
    };
    let w = cw as usize;
    let h = ch as usize;
    let mut raw = vec![0xF4u8; w * h];

    let margin_x = (w / 18).max(16);
    let margin_y = (h / 22).max(16);
    let gutter = (w / 48).max(10);
    let inner_w = w.saturating_sub(margin_x * 2);
    let inner_h = h.saturating_sub(margin_y * 2);

    // Draw 3 crisp manga panels with halftone screentones varying by page_index.
    let split_y = margin_y + (inner_h * (38 + (page_index % 4) * 5)) / 100;
    let split_x = margin_x + (inner_w * (42 + (page_index % 3) * 8)) / 100;

    let panels = [
        (margin_x, margin_y, inner_w, split_y.saturating_sub(margin_y)),
        (
            margin_x,
            split_y + gutter,
            split_x.saturating_sub(margin_x),
            (margin_y + inner_h).saturating_sub(split_y + gutter),
        ),
        (
            split_x + gutter,
            split_y + gutter,
            (margin_x + inner_w).saturating_sub(split_x + gutter),
            (margin_y + inner_h).saturating_sub(split_y + gutter),
        ),
    ];

    for (idx, &(px, py, pw, ph)) in panels.iter().enumerate() {
        if pw < 8 || ph < 8 {
            continue;
        }
        let tone_base = match (page_index + idx) % 4 {
            0 => 0xC8u8,
            1 => 0x98u8,
            2 => 0x70u8,
            _ => 0xDCu8,
        };
        for y in py..(py + ph).min(h) {
            let row = y * w;
            let border_y = y < py + 4 || y + 4 >= py + ph;
            for x in px..(px + pw).min(w) {
                let border_x = x < px + 4 || x + 4 >= px + pw;
                if border_x || border_y {
                    raw[row + x] = 0x11;
                } else {
                    let grad = (((x - px) * 56) / pw.max(1)) as u8;
                    let stripe = if ((x + y + page_index * 7) & 7) == 0 {
                        18
                    } else {
                        0
                    };
                    raw[row + x] = tone_base.saturating_sub(grad).saturating_sub(stripe);
                }
            }
        }
    }

    // Add a page-index-distinct contrast marker bar near center so tests can
    // verify exact page identity and pixel preservation.
    let marker_w = (inner_w / 3).max(40);
    let marker_h = (inner_h / 12).max(28);
    let marker_x = margin_x + ((page_index * 53) % (inner_w.saturating_sub(marker_w).max(1)));
    let marker_y = margin_y + inner_h / 2 - marker_h / 2;
    let marker_tone = (0x22u8).wrapping_add(((page_index % total_pages.max(1)) as u8) * 19);
    for y in marker_y..(marker_y + marker_h).min(h) {
        let row = y * w;
        for x in marker_x..(marker_x + marker_w).min(w) {
            let edge = x < marker_x + 3
                || x + 3 >= marker_x + marker_w
                || y < marker_y + 3
                || y + 3 >= marker_y + marker_h;
            raw[row + x] = if edge { 0x00 } else { marker_tone };
        }
    }

    let mut gray = GrayImage::from_raw(cw, ch, raw).expect("synthetic page dimensions");
    let _ = crate::imaging::spatial_dither::apply(&mut gray, dither);
    preencode_upright_gray_image(&gray, fb_spec, generation)
}
