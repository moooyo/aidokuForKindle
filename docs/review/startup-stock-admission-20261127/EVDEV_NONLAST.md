# Close a known non-last evdev client in firmware guests

The [firmware audit](EVDEV_RELEASE.md#what-the-close-waits-for) found a release
wait that does not require the last evdev client. This experiment separates
that case from a merely non-final **file reference**, using the same actual
evdev endpoint for each pair.

The [standalone ARM probe](tools/evdev_nonlast.c) keeps one independent
read-only evdev client open throughout each endpoint's cohort:

- **A:** Duplicate the keeper's descriptor with `F_DUPFD_CLOEXEC` and close
  the duplicate. Both descriptors refer to a single open file, which remains
  alive. This close does not release an evdev client. On 4.9 the VFS flush
  can still run; on 5.15 evdev moved its flush into final file release.
- **B:** Separately open the same character node, then close that descriptor's
  final file reference while the keeper still owns its independent open.
  This must retire one evdev client but cannot take the last-open-client
  path for a live endpoint. The experiment does not assert how many other
  system readers are present. It does not time the keeper's final cleanup.

The fixed endpoint name and device number are read from sysfs. Both file
identity and the actual `EVIOCGNAME` result must agree; the keeper is checked
again after each measured close. The probe refuses machines without the
fixed guest identity. It sends no events, takes no grab, drains no event
queue, and does not change policy or enable tracing. Opening and closing
owned clients can still invoke the usual input lifecycle during setup or
cleanup; this is only done in the isolated guests.

Two warmup pairs are excluded; 24 adjacent pairs use `AB, BA, BA, AB`
repeated six times per endpoint. `CLOCK_BOOTTIME` brackets `close()` alone,
including the normal return-to-userspace work, and thread CPU brackets the
wall stamps and the call. Identity checks and output formatting are not
timed. Report per-endpoint medians, ranges, and the median of within-pair
B-minus-A differences. The clocks do not identify RCU, mutex or scheduler
time; no-keeper/last-client closing is not measured. This is not a startup
A/B, and it cannot extrapolate to Scribe hardware or visible ink.

## Results: the last client is not required

The [archived data](evidence/evdev-nonlast-20261129.json) contain 24 accepted
pairs on each of four endpoints. B was slower in **all 96 pairs**.

| Guest endpoint | A median | B median (range) | Paired B−A median |
| --- | ---: | ---: | ---: |
| Scribe power key | 0.026 ms | 39.559 ms (28.770–80.147 ms) | 39.534 ms |
| Scribe KX132 | 0.025 ms | 39.611 ms (28.607–68.768 ms) | 39.587 ms |
| PW6 power key | 0.018 ms | 39.293 ms (29.393–59.131 ms) | 39.282 ms |
| PW6 touch | 0.019 ms | 39.586 ms (38.239–58.871 ms) | 39.575 ms |

B's thread CPU median was only 0.24–0.30 ms across the four cohorts. The
observed wall cost therefore persists without the last-client transition,
on a power key and touch as well as a sensor endpoint. It is consistent
with the common client retirement wait in the audited source; it does not
isolate `synchronize_rcu()` or prove a fixed 40 ms wait. The guest KX132 is
not a validated pressure-only sensor, so this does not time the stock
Scribe's known BMA feature endpoint. A duplicated file is only the control;
it is not a safe replacement for a fresh, identity-checked open.

The first PW6 boot passed the initial readiness poll but failed the next
status-bar admission check, before staging or measuring. It shut down
without a sample. The accepted PW6 run required three consecutive desktop
readiness checks and preserved all admission predicates; Scribe kept its
already qualified runs. Both accepted guests removed the owned test
directory and shut down. No trace, input synthesis, idle-policy change,
or physical access was needed.

The separate [device-change checks](EVDEV_REOPEN_GUARDS.md) show that skipping
a rejected slot can lose a replacement sensor, hide an error or erase
ambiguity. Keep the authoritative reopen unless a later candidate proves
that a specific inspection is redundant without changing those outcomes.
Do not turn an empty hint list into absence or extend sensor lifetime past the
WM read.

## Reproduction on test-env

Use a new private `/var/tmp/aidoku-evdev-nonlast.*` XFS workspace with
`bin`, `logs` and `tooling` subdirectories. Copy the reviewed isolated
`verify-firmware.sh` template from the [prior generation lab](README.md#maintainer-verification-on-test-env)
and the probe, collector, receipt tests, `portrait_sensor_guests.py`, and
`portrait_phase_sources.py` from [the review tools](tools/). Preserve the
existing emulator-only lock, PID/guest identity gates and bounded QMP stop.
The collector requires the inherited exclusive guest lock and checks the
exact 5.20.1 build and kernel, desktop readiness, same boot and the owned
temporary directory's inode. It transfers one program, compares its bytes,
self-tests the bounded firmware `timeout`, checks cleanup and stops. No
physical lease or device tooling is part of this test.

```sh
/opt/kindle-toolchain/ubuntu-run --build "$work" sh -ec '
  zig cc -target arm-linux-musleabihf -mcpu=cortex_a8 -std=c11 -O2 \
    -Wall -Wextra -Werror -static -s /work/tooling/evdev_nonlast.c \
    -o /work/bin/evdev-nonlast
'
python3 -IB "$work/tooling/test_evdev_nonlast.py"
python3 -IB "$work/tooling/evdev_nonlast.py" "$work" prepare
sh -n "$work/verify-evdev-close.sh"
suffix=held-client
sh "$work/verify-evdev-close.sh" scribe "$suffix" >"$work/logs/firmware-scribe-$suffix.log" 2>&1
sh "$work/verify-evdev-close.sh" pw6 "$suffix" >"$work/logs/firmware-pw6-$suffix.log" 2>&1
```

Require verified guest shutdown before accepting timings. Keep anonymized
paired clock differences, the topology of the experiment and the closeout
status, not boot IDs, node numbers or raw logs.
