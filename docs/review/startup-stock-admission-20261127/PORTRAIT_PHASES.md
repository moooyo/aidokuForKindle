# Startup portrait phase probe

This is an isolated software diagnostic, not a startup optimization or a
physical first-screen measurement. The accepted ordinary-card Scribe visit
put `portrait_begin` to `portrait_ready` at 530–550 ms, out of 960–980 ms from
worker birth to GUI launch. That interval includes the supervisor and launcher
on both sides of the actual calibration. The probe separates them without
changing the native display, orientation or power checks.

## What the probe records

[The generator](tools/portrait_phase_sources.py) emits a reversible overlay of
reviewed launcher, Rust and optional C supervisor sources. It requires each
anchor exactly once and checks that reversing the changes yields the original
bytes. It does not patch the working checkout or build an installer. Keep the
unmodified launcher alongside the trace copy, and do not package the overlay.

The diagnostic launcher accepts `AIDOKU_LAUNCHER_DIAGNOSTICS=portrait-phases-v1`
only for a worker with a regular log. For a managed `--library` launch the
waiter opens that log in append mode as usual. The launcher retains the ten
existing outer marks and instruments only the first startup portrait reader.
It passes the log on FD 5 just for this transaction; FD 3 and FD 4 stay closed
as before. Rust captures a fixed-size set of BOOTTIME marks in memory and
appends it once, without retry or sync. Native query children do not inherit
that diagnostic descriptor from Rust. Shell marks use builtins; the C variant
writes to the same append log. The probe never uses the reader's bounded
`PUBLISHED` stdout or redirects its existing stderr. Without the opt-in there
are no portrait diagnostic rows. Incomplete diagnostics do not admit a reader
or make a failing run count as a sample.

| Part of the transaction | Boundaries |
| --- | --- |
| Supervisor start and permission | Mode selection, fork return, permission write/rename and supervisor acceptance, then Rust main (not OS exec). |
| Calibration reads | Ownership admission, query session open and actual AQ2/AQ1/legacy path, optional sleep query, power/mode/framebuffer snapshots, sensor observation, conditional WM direction, rechecks, and session exit. |
| Calibration commit and helper exit | Record preparation, the guarded exclusive rename, readback and lease rechecks, Rust finishing, and the supervisor's wait return. |
| Outer result | Done-record rename, the parent's matching successful receipt, bounded reader retirement/cleanup, exact stdout decode, and the existing plain-reply capability follow-up if needed. |

The sensor boundary is after `observe_native_portrait_sensor()` returns and
its owned descriptors have been retired. Its measured interval is the entire
observation, not a measurement of `close()` itself. Where no sensor is found,
the report does not imply a WM orientation query. No guard, polling budget,
watchdog, cancellation or display takeover is replaced by a timing mark.

[The analyzer](tools/portrait_phase_report.py) takes the log of a fresh,
same-boot, already independently bound, closed worker and its expected PID.
It requires the original worker open/exit and outer marks, one consistent
first reader sequence and three distinct worker/reader/publisher identities.
It rejects malformed, mixed, missing, failed, and causally impossible streams.
It does not authenticate a log or replace the separate physical visit gates.
For offline replay, run `python3 -IB portrait_phase_report.py "$log" --worker "$worker"`
with the worker PID captured independently while the visit was active.

Shell stamps are 10 ms `/proc/uptime` buckets, and the C and Rust stamps are
`CLOCK_BOOTTIME` truncated to microseconds. A stamp's unit is not its accuracy.
The report constrains atomic publication and process exit between causal
observations. For example, the worker can accept the done record before the
supervisor logs its rename return, or kill the supervisor before that optional
row is written. When the row is absent, acceptance still bounds visibility.
Similarly, permission acceptance does not have to wait for the worker to log
its rename return. Do not equate any of these with a log line's arrival time.
A same-bucket interval is not zero; do not sum overlapping subintervals or
interpret bounded time as CPU time. The instrumented exit interval includes
trace emission and is not an uninstrumented overhead estimate.

## Validation on `test-env`

The 12 phase/analyzer and launcher-fixture checks and 16 original native
supervisor contract checks passed with the instrumented sources. The ARM
application and C supervisor both built successfully. The first Scribe guest
attempt stopped before starting Aidoku because reading the activity command
`touchScreenSaverTimeout` returned `lipcErrAccessNotAllowed`. The guest shut
down with no visit to count. The adapter now omits that activity command and
saves, checks and restores only the readable idle-inhibition setting.

The corrected batch passed once on each Kindle 5.20.1 guest. Both visits had
an AQ2 query session and the combined capability reply. The actual Rust
publisher reported no recognized sensor in either guest, so the real WM
orientation branch was not exercised; only the modeled fixture covers those
markers. Both visits verified the initial input fence, the six-book Library
and Settings round trip, normal worker and waiter exit, original launcher
restoration and guest fixture removal, desktop and idle-policy restoration,
and shutdown with no PID/QMP control paths left.

| Software interval | Scribe, shell | PW6, C supervisor |
| --- | ---: | ---: |
| Entire portrait transaction | 1,710–1,730 ms | 1,260–1,280 ms |
| Start to first native power/mode check | 976.611–986.612 ms | 704.626–714.627 ms |
| No-sensor observation | 289.215–289.217 ms | 186.439–186.441 ms |
| Calibration record rename call | 1.266–1.268 ms | 1.842–1.844 ms |
| Calibration record visible to parent accepting done | 214.268–225.536 ms | 151.165–163.009 ms |

See the [verified intervals](evidence/portrait-phase-firmware-20261128.json)
for the complete phase breakdown. These are two unpaired visits on different
emulated machines. In both, the larger pre-read segment and the no-sensor
observation were more substantial than the record rename itself. Start with
those leads in a representative sample, not a supervisor switch or guard
change based on this table. The sensor-present path and ordinary-card
physical calibration have not been qualified.

## Pre-read refinement

The [pre-read overlay](tools/portrait_preread_sources.py) refines three broad
parts of a successful combined AQ2 visit:

- **Supervisor to Rust main.** The supervisor's launch request, the QA shell
  wrapper's entry and pre-`exec` stamp, and the first Rust mark distinguish
  wrapper work from the remaining process and runtime start. The wrapper is
  **not installed on Kindle**. Its body reads fixture files and runs commands
  that a direct production ELF launch does not. The `exec`-request interval
  still includes scheduling, execution and Rust runtime entry; it is not an
  isolated measurement of the `execve` syscall or ELF I/O.
- **Rust main to query setup.** The probe separates argument parsing, signal
  setup, opening the private directory, validating the existing ownership
  chain and records, and resolving the native query helper. It does not
  elide an owned process or record check, even in a fixture.
- **AQ2 handshake.** The parent measures spawn, pipe setup and validated
  hello. The child separately measures entry, LIPC library load and symbol
  resolution, `LipcOpenNoName`, and the hello write. Spawn return and child
  entry can overlap; hello validation can precede the child's logged write
  return. The [pre-read analyzer](tools/portrait_preread_report.py) adds these
  causal constraints to the same worker's original phase model. Do not add
  overlapping parent and child intervals.

The C helper buffers seven timestamps and appends them to the publisher's
pinned log only at clean session exit. No diagnostic bytes enter AQ2 stdout,
and no log work occurs between its first mark and hello. The Rust publisher
still does not pass its log descriptor to the query child. A missing or
inconsistent stream, AQ1, or legacy fallback does not qualify as a pre-read
sample. It does not alter the actual launcher fallback or deadline.

To reproduce, substitute `portrait_preread_sources.py` for the base generator
in the commands below, copy the overlay's `packaging/tests/emulator-wrapper.sh`
into the scratch source's matching fixture path, and use the same Rust build.
Also copy the overlay's `scripts/build-native-query.sh` to the scratch source
and run `sh scripts/build-native-query.sh ../bin/aidoku-native-query` inside the
build wrapper instead of copying the packaged helper. Use the guest adapter
with `--preread`. Run `test_portrait_preread.py` against the unmodified export before
overwriting any scratch sources. Neither these executables nor the QA wrapper
belongs in an installation bundle. The pre-read adapter keeps the default
shell supervisor on both profiles; the original, smaller overlay still has
its separate optional C-supervisor QA route.

### Pre-read findings

[The follow-up record](evidence/portrait-preread-firmware-20261128.json) includes
45 passing host checks, the successful ARM build, and one closed default-shell
visit on each isolated 5.20.1 guest. Both had AQ2 and the combined sleep reply,
and neither recognized a portrait sensor. Values below are wall-clock bounds
rounded outwards, not paired results or real-device budgets.

| Software interval | Scribe | PW6 |
| --- | ---: | ---: |
| QA wrapper body (absent in production) | 80–100 ms | 40–60 ms |
| Wrapper's ELF exec request to Rust main | 157–168 ms | 219–230 ms |
| Full Rust argument parser | 118.3–118.4 ms | 127.2–127.3 ms |
| Initial lifecycle lease validation | 106.1–106.2 ms | 66.6–66.7 ms |
| Native query session open, end to end | 128.3–128.4 ms | 167.6–167.7 ms |
| AQ2 child loads LIPC and resolves symbols | 29.1–29.2 ms | 31.5–31.6 ms |
| AQ2 child opens its LIPC handle | 23.7–23.8 ms | 25.7–25.8 ms |
| Complete AQ2 hello visible to Rust validation | 0.8–1.1 ms | 0–0.4 ms |

Two attempts with the **full** probe on PW6's optional C supervisor refused
calibration before display takeover. The last helper mark was the QA
wrapper's pre-exec boundary; the Rust batch did not flush and its stderr was
empty. The elapsed reader lifetime is consistent with the supervisor budget,
but the log cannot prove the terminating condition or its last internal stage.
Both launcher fixtures were restored and the guests stopped; neither refusal
is timed as a success. The initial PW6 boot also hit the emulator's known
overfull notification queue refusal. The existing emulator-only recovery
retained the original queue under a separate name and restarted `system_setup`.
One narrower C-supervisor control passed using the same Rust ELF with the
original QA wrapper, packaged AQ2 helper and base supervisor tracing. Several
inputs differ from the failed runs, so that control does not identify a cause
or qualify the full probe with the optional supervisor. No budget or guard
was relaxed.

The full parser is the next contained optimization hypothesis: an offline
candidate would recognize only the installed launcher's canonical startup
portrait arguments, keep the same executable and signal, lease and publication
checks, and leave all other CLI inputs on the existing parser. Measure it with
matched trials and a wrapper-only control before inferring any savings. Do
not weaken lease validation, change AQ2's timeout or switch supervisors
based on these runs. The separate [offline parser A/B](PORTRAIT_ARGV_AB.md)
implements and tests the hypothesis only in a scratch build.

## Shell reader readiness and permission: December 1

The [narrow permit probe](tools/portrait_permit_probe.py) separates starting the
reader from giving it permission to make native calls. It uses the unchanged
`f3e5070` release app and query helper with a scratch launcher in one isolated
Scribe 5.20.1 guest. The fixture takes the default shell route; it does not
exercise a physical ordinary card or the optional C supervisor.

The parent records the spawn request and background PID return, then confirms
that PID, parent, birth tick, PGID and SID before writing and atomically renaming
the permission record. The child records entry to the shell after `setsid` and
acceptance of the matching `pid:sequence:nonce` record. Neither witness directly
times `setsid`: either may be earlier. The actual group formation is bounded by
the request and the first of those two witnesses. Permit visibility is bounded
by the rename request, its return and the child's acceptance; the child can
accept before the parent records the return. The log flush order is not a clock.

The probe uses 10 ms `/proc/uptime` buckets and preserves causal order between
tracks. The parent emits its buffered rows after successful reader cleanup;
the child emits its two rows after accepting the permission and then closes the
probe descriptor before invoking the publisher. Timing overhead was not
measured separately. It adds no new route to permission, and leaves original
observer checks, polling, watchdog, output limit and display ordering intact.

| Software interval in the same visit | Elapsed bound |
| --- | ---: |
| Reader spawn request to actual group formation | 0–70 ms |
| Reader spawn request to parent confirmation | 50–70 ms |
| Parent confirmation to permission visibility | 0–30 ms |
| Permission visibility to child acceptance | 40–70 ms |
| Reader spawn request to child acceptance | 120–140 ms |
| Child acceptance to launcher portrait ready | 1,260–1,280 ms |
| Entire launcher portrait transaction | 1,420–1,440 ms |

Child acceptance followed the parent's recorded publish return by 40–60 ms
in this run. The bounds share endpoints and cannot be added independently.
The background PID returned in 0–10 ms, but this was not proof of group
readiness. The rename call itself was bounded at 0–20 ms. The longer
post-acceptance span includes launching and running the publisher plus the
existing validation and cleanup; it is not time attributed to any one native
query. The guest gap after permit visibility is not an estimate of the sleep,
scheduling, or I/O cost individually.

The result gives no reason to prioritize tuning publication or starting the
reader early just to hide process creation: **even the whole interval from
request to parent confirmation was only 50–70 ms in this guest**. Moving only
the blocked child earlier does not remove the parent's ownership checks or
allow reads before observer ownership. No early-spawn candidate or A/B was run.
Do not apply these bounds to the earlier physical admission-to-Rust interval or
infer a change in user-visible first-screen time. Keep the ordinary card,
reader watchdog and renderer/input fences unchanged.

The [sanitized record](evidence/portrait-permit-scribe-20261201.json) preserves
this one closed visit. On `test-env`, all 13 host checks passed, including
cross-process bounds, absence of diagnostics without opt-in, refusal before
observer ownership, and hung publisher cleanup with no display takeover.
The runner refused PW6 before boot. The Scribe visit verified the same boot,
worker, release ELF and log, initial full frame and input-ready marker, correct
empty Library, and QMP Library → Settings → Library. The worker exited normally;
the raw log replay matched the in-guest run report, the native desktop and idle
policy were restored, the guest fixture was removed, and the guest stopped.
No physical connection or lease was used.

### Reproduce the permit split

On `test-env`, use a fresh mode-0700 `/root/aidoku-portrait-permit-*` workspace
with the unmodified `f3e5070` export in `source/` and an empty `bin/` and `logs/`.
Copy the unadapted `guest-driver.py` and `verify-firmware.sh` templates from the
procedure below into `support/`; put the current review tools in `tooling/`.
Set `$release` to the verified development ZIP beside its
`development-verification.json`. No Cargo build is needed for this probe.

```sh
python3 -IB "$work/tooling/portrait_permit_probe.py" "$work" "$release"
/opt/kindle-toolchain/ubuntu-run "$work" python3 -IB \
  /work/tooling/test_portrait_permit.py /work/source
sh "$work/verify-permit-firmware.sh" scribe "$tag"
```

Set `$tag` to a new tag using lowercase letters, digits and hyphens. Require
normal exit, restoration and guest shutdown as well as a passing case.
Independently inspect both Library screenshots and replay the log with
`summarize` using the worker and companion identities bound in the private guest
report. Retain only aggregate evidence; never package this launcher or reuse it
on a physical Kindle.

## Reproduce off-device

Use `ssh test-env` for all builds and checks. Start with an unmodified source
export in the `source/` subdirectory of a new mode-0700
`/root/aidoku-portrait-phases-*` workspace (`$work`). In the examples below,
`$tools` points to this directory's `tools/` in that export.

```sh
python3 -IB "$tools/test_portrait_phases.py" "$work/source"
python3 -IB "$tools/portrait_phase_sources.py" "$work/source" "$work/overlay"
sh -n "$work/overlay/packaging/kindle/launch.sh"
mkdir -p "$work/bin" "$work/logs"
install -m 755 "$work/overlay/packaging/kindle/launch.sh" "$work/diagnostic-launch.sh"
cp -R "$work/overlay/src/." "$work/source/src/"
cp "$work/overlay/scripts/build-startup-portrait.sh" "$work/source/scripts/"
/opt/kindle-toolchain/ubuntu-run --build "$work" sh -ec '
  cd source
  cargo zigbuild --offline --locked --release --no-default-features \
    --features kindle --target armv7-unknown-linux-musleabihf -j6 --bin aidoku
  sh scripts/build-startup-portrait.sh ../bin/aidoku-startup-portrait
'
install -m 755 "$work/target/armv7-unknown-linux-musleabihf/release/aidoku" "$work/bin/aidoku"
```

The tracked tests exercise the analyzer and the two launcher branches with a
modeled publisher, including valid combined/plain replies, invalid reply,
silence without opt-in, and group cleanup on timeout. They also run the
existing native supervisor contract tests against the instrumented C helper.
They require no guest or physical credentials.

For full-system QA, use the reviewed `verify-launcher-only-qa.py` driver from
the earlier launcher-breakdown lab (before its generation analyzer was
added). Copy it as `guest-driver.py`. Copy `verify-firmware.sh` and
`guest-mount.sh` from the [prior generation lab](README.md#maintainer-verification-on-test-env),
including the emulator-only lock. This adapter does not take the generic
[firmware verifier](../../../scripts/verify-firmware-emulator.py) as a template.
Put the original packaged `aidoku-native-query` in `bin/`, unchanged. Keep
all reference files read-only. [The guest adapter](tools/prepare_portrait_guest.py)
checks the template anchors, adds the analyzer to the normal managed Library
visit, and enables the optional C supervisor by fixture configuration on PW6
only. The normal launcher still chooses the mode. These two visits cover the
two routes, not a comparison of the supervisors.

```sh
python3 -IB "$tools/prepare_portrait_guest.py" "$work"
sh -n "$work/verify-portrait-firmware.sh"
suffix=phases-initial
sh "$work/verify-portrait-firmware.sh" scribe "$suffix"
sh "$work/verify-portrait-firmware.sh" pw6 "$suffix"
```

Use a new simple suffix in each batch. Require the fixture report to match the
intended 5.20.1 guest and geometry, a full initial frame and matching input
fence, the six-book Library and Settings round trip, same worker and same
boot, normal exit, verified bind removal and fixture cleanup, and a successful
native-state restore and guest stop. Keep only the needed aggregate evidence.
The firmware verifier opens the isolated `--library` waiter directly; it does
not emulate a stock Library card press. Do not use any of these intervals to
promote B, claim visible ink timing, or change the ordinary-card entry. A slow
no-sensor observation in QEMU is not a measurement of a Scribe with a working
accelerometer. Likewise, a wide done-acceptance interval is not a reason to
shorten the poll or relax the completion guard. The separate [sensor split](PORTRAIT_SENSOR.md#results-and-next-gate)
compares the no-sensor fallback against its original modules in standalone
read-only guest processes, not the full launch.
