# Split the first GUI window initialization

The [ordinary-card Scribe software visit](GUI_PHASES.md#v2-physical-result-window-construction-is-the-next-interval-to-split)
put backend-ready to window-constructed at **123.900 ms**. Its end marker
follows more than `AppWindow::new`; do not assign those milliseconds to Slint.
This follow-up collects new software stages in disposable firmware guests.
It does not revisit that card press, infer its inner timings, or change any
production code.

## Boundaries

The [scratch source adapter](tools/gui_phase_sources.py) adds four wall stamps
and two GUI-thread CPU reads to the existing probe. The outer wall interval
remains exactly `backend_ready` to `window_constructed`:

| Adjacent wall span | Work inside the measured bracket |
| --- | --- |
| Backend ready → window-init begin | Existing performance-trace marker and the transition to the wakeup call |
| Window-init begin → wakeup connected | Read the backend's retained wakeup FD and install lifecycle signal handlers |
| Wakeup connected → `AppWindow` created | `AppWindow::new()` and its success context, with the CPU reads inside these wall stamps |
| `AppWindow` created → projection configured | Get the generated `State` global and set the optimized Library projection flag |
| Projection configured → constructed marker | Existing timing mark and the transition to later font registration |

Wall stamps use `CLOCK_BOOTTIME`. The constructor's two inner reads use
`CLOCK_THREAD_CPUTIME_ID`. Report CPU separately, never add it to these wall
parts. The difference cannot distinguish scheduling, waits, paging or guest
clock effects. The probe does no log I/O in the measured interval. The whole
row is recorded in memory and emitted only at the already-verified Library
SEND, after the initial full frame and its matching checked input fence.

`AppWindow::new()` here is the generated application component constructor,
not the full startup of Slint or the rest of the Library. The generated Rust
initializes shared globals and root item/property bindings, registers the
item tree, gets the window adapter, and instantiates the initial tree. The
[Kindle backend's adapter callback](../../../vendor/slint-backend-kindle/src/platform.rs#L536)
clones its existing software window. It does not open the native framebuffer
or evdev; those opens occur in the later event loop. The projection span sets
one flag, not the creation or loading of all Library rows. The subsequent
bootstrap font registration, startup style read, and first draw are also
outside this window partition.

The `gui-phase v2` wire record is required explicitly for this guest-only
probe. The original v1 generator output, default parser, and physical
operator contract are unchanged. The v2 executable is not admitted by the
physical program checker. The production launcher, lifecycle/signal
semantics, evdev fallback, pixels, and frame checks remain unchanged.

## Reproduction on test-env

Use the existing [GUI firmware lab](GUI_PHASES.md#off-device-qualification)
with a fresh private workspace and include all Cargo targets' source files
in the clean export. Use the same `f3e5070` production inputs and exact
published launcher and AQ2 helper. Run `test_gui_phases.py` with the original
source before overlaying, generate the scratch overlay with
`gui_phase_sources.py --window-detail`, and build the usual release Kindle
ARM executable with Cargo at `-j6` under the shared build wrapper.

Generate the existing guest entry with `prepare_gui_phase_guest.py
--direct-helper --window-detail`. The guest-only wrapper sends the same
portrait helper arguments before reading any GUI fixture options. Use the
normal managed `--library` waiter on each 5.20.1 guest, with no stock card
injection, one fresh process per visit and the same initialized-schema
six-book fixture. Run one guest at a time. Verify populated Library and
Settings → Library, pinned process/boot and matching frames, normal exit,
restoration, fixture removal and QMP shutdown. Use distinct visit suffixes.

`qualify_gui_guests.py --window-detail` accepts two closed starts per profile
and emits a separate guest-only report. No device lock, device credentials,
old physical data, or on-device artifact is part of this procedure.

## Host checks

The ARM release build succeeded after the clean export included the example
source declared by Cargo. The 14 analyzer and reversible-source tests and
four original stock-wire tests passed. The old default overlay regenerated
byte for byte; the generated detail overlay also matched the built sources
byte for byte. The physical packer rejected the actual v2 ARM executable,
and that executable could not produce a v1 firmware qualification. Four
plain/combined portrait helper refusal cases (both model arguments, no owned
publisher) exactly matched the installed program's exit status and output in
QEMU user mode. No new diagnostic row leaked into those helper outputs.

## Results: the generated constructor dominates the window interval

[The four accepted firmware visits](evidence/window-init-firmware-20261129.json)
used the same release-mode ARM diagnostic and exact published launcher and
AQ2 helper. Both profiles took fixed direction. Every accepted visit matched
its Library and initial input fence, passed Library → Settings → Library,
restored native services, removed the fixture, and stopped. The visited
screens were also checked visually for each profile.

| Wall or CPU interval, ms | Scribe 01 | Scribe 03 | PW6 01 | PW6 03 |
| --- | ---: | ---: | ---: | ---: |
| Backend ready → window constructed (wall) | 86.480 | 110.277 | 174.413 | 303.798 |
| Connect signal wakeup (wall) | 0.312 | 0.546 | 0.608 | 1.004 |
| `AppWindow::new()` bracket (wall) | **84.832** | **105.924** | **163.399** | **300.854** |
| `AppWindow::new()` bracket (GUI-thread CPU) | 31.384 | 40.367 | 35.003 | 48.560 |
| Configure initial projection (wall) | 1.263 | 3.621 | 10.123 | 1.825 |

The five wall parts sum to the original bracket within each visit, including
two small marker gaps omitted from the table. The constructor accounted for
**96–98% on Scribe** and **94–99% on PW6**. GUI-thread CPU was only about
37–38% of the Scribe constructor wall time and 16–21% on PW6. The wall-minus-CPU
residual is not a measurement of file I/O, scheduling, or any particular
operation. Do not copy these ratios into the old physical 123.900 ms estimate.

Two visits were excluded without relaxing the acceptance gates. Scribe 02
refused portrait calibration before display takeover or GUI launch; helper
stderr was empty, so the exact condition is unknown. PW6 02 did render the
Library and complete the Settings round trip, but the application trace
reported `shutdown_timeout` rather than `shutdown_complete`. Both restored
services, removed their fixtures and stopped. Each was followed by a fresh
visit of the same profile; neither refusal contributed timing to the ranges.

**Keep signal wakeup, projection and the current UI unchanged.** If the
constructor is split further, bracket `InnerAppWindow::new()` (shared globals
and bindings), adapter acquisition and user initialization, and initial tree
instantiation in a new scratch build of the generated code. Keep wall and
thread CPU separate in that comparison and measure the instrumentation's
effect before attributing a substage. Do not attempt to save the wall residual
by skipping widget or global initialization. The [generated-constructor
follow-up](SLINT_CONSTRUCTOR.md) completed that subdivision in both guests;
it does not reinterpret any of these samples or the earlier physical visit.
