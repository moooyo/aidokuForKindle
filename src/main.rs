mod bootstrap_fonts;
mod bootstrap_lifecycle;
mod bootstrap_metrics;
mod bootstrap_presentation;
mod bootstrap_startup;
mod hot_pages;
mod sleep_cover_protocol;
mod sleep_cover_runtime;

use std::{
    cell::{Cell, RefCell},
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use aidoku_kindle::{
    app::{App, AppOptions},
    gestures::PointerPagination,
    platform::{DeviceProfile, Platform, PointerInput, PointerObserver, PointerPhase},
    ui::{AppWindow, Commands, State},
};
use anyhow::{Context, Result, bail};
use clap::Parser;
use serde::{Deserialize, Serialize};
use slint::ComponentHandle;

use bootstrap_fonts::Fonts;
use bootstrap_startup::{ApplicationSlot, Startup};

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
static FONT_INITIALIZATIONS: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Parser)]
#[command(name = "aidoku", version, about = "Independent Kindle manga reader")]
struct Arguments {
    /// Internal exclusive startup portrait publication for the owning launcher.
    #[arg(long, hide = true)]
    capture_native_portrait: bool,

    /// Include the optional sleep capability in the owned startup transaction.
    #[arg(long, hide = true)]
    capture_sleep_capability: bool,

    /// Authorize fresh portrait metadata for the launcher's current sleep epoch.
    #[arg(long, hide = true)]
    authorize_native_portrait_resume: Option<u64>,

    /// Internal bounded powerd observation used by the installed launcher.
    #[arg(long, hide = true)]
    native_power_state: bool,

    /// Limit one launcher powerd query without entering the application runtime.
    #[arg(long, hide = true, default_value_t = 700, value_parser = clap::value_parser!(u64).range(1..=700))]
    native_power_state_timeout_ms: u64,

    /// Keep preparation after the initial completion barrier for controlled A/B runs.
    #[arg(long, hide = true)]
    startup_serial_preparation: bool,

    /// Allow background covers to compete with the first Library render in A/B runs.
    #[arg(long, hide = true)]
    startup_eager_covers: bool,

    /// Print the six startup settings without opening the library or accessing the display.
    #[arg(long)]
    print_startup_options: bool,

    /// Select a design profile, not a declaration of hardware compatibility.
    #[arg(long, default_value = "pw5")]
    device: DeviceProfile,

    /// Use native Kindle framebuffer and touch input instead of the desktop.
    #[arg(long)]
    kindle: bool,

    /// Use an isolated demonstration catalog without authenticated source writes.
    #[arg(long)]
    demo: bool,

    /// Disable network operations and read locally available content only.
    #[arg(long)]
    offline: bool,

    /// Open a named application screen.
    #[arg(long, default_value = "library", value_parser = ["library", "sources", "catalog", "search", "history", "settings", "detail", "reader", "downloads"])]
    screen: String,

    /// Use a landscape viewport and the supported landscape reader layout.
    #[arg(long)]
    landscape: bool,

    /// Restore the persisted navigation checkpoint after a managed sleep fallback.
    #[arg(long)]
    resume: bool,

    /// Override the per-user metadata and content directory.
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Save a final PNG plus metadata and state JSON sidecars.
    #[arg(long)]
    capture: Option<PathBuf>,

    /// Save application state without rendering an additional screenshot.
    #[arg(long)]
    state_output: Option<PathBuf>,

    /// Save bounded software timing after exit, relative to the first Rust main entry.
    #[arg(long)]
    performance_trace: Option<PathBuf>,

    /// Allow up to 15 seconds for visible cover publication before a capture.
    #[arg(long)]
    capture_settle_covers: bool,

    /// Replay timed JSON intents and real Slint logical pointer events.
    #[arg(long)]
    actions: Option<PathBuf>,

    /// Quit after this many milliseconds in the event loop.
    #[arg(long)]
    exit_after_ms: Option<u64>,

    /// Import a local comic file or directory through the application adapter.
    #[arg(long)]
    import: Option<PathBuf>,
}

impl Arguments {
    /// Fast parser for the fixed launcher command line so normal Kindle boots
    /// skip constructing `clap::Command` (~15–25 ms warm / ~80 ms cold).
    /// Any unfamiliar, duplicated, or malformed argument falls back to `clap`.
    fn parse_or_fast() -> Self {
        Self::try_parse_fast(std::env::args_os().skip(1)).unwrap_or_else(Self::parse)
    }

    fn try_parse_fast(mut args: impl Iterator<Item = std::ffi::OsString>) -> Option<Self> {
        let mut parsed = Self {
            capture_native_portrait: false,
            capture_sleep_capability: false,
            authorize_native_portrait_resume: None,
            native_power_state: false,
            native_power_state_timeout_ms: 700,
            startup_serial_preparation: false,
            startup_eager_covers: false,
            print_startup_options: false,
            device: DeviceProfile::Pw5,
            kindle: false,
            demo: false,
            offline: false,
            screen: "library".to_owned(),
            landscape: false,
            resume: false,
            data_dir: None,
            capture: None,
            state_output: None,
            performance_trace: None,
            capture_settle_covers: false,
            actions: None,
            exit_after_ms: None,
            import: None,
        };
        let mut seen_device = false;
        let mut seen_data_dir = false;
        let mut seen_trace = false;
        while let Some(arg) = args.next() {
            let flag = arg.to_str()?;
            match flag {
                "--kindle" => {
                    if parsed.kindle {
                        return None;
                    }
                    parsed.kindle = true;
                }
                "--resume" => {
                    if parsed.resume {
                        return None;
                    }
                    parsed.resume = true;
                }
                "--offline" => {
                    if parsed.offline {
                        return None;
                    }
                    parsed.offline = true;
                }
                "--device" => {
                    if seen_device {
                        return None;
                    }
                    let value = args.next()?;
                    let value = value.to_str()?;
                    parsed.device = parse_device_profile_fast(value)?;
                    seen_device = true;
                }
                "--data-dir" => {
                    if seen_data_dir {
                        return None;
                    }
                    let value = args.next()?;
                    if value.is_empty() || value.to_str().is_some_and(|s| s.starts_with('-')) {
                        return None;
                    }
                    parsed.data_dir = Some(PathBuf::from(value));
                    seen_data_dir = true;
                }
                "--performance-trace" => {
                    if seen_trace {
                        return None;
                    }
                    let value = args.next()?;
                    if value.is_empty() || value.to_str().is_some_and(|s| s.starts_with('-')) {
                        return None;
                    }
                    parsed.performance_trace = Some(PathBuf::from(value));
                    seen_trace = true;
                }
                _ => return None,
            }
        }
        Some(parsed)
    }
}

fn parse_device_profile_fast(value: &str) -> Option<DeviceProfile> {
    match value {
        "pw5" | "paperwhite5" => Some(DeviceProfile::Pw5),
        "pw6" | "paperwhite6" => Some(DeviceProfile::Pw6),
        "scribe" | "scribe1" | "scribe2022" => Some(DeviceProfile::Scribe),
        "scribe2" | "scribe2024" => Some(DeviceProfile::Scribe2),
        "scribe3" | "scribe2025" => Some(DeviceProfile::Scribe3),
        "scribe3-nofrontlight" => Some(DeviceProfile::Scribe3NoFrontlight),
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScriptAction {
    at_ms: u64,
    section: String,
    action: String,
    #[serde(default)]
    value: String,
}

#[derive(Serialize)]
struct CaptureMetadata {
    route: String,
    profile: String,
    backend: &'static str,
    design_logical_size: [u32; 2],
    logical_size: [u32; 2],
    window_size: [u32; 2],
    snapshot_size: [u32; 2],
    scale_factor: f32,
    landscape: bool,
    rotation_degrees: u16,
    refresh_count: u64,
    last_refresh: aidoku_kindle::platform::RefreshKind,
    process_id: u32,
    font_initializations: u64,
    lifecycle: aidoku_kindle::platform::SleepStatus,
}

fn main() -> std::process::ExitCode {
    #[cfg(feature = "startup-stage-diagnostics")]
    aidoku_kindle::reader_timing::startup_stage_main_entry();
    if let Some(code) = aidoku_kindle::resident::keeper_entry() {
        return code;
    }
    let process_entry = Instant::now();
    let arguments = Arguments::parse_or_fast();
    if arguments.print_startup_options {
        let directory = arguments
            .data_dir
            .clone()
            .map(Ok)
            .unwrap_or_else(|| default_data_dir(arguments.kindle));
        return match directory {
            Ok(directory) => {
                print!("{}", read_startup_options(&directory, arguments.demo));
                std::process::ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("aidoku: {error:#}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    let result =
        aidoku_kindle::reader_timing::enable(arguments.performance_trace.as_deref(), process_entry)
            .and_then(|()| run(arguments));
    let trace_result = aidoku_kindle::reader_timing::finish(result.is_ok());
    match result.and(trace_result) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("aidoku: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run(arguments: Arguments) -> Result<()> {
    install_shutdown_signals()?;
    if arguments.capture_sleep_capability && !arguments.capture_native_portrait {
        bail!("The sleep capability requires startup portrait publication");
    }
    if arguments.capture_native_portrait || arguments.authorize_native_portrait_resume.is_some() {
        if !arguments.kindle
            || arguments.native_power_state
            || (arguments.capture_native_portrait
                && arguments.authorize_native_portrait_resume.is_some())
        {
            bail!("A native portrait helper requires one exclusive Kindle publication action");
        }
        #[cfg(all(feature = "kindle", target_os = "linux"))]
        {
            if arguments.capture_native_portrait {
                if arguments.capture_sleep_capability {
                    let supported =
                        aidoku_kindle::native_presentation::capture_startup_with_sleep_capability(
                            arguments.device,
                            || STOP_REQUESTED.load(Ordering::Acquire),
                        )?;
                    println!("PUBLISHED {}", u8::from(supported));
                    return Ok(());
                }
                aidoku_kindle::native_presentation::capture_startup(arguments.device, || {
                    STOP_REQUESTED.load(Ordering::Acquire)
                })?;
            } else {
                aidoku_kindle::native_presentation::authorize_resume(
                    arguments.authorize_native_portrait_resume.unwrap(),
                    || STOP_REQUESTED.load(Ordering::Acquire),
                )?;
            }
            println!("PUBLISHED");
            return Ok(());
        }
        #[cfg(not(all(feature = "kindle", target_os = "linux")))]
        bail!("Native portrait publication requires the Linux Kindle backend");
    }
    if arguments.native_power_state {
        let state = aidoku_kindle::platform::query_native_power_state(
            Duration::from_millis(arguments.native_power_state_timeout_ms),
            || STOP_REQUESTED.load(Ordering::Acquire),
        )?;
        println!("{state}");
        return Ok(());
    }
    let actions = load_actions(arguments.actions.as_deref())?;
    let deadline = automatic_deadline(&arguments, &actions)?;
    let data_dir = arguments
        .data_dir
        .clone()
        .map(Ok)
        .unwrap_or_else(|| default_data_dir(arguments.kindle))?;
    fs::create_dir_all(&data_dir).context("Create the application data directory")?;
    let startup_options = read_startup_options(&data_dir, arguments.demo);
    startup_options.record_selection();
    bootstrap_lifecycle::install_signal_wakeup(None)?;
    let platform = Rc::new(Platform::new(arguments.device, arguments.kindle)?);
    let prepare_library_toolbar = arguments.kindle
        && !arguments.demo
        && !arguments.resume
        && arguments.screen == "library"
        && !arguments.startup_serial_preparation;
    let ordinary_library =
        prepare_library_toolbar && arguments.import.is_none() && !arguments.startup_eager_covers;
    // Keep a configured prewarm's original post-SEND admission window. Other
    // routes and unmanaged launches continue to use the normal yielded startup.
    let prime_library = ordinary_library
        && startup_options.prewarm == 0
        && std::env::var_os("AIDOKU_MANAGED_LIBRARY").as_deref() == Some("1".as_ref());
    platform.set_startup_render_priority(
        arguments.kindle
            && arguments.screen == "library"
            && !arguments.resume
            && !arguments.startup_eager_covers,
    );
    aidoku_kindle::reader_timing::mark("platform_initialized");
    if STOP_REQUESTED.load(Ordering::Relaxed) {
        return Ok(());
    }
    // Stage the Kindle fallback font and SLINT_DEFAULT_FONT while single-threaded
    // so direct-shelf SQLite/toolbar workers can overlap backend installation.
    platform.stage_default_font(Fonts::bootstrap_bytes())?;
    let direct_shelf_eligible = ordinary_library
        && arguments.capture.is_none()
        && arguments.state_output.is_none()
        && aidoku_kindle::startup_style::cached_hit(&data_dir, arguments.demo);
    let startup_data_dir = data_dir.clone();
    let startup = Rc::new(RefCell::new(Startup::new_deferred(
        AppOptions {
            data_dir,
            startup_options,
            demo: arguments.demo,
            offline: arguments.offline,
            initial_screen: arguments.screen,
            landscape: arguments.landscape,
            resume: arguments.resume,
        },
        arguments.device,
        arguments.import,
        platform.sleep_status().frame_send_count,
        if ordinary_library {
            startup_options.prewarm
        } else {
            0
        },
    )));
    if direct_shelf_eligible {
        // Overlap SQLite/cache open and the LIPC toolbar probe with native
        // backend installation, Slint window construction, and font registration.
        startup
            .borrow_mut()
            .begin_direct_shelf_workers(&platform)?;
    }
    if let Err(error) = platform.install_backend_with_staged_font() {
        startup.borrow_mut().finish();
        return Err(error);
    }
    aidoku_kindle::reader_timing::mark("startup_backend_installed");
    if let Err(error) = bootstrap_lifecycle::install_signal_wakeup(platform.signal_wakeup_fd()) {
        startup.borrow_mut().finish();
        return Err(error);
    }
    let ui = AppWindow::new().context("Create the application window")?;
    startup.borrow().bind_window(&ui);
    ui.global::<State>()
        .set_optimized_library_projection(startup_options.first_layout_optimized);
    aidoku_kindle::reader_timing::mark("startup_window_constructed");
    if !direct_shelf_eligible {
        Fonts::register_bootstrap(&ui)?;
        aidoku_kindle::reader_timing::mark("startup_bootstrap_font_registered");
    }
    let is_scribe = arguments.device.is_scribe();
    ui.global::<State>().set_large_screen(is_scribe);
    ui.global::<aidoku_kindle::ui::KindleTheme>()
        .set_scribe(is_scribe);
    ui.global::<State>().set_landscape(arguments.landscape);
    let (width, height) = platform.runtime_logical_size(arguments.landscape);
    ui.set_canvas_width(width as f32);
    ui.set_canvas_height(height as f32);
    platform.configure_window(ui.window(), arguments.landscape)?;
    aidoku_kindle::startup_icons::sync(&ui, arguments.device.is_scribe());
    if !direct_shelf_eligible {
        bootstrap_presentation::configure_startup(&ui, &startup_data_dir, arguments.demo)?;
    }
    let app: ApplicationSlot = Rc::new(RefCell::new(None));
    {
        let ui_weak = ui.as_weak();
        ui.global::<Commands>()
            .on_action(move |section, action, _| {
                if section == "app"
                    && action == "exit"
                    && let Some(ui) = ui_weak.upgrade()
                {
                    ui.global::<Commands>().invoke_exit_requested();
                }
            });
    }
    let pointer_observer = pagination_observer(&ui, &app, &platform);
    platform.install_input_observer(ui.window(), pointer_observer.clone())?;

    let failures = Rc::new(RefCell::new(Vec::<String>::new()));
    let quitting = Rc::new(Cell::new(false));
    let startup_rendered = Arc::new(AtomicBool::new(false));
    let rendering_notifier = {
        let startup_rendered = startup_rendered.clone();
        ui.window()
            .set_rendering_notifier(move |state, _| {
                if matches!(state, slint::RenderingState::AfterRendering) {
                    startup_rendered.store(true, Ordering::Release);
                }
            })
            .is_ok()
    };
    let capture_attempted = Rc::new(Cell::new(false));
    let capture_settle_covers = arguments.capture_settle_covers;
    let capture_path = arguments.capture;
    let state_path = arguments.state_output;
    let state_attempted = Rc::new(Cell::new(false));
    let started = Instant::now();
    let startup_ready_elapsed = Rc::new(Cell::new(None::<Duration>));
    let lifecycle = Rc::new(RefCell::new(bootstrap_lifecycle::Coordinator::new(
        arguments.kindle,
    )));
    bootstrap_metrics::observe(
        &platform,
        &ui,
        &startup,
        &app,
        &lifecycle,
        !arguments.startup_serial_preparation,
        prepare_library_toolbar,
        prime_library,
        ordinary_library && startup_options.last_cover_grace,
    );
    let advance_startup: Rc<RefCell<dyn FnMut() -> bool>> = {
        let ui = ui.as_weak();
        let app = Rc::downgrade(&app);
        let platform = Rc::downgrade(&platform);
        let lifecycle = lifecycle.clone();
        let startup = startup.clone();
        let rendered = startup_rendered.clone();
        let ready_elapsed = startup_ready_elapsed.clone();
        let failures = failures.clone();
        let quitting = quitting.clone();
        Rc::new(RefCell::new(move || {
            if !lifecycle.borrow().application_work_allowed() {
                return false;
            }
            if ready_elapsed.get().is_some() {
                return true;
            }
            if startup.borrow().failed() {
                return false;
            }
            let (Some(ui), Some(app), Some(platform)) =
                (ui.upgrade(), app.upgrade(), platform.upgrade())
            else {
                return false;
            };
            let result = startup.borrow_mut().advance(
                &ui,
                &platform,
                &app,
                rendered.load(Ordering::Acquire),
                rendering_notifier,
            );
            match result {
                Ok(true) => {
                    ready_elapsed.set(Some(lifecycle.borrow().active_elapsed(started)));
                    lifecycle
                        .borrow()
                        .publish_initial(app.borrow().as_ref(), &platform);
                    true
                }
                Ok(false) => false,
                Err(error) => {
                    failures
                        .borrow_mut()
                        .push(format!("Startup failed: {error:#}"));
                    if let Some(app) = app.borrow().as_ref() {
                        app.borrow_mut().shutdown();
                    }
                    startup.borrow_mut().fail(&ui, &platform);
                    if deadline.is_some() {
                        request_quit(&quitting, &failures);
                    }
                    false
                }
            }
        }))
    };
    {
        let ui_weak = ui.as_weak();
        let startup = startup.clone();
        let platform = platform.clone();
        let lifecycle = lifecycle.clone();
        let quitting = quitting.clone();
        let failures = failures.clone();
        ui.global::<Commands>().on_exit_requested(move || {
            if quitting.get() {
                return;
            }
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            startup.borrow_mut().cancel();
            // Commands can request exit while dispatch still owns RefMut<App>.
            // Retire the renderer now; the post-loop path hides the App scene.
            if let Err(error) = lifecycle.borrow_mut().cancel_cover(None, &platform) {
                failures
                    .borrow_mut()
                    .push(format!("Cancel sleep presentation failed: {error:#}"));
            }
            // Match BiliComics: exit without presenting another application frame.
            // Resource draining runs after this callback releases any App borrow.
            platform.cancel_reader_frame();
            ui.global::<State>().set_exiting(true);
            lifecycle.borrow().announce_ordinary_exit();
            aidoku_kindle::reader_timing::mark("exit_requested");
            request_quit(&quitting, &failures);
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.window().on_close_requested(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.global::<Commands>()
                    .invoke_action("app".into(), "exit".into(), "".into());
            }
            slint::CloseRequestResponse::KeepWindowShown
        });
    }
    {
        let ui_weak = ui.as_weak();
        let app = Rc::downgrade(&app);
        let platform = Rc::downgrade(&platform);
        let lifecycle = lifecycle.clone();
        let quitting = quitting.clone();
        let failures = failures.clone();
        let advance_startup = advance_startup.clone();
        ui.global::<Commands>().on_job_ready(move || {
            if quitting.get() {
                return;
            }
            let (Some(ui), Some(app), Some(platform)) =
                (ui_weak.upgrade(), app.upgrade(), platform.upgrade())
            else {
                return;
            };
            if STOP_REQUESTED.load(Ordering::Acquire) {
                retire_sleep_cover(&lifecycle, &app, &platform, &failures);
                lifecycle.borrow().announce_ordinary_exit();
                request_quit(&quitting, &failures);
                return;
            }
            // Handle a pending sleep before accepting a worker result. This
            // event must preserve the same ownership gate as the poll timer.
            let application = app.borrow().clone();
            if let Err(error) = lifecycle
                .borrow_mut()
                .drive(&ui, application.as_ref(), &platform)
            {
                failures
                    .borrow_mut()
                    .push(format!("Lifecycle job-ready failed: {error:#}"));
                request_quit(&quitting, &failures);
                return;
            }
            if !lifecycle.borrow().application_work_allowed() {
                if let Some(app) = application {
                    app.borrow().acknowledge_foreground_jobs_ready();
                }
                return;
            }
            let ready = (advance_startup.borrow_mut())();
            let application = app.borrow().clone();
            if ready && let Some(application) = application {
                application.borrow_mut().poll_foreground_jobs();
            }
        });
    }
    let poll_timer = slint::Timer::default();
    {
        let ui = ui.as_weak();
        let app = Rc::downgrade(&app);
        let platform_weak = Rc::downgrade(&platform);
        let lifecycle = lifecycle.clone();
        let quitting = quitting.clone();
        let failures = failures.clone();
        platform.install_control_callback(move || {
            if quitting.get() {
                return;
            }
            let (Some(ui), Some(app), Some(platform)) =
                (ui.upgrade(), app.upgrade(), platform_weak.upgrade())
            else {
                return;
            };
            if STOP_REQUESTED.load(Ordering::Acquire) {
                retire_sleep_cover(&lifecycle, &app, &platform, &failures);
                lifecycle.borrow().announce_ordinary_exit();
                request_quit(&quitting, &failures);
                return;
            }
            let application = app.borrow().clone();
            if let Err(error) = lifecycle
                .borrow_mut()
                .drive(&ui, application.as_ref(), &platform)
            {
                failures
                    .borrow_mut()
                    .push(format!("Lifecycle control failed: {error:#}"));
                request_quit(&quitting, &failures);
            }
        })?;
    }
    {
        let ui = ui.as_weak();
        let app = app.clone();
        let platform = platform.clone();
        let failures = failures.clone();
        let quitting = quitting.clone();
        let capture_attempted = capture_attempted.clone();
        let capture_path = capture_path.clone();
        let state_path = state_path.clone();
        let state_attempted = state_attempted.clone();
        let pointer_observer = pointer_observer.clone();
        let lifecycle = lifecycle.clone();
        let advance_startup = advance_startup.clone();
        let startup_ready_elapsed = startup_ready_elapsed.clone();
        let next_action = Cell::new(0usize);
        poll_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(50),
            move || {
                if quitting.get() {
                    return;
                }
                let Some(ui) = ui.upgrade() else {
                    return;
                };
                if STOP_REQUESTED.load(Ordering::Acquire) {
                    retire_sleep_cover(&lifecycle, &app, &platform, &failures);
                    lifecycle.borrow().announce_ordinary_exit();
                    request_quit(&quitting, &failures);
                    return;
                }
                let application = app.borrow().clone();
                if let Err(error) =
                    lifecycle
                        .borrow_mut()
                        .drive(&ui, application.as_ref(), &platform)
                {
                    failures
                        .borrow_mut()
                        .push(format!("Lifecycle poll failed: {error:#}"));
                    request_quit(&quitting, &failures);
                    return;
                }
                if !lifecycle.borrow().active() {
                    return;
                }
                if !lifecycle.borrow().application_work_allowed()
                    || !(advance_startup.borrow_mut())()
                {
                    return;
                }
                let Some(app) = app.borrow().clone() else {
                    return;
                };
                let elapsed = lifecycle
                    .borrow()
                    .active_elapsed(started)
                    .saturating_sub(startup_ready_elapsed.get().unwrap_or_default());
                while let Some(action) = actions.get(next_action.get()) {
                    if Duration::from_millis(action.at_ms) > elapsed {
                        break;
                    }
                    let result = aidoku_kindle::reader_timing::with_scripted_input(
                        action.section == "pointer",
                        || {
                            if action.section == "pointer" {
                                dispatch_pointer(
                                    ui.window(),
                                    &action.action,
                                    &action.value,
                                    &pointer_observer,
                                )
                            } else {
                                app.borrow_mut().dispatch(
                                    &action.section,
                                    &action.action,
                                    &action.value,
                                )
                            }
                        },
                    );
                    next_action.set(next_action.get() + 1);
                    if let Err(error) = result {
                        failures.borrow_mut().push(format!(
                            "Scripted {} / {} failed: {error:#}",
                            action.section, action.action
                        ));
                        request_quit(&quitting, &failures);
                        return;
                    }
                    if quitting.get() {
                        return;
                    }
                }
                app.borrow_mut().poll();
                if STOP_REQUESTED.load(Ordering::Relaxed)
                    || deadline.is_some_and(|deadline| elapsed >= deadline)
                {
                    if capture_settle_covers
                        && (capture_path.is_some() || state_path.is_some())
                        && !STOP_REQUESTED.load(Ordering::Acquire)
                        && deadline.is_some_and(|deadline| {
                            elapsed.saturating_sub(deadline) < Duration::from_secs(15)
                        })
                        && app.borrow().capture_projection_pending()
                    {
                        return;
                    }
                    if let Some(path) = capture_path.as_deref() {
                        capture_attempted.set(true);
                        if let Err(error) =
                            capture_window(&ui, path, &platform, Some(&app.borrow()))
                        {
                            failures
                                .borrow_mut()
                                .push(format!("Capture failed: {error:#}"));
                        }
                    }
                    if let Some(path) = state_path.as_deref() {
                        state_attempted.set(true);
                        if let Err(error) = save_state(&app.borrow(), path) {
                            failures
                                .borrow_mut()
                                .push(format!("State capture failed: {error:#}"));
                        }
                    }
                    request_quit(&quitting, &failures);
                }
            },
        );
    }
    let direct_shelf_ready = if direct_shelf_eligible {
        match startup
            .borrow_mut()
            .prepare_direct_shelf(&ui, &platform, &app)
        {
            Ok(true) => {
                startup_ready_elapsed.set(Some(lifecycle.borrow().active_elapsed(started)));
                true
            }
            Ok(false) => {
                if !startup.borrow().fonts_registered() {
                    Fonts::register_bootstrap(&ui)?;
                } else {
                    startup.borrow_mut().finish_deferred_fonts(&ui);
                }
                bootstrap_presentation::configure_startup(&ui, &startup_data_dir, arguments.demo)?;
                false
            }
            Err(error) => {
                failures
                    .borrow_mut()
                    .push(format!("Startup failed: {error:#}"));
                if !startup.borrow().fonts_registered() {
                    let _ = Fonts::register_bootstrap(&ui);
                } else {
                    startup.borrow_mut().finish_deferred_fonts(&ui);
                }
                bootstrap_presentation::configure_startup(&ui, &startup_data_dir, arguments.demo)?;
                if let Some(app) = app.borrow().as_ref() {
                    app.borrow_mut().shutdown();
                }
                startup.borrow_mut().fail(&ui, &platform);
                if deadline.is_some() {
                    request_quit(&quitting, &failures);
                }
                false
            }
        }
    } else {
        false
    };
    ui.show().context("Show the application window")?;
    aidoku_kindle::reader_timing::mark("window_shown");
    aidoku_kindle::reader_timing::mark("startup_window_shown");
    if !direct_shelf_ready {
        // Yield into the first-scene gate without waiting for the maintenance tick.
        startup.borrow().schedule();
    }
    lifecycle
        .borrow()
        .publish_initial(app.borrow().as_ref(), &platform);
    aidoku_kindle::reader_timing::mark("event_loop_started");
    let event_loop_result = slint::run_event_loop();
    poll_timer.stop();
    lifecycle
        .borrow_mut()
        .retire_cover_after_event_loop(app.borrow().as_ref());
    startup.borrow_mut().cancel();
    if event_loop_result.is_ok() && failures.borrow().is_empty() {
        lifecycle.borrow().announce_ordinary_exit();
    }
    let application = app.borrow().clone();
    let capture_app = application.as_ref().map(|app| app.borrow());
    if let Some(path) = capture_path.as_deref()
        && !capture_attempted.replace(true)
        && let Err(error) = capture_window(&ui, path, &platform, capture_app.as_deref())
    {
        failures
            .borrow_mut()
            .push(format!("Final capture failed: {error:#}"));
    }
    if let (Some(path), Some(app)) = (state_path.as_deref(), capture_app.as_deref())
        && !state_attempted.replace(true)
        && let Err(error) = save_state(app, path)
    {
        failures
            .borrow_mut()
            .push(format!("Final state capture failed: {error:#}"));
    }
    drop(capture_app);
    aidoku_kindle::reader_timing::mark("shutdown_started");
    let mut application_shutdown_finished = true;
    if let Some(app) = application {
        let deadline = Instant::now() + Duration::from_secs(2);
        app.borrow_mut().shutdown();
        // The loop is closed: drain owned workers without drawing an exit scene.
        // Downloads and device-policy restoration share the same bounded budget.
        loop {
            if app.borrow().shutdown_ready() {
                application_shutdown_finished = app.borrow().finish_shutdown();
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                application_shutdown_finished = false;
                eprintln!("aidoku: a bounded shutdown worker is still stopping");
                break;
            }
            std::thread::sleep(remaining.min(Duration::from_millis(20)));
        }
    }
    let startup_shutdown_finished = startup.borrow_mut().finish();
    if let Some(controller) = app.borrow().as_ref() {
        controller.borrow_mut().finish_quick_return(
            application_shutdown_finished
                && startup_shutdown_finished
                && event_loop_result.is_ok()
                && failures.borrow().is_empty()
                && bootstrap_lifecycle::display_activity_allowed(),
        );
    }
    if !startup_shutdown_finished {
        eprintln!("aidoku: a bounded startup preparation is still stopping");
    }
    aidoku_kindle::reader_timing::mark(
        if application_shutdown_finished && startup_shutdown_finished {
            "shutdown_complete"
        } else {
            "shutdown_timeout"
        },
    );
    bootstrap_lifecycle::clear_signal_wakeup();
    event_loop_result.context("Run the application event loop")?;
    if !failures.borrow().is_empty() {
        bail!("{}", failures.borrow().join("\n"));
    }
    Ok(())
}

fn pagination_observer(
    ui: &AppWindow,
    app: &ApplicationSlot,
    platform: &Rc<Platform>,
) -> PointerObserver {
    let observed_app = Rc::downgrade(app);
    let enabled_app = Rc::downgrade(app);
    let activity_platform = Rc::downgrade(platform);
    let enabled_ui = ui.as_weak();
    let ui = ui.as_weak();
    let mut pagination = PointerPagination::default();
    PointerObserver::new(
        move |input| {
            if input.phase == PointerPhase::Press
                && let Some(platform) = activity_platform.upgrade()
            {
                platform.note_user_activity();
            }
            if input.phase == PointerPhase::Cancel {
                if let Some(ui) = ui.upgrade() {
                    let state = ui.global::<State>();
                    state.set_reader_input_epoch(state.get_reader_input_epoch().wrapping_add(1));
                }
                pagination.cancel();
                return false;
            }
            if ui.upgrade().is_some_and(|ui| {
                ui.global::<State>().get_exiting() || ui.global::<State>().get_booting()
            }) {
                pagination.cancel();
                return false;
            }
            let Some(app) = observed_app
                .upgrade()
                .and_then(|slot| slot.borrow().clone())
            else {
                pagination.cancel();
                return false;
            };
            if input.phase == PointerPhase::Release {
                app.borrow_mut().dismiss_toast();
            }
            let enabled = {
                let application = app.borrow();
                let (route, modal) = application.gesture_context();
                route != "reader" && modal.is_empty()
            };
            let now = Instant::now();
            let decision = match input.phase {
                PointerPhase::Press => {
                    pagination.press(input.position.x, input.position.y, now, enabled)
                }
                PointerPhase::Move => {
                    pagination.move_to(input.position.x, input.position.y, now, enabled)
                }
                PointerPhase::Release => {
                    pagination.release(input.position.x, input.position.y, now, enabled)
                }
                PointerPhase::Cancel => {
                    pagination.cancel();
                    return false;
                }
            };
            if let Some(ui) = ui.upgrade() {
                if decision.cancel_children {
                    // This cancels the child's grab/hold without going through
                    // any native, Winit, or scripted observation hook again.
                    if let Err(error) = ui
                        .window()
                        .try_dispatch_event(slint::platform::WindowEvent::PointerExited)
                    {
                        eprintln!("aidoku: cancel child pointer input failed: {error}");
                    }
                }
                if let Some(turn) = decision.turn {
                    ui.global::<Commands>().invoke_action(
                        "page".into(),
                        "turn".into(),
                        turn.to_string().into(),
                    );
                }
            }
            decision.consume
        },
        move || {
            if enabled_ui.upgrade().is_some_and(|ui| {
                ui.global::<State>().get_exiting() || ui.global::<State>().get_booting()
            }) {
                return false;
            }
            enabled_app
                .upgrade()
                .and_then(|slot| slot.borrow().clone())
                .is_some_and(|app| {
                    let application = app.borrow();
                    let (route, modal) = application.gesture_context();
                    modal.is_empty() && (route != "reader" || application.has_toast())
                })
        },
    )
}

fn load_actions(path: Option<&Path>) -> Result<Vec<ScriptAction>> {
    let Some(path) = path else {
        return Ok(Vec::new());
    };
    let mut actions: Vec<ScriptAction> = serde_json::from_slice(
        &fs::read(path).with_context(|| format!("Read actions {}", path.display()))?,
    )
    .context("Parse the action replay array")?;
    for action in &actions {
        if action.section.trim().is_empty() || action.action.trim().is_empty() {
            bail!("Scripted actions require nonempty section and action names");
        }
        if action.section == "pointer" {
            if !matches!(
                action.action.as_str(),
                "press" | "release" | "move" | "tap" | "down" | "up" | "cancel"
            ) {
                bail!("Unsupported logical pointer operation: {}", action.action);
            }
            if action.action != "cancel" {
                pointer_position(&action.value)?;
            }
        }
    }
    actions.sort_by_key(|action| action.at_ms);
    Ok(actions)
}

fn automatic_deadline(arguments: &Arguments, actions: &[ScriptAction]) -> Result<Option<Duration>> {
    let milliseconds = match arguments.exit_after_ms {
        Some(milliseconds) => Some(milliseconds),
        None if arguments.actions.is_some() => Some(
            actions
                .last()
                .map_or(0, |action| action.at_ms)
                .checked_add(1000)
                .context("The final scripted action time is too large")?
                .max(1200),
        ),
        None if arguments.capture.is_some() || arguments.state_output.is_some() => Some(1200),
        None => None,
    };
    Ok(milliseconds.map(Duration::from_millis))
}

fn pointer_position(value: &str) -> Result<slint::LogicalPosition> {
    let (x, y) = value
        .split_once(',')
        .context("Pointer coordinates must be x,y")?;
    let (x, y) = (
        x.trim()
            .parse::<f32>()
            .context("Parse the pointer x coordinate")?,
        y.trim()
            .parse::<f32>()
            .context("Parse the pointer y coordinate")?,
    );
    if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
        bail!("Pointer coordinates must be finite and nonnegative");
    }
    Ok(slint::LogicalPosition::new(x, y))
}

fn dispatch_pointer(
    window: &slint::Window,
    action: &str,
    value: &str,
    observer: &PointerObserver,
) -> Result<()> {
    use slint::platform::{PointerEventButton, WindowEvent};
    if action == "cancel" {
        return dispatch_observed_pointer(window, WindowEvent::PointerExited, observer);
    }
    let position = pointer_position(value)?;
    match action {
        "tap" => {
            dispatch_observed_pointer(window, WindowEvent::PointerMoved { position }, observer)?;
            dispatch_observed_pointer(
                window,
                WindowEvent::PointerPressed {
                    position,
                    button: PointerEventButton::Left,
                },
                observer,
            )?;
            dispatch_observed_pointer(
                window,
                WindowEvent::PointerReleased {
                    position,
                    button: PointerEventButton::Left,
                },
                observer,
            )?;
        }
        "press" | "down" => dispatch_observed_pointer(
            window,
            WindowEvent::PointerPressed {
                position,
                button: PointerEventButton::Left,
            },
            observer,
        )?,
        "release" | "up" => dispatch_observed_pointer(
            window,
            WindowEvent::PointerReleased {
                position,
                button: PointerEventButton::Left,
            },
            observer,
        )?,
        "move" => {
            dispatch_observed_pointer(window, WindowEvent::PointerMoved { position }, observer)?
        }
        _ => bail!("Unsupported logical pointer operation: {action}"),
    }
    Ok(())
}

fn dispatch_observed_pointer(
    window: &slint::Window,
    event: slint::platform::WindowEvent,
    observer: &PointerObserver,
) -> Result<()> {
    if !PointerInput::from_window_event(&event).is_some_and(|input| observer.observe(input)) {
        window.try_dispatch_event(event)?;
    }
    Ok(())
}

fn save_state(app: &App, path: &Path) -> Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, serde_json::to_vec_pretty(&app.snapshot())?).context("Write application state")
}

fn capture_window(
    ui: &AppWindow,
    path: &Path,
    platform: &Platform,
    app: Option<&App>,
) -> Result<()> {
    if let Some(app) = app {
        app.ensure_slint_reader_image(ui);
    }
    let landscape = ui.global::<State>().get_landscape();
    let (design_width, design_height) = platform.profile().logical_size(landscape);
    let (width, height) = platform.runtime_logical_size(landscape);
    let actual = ui.window().size();
    let snapshot = ui
        .window()
        .take_snapshot()
        .context("Render the application snapshot")?;
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    image::save_buffer_with_format(
        path,
        snapshot.as_bytes(),
        snapshot.width(),
        snapshot.height(),
        image::ColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .with_context(|| format!("Write screenshot {}", path.display()))?;
    let mut state = app.map(App::snapshot).unwrap_or_else(|| {
        serde_json::json!({
            "route": "startup", "startup_failed": ui.global::<State>().get_startup_failed(),
        })
    });
    let metadata = CaptureMetadata {
        route: state["route"].as_str().unwrap_or("unknown").to_owned(),
        profile: platform.profile().id().to_owned(),
        backend: if platform.is_kindle() {
            "kindle"
        } else {
            "desktop"
        },
        design_logical_size: [design_width, design_height],
        logical_size: [width, height],
        window_size: [actual.width, actual.height],
        snapshot_size: [snapshot.width(), snapshot.height()],
        scale_factor: ui.window().scale_factor(),
        landscape,
        rotation_degrees: platform.display_rotation_degrees(),
        refresh_count: platform.refresh_count(),
        last_refresh: platform.last_refresh(),
        process_id: std::process::id(),
        font_initializations: FONT_INITIALIZATIONS.load(Ordering::Acquire),
        lifecycle: platform.sleep_status(),
    };
    fs::write(
        path.with_extension("metadata.json"),
        serde_json::to_vec_pretty(&metadata)?,
    )?;
    if let Some(object) = state.as_object_mut() {
        object.insert("capture_metadata".into(), serde_json::to_value(&metadata)?);
    }
    fs::write(
        path.with_extension("state.json"),
        serde_json::to_vec_pretty(&state)?,
    )?;
    Ok(())
}

fn retire_sleep_cover(
    lifecycle: &RefCell<bootstrap_lifecycle::Coordinator>,
    app: &ApplicationSlot,
    platform: &Platform,
    failures: &RefCell<Vec<String>>,
) {
    let application = app.borrow().clone();
    if let Err(error) = lifecycle
        .borrow_mut()
        .cancel_cover(application.as_ref(), platform)
    {
        failures
            .borrow_mut()
            .push(format!("Cancel sleep presentation failed: {error:#}"));
    }
}

fn request_quit(quitting: &Cell<bool>, failures: &RefCell<Vec<String>>) {
    if quitting.replace(true) {
        return;
    }
    if let Err(error) = slint::quit_event_loop() {
        failures
            .borrow_mut()
            .push(format!("Stop the event loop failed: {error}"));
    }
}

fn read_startup_options(
    directory: &Path,
    demo: bool,
) -> aidoku_kindle::startup_options::StartupOptions {
    use aidoku_kindle::startup_options::StartupOptions;
    if demo {
        StartupOptions::load(&directory.join("demo"))
    } else {
        StartupOptions::load(directory)
    }
}

fn default_data_dir(kindle: bool) -> Result<PathBuf> {
    if kindle {
        return Ok(PathBuf::from("/mnt/us/aidoku/data"));
    }
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var_os("APPDATA").context("The APPDATA directory is unavailable")?;
        Ok(PathBuf::from(base).join("AidokuForKindle"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(directory) = std::env::var_os("XDG_DATA_HOME") {
            return Ok(PathBuf::from(directory).join("aidoku-kindle"));
        }
        let base = std::env::var_os("HOME").context("The user home directory is unavailable")?;
        Ok(PathBuf::from(base).join(".local/share/aidoku-kindle"))
    }
}

#[cfg(unix)]
fn install_shutdown_signals() -> Result<()> {
    extern "C" fn stop(_: libc::c_int) {
        STOP_REQUESTED.store(true, Ordering::Relaxed);
        bootstrap_lifecycle::signal_poke();
    }
    // SAFETY: this handler only stores a lock-free atomic flag. It performs no
    // allocation, I/O, locking, or UI calls inside the signal context.
    unsafe {
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            if libc::signal(signal, stop as *const () as libc::sighandler_t) == libc::SIG_ERR {
                return Err(std::io::Error::last_os_error()).context("Install shutdown handlers");
            }
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn install_shutdown_signals() -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod cli_fast_path_tests {
    use super::*;

    fn fast(args: &[&str]) -> Option<Arguments> {
        Arguments::try_parse_fast(args.iter().map(std::ffi::OsString::from))
    }

    #[test]
    fn fast_cli_matches_clap_for_standard_launcher_invocations() {
        for argv in [
            &["--kindle", "--device", "scribe", "--data-dir", "/mnt/us/aidoku/data"][..],
            &["--kindle", "--device", "pw6", "--data-dir", "/tmp/d", "--resume"][..],
            &[
                "--kindle",
                "--device",
                "scribe3-nofrontlight",
                "--data-dir",
                "/tmp/d",
                "--offline",
                "--performance-trace",
                "/tmp/t.json",
            ][..],
        ] {
            let mut full = vec!["aidoku"];
            full.extend_from_slice(argv);
            let via_clap = Arguments::try_parse_from(full).unwrap();
            let via_fast = fast(argv).expect("fast parser must accept launcher invocation");
            assert_eq!(via_fast.kindle, via_clap.kindle);
            assert_eq!(via_fast.device, via_clap.device);
            assert_eq!(via_fast.data_dir, via_clap.data_dir);
            assert_eq!(via_fast.resume, via_clap.resume);
            assert_eq!(via_fast.offline, via_clap.offline);
            assert_eq!(via_fast.performance_trace, via_clap.performance_trace);
            assert_eq!(via_fast.screen, via_clap.screen);
            assert_eq!(
                via_fast.native_power_state_timeout_ms,
                via_clap.native_power_state_timeout_ms
            );
        }
    }

    #[test]
    fn fast_cli_falls_back_to_clap_for_unfamiliar_or_malformed_flags() {
        assert!(fast(&["--help"]).is_none());
        assert!(fast(&["--kindle", "--demo"]).is_none());
        assert!(fast(&["--device", "unknown"]).is_none());
        assert!(fast(&["--kindle", "--kindle"]).is_none());
        assert!(fast(&["--data-dir", "-x"]).is_none());
        assert!(fast(&["--data-dir"]).is_none());
    }
}
