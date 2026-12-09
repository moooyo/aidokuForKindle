//! Manga cover and full-screen page decoding bridge built directly on
//! `kindle-comic-kit` (`CoverThumbStore`, `ComicPageDecoder`, `PreparedComicPage`,
//! `ZoomPanState`) and `kindle-imaging` (`preencode_native_gray`,
//! `resize_gray_triangle_q15`, `apply_spatial_dither`, `plan_image_fit`).
//!
//! Zero copy-pasted `KTHM` codecs: all cover thumbnails go through
//! `kindle_comic_kit::CoverThumbStore` with bounded RAM+disk LRU eviction and
//! strict `SurfaceClass::PhotoRaw` tagging.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::UNIX_EPOCH;

use anyhow::Result;
use image::GrayImage;
use kindle_comic_kit::{
    ComicPageDecoder, CoverThumbConfig, CoverThumbStore, DecodedGrayPage, PreparedComicPage,
    ZoomPanState,
};
use kindle_eink_ui::{GrayImageRef, Rotation, SurfaceClass, SurfaceGeometry};
use kindle_hw::epdc::{FrameRenderSpec, encode_native_gray};
use kindle_hw::profile::DeviceProfile;
use kindle_imaging::{
    DoubleSpreadComposer, FitMode, FitOptions, SourceRect, SpatialDither, SpreadOrder,
    VerticalStripCompositor, apply_lut_inplace, apply_spatial_dither, apply_unsharp_mask_gray8,
    build_linear_contrast_lut, plan_image_fit, preencode_native_gray, resize_gray_triangle_q15,
};

use crate::domain::Page;
use crate::imaging::{
    ImageOptions, ReaderFit, apply_dither_inplace, decode_fitted_reader_raster, decode_gray_raw,
    decode_gray_raw_with_cancel,
};

const MAX_VIEW_COVER_REFS: usize = 48;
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

fn cover_versioned_key(cache_key: &str, path: &Path) -> String {
    let (len, mtime) = fs::metadata(path)
        .ok()
        .map(|m| {
            let secs = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0u64, |d| d.as_secs());
            (m.len(), secs)
        })
        .unwrap_or((0, 0));
    format!("{cache_key}|{}|{len}|{mtime}", path.to_string_lossy())
}

/// Bounded cover thumbnail store (delegating to [`CoverThumbStore`]) and
/// pre-encoded full-screen page cache.
pub struct MangaImageCache {
    next_generation: u64,
    thumb_store: Option<CoverThumbStore>,
    thumb_config: CoverThumbConfig,
    /// Lightweight `Arc`-sharing index for `&self` reads inside `EinkApp::view()`.
    view_covers: HashMap<String, GrayImageRef>,
    view_cover_order: VecDeque<String>,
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
            thumb_store: None,
            thumb_config: CoverThumbConfig::default(),
            view_covers: HashMap::new(),
            view_cover_order: VecDeque::new(),
            pages: HashMap::new(),
            page_order: VecDeque::new(),
        }
    }

    pub fn for_device(profile: DeviceProfile, thumb_dir: PathBuf) -> Self {
        let cfg = if profile.is_scribe() {
            CoverThumbConfig::for_scribe()
        } else {
            CoverThumbConfig::for_kpw6()
        };
        let store = CoverThumbStore::new(thumb_dir, cfg.clone());
        Self {
            next_generation: 1,
            thumb_store: Some(store),
            thumb_config: cfg,
            view_covers: HashMap::new(),
            view_cover_order: VecDeque::new(),
            pages: HashMap::new(),
            page_order: VecDeque::new(),
        }
    }

    pub fn with_cover_thumb_dir(mut self, dir: PathBuf) -> Self {
        self.thumb_store = Some(CoverThumbStore::new(dir, self.thumb_config.clone()));
        self
    }

    #[inline]
    pub fn alloc_generation(&mut self) -> u64 {
        let gen_id = self.next_generation;
        self.next_generation = self.next_generation.saturating_add(1).max(1);
        gen_id
    }

    /// Fast Frame #1 cover lookup: checks RAM and bounded `.g8` disk LRU via
    /// [`CoverThumbStore::get`] only, never running synchronous PNG/JPEG
    /// decoding on the cold startup path.
    pub fn get_or_load_cached_cover_only(
        &mut self,
        cache_key: &str,
        path: &Path,
        target_w: u32,
        target_h: u32,
    ) -> Option<GrayImageRef> {
        if let Some(existing) = self.view_covers.get(cache_key) {
            return Some(existing.clone());
        }
        let store = self.thumb_store.as_mut()?;
        let versioned = cover_versioned_key(cache_key, path);
        let img = store.get(&versioned, target_w, target_h).ok().flatten()?;
        self.insert_view_cover(cache_key.to_owned(), img.clone());
        Some(img)
    }

    /// Look up or decode a book cover thumbnail from a local path through
    /// [`CoverThumbStore`] (`SurfaceClass::PhotoRaw`).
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
        let (src_w, src_h, src_gray) = decode_gray_raw(&bytes).ok()?;
        let tw = target_w.max(32);
        let th = target_h.max(32);
        let img = if let Some(store) = self.thumb_store.as_mut() {
            let versioned = cover_versioned_key(cache_key, path);
            store
                .prepare_and_put(&versioned, &src_gray, src_w, src_h, tw, th, SpatialDither::Bayer8)
                .ok()?
        } else {
            self.decode_cover_bytes(&bytes, tw, th)?
        };
        self.insert_view_cover(cache_key.to_owned(), img.clone());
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
        let gray = crate::imaging::decode_page(bytes, &options).ok()?;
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
        self.view_covers.get(cache_key).cloned()
    }

    fn insert_view_cover(&mut self, key: String, img: GrayImageRef) {
        if self.view_covers.contains_key(&key) {
            self.view_covers.insert(key, img);
            return;
        }
        while self.view_cover_order.len() >= MAX_VIEW_COVER_REFS {
            if let Some(evicted) = self.view_cover_order.pop_front() {
                self.view_covers.remove(&evicted);
            }
        }
        self.view_cover_order.push_back(key.clone());
        self.view_covers.insert(key, img);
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
        self.view_covers.len()
    }
}

/// Pluggable [`ComicPageDecoder`] for `kindle-comic-kit`'s background
/// [`kindle_comic_kit::ComicPrefetchPipeline`].
///
/// Decodes local page files directly from disk without ever blocking on network
/// HTTP; remote pages update their `local_path` via [`Self::update_page_local_path`]
/// once fetched by [`super::source_worker::SourceWorker`].
pub struct AidokuChapterDecoder {
    data_dir: PathBuf,
    pages: RwLock<Vec<Page>>,
    fallback_w: u32,
    fallback_h: u32,
}

impl AidokuChapterDecoder {
    pub fn new(data_dir: PathBuf, pages: Vec<Page>, fallback_w: u32, fallback_h: u32) -> Self {
        Self {
            data_dir,
            pages: RwLock::new(pages),
            fallback_w: fallback_w.max(64),
            fallback_h: fallback_h.max(64),
        }
    }

    pub fn update_page_local_path(&self, page_idx: usize, local_path: PathBuf) {
        if let Ok(mut guard) = self.pages.write()
            && let Some(page) = guard.get_mut(page_idx)
        {
            page.local_path = Some(local_path);
        }
    }

    pub fn replace_pages(&self, pages: Vec<Page>) {
        if let Ok(mut guard) = self.pages.write() {
            *guard = pages;
        }
    }
}

impl ComicPageDecoder for AidokuChapterDecoder {
    fn decode_gray(
        &self,
        page_index: usize,
        cancelled: &AtomicBool,
    ) -> std::result::Result<DecodedGrayPage, String> {
        if cancelled.load(Ordering::Acquire) {
            return Err("cancelled".to_owned());
        }
        let (local_path, total_pages) = {
            let guard = self.pages.read().map_err(|_| "pages lock poisoned")?;
            let total = guard.len().max(1);
            let lp = guard.get(page_index).and_then(|p| p.local_path.clone());
            (lp, total)
        };

        if let Some(lp) = local_path {
            let resolved = if lp.is_file() {
                Some(lp)
            } else {
                let joined = self.data_dir.join(&lp);
                joined.is_file().then_some(joined)
            };
            if let Some(file_path) = resolved
                && let Ok(bytes) = fs::read(&file_path)
                && let Ok((width, height, pixels)) =
                    decode_gray_raw_with_cancel(&bytes, || cancelled.load(Ordering::Acquire))
            {
                return Ok(DecodedGrayPage {
                    width,
                    height,
                    pixels,
                });
            }
        }

        if cancelled.load(Ordering::Acquire) {
            return Err("cancelled".to_owned());
        }
        let (w, h, pixels) =
            build_synthetic_gray_buffer(page_index, total_pages, self.fallback_w, self.fallback_h);
        Ok(DecodedGrayPage {
            width: w,
            height: h,
            pixels,
        })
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

/// Convert a [`PreparedComicPage`] from `ComicPrefetchPipeline` into a full-canvas
/// native `FrameRenderSpec` [`GrayImageRef`] (`SurfaceClass::PhotoRaw`) ready for
/// zero-copy scanout in `PhysicalSurface::blit_image`.
pub fn pack_prepared_page_to_fb(
    prepared: &PreparedComicPage,
    fb_spec: FrameRenderSpec,
    dark_mode: bool,
    generation: u64,
) -> GrayImageRef {
    // Fast path: adopt the background-preencoded framebuffer buffer with ZERO
    // pixel copy or re-encoding whenever dimensions, rotation, and hardware
    // polarity already match `fb_spec`.
    if let Some(spec) = prepared.image.preencoded_spec
        && spec.width == fb_spec.width
        && spec.height == fb_spec.height
        && spec.rotation == fb_spec.rotation
        && spec.invert == fb_spec.invert
        && prepared.image.width == fb_spec.width
        && prepared.image.height == fb_spec.height
    {
        let mut img = prepared.image.clone();
        img.generation = generation;
        return img;
    }

    let rotation = Rotation::from_degrees(fb_spec.rotation);
    let (canvas_w, canvas_h) = match rotation {
        Rotation::Deg0 | Rotation::Deg180 => (fb_spec.width, fb_spec.height),
        Rotation::Deg90 | Rotation::Deg270 => (fb_spec.height, fb_spec.width),
    };

    if let Some(ref canonical) = prepared.canonical_gray {
        let mut pixels = canonical.to_vec();
        if dark_mode {
            for p in &mut pixels {
                *p = 255u8.saturating_sub(*p);
            }
        }
        return pack_upright_buffer_to_fb(
            &pixels,
            prepared.display_width,
            prepared.display_height,
            canvas_w,
            canvas_h,
            fb_spec,
            if dark_mode { 0x00 } else { 0xFF },
            generation,
        );
    }

    // Fallback: adopt `prepared.image` directly when it already covers the full panel.
    let mut img = prepared.image.clone();
    img.generation = generation;
    if img.width == fb_spec.width && img.height == fb_spec.height {
        img.preencoded_spec = Some(fb_spec);
    }
    img
}

/// Render a zoomed viewport directly from a page's canonical upright Gray8 copy
/// via [`ZoomPanState::rerasterize_for_framebuffer`].
pub fn render_zoomed_page_to_fb(
    canonical_gray: &[u8],
    src_w: u32,
    src_h: u32,
    zoom_pan: &ZoomPanState,
    fb_spec: FrameRenderSpec,
    dither: SpatialDither,
    dark_mode: bool,
    generation: u64,
) -> Option<GrayImageRef> {
    let rotation = Rotation::from_degrees(fb_spec.rotation);
    let (canvas_w, canvas_h) = match rotation {
        Rotation::Deg0 | Rotation::Deg180 => (fb_spec.width, fb_spec.height),
        Rotation::Deg90 | Rotation::Deg270 => (fb_spec.height, fb_spec.width),
    };
    let effective_invert = fb_spec.invert ^ dark_mode;
    let raw = zoom_pan
        .rerasterize_for_framebuffer(
            canonical_gray,
            src_w,
            src_h,
            canvas_w,
            canvas_h,
            dither,
            fb_spec.rotation as u16,
            effective_invert,
            fb_spec.width as usize,
        )
        .ok()?;
    Some(GrayImageRef::from_preencoded(
        Arc::from(raw),
        fb_spec,
        generation,
        SurfaceClass::PhotoRaw,
    ))
}

/// Crop and enlarge a single manga panel box `(x, y, w, h)` onto the full canvas.
#[allow(clippy::too_many_arguments)]
pub fn render_panel_box_to_fb(
    canonical_gray: &[u8],
    src_w: u32,
    src_h: u32,
    panel_box: (u32, u32, u32, u32),
    fb_spec: FrameRenderSpec,
    dither: SpatialDither,
    dark_mode: bool,
    generation: u64,
) -> Option<GrayImageRef> {
    let rotation = Rotation::from_degrees(fb_spec.rotation);
    let (canvas_w, canvas_h) = match rotation {
        Rotation::Deg0 | Rotation::Deg180 => (fb_spec.width, fb_spec.height),
        Rotation::Deg90 | Rotation::Deg270 => (fb_spec.height, fb_spec.width),
    };
    let (px, py, pw, ph) = panel_box;
    let plan = plan_image_fit(
        pw.max(1),
        ph.max(1),
        canvas_w,
        canvas_h,
        FitMode::Contain,
        FitOptions {
            allow_upscale: true,
        },
    )?;
    let crop = SourceRect {
        x: px.min(src_w.saturating_sub(1)),
        y: py.min(src_h.saturating_sub(1)),
        width: pw.min(src_w.saturating_sub(px)).max(1),
        height: ph.min(src_h.saturating_sub(py)).max(1),
    };
    let mut resized =
        resize_gray_triangle_q15(canonical_gray, src_w, src_h, crop, plan.dst_width, plan.dst_height)
            .ok()?;
    let _ = apply_spatial_dither(
        &mut resized,
        plan.dst_width as usize,
        plan.dst_height as usize,
        dither,
    );
    if dark_mode {
        for p in &mut resized {
            *p = 255u8.saturating_sub(*p);
        }
    }
    Some(pack_upright_buffer_to_fb(
        &resized,
        plan.dst_width,
        plan.dst_height,
        canvas_w,
        canvas_h,
        fb_spec,
        if dark_mode { 0x00 } else { 0xFF },
        generation,
    ))
}

/// Post-process a prepared manga page with optional linear contrast, unsharp-mask
/// sharpening, and spatial dithering when non-default adjustments are active,
/// preserving the zero-copy fast path when `contrast == 0 && sharpen <= 0.05`.
#[allow(clippy::too_many_arguments)]
pub fn pack_prepared_page_with_adjustments(
    prepared: &PreparedComicPage,
    fb_spec: FrameRenderSpec,
    dark_mode: bool,
    contrast: i32,
    sharpen: f32,
    dither: SpatialDither,
    generation: u64,
) -> GrayImageRef {
    let needs_post = contrast != 0 || (sharpen.is_finite() && sharpen > 0.05);
    if !needs_post {
        return pack_prepared_page_to_fb(prepared, fb_spec, dark_mode, generation);
    }
    let rotation = Rotation::from_degrees(fb_spec.rotation);
    let (canvas_w, canvas_h) = match rotation {
        Rotation::Deg0 | Rotation::Deg180 => (fb_spec.width, fb_spec.height),
        Rotation::Deg90 | Rotation::Deg270 => (fb_spec.height, fb_spec.width),
    };
    if let Some(ref canonical) = prepared.canonical_gray {
        let mut pixels = canonical.to_vec();
        if contrast != 0 {
            let lut = build_linear_contrast_lut(contrast);
            apply_lut_inplace(&mut pixels, &lut);
        }
        if sharpen.is_finite() && sharpen > 0.05 {
            apply_unsharp_mask_gray8(
                &mut pixels,
                prepared.display_width as usize,
                prepared.display_height as usize,
                sharpen,
            );
        }
        let _ = apply_spatial_dither(
            &mut pixels,
            prepared.display_width as usize,
            prepared.display_height as usize,
            dither,
        );
        if dark_mode {
            for p in &mut pixels {
                *p = 255u8.saturating_sub(*p);
            }
        }
        return pack_upright_buffer_to_fb(
            &pixels,
            prepared.display_width,
            prepared.display_height,
            canvas_w,
            canvas_h,
            fb_spec,
            if dark_mode { 0x00 } else { 0xFF },
            generation,
        );
    }
    pack_prepared_page_to_fb(prepared, fb_spec, dark_mode, generation)
}

/// Slice a multi-image continuous vertical webtoon strip at `offset_y` using
/// [`kindle_imaging::VerticalStripCompositor`], scaling each strip image to full
/// viewport width and slicing seamlessly across adjacent strip boundaries.
#[allow(clippy::too_many_arguments)]
pub fn render_vertical_strip_to_fb(
    strip_pages: &[(&[u8], u32, u32)],
    offset_y: u32,
    fb_spec: FrameRenderSpec,
    dither: SpatialDither,
    dark_mode: bool,
    contrast: i32,
    sharpen: f32,
    generation: u64,
) -> Option<GrayImageRef> {
    let rotation = Rotation::from_degrees(fb_spec.rotation);
    let (canvas_w, canvas_h) = match rotation {
        Rotation::Deg0 | Rotation::Deg180 => (fb_spec.width, fb_spec.height),
        Rotation::Deg90 | Rotation::Deg270 => (fb_spec.height, fb_spec.width),
    };
    if strip_pages.is_empty() || canvas_w == 0 || canvas_h == 0 {
        return None;
    }
    let mut compositor = VerticalStripCompositor::new(canvas_w).with_background(0xFF);
    for &(pixels, w, h) in strip_pages {
        if w > 0 && h > 0 && pixels.len() >= (w as usize) * (h as usize) {
            let _ = compositor.push_image(pixels.to_vec(), w, h);
        }
    }
    if compositor.tile_count() == 0 {
        return None;
    }
    let clamped_off = offset_y.min(compositor.total_height().saturating_sub(canvas_h));
    let mut frame = compositor.render_viewport(clamped_off, canvas_h).ok()?;
    if contrast != 0 {
        let lut = build_linear_contrast_lut(contrast);
        apply_lut_inplace(&mut frame, &lut);
    }
    if sharpen.is_finite() && sharpen > 0.05 {
        apply_unsharp_mask_gray8(&mut frame, canvas_w as usize, canvas_h as usize, sharpen);
    }
    let _ = apply_spatial_dither(&mut frame, canvas_w as usize, canvas_h as usize, dither);
    if dark_mode {
        for p in &mut frame {
            *p = 255u8.saturating_sub(*p);
        }
    }
    Some(pack_upright_buffer_to_fb(
        &frame,
        canvas_w,
        canvas_h,
        canvas_w,
        canvas_h,
        fb_spec,
        if dark_mode { 0x00 } else { 0xFF },
        generation,
    ))
}

/// Slice a single continuous vertical strip page at `offset_y` into the full viewport.
#[allow(clippy::too_many_arguments)]
pub fn render_vertical_slice_to_fb(
    canonical_gray: &[u8],
    src_w: u32,
    src_h: u32,
    offset_y: u32,
    fb_spec: FrameRenderSpec,
    dither: SpatialDither,
    dark_mode: bool,
    generation: u64,
) -> Option<GrayImageRef> {
    render_vertical_strip_to_fb(
        &[(canonical_gray, src_w, src_h)],
        offset_y,
        fb_spec,
        dither,
        dark_mode,
        0,
        0.0,
        generation,
    )
}

/// Composite two pages side-by-side (`left`, `right`) onto the full framebuffer
/// canvas via [`kindle_imaging::DoubleSpreadComposer`] for
/// [`kindle_comic_kit::ReadingMode::DoubleSpread`].
pub fn render_double_spread_to_fb(
    left: Option<&PreparedComicPage>,
    right: Option<&PreparedComicPage>,
    fb_spec: FrameRenderSpec,
    dark_mode: bool,
    generation: u64,
) -> Option<GrayImageRef> {
    let rotation = Rotation::from_degrees(fb_spec.rotation);
    let (canvas_w, canvas_h) = match rotation {
        Rotation::Deg0 | Rotation::Deg180 => (fb_spec.width, fb_spec.height),
        Rotation::Deg90 | Rotation::Deg270 => (fb_spec.height, fb_spec.width),
    };
    if canvas_w < 2 || canvas_h == 0 {
        return None;
    }
    let paper = if dark_mode { 0x00u8 } else { 0xFFu8 };

    // When both pages are present with canonical gray buffers, compose directly
    // via `kindle_imaging::DoubleSpreadComposer` (LTR order here because caller
    // already resolved `left` and `right` slots according to RTL/LTR spread rules).
    let mut canvas = if let (Some(l), Some(r)) = (left, right)
        && let (Some(l_gray), Some(r_gray)) = (&l.canonical_gray, &r.canonical_gray)
    {
        let composer = DoubleSpreadComposer::new(SpreadOrder::Ltr)
            .with_gutter(8)
            .with_background(0xFF);
        let composed = composer
            .compose_pair(
                (l_gray, l.display_width, l.display_height),
                (r_gray, r.display_width, r.display_height),
                canvas_w,
                canvas_h,
            )
            .ok()?;
        let mut pixels = composed.pixels;
        if dark_mode {
            for p in &mut pixels {
                *p = 255u8.saturating_sub(*p);
            }
        }
        pixels
    } else {
        // Single-sided spread fallback (e.g. cover or trailing lone page).
        let single = left.or(right)?;
        let src = single.canonical_gray.as_ref()?;
        let mut pixels = src.to_vec();
        if dark_mode {
            for p in &mut pixels {
                *p = 255u8.saturating_sub(*p);
            }
        }
        return Some(pack_upright_buffer_to_fb(
            &pixels,
            single.display_width,
            single.display_height,
            canvas_w,
            canvas_h,
            fb_spec,
            paper,
            generation,
        ));
    };

    if canvas.len() != (canvas_w as usize) * (canvas_h as usize) {
        canvas.resize((canvas_w as usize) * (canvas_h as usize), paper);
    }
    let preencoded = preencode_native_gray(
        &canvas,
        canvas_w,
        canvas_h,
        fb_spec.rotation as u16,
        fb_spec.invert,
        fb_spec.width as usize,
    );
    Some(GrayImageRef::from_preencoded(
        Arc::from(preencoded),
        fb_spec,
        generation,
        SurfaceClass::PhotoRaw,
    ))
}

/// Split a wide landscape two-page spread into two portrait half-frames in reading
/// order via [`kindle_imaging::DoubleSpreadComposer::split_wide_spread`] (ideal for KPW6).
#[allow(clippy::too_many_arguments)]
pub fn split_wide_spread_to_fb(
    canonical_gray: &[u8],
    src_w: u32,
    src_h: u32,
    rtl: bool,
    fb_spec: FrameRenderSpec,
    dither: SpatialDither,
    dark_mode: bool,
    generation: u64,
) -> Option<[GrayImageRef; 2]> {
    if !DoubleSpreadComposer::is_wide_spread(src_w, src_h) {
        return None;
    }
    let rotation = Rotation::from_degrees(fb_spec.rotation);
    let (canvas_w, canvas_h) = match rotation {
        Rotation::Deg0 | Rotation::Deg180 => (fb_spec.width, fb_spec.height),
        Rotation::Deg90 | Rotation::Deg270 => (fb_spec.height, fb_spec.width),
    };
    let composer = DoubleSpreadComposer::new(if rtl {
        SpreadOrder::Rtl
    } else {
        SpreadOrder::Ltr
    })
    .with_background(0xFF);
    let [mut first, mut second] = composer
        .split_wide_spread(canonical_gray, src_w, src_h, canvas_w, canvas_h)
        .ok()?;
    for half in [&mut first, &mut second] {
        let _ = apply_spatial_dither(
            &mut half.pixels,
            half.width as usize,
            half.height as usize,
            dither,
        );
        if dark_mode {
            for p in &mut half.pixels {
                *p = 255u8.saturating_sub(*p);
            }
        }
    }
    let paper = if dark_mode { 0x00 } else { 0xFF };
    let img0 = pack_upright_buffer_to_fb(
        &first.pixels,
        first.width,
        first.height,
        canvas_w,
        canvas_h,
        fb_spec,
        paper,
        generation,
    );
    let img1 = pack_upright_buffer_to_fb(
        &second.pixels,
        second.width,
        second.height,
        canvas_w,
        canvas_h,
        fb_spec,
        paper,
        generation.wrapping_add(1),
    );
    Some([img0, img1])
}

/// Decode a manga page through `kindle-imaging` and pre-encode it into the exact
/// native framebuffer scanout buffer described by `fb_spec` (`SurfaceClass::PhotoRaw`).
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
/// white paper canvas and rotate + polarity-encode via `kindle_imaging::preencode_native_gray`.
pub fn preencode_upright_gray_image(
    upright: &GrayImage,
    fb_spec: FrameRenderSpec,
    generation: u64,
) -> GrayImageRef {
    let rotation = Rotation::from_degrees(fb_spec.rotation);
    let (canvas_w, canvas_h) = match rotation {
        Rotation::Deg0 | Rotation::Deg180 => (fb_spec.width, fb_spec.height),
        Rotation::Deg90 | Rotation::Deg270 => (fb_spec.height, fb_spec.width),
    };
    pack_upright_buffer_to_fb(
        upright.as_raw(),
        upright.width(),
        upright.height(),
        canvas_w,
        canvas_h,
        fb_spec,
        0xFF,
        generation,
    )
}

#[allow(clippy::too_many_arguments)]
fn pack_upright_buffer_to_fb(
    src_raw: &[u8],
    src_w: u32,
    src_h: u32,
    canvas_w: u32,
    canvas_h: u32,
    fb_spec: FrameRenderSpec,
    paper_luma: u8,
    generation: u64,
) -> GrayImageRef {
    let cw = canvas_w as usize;
    let ch = canvas_h as usize;
    let sw = src_w as usize;
    let sh = src_h as usize;

    let preencoded = if sw == cw && sh == ch && src_raw.len() == cw * ch {
        preencode_native_gray(
            src_raw,
            canvas_w,
            canvas_h,
            fb_spec.rotation as u16,
            fb_spec.invert,
            fb_spec.width as usize,
        )
    } else {
        let mut canvas = vec![paper_luma; cw * ch];
        let ox = cw.saturating_sub(sw) / 2;
        let oy = ch.saturating_sub(sh) / 2;
        let copy_w = sw.min(cw);
        let copy_h = sh.min(ch);
        for sy in 0..copy_h {
            let src_start = sy * sw;
            let dst_start = (oy + sy) * cw + ox;
            if src_start + copy_w <= src_raw.len() && dst_start + copy_w <= canvas.len() {
                canvas[dst_start..dst_start + copy_w]
                    .copy_from_slice(&src_raw[src_start..src_start + copy_w]);
            }
        }
        preencode_native_gray(
            &canvas,
            canvas_w,
            canvas_h,
            fb_spec.rotation as u16,
            fb_spec.invert,
            fb_spec.width as usize,
        )
    };

    if preencoded.is_empty() {
        let paper = encode_native_gray(paper_luma, fb_spec.invert);
        let fallback = vec![paper; (fb_spec.width as usize) * (fb_spec.height as usize)];
        return GrayImageRef::from_preencoded(
            Arc::from(fallback),
            fb_spec,
            generation,
            SurfaceClass::PhotoRaw,
        );
    }

    GrayImageRef::from_preencoded(
        Arc::from(preencoded),
        fb_spec,
        generation,
        SurfaceClass::PhotoRaw,
    )
}

fn build_synthetic_gray_buffer(
    page_index: usize,
    total_pages: usize,
    cw: u32,
    ch: u32,
) -> (u32, u32, Vec<u8>) {
    let w = cw as usize;
    let h = ch as usize;
    let mut raw = vec![0xF4u8; w * h];

    let margin_x = (w / 18).max(16);
    let margin_y = (h / 22).max(16);
    let gutter = (w / 48).max(10);
    let inner_w = w.saturating_sub(margin_x * 2);
    let inner_h = h.saturating_sub(margin_y * 2);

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

    (cw, ch, raw)
}

/// Deterministic fallback synthetic manga page pre-encoded to `fb_spec`.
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
    let (_, _, raw) = build_synthetic_gray_buffer(page_index, total_pages, cw, ch);
    let mut gray = GrayImage::from_raw(cw, ch, raw).expect("synthetic page dimensions");
    let _ = apply_dither_inplace(&mut gray, dither);
    preencode_upright_gray_image(&gray, fb_spec, generation)
}
