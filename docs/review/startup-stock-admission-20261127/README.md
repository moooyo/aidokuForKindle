# Scribe ordinary-card admission and generation timing

This diagnostic archive accompanies the [current handoff](../../../HANDOFF.md).
The last verified Scribe daily development delivery is [`f3e5070`](evidence/f3e5070-delivery.json).
These are test tools, not part of the installed launcher, helper or GUI.
For an unmodified installed release, use the separate
[zero-overlay ordinary-card observation](INSTALLED_CARD.md). To separate
software draw, previous-update settle, pixel write and SEND on one bound
frame, see the [Scribe study and ordinary-card result](FIRST_LIBRARY_DRAW.md).
`stock-admission-v4` adds refusal details for **fresh** plans. V2 and v3
workspaces are frozen evidence, not dispatchable inputs. This archive grants
no schedule, authorization, knowledge of current availability, or lease.

## Timeout correction and handback: November 28

The v2 locator found one whole official card without input. The separate
measurement was refused at read-only admission with `timeout_selftest_failed`;
it staged no files, mounted no launcher, and opened no card. Both visits were
independently released. The [timeout replay](evidence/timeout-abi-20261128.json)
reproduces the refusal using Amazon's Scribe 5.19.5 build 479432: BusyBox
1.34.1 does not accept `-k`, unlike the two original 5.20.1 test images.

V3 uses one syntax for all checked firmware: `timeout -s KILL`. It bounds the
actual property query, status, OCR or input process, never an intervening
shell with children. The short self-test still has a two-second deadline;
property and status commands have three seconds, and the ARM helpers have
thirteen, the original outer kill bounds. Do not remove the read-only self-test
or use TERM alone. Do not trust stdout from a failed state query. Read-only
watchdogs cannot retain the device journal descriptor. Input keeps that
protection, and an exact busy refusal before finalization can wait two seconds
and retry the cleanup once. There is no retry for uncertain cleanup or input.
Only exact independent readback can complete a timed-out input repair;
otherwise the durable owner/token record blocks new visits. The OS operation
lock is released when the timed-out batch exits even if that record remains.

The host runner loads the approved cross-project `device_lock.py` on
`test-env`. The same process holds it from owner/token acquire or recovery through
device cleanup and verified release, not through evidence decoding. Preflight
loads the module without taking the lock. The old v2 workspace remains an
archive; a v3 measurement requires its own v3 locator and newly sealed guard.

## What the evidence says

- The [historical replay](evidence/historical-stage-replay.json) is from
  `83cac53`. One ordinary card with the earlier marks showed **150–170 ms**
  from before the observer fork to entering the wait and **0–10 ms** of
  remaining checked wait. Eight separate managed foreground visits gave a
  **10–60 ms** envelope for the preparation. These are not paired visits;
  the longer ordinary interval is a lead, not a removable cost. Two older
  ordinary visits put card release to worker birth at about **0.51–0.58 s**;
  neither retained the intervening Library waiter birth.
- The first-generation probe retained the ten original markers and added
  nine parent and three child marks. The scoped shell builtins record
  fork return, nonce/epoch/generation/phase records and cleanup, plus the
  child record write and rename. They do not spawn another process for
  marking. The probe was exercised through the managed Library entry on
  isolated [Scribe and PW6 firmware](evidence/firmware-qualified.json), not
  qualified by a successful newer physical-card sample.
- The first [locator](evidence/physical-locator-evidence.json) and a later
  [locator](evidence/native-restoration-physical-locator.json) each found one
  complete official card on a fresh native Library frame after handback.
  The [first measurement](evidence/physical-measurement-rejected.json) opened
  it once and failed native closeout. A bounded repair reply timed out, but
  exact readback and independent cleanup eventually verified return. The
  [next attempt](evidence/native-restoration-measure-admission-rejected.json)
  was refused at read-only admission before upload, overlay or a card
  opening. Its release was verified; the failure predicate remains unknown.
  Neither result becomes a sample after verified handback.
- The [historical v2 operator qualification](evidence/stock-admission-qualified.json)
  and [fixture results](evidence/stock-admission-fixtures.log) record 63
  off-device checks: six admission, 42 recovery/custody, four transport,
  four typed phase, two sealing, three ARM native-navigation and two firmware
  BusyBox timeout checks. The protocol is the same; the archived host code
  resolves lab inputs from private configuration instead of embedding paths.
  The [initialized Library feasibility result](evidence/initialized-library-readiness.json)
  is closed and does not justify replacing the loading frame.
- The archived revision passed [82 checks on `test-env`](evidence/archive-verification.json):
  64 integrated (including a regression for preserving a typed refusal without
  publishing a sample), 13 launcher generation and five directory-lock tests.
  The regenerated device scripts, launcher and decompressed locator archive
  match the earlier inputs byte for byte; the transport differs only in the
  gzip timestamp. See the [archived test results](evidence/archive-fixtures.log).

## Ordinary-card pilot

The accepted v3 diagnostic measured card release to Library SEND at
**3.313–3.366 s**, worker birth to GUI launch at **960–980 ms**, the portrait
transaction at **530–550 ms**, observer preparation at **190–210 ms**, and
remaining wait at **0–10 ms**. The two adjacent cleanup stages took **90–110 ms**
together. Publication was bounded **90–170 ms** before the parent entered its wait;
that is not a power-service subscription timestamp. Empty cleanup applies
only to a first generation in a launcher directory just created and checked
by the owner. A fallback generation may have real records to remove.

The offline candidate (B) skips that first-generation empty cleanup only.
Eight pairs per firmware measured conservative median observer-ready gains
of **35–75 ms** (Scribe) and **30–70 ms** (PW6). Both maintained Library body
pixels outside the dynamic top bar, settings navigation, and exit. The
separate whole-launch replay did not settle the question: the Scribe control
failed portrait calibration and the two PW6 pairs disagreed. All disposable
firmware guests were stopped and their temporary disks removed.

The physical screen planned two excluded warmups and four formal pairs in
AB, BA, AB, BA order. These are digital results, not visible first-screen
measurements. Positive differences favor B.

| Visit or pair | Observer start to ready | Card release to Library SEND | Disposition |
| --- | --- | --- | --- |
| A warmup | 200–220 ms | 3.157–3.210 s | Excluded, independently returned |
| B warmup | 90–110 ms | 1.980–2.031 s | Excluded, independently returned |
| 1 AB | 60–100 ms earlier (preparation: 50–90 ms) | −43.914 to +62.676 ms | Both accepted and returned |
| 2 BA | 30–70 ms earlier (preparation: 40–80 ms) | +79.811 to +185.283 ms | Both accepted and returned |
| 3 A | No sample | No sample | Locator returned; measurement refused before arming, bind mount, or input |
| 3 B, 4 BA | Not dispatched | Not dispatched | Do not fill the missing slots |

Pair 3 A originally returned `native_snapshot` and `closeout`; readback
remained `PENDING` even after the one permitted repair request was consumed.
The original owner did not issue another repair. A subsequently authorized
administrative closeout independently verified the same attempt, still
unarmed on the admitted boot, native state and no residual mount or study
paths. It cleaned only the owned staging and journal, and quarantined the old
host record intact. This is **administrative closure, not an original-owner
release**, and never a timing sample. The prepared original-owner observation
was not sent and is retired. Do not read, edit, or replay the old attempts as
part of this follow-up. WeRead stays an off-device comparison only; none of
these receipts attests that the shared device is currently available.

Twenty-seven isolated fault scenarios reproduced the refusal boundary. A
persisting failure of `native()` can explain both refusals; an isolated
snapshot write conflict need not block cleanup and a persistent boot mismatch
rejects rather than returning `PENDING`. Overlay verification, intent files,
or stage ownership can instead block cleanup after a different snapshot
failure. The historical reason remains unknown. V4 splits snapshot read,
write, and boot failures, and sends fixed `AB_DETAIL` tags for the native and
pre-arm close/readback/finalize checks. Tags are retained separately in host
reports; they cannot authorize retry, cleanup, mutation, or release.

## Resume off-device first

Start with the [external-video precision and calibration plan](OPTICAL.md).
There is no active ready entry or reusable live guard. On `test-env`, the
private `inputs.json` under `$HOME/.local/state/aidoku-stock-admission-20261127`
binds the retained lab prerequisites. Historical cohort pointers and receipts
are evidence only; keep them private and do not dispatch from them. For the
v4 offline result, `v4-optical-offline.json` identifies the new, unused
qualification workspace and its capture blocker. It is not a ready notice.
To recheck that packet on `test-env` without echoing private paths:

```sh
state="$HOME/.local/state/aidoku-stock-admission-20261127"
export AIDOKU_STOCK_INPUTS="$state/inputs.json"
work=$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["workspace"])' "$state/v4-optical-offline.json")
python3 -IB "$work/run_stock_generation.py" preflight locator
```

Preflight expands the pinned SSH configuration locally and checks the packet;
it neither connects nor acquires a lease. Verify the reference installation
still applies. If it or the official entry has changed, use a fresh workspace
and requalify instead of editing old receipts or relaxing comparisons.

Only after capture preflight and authorization, use the [ready queue](READY_QUEUE.md).
Run the no-input locator from an already active native Library: no wake,
pointer, page/tab action or launcher mount. Verify release before offline
`seal` of the fresh same-version locator, an unambiguous Library match, and
one whole official card via the ARM selector. Then preflight one conditional
measurement and use a separate fresh lease. Do not reserve the device while
sealing, setting up recording, or analyzing footage.

The physical runner takes the approved expiry and per-visit budget through
`--approval-expires` and `--max-visit-seconds`. The respective minimums are
327 and 671 seconds, including bounded recovery, not booked slots. It also
requires an explicit `--confirmed-one-physical-visit` and the private stdin
credential transport; do not put credentials in command arguments or source.
A busy lease opens no connection. On a refusal, stop: do not wake, navigate,
retry or open a card manually. If mutation may have occurred, only the original
owner may do the bounded recovery and independently verify absence/release.
A refused or truncated reply cannot be passed to the timing decoder.

## Maintainer verification on `test-env`

The source in [`tools/`](tools/) uses a private, root-owned mode-0600 JSON file
selected by `AIDOKU_STOCK_INPUTS`. `schema` is `1`; `paths` maps the keys below
to canonical approved local paths. `device_hostname` is the separately bound
expected IPv4 host for the pinned SSH configuration; it is used only by the
host preflight/physical transport. There is no default device address.

| Private resource | Required path keys |
| --- | --- |
| Existing Linux operator, stock templates and offline readers | `base_runner`, `stock_templates`, `stock_reference`, `staging_tools` |
| Reference files and original delivery proof | `generation_lab`, `development_release`, `physical_delivery` |
| Offline official-card selector and replay fixture | `classifier`, `historical_fixture` |
| Pinned physical credentials adapter and optional firmware lab | `askpass`, `emulator` |

Use a new private `aidoku-stock-generation-20261127.*` workspace on `test-env`
for qualification; copy only reviewed sources there. Never overwrite the
paused or an active workspace. `prepare_stock_generation.py prepare` generates
both scripts, proves the trace-only launcher matches the qualified derivative,
and stages only a locator. The test scripts use Linux subprocesses, disposable
locks and a simulated device filesystem; no physical SSH invocation or real
shared lease is needed. The sealing fixture uses an archived frame privately
and cannot produce a live measurement guard.

Run `test_stock_admission.py`, `test_stock_generation_recovery.py`,
`test_stock_generation_transport.py`, and `test_stock_generation_seal.py`.
Pass the retained `phase_records.py` to `test_generation_phase_records.py`.
`test_generation_probe.py` takes the repository root at `f3e5070` for its
13 targeted launcher checks; `test_stock_lock_fence.py` exercises a real
Linux flock with a removed or replaced journal directory. The ARM input
simulation uses the existing OCR/library kit on an isolated Xvfb display.
Run `test_stock_timeout_abi.py` through `ubuntu-run` with three firmware
sets under `tooling/firmware-timeout`: `scribe-5.19.5`, `scribe-5.20.1`, and
`pw6-5.20.1`. Each contains its original `busybox`, `ld-linux-armhf.so.3`
and required libraries, with the two ELF programs executable. This replays
firmware ash, timeout, true and sleep under QEMU user mode; it is not a full
firmware startup or physical visit. The final `qualify_stock_operator.py`
requires the seven integrated suites' real logs and regenerated templates.
The [v3 qualification](evidence/stock-admission-v3-qualification.json) is
historical evidence, not the preflight or approval for a different payload.
The [v4 preflight record](evidence/stock-admission-v4-optical-preflight.json)
summarizes 75 integrated checks, 18 additional launcher/lock regressions, and
10 synthetic optical checks. No independent light, camera, or device visit
was qualified. The archived reports contain aggregates and refusal/release
states, not raw frames, traces, device identities or lease credentials.

## Choose the next experiment from a valid sample

The [startup portrait phase probe](PORTRAIT_PHASES.md) separates the large
pre-display calibration interval from its reader admission and retirement.
It is an isolated, opt-in overlay, independent of the parked optical A/B.
It does not change the ordinary-card entry or qualify an ink endpoint. The
[permit follow-up](PORTRAIT_PHASES.md#shell-reader-readiness-and-permission-december-1)
separates process-group readiness, parent confirmation, permit visibility and
child acceptance in one isolated Scribe guest, not a physical speed trial.
The separate [GUI initialization probe](GUI_PHASES.md) starts at Rust entry,
splits backend installation and the first loading submission, and keeps the
authoritative sensor fallback. It uses a fresh app-only operator rather than
any of the old launcher A/B attempts.

The post-release analyzer first validates the ordinary visit, matching worker,
GUI and waiter, input bracket, scoped markers, native exit and restoration,
framebuffer envelope and the unique loading observation. Report the preparation
(`observer_start` to `observer_wait_begin`), remaining wait and total directly
from matched time buckets. A same-bucket interval is **0–10 ms**, not zero.
Do not add the concurrent child stages to the parent total. A child's atomic
record publication is bounded by the pre-rename marker, rename return and
parent acceptance; their log order is not a cross-process clock. Publication
is not proof of the service's subscription.

Only consider a local write or cleanup optimization if it reproducibly explains
a long preparation and the same visit shows useful slack before the parent's
wait (a positive lower bound for wait-entry time minus record publication).
If the bounds overlap, the order is unresolved. If the record is late,
shortening preparation can simply turn it into additional wait. If the long
preparation does not recur, instrument the ordinary-card release-to-worker
interval rather than bypassing native dispatch. Keep the existing safety and
input fences. The sensor descriptor release had no verified equivalent
application-side shortcut; do not move orientation reads across its close.

These are digital intervals only. Neither loading, framebuffer match, driver
SEND nor WAIT proves the actual visible Library endpoint. Keep the loading
display duration out of the user's first-screen metric; do not compare
unpaired runs or infer a production speedup from one diagnostic visit.
