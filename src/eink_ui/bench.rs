//! Performance benchmark harness (`--bench-perf <json>`) measuring:
//! 1. First-screen display time (process entry -> initial Library frame presented
//!    and EPDC wait complete).
//! 2. Six non-flashing full-screen manga page turns (using pre-encoded
//!    `FrameRenderSpec` `PhotoRaw` buffers decoded through `crate::imaging`).
//!
//! Works identically on `HeadlessBackend` (CI / `test-env`) and real
//! `KindleFbBackend` (`--kindle` on physical Kindle Scribe / Paperwhite 6).

use std::fs;
use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use kindle_eink_ui::{
    DisplayBackend, EinkRuntime, FontRegistry, HeadlessBackend, RefreshIntent, Rotation,
    ThemeMetrics,
};
use kindle_hw::refresh_policy::{RefreshPolicyConfig, RefreshPreset};
use serde::Serialize;

use super::EinkAppConfig;
use super::fonts::{FontLoadInfo, load_shared_fonts};
use super::state::{Action, AidokuEinkApp, Screen};

/// Single measured manga page-turn sample.
#[derive(Clone, Debug, Serialize)]
pub struct PageTurnSample {
    pub turn: usize,
    pub page_index: usize,
    pub elapsed_us: u64,
    pub elapsed_ms: f64,
    pub flashing: bool,
    pub waveform: String,
    pub dirty_rects: usize,
}

/// Complete JSON performance report written by `--bench-perf <json>`.
#[derive(Clone, Debug, Serialize)]
pub struct PerfBenchReport {
    pub backend: String,
    pub device: String,
    pub logical_size: [u32; 2],
    pub physical_size: [u32; 2],
    pub first_screen_us: u64,
    pub first_screen_ms: f64,
    pub page_turns: Vec<PageTurnSample>,
    pub non_flashing_turn_count: usize,
    pub page_turn_min_ms: f64,
    pub page_turn_median_ms: f64,
    pub page_turn_p95_ms: f64,
    pub page_turn_max_ms: f64,
    pub fast_page_turn_median_ms: f64,
    pub fast_page_turn_waveform: String,
}

/// Run the full benchmark against any [`DisplayBackend`] (headless or real `/dev/fb0`).
pub fn run_perf_bench_on_backend<B: DisplayBackend>(
    backend_name: &str,
    backend: B,
    config: EinkAppConfig,
    fonts: FontRegistry,
    process_start: Instant,
    output_path: &Path,
) -> Result<PerfBenchReport> {
    run_perf_bench_on_backend_with_info(
        backend_name,
        backend,
        config,
        fonts,
        None,
        process_start,
        output_path,
    )
}

fn run_perf_bench_on_backend_with_info<B: DisplayBackend>(
    backend_name: &str,
    backend: B,
    mut config: EinkAppConfig,
    fonts: FontRegistry,
    font_info: Option<FontLoadInfo>,
    process_start: Instant,
    output_path: &Path,
) -> Result<PerfBenchReport> {
    let geom = backend.geometry();
    let landscape = matches!(geom.rotation, Rotation::Deg90 | Rotation::Deg270);
    let theme = ThemeMetrics::for_profile_oriented(config.device, landscape, false);

    // Ensure Library is the first screen measured for first-screen timing.
    config.initial_screen = Screen::Library;
    let mut app = AidokuEinkApp::open(config, geom)?;
    if let Some(info) = font_info {
        app.set_font_info(info);
    }
    // Configure non-flashing policy for the 6 measured page turns so no full
    // flash interferes with the 6-turn sample window.
    let mut policy = RefreshPolicyConfig::manga_default();
    policy.preset = RefreshPreset::Normal;
    policy.reader_full_every = 20;
    app.full_refresh_every = 20;

    let mut runtime = EinkRuntime::new(app, backend, theme)
        .with_fonts(fonts)
        .with_refresh_policy(policy);

    // 1. Measure real first-screen render + present + EPDC settle.
    let _first_plan = runtime.render_frame(RefreshIntent::FastFirstScreen { fast_text: true })?;
    runtime.backend_mut().wait_for_complete()?;
    let first_screen_us = process_start.elapsed().as_micros() as u64;

    if let Some(fp) = runtime
        .app()
        .font_info
        .as_ref()
        .map(|i| i.font_fingerprint)
        .filter(|&fp| fp != 0)
        && runtime.fonts().atlas().misses() > 0
    {
        let root_dir = if runtime.app().demo {
            runtime
                .app()
                .data_dir
                .parent()
                .unwrap_or(&runtime.app().data_dir)
        } else {
            &runtime.app().data_dir
        };
        let _ = runtime
            .fonts()
            .save_warm_cache(&root_dir.join("eink-glyph-cache.bin"), fp, 256);
    }

    // 2. Open manga reader on the primary/first book and prewarm 6 pages into
    // pre-encoded native `FrameRenderSpec` buffers (simulating steady-state
    // background read-ahead).
    let book_id = runtime
        .app()
        .library_books
        .first()
        .map(|b| b.id.clone())
        .unwrap_or_else(crate::demo::primary_id);
    let _ = runtime.dispatch(Action::OpenReader {
        book_id,
        chapter_id: None,
        page: Some(0),
    })?;
    runtime.backend_mut().wait_for_complete()?;
    runtime.app_mut().prewarm_reader_pages(6);

    // 3. Measure 6 consecutive non-flashing full-screen manga page turns.
    let mut samples = Vec::with_capacity(6);
    for turn in 1..=6 {
        let t0 = Instant::now();
        let plan = runtime.dispatch(Action::ReaderNextPage { swipe: None })?;
        runtime.backend_mut().wait_for_complete()?;
        let elapsed_us = t0.elapsed().as_micros() as u64;
        let page_index = runtime.app().reader.as_ref().map_or(0, |s| s.page_idx);
        samples.push(PageTurnSample {
            turn,
            page_index,
            elapsed_us,
            elapsed_ms: (elapsed_us as f64) / 1000.0,
            flashing: plan.flashing,
            waveform: format!("{:?}", plan.waveform),
            dirty_rects: plan.rect_count as usize,
        });
    }

    let mut non_flash_ms: Vec<f64> = samples
        .iter()
        .filter(|s| !s.flashing)
        .map(|s| s.elapsed_ms)
        .collect();
    non_flash_ms.sort_by(|a, b| a.total_cmp(b));

    let min_ms = non_flash_ms.first().copied().unwrap_or(0.0);
    let max_ms = non_flash_ms.last().copied().unwrap_or(0.0);
    let median_ms = if non_flash_ms.is_empty() {
        0.0
    } else if non_flash_ms.len() % 2 == 1 {
        non_flash_ms[non_flash_ms.len() / 2]
    } else {
        let mid = non_flash_ms.len() / 2;
        (non_flash_ms[mid - 1] + non_flash_ms[mid]) * 0.5
    };
    let p95_ms = if non_flash_ms.is_empty() {
        0.0
    } else {
        let idx = ((non_flash_ms.len() as f64) * 0.95).ceil() as usize;
        non_flash_ms[idx.saturating_sub(1).min(non_flash_ms.len() - 1)]
    };

    // 3b. Measure 6 consecutive Fast-mode (16-level GL16, non-flashing) turns.
    let mut fast_policy = RefreshPolicyConfig::manga_default();
    fast_policy.preset = RefreshPreset::Fast;
    fast_policy.reader_full_every = 20;
    runtime.set_refresh_policy(fast_policy);

    let mut fast_ms = Vec::with_capacity(6);
    let mut fast_waveform = String::from("None");
    for _ in 0..6 {
        let t0 = Instant::now();
        let plan = runtime.dispatch(Action::ReaderPrevPage { swipe: None })?;
        runtime.backend_mut().wait_for_complete()?;
        fast_ms.push((t0.elapsed().as_micros() as f64) / 1000.0);
        fast_waveform = format!("{:?}", plan.waveform);
    }
    fast_ms.sort_by(|a, b| a.total_cmp(b));
    let fast_median_ms = if fast_ms.is_empty() {
        0.0
    } else if fast_ms.len() % 2 == 1 {
        fast_ms[fast_ms.len() / 2]
    } else {
        let mid = fast_ms.len() / 2;
        (fast_ms[mid - 1] + fast_ms[mid]) * 0.5
    };

    let (lw, lh) = geom.logical_size();
    let (pw, ph) = geom.canvas_size();
    let report = PerfBenchReport {
        backend: backend_name.to_owned(),
        device: theme.profile.id().to_owned(),
        logical_size: [lw, lh],
        physical_size: [pw, ph],
        first_screen_us,
        first_screen_ms: (first_screen_us as f64) / 1000.0,
        non_flashing_turn_count: non_flash_ms.len(),
        page_turns: samples,
        page_turn_min_ms: min_ms,
        page_turn_median_ms: median_ms,
        page_turn_p95_ms: p95_ms,
        page_turn_max_ms: max_ms,
        fast_page_turn_median_ms: fast_median_ms,
        fast_page_turn_waveform: fast_waveform,
    };

    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(output_path, serde_json::to_vec_pretty(&report)?)
        .with_context(|| format!("write perf benchmark report {}", output_path.display()))?;
    Ok(report)
}

/// Run the performance benchmark on a deterministic [`HeadlessBackend`].
pub fn run_headless_perf_bench(
    config: EinkAppConfig,
    process_start: Instant,
    output_path: &Path,
) -> Result<PerfBenchReport> {
    let backend = HeadlessBackend::new_for_profile(config.device, Rotation::Deg0, false);
    let (fonts, info) = load_shared_fonts(&config.data_dir);
    let _ = info;
    run_perf_bench_on_backend("headless", backend, config, fonts, process_start, output_path)
}

/// Run the performance benchmark on the real Linux `/dev/fb0` [`kindle_eink_ui::KindleFbBackend`].
#[cfg(target_os = "linux")]
pub fn run_kindle_perf_bench(
    mut config: EinkAppConfig,
    process_start: Instant,
    output_path: &Path,
) -> Result<PerfBenchReport> {
    use kindle_eink_ui::KindleFbBackend;
    use kindle_hw::profile::DeviceProfile;

    let backend = KindleFbBackend::open(2).context("open /dev/fb0 KindleFbBackend")?;
    let obs = backend.observation();
    if let Some(detected) = DeviceProfile::from_native_framebuffer(obs.xres, obs.yres) {
        config.device = detected;
    }
    let (fonts, info) = load_shared_fonts(&config.data_dir);
    run_perf_bench_on_backend_with_info(
        "kindle-fb",
        backend,
        config,
        fonts,
        Some(info),
        process_start,
        output_path,
    )
}
