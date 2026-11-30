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

For a later physical subdivision, a new normal-card plan needs an explicitly
scoped app-only operator which can validate and recover this exact feature
build. The earlier unmounted operator cannot get the missing stamps from the
installed app. The older `gui-phase` operator expects a different wire and is
not a dispatchable substitute. Do not select or reuse an earlier payload, the
guest wrapper, a lab frame, or an old lease. Keep the original display/input
checks and installation; a new locator and one conditional guarded visit
would be separately qualified before physical use.
