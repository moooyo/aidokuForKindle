//! Honest continuous-turn performance benchmark harness (`--bench-perf <json>`)
//! built on `kindle_bench::{measure_continuous_turns, percentile_ms}` measuring:
//! 1. First-screen display time (process entry -> initial Library frame presented
//!    and EPDC wait complete).
//! 2. Continuous non-flashing manga page turns starting from reset caches
//!    (`prewarmed_before_bench: false` — zero bench-only prewarming before turn 0),
//!    reporting honest P50 / P95 / max latency and `warm_hit_count` vs
//!    `cold_miss_count` produced by the live `ComicPrefetchPipeline`.

use std::fs;
use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use kindle_bench::{
    ContinuousTurnOutcome, TurnCacheStatus, measure_continuous_turns, percentile_ms,
};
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
    pub cache_status: String,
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
    pub prewarmed_before_bench: bool,
    pub warm_hit_count: usize,
    pub cold_miss_count: usize,
    pub page_turns: Vec<PageTurnSample>,
    pub non_flashing_turn_count: usize,
    pub page_turn_min_ms: f64,
    pub page_turn_median_ms: f64,
    pub page_turn_p95_ms: f64,
    pub page_turn_max_ms: f64,
    pub fast_page_turn_median_ms: f64,
    pub fast_page_turn_waveform: String,
}

/// Run the honest benchmark against any [`DisplayBackend`] (headless or real `/dev/fb0`).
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
            .save_warm_cache(&root_dir.join("eink-glyph-cache.bin"), fp, 512);
    }

    // Record `KHOT0001` startup hot pages (`hot-pages.v1`) so subsequent cold
    // boots via `aidoku-launcher` prefetch the hot ELF pages in parallel with
    // D-Bus/WM handoff instead of faulting the 9.1 MiB binary synchronously.
    #[cfg(target_os = "linux")]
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
        let hp_cfg = kindle_hot_pages::RecordConfig {
            requested_flags: crate::hot_pages::FLAG_CJK,
            ..kindle_hot_pages::RecordConfig::default()
        };
        let _ = kindle_hot_pages::record_current_exe(&root_dir.join("hot-pages.v1"), None, &hp_cfg);
    }

    // 2. Open manga reader on the primary/first book — NO bench-only prewarm!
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

    // 3. Measure 6 continuous manga page turns via `kindle_bench::measure_continuous_turns`
    //    which structurally resets caches before turn 0 (`prewarmed_before_bench = false`).
    let mut samples: Vec<PageTurnSample> = Vec::with_capacity(6);
    let mut turn_err: Option<anyhow::Error> = None;

    let continuous = measure_continuous_turns(
        "aidoku-manga-continuous",
        6,
        &mut runtime,
        |rt| {
            rt.app_mut().reset_reader_caches();
        },
        |rt, turn_index| {
            let t0 = Instant::now();
            match rt.dispatch(Action::ReaderNextPage { swipe: None }) {
                Ok(plan) => {
                    if let Err(err) = rt.backend_mut().wait_for_complete() {
                        turn_err = Some(err.into());
                    }
                    let elapsed_us = t0.elapsed().as_micros() as u64;
                    let warm = rt.app().last_page_turn_warm_hit;
                    let cache_status = if warm {
                        TurnCacheStatus::WarmHit
                    } else {
                        TurnCacheStatus::ColdMiss
                    };
                    let page_index = rt.app().reader.as_ref().map_or(0, |s| s.page_idx);
                    samples.push(PageTurnSample {
                        turn: turn_index + 1,
                        page_index,
                        elapsed_us,
                        elapsed_ms: (elapsed_us as f64) / 1000.0,
                        flashing: plan.flashing,
                        cache_status: cache_status.as_str().to_owned(),
                        waveform: format!("{:?}", plan.waveform),
                        dirty_rects: plan.rect_count as usize,
                    });
                    ContinuousTurnOutcome {
                        cache_status,
                        is_full_refresh: plan.flashing,
                    }
                }
                Err(err) => {
                    turn_err = Some(err.into());
                    ContinuousTurnOutcome::cold()
                }
            }
        },
    );
    if let Some(err) = turn_err {
        return Err(err);
    }

    let non_flash_ms: Vec<f64> = samples
        .iter()
        .filter(|s| !s.flashing)
        .map(|s| s.elapsed_ms)
        .collect();
    let min_ms = percentile_ms(&non_flash_ms, 0.0).unwrap_or(0.0);
    let median_ms = continuous.p50_ms.unwrap_or(0.0);
    let p95_ms = continuous.p95_ms.unwrap_or(0.0);
    let max_ms = continuous.max_ms.unwrap_or(0.0);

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
    let fast_median_ms = percentile_ms(&fast_ms, 50.0).unwrap_or(0.0);

    let (lw, lh) = geom.logical_size();
    let (pw, ph) = geom.canvas_size();
    let report = PerfBenchReport {
        backend: backend_name.to_owned(),
        device: theme.profile.id().to_owned(),
        logical_size: [lw, lh],
        physical_size: [pw, ph],
        first_screen_us,
        first_screen_ms: (first_screen_us as f64) / 1000.0,
        prewarmed_before_bench: continuous.prewarmed_before_bench,
        warm_hit_count: continuous.warm_hit_count,
        cold_miss_count: continuous.cold_miss_count,
        non_flashing_turn_count: continuous.non_flashing_turns,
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
    run_perf_bench_on_backend_with_info(
        "headless",
        backend,
        config,
        fonts,
        Some(info),
        process_start,
        output_path,
    )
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
