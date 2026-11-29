# Device changes between shortlist and fallback

The [non-last-client close control](EVDEV_NONLAST.md#results-the-last-client-is-not-required)
showed a repeat-open cost in firmware guests. This follow-up checks what a
proposed shortcut would have to preserve, not how much time it could save.
**Do not skip a fallback slot based on a previous shortlist rejection.**

The [production discovery](../../../vendor/slint-backend-kindle/src/portrait_pose.rs#L206)
first verifies a name-hinted descriptor against the captured node identity.
A missing or mismatched node, failed inspection, name disagreement, or changed
roster can send discovery to the authoritative fallback. It retires tentative
files before that scan. Fallback opens the live paths independently, skips
only `NotFound`, rejects an open or ioctl error other than a missing open,
and requires a unique eligible sensor before sampling its pose. The enclosing
[calibration](../../../src/native_presentation/portrait_writer.rs#L219) still
reads the WM direction only after the selected descriptor has gone out of
scope.

## Checked behavior

The [private fixtures](tools/portrait_sensor_reopen.rs) make a deterministic
change before the checked shortlist open or just after tentative retirement,
before the first fallback open. They use real private Linux character nodes,
path replacement, metadata and file drops. Only evdev replies are modeled.
The ordinary path and a deliberately incorrect path that skips one numbered
slot run separately against the same scripted change. The latter is a
counterexample, not an optimization candidate; both the mutation hooks and
the skipped-slot path are confined to the standalone test build.

| Change | Ordinary path | Blindly skipping the slot |
| --- | --- | --- |
| Unchanged ineligible node | Reopens, inspects, returns absent | Also absent in this branch |
| Node removed before fallback | Fresh open is `NotFound`; no stale sample | Not evaluated |
| Slot replaced by a valid sensor after retirement | Discovers and samples the replacement | Incorrectly reports absence |
| Slot missing at checked open, then reappearing | Discovers the live replacement | Incorrectly reports absence |
| Replacement plus another eligible sensor | Ambiguity; no pose read | Incorrectly accepts one sensor |
| Path replaced by a symlink | `O_NOFOLLOW` open error, not absence | Hides the error |
| Same node later reports an ioctl error | Propagates an inspection error, not absence | Hides the error |
| Same node identity, synthetic eligibility change | Fresh inspection samples the sensor | Incorrectly reports absence |

Additional fixtures verify that an inode replacement with the same device
number fails the shortlist identity check and is looked up again. A transient
shortlist ioctl error can recover, while a persistent error is returned.
Name disagreement after a successful descriptor inspection also forces a
fresh fallback rather than trusting that descriptor. The harness asserts
that no owned event descriptor remains at observation return. Its boundary
check also verifies tentative retirement before fallback begins.

The same-identity case deliberately changes the fixture's ioctl response;
it is **not** evidence that the audited stock driver dynamically changes
its capabilities. It demonstrates that a filesystem/inode/device-number
comparison alone does not assert anything about a future ioctl result. The
experiment does not claim that the current fallback is an atomic snapshot of
a changing roster, or that its synthetic changes occur on any given Kindle.

## Verification on test-env

The [sensor fixture generator](tools/portrait_sensor_sources.py) uses the
current backend sources and unique reversible anchors. The uninstrumented
control modules are byte-identical to the source export. Run the existing
[sensor reproduction steps](PORTRAIT_SENSOR.md#reproduce-on-test-env) up to
and including the namespace tests. Supply the new fixture in the same tools
directory. There is no need to run the guest collector for this check.

The final run passed 20 original backend tests, eight existing private
fixtures and 11 new private mutation tests. Two invocations outside the
private namespace (no opt-in and opt-in without `unshare`) both refused
before mounting anything. The standalone ARM diagnostic build succeeded;
it was not run. The [receipt](evidence/evdev-reopen-guards-20261129.json)
records all outcomes. Neither a firmware guest nor the physical Kindle was
accessed or changed by this test.

**Keep the authoritative reopen and the ordinary descriptor lifetime.** A
later candidate needs a way to prove a negative result stays valid for the
same live device instance through the fallback decision, preserves non-miss
errors and uniqueness, and falls back on any uncertainty. No such proof or
candidate is established here. Do not retain a tentative fd past its current
retirement boundary or substitute an unchecked name or cached device path.
