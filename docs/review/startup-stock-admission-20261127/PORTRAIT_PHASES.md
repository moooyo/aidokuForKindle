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
shorten the poll or relax the completion guard.
