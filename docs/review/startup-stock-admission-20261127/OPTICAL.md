# Scribe first screen: external-video calibration

## Scope and current gate

Measure a normal **Aidoku card opening from the Scribe's native Library**.
The endpoint is the first optically visible, usable Aidoku Library, not its
framebuffer, SEND, driver acknowledgement, or all covers arriving. Subtract
only the interval during which the loading screen is actually visible. The
first-generation cleanup candidate (B) stays off the installed control until
there is a qualifying optical comparison. The old digital cohort is closed;
no visit or capture from it can be used as a new guard or optical sample.

The v4 diagnostic operator, synthetic optical timing checks, and an isolated
release-witness replay have passed on `test-env`. The [same-version firmware
check](#scribe-5195-firmware-clock) found no RECORD provider in the stock Xorg
image. Do not use the RECORD-based witness on that Scribe. No video capture
or `ffprobe` was available on the checked Linux host or its isolated toolchain.
There is **no ready notice and no physical calibration result**. The
[dispatch replay](#stock-dispatch-attribution) ruled out the existing process
proof as an independent delivery witness. Keep the study parked unless a
supported witness and capture chain can independently pass preflight.

## Capture and trigger preflight (no Kindle access)

- Use a fixed external high-speed camera, preferably global shutter at
  **480 fps or faster**. A real 240 fps camera can qualify only if the measured
  bounds pass; the nominal rate is not evidence. Lock its exposure, focus,
  geometry and gain. Frame the whole display and an in-view timing witness
  together. Avoid flicker, glare, moiré and any occlusion of the required
  Library regions. Preserve only private original footage and review inputs;
  use no footage of unrelated activity and publish aggregates only.
- Qualify the exact capture and decode path on a bench fixture. Film an
  independent clock-driven patterned light and a target across the screen
  region while capturing the witness. Verify exposure/readout skew of those
  regions, the PTS clock scale against the reference, and consecutive source
  frames across several clip positions. Test dropped/repeated frames and
  retimed slow-motion exports with the known pattern. Do not transcode,
  interpolate, trust metadata frame rate, or replace missing timestamps.
  Record conservative bounds for clock-rate error (ppm) and time of exposure
  relative to PTS (`frame_padding_us`, including readout and residual jitter).
  Requalify if the rig, capture mode, lens position, or decode path changes.
- Keep the existing guarded paired XTEST tap: one matching card, one press,
  one release, no input fallback. The archived device-clock brackets were
  **51.819–54.035 ms** wide; they begin before queuing the pair, not after its
  nominal 50 ms server delay. They cannot resolve this experiment, even with
  an ideal camera. Do not subtract that delay or use host command launch,
  received SSH output, a pointer motion, or a Kindle screen update as release.
- Prepare a **passive server-side ButtonRelease witness**, with the matching
  button, root location and single-run identity. Bench-verify that it observes
  the existing XTEST release rather than causing input. Use a timestamped
  external light cue after that observation. Bound the server-event clock to
  the reference clock and the light's actual edge to that same clock (using
  timestamp brackets around round trips, not the midpoint or an average
  latency). Include server timestamp quantization, scheduling/transport,
  clock drift and measured light response. Keep a bound for **this visit**
  on `light edge − actual release`, not the smallest bench latency. Qualify
  the witness on an isolated X display with the same guarded event sequence,
  including delayed/missing replies, unrelated or duplicate button events, and
  a slow recording. Require a supported passive event interface for the real
  firmware; an unavailable interface or unbound cue is a stop, not permission
  to instrument the card or substitute a different entry. The Xvfb result
  below qualifies neither a Scribe listener nor a reference-light device.

## Release-witness bench result

The [test-env replay](evidence/release-witness-xvfb-20261128.json) exercised
an unchanged guarded, paired ARM input fixture on a new local Xvfb. RECORD
selected only core button device events. The fixture recipient independently
confirmed the same single press and release at the guarded location with or
without observation. Missing or extra events, a wrong location, a refused
helper receipt, a slow sample, and a changed Library footer were covered.

Across 24 rotating blocks, the original helper refused **0/24** without an
observer and **0/24** with RECORD alone. It refused **11/24** with rapid
`XQueryPointer` alone and **9/24** with both. For the other 15 combined runs,
the interval from the last still-pressed query send to the first clear reply
was **1.175–1.449 ms** wide (median **1.221 ms**), with no use of the nominal
press delay or the observer callback time. Those intervals demonstrate local
resolution only. Polling materially disturbed the original acceptance rate
in this fixture, so **do not use it during a real measurement**. The aggregate
helper refusal does not establish its low-level cause, and no guard was changed.

RECORD alone was effective as an event source in Xvfb. The separate
[clock replay](evidence/release-event-clock-xvfb-20261128.json) read four
64-bit XSync `SERVERTIME` values before and after each guarded input, with
no pointer or clock query during the click. It matched the recorded button
pair and its 32-bit wire timestamps against the fixture recipient. The
interval mapper binds the timestamp's wrap epoch, keeps the full request and
reply brackets, and checks a caller-supplied stamp-age and relative-rate
model. It does not derive this model from a low median or from the counter's
advertised resolution. The helper's original receipt is an independent
consistency check, not a way to narrow an otherwise invalid interval.

In 24 alternating pairs, this setup did not trigger an input-helper refusal
(0/24, versus 1/24 for the unobserved control). The local `SERVERTIME` field
advertised 4 ms resolution. A distinct 2 ms fixture-only bound for timestamp
rounding and age was checked against the local monotonic clocks at every
probe. **Eight** observed slots failed that anchor check; they were not timed
or replaced. The other **16** returned **2.553–3.492 ms** release intervals
(median **3.334 ms**), all within the 4 ms software budget. The bench model
can resolve the event when its checks hold; this is **not** a qualified clock
for the Scribe or proof of a reliable end-to-end optical method.

Do not widen the assumed timestamp span to admit rejected slots. The
following firmware result rules out taking this RECORD harness to the stock
Scribe, regardless of its Xvfb precision.

To reproduce, use a fresh `/root` or temporary Linux workspace and copy
`tools/test_stock_release_witness.py`, `tools/release_event_clock.py`, and
`tools/test_release_event_clock.py` there. Run the independent interval tests
with `python3 -IB "$work/test_release_event_clock.py"` on `test-env`. Put the retained matching paired
ARM `fixture-input` and its `artwork.py` under `tooling/`, along with the
public `aidoku-cover-v2.png` and ARM loader/libraries under
`tooling/host-ocr/lib`. Identify the retained fixture by the associated
validated production helper's byte equality, not by an old attempt or image.
Run from the isolated toolchain on `test-env` (bound the outer process too):

```sh
/opt/kindle-toolchain/ubuntu-run "$work" env AIDOKU_XVFB_FIXTURE=1 \
  xvfb-run -a -s '-screen 0 1860x2480x24 -nolisten tcp' \
  python3 -IB /work/test_stock_release_witness.py
```

Keep the full fixed-arm disposition count if repeating this bench test in a
new workspace. Do not copy fixture artifacts into a physical payload.

## Scribe 5.19.5 firmware clock

The [same-build static review](evidence/firmware-event-clock-scribe-5195.json)
used Amazon's Scribe 5.19.5 recovery update and Linux source release on
`test-env`. The unmodified, read-only root filesystem reported build
`058-juno_1905_barolo_bellatrix3-479432` and contained the ARM Xorg 1.20.14
binary. No vendor firmware program was run or installed.

- **No stock server-side RECORD provider.** The server's built-in table
  registers `SYNC` and `XTEST`; no RECORD name, initializer, or default
  server module was found. The stock `x.conf` / `makexconfig` / `lxinit`
  startup files showed no added provider. The generated runtime configuration
  was not inspected. `libXtst` has `XRecordQueryVersion` and related **client**
  APIs, which do not add an extension to the server.
- **The clock path is shared.** XTEST button handling calls
  `GetPointerEvents`, which takes its time from `GetTimeInMillis`. The
  `SERVERTIME` callback for SYNC `QueryCounter` samples that same function
  and extends the 32-bit millisecond value across wrap. The counter's 4 ms
  resolution field is metadata, not a measured error or event-age bound.
- **Do not carry over the Xvfb coarse-clock model.** `GetTimeInMillis` uses
  `CLOCK_MONOTONIC_COARSE` only at a reported resolution below 1 ms. The
  recovery `boot.img` embeds a Linux 4.9.77-lab126 configuration with `HZ=100`;
  the matching kernel's `posix_get_coarse_res` returns `KTIME_LOW_RES`, which
  is the 10 ms tick for that build. The expected successful Xorg branch is
  therefore `CLOCK_MONOTONIC`, with `gettimeofday` on clock failure. This is
  a static deduction, not an observed branch or a rate bound. The input
  helper uses `CLOCK_BOOTTIME`; any new witness must verify their same-boot
  relation, timestamp age, and protection against steps or suspend.

To repeat the static inventory, extract the linked official update using the
existing KindleTool into a new private directory on `test-env`. Decompress
`rootfs.img.gz` there, but do not mount it or run a binary from it. Keep the
inspector outside the extraction directory:

```sh
python3 -IB "$tools/inspect_scribe_x11.py" "$extracted/rootfs.img"
```

The inventory alone does not establish extension registration or clock
semantics. The additional static review traced the ARM `Xorg` extension
initializers, the SYNC `SERVERTIME` query callback and `GetPointerEvents`
call sites, extracted the embedded boot-kernel configuration, and checked
`kernel/time/posix-timers.c`, `include/linux/ktime.h` and
`include/linux/jiffies.h` in the matching Amazon source. It did not
negotiate extensions with a running Kindle display.

The image has the XInput initializer, XI2 query/select and raw-event
conversion/delivery code, and a matching `libXi`. The [XI2 bench replay](#xi2-raw-button-witness)
below tests that alternative without reverting the same-build finding about
RECORD. Firmware delivery and the clock bound are still unqualified.

## XI2 raw-button witness

In the [isolated replay](evidence/release-witness-xi2-xvfb-20261128.json),
XI 2.1 raw button observation matched all **24/24** guarded ARM XTEST pairs
with an independent child window's core delivery. The original helper refused
neither the 24 control slots nor the 24 observed slots. There was no observer
X request, grab, pointer poll, or clock read during input. The original
artwork/footer checks and paired down/up requests were unchanged.

Subscribe only to raw buttons on the root, using `XIAllMasterDevices`. Binding
requires the expected master and its XTEST source as identified from the
fixture roster, and exactly one press and release of button 1. `XIAllDevices`
reports both master and source copies of each action; the duplicate-report
configuration is a negative case, not a way to count two clicks. An unrelated
button, an extra pair, missing data, a source/target/timestamp mismatch, or an
unaccepted original helper receipt cannot produce a bound event. The changed
footer still refuses before any raw or core input.

The fixture confirms the **same 32-bit timestamps** in the raw and delivered
core pair. The independent recipient supplies the actual target window, root
coordinates, and core button state. **XI2 raw buttons do not supply those
fields on their own.** This does not yet show how to prove a target on the
stock Library without selecting or interfering with its events. A production
witness must bind the live guarded card and owned slot independently; a mouse
press with a matching timestamp or a guessed pointer position is insufficient.

To reproduce, use the same private toolchain/artwork preparation as the RECORD
bench above; add `tools/test_stock_xi2_release_witness.py` to that workspace and
run it instead of `test_stock_release_witness.py` on a fresh isolated display.
The XI2 fixture never subscribes to RECORD. Do not start this Xvfb with
`-extension RECORD`: that switch also disabled XTEST on the tested build, so
those trial attempts stopped before input. This replay is Xvfb, not a boot of
Scribe firmware and not a new clock or optical precision result.

## XI2 target binding and delivery counterexample

The [target-binding replay](evidence/xi2-target-binding-xvfb-20261128.json)
tested a receipt-only variant of the retained ARM helper. It kept the
original framebuffer rematch, pointer checks, XTEST requests and delay.
Using the **existing** pointer queries, it recorded the actual rematched
center, root and immediate child before and after the guarded pair. The
receipt carries a slot label and the original enqueue/acknowledgement
bracket. The fixture observer subscribed only to raw buttons and did not
select the recipient's events, take a grab, or poll during the click.

In **12 alternating pairs**, neither helper refused. In all **12** receipt
slots, an independent child window confirmed the target and matching raw/core
pair. The test also moved the card away from the locator coordinates and
verified that the receipt followed the live artwork. A changed footer or
invalid slot label sent no input; truncated, duplicate, wrong-slot, and
out-of-envelope evidence was rejected. With a foreign window covering the
card, the expected-child check refused, even though the helper had aimed at
the correct root coordinates. Seven slots met the fixed Xvfb clock model
(**2.588–3.454 ms** release intervals); five failed the existing timestamp-age
check and were not replaced. This is not a Scribe clock measurement.

**Aiming is not delivery.** In a separate fault case, a foreign client's
existing pointer grab routed both buttons to its window away from the card.
The recorded root and immediate child stayed correct and XI2 still showed
one matching XTEST pair. The intended child received nothing. Therefore the
receipt, window identity and raw events—even with an in-envelope event time—
are insufficient to establish native card delivery. The grab was an isolated
fault injector, not part of the measurement method. Do not query by taking
another grab or select input on the live Kindle window to fill this gap.

The [dispatch attribution replay](#stock-dispatch-attribution) below checks
whether the existing stock Library waiter / worker proof can close this gap.
Neither the target receipt nor a later GUI frame is independent evidence of
delivery.

To repeat the experiment, use the same private XI2 preparation above. Add
`tools/test_stock_xi2_target_binding.py` and the retained paired input source
and `mark_points.h` from the byte-bound fixture. Generate the disposable C
variant outside the source archive, and compile it alongside the original
`tooling/fixture-input` using the existing ARM toolchain:

```sh
python3 -IB "$work/test_stock_xi2_target_binding.py" --generate-fixture \
  < "$retained/tile_input.c" > "$work/tooling/target-fixture-input.c"
/opt/kindle-toolchain/ubuntu-run "$work" zig cc -target arm-linux-gnueabihf.2.35 \
  -O2 -Wall -Wextra -Werror -std=c11 -DAIDOKU_TEST_FRAME \
  tooling/target-fixture-input.c tooling/host-ocr/lib/libX11.so.6 \
  tooling/host-ocr/lib/libXtst.so.6 -Wl,--allow-shlib-undefined \
  -o tooling/target-fixture-input
/opt/kindle-toolchain/ubuntu-run "$work" env AIDOKU_XVFB_FIXTURE=1 \
  xvfb-run -a -s '-screen 0 1860x2480x24 -nolisten tcp' \
  python3 -IB /work/test_stock_xi2_target_binding.py
```

This variant refuses compilation without the synthetic framebuffer macro.
Never add its helper or receipt format to a physical payload.

## Stock dispatch attribution

The [offline dispatch replay](evidence/stock-dispatch-attribution-xvfb-20261128.json)
exercised the existing generated `owned_app`, exit, sample, and birth-order
checks over real Linux process, descriptor, mount and log identities. The
ordinary document script was relocated into the private workspace. A modeled
Library recipient and a separate modeled request could each invoke that same
document. The downstream launcher tree and GUI output were fixture stand-ins;
this did not run the stock Kindle dispatcher or the full physical runner.

- If the witnessed pair reached the intended fixture recipient and it invoked
  the document, the waiter/worker/runner/GUI checks and bounded exit passed.
- If the witnessed pair was diverted and nothing invoked the document, process
  binding refused. No dispatch, the wrong waiter, copied log text on a
  different descriptor, and a second start marker also refused.
- If the witnessed pair was diverted **but a separate request invoked the same
  document**, the entire tested process/exit check passed. Only one start
  record belonged to this launch, the same mounted launcher was used, and the
  waiter's whole birth bucket was after the pair bracket. The intended
  recipient still got no buttons. Tighter clock ordering does not resolve
  the cause, and neither a valid log nor a later GUI frame identifies it.

The existing safeguards remain useful for identifying and safely closing the
launched generation, not attributing it to a particular input release. The
`stock-tap` intent is written by the test before dispatch. The document script
executes the `--library` waiter and the waiter marks managed startup; neither
receives a causal identifier for the observed button pair. Do not reinterpret
these fields as native input-delivery receipts or reclassify the prior digital
samples. **Park the optical A/B and keep B off the installed control** unless a
separate, noninterfering observation proves native delivery or binds that
exact button event to the native dispatch. No additional launch or timeout
change fixes this identification gap. Firmware event/clock semantics and
external light/camera calibration remain separate prerequisites.

To reproduce, use the same private XI2 target preparation above. Copy the
current `tools/` scripts and the product's document launcher at
`source/packaging/kindle/document-launcher.sh` into that workspace. Use
`prepare_stock_generation.py`'s `make_device` on the retained common measure
template to create `measure-template.sh` in the workspace; copy the retained
common `stage_evidence.py` alongside it. Do not load old attempt records.
Run the test via the same isolated PID/mount namespace and Xvfb command,
substituting `/work/test_stock_dispatch_attribution.py`. Its file overlay
and synthetic process group must never run on a physical device.

## Review inputs

On `test-env`, decode the unchanged camera clip from a private workspace with
its qualified tools. The selected video stream's decoded presentation order
must match the numbered, decoded frames reviewed by both reviewers. Keep
original video PTS, no frame-rate filter, and verify one decoded image for
each frame record. Example commands once the decoder is available:

```sh
ffprobe -v error -select_streams v:0 -show_streams -show_frames \
  -show_entries stream=time_base:frame=pts -of json "$clip" > "$work/pts.json"
ffmpeg -v error -i "$clip" -map 0:v:0 -fps_mode passthrough -start_number 0 \
  "$frames/frame-%06d.png"
python3 -IB "$tools/optical_first_screen.py" "$work/pts.json" "$work/edges.json"
```

This helper consumes metadata and annotations only. It rejects missing or
nonmonotonic PTS, gaps above 5 ms after clock-rate allowance, uncertain
ordering, and an unconfirmed Library dwell. It does not certify the physical
recording, the trigger witness, the installation, or handback. The bench
checks and the physical operator's exact receipt remain independent gates.

## Review and precision gate

Before a trial, freeze the relevant regions (loading artwork and Library
body and navigation) and the edge rules. Use the same lighting and scene in
both arms. Each reviewer, blind to the arm and the other's marks, labels the
following from the untouched frames. For an edge, give the last confidently
before and first confidently after frame; include all uncertain exposures in
the bracket. The analyzer takes the **union** of the two reviews, not their
intersection or midpoint. Keep the whole interval if loading disappears and
the usable Library appears inside the same bracket; do not assume the gap is
zero.

- `release_marker`: the unique reference-light edge for the guarded release.
  It is not the release itself. Correct it by the independently bounded delay.
- `loading_on` and `loading_off`: when the recognizable loading page first
  becomes visible and when it is no longer visible. Use one contiguous
  loading interval. A blank flash, a partial transition that cannot be
  classified, or a missed loading page is not evidence of its duration.
- `library`: the first visibly usable Aidoku Library, including the layout,
  readable entries or the correct empty state, and navigation. Cover
  placeholders are allowed; ignore unrelated dynamic status indicators. Reject
  a transient candidate that becomes unusable again. `library_through` is a
  later frame proving at least 100 ms of uninterrupted usability, **not** the
  endpoint added to the result.

Each `edges.json` record has this form (illustrative synthetic frame indices,
not a measured device visit):

```json
{
  "schema": 1,
  "clock_rate_error_ppm": 0,
  "frame_padding_us": 0,
  "marker_minus_release_us": [2000, 2500],
  "reviews": [
    {"release_marker": [10, 11], "loading_on": [60, 61], "loading_off": [120, 121], "library": [120, 121], "library_through": 150},
    {"release_marker": [10, 11], "loading_on": [60, 61], "loading_off": [120, 121], "library": [120, 121], "library_through": 150}
  ]
}
```

Use integer microseconds for bounds, not nominal per-frame durations. The
primary interval is `(loading_on - release) + (Library - loading_off)` with
outward bounds on both intervals. Report raw release-to-Library and visible
loading separately as context. Do not subtract an unobserved loading phase,
or any time spent between loading disappearing and the usable screen.

The calibration target is **30 ms**. Require a release bound no wider than
**8 ms** and a loading-excluded visit bound no wider than **14 ms**, after all
clock, exposure and labeling uncertainty. A passing pair then has width at
most **28 ms**: savings are `[A.low − B.high, A.high − B.low]`. This is a
measurement-resolution gate, not evidence that launch-to-launch variation
is small. Check these bounds again for **every** accepted visit; in particular,
a separate loading-off edge can make nominal 240 fps insufficient. Reject an
ambiguous clip, an unverifiable cue, and any timing or custody refusal.

## Short physical calibration and decision

1. Prepare the capture rig, qualified locator inputs and approved credentials
   before coordinating a fresh shared-lock visit. There is no ready batch if
   the rig, live observation path, or authorization is missing. A prior
   handback (including the old administrative closure) is not availability.
2. Do a **new no-input locator** from the active native Library. Independently
   verify return. Classify and seal its own current frame off-lease, then
   preflight one conditional **control-only** opening. Camera capture must be
   ready before that separate fresh lease; do not wait under lock for setup,
   analysis, or a person to tap. Keep all existing official-card, input,
   installation, restoration and independent absence checks. The staged
   launcher is temporary. Do not open a book, clear cache, or change settings.
3. Record one accepted A opening and enough dwell, then close, clean and
   release immediately. Stop on any refusal; do not send a second input.
   Review the footage after release. A valid optical interval below both
   width limits qualifies the method, not B. If the calibration cannot
   resolve 30 ms, **park B**. Do not fall back to Library SEND. If the method
   cannot yet be calibrated at all, keep B on hold and record what is missing.
4. Only after a passing calibration, use a **new cohort** with separately
   excluded A and B warmups and four balanced pairs AB, BA, AB, BA. Freeze
   one installation, artwork admission, cover-cache regime (do not reset
   user cache), operator, camera setup, and evidence checks in advance.
   Match procedures and tap helper in both arms; only the trace launcher's
   guarded first-generation cleanup differs. Give each slot a fresh locator
   and a separate fresh measurement lease. Include only exact source-bound,
   independently cleaned and released optical visits. Keep all failures;
   don't replace individual slots or combine cohorts.
5. A useful preliminary pass requires all four pairs, a positive median of the
   paired lower bounds, positive midpoint medians within each order, and at
   least three pairs whose lower bound is above zero. The primary evidence is
   the loading-excluded optical interval; digital stages can explain a result
   but cannot override it. A pass nominates B for an independent confirmation,
   not installation. Otherwise keep the installed control.
