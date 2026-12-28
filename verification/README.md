# KMS scheduling checks

These checks compare the scheduler at `51c6e52b` with the working tree.
They do not measure compositor FPS.
Run from the repository root. Generated files go under `target/formal`.

## Fixed refresh timing

`Timing.v` and `Timing.lean` use unbounded natural numbers in nanoseconds.
They assume a positive period, consistent clocks and representable intermediate
values. They omit VRR, mode changes, unknown targets and overflow.

* In the baseline `Timings::presentation_delay`, when the previous timestamp is ahead
  of the clock by less than one interval, the shifted clock makes
  `next_frame` target the previous timestamp. Coq's `false_miss` includes the
  integer division and proves that a presentation one period later exceeds
  the half-period miss threshold. The Rust witness exercises the current
  implementation with a synthetic timestamp and a non-NVIDIA fixed output.
  The corrected prediction targets last + period. With KMS timing logging
  enabled, `early_predictions` counts corrections per reporting window.
  This counts scheduling decisions, including timers later cancelled.
* In the baseline `queue_estimated_vblank`, an empty submission with a known overdue target
  waits a full period. For a stable refresh grid, let elapsed be time since
  that target. Waiting period − (elapsed mod period) instead lands on the
  next strictly future boundary and saves exactly elapsed mod period.
  For example, 5 ms overdue at a 16.67 ms period gives an 11.67 ms wait.
  The implementation clamps the result from below at half a period.
  Both proof assistants check the bounds and alignment when the floor is
  inactive. The floor may move a callback off the grid. The proofs cover
  timer arithmetic only. They assume a known target and fixed refresh.

```sh
mkdir -p target/formal
lean verification/Timing.lean
cp verification/Timing.v target/formal/
(cd target/formal && coqc Timing.v)
# With matching release dependencies and a single build of each crate
rustc --edition 2024 -C target-cpu=native -L dependency=target/release/deps \
  --extern smithay=$(echo target/release/deps/libsmithay-*.rlib) \
  --extern tracing=$(echo target/release/deps/libtracing-*.rlib) \
  verification/early.rs -o target/formal/early
target/formal/early
```

The witness expects a 116 ms target and no extra margin for a 99 ms clock
sample, 100 ms previous timestamp and 16 ms period.

## Retry coverage

`Retry.tla` models a single active output with no animation. An empty frame
arms a timer without a retry. A second request runs before that timer fires,
skips a cursor update and needs a retry. The old timer retains its initial
flag and can fire without queuing a redraw. This path requires the VRR
cursor-skip condition in `SurfaceThreadState::redraw`. The model permits
that ordering and abstracts away actual deadlines, device state and
page flips. A physical VRR trace would be needed to establish frequency.

Set `TLA_JAR` to an absolute path to tla2tools.jar. The first run should
report a RetryCovered violation. The second merges force flags and should
exhaust nine states without a violation. This checks retry coverage. Eventual
delivery and the cost of redundant retries remain outside the model.

```sh
mkdir -p target/formal
cp verification/Retry* target/formal/
cd target/formal
java -cp "$TLA_JAR" tlc2.TLC -metadir statesFALSE -config RetryFALSE.cfg Retry
java -cp "$TLA_JAR" tlc2.TLC -metadir statesTRUE -config RetryTRUE.cfg Retry
```

## Local environment used for this run

The local Coq 8.18 packages were extracted under the ignored build directory.
For this workspace, run the following from the repository root before the commands above.

```sh
source target/local-env
export TLA_JAR="$PWD/target/formal/tla2tools.jar"
export OCAMLFIND_CONF="$PWD/target/formal/findlib.conf"
export COQLIB="$PWD/target/formal/local/usr/lib/ocaml/coq"
export COQCORELIB="$PWD/target/formal/local/usr/lib/ocaml/coq-core"
export PATH="$PWD/target/formal/local/usr/bin:$PATH"
```

## Isolated Rust comparison and live vblank sampling

After loading the local environment above, run these commands from the root.

```sh
python3 verification/scheduler.py
gcc -Wall -I"$C_INCLUDE_PATH/libdrm" verification/vblank.c -ldrm -o target/formal/vblank
timeout 40 target/formal/vblank /dev/dri/card0
```

The Python driver extracts QueueState and three scheduling methods and compiles
them with timings.rs from each revision. It reads the baseline using git show
and the candidate from disk. Both must match the release dependencies.
The candidate aligns overdue fixed-refresh timers, corrects early fixed-refresh
timestamps within one period, and merges forced retries into the active timer.
The comparison uses actual calloop timers. The test desktop has no animations.
A stub supplies two empty renders and assumes a fullscreen client begins
driving VRR on the second render. The minimum interval check uses the real
clock. The second render must run before expiry of the first timer, so a busy
machine may invalidate this test setup. No GPU or actual cursor is involved.

The 500 timestamp inputs sweep 1–500 microseconds of lead. Each input assumes
a successful presentation at the next refresh. Timer results are medians of
15 dispatches per case, measured from queueing the timer. The 16 ms case
exercises the half-period floor. The harness checks the minimum wait
from timer registration. Unknown targets and VRR keep the original fallback.

The scheduler harness also sweeps 60,006 scheduling points across six
refresh periods. For a fixed output that skipped a refresh, it checks that
the next presentation target stays on the same refresh grid and that the
timer waits at most one eighth of a period. The stub supplies no new input.
The harness starts the VRR test with a fresh presentation history so the
time spent on the sweep does not count toward the first timer.

The separate DRM sampler opens the device read-only and waits for 600 vblanks
per active CRTC. Negative wake offsets mean that the timestamp was still in
the future at wakeup. This does not measure when COSMIC processes the event
or calls next_frame. No changes to display configuration are required.

## Fixed-refresh trace replay

Use a single output trace from the dashboard latency test and the corresponding
refresh period in nanoseconds. With the release dependencies above, run

```sh
mkdir -p target/formal
TIMINGS_RS="$PWD/src/backend/kms/surface/timings.rs" \
rustc --edition 2024 -C target-cpu=native -L dependency=target/release/deps \
  --extern smithay=$(echo target/release/deps/libsmithay-*.rlib) \
  --extern tracing=$(echo target/release/deps/libtracing-*.rlib) \
  verification/replay.rs -o target/formal/replay
target/formal/replay 16667778 < "$TRACE"
```

Set TIMINGS_RS to a baseline copy to compare the same records. The replay
counts early callbacks and checks predictions against the following refresh.
The idle subset includes requests scheduled at least one refresh period
plus the jitter allowance after the last recorded presentation. This is
per output. A quiet display can still have other GPU workloads running.
Compare idle wait and late submission counts on identical traces.
It holds recorded arrival times, presentation times and CPU costs fixed.
It cannot model changes to GPU completion, batching, FPS or input latency.

### Short-gap batching experiment

Enable only for a named output with `COSMIC_KMS_BATCH_OUTPUT=DP-5`.
Omit the variable for baseline behavior. The experiment keeps the vblank
target and allows a longer wait after a skipped refresh, through four
periods after the previous presentation. It skips forced redraws and
requests carrying input timestamps. VRR, NVIDIA, pressure mode and slow
recent submissions retain the existing schedule. Newly arriving input
can still encounter a timer that was queued before the input arrived.

Compare the following on the same captured external display stream.

```sh
target/formal/replay 16667778 < "$TRACE"
target/formal/replay 16667778 --batch < "$TRACE"
```

The optional flag exercises the timing calculation. Replay omits the
live force and input exclusions and does not reconstruct reduced-effects
mode. It cannot establish how many additional commits would join a frame.
Use the latency probe with the matching KMS trace to check median and
p95 commit latency, prior pending flips, and late presentations before
enabling the experiment for regular use.

### Pointer motion experiment

Set `COSMIC_KMS_MOTION_OUTPUT=DP-5` for one fixed-refresh output. Leave
`COSMIC_KMS_BATCH_OUTPUT` unset to isolate this experiment. Pointer motion
within one Wayland surface near vblank can use up to half a refresh period
from the most recent motion event. Focus-follows-cursor keeps all-output
redraws. Pending focus changes on that path skip the experiment. Only
the selected output receives the experimental timing hint. The extra wait leaves at least 6 ms plus the largest of the
last five submission costs. Forced redraws, keyboard or scroll timestamps,
recovery margin, slow submissions, VRR and NVIDIA skip the extension.
Already queued timers keep their deadline.

`target/formal/replay 16667778 --motion < "$TRACE"` uses the recorded wait
as its baseline. It treats cursor plane changes as possible local motion
and estimates event age from the quarter-period cap. It counts additional
late submissions and submissions crossing the 1 ms reserve with recorded
costs held fixed. These estimates cannot predict actual pointer latency.
Compare live runs with similar cursor activity and report quiet periods
separately. Avoid comparing a moving cursor against a stationary baseline.

### Adaptive frame scheduling

The [adaptive scheduling experiment](adaptive-frames/README.md) tracks
light and expensive frames separately and tests bounded earlier starts.

### Updates after a display flip

The [post-flip experiment](early-submit/README.md) tests whether a second
update can join a scheduled redraw without changing its target refresh.

### Relative layer order

The [layer order experiment](layer-order/README.md) checks whether adding a
small overlay can preserve unchanged layers beneath it.

### Cursor-only submissions

The [cursor-only frame experiment](cursor-merge/README.md) compares a
resample before KMS submission with a single delayed sample during continued
pointer motion using isolated COSMIC and Smithay patches.

## Nested compositor benchmark

The [4K comparison](compositor-baseline/README.md) runs Weston kiosk and
COSMIC under the same headless GL host and reports per-process CPU, Xe
render activity and estimated submission timing.

## Fullscreen rendering

The [late fullscreen commit check](fullscreen/README.md) delays a synthetic
client and checks the transition to both native and smaller buffers.

## Adaptive power

From the repository root, run the adaptive profile model with TLC.

```sh
java -cp target/formal/tla2tools.jar tlc2.TLC -workers 1 -metadir target/formal/Adaptive verification/Adaptive
```

The model covers three initial profiles, manual overrides observed between
samples, plugging in, idle and high load, a busy core, low charge and events
without a CPU sample. It assumes successful profile changes. It checks the
decision rules independently of signal delivery and the daemon's sysfs writes.
The Python tests in `slop-settings` also exercise simulated UPower events.
