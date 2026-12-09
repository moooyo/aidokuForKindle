//! Zero-Slint standalone Kindle E-ink manga client (`aidoku`).
//!
//! Fast zero-`clap` CLI entrypoint supporting:
//! - `--kindle`: native `/dev/fb0` EPDC + `evdev` touch/stylus + `SupervisorSockEndpoint` (`SCM_RIGHTS`)
//! - `--preview [addr]`: live desktop HTTP previewer (`http://127.0.0.1:7878/`)
//! - `--demo`: deterministic offline demo catalog
//! - `--offline`: disable network operations
//! - `--screen <library|browse|search|detail|reader|history|downloads|settings>`
//! - `--device <scribe|pw6>`
//! - `--data-dir <dir>`
//! - `--capture <png>`
//! - `--bench-perf <json>`
//! - `--exit-after-ms <ms>`
//! - `--import <path>`
//! - `--debug-source <mangadex|komga|wasm-aix-path> [--keyword <q>]`

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use kindle_eink_ui::{
    DisplayBackend, EinkRuntime, HeadlessBackend, PreviewConfig, RefreshIntent, Rotation,
    ThemeMetrics, serve_preview_with_event_loop,
};
use kindle_hw::profile::DeviceProfile;
use serde::Serialize;

use aidoku_kindle::domain::SourceConfig;
use aidoku_kindle::eink_ui::{
    Action, AidokuEinkApp, EinkAppConfig, Screen, load_shared_fonts, run_headless_perf_bench,
};
use aidoku_kindle::sources::{FetchPriority, RepositorySource, SourceManager};
use aidoku_kindle::store::Store;

const EXIT_TIMER_ID: u64 = 0xE170_0001;

#[derive(Clone, Debug)]
struct CliArgs {
    kindle: bool,
    preview_addr: Option<String>,
    demo: bool,
    offline: bool,
    screen: Screen,
    device: DeviceProfile,
    device_explicit: bool,
    data_dir: Option<PathBuf>,
    capture: Option<PathBuf>,
    bench_perf: Option<PathBuf>,
    exit_after_ms: Option<u64>,
    import_path: Option<PathBuf>,
    debug_source: Option<String>,
    keyword: Option<String>,
    base_url: Option<String>,
    api_key: Option<String>,
    help: bool,
}

impl Default for CliArgs {
    fn default() -> Self {
        Self {
            kindle: false,
            preview_addr: None,
            demo: false,
            offline: false,
            screen: Screen::Library,
            device: DeviceProfile::Scribe,
            device_explicit: false,
            data_dir: None,
            capture: None,
            bench_perf: None,
            exit_after_ms: None,
            import_path: None,
            debug_source: None,
            keyword: None,
            base_url: None,
            api_key: None,
            help: false,
        }
    }
}

fn parse_cli(args: impl Iterator<Item = OsString>) -> Result<CliArgs> {
    let mut iter = args.peekable();
    let mut parsed = CliArgs::default();
    while let Some(arg) = iter.next() {
        let Some(flag) = arg.to_str() else {
            bail!("non-UTF-8 CLI argument");
        };
        match flag {
            "-h" | "--help" => {
                parsed.help = true;
                return Ok(parsed);
            }
            "--kindle" => parsed.kindle = true,
            "--preview" => {
                let addr = if iter
                    .peek()
                    .and_then(|v| v.to_str())
                    .is_some_and(|s| !s.starts_with('-'))
                {
                    next_str(&mut iter, "--preview")?
                } else {
                    "127.0.0.1:7878".to_owned()
                };
                parsed.preview_addr = Some(addr);
            }
            "--demo" => parsed.demo = true,
            "--offline" => parsed.offline = true,
            "--screen" => {
                let val = next_str(&mut iter, "--screen")?;
                parsed.screen = Screen::parse(&val)
                    .with_context(|| format!("unsupported --screen value: {val}"))?;
            }
            "--device" => {
                let val = next_str(&mut iter, "--device")?;
                parsed.device = DeviceProfile::parse(&val)
                    .with_context(|| format!("unsupported --device value: {val}"))?;
                parsed.device_explicit = true;
            }
            "--data-dir" => {
                let val = next_os(&mut iter, "--data-dir")?;
                parsed.data_dir = Some(PathBuf::from(val));
            }
            "--capture" => {
                let val = next_os(&mut iter, "--capture")?;
                parsed.capture = Some(PathBuf::from(val));
            }
            "--bench-perf" => {
                let val = next_os(&mut iter, "--bench-perf")?;
                parsed.bench_perf = Some(PathBuf::from(val));
            }
            "--exit-after-ms" => {
                let val = next_str(&mut iter, "--exit-after-ms")?;
                parsed.exit_after_ms = Some(
                    val.parse::<u64>()
                        .with_context(|| format!("invalid --exit-after-ms value: {val}"))?,
                );
            }
            "--import" => {
                let val = next_os(&mut iter, "--import")?;
                parsed.import_path = Some(PathBuf::from(val));
            }
            "--debug-source" => {
                let val = next_str(&mut iter, "--debug-source")?;
                parsed.debug_source = Some(val);
            }
            "--keyword" => {
                let val = next_str(&mut iter, "--keyword")?;
                parsed.keyword = Some(val);
            }
            "--base-url" => {
                let val = next_str(&mut iter, "--base-url")?;
                parsed.base_url = Some(val);
            }
            "--api-key" => {
                let val = next_str(&mut iter, "--api-key")?;
                parsed.api_key = Some(val);
            }
            "--resume" => {
                // Accepted for launcher compatibility.
            }
            other => bail!("unknown argument: {other}"),
        }
    }
    Ok(parsed)
}

fn next_os(args: &mut impl Iterator<Item = OsString>, flag: &str) -> Result<OsString> {
    let val = args
        .next()
        .with_context(|| format!("missing value for {flag}"))?;
    if val.is_empty() {
        bail!("empty value for {flag}");
    }
    Ok(val)
}

fn next_str(args: &mut impl Iterator<Item = OsString>, flag: &str) -> Result<String> {
    let val = next_os(args, flag)?;
    val.into_string()
        .map_err(|_| anyhow::anyhow!("non-UTF-8 value for {flag}"))
}

fn default_data_dir(kindle: bool) -> Result<PathBuf> {
    if kindle {
        return Ok(PathBuf::from("/mnt/us/aidoku/data"));
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        return Ok(PathBuf::from(xdg).join("aidoku"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        return Ok(PathBuf::from(home).join(".local/share/aidoku"));
    }
    Ok(std::env::temp_dir().join("aidoku"))
}

fn print_usage() {
    println!(
        "aidoku - Native Kindle E-ink manga reader\n\
         Usage: aidoku [OPTIONS]\n\
         \n\
         Options:\n\
           --kindle                 Run on native /dev/fb0 EPDC + evdev touch/stylus\n\
           --preview [addr]         Launch interactive desktop HTTP previewer (default 127.0.0.1:7878)\n\
           --demo                   Seed and use isolated demo catalog\n\
           --offline                Disable network operations\n\
           --screen <name>          library|browse|search|detail|reader|history|downloads|settings\n\
           --device <profile>       scribe|pw6\n\
           --data-dir <dir>         Override application data directory\n\
           --capture <png>          Render initial screen and save 8-bit grayscale PNG\n\
           --bench-perf <json>      Run honest continuous-turn & first-screen benchmark\n\
           --exit-after-ms <ms>     Exit cleanly after <ms> milliseconds\n\
           --import <path>          Import local CBZ/EPUB or directory on startup\n\
           --debug-source <src>     Probe comic source (local-test|mangadex|komga|path.aix) and emit JSON\n\
           --base-url <url>         Override base URL for --debug-source komga|mangadex\n\
           --api-key <key>          Optional X-API-Key / token for --debug-source komga\n\
           --keyword <q>            Optional search keyword for --debug-source\n\
           -h, --help               Print this help"
    );
}

fn main() -> ExitCode {
    let process_start = Instant::now();
    match run(process_start) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("aidoku: {err:#}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Debug, Serialize)]
struct DebugSourceSummary {
    source: String,
    search_count: usize,
    first_manga: Option<String>,
    chapter_count: usize,
    page_count: usize,
    pages_fetched: usize,
    first_page_bytes: u64,
    total_bytes_fetched: u64,
    first_page_dimensions: Option<[u32; 2]>,
    decoded_ok: bool,
    elapsed_ms: u64,
    ok: bool,
    error: Option<String>,
}

fn resolve_debug_source_config(
    spec: &str,
    base_url_override: Option<&str>,
    api_key_override: Option<&str>,
    data_dir: &Path,
) -> Result<(
    SourceConfig,
    Option<aidoku_kindle::sources::local_test_server::LocalTestComicServer>,
)> {
    if spec.eq_ignore_ascii_case("local-test") {
        let key = api_key_override.unwrap_or("aidoku-local-test-key");
        let server =
            aidoku_kindle::sources::local_test_server::LocalTestComicServer::start(Some(key))?;
        let cfg = server.source_config();
        return Ok((cfg, Some(server)));
    }
    if spec.eq_ignore_ascii_case("mangadex") {
        return Ok((
            SourceConfig {
                id: "mangadex".into(),
                name: "MangaDex".into(),
                kind: "mangadex".into(),
                base_url: base_url_override
                    .map(str::to_owned)
                    .or_else(|| std::env::var("MANGADEX_URL").ok())
                    .unwrap_or_else(|| "https://api.mangadex.org".into()),
                username: String::new(),
                password: String::new(),
                token: String::new(),
                version: 1,
                languages: vec!["en".into(), "zh".into()],
                enabled: true,
                options: BTreeMap::new(),
            },
            None,
        ));
    }
    if spec.eq_ignore_ascii_case("komga") {
        if base_url_override.is_none() {
            let db_path = data_dir.join("aidoku.sqlite");
            if db_path.is_file()
                && let Ok(store) = Store::open(&db_path)
                && let Ok(Some(cfg)) = store.source("komga")
            {
                return Ok((cfg, None));
            }
        }
        let base_url = base_url_override
            .map(str::to_owned)
            .or_else(|| std::env::var("KOMGA_URL").ok())
            .unwrap_or_default();
        ensure!(
            !base_url.trim().is_empty(),
            "komga debug probe requires --base-url, KOMGA_URL, or a saved komga config in data-dir"
        );
        return Ok((
            SourceConfig {
                id: "komga".into(),
                name: "Komga".into(),
                kind: "komga".into(),
                base_url,
                username: std::env::var("KOMGA_USERNAME").unwrap_or_default(),
                password: std::env::var("KOMGA_PASSWORD").unwrap_or_default(),
                token: api_key_override
                    .map(str::to_owned)
                    .or_else(|| std::env::var("KOMGA_TOKEN").ok())
                    .unwrap_or_default(),
                version: 1,
                languages: vec!["en".into()],
                enabled: true,
                options: BTreeMap::new(),
            },
            None,
        ));
    }
    let candidate = Path::new(spec);
    if candidate.is_file() {
        return Ok((RepositorySource::install_local_package(candidate, data_dir)?, None));
    }
    let db_path = data_dir.join("aidoku.sqlite");
    if db_path.is_file()
        && let Ok(store) = Store::open(&db_path)
        && let Ok(Some(cfg)) = store.source(spec)
    {
        return Ok((cfg, None));
    }
    bail!(
        "unknown debug source '{spec}' (expected local-test, mangadex, komga, an installed source id, or a .aix file path)"
    );
}

fn run_debug_source(
    spec: &str,
    keyword: Option<&str>,
    base_url_override: Option<&str>,
    api_key_override: Option<&str>,
    data_dir: &Path,
) -> ExitCode {
    let started = Instant::now();
    let mut summary = DebugSourceSummary {
        source: spec.to_owned(),
        search_count: 0,
        first_manga: None,
        chapter_count: 0,
        page_count: 0,
        pages_fetched: 0,
        first_page_bytes: 0,
        total_bytes_fetched: 0,
        first_page_dimensions: None,
        decoded_ok: false,
        elapsed_ms: 0,
        ok: false,
        error: None,
    };

    let outcome = (|| -> Result<()> {
        let (config, _local_server) =
            resolve_debug_source_config(spec, base_url_override, api_key_override, data_dir)?;
        summary.source = config.id.clone();
        let manager = SourceManager::new(data_dir, std::slice::from_ref(&config))?;
        let listing = match keyword.map(str::trim).filter(|q| !q.is_empty()) {
            Some(q) => manager
                .search_page(&config.id, q, 1)
                .with_context(|| format!("search_page('{}', '{q}')", config.id))?,
            None => manager
                .browse_page(&config.id, 1, "popular")
                .with_context(|| format!("browse_page('{}', popular)", config.id))?,
        };
        summary.search_count = listing.books.len();
        let first_book = listing
            .books
            .first()
            .with_context(|| format!("source '{}' returned 0 manga results", config.id))?;
        let detailed = manager
            .details(first_book)
            .with_context(|| format!("details('{}')", first_book.id))?;
        summary.first_manga = Some(detailed.title.clone());
        let chapters = manager
            .chapters(&detailed)
            .with_context(|| format!("chapters('{}')", detailed.id))?;
        summary.chapter_count = chapters.len();
        let first_chapter = chapters
            .first()
            .with_context(|| format!("manga '{}' returned 0 chapters", detailed.title))?;
        let pages = manager
            .pages(&detailed, first_chapter)
            .with_context(|| format!("pages('{}')", first_chapter.id))?;
        summary.page_count = pages.len();
        ensure!(
            !pages.is_empty(),
            "chapter '{}' returned 0 pages",
            first_chapter.title
        );

        let fetch_limit = pages.len().min(2);
        let mut all_decoded = true;
        for (idx, page) in pages.iter().take(fetch_limit).enumerate() {
            let local_path = manager
                .fetch_page_for_source(&config.id, page, FetchPriority::Interactive, None)
                .with_context(|| format!("fetch page {idx}"))?;
            let raw = fs::read(&local_path)
                .with_context(|| format!("read fetched page {}", local_path.display()))?;
            let bytes = raw.len() as u64;
            ensure!(bytes > 0, "fetched page {idx} is 0 bytes");
            let decoded = image::load_from_memory(&raw)
                .with_context(|| format!("decode fetched page {idx} image bytes"))?
                .to_luma8();
            let (w, h) = decoded.dimensions();
            ensure!(w > 0 && h > 0, "decoded page {idx} has empty dimensions");
            let min_luma = decoded.pixels().map(|p| p[0]).min().unwrap_or(255);
            let max_luma = decoded.pixels().map(|p| p[0]).max().unwrap_or(0);
            if min_luma >= max_luma {
                all_decoded = false;
            }
            if idx == 0 {
                summary.first_page_bytes = bytes;
                summary.first_page_dimensions = Some([w, h]);
            }
            summary.pages_fetched += 1;
            summary.total_bytes_fetched += bytes;
        }
        ensure!(all_decoded, "decoded comic page had uniform/blank pixels");
        summary.decoded_ok = true;
        Ok(())
    })();

    summary.elapsed_ms = started.elapsed().as_millis() as u64;
    match outcome {
        Ok(()) => {
            summary.ok = true;
        }
        Err(err) => {
            summary.ok = false;
            summary.error = Some(format!("{err:#}"));
        }
    }

    match serde_json::to_string_pretty(&summary) {
        Ok(json) => println!("{json}"),
        Err(err) => eprintln!("aidoku: serialize debug-source summary failed: {err}"),
    }

    if summary.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn run(process_start: Instant) -> Result<ExitCode> {
    let cli = parse_cli(std::env::args_os().skip(1))?;
    if cli.help {
        print_usage();
        return Ok(ExitCode::SUCCESS);
    }

    let data_dir = match cli.data_dir {
        Some(dir) => dir,
        None => default_data_dir(cli.kindle)?,
    };
    fs::create_dir_all(&data_dir)
        .with_context(|| format!("create data directory {}", data_dir.display()))?;

    if let Some(ref debug_src) = cli.debug_source {
        return Ok(run_debug_source(
            debug_src,
            cli.keyword.as_deref(),
            cli.base_url.as_deref(),
            cli.api_key.as_deref(),
            &data_dir,
        ));
    }

    let _diag_guard = kindle_diag::init_app_diagnostics(
        &data_dir,
        "aidoku",
        env!("CARGO_PKG_VERSION"),
        option_env!("GIT_SHA").unwrap_or("dev"),
    );

    let config = EinkAppConfig {
        data_dir: data_dir.clone(),
        device: cli.device,
        demo: cli.demo,
        offline: cli.offline,
        initial_screen: cli.screen.clone(),
        import_path: cli.import_path.clone(),
    };

    if let Some(ref bench_path) = cli.bench_perf {
        let report = if cli.kindle {
            #[cfg(target_os = "linux")]
            {
                aidoku_kindle::eink_ui::run_kindle_perf_bench(config, process_start, bench_path)?
            }
            #[cfg(not(target_os = "linux"))]
            {
                bail!("--kindle is only supported on Linux");
            }
        } else {
            run_headless_perf_bench(config, process_start, bench_path)?
        };
        println!(
            "aidoku bench ({}, {}): first_screen={:.2}ms p50={:.2}ms p95={:.2}ms fast_{}_median={:.2}ms (warm={}, cold={}, {}/{} non-flashing)",
            report.backend,
            report.device,
            report.first_screen_ms,
            report.page_turn_median_ms,
            report.page_turn_p95_ms,
            report.fast_page_turn_waveform,
            report.fast_page_turn_median_ms,
            report.warm_hit_count,
            report.cold_miss_count,
            report.non_flashing_turn_count,
            report.page_turns.len()
        );
        return Ok(ExitCode::SUCCESS);
    }

    if let Some(bind_addr) = cli.preview_addr {
        let preview_cfg = PreviewConfig {
            bind_addr,
            initial_profile: config.device,
            initial_dark_mode: false,
            initial_landscape: false,
        };
        let backend = HeadlessBackend::new_for_profile(config.device, Rotation::Deg0, false);
        let geom = backend.geometry();
        let (fonts, font_info) = load_shared_fonts(&config.data_dir);
        let mut app = AidokuEinkApp::open(config, geom)?;
        app.set_font_info(font_info);
        let exit_after_ms = cli.exit_after_ms;
        serve_preview_with_event_loop(app, fonts, preview_cfg, |core| {
            // Wire non-blocking `SourceWorker` onto the preview loop's `WakePipe` `AppProxy`.
            let proxy = core.proxy();
            core.runtime_mut().app_mut().attach_worker_proxy(proxy);
            core.timers_mut()
                .schedule_after(2, Duration::from_millis(16), Action::WarmVisibleCovers);
            if let Some(ms) = exit_after_ms {
                core.timers_mut()
                    .schedule_after(EXIT_TIMER_ID, Duration::from_millis(ms), Action::Quit);
            }
        })
        .context("run desktop HTTP preview server")?;
        return Ok(ExitCode::SUCCESS);
    }

    if cli.kindle {
        #[cfg(target_os = "linux")]
        {
            run_kindle_interactive(config, cli.device_explicit, cli.exit_after_ms)?;
            return Ok(ExitCode::SUCCESS);
        }
        #[cfg(not(target_os = "linux"))]
        {
            bail!("--kindle is only supported on Linux");
        }
    }

    // Headless render / capture mode.
    let backend = HeadlessBackend::new_for_profile(config.device, Rotation::Deg0, false);
    let geom = backend.geometry();
    let (fonts, font_info) = load_shared_fonts(&config.data_dir);
    let mut app = AidokuEinkApp::open(config, geom)?;
    app.set_font_info(font_info);
    let policy = app.refresh_policy_config();
    let dark = app.prefs.night_mode;
    let theme = ThemeMetrics::for_profile(app.device, dark);
    let mut runtime = EinkRuntime::new(app, backend, theme)
        .with_fonts(fonts)
        .with_refresh_policy(policy);
    let _ = runtime.render_frame(RefreshIntent::Auto)?;

    if let Some(ref capture_path) = cli.capture {
        runtime
            .backend()
            .write_png(capture_path)
            .with_context(|| format!("write capture {}", capture_path.display()))?;
    }

    Ok(ExitCode::SUCCESS)
}

#[cfg(target_os = "linux")]
fn run_kindle_interactive(
    mut config: EinkAppConfig,
    device_explicit: bool,
    exit_after_ms: Option<u64>,
) -> Result<()> {
    use std::sync::Arc;

    use kindle_eink_ui::{
        EventLoopCore, FrontlightControl, KindleRunConfig, SysfsFrontlightBackend,
        open_hardware_with_supervisor, run_kindle_event_loop_with_stylus,
    };

    let run_cfg = KindleRunConfig::default();
    let mut hw =
        open_hardware_with_supervisor(&run_cfg).context("open Kindle hardware with supervisor")?;
    if !device_explicit {
        config.device = hw.profile;
    }

    let geom = hw.backend.geometry();
    let (fonts, font_info) = load_shared_fonts(&config.data_dir);
    let mut app = AidokuEinkApp::open(config, geom)?;
    app.set_font_info(font_info);
    let policy = app.refresh_policy_config();
    let dark = app.prefs.night_mode;
    let landscape = false;
    let theme = ThemeMetrics::for_profile_oriented(app.device, landscape, dark);

    let runtime = EinkRuntime::new(app, hw.backend, theme)
        .with_fonts(fonts)
        .with_refresh_policy(policy);

    let mut core = EventLoopCore::new(runtime)?
        .with_initial_refresh_intent(RefreshIntent::FastFirstScreen { fast_text: true })
        .with_sleep_cover_hook(|rt, allow_cover| {
            if !allow_cover {
                return Ok(false);
            }
            let _ = rt.dispatch(Action::EnterSleepCover)?;
            // Reset flag right after submitting the sleep cover so WakeReq's
            // `force_full_repaint()` immediately restores the active screen.
            rt.app_mut().sleep_cover_active = false;
            Ok(true)
        });

    if hw.profile.has_frontlight()
        && let Some(fl_backend) = SysfsFrontlightBackend::discover()
    {
        let sys_caps = fl_backend.capabilities();
        let caps = kindle_hw::frontlight::LightCapabilities {
            brightness: hw.profile.has_frontlight() && sys_caps.brightness,
            warmth: hw.profile.has_warmth() && sys_caps.warmth,
        };
        if let Ok(fl_ctrl) = FrontlightControl::with_worker(caps, Arc::new(fl_backend)) {
            core = core.with_frontlight(fl_ctrl);
        }
    }

    // Wire non-blocking `SourceWorker` onto the main loop's `WakePipe` `AppProxy`.
    let proxy = core.proxy();
    core.runtime_mut().app_mut().attach_worker_proxy(proxy);

    if let Some(ref hello) = hw.initial_hello
        && let Some(reply) = core.handle_supervisor_message(hello)?
        && let Some(ref sup) = hw.supervisor
    {
        let _ = sup.send(&reply);
    }

    // Decode any uncached visible cover PNGs right after Frame #1 paints so
    // first-screen startup never blocks on synchronous image decompression.
    core.timers_mut()
        .schedule_after(2, Duration::from_millis(16), Action::WarmVisibleCovers);

    if let Some(ms) = exit_after_ms {
        core.timers_mut()
            .schedule_after(EXIT_TIMER_ID, Duration::from_millis(ms), Action::Quit);
    }

    run_kindle_event_loop_with_stylus(
        &mut core,
        hw.touch.as_mut(),
        hw.stylus.as_mut(),
        hw.supervisor.as_ref(),
    )?;

    let root_dir = if core.runtime().app().demo {
        core.runtime()
            .app()
            .data_dir
            .parent()
            .unwrap_or(&core.runtime().app().data_dir)
            .to_path_buf()
    } else {
        core.runtime().app().data_dir.clone()
    };

    if let Some(fp) = core
        .runtime()
        .app()
        .font_info
        .as_ref()
        .map(|i| i.font_fingerprint)
        .filter(|&fp| fp != 0)
        && core.runtime().fonts().atlas().misses() > 0
    {
        let _ = core
            .runtime()
            .fonts()
            .save_warm_cache(&root_dir.join("eink-glyph-cache.bin"), fp, 256);
    }

    // Record `KHOT0001` cold-boot hot pages so `aidoku-launcher` warms cold starts.
    if std::env::var_os("AIDOKU_HOT_PAGES_PATH").is_some() {
        aidoku_kindle::hot_pages::maybe_record(aidoku_kindle::hot_pages::FLAG_CJK);
    } else {
        let hp_cfg = kindle_hot_pages::RecordConfig {
            requested_flags: aidoku_kindle::hot_pages::FLAG_CJK,
            ..kindle_hot_pages::RecordConfig::default()
        };
        let _ = kindle_hot_pages::record_current_exe(&root_dir.join("hot-pages.v1"), None, &hp_cfg);
    }

    Ok(())
}
