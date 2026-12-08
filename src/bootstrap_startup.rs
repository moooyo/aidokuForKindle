//! Present a loading scene while background workers prepare fonts and metadata.
//!
//! This follows BiliComics' prepare/attach boundary, coalesced wake token, and
//! one-turn continuation. Existing Aidoku native ownership gates remain intact.

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use aidoku_kindle::{
    app::{App, AppOptions, PreparedApp},
    platform::{DeviceProfile, Platform, RefreshKind},
    ui::{AppWindow, Commands, State},
};
use anyhow::{Context, Result, anyhow};
use kindle_hw::WakeGate;
use slint::ComponentHandle;

use crate::bootstrap_fonts::Fonts;
#[cfg(test)]
use crate::bootstrap_fonts::PreparedFont;
#[cfg(feature = "startup-stage-diagnostics")]
use aidoku_kindle::reader_timing::{StartupTransition, startup_transition};

pub type Application = Rc<RefCell<App>>;
pub type ApplicationSlot = Rc<RefCell<Option<Application>>>;

enum StartupEvent {
    #[cfg(test)]
    Font(PreparedFont),
    State(PreparedApp),
    Failed(String),
}

#[derive(Clone)]
struct StartupWake {
    window: Arc<OnceLock<slint::Weak<AppWindow>>>,
    gate: Arc<WakeGate>,
}

impl StartupWake {
    #[cfg(test)]
    fn new(window: slint::Weak<AppWindow>) -> Self {
        let slot = Arc::new(OnceLock::new());
        let _ = slot.set(window);
        Self {
            window: slot,
            gate: Arc::new(WakeGate::default()),
        }
    }

    fn deferred() -> Self {
        Self {
            window: Arc::new(OnceLock::new()),
            gate: Arc::new(WakeGate::default()),
        }
    }

    fn bind(&self, window: slint::Weak<AppWindow>) {
        let _ = self.window.set(window);
    }

    fn request(&self) {
        let Some(window) = self.window.get() else {
            return;
        };
        if !self.gate.request() {
            return;
        }
        let gate = self.gate.clone();
        if window
            .upgrade_in_event_loop(move |ui| {
                if gate.begin_dispatch() {
                    ui.global::<Commands>().invoke_job_ready();
                }
            })
            .is_err()
        {
            self.gate.post_failed();
        }
    }
}

struct FirstScene {
    submitted_baseline: u64,
    yielded: bool,
}

impl FirstScene {
    fn submitted(
        &mut self,
        native: bool,
        submitted_count: u64,
        rendered: bool,
        notifier: bool,
    ) -> bool {
        if !std::mem::replace(&mut self.yielded, true) {
            return false;
        }
        if native {
            return submitted_count > self.submitted_baseline;
        }
        !notifier || rendered
    }
}

pub struct Startup {
    options: Option<AppOptions>,
    profile: DeviceProfile,
    cover_warm: Option<(u8, Arc<AtomicBool>)>,
    import: Option<PathBuf>,
    sender: Sender<StartupEvent>,
    receiver: Receiver<StartupEvent>,
    completed: Receiver<()>,
    completion_sender: Sender<()>,
    handles: Vec<JoinHandle<()>>,
    cancelled: Arc<AtomicBool>,
    wake: StartupWake,
    continuation_pending: Rc<Cell<bool>>,
    first_scene: FirstScene,
    fonts: Fonts,
    fonts_registered: bool,
    prepared: Option<PreparedApp>,
    workers_started: bool,
    started: bool,
    ready: bool,
    failed: bool,
}

impl Startup {
    #[cfg(test)]
    pub fn new(
        ui: &AppWindow,
        options: AppOptions,
        profile: DeviceProfile,
        import: Option<PathBuf>,
        submitted_baseline: u64,
        warm_limit: u8,
    ) -> Self {
        Self::with_wake(
            StartupWake::new(ui.as_weak()),
            options,
            profile,
            import,
            submitted_baseline,
            warm_limit,
        )
    }

    /// Construct before `AppWindow::new()` so direct-shelf preparation workers
    /// can overlap window construction and font registration after backend setup.
    pub fn new_deferred(
        options: AppOptions,
        profile: DeviceProfile,
        import: Option<PathBuf>,
        submitted_baseline: u64,
        warm_limit: u8,
    ) -> Self {
        Self::with_wake(
            StartupWake::deferred(),
            options,
            profile,
            import,
            submitted_baseline,
            warm_limit,
        )
    }

    fn with_wake(
        wake: StartupWake,
        options: AppOptions,
        profile: DeviceProfile,
        import: Option<PathBuf>,
        submitted_baseline: u64,
        warm_limit: u8,
    ) -> Self {
        let (sender, receiver) = mpsc::channel();
        let (completion_sender, completed) = mpsc::channel();
        Self {
            options: Some(options),
            profile,
            cover_warm: (warm_limit > 0).then(|| (warm_limit, Arc::new(AtomicBool::new(false)))),
            import,
            sender,
            receiver,
            completion_sender,
            completed,
            handles: Vec::new(),
            cancelled: Arc::new(AtomicBool::new(false)),
            wake,
            continuation_pending: Rc::new(Cell::new(false)),
            first_scene: FirstScene {
                submitted_baseline,
                yielded: false,
            },
            fonts: Fonts::default(),
            fonts_registered: false,
            prepared: None,
            workers_started: false,
            started: false,
            ready: false,
            failed: false,
        }
    }

    pub fn bind_window(&self, ui: &AppWindow) {
        self.wake.bind(ui.as_weak());
    }

    pub fn fonts_registered(&self) -> bool {
        self.fonts_registered
    }

    pub fn has_deferred_fonts(&self) -> bool {
        self.fonts.has_deferred_pending()
    }

    /// Start the background metadata (and optional toolbar) workers immediately
    /// on boot so SQLite/cache open overlaps backend installation, window
    /// construction, and Stage-1 font setup on both direct-shelf and fallback paths.
    pub fn begin_startup_workers(
        &mut self,
        platform: &Platform,
        prepare_toolbar: bool,
    ) -> Result<()> {
        if self.ready
            || self.failed
            || self.workers_started
            || self.cancelled.load(Ordering::Acquire)
            || !crate::bootstrap_lifecycle::startup_speculation_allowed()
        {
            return Ok(());
        }
        if prepare_toolbar {
            self.prepare_toolbar_in_background(platform);
        }
        self.workers_started = true;
        self.spawn_startup_worker()?;
        aidoku_kindle::reader_timing::mark("startup_workers_started");
        Ok(())
    }

    /// Start the background metadata and toolbar workers immediately after
    /// `install_backend()` on direct-shelf launches, overlapping SQLite/cache
    /// open and LIPC toolbar probing with `AppWindow::new()` on the main thread.
    pub fn begin_direct_shelf_workers(&mut self, platform: &Platform) -> Result<()> {
        self.begin_startup_workers(platform, true)
    }

    /// Register non-Library bundled faces deferred across Frame #1 and promote
    /// startup font subsets to the complete Noto CJK families.
    pub fn finish_deferred_fonts(&mut self, ui: &AppWindow) {
        if self.cancelled.load(Ordering::Acquire) {
            return;
        }
        if let Err(error) = self.fonts.register_deferred_direct(ui) {
            eprintln!("aidoku: deferred bundled font registration failed: {error:#}");
        }
    }

    fn drain_ready_events(&mut self) -> Result<()> {
        loop {
            match self.receiver.try_recv() {
                Ok(event) => self.accept_event(event)?,
                Err(mpsc::TryRecvError::Empty | mpsc::TryRecvError::Disconnected) => return Ok(()),
            }
        }
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    pub fn close_cover_warm_window(&self) {
        if let Some((_, closed)) = &self.cover_warm {
            closed.store(true, Ordering::Release);
        }
    }

    /// Only dormant application services and immutable font bytes are prepared here.
    pub fn prepare_in_background(&mut self) {
        if self.ready || self.failed || self.cancelled.load(Ordering::Acquire) {
            return;
        }
        if let Err(error) = self.start_workers() {
            let _ = publish(
                &self.sender,
                &self.wake,
                StartupEvent::Failed(format!("{error:#}")),
            );
        }
    }

    /// Prepare the first library screen directly before `ui.show()` on library
    /// launches (including `--demo` and cold uncached boots), unless serial
    /// splash-first preparation was explicitly requested. Overlaps background
    /// SQLite/toolbar preparation with main-thread bundled font registration,
    /// then attaches and drains startup stages so Frame #1 renders the live
    /// shelf without a loading-page GC16 settle cycle.
    ///
    /// Returns `Ok(true)` when the shelf is ready for direct Frame #1 display,
    /// `Ok(false)` if interrupted before attachment (caller falls back to the
    /// normal loading scene with workers/fonts already primed), or `Err` on a
    /// fatal preparation/attachment error.
    pub fn prepare_direct_shelf(
        &mut self,
        ui: &AppWindow,
        platform: &Rc<Platform>,
        application: &ApplicationSlot,
    ) -> Result<bool> {
        if self.ready || self.failed || self.cancelled.load(Ordering::Acquire) {
            return Ok(self.ready);
        }
        if !crate::bootstrap_lifecycle::startup_speculation_allowed() {
            return Ok(false);
        }
        self.begin_direct_shelf_workers(platform)?;
        self.drain_ready_events()?;
        self.fonts.register_library_core_direct()?;
        // Preallocate the retained Frame #1 buffer while the background SQLite
        // worker finishes preparation, then render the live Library shelf once
        // after attachment instead of drawing a throwaway empty scene twice.
        platform.preallocate_startup_scene();

        while self.prepared.is_none() {
            if self.cancelled.load(Ordering::Acquire)
                || crate::STOP_REQUESTED.load(Ordering::Acquire)
                || !crate::bootstrap_lifecycle::startup_speculation_allowed()
            {
                return Ok(false);
            }
            match self.receiver.recv_timeout(Duration::from_millis(20)) {
                Ok(event) => self.accept_event(event)?,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(anyhow!("Startup preparation ended without state"));
                }
            }
        }
        if !crate::bootstrap_lifecycle::startup_speculation_allowed() {
            return Ok(false);
        }
        let prepared = self
            .prepared
            .take()
            .context("Prepared application state disappeared")?;
        aidoku_kindle::reader_timing::mark("startup_attachment_started");
        #[cfg(feature = "startup-stage-diagnostics")]
        startup_transition(StartupTransition::AttachEnter);
        let app = App::attach_prepared(ui, prepared, platform.clone())?;
        *application.borrow_mut() = Some(app.clone());
        #[cfg(feature = "startup-stage-diagnostics")]
        startup_transition(StartupTransition::AttachExit);
        aidoku_kindle::reader_timing::mark("application_attached");
        while !app.borrow_mut().advance_startup()? {}
        // Register only the minimal Regular Sans / Bold Serif faces required by
        // the live Library Frame #1 strings so unused startup subsets and
        // `NotoSansSC-Bold` are never faulted before Frame #1 submits.
        self.fonts.ensure_frame1_coverage(ui)?;
        self.fonts_registered = true;
        if let Some(path) = self.import.take() {
            app.borrow_mut().dispatch(
                "local",
                "import",
                path.to_str()
                    .context("The import path must be valid Unicode")?,
            )?;
        }
        self.started = true;
        self.ready = true;
        self.wake.gate.stop();
        ui.global::<State>().set_booting(false);
        #[cfg(feature = "startup-stage-diagnostics")]
        startup_transition(StartupTransition::SceneRequested);
        aidoku_kindle::reader_timing::mark("application_ready");
        aidoku_kindle::reader_timing::mark("startup_ready");
        aidoku_kindle::reader_timing::mark("startup_direct_shelf_ready");
        eprintln!(
            "aidoku: {} window ready; profile={}, logical={}x{}, scale={}",
            if platform.is_kindle() {
                "native"
            } else {
                "desktop"
            },
            platform.profile().id(),
            ui.get_canvas_width(),
            ui.get_canvas_height(),
            ui.window().scale_factor()
        );
        Ok(true)
    }

    /// Read optional radio/power fields while the accepted loading frame settles.
    pub fn prepare_toolbar_in_background(&mut self, platform: &Platform) {
        if self.ready || self.failed || !crate::bootstrap_lifecycle::startup_speculation_allowed() {
            return;
        }
        if let Some(probe) = platform.begin_startup_toolbar_probe() {
            // Failure to start this optional worker leaves the narrow synchronous
            // projection available. Shutdown owns any successfully spawned job.
            let _ = self.spawn("aidoku-toolbar", false, move |cancelled, _, _| {
                probe.run(|| {
                    cancelled.load(Ordering::Acquire)
                        || !crate::bootstrap_lifecycle::startup_speculation_allowed()
                });
                Ok(())
            });
        }
    }

    /// Pre-register only the compact Stage-1 core startup subsets while the
    /// accepted loading frame settles. Never attach the controller, wait on
    /// full fonts, or dispatch inputs from this checkpoint.
    pub fn prime_fonts_during_initial_frame(&mut self, _ui: &AppWindow) {
        if self.fonts_registered
            || self.cancelled.load(Ordering::Acquire)
            || !crate::bootstrap_lifecycle::startup_speculation_allowed()
        {
            return;
        }
        if let Err(error) = self
            .collect_preparation()
            .and_then(|()| self.fonts.register_library_core_direct())
        {
            let _ = publish(
                &self.sender,
                &self.wake,
                StartupEvent::Failed(format!("{error:#}")),
            );
        }
    }

    #[cfg(test)]
    fn prime_available_fonts(&mut self, ui: &AppWindow, allowed: impl Fn() -> bool) -> Result<()> {
        while !self.fonts_registered && !self.cancelled.load(Ordering::Acquire) && allowed() {
            self.collect_preparation()?;
            while !self.fonts_registered && self.fonts.can_register_next() && allowed() {
                self.register_next_font(ui)?;
            }
            if self.fonts_registered || !self.workers_started || !allowed() {
                break;
            }
            match self.receiver.recv_timeout(Duration::from_millis(5)) {
                Ok(event) => self.accept_event(event)?,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        if self.fonts_registered {
            aidoku_kindle::reader_timing::mark("startup_fence_fonts_ready");
        }
        Ok(())
    }

    fn accept_event(&mut self, event: StartupEvent) -> Result<()> {
        match event {
            #[cfg(test)]
            StartupEvent::Font(font) => self.fonts.accept(font)?,
            StartupEvent::State(prepared) => {
                self.prepared = Some(prepared);
                #[cfg(feature = "startup-stage-diagnostics")]
                startup_transition(StartupTransition::MetadataReceived);
            }
            StartupEvent::Failed(error) => return Err(anyhow!(error)),
        }
        Ok(())
    }

    fn collect_preparation(&mut self) -> Result<()> {
        while let Ok(event) = self.receiver.try_recv() {
            self.accept_event(event)?;
        }
        Ok(())
    }

    #[cfg(test)]
    fn register_next_font(&mut self, ui: &AppWindow) -> Result<()> {
        self.fonts_registered = self.fonts.register_next()?;
        if self.fonts_registered {
            self.fonts.finish(ui)?;
        }
        Ok(())
    }

    /// Called only while the native lifecycle allows active application work.
    pub fn advance(
        &mut self,
        ui: &AppWindow,
        platform: &Rc<Platform>,
        application: &ApplicationSlot,
        desktop_rendered: bool,
        notifier: bool,
    ) -> Result<bool> {
        if self.ready || self.failed || self.cancelled.load(Ordering::Acquire) {
            return Ok(self.ready);
        }
        if !self.started {
            if !self.first_scene.submitted(
                platform.is_kindle(),
                platform.sleep_status().frame_send_count,
                desktop_rendered,
                notifier,
            ) {
                self.schedule();
                return Ok(false);
            }
            aidoku_kindle::reader_timing::mark("startup_scene_submitted");
            if platform.is_kindle() {
                aidoku_kindle::reader_timing::mark("startup_feedback_submitted");
            }
            self.start_workers()?;
            if !self.fonts_registered {
                self.fonts.register_library_core_direct()?;
            }
            self.started = true;
        }
        self.collect_preparation()?;
        let app = if let Some(app) = application.borrow().clone() {
            app
        } else {
            let Some(prepared) = self.prepared.take() else {
                return Ok(false);
            };
            // Keep the current loading scene until the business view is ready.
            // A separate attachment label would add an update just before it.
            aidoku_kindle::reader_timing::mark("startup_attachment_started");
            #[cfg(feature = "startup-stage-diagnostics")]
            startup_transition(StartupTransition::AttachEnter);
            let app = App::attach_prepared(ui, prepared, platform.clone())?;
            *application.borrow_mut() = Some(app.clone());
            #[cfg(feature = "startup-stage-diagnostics")]
            startup_transition(StartupTransition::AttachExit);
            aidoku_kindle::reader_timing::mark("application_attached");
            if !platform.is_kindle() || !crate::bootstrap_lifecycle::startup_speculation_allowed() {
                self.schedule();
                return Ok(false);
            }
            app
        };
        if platform.is_kindle() && crate::bootstrap_lifecycle::startup_speculation_allowed() {
            while !app.borrow_mut().advance_startup()? {}
        } else if !app.borrow_mut().advance_startup()? {
            self.schedule();
            return Ok(false);
        }
        if !self.fonts_registered {
            self.fonts.register_library_core_direct()?;
            self.fonts.ensure_frame1_coverage(ui)?;
            if !platform.is_kindle() || ui.global::<State>().get_route() != "library" {
                self.fonts.register_deferred_direct(ui)?;
            }
            self.fonts_registered = true;
        }
        if let Some(path) = self.import.take() {
            app.borrow_mut().dispatch(
                "local",
                "import",
                path.to_str()
                    .context("The import path must be valid Unicode")?,
            )?;
        }
        self.ready = true;
        self.wake.gate.stop();
        ui.global::<State>().set_booting(false);
        ui.window().request_redraw();
        platform.refresh(RefreshKind::Ui);
        #[cfg(feature = "startup-stage-diagnostics")]
        startup_transition(StartupTransition::SceneRequested);
        aidoku_kindle::reader_timing::mark("application_ready");
        aidoku_kindle::reader_timing::mark("startup_ready");
        eprintln!(
            "aidoku: {} window ready; profile={}, logical={}x{}, scale={}",
            if platform.is_kindle() {
                "native"
            } else {
                "desktop"
            },
            platform.profile().id(),
            ui.get_canvas_width(),
            ui.get_canvas_height(),
            ui.window().scale_factor()
        );
        Ok(true)
    }

    pub fn fail(&mut self, ui: &AppWindow, platform: &Platform) {
        self.failed = true;
        self.cancel();
        ui.global::<State>().set_startup_failed(true);
        ui.window().request_redraw();
        platform.refresh(RefreshKind::Ui);
    }

    pub fn cancel(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.wake.gate.stop();
        for event in self.receiver.try_iter() {
            if let StartupEvent::State(prepared) = event {
                self.prepared = Some(prepared);
            }
        }
        if let Some(prepared) = &self.prepared {
            prepared.shutdown();
        }
    }

    /// Wait only after the event loop ends; never block its animation or input.
    pub fn finish(&mut self) -> bool {
        self.cancel();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut completed = 0;
        while completed < self.handles.len() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() || self.completed.recv_timeout(remaining).is_err() {
                break;
            }
            completed += 1;
        }
        let all_completed = completed == self.handles.len();
        let mut finished = true;
        for handle in self.handles.drain(..) {
            if all_completed || handle.is_finished() {
                let _ = handle.join();
            } else {
                finished = false;
            }
        }
        self.cancel();
        if let Some(prepared) = self.prepared.take() {
            finished &=
                prepared.finish_shutdown(deadline.saturating_duration_since(Instant::now()));
        }
        finished
    }

    pub fn schedule(&self) {
        if self.continuation_pending.replace(true) {
            return;
        }
        let pending = self.continuation_pending.clone();
        let wake = self.wake.clone();
        slint::Timer::single_shot(Duration::from_millis(1), move || {
            pending.set(false);
            wake.request();
        });
    }

    fn start_workers(&mut self) -> Result<()> {
        if self.workers_started {
            return Ok(());
        }
        // Latch before the first spawn: a partial failure must never spawn twice.
        self.workers_started = true;
        self.spawn_startup_worker()?;
        aidoku_kindle::reader_timing::mark("startup_workers_started");
        Ok(())
    }

    fn spawn_startup_worker(&mut self) -> Result<()> {
        let options = self
            .options
            .take()
            .context("Startup preparation was already started")?;
        let profile = self.profile;
        let warm_window = self
            .cover_warm
            .clone()
            .map(|(limit, closed)| (limit, closed, Instant::now() + Duration::from_millis(300)));
        self.spawn("aidoku-startup", true, move |cancelled, sender, wake| {
            if cancelled.load(Ordering::Acquire) {
                return Ok(());
            }
            let allow_warm = || {
                warm_window.as_ref().is_some_and(|(_, closed, deadline)| {
                    Instant::now() < *deadline
                        && !cancelled.load(Ordering::Acquire)
                        && !closed.load(Ordering::Acquire)
                        && crate::bootstrap_lifecycle::startup_speculation_allowed()
                })
            };
            let limit = warm_window.as_ref().map_or(0, |(limit, _, _)| *limit);
            let (prepared, warm) =
                App::prepare_with_cover_hints(options, profile, limit, &allow_warm)?;
            if cancelled.load(Ordering::Acquire) {
                prepared.shutdown();
                let _ = prepared.finish_shutdown(Duration::from_secs(2));
                return Ok(());
            }
            #[cfg(feature = "startup-stage-diagnostics")]
            startup_transition(StartupTransition::MetadataReady);
            publish(sender, wake, StartupEvent::State(prepared))?;
            // External image I/O happens only after the prepared state is available.
            if let Some(warm) = warm {
                warm.run(allow_warm);
            }
            Ok(())
        })
    }

    fn spawn(
        &mut self,
        name: &str,
        required: bool,
        work: impl FnOnce(&AtomicBool, &Sender<StartupEvent>, &StartupWake) -> Result<()>
        + Send
        + 'static,
    ) -> Result<()> {
        let cancelled = self.cancelled.clone();
        let sender = self.sender.clone();
        let wake = self.wake.clone();
        let completed = self.completion_sender.clone();
        let handle = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    work(&cancelled, &sender, &wake)
                }));
                let error = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(error)) => Some(format!("{error:#}")),
                    Err(_) => Some("A startup preparation worker panicked".to_owned()),
                };
                if let Some(error) = error
                    && !cancelled.load(Ordering::Acquire)
                {
                    if required {
                        let _ = publish(&sender, &wake, StartupEvent::Failed(error));
                    } else {
                        eprintln!("aidoku: optional startup toolbar probe failed: {error}");
                    }
                }
                let _ = completed.send(());
            })
            .context("Start a background preparation worker")?;
        self.handles.push(handle);
        Ok(())
    }
}

impl Drop for Startup {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn publish(sender: &Sender<StartupEvent>, wake: &StartupWake, event: StartupEvent) -> Result<()> {
    sender
        .send(event)
        .map_err(|_| anyhow!("The startup window is no longer available"))?;
    wake.request();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_flight_resources_never_publish_the_library_or_activate_normal_work() -> Result<()> {
        std::thread::spawn(|| -> Result<()> {
            let _harness = kindle_ui_harness::HeadlessHarness::install_thread_local(
                slint::platform::software_renderer::RepaintBufferType::ReusedBuffer,
            )?;
            let ui = AppWindow::new()?;
            ui.global::<State>().set_booting(true);
            let dir = tempfile::tempdir()?;
            let profile = DeviceProfile::Scribe;
            let platform = Rc::new(Platform::new(profile, false)?);
            let options = AppOptions {
                data_dir: dir.path().into(),
                startup_options: Default::default(),
                demo: false,
                offline: true,
                initial_screen: "library".into(),
                landscape: false,
                resume: false,
            };
            let mut startup = Startup::new(&ui, options, profile, None, 2, 0);
            let app = Rc::new(RefCell::new(None));
            // Nothing delivered: no blocking or implicit preparation from this hook.
            startup.prime_available_fonts(&ui, || true)?;
            assert!(!startup.workers_started && !startup.fonts_registered);
            assert!(app.borrow().is_none());

            let prepared = App::prepare(startup.options.take().unwrap(), profile)?;
            startup.workers_started = true;
            assert!(startup.sender.send(StartupEvent::State(prepared)).is_ok());
            Fonts::prepare_faces(&AtomicBool::new(false), |face| {
                assert!(startup.sender.send(StartupEvent::Font(face)).is_ok());
                Ok(())
            })?;
            assert!(!startup.first_scene.submitted(true, 3, false, false));
            startup.prime_available_fonts(&ui, || false)?;
            assert!(!startup.fonts_registered, "an interrupted turn defers all work");
            startup.prime_available_fonts(&ui, || true)?;
            assert!(startup.fonts_registered && startup.prepared.is_some());
            assert!(app.borrow().is_none() && ui.global::<State>().get_booting());
            assert!(!startup.advance(&ui, &platform, &app, true, true)?);
            let attached = app.borrow().clone().expect("normal advance must attach");
            assert!(attached.borrow().is_starting() && ui.global::<State>().get_booting());
            assert!(attached.borrow().startup_library_log_projection().is_none());
            for _ in 0..16 {
                if startup.advance(&ui, &platform, &app, true, true)? {
                    break;
                }
            }
            assert!(startup.ready && !attached.borrow().is_starting());
            assert!(!ui.global::<State>().get_booting());
            assert_eq!(
                attached.borrow().startup_library_log_projection(),
                Some((true, false, false))
            );
            attached.borrow_mut().shutdown();
            assert!(startup.finish());
            Ok(())
        })
        .join()
        .expect("headless startup projection")
    }

    #[test]
    fn startup_attachment_requires_a_new_native_send_and_a_yielded_turn() {
        let mut scene = FirstScene {
            submitted_baseline: 7,
            yielded: false,
        };
        assert!(!scene.submitted(true, 8, true, true));
        assert!(!scene.submitted(true, 7, true, true));
        assert!(scene.submitted(true, 8, false, false));
    }

    #[test]
    fn a_startup_wake_burst_owns_one_slot_until_dispatch() {
        let gate = Arc::new(WakeGate::default());
        let accepted = std::thread::scope(|scope| {
            let threads = (0..16)
                .map(|_| {
                    let gate = gate.clone();
                    scope.spawn(move || usize::from(gate.request()))
                })
                .collect::<Vec<_>>();
            threads
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .sum::<usize>()
        });
        assert_eq!(accepted, 1);
        assert!(gate.begin_dispatch());
        assert!(gate.request());
        gate.stop();
        assert!(!gate.begin_dispatch());
        assert!(!gate.request());
    }

    #[test]
    fn fallback_startup_attaches_with_stage1_fonts_without_full_font_stream() -> Result<()> {
        std::thread::spawn(|| -> Result<()> {
            let _harness = kindle_ui_harness::HeadlessHarness::install_thread_local(
                slint::platform::software_renderer::RepaintBufferType::ReusedBuffer,
            )?;
            let ui = AppWindow::new()?;
            ui.global::<State>().set_booting(true);
            let dir = tempfile::tempdir()?;
            let profile = DeviceProfile::Scribe;
            let platform = Rc::new(Platform::new(profile, false)?);
            let options = AppOptions {
                data_dir: dir.path().into(),
                startup_options: Default::default(),
                demo: true,
                offline: true,
                initial_screen: "library".into(),
                landscape: false,
                resume: false,
            };
            let mut startup = Startup::new(&ui, options, profile, None, 0, 0);
            let app = Rc::new(RefCell::new(None));
            let prepared = App::prepare(startup.options.take().unwrap(), profile)?;
            startup.workers_started = true;
            assert!(startup.sender.send(StartupEvent::State(prepared)).is_ok());

            // First call yields to the first-scene gate; subsequent calls attach
            // and finish using Stage-1 startup subsets without any StartupEvent::Font.
            assert!(!startup.advance(&ui, &platform, &app, true, true)?);
            assert!(app.borrow().is_none());
            for _ in 0..16 {
                if startup.advance(&ui, &platform, &app, true, true)? {
                    break;
                }
            }
            assert!(startup.ready);
            assert!(startup.fonts_registered());
            assert!(!ui.global::<State>().get_booting());
            if let Some(attached) = app.borrow().clone() {
                attached.borrow_mut().shutdown();
            }
            assert!(startup.finish());
            Ok(())
        })
        .join()
        .expect("headless fallback startup")
    }

    #[test]
    fn direct_shelf_prepares_cold_uncached_demo_library_without_splash() -> Result<()> {
        std::thread::spawn(|| -> Result<()> {
            let _harness = kindle_ui_harness::HeadlessHarness::install_thread_local(
                slint::platform::software_renderer::RepaintBufferType::ReusedBuffer,
            )?;
            let ui = AppWindow::new()?;
            ui.global::<State>().set_booting(true);
            let dir = tempfile::tempdir()?;
            assert!(!aidoku_kindle::startup_style::cached_hit(dir.path(), true));
            let profile = DeviceProfile::Scribe;
            let platform = Rc::new(Platform::new(profile, false)?);
            let options = AppOptions {
                data_dir: dir.path().into(),
                startup_options: Default::default(),
                demo: true,
                offline: true,
                initial_screen: "library".into(),
                landscape: false,
                resume: false,
            };
            let mut startup = Startup::new(&ui, options, profile, None, 0, 0);
            let app = Rc::new(RefCell::new(None));
            assert!(startup.prepare_direct_shelf(&ui, &platform, &app)?);
            assert!(startup.ready);
            assert!(startup.fonts_registered());
            assert!(!ui.global::<State>().get_booting());
            let attached = app.borrow().clone().expect("direct shelf must attach app");
            assert!(!attached.borrow().is_starting());
            attached.borrow_mut().shutdown();
            assert!(startup.finish());
            Ok(())
        })
        .join()
        .expect("headless direct shelf startup")
    }
}
