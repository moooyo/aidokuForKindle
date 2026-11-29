# Ordinary-card pre-loading probe

**One Scribe software sample, no optimization comparison.** This probe was
prepared to explain the **890–910 ms** from launcher worker birth to GUI birth
in the [earlier closed Scribe observation](LAUNCHER_COARSE.md). The new
[ordinary-card result](#physical-scribe-result-2026-11-30) preserves that
entry and does not select a behavioral candidate. It does not time visible
ink, prove that a particular button event caused native dispatch, or subtract
the duration of a software loading state from the user's first-screen metric.
Keep the parked optical experiment separate.

## What the probe measures

The [reversible overlay](tools/stock_preload_sources.py) uses the existing ten
outer launcher marks, a bound first calibration reader receipt, and five
publisher stamps: Rust entry, query session decision, sensor classification,
checked publication, and publisher finishing. It adds the existing GUI
loading SEND, same-marker input fence and first accepted Library SEND from
the owned application. The two emitters use a distinct wire so that they
cannot be qualified by the prior app-only packer. All diagnostic rows go to
the existing append log; the calibration stdout protocol is unchanged.

The [analyzer](tools/stock_preload_report.py) retains the waiter, worker and
GUI birth ticks as separate bounds. Within the same closed visit it separates
worker preparation, calibration subprocess startup, calibration and checked
publication, result acceptance and reap, display takeover, GUI creation, and
loading submission. Shell uptime and process births retain their 10 ms bins;
sampled boot-time marks have a microsecond unit, not microsecond accuracy. A
subprocess's startup bracket is not pure `execve` cost. Acceptance/reap also
includes the diagnostic write. Nested spans are not extra time to add. The
card's XTEST release bracket retains its original width; overlap is signed
rather than assuming the waiter was born after release. The native dispatch
attribution limitation is documented in [the negative control](OPTICAL.md#stock-dispatch-attribution).

## Entry, custody and release

- Use a new private workspace and new owner/token for each physical action.
  The locator starts only on the already-active native Library, with no
  input, navigation, wake request or mount. A previous frame cannot seal a
  new visit. The already-verified Scribe install remains the control; a drift
  refusal is not permission to repair or reinstall it.
- After a fresh locator has independently returned, classify its own frame
  **off lease**. Only this can seal the one-opening measurement. Recheck the
  live whole card while original files are in view, then bind the diagnostic
  app and launcher over their two normal paths. The actual tap tool still
  rechecks artwork/geometry before input. No document, query helper, KPM
  copy, shared registration, power policy or peer app is replaced.
- The [paired-file guard](tools/stock_preload_mounts.sh) journals the original
  and staged identities before mounting. Match both exact leaf paths,
  mount roots, devices, parent IDs, and recorded IDs in the owned process
  namespaces. Restore in reverse order after bound processes and input are
  closed. No ordinary recovery may adopt a mount with a missing ID, even
  when it points at the staged source. A disconnect in the narrow mount/ID
  gap can therefore block automated closeout. Do not retry the input, claim
  release, transfer the durable owner, infer an ID, or force unmount. Record
  the unresolved ownership; the OS lock releases when its process exits and
  the original durable record blocks another visit.
- The inherited bounded transport and cleanup still require same-boot native
  state, matching original bytes and identities, the normal catalog completion,
  verified connections closed, independent absence, and original-owner release.
  Only typed records leave the launcher log. A strict loading-pixel refusal
  remains a refusal. The explicit `--software-only` report preserves that
  independent refusal and does not report visible loading duration.

The first usable physical study remains **one** guarded opening on the
ordinary card with the new combined trace. It is not a same-file physical
reopen A/B. The two-start comparison below is firmware-only qualification.

## Offline build and checks on test-env

Use a new private `/root/aidoku-gui-startup-preload-*` workspace on XFS. The
source tree must be a clean export of the applicable production inputs,
including example targets. Use the unadapted `guest-driver.py`,
`verify-firmware.sh`, and `guest-mount.sh` prerequisites described in
[the GUI lab](GUI_PHASES.md#off-device-qualification). Put the tracked review
tools in `tooling/`. `BUNDLE` refers to the verified `f3e5070` development
ZIP, not a physical payload. Run only on `test-env` with six Cargo jobs.

```sh
python3 -IB "$work/tooling/stock_preload_sources.py" "$work/source" "$work/overlay"
install -m 755 "$work/overlay/packaging/kindle/launch.sh" "$work/diagnostic-launch.sh"
cp -R "$work/overlay/src/." "$work/source/src/"
cp -R "$work/overlay/vendor/." "$work/source/vendor/"
/opt/kindle-toolchain/ubuntu-run --build "$work" sh -ec '
  cd source
  cargo zigbuild --offline --locked --release --no-default-features \
    --features kindle --target armv7-unknown-linux-musleabihf -j6 --bin aidoku
'
install -m 755 "$work/target/armv7-unknown-linux-musleabihf/release/aidoku" "$work/bin/aidoku"
python3 -IB "$work/tooling/stock_preload_guests.py" prepare "$work" "$BUNDLE"
```

This diagnostic targets **physical Scribe only**. Run the generated
`verify-preload-firmware.sh` with `scribe` and a fresh suffix. An intact
same-file first/reopen cohort must confirm boot and frame identity, Settings
round trip, app exit, fixture removal and guest shutdown. Retain all slots,
including refusals. One new cohort may qualify separately; do not combine
starts across boots. Replay every executed Scribe cohort with
`stock_preload_guests.py qualify WORK BUNDLE scribe:SUFFIX ...`. PW6 is not
part of this diagnostic's admission. The production compatibility policy and
other test workflows are unchanged.

The [operator generator](tools/prepare_stock_preload.py) prepares only a
no-input locator and the unsealed measurement template in a new private
`aidoku-stock-preload-*` workspace. It does not create an attempt or connect to
a device. Generation also permits an incomplete firmware proof for offline
fixtures; neither qualification nor `run` accepts it. Run the existing
admission, disconnection/transport, lock, ARM/Xvfb and Scribe 5.19.5/5.20.1
ABI checks on the new templates. Run `test_stock_preload.py` on a disposable
synthetic packet and `test_stock_preload_mounts.py` in a private Linux mount
namespace with `AIDOKU_PRELOAD_HOST_MOUNT_NS` set to the parent namespace.
These tests do not use a historical device capture as live artwork. The
qualification command also replays the exact staged bytes against the guest
inputs. It checks the complete test log roster, regenerated templates, and
no-input host preflight; it does not seal a live measurement. The private
record stores the qualified executable's file identity, not a new binary
hash; dispatch rejects a replaced or changed file. No credential, raw token,
raw frame, raw log or private path belongs in public evidence.

```sh
export AIDOKU_STOCK_INPUTS="$HOME/.local/state/aidoku-stock-admission-20261127/inputs.json"
python3 -IB "$work/tooling/stock_preload_guests.py" qualify "$work" "$BUNDLE" \
  scribe:TAG >"$work/preload-firmware.json"
python3 -IB "$work/tooling/prepare_stock_preload.py" generate "$operator" \
  "$work/bin/aidoku" "$work/diagnostic-launch.sh" "$work/preload-firmware.json"
python3 -IB "$operator/run_stock_generation.py" preflight locator >"$operator/logs/preflight.log"
# Run the final suites with the generated templates and record their logs before qualification.
python3 -IB "$operator/prepare_stock_preload.py" qualify "$work" scribe:TAG
```

Pass every executed cohort to both commands, including closed refusals.
Preflight expands the known physical SSH configuration with `ssh -G` only;
it opens no physical connection, creates no attempt and acquires no lease.
For another visit with unchanged inputs, retain the exact tested ELF,
launcher, query helper and replayable guest qualification on `test-env` so
preparation need not rebuild the probe. This does not make the previous
operator workspace, locator, card capture, sealed payload or lease reusable.

## Original two-profile qualification before the first dispatch

The [historical sanitized qualification](evidence/stock-preload-offline-20261129.json)
records the exact ARMv7 release probe and **92 passing host checks**. One
first slot passed on each profile in the first two guest boots. Their reopen
slots refused portrait calibration before display takeover; no exact failure
predicate was established. Scribe logged checked publication and publisher
finishing; PW6 did not establish both. Both publisher stderr files were
empty. Separate new boots completed two visits per profile without changing
checks or replacing those refusals. All four boots restored and stopped. The
accepted guest visits exercised shell/AQ2 and fixed direction, not the
physical automatic-orientation case or ordinary-card delivery. The host
fixtures cover alternate typed branches without claiming native timing.

At offline handoff, only the **no-input locator** was preflighted. A new
user authorization was required before dispatch; no physical operation or
measurement seal was part of the qualification. The private pointer now
identifies a consumed workspace. It is not a ready entry and must not be used
for another locator, measurement, or restore. Reuse only the reviewed tools
and qualification method, not the capture, payload, lease, or journal.

## Physical Scribe result: 2026-11-30

The [sanitized record](evidence/stock-preload-physical-20261130.json) covers a
fresh no-input locator and one separately leased, guarded ordinary-card
opening. The locator verified return at **01:51:43.756759 Asia/Shanghai**;
its fresh image was classified and the measurement sealed off lease. The
measurement closed and released at **01:55:59.857391 Asia/Shanghai** after
verifying the original application, launcher, query helper, native state,
connections and absence. Exactly one timed visit qualified. No installation
was written; both dispositions are final, not permission to run again.

The visit used **shell/AQ2 with automatic portrait calibration** and a
newly staged diagnostic executable, not repeated opens of the installed
file. The final captured framebuffer showed the expected empty Library and
navigation. The display evidence is not optical; the independent loading
pixel endpoint refused `no_unique_loading_framebuffer_match` with no missed
scans. Strict qualification still rejects; the explicit software report
retains that refusal and records no visible loading onset or duration.

| Software span in this visit (ms, rounded outwards) | Bound |
| --- | ---: |
| Card release bracket → Library waiter birth | 308–370 |
| Waiter birth → launcher worker birth | 200–220 |
| Worker birth → start of portrait transaction | 190–210 |
| Portrait begin → publisher Rust entry | 143–154 |
| Publisher Rust entry → checked calibration publication | 186–187 |
| Checked publication → portrait ready | 69–80 |
| Portrait ready → start of display takeover | 0–10 |
| Display takeover | 100–120 |
| Display ready → GUI birth | 0–20 |
| GUI birth → loading SEND | 255–266 |
| **Worker birth → GUI birth** (direct envelope) | **720–740** |
| **Entire checked portrait transaction** (direct envelope) | **400–420** |
| **Release bracket → loading SEND** (direct envelope) | **1,513–1,566** |
| **Release bracket → Library SEND** (direct envelope) | **2,148–2,200** |

The direct whole-transaction bounds are not sums of independently widened
subintervals. The release bracket was **51.354 ms** and is not independent
proof of which native request caused the launch. The published visits are
not a paired comparison: the earlier app-only 3.05–3.10 s and this 2.15–2.20 s
are separate temporary diagnostics, not a measured production speedup. The
loading-to-Library SEND span was 634.424 ms at the nominal stamps, about
365.717 ms of it to the checked initial display/input fence; do not subtract
those software spans as visible time.

**Prioritize a structural change only if it can remove or overlap a large
serial block.** Portrait accounts for roughly half of this visit's
worker-to-GUI interval and its three measured parts were about 149, 187 and
75 ms. The two outer preparation stages before portrait are also about
200 ms each, but the waiter-to-worker bracket does not assign that elapsed
time to one operation. First reconcile the available lifecycle work with
those same-visit boundaries. Do not treat the whole observed wait as
removable, relax power/portrait/input guards, or resume Slint micro-tuning
from this sample. No candidate has been selected or installed.

## Scribe-only follow-up: blocked before physical admission

The revised diagnostic requires Scribe evidence only. It still binds the exact
ELF and launcher to a complete two-start Scribe cohort and rejects a record
containing only refused or cross-boot slots. The physical card, lease and
recovery guards are unchanged. PW6 was not tested as part of this follow-up;
its production support is outside this diagnostic's scope.

The [scoped record](evidence/stock-preload-scribe-qualification-20261130.json)
contains two closed 5.20.1 Scribe guest boots. Both first slots passed; both
reopen slots stopped before display takeover with portrait calibration
unavailable and empty publisher stderr. No exact refusal predicate was
established. All 81 host guard checks and 10 synthetic packet/parser checks
passed. Synthetic evidence is not admissible firmware evidence or a live
locator. No new physical lease, locator, card input, or timing resulted. The
first physical sample above remains valid and is not backfilled.
