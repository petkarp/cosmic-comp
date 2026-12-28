# Cursor-only frame experiment

When Smithay has no pending flip, `queue_frame` submits to KMS immediately.
A later frame queued behind a submitted flip waits for completion. This
experiment gives an unsubmitted cursor move one more chance to include
client updates before the same refresh.

The paired patches build on the [panel damage experiment](../panel-damage/README.md).
They leave the regular build and shared Cargo checkout alone.

## Build and test

Run from the repository root with the usual COSMIC dependencies and the
pinned Smithay checkout in Cargo's cache. The timer harness uses release
dependencies in `target/release/deps`.

```sh
src=$(verification/cursor-merge/prepare.sh)
export CARGO_TARGET_DIR="$PWD/target"
export RUSTFLAGS="-C target-cpu=native"
cargo test --manifest-path "$src/Cargo.toml" --offline --release --lib
cargo build --manifest-path "$src/Cargo.toml" --offline --release
python3 verification/cursor-merge/check.py "$src"
"$src/cursor-check/replay" "$PROBE" < "$TRACE"
```

The harness extracts the scheduling code from the prepared source and
simulates a cursor move with real calloop timers. It exercises coalescing
and forced replacement. The hardware plane check needs a real KMS session.

Replay accepts a single fixed-refresh output trace covering the probe run,
with hardware timestamps, no dropped records and client attribution off.
It uses the original presentation schedule and recorded costs. It counts
a possible join when a blocked commit arrived at least 0.5 ms before the
retry. A tight join would leave less than 1 ms after replaying that app
frame's recorded dispatch and submission cost. Traces cannot prove cursor
framebuffer identity, timer eligibility, or whether the app buffer was
ready. First-pass elapsed time is wall time, including possible waits.
Only live measurements can establish a change in latency or energy.

## Live comparison

Leave `COSMIC_KMS_BATCH_OUTPUT` and `COSMIC_KMS_SOURCES` unset. Enable
`COSMIC_KMS_TRACE=1` for diagnostics. Choose one mode in the launcher.

* For v47 retries, set `COSMIC_KMS_CURSOR_MERGE_OUTPUT=DP-5` and leave
  `COSMIC_KMS_MOTION_OUTPUT` unset.
* For v48, set both variables to the same output name, such as `DP-5`.
* Unset both variables to disable both experiments.

Only a partial cursor update reusing the current framebuffer can be
discarded. The compositor checks that no primary or overlay plane changes,
feedback collection, capture, or kernel submission would be interrupted.
It skips VRR, fullscreen, mirroring, cross-GPU rendering, active animations,
postprocessing, slow or recovering outputs and forced redraws.

The second pass targets the original refresh. Its timer leaves 6 ms plus
the largest submission cost of the last five presentations. The first
pass must take at most 0.75 ms and leave at least 1 ms before the retry.
The retry cannot defer itself. New redraws join its timer. Forced redraws
can replace it, and display suspension cancels it.

In v48, a cheap, successfully submitted cursor move gives the scheduler
one opportunity to go straight to the later sample. This requires an idle
queue near the next vblank and local motion less than half a refresh old.
Forced redraws, keyboard or scroll input, and stale motion bypass prediction.
A predicted frame cannot retry. If application work arrives unexpectedly,
it may have less time to finish before presentation.

Replay uses cursor plane changes as a proxy for fresh motion. Overlapping
first-pass time estimates the opportunity to skip work. It does not measure
power savings or guarantee that those frames would qualify on hardware.

The trace column `cursor_predicted` flags a predicted single pass.
`cursor_pass_ns` records the elapsed first-pass
time for a presented retry. Canceled or empty retries produce no separate
presentation record. Compare that cost, cursor activity, primary damage,
late presentations, and probe median and p95 against a matched baseline.
Use the same window, location, and workload for both runs.
