# Startup portrait fixed-argument A/B

This experiment follows the [pre-read split](PORTRAIT_PHASES.md#pre-read-findings).
It tests one software optimization: skip the full Clap parser when the
startup portrait request exactly matches the installed launcher's argument
sequence. This is not the first-generation cleanup candidate and not a
physical first-screen experiment.

## Candidate and scope

[A and B use one ARM ELF](tools/portrait_argv_sources.py), the same default
shell supervisor, and the same packaged AQ2 helper. A runs the existing full
parser. B recognizes only `--kindle --device PROFILE --capture-native-portrait`
with or without the final `--capture-sleep-capability`. The profile must equal
an existing canonical ID. Aliases, reordered or additional options, duplicate
options, invalid UTF-8, help/version and every other form are left to Clap.
The comparison covers every field of the resulting argument object, not just
the portrait flags. The six profile IDs and both argument shapes are tested.

The opt-in is consumed by a scratch overlay only; it is not an installation
option. Both arms proceed through the same `run`, signal installation,
transaction deadline, owner/permission checks and calibration publication.
The launcher's bounded exact `PUBLISHED` stdout protocol is unchanged. For the
measured combined-capability path, the probe checks that the publisher's
reported Boolean matches the exact reply bytes recognized by the launcher,
without adding any diagnostic byte to stdout. The negative ARM cases run the
real ELF and verify that skipping Clap does not skip the lifecycle checks.

## Cohort and decision rule

Use one managed `--library` waiter per visit, a fresh synthetic six-book
application data directory each time, the same QA wrapper and input actions,
and one QEMU session per profile. No stock card click is emulated. Fix four
adjacent pairs **AB, BA, BA, AB** before running either profile. Do not retry,
replace, or move a slot to another pair. A failed visit invalidates its pair
but does not disable a later slot if its teardown has been verified. A failed
teardown stops the batch. The two profiles are analyzed separately.

The cheap [analyzer](tools/portrait_argv_report.py) uses the already-bound
worker and first portrait transaction. It requires the same publisher for
the wrapper and Rust marks, the explicitly selected parser, a combined AQ2
reply, the no-sensor path, and a matching populated Library SEND. Keep the
initial full-frame/input-fence check, Settings round trip, normal worker and
waiter exit, and restoration from the existing firmware driver. A pair with
changed reply or calibration path does not count.

Use the Rust parser interval to establish a local change, and the wrapper
interval as a negative control. Inspect the lead to the first power check,
whole calibration from `portrait_begin` to `portrait_ready`, and the further
software boundary at Library SEND. Treat shell stamps as 10 ms buckets and
Rust stamps as microsecond-truncated BOOTTIME. Subtract the matched intervals
as `[A.low - B.high, A.high - B.low]`; positive values favor B. Do not add
overlapping stages or subtract unrelated medians.

The offline screen is **four valid pairs**, with a whole-calibration median
lower bound of **at least 30 ms saved** and at least **three pairs clearly
faster**, separately for each profile. This is an engineering screen, not
statistical significance or a shipping gate. A local parser improvement can
coexist with ambiguous or slower whole calibration. Neither the wrapper
nor SEND is an endpoint for physical first-screen timing. No optical study,
physical lease, shipping switch, or device deployment follows automatically.

## Validation

The ARM release build and the host fixture passed on `test-env`. The fixture
uses the production argument declaration and profile IDs, with Clap 4.6.7
from the repository lock. Three Rust tests cover all 12 canonical profile
and capability combinations and noncanonical fallback. In addition, 20
noncanonical process cases matched exit status and output, 16 negative cases
on the real ARM ELF matched the original refusals, and five timing/receipt
cases and 28 prior launcher and supervisor checks passed. The private
host and ARM targets were built on XFS with six Cargo jobs.

## Outcome: do not promote

The [archived cohort](evidence/portrait-argv-ab-firmware-20261128.json) includes
all 16 planned slots, their paired bounds and the stop/restoration evidence.
The canonical parser was clearly faster in all six valid pairs. That gain
did not carry through the full portrait transaction:

| Guest | Valid pairs | Parser saving | Whole-portrait result |
| --- | ---: | ---: | --- |
| Scribe | 2/4 | About 69 and 110 ms | B slower by 40–80 ms and 1,120–1,160 ms. |
| PW6 | 4/4 | About 78–133 ms | One clearly faster, two clearly slower, one unresolved; median B slowdown 105–145 ms. |

Scribe refused calibration in slots 2/B, 3/B and 4/A, before display takeover.
Slots 2 and 4 reached the QA wrapper's exec request but did not flush a Rust
batch. Slot 3 recorded successful calibration and publisher finishing but
no checked supervisor completion. This does not identify a terminating
predicate or measure the stages missing from those logs. None of the refused
visits was replaced. Both guests restored their stock desktop, launcher and
idle policy, removed the fixture, and stopped; the emulator boot-queue
recovery was not triggered.

The QA wrapper is the same in A and B, yet the PW6 wrapper was measurably
faster before the parser ran in two pairs. On Scribe the larger loss also
included slower supervisor-to-main, lease, query and sensor-observation
intervals in B. On PW6 the gains before the first power check did not
consistently survive query, record completion and retirement. These are
cross-checks for run-to-run variation, not proof that the parser caused a
regression outside its own stage. The software interval to Library SEND
also disagreed within each guest. Neither model met the predeclared screen.
Keep the existing production parser and treat the candidate as closed pending
new representative evidence, not as a reason to repeat or relax this cohort.
Do not change the ordinary-card entry, acquire a physical lease or advance
an optical comparison from these data.

## Reproduction on test-env

Use the [previous firmware QA templates](PORTRAIT_PHASES.md#reproduce-off-device)
from the isolated labs and a fresh mode-0700 disk workspace whose basename
starts with `aidoku-portrait-phases-argv.` under `/root`. Keep the original
launcher in the source export and copy `guest-driver.py`, `verify-firmware.sh`
and `guest-mount.sh` from the reviewed templates. Use only `ssh test-env`.
The overlay and host fixture are generated before editing scratch sources:

```sh
python3 -IB "$tools/portrait_argv_sources.py" "$work/source" "$work/argv-host" --host-fixture
python3 -IB "$tools/portrait_argv_sources.py" "$work/source" "$work/overlay"
sh -n "$work/overlay/packaging/kindle/launch.sh"
sh -n "$work/overlay/packaging/tests/emulator-wrapper.sh"
install -m 755 "$work/overlay/packaging/kindle/launch.sh" "$work/diagnostic-launch.sh"
install -m 755 "$work/overlay/packaging/tests/emulator-wrapper.sh" "$work/source/packaging/tests/emulator-wrapper.sh"
cp -R "$work/overlay/src/." "$work/source/src/"
/opt/kindle-toolchain/ubuntu-run --build "$work" sh -ec '
  export CARGO_TARGET_DIR=/work/argv-host-target
  cd argv-host
  cargo generate-lockfile --offline
  cargo test --offline --locked -j6
  cargo build --offline --locked -j6
  cd ../source
  export CARGO_TARGET_DIR=/work/target
  cargo zigbuild --offline --locked --release --no-default-features \
    --features kindle --target armv7-unknown-linux-musleabihf -j6 --bin aidoku
'
install -m 755 "$work/target/armv7-unknown-linux-musleabihf/release/aidoku" "$work/bin/aidoku"
```

Keep the original packaged `aidoku-native-query` in `bin/`, unchanged. Run
`test_portrait_argv.py` with the host fixture binary (and `--arm-binary` with
the instrumented application inside `ubuntu-run`, where `qemu-arm` is
available). Run `test_portrait_phases.py` against an unmodified source export.
Use an exclusive new suffix for both profiles and retain failed cases:

```sh
python3 -IB "$tools/prepare_portrait_argv_guest.py" "$work"
sh -n "$work/verify-portrait-argv.sh"
suffix=argv-fixed-cohort
sh "$work/verify-portrait-argv.sh" scribe "$suffix" >"$work/logs/firmware-scribe-$suffix.log" 2>&1
sh "$work/verify-portrait-argv.sh" pw6 "$suffix" >"$work/logs/firmware-pw6-$suffix.log" 2>&1
python3 -IB "$tools/qualify_portrait_argv.py" "$work" "$suffix"
```

The runner must verify shutdown, unmount the launcher overlay and remove the
owned guest fixture. Archive the aggregate intervals and failures, not raw
process identities, logs, screenshots or installation artifacts.
