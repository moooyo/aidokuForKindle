//! Opt-in, bounded Reader timing from the first Rust `main` entry.
//!
//! Trace events identify software ownership boundaries. A successful framebuffer
//! submission is not an observation of physical e-ink completion.

use std::{
    cell::Cell,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::Instant,
};

use anyhow::{Context, Result};
use serde::Serialize;

const EVENT_LIMIT: usize = 16_384;
static TRACE: OnceLock<Recorder> = OnceLock::new();

thread_local! {
    static INPUT_ORIGIN: Cell<&'static str> = const { Cell::new("app_dispatch") };
}

#[cfg(test)]
thread_local! {
    static TEST_TRACE: std::cell::RefCell<Option<TraceState>> = const { std::cell::RefCell::new(None) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RequestToken {
    pub(crate) request_id: u64,
    action_id: Option<u64>,
    reader_generation: u64,
    lifecycle_generation: u64,
}

#[derive(Clone, Debug, Serialize)]
struct Event {
    name: &'static str,
    at_us: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    boottime_us: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cover_slots: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cover_images: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cover_pending: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    frame_cost_us: Option<[u64; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    action_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reader_generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lifecycle_generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    action_kind: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    input_origin: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    boundary: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_state: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_us: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    frame_sequence: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    marker: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    full: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    replaces_frame_sequence: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hardware_y4_available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hardware_y4_requested: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hardware_y4_applied: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    software_dither_fallback: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dithering_delivery_uncertain: Option<bool>,
}

/// A checked native payload observation, never inferred from target preferences.
#[derive(Clone, Copy)]
pub(crate) struct NativeDitheringObservation {
    pub replaces_frame_sequence: Option<u64>,
    pub hardware_y4_available: bool,
    pub hardware_y4_requested: bool,
    pub hardware_y4_applied: bool,
    pub software_dither_fallback: bool,
    pub dithering_delivery_uncertain: bool,
}

impl Event {
    fn new(name: &'static str, token: Option<RequestToken>) -> Self {
        Self {
            name,
            at_us: 0,
            boottime_us: None,
            cover_slots: None,
            cover_images: None,
            cover_pending: None,
            frame_cost_us: None,
            request_id: token.map(|token| token.request_id),
            action_id: token.and_then(|token| token.action_id),
            reader_generation: token.map(|token| token.reader_generation),
            lifecycle_generation: token.map(|token| token.lifecycle_generation),
            action_kind: None,
            input_origin: None,
            boundary: None,
            reason: None,
            cache_state: None,
            duration_us: None,
            frame_sequence: None,
            marker: None,
            full: None,
            replaces_frame_sequence: None,
            hardware_y4_available: None,
            hardware_y4_requested: None,
            hardware_y4_applied: None,
            software_dither_fallback: None,
            dithering_delivery_uncertain: None,
        }
    }
}

struct Recorder {
    epoch: Instant,
    output: PathBuf,
    state: Mutex<TraceState>,
}

struct TraceState {
    events: Vec<Event>,
    event_limit: usize,
    dropped_events: u64,
    last_at_us: u64,
    next_action: u64,
    next_request: u64,
    pending_action: Option<u64>,
    deferred_action: Option<u64>,
    current: Option<RequestToken>,
    current_ui_accepted: bool,
    pending_ui: Option<RequestToken>,
    native_pending: Option<(RequestToken, Option<u64>)>,
    finished: bool,
}

impl TraceState {
    fn new(event_limit: usize) -> Self {
        Self {
            events: Vec::with_capacity(event_limit),
            event_limit,
            dropped_events: 0,
            last_at_us: 0,
            next_action: 0,
            next_request: 0,
            pending_action: None,
            deferred_action: None,
            current: None,
            current_ui_accepted: false,
            pending_ui: None,
            native_pending: None,
            finished: false,
        }
    }

    fn record(&mut self, mut event: Event, at_us: u64) {
        if self.finished {
            return;
        }
        self.last_at_us = self.last_at_us.max(at_us);
        event.at_us = self.last_at_us;
        if self.events.len() < self.event_limit {
            self.events.push(event);
        } else {
            self.dropped_events = self.dropped_events.saturating_add(1);
        }
    }

    fn action(&mut self, kind: &'static str, origin: &'static str, at_us: u64) -> u64 {
        if let Some(action_id) = self.pending_action.take()
            && self.deferred_action == Some(action_id)
        {
            let mut cancelled = Event::new("action_cancelled", None);
            cancelled.action_id = Some(action_id);
            cancelled.reason = Some("superseded");
            self.record(cancelled, at_us);
        }
        self.next_action = self.next_action.wrapping_add(1).max(1);
        self.pending_action = Some(self.next_action);
        self.deferred_action = None;
        let mut event = Event::new("action_received", None);
        event.action_id = self.pending_action;
        event.action_kind = Some(kind);
        event.input_origin = Some(origin);
        event.boundary = Some("app_intent_received");
        self.record(event, at_us);
        self.next_action
    }

    fn end_action(&mut self, action_id: u64) {
        if self.pending_action == Some(action_id) && self.deferred_action != Some(action_id) {
            self.pending_action = None;
        }
    }

    fn request(
        &mut self,
        reader_generation: u64,
        lifecycle_generation: u64,
        at_us: u64,
    ) -> RequestToken {
        if let Some(current) = self.current
            && current.reader_generation == reader_generation
            && current.lifecycle_generation == lifecycle_generation
        {
            return current;
        }
        let action_id = self.pending_action.take().or_else(|| {
            (!self.current_ui_accepted)
                .then(|| self.current.and_then(|token| token.action_id))
                .flatten()
        });
        self.deferred_action = None;
        self.invalidate("superseded", at_us);
        self.next_request = self.next_request.wrapping_add(1).max(1);
        let token = RequestToken {
            request_id: self.next_request,
            action_id,
            reader_generation,
            lifecycle_generation,
        };
        self.current = Some(token);
        self.current_ui_accepted = false;
        self.record(Event::new("request_created", Some(token)), at_us);
        token
    }

    fn invalidate(&mut self, reason: &'static str, at_us: u64) {
        if let Some(token) = self.current.take() {
            let mut event = Event::new("request_invalidated", Some(token));
            event.reason = Some(reason);
            self.record(event, at_us);
        }
        self.native_pending = None;
        self.pending_ui = None;
        self.current_ui_accepted = false;
    }

    fn token(&self, reader_generation: u64, lifecycle_generation: u64) -> Option<RequestToken> {
        self.current.filter(|token| {
            token.reader_generation == reader_generation
                && token.lifecycle_generation == lifecycle_generation
        })
    }

    fn fail(&mut self, token: RequestToken, at_us: u64) {
        if self.current != Some(token) {
            return;
        }
        let mut event = Event::new("request_failed", Some(token));
        event.reason = Some("failed");
        self.record(event, at_us);
        self.current = None;
        self.current_ui_accepted = false;
        self.native_pending = None;
        self.pending_ui = None;
    }

    fn retry(
        &mut self,
        reader_generation: u64,
        lifecycle_generation: u64,
        at_us: u64,
    ) -> Option<RequestToken> {
        let token = self.token(reader_generation, lifecycle_generation)?;
        if self.pending_action.is_none() && !self.current_ui_accepted {
            self.pending_action = token.action_id;
        }
        self.invalidate("superseded", at_us);
        Some(self.request(reader_generation, lifecycle_generation, at_us))
    }

    fn accept(&mut self, token: RequestToken, native: bool, at_us: u64) -> bool {
        if self.current != Some(token) || self.current_ui_accepted {
            return false;
        }
        self.record(Event::new("ui_image_ready", Some(token)), at_us);
        self.current_ui_accepted = true;
        self.native_pending = native.then_some((token, None));
        true
    }

    fn native(
        &mut self,
        token_id: u64,
        frame_sequence: u64,
        duration_us: u64,
        full: bool,
        marker: Option<u32>,
        at_us: u64,
    ) {
        self.native_observed(
            token_id,
            frame_sequence,
            duration_us,
            full,
            marker,
            None,
            at_us,
        );
    }

    fn native_observed(
        &mut self,
        token_id: u64,
        frame_sequence: u64,
        duration_us: u64,
        full: bool,
        marker: Option<u32>,
        dithering: Option<NativeDitheringObservation>,
        at_us: u64,
    ) {
        let Some((token, written_sequence)) = self.native_pending else {
            return;
        };
        if token.request_id != token_id || self.current != Some(token) {
            return;
        }
        if marker.is_some() {
            let valid_sequence =
                match dithering.and_then(|observed| observed.replaces_frame_sequence) {
                    Some(replaced) => {
                        written_sequence == Some(replaced)
                            && frame_sequence != replaced
                            && full
                            && dithering.is_some_and(|observed| {
                                observed.software_dither_fallback
                                    && observed.hardware_y4_requested
                                    && !observed.hardware_y4_applied
                                    && !observed.dithering_delivery_uncertain
                            })
                    }
                    None => written_sequence == Some(frame_sequence),
                };
            if !valid_sequence {
                return;
            }
        }
        if marker.is_none() && written_sequence.is_some() {
            return;
        }
        let mut event = Event::new(
            if marker.is_some() {
                "send_accepted"
            } else {
                "framebuffer_written"
            },
            Some(token),
        );
        event.duration_us = Some(duration_us);
        event.frame_sequence = Some(frame_sequence);
        event.marker = marker;
        event.full = Some(full);
        if marker.is_some()
            && let Some(dithering) = dithering
        {
            event.replaces_frame_sequence = dithering.replaces_frame_sequence;
            event.hardware_y4_available = Some(dithering.hardware_y4_available);
            event.hardware_y4_requested = Some(dithering.hardware_y4_requested);
            event.hardware_y4_applied = Some(dithering.hardware_y4_applied);
            event.software_dither_fallback = Some(dithering.software_dither_fallback);
            event.dithering_delivery_uncertain = Some(dithering.dithering_delivery_uncertain);
        }
        event.boundary = Some(if marker.is_some() {
            "driver_submission_accepted"
        } else {
            "framebuffer_bytes_written"
        });
        self.record(event, at_us);
        self.native_pending = if marker.is_some() {
            None
        } else {
            Some((token, Some(frame_sequence)))
        };
    }
}

fn micros(value: std::time::Duration) -> u64 {
    value.as_micros().min(u128::from(u64::MAX)) as u64
}

fn update<R>(apply: impl FnOnce(&mut TraceState, u64) -> R) -> Option<R> {
    #[cfg(test)]
    if TEST_TRACE.with(|trace| trace.borrow().is_some()) {
        return TEST_TRACE.with(|trace| {
            let mut trace = trace.borrow_mut();
            let state = trace.as_mut().expect("The test trace is active");
            let at_us = state.last_at_us.saturating_add(1);
            Some(apply(state, at_us))
        });
    }
    let recorder = TRACE.get()?;
    let mut state = recorder
        .state
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let at_us = micros(recorder.epoch.elapsed());
    Some(apply(&mut state, at_us))
}

pub fn enabled() -> bool {
    #[cfg(test)]
    if TEST_TRACE.with(|trace| trace.borrow().is_some()) {
        return true;
    }
    TRACE.get().is_some()
}

#[cfg(test)]
pub(crate) fn capture_test_events<R>(apply: impl FnOnce() -> R) -> (R, serde_json::Value) {
    struct ResetTrace;
    impl Drop for ResetTrace {
        fn drop(&mut self) {
            TEST_TRACE.with(|trace| *trace.borrow_mut() = None);
        }
    }
    TEST_TRACE.with(|trace| {
        assert!(trace.borrow().is_none(), "Test traces cannot be nested");
        *trace.borrow_mut() = Some(TraceState::new(EVENT_LIMIT));
    });
    let _reset = ResetTrace;
    let result = apply();
    let trace = TEST_TRACE.with(|trace| trace.borrow_mut().take().unwrap());
    (result, serde_json::to_value(trace.events).unwrap())
}

/// Enable in-memory timing. No output file is opened until `finish`.
pub fn enable(path: Option<&Path>, process_entry: Instant) -> Result<()> {
    let Some(path) = path else {
        return Ok(());
    };
    TRACE
        .set(Recorder {
            epoch: process_entry,
            output: path.to_owned(),
            state: Mutex::new(TraceState::new(EVENT_LIMIT)),
        })
        .map_err(|_| anyhow::anyhow!("Performance timing is already enabled"))?;
    update(|state, _| state.record(Event::new("process_entry", None), 0));
    Ok(())
}

pub fn mark(name: &'static str) {
    update(|state, at_us| {
        let mut event = Event::new(name, None);
        event.boottime_us = boottime_us();
        state.record(event, at_us);
    });
}

fn boottime_us() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // The kernel fills this initialized, correctly aligned timespec.
        if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut time) } == 0 {
            return u64::try_from(time.tv_sec).ok().map(|seconds| {
                seconds.saturating_mul(1_000_000) + time.tv_nsec.max(0) as u64 / 1_000
            });
        }
    }
    None
}

#[cfg(feature = "startup-stage-diagnostics")]
#[derive(Clone, Copy)]
pub enum StartupTransition {
    MetadataReady,
    MetadataReceived,
    FontsReady,
    FontsReceived,
    FontsRegistered,
    AttachEnter,
    AttachExit,
    ViewEnter,
    ViewExit,
    SceneRequested,
}

#[cfg(feature = "startup-stage-diagnostics")]
#[derive(Clone, Copy, Debug)]
struct InitialSubmission {
    sequence: u64,
    marker: Option<u32>,
    timestamp: Option<u64>,
}

#[cfg(feature = "startup-stage-diagnostics")]
#[derive(Default)]
struct StartupStages {
    main: OnceLock<Option<u64>>,
    initial: OnceLock<InitialSubmission>,
    fence: OnceLock<Option<u64>>,
    transition: [OnceLock<Option<u64>>; 10],
}

#[cfg(feature = "startup-stage-diagnostics")]
static STARTUP_STAGES: StartupStages = StartupStages {
    main: OnceLock::new(),
    initial: OnceLock::new(),
    fence: OnceLock::new(),
    transition: [const { OnceLock::new() }; 10],
};

#[cfg(all(feature = "slint-ui", feature = "startup-stage-diagnostics"))]
impl StartupStages {
    fn initial_frame(
        &self,
        frame: crate::platform::FrameCheckpoint,
        clock: impl FnOnce() -> Option<u64>,
    ) {
        if frame.active
            && frame.initial
            && frame.full
            && frame.submitted
            && frame.sequence > 0
            && frame.marker.is_some_and(|marker| marker > 0)
        {
            self.initial.get_or_init(|| InitialSubmission {
                sequence: frame.sequence,
                marker: frame.marker,
                timestamp: clock(),
            });
        }
    }

    fn input_frame(
        &self,
        frame: crate::platform::FrameCheckpoint,
        clock: impl FnOnce() -> Option<u64>,
    ) {
        if frame.active && frame.initial && frame.full && !frame.submitted && !frame.input_blocked
            && self.initial.get().is_some_and(|initial| {
                initial.timestamp.is_some_and(|time| time > 0)
                    && initial.sequence == frame.sequence && initial.marker == frame.marker
            })
        {
            self.fence.get_or_init(clock);
        }
    }

    fn report(&self, output: &mut impl Write, submitted: u64) -> std::io::Result<bool> {
        let Some(main) = self.main.get().copied().flatten() else {
            return Ok(false);
        };
        if main == 0 || main > submitted {
            return Ok(false);
        }
        match self.initial.get().and_then(|initial| initial.timestamp) {
            Some(initial) if (main..=submitted).contains(&initial) => writeln!(
                output,
                "aidoku: startup_stage_diag main_us={main} initial_us={initial} submitted_us={submitted}"
            ),
            None => writeln!(
                output,
                "aidoku: startup_stage_diag main_us={main} initial_us=none submitted_us={submitted}"
            ),
            Some(_) => return Ok(false),
        }?;
        Ok(true)
    }

    fn write_transition(
        &self,
        output: &mut impl Write,
        submitted: u64,
        frame: crate::platform::FrameCheckpoint,
        costs: Option<[u64; 4]>,
    ) -> std::io::Result<()> {
        use StartupTransition::*;
        write!(output, "aidoku: startup_transition sequence={} marker={} submitted_us={submitted}",
            frame.sequence, frame.marker.unwrap_or(0))?;
        for (field, value) in [
            ("fence_us", &self.fence),
            ("metadata_ready_us", &self.transition[MetadataReady as usize]),
            ("metadata_received_us", &self.transition[MetadataReceived as usize]),
            ("fonts_ready_us", &self.transition[FontsReady as usize]),
            ("fonts_received_us", &self.transition[FontsReceived as usize]),
            ("fonts_registered_us", &self.transition[FontsRegistered as usize]),
            ("attach_enter_us", &self.transition[AttachEnter as usize]),
            ("attach_exit_us", &self.transition[AttachExit as usize]),
            ("view_enter_us", &self.transition[ViewEnter as usize]),
            ("view_exit_us", &self.transition[ViewExit as usize]),
            ("scene_requested_us", &self.transition[SceneRequested as usize]),
        ] {
            match value.get().copied().flatten() {
                Some(time) => write!(output, " {field}={time}")?,
                None => write!(output, " {field}=none")?,
            }
        }
        for (index, field) in ["render_us", "settle_us", "write_us", "send_us"].into_iter().enumerate() {
            match costs {
                Some(costs) => write!(output, " {field}={}", costs[index])?,
                None => write!(output, " {field}=none")?,
            }
        }
        writeln!(output)
    }
}

#[cfg(feature = "startup-stage-diagnostics")]
pub fn startup_stage_main_entry() {
    let timestamp = boottime_us();
    let _ = STARTUP_STAGES.main.set(timestamp);
}

#[cfg(all(feature = "slint-ui", feature = "startup-stage-diagnostics"))]
pub fn startup_stage_initial_frame(frame: crate::platform::FrameCheckpoint) {
    STARTUP_STAGES.initial_frame(frame, boottime_us);
}

#[cfg(all(feature = "slint-ui", feature = "startup-stage-diagnostics"))]
pub fn startup_stage_input_frame(frame: crate::platform::FrameCheckpoint) {
    STARTUP_STAGES.input_frame(frame, boottime_us);
}

#[cfg(feature = "startup-stage-diagnostics")]
pub fn startup_transition(stage: StartupTransition) {
    STARTUP_STAGES.transition[stage as usize].get_or_init(boottime_us);
    #[cfg(all(feature = "startup-draw-diagnostics", target_os = "linux"))]
    if matches!(stage, StartupTransition::SceneRequested) {
        slint_backend_kindle::draw_diagnostics::scene_requested();
    }
}

#[cfg(feature = "startup-stage-diagnostics")]
#[derive(Clone, Copy)]
pub(crate) enum StartupToolbarStage {
    ProbeBegin,
    ProbeEnd,
    FirstViewBegin,
    FirstViewEnd,
    SnapshotUsed,
}

#[cfg(feature = "startup-stage-diagnostics")]
static STARTUP_TOOLBAR: [OnceLock<Option<u64>>; 5] = [const { OnceLock::new() }; 5];

#[cfg(feature = "startup-stage-diagnostics")]
pub(crate) fn startup_toolbar_stage(stage: StartupToolbarStage) {
    STARTUP_TOOLBAR[stage as usize].get_or_init(boottime_us);
}

#[cfg(feature = "startup-stage-diagnostics")]
fn write_startup_toolbar(output: &mut impl Write, submitted: u64) -> std::io::Result<()> {
    let times = STARTUP_TOOLBAR.each_ref().map(|time| time.get().copied().flatten());
    let [probe_begin, probe_end, view_begin, view_end, used] = times;
    if let Some((view_begin, view_end)) = view_begin.zip(view_end) {
        let stamp = |time: Option<u64>| time.map_or_else(|| "none".into(), |us| us.to_string());
        writeln!(
            output,
            "aidoku: startup_toolbar_stage submitted_us={submitted} probe_begin_us={} probe_end_us={} view_begin_us={view_begin} view_end_us={view_end} snapshot_used={}",
            stamp(probe_begin), stamp(probe_end), u8::from(used.is_some_and(|at| at <= view_end)),
        )?;
    }
    Ok(())
}

#[cfg(feature = "slint-ui")]
fn write_startup_library_submitted(
    output: &mut impl Write,
    timestamp: u64,
    frame: crate::platform::FrameCheckpoint,
    projection: (bool, bool, bool),
) -> std::io::Result<()> {
    let (large, library_nonempty, grid_nonempty) = projection;
    writeln!(
        output,
        "aidoku: startup_library_submitted boottime_us={} sequence={} marker={} layout={} library={} grid={}",
        timestamp,
        frame.sequence,
        frame.marker.unwrap_or(0),
        if large { "large" } else { "compact" },
        if library_nonempty { "nonempty" } else { "empty" },
        if grid_nonempty { "nonempty" } else { "empty" },
    )
}

#[cfg(feature = "slint-ui")]
pub fn startup_library_submitted(
    frame: crate::platform::FrameCheckpoint,
    projection: (bool, bool, bool),
) {
    emit_startup_library(
        frame,
        projection,
        #[cfg(feature = "startup-stage-diagnostics")]
        false,
    );
}

#[cfg(all(feature = "slint-ui", feature = "startup-stage-diagnostics"))]
pub fn startup_library_submitted_with_costs(
    frame: crate::platform::FrameCheckpoint,
    projection: (bool, bool, bool),
) {
    emit_startup_library(frame, projection, true);
}

#[cfg(feature = "slint-ui")]
fn emit_startup_library(
    frame: crate::platform::FrameCheckpoint,
    projection: (bool, bool, bool),
    #[cfg(feature = "startup-stage-diagnostics")] measured: bool,
) {
    let timestamp = boottime_us();
    #[cfg(all(feature = "startup-draw-diagnostics", target_os = "linux"))]
    {
        use slint_backend_kindle::draw_diagnostics;
        draw_diagnostics::close();
        if measured && projection.1 && projection.2
            && let Some(marker) = frame.marker
        {
            draw_diagnostics::arm_library_completion(frame.sequence, marker);
        }
    }
    let Some(timestamp) = timestamp else {
        return;
    };
    let mut stderr = std::io::stderr().lock();
    if write_startup_library_submitted(&mut stderr, timestamp, frame, projection).is_err() {
        return;
    }
    #[cfg(feature = "startup-stage-diagnostics")]
    if let Ok(true) = STARTUP_STAGES.report(&mut stderr, timestamp) {
        let costs = measured.then(|| [frame.render, frame.settle, frame.write, frame.submit].map(micros));
        let mut line = Vec::with_capacity(512);
        if STARTUP_STAGES.write_transition(&mut line, timestamp, frame, costs).is_ok() {
            let _ = write_startup_toolbar(&mut line, timestamp);
            #[cfg(all(feature = "startup-draw-diagnostics", target_os = "linux"))]
            if measured {
                let _ = write_startup_draw(&mut line, timestamp, frame);
            }
            let _ = stderr.write_all(&line);
        }
    }
}

#[cfg(all(feature = "slint-ui", feature = "startup-draw-diagnostics", target_os = "linux"))]
fn write_startup_draw(output: &mut impl Write, submitted: u64, frame: crate::platform::FrameCheckpoint) -> std::io::Result<()> {
    let (Some(draw), Some(marker)) = (frame.draw, frame.marker) else { return Ok(()) };
    if !frame.active || !frame.submitted || frame.initial || frame.sequence == 0 || marker == 0 || submitted == 0
        || !(1..=8192).contains(&draw.width) || !(1..=8192).contains(&draw.height)
    {
        return Ok(());
    }
    write!(output, "aidoku: startup_draw_cpu sequence={} marker={marker} submitted_us={submitted} wall_us={}",
           frame.sequence, micros(frame.render))?;
    for (name, value) in [
        ("thread_us", draw.thread.map(micros)), ("minflt", draw.counters.map(|entry| entry.minor_faults)),
        ("majflt", draw.counters.map(|entry| entry.major_faults)), ("nvcsw", draw.counters.map(|entry| entry.voluntary_switches)),
        ("nivcsw", draw.counters.map(|entry| entry.involuntary_switches)),
    ] {
        match value {
            Some(value) => write!(output, " {name}={value}")?,
            None => write!(output, " {name}=none")?,
        }
    }
    writeln!(output, " width={} height={} format={}", draw.width, draw.height, if draw.gray { "gray8" } else { "rgb8" })
}

/// The cost array is render, prior-buffer settle, pixel write, then SEND.
#[cfg(feature = "slint-ui")]
pub fn startup_frame(
    name: &'static str,
    frame: crate::platform::FrameCheckpoint,
    covers: Option<(u32, u32, bool)>,
) {
    update(|state, at_us| {
        let mut event = Event::new(name, None);
        event.boottime_us = boottime_us();
        event.frame_sequence = Some(frame.sequence);
        event.marker = frame.marker;
        event.full = Some(frame.full);
        event.frame_cost_us =
            Some([frame.render, frame.settle, frame.write, frame.submit].map(micros));
        if let Some((slots, images, pending)) = covers {
            event.cover_slots = Some(slots);
            event.cover_images = Some(images);
            event.cover_pending = Some(pending);
        }
        state.record(event, at_us);
    });
}

pub fn with_scripted_input<R>(pointer: bool, apply: impl FnOnce() -> R) -> R {
    if !enabled() {
        return apply();
    }
    struct RestoreOrigin(&'static str);
    impl Drop for RestoreOrigin {
        fn drop(&mut self) {
            INPUT_ORIGIN.set(self.0);
        }
    }
    let previous = INPUT_ORIGIN.replace(if pointer {
        "scripted_pointer"
    } else {
        "scripted_intent"
    });
    let _restore = RestoreOrigin(previous);
    apply()
}

pub(crate) struct ActionGuard(u64);

impl Drop for ActionGuard {
    fn drop(&mut self) {
        update(|state, _| state.end_action(self.0));
    }
}

pub(crate) fn action(kind: &'static str) -> Option<ActionGuard> {
    if enabled() {
        let origin = INPUT_ORIGIN.get();
        update(|state, at_us| state.action(kind, origin, at_us)).map(ActionGuard)
    } else {
        None
    }
}

pub(crate) fn defer_action() {
    update(|state, _| state.deferred_action = state.pending_action);
}

pub(crate) fn action_failed() {
    update(|state, at_us| {
        if let Some(action_id) = state.pending_action.take() {
            let mut event = Event::new("action_failed", None);
            event.action_id = Some(action_id);
            event.reason = Some("failed");
            state.record(event, at_us);
            state.deferred_action = None;
        }
    });
}

pub(crate) fn cancel_action(reason: &'static str) {
    update(|state, at_us| {
        if let Some(action_id) = state.pending_action.take() {
            let mut event = Event::new("action_cancelled", None);
            event.action_id = Some(action_id);
            event.reason = Some(reason);
            state.record(event, at_us);
        }
        state.deferred_action = None;
    });
}

pub(crate) fn request(reader_generation: u64, lifecycle_generation: u64) -> Option<RequestToken> {
    update(|state, at_us| state.request(reader_generation, lifecycle_generation, at_us))
}

pub(crate) fn retry(reader_generation: u64, lifecycle_generation: u64) {
    update(|state, at_us| state.retry(reader_generation, lifecycle_generation, at_us));
}

pub(crate) fn token(reader_generation: u64, lifecycle_generation: u64) -> Option<RequestToken> {
    update(|state, _| state.token(reader_generation, lifecycle_generation)).flatten()
}

pub(crate) fn record(name: &'static str, token: Option<RequestToken>) {
    if let Some(token) = token {
        update(|state, at_us| state.record(Event::new(name, Some(token)), at_us));
    }
}

pub(crate) fn invalidate(reason: &'static str) {
    update(|state, at_us| state.invalidate(reason, at_us));
}

pub(crate) fn failed(token: Option<RequestToken>) {
    if let Some(token) = token {
        update(|state, at_us| state.fail(token, at_us));
    }
}

pub(crate) fn prepare_publication(token: Option<RequestToken>) {
    if let Some(token) = token {
        update(|state, _| {
            if state.current == Some(token) {
                state.pending_ui = Some(token);
            }
        });
    }
}

pub(crate) fn publish(
    reader_generation: u64,
    lifecycle_generation: u64,
    native: bool,
) -> Option<u64> {
    update(|state, at_us| {
        let token = state.pending_ui.take()?;
        if state.token(reader_generation, lifecycle_generation) != Some(token) {
            return None;
        }
        state
            .accept(token, native, at_us)
            .then_some(token.request_id)
    })
    .flatten()
}

pub struct Stage {
    token: Option<RequestToken>,
    started: Option<Instant>,
    event: &'static str,
    cache_state: Option<&'static str>,
}

impl Stage {
    pub(crate) fn new(token: Option<RequestToken>, event: &'static str) -> Self {
        Self {
            token,
            started: token.map(|_| Instant::now()),
            event,
            cache_state: None,
        }
    }

    pub(crate) fn render_result(&mut self, cache_hit: bool, memory_hit: bool) {
        if self.token.is_some() {
            self.cache_state = Some(match (cache_hit, memory_hit) {
                (true, true) => "memory",
                (true, false) => "disk",
                (false, false) => "cold",
                (false, true) => "inconsistent",
            });
        }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if let (Some(token), Some(started)) = (self.token, self.started) {
            let duration_us = micros(started.elapsed());
            update(|state, at_us| {
                let mut event = Event::new(self.event, Some(token));
                event.duration_us = Some(duration_us);
                event.cache_state = self.cache_state;
                state.record(event, at_us);
            });
        }
    }
}

pub fn native_frame_written(token: u64, frame_sequence: u64, elapsed_us: u64, full: bool) {
    update(|state, at_us| state.native(token, frame_sequence, elapsed_us, full, None, at_us));
}

#[cfg(feature = "kindle")]
pub(crate) fn native_send_accepted(
    token: u64,
    frame_sequence: u64,
    marker: u32,
    elapsed_us: u64,
    full: bool,
    dithering: NativeDitheringObservation,
) {
    update(|state, at_us| {
        state.native_observed(
            token,
            frame_sequence,
            elapsed_us,
            full,
            Some(marker),
            Some(dithering),
            at_us,
        )
    });
}

pub fn native_frame_unavailable(token_id: u64, reason: &'static str) {
    let reason = match reason {
        "no_write" => "no_write",
        "send_rejected" => "send_rejected",
        "superseded" => "superseded",
        _ => "cancelled",
    };
    update(|state, at_us| {
        if let Some((token, _)) = state.native_pending
            && token.request_id == token_id
        {
            let mut event = Event::new("native_frame_unavailable", Some(token));
            event.reason = Some(reason);
            state.record(event, at_us);
            state.native_pending = None;
        }
    });
}

pub(crate) fn cancel_native(reason: &'static str) {
    update(|state, at_us| {
        if let Some((token, _)) = state.native_pending.take() {
            let mut event = Event::new("native_frame_unavailable", Some(token));
            event.reason = Some(reason);
            state.record(event, at_us);
        }
        if state.pending_ui.is_some() {
            state.invalidate(reason, at_us);
        }
    });
}

/// Flush only after the application has stopped its timed runtime work.
pub fn finish(success: bool) -> Result<()> {
    let Some(recorder) = TRACE.get() else {
        return Ok(());
    };
    let mut state = recorder
        .state
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if state.finished {
        return Ok(());
    }
    state.record(
        Event::new("process_finished", None),
        micros(recorder.epoch.elapsed()),
    );
    state.finished = true;
    let output = serde_json::json!({
        "schema_version": 1,
        "clock": "monotonic_rust_main",
        "process_id": std::process::id(),
        "scope": "Software boundaries only; not OS exec, physical touch, panel completion, ghosting or battery latency.",
        "enabled": true,
        "finished": true,
        "success": success,
        "event_limit": state.event_limit,
        "dropped_events": state.dropped_events,
        "events": state.events,
    });
    let bytes = serde_json::to_vec_pretty(&output).context("Serialize the performance trace")?;
    drop(state);
    if let Some(parent) = recorder
        .output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).context("Create the performance trace directory")?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&recorder.output)
        .context("Create a new performance trace")?;
    file.write_all(&bytes)
        .context("Write the performance trace")?;
    file.write_all(b"\n")
        .context("Finish the performance trace")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "slint-ui")]
    fn submitted_library_frame() -> crate::platform::FrameCheckpoint {
        crate::platform::FrameCheckpoint {
            #[cfg(all(feature = "startup-draw-diagnostics", target_os = "linux"))]
            draw: None,
            submitted: true,
            sequence: 4,
            marker: Some(5),
            initial: false,
            full: false,
            active: true,
            input_blocked: true,
            render: std::time::Duration::ZERO,
            settle: std::time::Duration::ZERO,
            write: std::time::Duration::ZERO,
            submit: std::time::Duration::ZERO,
        }
    }

    #[cfg(all(feature = "startup-draw-diagnostics", target_os = "linux"))]
    #[test]
    fn cpu_line_requires_a_measured_active_business_frame_and_valid_marker() {
        use slint_backend_kindle::draw_diagnostics::DrawAccounting;
        use std::time::Duration;
        let frame = crate::platform::FrameCheckpoint {
            draw: Some(DrawAccounting { thread: Some(Duration::ZERO), counters: None, width: 1860, height: 2480, gray: true }),
            ..submitted_library_frame()
        };
        let mut line = Vec::new();
        for rejected in [
            crate::platform::FrameCheckpoint { marker: None, ..frame },
            crate::platform::FrameCheckpoint { marker: Some(0), ..frame },
            crate::platform::FrameCheckpoint { sequence: 0, ..frame },
            crate::platform::FrameCheckpoint { active: false, ..frame },
            crate::platform::FrameCheckpoint { submitted: false, ..frame },
            crate::platform::FrameCheckpoint { initial: true, ..frame },
            crate::platform::FrameCheckpoint { draw: None, ..frame },
        ] {
            write_startup_draw(&mut line, 7, rejected).unwrap();
            assert!(line.is_empty());
        }
        write_startup_draw(&mut line, 7, frame).unwrap();
        assert_eq!(line, b"aidoku: startup_draw_cpu sequence=4 marker=5 submitted_us=7 wall_us=0 thread_us=0 minflt=none majflt=none nvcsw=none nivcsw=none width=1860 height=2480 format=gray8\n");
    }

    #[cfg(feature = "startup-stage-diagnostics")]
    #[test]
    fn startup_stage_diagnostics_only_sample_the_first_accepted_initial_full_frame() {
        use crate::platform::FrameCheckpoint;
        let stages = StartupStages::default();
        let full = FrameCheckpoint {
            initial: true,
            full: true,
            ..submitted_library_frame()
        };
        for rejected in [
            FrameCheckpoint { active: false, ..full },
            FrameCheckpoint { initial: false, ..full },
            FrameCheckpoint { full: false, ..full },
            FrameCheckpoint { submitted: false, ..full },
            FrameCheckpoint { sequence: 0, ..full },
            FrameCheckpoint { marker: None, ..full },
            FrameCheckpoint { marker: Some(0), ..full },
        ] {
            stages.initial_frame(rejected, || panic!("Invalid frame read the clock"));
        }
        stages.initial_frame(full, || Some(202));
        stages.initial_frame(full, || panic!("Repeated initial frame read the clock"));
        stages.main.set(Some(101)).unwrap();
        let mut output = Vec::new();
        stages.report(&mut output, 303).unwrap();
        assert_eq!(output, b"aidoku: startup_stage_diag main_us=101 initial_us=202 submitted_us=303\n");
    }

    #[cfg(feature = "startup-stage-diagnostics")]
    #[test]
    fn startup_stage_diagnostics_never_invent_missing_or_misordered_times() {
        fn report(main: Option<u64>, initial: Option<u64>, submitted: u64) -> Vec<u8> {
            let stages = StartupStages::default();
            stages.main.set(main).unwrap();
            stages.initial.set(InitialSubmission { sequence: 1, marker: Some(1), timestamp: initial }).unwrap();
            let mut output = Vec::new();
            stages.report(&mut output, submitted).unwrap();
            output
        }
        assert_eq!(report(Some(12), None, 12), b"aidoku: startup_stage_diag main_us=12 initial_us=none submitted_us=12\n");
        assert_eq!(report(Some(12), Some(12), 12), b"aidoku: startup_stage_diag main_us=12 initial_us=12 submitted_us=12\n");
        assert!(report(None, Some(12), 13).is_empty());
        assert!(report(Some(0), Some(12), 13).is_empty());
        assert!(report(Some(12), None, 11).is_empty());
        assert!(report(Some(12), Some(11), 13).is_empty());
        assert!(report(Some(12), Some(14), 13).is_empty());
    }

    #[cfg(feature = "startup-stage-diagnostics")]
    #[test]
    fn startup_transition_fence_requires_the_accepted_initial_frame_identity() {
        use crate::platform::FrameCheckpoint;
        let stages = StartupStages::default();
        let accepted = FrameCheckpoint { initial: true, full: true, ..submitted_library_frame() };
        let input = FrameCheckpoint { submitted: false, input_blocked: false, ..accepted };
        stages.input_frame(input, || panic!("Unbound input marker read the clock"));
        stages.initial_frame(accepted, || Some(120));
        for wrong in [
            FrameCheckpoint { marker: Some(6), ..input },
            FrameCheckpoint { sequence: 7, ..input },
            FrameCheckpoint { full: false, ..input },
            FrameCheckpoint { initial: false, ..input },
            FrameCheckpoint { active: false, ..input },
            FrameCheckpoint { input_blocked: true, ..input },
            FrameCheckpoint { submitted: true, ..input },
        ] {
            stages.input_frame(wrong, || panic!("Invalid input fence read the clock"));
        }
        stages.input_frame(input, || Some(160));
        stages.input_frame(input, || panic!("Repeated input fence read the clock"));
        assert_eq!(stages.fence.get(), Some(&Some(160)));
    }

    #[cfg(feature = "startup-stage-diagnostics")]
    #[test]
    fn startup_transition_keeps_worker_overlap_and_distinguishes_absent_from_zero_cost() {
        use StartupTransition::*;
        let stages = StartupStages::default();
        stages.fence.set(Some(145)).unwrap();
        for (field, time) in [(MetadataReady, 109), (MetadataReceived, 175), (FontsReady, 105),
                              (FontsReceived, 114), (FontsRegistered, 138), (AttachEnter, 181),
                              (AttachExit, 197), (ViewEnter, 199), (ViewExit, 209), (SceneRequested, 210)] {
            stages.transition[field as usize].set(Some(time)).unwrap();
        }
        let mut line = Vec::new();
        let frame = submitted_library_frame();
        stages.write_transition(&mut line, 320, frame, Some([30, 0, 41, 2])).unwrap();
        assert_eq!(line, b"aidoku: startup_transition sequence=4 marker=5 submitted_us=320 fence_us=145 metadata_ready_us=109 metadata_received_us=175 fonts_ready_us=105 fonts_received_us=114 fonts_registered_us=138 attach_enter_us=181 attach_exit_us=197 view_enter_us=199 view_exit_us=209 scene_requested_us=210 render_us=30 settle_us=0 write_us=41 send_us=2\n");
        line.clear();
        StartupStages::default().write_transition(&mut line, 320, frame, None).unwrap();
        let text = std::str::from_utf8(&line).unwrap();
        assert_eq!(text.matches("=none").count(), 15);
    }

    #[cfg(feature = "slint-ui")]
    #[test]
    fn startup_library_log_is_one_structured_line_without_private_content() {
        let frame = submitted_library_frame();
        let mut output = Vec::new();
        write_startup_library_submitted(&mut output, 123456, frame, (true, true, false)).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "aidoku: startup_library_submitted boottime_us=123456 sequence=4 marker=5 layout=large library=nonempty grid=empty\n"
        );
        let mut output = Vec::new();
        write_startup_library_submitted(
            &mut output,
            7,
            crate::platform::FrameCheckpoint {
                marker: None,
                ..frame
            },
            (false, false, false),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "aidoku: startup_library_submitted boottime_us=7 sequence=4 marker=0 layout=compact library=empty grid=empty\n"
        );
    }

    #[test]
    fn bounded_records_report_loss_without_replacing_earlier_evidence() {
        let mut state = TraceState::new(2);
        state.record(Event::new("process_entry", None), 0);
        state.record(Event::new("window_shown", None), 10);
        state.record(Event::new("process_finished", None), 20);
        assert_eq!(state.events.len(), 2);
        assert_eq!(state.dropped_events, 1);
        assert_eq!(state.events[0].name, "process_entry");
        assert_eq!(state.events[1].at_us, 10);
    }

    #[test]
    fn stale_request_and_wrong_frame_cannot_complete_current_submission() {
        let mut state = TraceState::new(32);
        state.action("next", "scripted_intent", 1);
        let old = state.request(1, 0, 2);
        assert!(state.accept(old, true, 3));
        state.action("next", "scripted_intent", 4);
        let current = state.request(2, 0, 5);
        assert!(!state.accept(old, true, 6));
        assert!(state.accept(current, true, 7));
        state.native(old.request_id, 10, 1, false, None, 8);
        state.native(current.request_id, 11, 1, false, Some(99), 9);
        state.native(current.request_id, 12, 1, false, None, 10);
        state.native(current.request_id, 13, 1, false, Some(99), 11);
        state.native(current.request_id, 12, 1, false, Some(99), 12);
        state.native(current.request_id, 12, 1, false, Some(99), 13);
        let writes: Vec<_> = state
            .events
            .iter()
            .filter(|event| event.name == "framebuffer_written")
            .collect();
        let sends: Vec<_> = state
            .events
            .iter()
            .filter(|event| event.name == "send_accepted")
            .collect();
        assert_eq!(writes.len(), 1);
        assert_eq!(sends.len(), 1);
        assert_eq!(sends[0].request_id, Some(current.request_id));
        assert_eq!(sends[0].frame_sequence, Some(12));
    }

    #[test]
    fn lifecycle_invalidation_clears_an_accepted_native_arm() {
        let mut state = TraceState::new(16);
        let token = state.request(1, 1, 1);
        assert!(state.accept(token, true, 2));
        state.invalidate("lifecycle", 3);
        state.native(token.request_id, 1, 1, true, None, 4);
        assert!(
            state
                .events
                .iter()
                .all(|event| event.name != "framebuffer_written")
        );
        assert!(state.token(1, 1).is_none());
    }

    #[test]
    fn dithering_observation_is_bound_to_the_matching_accepted_marker() {
        let mut state = TraceState::new(16);
        let token = state.request(1, 1, 1);
        assert!(state.accept(token, true, 2));
        let dithering = NativeDitheringObservation {
            replaces_frame_sequence: None,
            hardware_y4_available: true,
            hardware_y4_requested: true,
            hardware_y4_applied: true,
            software_dither_fallback: false,
            dithering_delivery_uncertain: false,
        };
        state.native_observed(token.request_id, 7, 1, false, Some(99), Some(dithering), 3);
        assert!(
            state
                .events
                .iter()
                .all(|event| event.hardware_y4_applied.is_none())
        );
        state.native(token.request_id, 8, 1, false, None, 4);
        state.native_observed(token.request_id, 7, 1, false, Some(99), Some(dithering), 5);
        assert!(
            state
                .events
                .iter()
                .all(|event| event.hardware_y4_applied.is_none())
        );
        state.native_observed(token.request_id, 8, 1, false, Some(100), Some(dithering), 6);
        let accepted = state.events.last().unwrap();
        assert_eq!(accepted.name, "send_accepted");
        assert_eq!(accepted.marker, Some(100));
        assert_eq!(accepted.hardware_y4_available, Some(true));
        assert_eq!(accepted.hardware_y4_requested, Some(true));
        assert_eq!(accepted.hardware_y4_applied, Some(true));
        assert_eq!(accepted.software_dither_fallback, Some(false));
        assert_eq!(accepted.dithering_delivery_uncertain, Some(false));
        assert!(
            state
                .events
                .iter()
                .filter(|event| event.name != "send_accepted")
                .all(|event| event.hardware_y4_applied.is_none())
        );
    }

    #[test]
    fn software_fallback_replaces_only_its_exact_written_frame_with_a_new_full_payload() {
        let fallback = NativeDitheringObservation {
            replaces_frame_sequence: Some(40),
            hardware_y4_available: false,
            hardware_y4_requested: true,
            hardware_y4_applied: false,
            software_dither_fallback: true,
            dithering_delivery_uncertain: false,
        };
        let invalid = [
            (
                41,
                true,
                NativeDitheringObservation {
                    replaces_frame_sequence: Some(39),
                    ..fallback
                },
            ),
            (
                41,
                true,
                NativeDitheringObservation {
                    replaces_frame_sequence: None,
                    ..fallback
                },
            ),
            (
                41,
                true,
                NativeDitheringObservation {
                    hardware_y4_requested: false,
                    ..fallback
                },
            ),
            (
                41,
                true,
                NativeDitheringObservation {
                    hardware_y4_applied: true,
                    ..fallback
                },
            ),
            (
                41,
                true,
                NativeDitheringObservation {
                    software_dither_fallback: false,
                    ..fallback
                },
            ),
            (
                41,
                true,
                NativeDitheringObservation {
                    dithering_delivery_uncertain: true,
                    ..fallback
                },
            ),
            (41, false, fallback),
            (40, true, fallback),
        ];
        for (sequence, full, observation) in invalid {
            let mut state = TraceState::new(16);
            let token = state.request(1, 1, 1);
            assert!(state.accept(token, true, 2));
            state.native(token.request_id, 40, 1, false, None, 3);
            state.native_observed(
                token.request_id,
                sequence,
                1,
                full,
                Some(88),
                Some(observation),
                4,
            );
            assert!(
                state
                    .events
                    .iter()
                    .all(|event| event.name != "send_accepted")
            );
            state.native_observed(token.request_id, 41, 1, true, Some(89), Some(fallback), 5);
            let accepted = state.events.last().unwrap();
            assert_eq!(accepted.name, "send_accepted");
            assert_eq!(accepted.frame_sequence, Some(41));
            assert_eq!(accepted.replaces_frame_sequence, Some(40));
            assert_eq!(accepted.marker, Some(89));
            assert_eq!(accepted.hardware_y4_applied, Some(false));
            assert_eq!(accepted.software_dither_fallback, Some(true));
            assert!(state.native_pending.is_none());
        }
    }

    #[test]
    fn cross_chapter_wait_preserves_the_received_action_identity() {
        let mut state = TraceState::new(16);
        state.action("next_chapter", "scripted_intent", 1);
        state.invalidate("invalidated", 10);
        let token = state.request(20, 2, 1_000);
        assert_eq!(token.action_id, Some(1));
        assert_eq!(state.events[0].at_us, 1);
        assert_eq!(state.events[1].at_us, 1_000);
    }

    #[test]
    fn schema_contains_only_controlled_labels_and_numeric_identities() {
        let mut state = TraceState::new(8);
        state.action("seek", "app_dispatch", 10);
        let token = state.request(3, 5, 11);
        assert!(state.accept(token, true, 12));
        let value = serde_json::to_value(&state.events).unwrap();
        assert_eq!(value[0]["boundary"], "app_intent_received");
        assert_eq!(value[1]["reader_generation"], 3);
        assert_eq!(value[1]["lifecycle_generation"], 5);
        assert!(value.as_array().unwrap().iter().all(|event| {
            event.as_object().unwrap().keys().all(|key| {
                !["path", "book_id", "chapter_id", "url", "error", "value"].contains(&key.as_str())
            })
        }));
    }
    #[test]
    fn completed_turn_cannot_lend_its_action_to_an_unrelated_rerender() {
        let mut state = TraceState::new(32);
        state.action("next", "scripted_intent", 1);
        let turn = state.request(1, 0, 2);
        assert!(state.accept(turn, true, 3));
        state.native(turn.request_id, 1, 1, false, None, 4);
        state.native(turn.request_id, 1, 1, false, Some(1), 5);
        let rerender = state.request(2, 0, 6);
        assert_eq!(turn.action_id, Some(1));
        assert_eq!(rerender.action_id, None);
    }

    #[test]
    fn unpublished_geometry_resolution_retains_its_causal_turn() {
        let mut state = TraceState::new(16);
        state.action("previous", "app_dispatch", 1);
        let unresolved = state.request(10, 0, 2);
        let resolved = state.request(11, 0, 3);
        assert_eq!(resolved.action_id, unresolved.action_id);
        assert_eq!(resolved.action_id, Some(1));
    }

    #[test]
    fn action_scope_clears_unused_menu_but_keeps_explicit_manifest_wait() {
        let mut state = TraceState::new(16);
        let menu = state.action("menu", "app_dispatch", 1);
        state.end_action(menu);
        assert_eq!(state.request(1, 0, 2).action_id, None);
        let chapter = state.action("next_chapter", "scripted_intent", 3);
        state.deferred_action = state.pending_action;
        state.end_action(chapter);
        assert_eq!(state.request(2, 0, 20).action_id, Some(chapter));
    }

    #[test]
    fn desktop_publication_does_not_invent_a_native_failure() {
        let mut state = TraceState::new(16);
        let token = state.request(1, 0, 1);
        assert!(state.accept(token, false, 2));
        assert!(state.native_pending.is_none());
        state.native(token.request_id, 1, 1, false, None, 3);
        assert!(state.events.iter().all(|event| !matches!(
            event.name,
            "framebuffer_written" | "send_accepted" | "native_frame_unavailable"
        )));
    }
    #[test]
    fn same_generation_retry_has_a_new_identity_and_discards_late_failure() {
        let mut state = TraceState::new(32);
        state.action("next", "scripted_intent", 1);
        let old = state.request(8, 2, 2);
        let retry = state.retry(8, 2, 3).unwrap();
        assert_ne!(old.request_id, retry.request_id);
        assert_eq!(old.action_id, retry.action_id);
        state.fail(old, 4);
        assert_eq!(state.current, Some(retry));
        assert!(
            !state
                .events
                .iter()
                .any(|event| event.name == "request_failed")
        );
        let next = state.request(9, 2, 5);
        assert_eq!(state.retry(8, 2, 6), None);
        assert_eq!(state.current, Some(next));
    }
}
