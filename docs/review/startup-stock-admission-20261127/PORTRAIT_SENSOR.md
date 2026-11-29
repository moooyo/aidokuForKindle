# Read-only portrait sensor discovery split

This diagnostic follows the [launcher phase probe](PORTRAIT_PHASES.md). It
breaks out the time inside `observe_native_portrait_sensor()` before the
launcher reads the optional WM direction. It does not change discovery,
move the file drop, change the normal card, or measure first-screen time.

## What the two routes actually do

The [backend](../../../vendor/slint-backend-kindle/src/portrait_pose.rs)
first scans the bounded event roster using [node and sysfs hints](../../../vendor/slint-backend-kindle/src/input_discovery.rs).
It opens only recognized names on this route, verifies the opened node's
identity, checks its evdev event and axis bits and its descriptor name, then
rechecks the whole roster before accepting one sensor. Unusable metadata, an
empty shortlist, or a stale hint leads to the authoritative descriptor scan.
An empty shortlist alone is not evidence that a sensor is absent. Two valid
sensors are still ambiguous. The current pose is sampled once from the
selected descriptor; flat/unreviewed numbers do not erase its capability.

The [scratch source generator](tools/portrait_sensor_sources.py) keeps the
real modules and adds in-memory timing around the following calls:

- Initial metadata and, when used, the complete metadata recheck.
- Shortlist open, descriptor identity check, evdev inspection and any
  tentative descriptor retirement.
- The inclusive fallback scan, with separate totals for successful opens,
  missing endpoints, evdev inspection and drops of non-selected descriptors.
- The selected descriptor's current-value read and final drop, if present.

No mark consumes events, grabs input, or writes native state. Each timed
`File` drop uses the ordinary Rust destructor once, at the same scope as
before. The total is a call-return interval including scheduling; the sum
around drops is not kernel CPU time or a measurement of one driver's cleanup
internals. `fallback_scan` already contains its opens, checks and drops. Do
not add it to those parts. Nanoseconds are timestamp units, not an accuracy
claim. Whole-call thread CPU is supplemental; do not assume all wall time
outside it is time blocked on the driver.

## Validation and controlled comparison

The standalone ARM binaries have no launcher, GUI or mutable native action.
The control contains byte-identical backend modules without inner timing.
The probe's report begins after process entry and formats output only after
all sensor descriptors have been retired. The firmware runs compare those
two executables, not two discovery algorithms. A slow probe-minus-control
pair can include run-to-run variation or an instrumentation effect.

Host verification runs the original 20 backend tests and eight additional
branch/lifetime tests. The latter use a private, non-propagating mount
namespace and three real character-node identities; only the evdev ioctl
replies are synthetic and compiled into the unit-test binary. They cover a
valid recognized sensor, a flat sensor, no sensor, a misleading empty
shortlist, missing/malformed/mismatched metadata, a changed roster, duplicate
sensors, unreadable capabilities/current pose, and a digitizer with a matching
name. The test verifies tentative retirement before fallback and that the
selected descriptor does not survive the observation return. It does not
model the kernel cost of dropping an actual accelerometer. The current
harness also has 11 [device-change checks](EVDEV_REOPEN_GUARDS.md) for stale
open identities, reappearance and fallback errors. They run only in the
private test namespace and are not part of the original timing cohort.

On the two isolated 5.20.1 guests, each slot is a fresh process against the
real, unmodified guest roster and evdev ioctls. Two initial visits (one per
executable) are excluded. Eight pairs in AB, BA, BA, AB, AB, BA, BA, AB order
compare whole-call elapsed time; the instrumented slot reports the split. No
host input injection or mounted replacement input roster reaches the guests.
A changed sensor outcome, mixed route, missing slot or failed closeout does
not qualify as a sample. The five analyzer tests also check count, lifetime
and receipt refusal behavior.

## Results and next gate

The [archived split](evidence/portrait-sensor-split-20261129.json) contains
all eight valid pairs per guest, the 33 passing host checks and verified
shutdown. Neither guest yielded a recognized pressure-only sensor:

| Median per-visit interval | Scribe | PW6 |
| --- | ---: | ---: |
| Original whole call, no inner timing | 310.245 ms | 167.883 ms |
| Probe whole call | 316.008 ms | 163.115 ms |
| Initial metadata snapshot | 4.191 ms | 2.198 ms |
| Inclusive descriptor fallback | 251.133 ms | 155.259 ms |
| Successful fallback opens | 1.107 ms (5) | 0.548 ms (3) |
| Missing event nodes | 1.272 ms (27) | 1.128 ms (29) |
| Fallback `fstat` + evdev checks | 0.401 ms | 0.264 ms |
| Retiring non-selected descriptors during fallback | 246.958 ms | 152.879 ms |
| All event-descriptor retirements, per visit | 296.746 ms | 152.879 ms |

Scribe's metadata did shortlist one name. Its descriptor inspection did not
qualify it, it was closed, and all five present event nodes were then opened
again for the authoritative route. The tentative close alone had a 39.644 ms
median. No sub-reason within that descriptor inspection is attributed. PW6
had valid metadata but no name candidate; it opened three event nodes in
fallback. There was no pose read or selected descriptor drop in either guest.

The large whole-call cost also exists in the original modules without inner
timing. Matched probe-minus-control differences still span approximately
−117 to +41 ms on Scribe and −23 to +38 ms on PW6; do not treat their medians
as an overhead correction. Separate medians in the table are not additive.
The selected, valid-sensor route was exercised only by synthetic checks.
These are not Kindle hardware results or a causal split inside the kernel.

Three preceding Scribe attempts were excluded: an unaccepted temporary
folder receipt, an unclassified guest-command error, and a private-directory
setup failure. All shut down normally. The official BusyBox applet separately
showed that it substitutes only the last six Xs even with an eight-X suffix;
that fact does not prove which predicate failed in the guests. The successful
Scribe run used exclusive `mkdir` with a host-chosen random path and a
same-boot inode/mode recheck. The PW6 run already qualified and was not repeated.

**Do not turn this into an empty-shortlist shortcut.** The functional fixture
with a misleading empty hint still discovers a sensor via evdev. The separate
[firmware release audit](EVDEV_RELEASE.md) verified a per-client RCU wait and
separated the last-user input close path, without allocating the measured
time to either. Seek a condition that proves a duplicate inspection can be
eliminated, not a way to retain an event descriptor past the WM-direction
read, skip a negative scan by profile, or loosen an ambiguity/error check.
No candidate is promoted.

## Reproduce on test-env

Start with an unmodified source export, `base`, in a fresh private XFS
workspace under `/var/tmp/aidoku-portrait-sensor.*`. Put the tools from this
folder in `tooling` and use the read-only prior emulator runner as
`verify-firmware.sh`. Do not reuse a historical physical attempt. The runner
adapter retains the emulator-only lock, PID and guest identity checks, and
verified QMP shutdown. It does not change idle policy, wake the desktop or
rename the stock notification queue. If the guest refuses to boot or is not
active, keep the failure and stop rather than altering its state.

```sh
python3 -IB "$work/tooling/portrait_sensor_sources.py" "$work/base" "$work/probe"
python3 -IB "$work/tooling/test_portrait_sensor_report.py"
/opt/kindle-toolchain/ubuntu-run --build "$work" sh -ec '
  cd probe
  cargo generate-lockfile --offline
  cargo test --offline --locked --no-run -j6 --message-format=json > ../logs/test-build.json
  cargo zigbuild --offline --locked --release --target armv7-unknown-linux-musleabihf -j6
  cd control
  cargo generate-lockfile --offline
  cargo zigbuild --offline --locked --release --target armv7-unknown-linux-musleabihf -j6
'
```

Identify the single `profile.test` executable from the Cargo JSON. Resolve
its `/work/` prefix against the host workspace. Run it on `test-env` once
normally, then once with `--ignored --test-threads=1` inside
`unshare --mount --propagation private`. Set `TMPDIR` to a new directory in
the private workspace and pass the **outer** namespace identifier read with
`readlink /proc/self/ns/mnt` as `AIDOKU_SENSOR_PRIVATE_MOUNT_NS`. The fixture
asserts that it is in a different namespace with no shared propagation
before binding its test paths. No `/dev/uinput` or actual sensor is created
on the host.

```sh
python3 -IB "$work/tooling/portrait_sensor_guests.py" "$work" prepare
sh -n "$work/verify-sensor-firmware.sh"
suffix=sensor-split-initial
sh "$work/verify-sensor-firmware.sh" scribe "$suffix"
sh "$work/verify-sensor-firmware.sh" pw6 "$suffix"
```

Retain the aggregate phases and verified cleanup only, not the boot
identifier, device names, vnode identities, build output or raw traces.
