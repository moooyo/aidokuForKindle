//! Bootstrap coordination for stock-powerd managed sleep backed by
//! `kindle_hw::supervisor_protocol` and `slint_backend_kindle::SlintDisplayBridge`.

use std::{
    cell::RefCell,
    fs, io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use aidoku_kindle::{app::App, platform::Platform, ui::AppWindow};
use anyhow::{Context, Result};
use kindle_hw::{
    sleep_runtime::SleepPhase,
    supervisor_protocol::{
        ENV_SUP_DIR, LifecycleTick, ManagedDisplayBridge, ManagedLifecycleConfig,
        ManagedLifecycleController, ManagedSleepHooks, SignalBridge, SupervisorContext,
        WakeSnapshotRecord,
    },
};
use serde_json::json;
use slint::ComponentHandle;

static SIGNALS_INSTALLED: AtomicBool = AtomicBool::new(false);
static LIFECYCLE_BUSY: AtomicBool = AtomicBool::new(false);
static STARTUP_INTERRUPTED: AtomicBool = AtomicBool::new(false);

fn phase_name(phase: SleepPhase) -> &'static str {
    match phase {
        SleepPhase::Running => "active",
        SleepPhase::Presenting { .. } => "presenting",
        SleepPhase::Suspending { .. } => "quiescing",
        SleepPhase::Suspended { .. } | SleepPhase::Resuming { .. } => "suspended",
        SleepPhase::Failed => "failed",
    }
}

struct AidokuDisplayBridge<'a> {
    platform: &'a Platform,
    app: Option<&'a Rc<RefCell<App>>>,
    last_error: &'a RefCell<Option<String>>,
}

impl ManagedDisplayBridge for AidokuDisplayBridge<'_> {
    fn request_sleep_presentation(&mut self) -> io::Result<u64> {
        #[cfg(all(feature = "kindle", target_os = "linux"))]
        if let Some(res) = self
            .platform
            .with_display_bridge(|b| b.request_sleep_presentation())
        {
            return res;
        }
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Checked sleep presentation requires the native Kindle backend",
        ))
    }

    fn sleep_presentation_completed(&mut self, token: u64) -> io::Result<bool> {
        #[cfg(all(feature = "kindle", target_os = "linux"))]
        if let Some(res) = self
            .platform
            .with_display_bridge(|b| b.sleep_presentation_completed(token))
        {
            return res;
        }
        let _ = token;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Checked sleep presentation requires the native Kindle backend",
        ))
    }

    fn begin_pause(&mut self) -> io::Result<()> {
        self.platform.pause_service_workers();
        #[cfg(all(feature = "kindle", target_os = "linux"))]
        if let Some(res) = self.platform.with_display_bridge(|b| b.begin_pause()) {
            return res;
        }
        Ok(())
    }

    fn is_parked(&self) -> bool {
        let app_ready = match self
            .app
            .map(|app| app.borrow_mut().suspend_ready())
            .transpose()
        {
            Ok(ready) => ready.unwrap_or_else(|| self.platform.device_policies_restored()),
            Err(_) => false,
        };
        if !app_ready || !self.platform.activity_paused_ready() {
            return false;
        }
        #[cfg(all(feature = "kindle", target_os = "linux"))]
        if let Some(parked) = self.platform.with_display_bridge(|b| b.is_parked()) {
            return parked;
        }
        true
    }

    fn apply_wake_snapshot(&mut self, snapshot: &WakeSnapshotRecord) -> io::Result<()> {
        #[cfg(all(feature = "kindle", target_os = "linux"))]
        if let Some(res) = self
            .platform
            .with_display_bridge(|b| b.apply_wake_snapshot(snapshot))
        {
            if let Err(ref err) = res {
                *self.last_error.borrow_mut() = Some(format!("Resume wake snapshot: {err}"));
            }
            return res;
        }
        let _ = snapshot;
        Ok(())
    }

    fn resume(&mut self) -> io::Result<()> {
        self.platform.resume_service_workers();
        #[cfg(all(feature = "kindle", target_os = "linux"))]
        if let Some(res) = self.platform.with_display_bridge(|b| b.resume()) {
            return res;
        }
        Ok(())
    }
}

struct AidokuSleepHooks<'a> {
    ui: &'a AppWindow,
    app: Option<&'a Rc<RefCell<App>>>,
    platform: &'a Platform,
    last_error: &'a RefCell<Option<String>>,
    transition_started: bool,
}

impl AidokuSleepHooks<'_> {
    fn ensure_transition_started(&mut self) -> io::Result<()> {
        if self.transition_started {
            return Ok(());
        }
        self.transition_started = true;
        if let Some(app) = self.app {
            app.borrow_mut()
                .begin_sleep_transition(false)
                .map_err(|err| io::Error::other(format!("{err:#}")))?;
        }
        self.platform
            .cancel_pending_pointer(self.ui.window())
            .map_err(|err| io::Error::other(format!("{err:#}")))?;
        Ok(())
    }
}

impl ManagedSleepHooks for AidokuSleepHooks<'_> {
    fn present_cover(&mut self) -> bool {
        if let Err(err) = self.ensure_transition_started() {
            *self.last_error.borrow_mut() = Some(format!("Sleep transition admission: {err}"));
            return false;
        }
        match self
            .app
            .map(|app| app.borrow_mut().begin_sleep_transition(true))
            .transpose()
        {
            Ok(Some(shown)) => shown,
            Ok(None) => false,
            Err(err) => {
                *self.last_error.borrow_mut() = Some(format!("Sleep-cover presentation: {err:#}"));
                false
            }
        }
    }

    fn hide_cover(&mut self) {
        let _ = self.platform.cancel_sleep_presentation();
        if let Some(app) = self.app {
            app.borrow_mut().hide_sleep_cover();
        }
    }

    fn prepare_sleep(&mut self) -> io::Result<()> {
        self.ensure_transition_started()?;
        if let Some(app) = self.app
            && let Err(err) = app.borrow_mut().complete_sleep_checkpoint()
        {
            *self.last_error.borrow_mut() = Some(format!("Prepare suspend: {err:#}"));
            return Err(io::Error::other(format!("{err:#}")));
        }
        Ok(())
    }

    fn resume_after_sleep(&mut self) -> io::Result<()> {
        if let Some(app) = self.app
            && let Err(err) = app.borrow_mut().resume_after_sleep()
        {
            *self.last_error.borrow_mut() = Some(format!("Resume application: {err:#}"));
            return Err(io::Error::other(format!("{err:#}")));
        }
        Ok(())
    }
}

pub struct Coordinator {
    directory: Option<PathBuf>,
    controller: Option<ManagedLifecycleController>,
    pause_started: Option<Instant>,
    paused_total: Duration,
    resume_frame_baseline: Option<u64>,
    last_error: Option<String>,
    same_process_resumes: u64,
    last_resume_kind: &'static str,
    cover_presented: bool,
}

impl Coordinator {
    pub fn new(native: bool) -> Self {
        let (directory, controller) = if native {
            match SupervisorContext::from_env() {
                Ok(Some(ctx)) => {
                    if let Err(err) = ctx.publish_lifecycle_ready(true) {
                        eprintln!("aidoku: failed to publish lifecycle-ready: {err}");
                    }
                    let dir = std::env::var_os(ENV_SUP_DIR).map(PathBuf::from);
                    let cfg = ManagedLifecycleConfig {
                        park_with_sigstop: true,
                        abort_outbound_tcp_on_sleep: true,
                        ..ManagedLifecycleConfig::default()
                    };
                    (dir, Some(ManagedLifecycleController::new(ctx, cfg)))
                }
                Ok(None) => (None, None),
                Err(err) => {
                    eprintln!("aidoku: supervisor context unavailable: {err}");
                    (None, None)
                }
            }
        } else {
            (None, None)
        };
        Self {
            directory,
            controller,
            pause_started: None,
            paused_total: Duration::ZERO,
            resume_frame_baseline: None,
            last_error: None,
            same_process_resumes: 0,
            last_resume_kind: "initial",
            cover_presented: false,
        }
    }

    fn current_phase(&self) -> SleepPhase {
        self.controller
            .as_ref()
            .map_or(SleepPhase::Running, ManagedLifecycleController::phase)
    }

    pub fn active(&self) -> bool {
        self.current_phase() == SleepPhase::Running
    }

    pub fn application_work_allowed(&self) -> bool {
        self.active() && self.resume_frame_baseline.is_none()
    }

    pub fn active_elapsed(&self, started: Instant) -> Duration {
        let current_pause = self.pause_started.map_or(Duration::ZERO, |at| at.elapsed());
        started
            .elapsed()
            .saturating_sub(self.paused_total)
            .saturating_sub(current_pause)
    }

    pub fn publish_initial(&self, app: Option<&Rc<RefCell<App>>>, platform: &Platform) {
        if let Err(error) = self.publish_state(app, platform) {
            eprintln!("aidoku: initial lifecycle record failed: {error:#}");
        }
    }

    pub fn drive(
        &mut self,
        ui: &AppWindow,
        app: Option<&Rc<RefCell<App>>>,
        platform: &Platform,
    ) -> Result<()> {
        let signals = SignalBridge::take_pending();
        if signals.any() {
            STARTUP_INTERRUPTED.store(true, Ordering::Release);
        }
        if signals.terminate {
            crate::STOP_REQUESTED.store(true, Ordering::Release);
            return Ok(());
        }

        if let Some(ctrl) = self.controller.as_mut() {
            let pre_resume_frames = platform.sleep_status().resume_full_frame_count;
            let last_error = RefCell::new(self.last_error.take());
            let tick = {
                let mut display_bridge = AidokuDisplayBridge {
                    platform,
                    app,
                    last_error: &last_error,
                };
                let mut sleep_hooks = AidokuSleepHooks {
                    ui,
                    app,
                    platform,
                    last_error: &last_error,
                    transition_started: false,
                };
                ctrl.tick(signals, Instant::now(), &mut display_bridge, &mut sleep_hooks)
            };
            self.last_error = last_error.into_inner();
            let tick = tick.context("Drive managed lifecycle controller")?;
            LIFECYCLE_BUSY.store(ctrl.phase() != SleepPhase::Running, Ordering::Release);

            match tick {
                LifecycleTick::Idle => {}
                LifecycleTick::ActiveTransition => {
                    if self.pause_started.is_none() {
                        self.pause_started = Some(Instant::now());
                    }
                    self.resume_frame_baseline = None;
                }
                LifecycleTick::Suspended { cover_presented } => {
                    self.cover_presented = cover_presented;
                    if cover_presented {
                        aidoku_kindle::reader_timing::mark("sleep_cover_presented");
                    }
                    let _ = self.publish_state(app, platform);
                }
                LifecycleTick::Resumed => {
                    if let Some(started) = self.pause_started.take() {
                        self.paused_total += started.elapsed();
                    }
                    self.cover_presented = false;
                    self.same_process_resumes += 1;
                    self.last_resume_kind = "retained";
                    self.resume_frame_baseline = Some(pre_resume_frames);
                }
                LifecycleTick::TerminateRequested => {
                    crate::STOP_REQUESTED.store(true, Ordering::Release);
                }
            }
        }

        if self.active()
            && let Some(baseline) = self.resume_frame_baseline
        {
            let native = platform.sleep_status();
            if !native.render_paused
                && !native.input_released
                && native.resume_full_frame_count > baseline
            {
                if let Some(app) = app {
                    app.borrow_mut().finish_resume_frame()?;
                }
                self.resume_frame_baseline = None;
                let _ = self.publish_state(app, platform);
            }
        }
        Ok(())
    }

    pub fn cancel_cover(
        &mut self,
        app: Option<&Rc<RefCell<App>>>,
        platform: &Platform,
    ) -> Result<()> {
        self.cover_presented = false;
        platform.cancel_sleep_presentation()?;
        if let Some(app) = app {
            app.borrow_mut().hide_sleep_cover();
        }
        Ok(())
    }

    /// The finished native loop has already terminated its presentation tokens
    /// and closed control admission. Only local state and the overlay remain.
    pub fn retire_cover_after_event_loop(&mut self, app: Option<&Rc<RefCell<App>>>) {
        self.cover_presented = false;
        if let Some(app) = app {
            app.borrow_mut().hide_sleep_cover();
        }
    }

    pub fn announce_ordinary_exit(&self) {
        let Some(ctrl) = self.controller.as_ref() else {
            return;
        };
        if let Err(error) = ctrl.context().write_ordinary_exit() {
            eprintln!("aidoku: exit intent failed: {error}");
        }
    }

    fn publish_state(&self, app: Option<&Rc<RefCell<App>>>, platform: &Platform) -> Result<()> {
        let Some(directory) = &self.directory else {
            return Ok(());
        };
        let phase = self.current_phase();
        let (nonce, generation) = self
            .controller
            .as_ref()
            .map(|c| (c.context().nonce(), c.context().generation()))
            .unwrap_or(("", 0));
        let state = json!({
            "pid": std::process::id(),
            "generation": generation,
            "nonce": nonce,
            "phase": phase_name(phase),
            "same_process_resumes": self.same_process_resumes,
            "last_resume_kind": self.last_resume_kind,
            "font_initializations": crate::FONT_INITIALIZATIONS.load(Ordering::Acquire),
            "platform": platform.sleep_status(),
            "application": app.map(|app| app.borrow().lifecycle_snapshot()),
            "startup": app.is_none_or(|app| app.borrow().is_starting()),
            "last_error": self.last_error,
            "sleep_cover_pending": matches!(phase, SleepPhase::Presenting { .. }),
            "sleep_cover_presented": self.cover_presented,
        });
        write_atomic(
            directory,
            "lifecycle-state.json",
            &serde_json::to_vec_pretty(&state)?,
        )
    }
}

fn write_atomic(directory: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let pending = directory.join(format!("{name}.pending"));
    fs::write(&pending, bytes).with_context(|| format!("Write {name}"))?;
    fs::rename(pending, directory.join(name)).with_context(|| format!("Publish {name}"))
}

#[cfg(unix)]
extern "C" fn sighup_handler(_: libc::c_int) {
    STARTUP_INTERRUPTED.store(true, Ordering::Release);
    crate::STOP_REQUESTED.store(true, Ordering::Release);
}

pub fn install_signal_wakeup(fd: Option<i32>) -> Result<()> {
    #[cfg(unix)]
    {
        if SIGNALS_INSTALLED.swap(true, Ordering::AcqRel) {
            SignalBridge::set_wakeup_fd(fd);
        } else {
            SignalBridge::install(fd).context("Install unified SignalBridge handlers")?;
            // SignalBridge covers SIGUSR1/SIGUSR2/SIGTERM/SIGINT; install SIGHUP separately.
            unsafe {
                let mut sa: libc::sigaction = std::mem::zeroed();
                sa.sa_sigaction = sighup_handler as *const () as usize;
                sa.sa_flags = libc::SA_RESTART;
                libc::sigemptyset(&mut sa.sa_mask);
                if libc::sigaction(libc::SIGHUP, &sa, std::ptr::null_mut()) != 0 {
                    return Err(io::Error::last_os_error()).context("Install SIGHUP handler");
                }
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = fd;
    }
    Ok(())
}

/// Startup feedback must stop before a pending native ownership transition.
pub fn display_activity_allowed() -> bool {
    !LIFECYCLE_BUSY.load(Ordering::Acquire) && !crate::STOP_REQUESTED.load(Ordering::Acquire)
}

pub fn startup_speculation_allowed() -> bool {
    !STARTUP_INTERRUPTED.load(Ordering::Acquire) && display_activity_allowed()
}

pub fn clear_signal_wakeup() {
    SignalBridge::set_wakeup_fd(None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use kindle_hw::supervisor_protocol::{LaunchMode, REC_NONCE, REC_ORDINARY_EXIT, REC_PID};
    use std::os::unix::fs::PermissionsExt;

    const NONCE: &str = "0123456789abcdef0123456789abcdef";

    fn make_supervised_coordinator(dir: &Path) -> Coordinator {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(dir.join(REC_PID), format!("{}\n", std::process::id())).unwrap();
        fs::write(dir.join(REC_NONCE), format!("{NONCE}\n")).unwrap();
        fs::set_permissions(dir.join(REC_PID), fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(dir.join(REC_NONCE), fs::Permissions::from_mode(0o600)).unwrap();
        let ctx = SupervisorContext::open(dir, 1, NONCE, LaunchMode::Normal, false, false).unwrap();
        let cfg = ManagedLifecycleConfig {
            park_with_sigstop: false,
            abort_outbound_tcp_on_sleep: false,
            ..ManagedLifecycleConfig::default()
        };
        Coordinator {
            directory: Some(dir.to_owned()),
            controller: Some(ManagedLifecycleController::new(ctx, cfg)),
            pause_started: None,
            paused_total: Duration::ZERO,
            resume_frame_baseline: None,
            last_error: None,
            same_process_resumes: 0,
            last_resume_kind: "initial",
            cover_presented: false,
        }
    }

    #[test]
    fn unfinished_resume_blocks_bootstrap_work_until_the_retained_frame() {
        let directory = tempfile::tempdir().unwrap();
        let mut coordinator = make_supervised_coordinator(directory.path());
        assert!(coordinator.application_work_allowed());
        coordinator.resume_frame_baseline = Some(3);
        assert!(!coordinator.application_work_allowed());
        coordinator.resume_frame_baseline = None;
        assert!(coordinator.application_work_allowed());
    }

    #[test]
    fn the_boot_lifecycle_snapshot_has_no_fabricated_application_state() {
        let directory = tempfile::tempdir().unwrap();
        let coordinator = make_supervised_coordinator(directory.path());
        let platform = Platform::new(aidoku_kindle::platform::DeviceProfile::Pw5, false).unwrap();
        coordinator.publish_state(None, &platform).unwrap();
        let record: serde_json::Value = serde_json::from_slice(
            &fs::read(directory.path().join("lifecycle-state.json")).unwrap(),
        )
        .unwrap();
        assert!(record["application"].is_null());
        assert_eq!(record["startup"], true);
        assert_eq!(record["phase"], "active");
        assert_eq!(record["generation"], 1);
        assert_eq!(record["nonce"], NONCE);
    }

    #[test]
    fn ordinary_exit_writes_canonical_supervisor_record() {
        let directory = tempfile::tempdir().unwrap();
        let coordinator = make_supervised_coordinator(directory.path());
        coordinator.announce_ordinary_exit();
        let raw = fs::read_to_string(directory.path().join(REC_ORDINARY_EXIT)).unwrap();
        assert_eq!(raw, format!("1 {NONCE} {}\n", std::process::id()));
    }
}
