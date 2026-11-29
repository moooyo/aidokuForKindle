# GUI initialization before the first loading submission

**Keep sensor fallback and the ordinary Scribe Library card.** This is a
software-phase diagnostic, not a startup optimization or a replacement for
the paused [optical A/B](OPTICAL.md). It instruments no foreground-launch
substitute on physical hardware and does not change loading pixels, font
selection, input admission, portrait validation, or normal exit.

## Why measure this part of startup?

In one earlier ordinary Scribe card visit, display takeover took 70–90 ms and
GUI birth to the loading framebuffer match took 395–481 ms. That match is not
a driver SEND. The [separate eight-visit managed foreground cohort](evidence/historical-stage-replay.json#L236)
put Rust entry to loading SEND at 229–289 ms and the backend installation
interval at 79–98 ms. Neither cohort is a control for this trace. The later
loading-to-Library interval is longer, but none of these software endpoints
establishes how much loading time was actually visible and should be excluded.

## What the trace records

The [source adapter](tools/gui_phase_sources.py) must reverse each touched
file exactly. It writes a new scratch overlay. Product build inputs, launcher
and packaged helpers remain as before. On `f3e5070`'s application sources,
the only new output is a bounded row after the existing qualified Library
submission, using the same stderr and exact SEND timestamp, sequence, and
marker. The short-lived calibration invocation uses the same diagnostic ELF.
It takes an entry stamp but never arms or emits new stdout or stderr. Its
arguments, watchdog and descriptor lifetimes stay unchanged. These observations
are not a paired measurement of instrumentation overhead.

The [trace](tools/gui_phase_trace.rs) stores `CLOCK_BOOTTIME` timestamps in
memory. It arms only for the first managed, non-demo, non-resume Kindle
Library generation. It records no path, book text, device identifier, or
native policy value. The initial full SEND must be followed by the same
sequence and marker's checked input fence before a row can be emitted. The
separate [decoder](tools/gui_phase_report.py) checks complete ordered stamps,
owned GUI PID, initial frame/fence, and that visit's Library SEND. It omits
absolute clocks and identifiers from its summary. The recorded unit is one
microsecond, not a claim of microsecond measurement accuracy.

- Before backend installation: Rust entry, GUI dispatch, startup options,
  shutdown/wakeup setup and native geometry. The entry-to-dispatch span
  includes process-local setup and CLI parsing; it is not pure parser time.
- Backend installation: protected record/ownership admission; read-only
  framebuffer and optional live holding-sensor observation; final record and
  owner recheck; default font file staging; Slint platform install; wiring;
  device policy and activity thread startup. Holding observations are reported
  with their actual fixed/automatic mode. These markers do not identify RCU,
  scheduler, I/O, or the duration of a single syscall.
- After backend installation: window construction and font registration,
  screen geometry, the startup preference read, scene setup, and event-loop
  handoff. The preference span includes the read-only SQLite access and style
  parsing, not just SQL CPU. It is not the previously rejected post-SEND font
  delivery candidate or the later metadata loader.
- Event-loop setup: native ownership, framebuffer open, touch discovery,
  opening the initial input epoch, retained target setup, then first loading
  submission. The last interval includes the draw and SEND, not ink settling.

Only adjacent subspans form a partition. Parent spans and the later input
fence timings are not additional savings. Physical process birth brackets
come from the same boot's `SC_CLK_TCK`. The sampler's frame match is separate
from the instrumented SEND; do not subtract their times across visits.

## Off-device qualification

On `test-env`, export clean production sources from the control commit to a
private `/root/aidoku-gui-startup-*` directory. Run
`test_gui_phases.py` against an unmodified export. Generate an overlay with
`gui_phase_sources.py`, apply it only to the separate build copy, then use
`/opt/kindle-toolchain/ubuntu-run --build` and the normal release Kindle
features, with `cargo zigbuild --offline --locked --release --no-default-features
--features kindle --target armv7-unknown-linux-musleabihf -j6 --bin aidoku`.
Do not enable the render-cost or full-trace overhead in the physical build.

Use the reviewed base guest driver, firmware runner and guest mount template
from the [portrait probe](PORTRAIT_PHASES.md#reproduce-off-device). Copy the
unmodified launcher to the guest harness's diagnostic launcher slot and the
original query helper and new ELF into its `bin` directory. The
[GUI guest adapter](tools/prepare_gui_phase_guest.py) adds the same-frame
proof and keeps the existing guest identity, input, and rollback checks.
Collect two separate accepted starts per profile, with an isolated
initialized-schema six-book fixture and Settings round trip. Require clean
process exit, guest restoration, removal of owned files and verified QMP
shutdown. Pass the four distinct visit suffixes to [the guest qualifier](tools/qualify_gui_guests.py)
in Scribe, then PW6 order. The first PW6 run crossed the original 57-second
host SSH wait even though its worker later reported exit status 0 and the
fixture was restored, removed and stopped. Keep that refusal out of the
cohort. Only the outer guest QA join was extended to 102 seconds for the
repeat; the app, launcher, input, and native read deadlines did not change.
The initially copied lab query helper differed byte-for-byte from the latest
published helper. Those earlier visits are development checks; use only the
fresh visits with both exact published launcher and query bytes to qualify
physical dispatch. Two later PW6 starts refused portrait calibration before
GUI launch, once with each query build. The launcher log and empty helper
stderr do not identify their precise cause. The sequential PW6 retry uses
`--direct-helper`: the guest-only wrapper sends the same helper arguments to
the exact diagnostic ELF before reading GUI-only fixture options. The normal
launcher and its calibration gates remain untouched. The launcher in the guests is the managed
Library waiter, not a stock card press. These are not physical time budgets.

### Firmware results

[The four accepted visits](evidence/gui-startup-firmware-20261129.json) used the
same diagnostic ARM ELF and exact published launcher and AQ2 helper. Both
profiles completed the six-book projection, checked initial frame and input
fence, Settings round trip, native restore, fixture removal and guest shutdown.
All four took the fixed-direction branch. Nothing here times the automatic
holding-sensor check on a physical Scribe.

| Software span (range across two independent visits) | Scribe | PW6 |
| --- | ---: | ---: |
| Rust entry to loading SEND | 1,110–1,539 ms | 1,604–2,387 ms |
| Backend installation | 169–436 ms | 316–330 ms |
| Calibration validation inside installation | 110–162 ms | 184–221 ms |
| Default-font staging | 4–6 ms | 2–12 ms |
| Startup-style read before configuring the loading scene | 243–284 ms | 506–580 ms |
| Event-loop call to loading SEND | 383–509 ms | 221–468 ms |

The calibration validation in this table is the GUI-side recheck of the
already published record, not the pre-takeover publisher. The small default-font
write is not the whole Slint/backend install. Intervals overlap, and load and
wrapper input differ by profile; do not subtract a visit or these ranges to
infer a change in startup. The repeated style-read lead justifies keeping that
boundary in the physical diagnostic, not removing the read.

## Physical diagnostic boundary

The [operator generator](tools/prepare_stock_gui.py) creates a fresh v4-based
operator, with a different operator/diagnostic ID. It uses the same pinned
transport, read-only/no-input locator, reserve and lease lifecycle, tap limit,
frame checks, and readback/finalization rules. It does not read or resume a
retired operator workspace. The measurement payload keeps both the untouched
published application reference and a separate verified ARM diagnostic file.
[The device adapter](tools/stock_gui_device.py) substitutes one journaled
**application** bind for the former launcher bind. It verifies the original
launcher from the waiter's mount namespace and the selected app from the live
GUI's executable and namespace. The original executable identity and bytes,
other reference files, native state, and absence must be verified before
accepting results. No app installation or hook modification is involved.
The diagnostic runs from a newly staged file. Neither staging nor the
original-byte checks measure or control cache residency; do not identify a
repeated installed-file start or a cold-cache start from this visit.

Before a real locator, qualify both guest profiles and run the existing
admission, disconnect/recovery, transport, timeout ABI, navigation and lock
suites against the generated templates. [Host evidence](evidence/gui-startup-host-20261129.json)
records all 96 automated checks and the separate ARM/helper checks.
`test_stock_gui.py` additionally checks a sealed **disposable** synthetic
packet, the typed trace join, and real bind/unbind in a private Linux mount
namespace, including the live selected executable's `/proc` identity.
Never use its synthetic guard or any historical frame for a real tap. Use `preflight locator`, then
one no-input visit from the already active native Library. After verified
return, classify and seal only that visit's frame. Then preflight one measure
visit, acquire a fresh owner and token just before operating, and allow at
most one guarded official card click. A refusal is not a timing sample and
does not relax any gate. Do not retry an uncertain input or use a foreground
launch to replace it. The [post-release analyzer](tools/stock_gui_report.py)
requires positive closeout and independent verified release before publishing
relative times. Pinned secrets, logs and private frames never enter Git.

The inherited operation window starts at dispatch, not at staging. Read-only
admission must pass before reservation can create a device journal. A locator
without a confirmed active native Library or whole official card does not try
to wake the device or change tabs. The app overlay is never a substitute for
a current entry/installation check. If a click or unmount could have happened,
use only the same visit's bounded readback and original-owner repair after
uncertain transport. A refusal after verified cleanup remains a refusal.

## First physical attempt: no startup timing; later restored and released

The [new Scribe locator and measurement receipts](evidence/gui-startup-physical-20261129.json)
are separate from every earlier launcher A/B. The no-input locator closed and
released; the off-lease classifier confirmed one whole official card in its
fresh capture. The separately acquired measuring visit passed admission,
reservation, and the owned temporary application bind. It refused at
`unique_stock_card` in the subsequent live target check, before the sampler,
card input intent, or tap. The grouped refusal does not establish whether the
native guard, Library selection, artwork match, or receipt publication failed.
There was no card opening or startup sample.

The automatic close refused, a readback returned `PENDING`, the single
original-owner repair request refused, and another readback remained
`PENDING`. That is not proof of a pending mount in particular, and not a
verified restoration. A separately validated [read-only observer](tools/observe_stock_gui.py)
then attempted to observe this exact pre-input attempt, under the same owner
and shared lock. It received SSH status 255 and no valid device reply. A
passive Linux neighbor-cache inspection subsequently showed `FAILED`; that
does not identify the cause of the earlier refusal. Seven private branches
checked that the observer does not request input or change modeled files;
[the retained replay](tools/test_stock_gui_observe.py) also checks separation
from the frozen mutation dispatcher and release receipts (nine tests total).
The observer does not release or finalize. The host still verified the
original durable owner while the link was unavailable.

After an independently observed link change, the same owner's readback
found the one still-owned temporary bind, no card input or verified tile row,
and exact native desktop, navigation, lighting and catalog state. Eleven
[readback and detachment tests](tools/test_stock_gui_observe.py) passed. The
separate [one-shot detach](tools/stock_gui_detach.sh) revalidated that exact
pre-input scope and used the original owned unmount, with no navigation,
card input, or second general repair. The public application was restored and
compared byte for byte. The frozen original recovery then observed `EXACT`,
confirmed the close, removed the owned files and journal, independently
verified absence, and released the original owner/token at **12:36:23.034229
Asia/Shanghai**. No peer's file or installation was changed.

**Do not reopen this attempt or count it as a timing sample.** The refusal
occurred with the old ordering (bind before live target check). It shows the
failure and its cleanup, not that the bind caused the target refusal. The v2
operator requires the existing live target and its exact, scoped receipt
while the official executable is still in place. Failure leaves no
application mount and exports only a fixed reason category. Only then can it
bind and start the sampler. The original tap helper still rechecks the live
geometry and artwork itself before emitting a button pair, so an earlier
receipt never authorizes tapping a changed screen. The follow-up's locator
and measure plans must be fresh. [The v2 preflight](evidence/gui-startup-v2-offline-20261129.json)
passed 97 host checks, including six refused/accepted target-receipt scenarios,
and retained the same firmware-qualified program bytes. Preserve the
ordinary card and optical hold.

## v2 physical result: window construction is the next interval to split

[One closed Scribe visit](evidence/gui-startup-v2-physical-20261129.json) opened
the official card through the native Library. It used the real automatic
orientation branch and a temporarily selected copy of the `f3e5070` sources
with only GUI timing added. Physical closeout proved the original program,
launcher, query helper, native state, and absence; the independent owner/token
release was at **12:53:56.340940 Asia/Shanghai**. No installation was written.
The final framebuffer showed the correct empty Library and navigation. These
measurements are for that visit and that newly staged diagnostic ELF, not a
repeated warm installed-file cohort or an A/B.

| Software interval from this visit | Measured duration |
| --- | ---: |
| GUI process birth to first loading SEND | **480.411–490.412 ms** |
| Rust entry to first loading SEND | **464.784 ms** |
| Entire backend install | **151.103 ms** |
| Backend ready to window construction marker | **123.900 ms** |
| Startup-style read | **88.537 ms** |
| Event-loop call to loading SEND | **58.636 ms** |

Backend installation includes **64.520 ms** of calibration validation, of
which **24.782 ms** spans the optional live holding-sensor branch. Default-font
staging took **0.379 ms**; service threads took **3.204 ms** to start. The
**82.964 ms** after font staging includes environment setup, platform objects,
and Slint registration, not just one call. The window interval also includes
signal-wakeup connection and initial projection configuration around
`AppWindow::new`; do not call it 124 ms of Slint construction CPU. Of the
adjacent pre-SEND spans this was the largest single span. The style read was
second, but was larger than the total install in three of the four firmware
visits, not in this physical visit. Do not mix the guest and physical rankings.

**Recommendation:** instrument signal-wakeup connection, `AppWindow::new`,
and initial state configuration separately before choosing a code change.
Use matching process and initialized preferences on both profiles; preserve
the existing ownership and first-frame/input barriers. The second lead is the
style read (open, query, parse); do not remove or cache it until the source of
its elapsed time is known and unchanged locale/night-mode behavior is shown.
Do not spend the next iteration on default-font writes, service spawns,
evdev fallback removal, or a renderer rewrite based on this visit. The
[window-initialization follow-up](WINDOW_INIT.md) adds those marks only in
isolated guests; it does not subdivide this physical timing retrospectively.

The independent legacy loading-pixel endpoint still refused
`no_unique_loading_framebuffer_match`. No scan was missed, and fifteen
half-turn scans matched the public title and blank toolbar/navigation regions.
The Simplified Chinese label agreed at all six sampled positions of those
scans; the public assets matched byte for byte. However, the current lattice
sampled just **one** dark label position instead of the required two. The
accepted output contains no framebuffer onset/dwell estimate. The strict
analyzer still rejects; its explicit GUI-only summary retains the refusal and
only separates the independently bound software data. Initial SEND, its
same-marker input fence and the Library SEND are not optical edges. Keep the
optical A/B paused, and do not infer a user-visible improvement from this
single diagnostic.
