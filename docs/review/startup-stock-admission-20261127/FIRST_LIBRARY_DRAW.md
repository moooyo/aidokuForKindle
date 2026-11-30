# Scribe first Library draw and submission

This diagnostic asks which parts of **requesting the first Library scene to
its accepted display submission** take wall time. It does not repair or
replace the installed application, time visible ink, or calculate the first
screen with the loading-page duration excluded. The
[installed Scribe observation](INSTALLED_CARD.md#physical-scribe-visit) binds
GUI birth to Library submission at 1.676–1.687 s but does not contain its
internal frame costs.

## Same-frame timing

Use the existing `startup-draw-diagnostics` feature on the `f3e5070` sources.
The ordinary `startup_library_submitted`, `startup_stage_diag`,
`startup_transition` and `startup_draw_cpu` rows must be in the same bound,
normally exited worker's log. Join the Library stamp, frame sequence and
marker across rows. The isolated guest's complete GUI trace must identify the
same live app and frame, with an earlier full loading SEND and its matching
input-ready checkpoint. The empty Library is a valid business frame; visual
qualification requires its empty-state content and selected Library tab, not
just different pixels from stock.

The [analyzer](tools/first_library_draw_report.py) reports the existing
backend's four costs on that accepted frame:

- **Draw:** wall time around the software renderer. GUI-thread CPU and the
  optional fault/switch counters are sampled separately. The signed difference
  is not an identified storage or scheduler interval.
- **Previous update settle:** the measured check before writing mapped pixels.
  This is not a measurement of every earlier wait in the event loop.
- **Write:** the application's framebuffer pixel-write path, not physical scanout.
- **SEND:** the backend's submission call which returned success, not
  acknowledgement or ink settling. This path can also do a recovery rewrite.

The gap between scene request and receipt not covered by the four costs is
**unaccounted elapsed time**. It is not necessarily a pre-draw wait and cannot
be assigned to rendering, downloads or input. Do not mix endpoints or
arithmetically fill missing data from another visit. Earlier Scribe transition
and draw-accounting results are [separate physical cohorts](../startup-release-draw-20261122/README.md).

## Isolated firmware check on test-env

Use a new private `/root/aidoku-first-library-draw.*` workspace. Export the
unchanged `f3e5070` sources into `source/`, including example targets, and
use the normal shared Linux build wrapper at `-j6`. Enable
`kindle,startup-draw-diagnostics` on the ARMv7 release build and stage it as
`bin/aidoku`. Keep the published release and previous results read-only. Copy
the unadapted `guest-driver.py` and `verify-firmware.sh` prerequisites from the
[existing guest QA procedure](PORTRAIT_PHASES.md#reproduce-off-device) into
`support/`. Prepare this visit using the
[guest adapter](tools/prepare_first_library_draw_guest.py) with the verified
`f3e5070` development ZIP. The adapter checks exact launcher bytes and extracts
the packaged query helper; it generates neither a launcher bind nor a
physical device operator.

Run `test_first_library_draw_report.py` on `test-env`, then
`sh verify-draw-firmware.sh scribe TAG` from the generated work directory with
a fresh tag. It launches an isolated, offline, Simplified Chinese empty Library
through the normal managed `--library` waiter. The guest-only wrapper sends
portrait calls directly to the ELF and enables the existing full startup trace
for the GUI cross-check. Check Library → Settings → Library via QMP, inspect
the resulting Library image, and require the same boot, executable, log and
GUI identity, normal exit, unchanged staged launcher, removal of the fixture,
native-state restoration and guest shutdown. Do not use this managed run to
claim a physical ordinary-card result. No production UI or policy changes are
part of this study.

## Result: November 30

The ARM release build and all six parser checks passed. The
[closed Scribe 5.20.1 guest sample](evidence/first-library-draw-scribe-20261130.json)
showed the correct empty Library, including the Browse sources button and
selected Library tab. The normal Settings round trip, same-frame replay,
ordinary exit, intact stock services and launcher, fixture removal and guest
shutdown all passed.

From requesting the Library scene to SEND was **901.748 ms** in this guest:
software draw **818.624 ms**, prior-update settle **0.143 ms**, pixel write
**12.536 ms**, submission call **0.779 ms**, and **69.666 ms** unaccounted.
The draw thread used **404.540 ms CPU**. The **414.084 ms** residual and the
126 major faults do not identify a file, an I/O duration or run-queue delay.
The display/input check and any other earlier waits are not counted as the
same-frame settle cost. No new physical timing or estimate of a production
speedup follows.

## Ordinary-card measurement protocol

The installed app cannot emit these internal records and the older
`gui-phase` operator expects a different wire. The
[draw operator](tools/prepare_stock_draw.py) adapts the app-only v4 plan:
only the reviewed diagnostic ELF is temporarily bound over the official app.
The ordinary native document and launcher, helpers and installed bytes stay
unchanged. No full performance trace flag or guest wrapper is used physically.
Validate the exact ELF in a new Scribe guest and replay its same-frame record
and the host custody suites before qualifying a new no-input locator. Use
only the released locator's own image to seal the one conditional opening,
with the [shared lease](READY_QUEUE.md) acquired separately for each batch.

The device binds the regular waiter/worker/runner/GUI tree, log inode, boot
and mount ID. The live card is verified before binding and at the tap.
Recovery may not adopt an unregistered mount ID, retry a possible tap, or
remove a foreign layer. The operator requires ordinary exit, catalog
completion, original executable and native state readback, independent
absence, and verified owner/token return. Its output contains only bounded
frame/log records; after return visually verify the same visit's full Library
capture, then run [the closed-visit analyzer](tools/stock_draw_report.py) with
`--reviewed-grid`. A failed capture or release is not a timing sample. The
physical path accepts a correct empty or populated grid but is Scribe-only;
this does not change PW6 support. Do not use any earlier payload, capture,
lease, or its release as current proof of availability.

## Physical Scribe result: November 30

The [sanitized same-visit record](evidence/first-library-draw-physical-20261130.json)
covers one ordinary-card open. The exact diagnostic ELF passed the Scribe
firmware replay before dispatch, and all 93 host checks passed, including the
real isolated mount, interrupted transport, and Scribe watchdog checks.
The no-input locator verified return at **23:54:07.297908 Asia/Shanghai**.
The separate measurement verified original bytes and native state, removed
its files and verified release at **23:57:38.488822**. The closed visit's
framebuffer showed the correct empty Library and navigation. The source
was `f3e5070`, but the timed executable was the temporary diagnostic ELF,
not the installed executable. Neither the launcher nor the card changed.

**Library scene request to accepted SEND: 288.376 ms.** The same frame
spent **264.971 ms** drawing (approximately 92% of that span), **0.014 ms**
in the measured previous-update check, **17.127 ms** writing pixels,
**0.191 ms** in the submission call and **6.073 ms** unaccounted. Draw CPU
was **54.531 ms** on the GUI thread. The **210.440 ms** signed wall-minus-CPU
residual is not identified as I/O or run-queue delay; 126 major faults are
counts, not durations or proof of a faulting file. Prioritize explaining
substantial elapsed waits rather than the tiny SEND call or individual paint
micro-optimizations.

For this visit only, Rust entry to loading SEND was **316.213 ms**, loading
SEND to its checked input-ready fence **365.274 ms**, and fence to Library
scene request **162.419 ms**. GUI birth to Library SEND was **1.142–1.153 s**;
release to Library SEND was **2.329–2.382 s** (rounded outwards). The
separate installed sample's 1.68 s is not subdivided by these times. This is
not a paired comparison, visible-ink timing, or the user's loading-excluded
first screen. No configuration or implementation was changed on the device.

## Distinguishing runnable delay from blocked time

The 210.440 ms is inside the software render interval, before the measured
settle, framebuffer write and SEND. It is not the previous display update or
an e-ink acknowledgement. Replaying the retained physical receipts cannot
split it: they contain no same-frame scheduler deltas. The 126 major faults,
128 voluntary switches and 101 involuntary switches are counts, not paired
waits. The same draw had no books or cover slots. Bundled fonts are immutable
ELF-backed slices, so page access can be lazy, but neither a mapped file nor a
font table can be identified by the original counters.

### Exact firmware capabilities

The original Scribe 5.19.5 recovery FIT (4794320058) and the existing 5.20.1
Scribe guest FIT (4893930050) are distinct 4.9.77 builds. Read their embedded
config with the [existing FIT inspector](tools/inspect_evdev_release_boot.py),
without mounting the firmware. Both enable `SCHEDSTATS`, `SCHED_DEBUG`,
`TASKSTATS`, `TASK_IO_ACCOUNTING` and `PERF_EVENTS`, but neither enables
`TASK_DELAY_ACCT`, kprobes, uprobes, or syscall tracing. In the exact 5.19.5
[GPL source](https://s3.amazonaws.com/kindledownloads/Kindle_src_5.19.5_4794320058.tar.gz)
(`gplrelease/linux-4.9.tar.gz`), `fs/proc/base.c:484` exposes runnable delay
via `schedstat`. More useful here is `kernel/sched/debug.c:956`, which exposes
`wait_sum`, `sum_sleep_runtime` and `iowait_sum` for CFS when schedstats is
enabled. `kernel/sched/fair.c:954` accounts sleep and blocked time until the
task is re-enqueued; `iowait_sum` is the part charged while `in_iowait` is set.
It is a scheduler classification, not the elapsed `read(2)` time or an eMMC
service interval. Neither the per-task byte counters nor the disabled task
block-delay accounting can provide a file-specific duration.

The same ARM source passes the fault address to the major-fault software
perf event (`arch/arm/mm/fault.c:330–346`). If needed, a future thread-scoped
capture could join those addresses to mappings. It was not performed here;
the event is emitted at the accounting point, not at both ends of a wait.
Even mapping a fault to the ELF would not distinguish embedded font data
from code or other read-only data without resolving the file offset.

### Same-frame scheduler probe

The [scratch-only probe](tools/draw_wait_study.py) keeps the existing
`startup-draw-diagnostics` CPU, fault and frame records. Only the opted-in
managed startup reads the current GUI thread's `/proc/thread-self/sched`
before and after the original render span. The enclosing timestamps bound
possible measurement-edge time; a malformed, missing, backwards or overly
wide interval is refused. Samples must match the accepted Library frame's
sequence, marker and BOOTTIME submission, not a subsequent GUI event. It
records ready queue delay, total time not runnable, and its kernel I/O-wait
subset. These are elapsed scheduler deltas, not an atomic joint snapshot or
proof of which task, lock or device was responsible. Do not add the I/O term
to the total blocked term.

The guest-only runner verifies its isolated identity and saves, enables if
needed, and restores scheduler accounting. Before launching Aidoku, the
[control binary](tools/draw_wait_control.rs) checks that a known timed sleep
registers as not runnable without an I/O wait, and two CPU-only threads on one
allowed core produce ready queue delay without comparable blocking. Only the
control uses CPU affinity; the app, launcher and actual render order do not.
No device-global state is changed outside the disposable guest.

### Isolated Scribe result: December 1

The first runner stopped at the control before opening Aidoku: the original
4 KiB cap was too small for Lab126's extra scheduler rows. It cleaned its
fixture, restored scheduler accounting and native state, and stopped. The
8 KiB sampler passed the updated ARM build, two Rust parser checks, four
scheduler analyzer checks and the six existing same-frame tests on `test-env`.
The runner refused PW6 before boot. There is one accepted Scribe application
visit, not two. Its controls bounded a 240 ms requested sleep at 235.55–240.16 ms
not runnable with no accounted I/O wait, and the same-core competition at
144.80–146.12 ms runnable delay with no accounted blocking.

| First empty Library draw, same guest frame | Time |
| --- | ---: |
| Software draw elapsed | 671.355 ms |
| GUI-thread CPU | 311.218 ms |
| Elapsed minus CPU | 360.137 ms |
| Runnable, waiting for CPU | 313.892–317.198 ms |
| Not runnable | 39.628–42.935 ms |
| Of which: kernel-classified I/O wait | 39.004–42.311 ms |

The enclosing sampler was 3.306 ms wider than the render timer. The bracket
covers measurement edges, not scheduler-clock or emulator timing errors.
The off-CPU residual in this guest is dominated by runnable delay even with
128 major faults. Neither a culprit process nor a faulting file was measured.
The [sanitized record](evidence/first-library-draw-wait-scribe-20261201.json)
contains the raw arithmetic deltas and the conservative render bounds. The
same boot, log, app, frame and input fence, the visually checked empty shelf
before and after Settings, normal exit, stock desktop and idle policy,
scheduler setting restoration and guest shutdown all passed.

**Do not assign the guest's proportions to the earlier physical 210.440 ms.**
To decide whether this is worth optimizing on Scribe, the next evidence needs
one fresh ordinary-card sample with the same-frame scheduler split. If runnable
wait dominates there, identify overlapping CPU consumers before considering
a change. If kernel I/O wait dominates, validate per-thread major-fault address
sampling and map those addresses to exact file offsets; timestamps of such
fault events do not by themselves time the blocking episodes. Do not warm the
whole ELF, change process priority or optimize raster code on these samples.
There was no physical access, physical lease, promotion test or net first-screen
measurement in this follow-up.

### Reproduce off-device

Use `test-env` and a new private `/root/aidoku-first-draw-wait.*` workspace.
Export `f3e5070` into `source/` (include `LICENSE` and `examples/`), create
`bin/` and `logs/`, and put the tracked review tools in `tooling/`. Use the
unadapted `guest-driver.py` and `verify-firmware.sh` templates from the
[existing guest QA procedure](PORTRAIT_PHASES.md#reproduce-off-device) in
`support/`. `$release` is the verified `f3e5070` development ZIP with its
verification record beside it. The generator only modifies the scratch
export. Never package either of the two test executables.

```sh
python3 -IB "$work/tooling/test_draw_wait_study.py"
python3 -IB "$work/tooling/test_first_library_draw_report.py"
python3 -IB "$work/tooling/draw_wait_study.py" source "$work"
/opt/kindle-toolchain/ubuntu-run --build "$work" sh -ec '
  cd /work/source
  export CARGO_INCREMENTAL=0 CARGO_PROFILE_RELEASE_LTO=false
  export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_TARGET_DIR=/work/target
  cargo zigbuild --offline --locked --release --no-default-features \
    --features kindle,startup-draw-diagnostics --target armv7-unknown-linux-musleabihf \
    -j6 --bin aidoku --bin draw_wait_control
  out=/work/target/armv7-unknown-linux-musleabihf/release
  install -m 700 "$out/aidoku" /work/bin/aidoku
  install -m 700 "$out/draw_wait_control" /work/bin/draw-wait-control
'
python3 -IB "$work/tooling/draw_wait_study.py" guest "$work" "$release"
sh "$work/verify-draw-wait-firmware.sh" scribe "$tag"
```

Use a new simple tag. Require both controls, the initial input fence, the
accepted empty shelf, the Settings round trip, ordinary exit, complete
artifact removal, native and scheduler-setting restoration, and guest stop.
Review both Library screenshots and independently replay the launcher output
using the original frame analyzer and the scheduler probe. Keep only the
necessary aggregate evidence, not the raw launcher log or process identities.
