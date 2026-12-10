//! Manga cover and full-screen page decoding bridge built directly on
//! `kindle-comic-kit` (`CoverThumbStore`, `ComicPageDecoder`, `PreparedComicPage`,
//! `ZoomPanState`, `kindle_comic_kit::render`) and `kindle-imaging`.
//!
//! Zero copy-pasted `KTHM` codecs or comic frame compositors: all cover
//! thumbnails go through `kindle_comic_kit::CoverThumbStore` and all single-page,
//! zoom, panel-box, vertical-strip, double-spread, and wide-spread frame packing
//! delegates directly to `kindle_comic_kit::render`.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use anyhow::Result;
use crate::imaging::GrayImage;
use kindle_comic_kit::render::{self as kdk_render, ComicRenderOptions};
use kindle_comic_kit::{
    ComicPageDecoder, CoverThumbConfig, CoverThumbStore, DecodedGrayPage, PreparedComicPage,
    SpreadPair, ZoomPanState,
};
use kindle_eink_ui::{GrayImageRef, SurfaceClass, SurfaceGeometry};
use kindle_hw::epdc::FrameRenderSpec;
use kindle_hw::profile::DeviceProfile;
use kindle_imaging::{DoubleSpreadComposer, SpatialDither};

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

pub(crate) fn cover_versioned_key(cache_key: &str, path: &Path) -> String {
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
    thumb_dir: Option<PathBuf>,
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
            thumb_dir: None,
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
        let store = CoverThumbStore::new(thumb_dir.clone(), cfg.clone());
        Self {
            next_generation: 1,
            thumb_dir: Some(thumb_dir),
            thumb_store: Some(store),
            thumb_config: cfg,
            view_covers: HashMap::new(),
            view_cover_order: VecDeque::new(),
            pages: HashMap::new(),
            page_order: VecDeque::new(),
        }
    }

    pub fn with_cover_thumb_dir(mut self, dir: PathBuf) -> Self {
        self.thumb_dir = Some(dir.clone());
        self.thumb_store = Some(CoverThumbStore::new(dir, self.thumb_config.clone()));
        self
    }

    pub fn thumb_dir(&self) -> Option<&Path> {
        self.thumb_dir.as_deref()
    }

    pub fn thumb_config(&self) -> &CoverThumbConfig {
        &self.thumb_config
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
    // polarity already match `fb_spec` (prefetch already bakes dark_mode + dither).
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

    if let Some(ref canonical) = prepared.canonical_gray {
        let (canvas_w, canvas_h) = kdk_render::upright_canvas_size(fb_spec);
        return kdk_render::pack_upright_buffer_to_fb(
            canonical,
            prepared.display_width,
            prepared.display_height,
            canvas_w,
            canvas_h,
            fb_spec,
            dark_mode,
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
/// via [`kindle_comic_kit::render::render_zoomed_page_to_fb`].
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
    kdk_render::render_zoomed_page_to_fb(
        canonical_gray,
        src_w,
        src_h,
        zoom_pan,
        fb_spec,
        ComicRenderOptions {
            dark_mode,
            dither,
            ..ComicRenderOptions::default()
        },
        generation,
    )
}

/// Crop and enlarge a single manga panel box `(x, y, w, h)` onto the full canvas
/// via [`kindle_comic_kit::render::render_panel_box_to_fb`].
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
    kdk_render::render_panel_box_to_fb(
        canonical_gray,
        src_w,
        src_h,
        panel_box,
        fb_spec,
        ComicRenderOptions {
            dark_mode,
            dither,
            ..ComicRenderOptions::default()
        },
        generation,
    )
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
    let opts = ComicRenderOptions {
        dark_mode,
        contrast: contrast.clamp(i32::from(i8::MIN), i32::from(i8::MAX)) as i8,
        sharpen,
        dither,
        ..ComicRenderOptions::default()
    };
    let mut img = kdk_render::pack_prepared_page_with_adjustments(prepared, fb_spec, opts, generation);
    img.generation = generation;
    img
}

/// Slice a multi-image continuous vertical webtoon strip at `offset_y` via
/// [`kindle_comic_kit::render::render_vertical_strip_to_fb`].
#[allow(clippy::too_many_arguments)]
pub fn render_vertical_strip_to_fb(
    strip_pages: &[(Arc<[u8]>, u32, u32)],
    offset_y: u32,
    fb_spec: FrameRenderSpec,
    dither: SpatialDither,
    dark_mode: bool,
    contrast: i32,
    sharpen: f32,
    generation: u64,
) -> Option<GrayImageRef> {
    kdk_render::render_vertical_strip_to_fb(
        strip_pages,
        offset_y,
        fb_spec,
        ComicRenderOptions {
            dark_mode,
            contrast: contrast.clamp(i32::from(i8::MIN), i32::from(i8::MAX)) as i8,
            sharpen,
            dither,
            ..ComicRenderOptions::default()
        },
        generation,
    )
}

/// Slice a single continuous vertical strip page at `offset_y` into the full viewport.
#[allow(clippy::too_many_arguments)]
pub fn render_vertical_slice_to_fb(
    canonical_gray: Arc<[u8]>,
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
/// canvas via [`kindle_comic_kit::render::render_double_spread_to_fb`].
pub fn render_double_spread_to_fb(
    left: Option<&PreparedComicPage>,
    right: Option<&PreparedComicPage>,
    fb_spec: FrameRenderSpec,
    dither: SpatialDither,
    dark_mode: bool,
    generation: u64,
) -> Option<GrayImageRef> {
    let opts = ComicRenderOptions {
        dark_mode,
        dither,
        spread_gutter_px: 8,
        ..ComicRenderOptions::default()
    };
    if let (Some(l), Some(r)) = (left, right)
        && let (Some(l_gray), Some(r_gray)) = (&l.canonical_gray, &r.canonical_gray)
    {
        return kdk_render::render_double_spread_to_fb(
            SpreadPair::Pair {
                left: l.page_index,
                right: r.page_index,
                primary: l.page_index,
            },
            (l_gray, l.display_width, l.display_height),
            Some((r_gray, r.display_width, r.display_height)),
            false,
            fb_spec,
            opts,
            generation,
        );
    }
    let single = left.or(right)?;
    let src = single.canonical_gray.as_ref()?;
    kdk_render::render_double_spread_to_fb(
        SpreadPair::Single(single.page_index),
        (src, single.display_width, single.display_height),
        None,
        false,
        fb_spec,
        opts,
        generation,
    )
}

/// Split a wide landscape two-page spread into two portrait half-frames in reading
/// order via [`kindle_comic_kit::render::split_wide_spread_to_fb`] (ideal for KPW6).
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
    let opts = ComicRenderOptions {
        dark_mode,
        dither,
        ..ComicRenderOptions::default()
    };
    let img0 = kdk_render::split_wide_spread_to_fb(
        canonical_gray,
        src_w,
        src_h,
        rtl,
        fb_spec,
        opts,
        generation,
    )?;
    let img1 = kdk_render::split_wide_spread_to_fb(
        canonical_gray,
        src_w,
        src_h,
        !rtl,
        fb_spec,
        opts,
        generation.wrapping_add(1),
    )?;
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
    let (canvas_w, canvas_h) = kdk_render::upright_canvas_size(fb_spec);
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
/// white paper canvas via [`kindle_comic_kit::render::pack_upright_buffer_to_fb`].
pub fn preencode_upright_gray_image(
    upright: &GrayImage,
    fb_spec: FrameRenderSpec,
    generation: u64,
) -> GrayImageRef {
    let (canvas_w, canvas_h) = kdk_render::upright_canvas_size(fb_spec);
    kdk_render::pack_upright_buffer_to_fb(
        upright.as_raw(),
        upright.width(),
        upright.height(),
        canvas_w,
        canvas_h,
        fb_spec,
        false,
        generation,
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
    let (cw, ch) = kdk_render::upright_canvas_size(fb_spec);
    let (_, _, raw) = build_synthetic_gray_buffer(page_index, total_pages, cw, ch);
    let mut gray = GrayImage::from_raw(cw, ch, raw).expect("synthetic page dimensions");
    let _ = apply_dither_inplace(&mut gray, dither);
    preencode_upright_gray_image(&gray, fb_spec, generation)
}
