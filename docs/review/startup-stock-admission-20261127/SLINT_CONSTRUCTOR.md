# What happens inside the generated AppWindow constructor?

The [window subdivision](WINDOW_INIT.md#results-the-generated-constructor-dominates-the-window-interval)
put nearly all of the window bracket in `AppWindow::new()` on both firmware
profiles. This follow-up splits that call in the actual release-mode ARM
application. It runs only in the isolated Scribe and PW6 firmware guests on
`test-env`. The older physical window timing is not reopened or subdivided
retrospectively.

## Measurement and controls

[The source adapter](tools/slint_constructor_sources.py) instruments only the
root constructor, its inner constructor, and the window-adapter initializer
in the Rust output of the locked Slint 1.17.1 compiler. It uses unique
method-scoped anchors and reverses the insertions byte for byte. It does not
fork Slint, change the compiler or UI, or modify any tracked production
source. The build hook runs only in a clean, separate source export. The
normal launcher and AQ2 helper match their published bytes.

Adjacent checkpoints separate these boundaries: backend confirmation; root
allocation; shared global allocation; eager global initialization; item-tree
registration; root property/binding initialization; return from the inner
constructor; the first public window-adapter lookup; the user-init and focus
hook; the second adapter lookup; and initial tree instantiation. The checked
generator output eagerly creates and initializes seven shared globals:
`Commands`, `SleepScreenModel`, `Strings`, `State`, `Theme`, the Fluent
palette, and Reader metrics. The aggregate spans do not time any one of them.
The adapter's initializing closure is separately marked because a global or a
binding may request it **before** the public lookup. If it is nested inside a
phase, do not add it to that phase. No framebuffer or evdev open is moved;
the checked initial input fence and GUI behavior still run normally.

[The trace](tools/slint_constructor_trace.rs) stores wall-before, thread CPU,
and wall-after at each checkpoint. It emits only after the same application
has reached the original loading SEND, checked initial input fence, and
qualifying Library SEND. For a span from A to B, the conservative wall
interval is `[B.before − A.after, B.after − A.before]`. Thread CPU is
`B.cpu − A.cpu` on the same GUI thread. Timestamp bracket widths show how much
wall time passes during the clock-read triples; they are not a complete
measure of probe overhead. Do not equate wall-minus-CPU with I/O or scheduler
time, or add the nested adapter duration to an enclosing phase.

The [firmware adapter](tools/prepare_slint_constructor_guest.py) stages one
ELF per guest and runs four fixed slots in order: **outer, detail, detail,
outer** (AB / BA). Both arms retain the previous outer measurement; only
`detail` reads the inner timestamps. The outer arm still executes the same
ELF and calls the inner marker stub, which returns without reading its clocks.
The paired differences therefore compare enabling the inner clocks within
this ELF, not the cost versus a production ELF. Each slot starts a new GUI
process with the same six-book synthetic schema and checks Library → Settings
→ Library, the same frame marker, clean shutdown and restoration. Use only
same-boot, same-calibration adjacent pairs; describe their actual differences
rather than subtracting separate arm medians. A failed slot is not replaced
or used in a pair.

## Run on test-env

Start with a fresh private workspace as in the
[window probe](WINDOW_INIT.md#reproduction-on-test-env), including the exact
published launcher and AQ2 helper, and a clean source export with all declared
Cargo targets. Place the [review tools](tools/) in its `tooling` directory
and generate the constructor overlay with `slint_constructor_sources.py
SOURCE OVERLAY`. Copy it only into the scratch build copy. Use the existing
shared Linux build wrapper and release Kindle target, with Cargo at `-j6`.
The source test reads Cargo's actual generated, instrumented `app.rs` and
verifies that removing the probes restores its uninstrumented bytes.

Use `prepare_slint_constructor_guest.py WORK` with the original guest driver,
runner and mount script from the window lab. This uses the tested direct
portrait-helper wrapper only in firmware QA and preserves the original process,
boot, input, and native restore checks. Run the generated `verify-gui-firmware.sh`
one profile at a time, with a fresh suffix. The qualifier requires both guest
identity and shutdown receipts, records every fixed slot, and calculates only
adjacent successful pairs. No physical entry, device lease or credentials are
part of this diagnostic.

## Results: eager globals and the initial tree account for most measured CPU

[The sanitized evidence](evidence/slint-constructor-firmware-20261129.json)
contains nine accepted slots and three refusals, in three closed guest boots.
The first Scribe cohort kept one outer slot; its other outer slot reached the
UI but reported `shutdown_timeout`, and both detail slots refused portrait
calibration **before GUI launch**. Their helper stderr was empty. These are
not constructor observations. PW6 and the separate second Scribe cohort each
completed all four fixed slots. The four accepted detail slots all used fixed
direction. All boots restored the native desktop, launcher and idle setting,
removed their fixtures, and stopped. The returned Library was checked visually
on both profiles.

| Detail wall interval, across accepted slots | Scribe | PW6 |
| --- | ---: | ---: |
| Entire generated constructor bracket | 94.9–270.8 ms | 83.8–87.1 ms |
| Initialize already allocated shared globals | **22.0–53.8 ms** | **27.7–37.3 ms** |
| Instantiate the initial tree | **44.3–90.3 ms** | **28.8–29.6 ms** |
| Register root items | 10.8–52.4 ms | 6.9–15.1 ms |
| First public window-adapter lookup | 5.4–30.6 ms | 6.3–6.7 ms |
| Install root bindings | 0.9–1.2 ms | 0.9–1.4 ms |

Wall bounds are rounded outward to 0.1 ms. Eager global initialization and
initial tree instantiation were the two largest adjacent intervals in each
of the four detailed slots. Together they used **24.372–28.059 ms** of GUI
thread CPU, or **66–71%** of that slot's generated constructor CPU. This is
not a sum of unrelated medians. `ensure_tree_instantiated` can also run
change handlers; its interval does not measure drawing or submitting a frame.
The window-adapter initializing closure started inside the first public
lookup in all four valid details; it is not additional time on top of it.

The fourteen wall-clock triple brackets totaled 0.411–0.651 ms per detail
slot, at most 0.175 ms at any checkpoint. That is not a bound on total
perturbation. The four same-ELF `detail − outer` differences in outer
constructor wall time were −271.689 and −23.399 ms on PW6, and +173.487 and
−181.241 ms on Scribe. They varied far more than the direct clock brackets;
this pilot cannot resolve net probe overhead. Do not interpret the negative
differences as a speedup or extrapolate these timings to the physical Scribe.

The host passed 14 prior GUI tests, eight generated-constructor tests, four
original wire tests and four ARM helper refusal comparisons. The generated
Rust and build-only overlay passed byte-for-byte reversal and reproduction;
the actual v2 ELF was rejected by the existing physical packer. No tracked
production code changed, no physical lease was taken, and the Kindle was not
contacted.

**Next diagnostic:** if pursuing a startup optimization, narrow the shared
global group to individually timed initializers and identify the initial
conditional subtree or change handler that dominates tree instantiation.
Only consider deferring work that is demonstrably unused before the intended
screen. Keep focus, initial state, normal sleep behavior, and the same-frame
input barrier. No safe deferral or first-screen saving is established here.
