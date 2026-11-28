# Firmware evdev descriptor release audit

The [sensor split](PORTRAIT_SENSOR.md#results-and-next-gate) located most of the
standalone no-sensor observation time in `File` drops. This review checks the
matching firmware code on `test-env`. It identifies a wait in the common
release path, not its measured duration or a change to the startup algorithm.
No guest was booted, no Kindle was connected, and no firmware executable was
run. The two guest boot logs are existing records.

## Version binding

| Scope | Firmware build | Boot kernel | Published source |
| --- | --- | --- | --- |
| Stock first-generation Scribe image | 5.19.5, 4794320058 | 4.9.77-lab126 | [Amazon source](https://s3.amazonaws.com/kindledownloads/Kindle_src_5.19.5_4794320058.tar.gz) |
| Scribe guest | 5.20.1, 4893930050 | 4.9.77-lab126 | [Amazon source](https://s3.amazonaws.com/kindledownloads/Kindle_src_5.20.1_4893930050.tar.gz) |
| PW6 guest | 5.20.1, 4893900050 | 5.15.41-lab126 | [Amazon source](https://s3.amazonaws.com/kindledownloads/Kindle_src_5.20.1_4893900050.tar.gz) |

Bind the stock Scribe boot to its original [Amazon recovery update](https://s3.amazonaws.com/firmwaredownloads/update_kindle_scribe_5.19.5.bin)
and read the version from the root filesystem with `debugfs`, without mounting
it. For each stopped guest, the kernel partition's FIT matches the reviewed
firmware FIT byte for byte. Its kernel banner and payload size agree with the
existing serial boot record for Barolo or Sangria. The two Scribe FITs have
**different** build banners. The 22 compared release-chain and driver source
files are byte-identical across those two Scribe releases; neither the full
images nor the whole vendor kernel trees are claimed identical.

The [boot inspector](tools/inspect_evdev_release_boot.py) reads the inline ARM
zImage, decompresses only its bounded LZO blocks and reads the embedded config.
All three have built-in evdev, preemptible RCU and `HZ=100`. A 10 ms scheduler
tick is **not** a fixed duration for a grace period. PW6 has RCU trace events
configured; neither Scribe does. All three lack kprobes, syscall trace events
and the function-graph tracer in the checked builds. Configuration and source
support do not by themselves establish that a live trace control is usable.
This review did not enable any trace, change RCU policy or rebuild a kernel.

## What the close waits for

1. An independent `open()` creates one `struct file` and one `evdev_client`.
   A duplicated descriptor would share the same open instance; this observer
   has no such duplicate. On the final file reference, VFS `fput` queues
   `__fput` as task work for the normal userspace close. On both ARM kernels
   the resume path runs that work before returning to userspace. Thus the
   existing wall-time mark around the ordinary `File` drop can include
   `evdev_release`, even though the close syscall body itself has returned to
   the kernel's exit path. This is not a claim about special deferred or
   non-final closes.
2. Event delivery iterates the client list under `rcu_read_lock`. Final
   release removes **this client** with `list_del_rcu`, then calls
   `synchronize_rcu()` before freeing its memory. This wait is present even
   for an ungrabbed, read-only client and even if Xorg or another reader still
   has the node open. It is ordinary RCU, not SRCU. Only a client that actually
   owns a grab enters the additional ungrab synchronization; the Aidoku
   observer never grabs or consumes the event queue.
3. After the client is retired, only the last open evdev client of a live
   node calls `input_close_device`. That can wait again when the **input
   handle's** open count goes to zero. A driver `dev->close` is a further
   condition: it must be installed and the **input device's** last user
   must leave. On PW6 the uninhibited last-user branch can stop an input
   poller before calling the driver. None of those conditions follows just
   from closing the observer's own file.

Scribe's 4.9 source has an optional underlying `input_flush_device` in the
separate VFS `.flush` step; PW6's 5.15 source moved that call inside the final
`evdev_release` path. Both guard it with live node / non-revoked client checks.
`input_flush_device` takes the input mutex and calls a driver hook only if
one exists. Wacom's Scribe `dev->close` disables its IRQs; the GPIO keys
`close` only calls a platform disable hook if supplied. These examples do
not prove either callback ran in any probe slot.

Core source locations (members of the pinned archives):

| Code | Scribe 4.9.77 | PW6 5.15.41 |
| --- | --- | --- |
| `drivers/input/evdev.c`: delivery, client teardown, final release | 302, 410, 465 | 295, 384, 439 |
| `drivers/input/evdev.c`: last-client transition | 439 | 413 |
| `drivers/input/input.c`: last-user callback and last-handle synchronization | 646–665 | 675–698 |
| `fs/file_table.c`: final put and release dispatcher | 294–313, 216–238 | 334–357, 254–280 |
| `include/linux/tracehook.h`: resume task work | 182–191 | 180–189 |
| RCU grace-period implementation | `kernel/rcu/tree_plugin.h:667–679` | `kernel/rcu/tree.c:3743–3755` |

## What it explains, and what it does not

The source explains why even a no-pose, metadata-only evdev inspection can
have an expensive final close without an accelerometer shutdown. It does
not assign the observed **297 ms / 153 ms** median sums of drop intervals to
RCU, a driver, mutex contention or guest scheduling. Neither the per-slot
reader count nor a kernel release stack was collected. The source checks
and the [prior measurement](evidence/portrait-sensor-split-20261129.json)
are separate evidence.

The Scribe serial record shows a BMA4xy probe failure and registers a
`kx132-accel` input. The matching KX132 source advertises X/Y/Z in addition
to the firmware tilt axis (`ABS_PRESSURE`). That matches the name filter but
cannot pass Aidoku's [pressure-only axis check](../../../vendor/slint-backend-kindle/src/portrait_pose.rs#L56).
It is a source-consistent explanation for the rejected shortlist entry, not
a per-descriptor identity or ioctl capture from the earlier timing batch.
The stock Scribe's BMA4xy feature endpoint is separate from the XYZ endpoint;
its source registers a pressure-only orientation axis. It was not present
as a validated sensor in those guests. PW6's serial record contains a power
key, touch and virtual tap endpoint, not a recognized portrait sensor.

The next targeted experiment, if needed, is a non-last-client close control
in an isolated guest: keep one **owned** read-only client open on a selected
endpoint while another independent open closes, without a grab, read or
input operation. Compare on the same endpoint; a close with no test-held
client is not proven to be the last one if a system reader remains. PW6's
RCU events could give a separate correlation check after preflight, not a
per-close causal breakdown on their own. Stay off hardware and keep the
existing absence, ambiguity and lifetime checks. The optimization question
remains whether a proven duplicate **independent open** can be eliminated,
not whether to hold a sensor across the WM read or shorten kernel waits.

## Reproduce the static checks

Use fresh private download and extraction directories on `test-env`. List
and extract only the exact inner kernel tar and named source members for
comparison. Pass firmware paths as arguments to the trusted inspector; do
not execute code from the downloads. For a guest prefix, hold its existing
emulator-only operation lock, verify no guest PID/QMP path, and use
`qemu-img dd -f qcow2 -O raw bs=512 count=32768` to read only the first 16 MiB
into a new private file. The inspector compares the named GPT `kernel`
partition directly, then checks the ARM header and config:

```sh
python3 -IB "$tools/inspect_evdev_release_boot.py" "$boot_fit"
python3 -IB "$tools/inspect_evdev_release_boot.py" "$guest_boot_fit" --disk-prefix "$raw_prefix"
```

The [evidence receipt](evidence/evdev-release-firmware-20261129.json) records
the scope and refusals. It retains no kernel images, per-device nodes, boot
identifiers, or raw guest logs.
