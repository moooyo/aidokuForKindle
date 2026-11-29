# Coarse launcher timing on the same staged executable

A read-only replay on `test-env` of the [closed Scribe GUI visit](GUI_PHASES.md#v2-physical-result-window-construction-is-the-next-interval-to-split)
bounded ordinary card release to loading SEND at **1,866.324–1,917.546 ms**.
The worker was born **475.913–537.135 ms** after release; GUI birth followed
**890–910 ms** later, the largest pre-loading split. GUI birth to loading SEND
was **480.411–490.412 ms**. These are independently bounded spans of one
record, not additive lower and upper limits. It lacks the waiter's birth tick
and internal launcher marks. The separate [ordinary-card pilot](README.md#ordinary-card-pilot)
put the checked portrait transaction at **530–550 ms**. Do not use the pilot's
subintervals to partition the newer sample. The goal is to distinguish large
costs on the critical path, not tune individual syscalls or remove checks.

## Design

Two fresh managed visits on each isolated Kindle 5.20.1 guest: **first**, then
**reopen**. The second launch is not a resident resume. Both reuse the same
staged executable file and start with byte-identical synthetic six-book database
inputs. Each launch removes its own mutable data before the next. There is no
cache drop, prefault, installed-file rewrite, or claim that the first slot was
cold. Staging and byte verification may already have populated the file cache;
a difference includes natural process, system and order effects. This is a
repeatability check, not a control/candidate A/B.

The [guest generator](tools/prepare_launcher_coarse_guest.py) reuses the
[existing reversible portrait overlay](tools/portrait_phase_sources.py), the
published AQ2 helper and the known firmware cleanup runner. In both slots the
same trace is enabled. The guest-only app wrapper routes the portrait helper
before reading GUI fixture parameters. Native observations, record checks,
watchdog, fallback, display takeover, input fence, and shutdown policies are
unchanged. The harness directly invokes the **managed Library waiter**, not
an ordinary card or native Scriptlet dispatch. Keep the published ordinary
card and launcher untouched.

| Adjacent software boundary | What it includes |
| --- | --- |
| Waiter birth → worker birth | The managed shell launch boundary, not the native card request or an `exec` stamp. |
| Worker birth → portrait begin | Admission, observer and generation setup, including any remaining observer check. |
| Portrait begin → publisher Rust entry | Private reader launch and permission handoff, process/runtime entry, and the guest helper wrapper. Not a pure `execve` duration. |
| Publisher Rust entry → checked calibration publication | Parser, native queries and sensor observations, session finish, guarded publication and readback. |
| Checked publication → portrait ready | Publisher exit, supervisor result and parent acceptance, owned reader reap and typed stdout validation. |
| Portrait ready → display begin → display ready | The handoff gap and checked native display takeover, measured separately. |
| Display ready → GUI birth → loading SEND | GUI dispatch and GUI initialization/draw, measured separately. |

The [analyzer](tools/launcher_coarse_report.py) uses the already bound
launcher, reader and Rust probe, and adds a live waiter/worker/runner/GUI
chain check **after** the accepted Library frame. It checks executable and
log inode, same boot and live process identities; the post-exit log must be
the one held by the live processes. The trace must prove the same initial
full frame and input fence and match the first populated Library submission's
sequence and driver marker. Settings round trip, normal exit, native state
restoration and absence of fixture files are required. No capture is timed
as a physical event.

Birth ticks and shell uptime are 10 ms buckets; Rust frame and publisher
marks use boot time in microseconds. The loading timestamp is at the accepted
full-frame callback, not an optical edge. Reader retirement includes the
probe's final log write; the same-file comparison does not isolate probe
overhead. Endpoint bounds are computed on the same visit; use the direct
parent span rather than summing its child bounds.
A same-bucket interval is not zero. The [closed-pair qualifier](tools/qualify_launcher_coarse.py)
replays checked slots, keeps refusals as refusals, and exports **first minus
reopen** bounds, `[first.low − reopen.high, first.high − reopen.low]`, only
when both fixed slots passed with the same calibration path. A large time
span or a change between visits is not necessarily removable work.

## Validation on test-env

The new bounds, frame identity, replay and refusal tests passed **9/9**. The
original portrait and launcher fixtures passed **12/12**, and the existing
native supervisor contract passed **16/16**. The six-job static ARMv7 release
build and generated shell/Python syntax checks passed. The input launcher
and query helper match the published bundle byte for byte; the scratch
launcher is the exact reversible portrait overlay. Nothing was packaged or
deployed.

[Three visits qualified](evidence/launcher-coarse-firmware-20261129.json):
both Scribe slots and the first PW6 slot. All used shell/AQ2 with a combined capability reply and no recognized
portrait sensor. They reached the populated Library, checked the initial full
frame and matching input fence, and passed Library → Settings → Library.

| Guest elapsed interval (ms, rounded outwards) | Scribe first | Scribe reopen | PW6 first |
| --- | ---: | ---: | ---: |
| Worker birth → GUI birth | 2,360–2,380 | 5,480–5,500 | 2,300–2,320 |
| Entire portrait transaction | 1,590–1,610 | 2,020–2,040 | 1,470–1,490 |
| Calibration subprocess startup | 317–328 | 430–441 | 267–278 |
| Calibration and checked publication | 865–866 | 924–925 | 702–703 |
| Result acceptance and reap | 406–417 | 665–676 | 500–511 |
| Display takeover | 440–460 | 2,790–2,810 | 440–460 |
| GUI birth → loading SEND | 1,017–1,028 | 3,223–3,234 | 1,479–1,490 |

Scribe's second launch took **5.42–5.45 s longer** from waiter birth to loading
SEND. The largest same-pair changes were display takeover (about **2.35 s**
longer) and GUI birth to loading SEND (about **2.21 s** longer). This is an
observed repeat-open difference under emulation, not an estimate of graphics
CPU, page-cache effects, or time that a change can save on Scribe hardware.

PW6 used the runner's existing overfull simulator-notification recovery before
the desktop readied; it retained the original queue and restarted the guest's
`system_setup`. The second PW6 start refused portrait calibration before display
takeover; publisher stderr was empty and the exact predicate is unknown. The
runner exited 1 for that incomplete pair. It verified restoration, fixture
removal and shutdown on both profiles; the rejected slot was not replaced or
used in a difference. The Scribe pair and the single valid PW6 visit verify
that the coarse stages can be collected, not their physical ranking.

## Reproduction on test-env

Use the unadapted `guest-driver.py`, `verify-firmware.sh`, and `guest-mount.sh`
inputs from the retained GUI firmware lab on `test-env` (not any old physical
operator, output or capture). They are the inputs used by the [GUI guest
adapter](GUI_PHASES.md#off-device-qualification). Copy them to a new mode-0700
`/root/aidoku-launcher-coarse-*` workspace on XFS.
Use a clean source export, including all declared Cargo targets, under
`source/`, the reviewed tool files under `tooling/`, and empty `bin/` and
`logs/`. `BUNDLE` is the published development ZIP for the control (`f3e5070`),
not a physical input payload. The generator verifies the original launcher
bytes and extracts only the named query helper. Do not package the overlay.

```sh
python3 -IB "$work/tooling/test_launcher_coarse.py"
python3 -IB "$work/tooling/prepare_launcher_coarse_guest.py" "$work" "$BUNDLE"
sh -n "$work/verify-launcher-coarse.sh"
sh -n "$work/diagnostic-launch.sh"
sh -n "$work/coarse-qa-wrapper.sh"
cp -R "$work/overlay/src/." "$work/source/src/"
/opt/kindle-toolchain/ubuntu-run --build "$work" sh -ec '
  cd source
  cargo zigbuild --offline --locked --release --no-default-features \
    --features kindle --target armv7-unknown-linux-musleabihf -j6 --bin aidoku
'
install -m 755 "$work/target/armv7-unknown-linux-musleabihf/release/aidoku" "$work/bin/aidoku"
suffix=coarse-first-pair
for profile in scribe pw6; do
  if sh "$work/verify-launcher-coarse.sh" "$profile" "$suffix" \
    >"$work/logs/firmware-$profile-$suffix.log" 2>&1; then
    printf '%s: both visits passed\n' "$profile"
  else
    printf '%s: inspect the visit and restoration results\n' "$profile" >&2
  fi
  grep -Fxq "$profile guest native state restored and stopped" \
    "$work/logs/firmware-$profile-$suffix.log" || exit 1
done
python3 -IB "$work/tooling/qualify_launcher_coarse.py" "$work" "$BUNDLE" "$suffix"
```

Run only one guest at a time. Do not replace a failed slot with another
attempt, or use an old physical attempt or frame to qualify this pair. Keep
raw process identities, fixture captures and logs out of Git. This work needs
no Kindle credentials, shared physical lease or device reservation.

## Next discriminating observation

Use the guest pair to qualify the boundary joins, not to choose a launcher
rewrite. To rank the large physical spans, a separate fresh, ordinary-card
Scribe study must retain the matching waiter, worker and GUI identities and
combine the coarse launcher and loading marks in the **same** visit. If
reopening the same diagnostic file, stage it once for that owned batch and
verify exit and native restoration between launches. The guest wrapper and
firmware runner are never physical inputs. Do not remove the observer,
portrait/evdev fallback, display or touch barriers. A software comparison
alone does not show improvement to the visible, loading-excluded first screen.
