# Adaptive frame scheduling experiment

This isolated build extends the [layer order experiment](../layer-order/README.md).
Set `COSMIC_KMS_ADAPTIVE_OUTPUT=DP-5` for one output. Omit it for baseline
behavior. Keep the two cursor options unchanged in a comparison.

The renderer learns two moving averages per output from presented frames.
The expensive category covers blur capture, animation, or new primary damage
totaling at least a quarter of the mode area. Damage here is the sum of
rectangle areas, which can include overlap and buffer repairs. A reused
primary commit does not count again. The cost runs from acquiring the
renderer through submission. It cannot measure GPU completion directly.

When the expensive average exceeds the lightweight average by at least
1/32 of a refresh period, or a recovery allowance remains, the scheduler
reserves half the expensive cost (at most 1.5 ms) on top of the existing
3 ms base. Missed expensive frames increase the recovery allowance by
1/32 of a period up to 1/12. Each on-time expensive frame removes 1/128.
Existing scheduling headroom counts toward this reserve. After twelve
refresh periods without expensive work, the adjustment stops until the
next expensive sample. Mode and VRR changes clear history.

A draw can start at most 10% of one period or 2 ms earlier, whichever is
smaller. The target stays fixed. Forced redraws, keyboard/scroll requests,
predicted cursor samples, mirrored outputs, VRR and NVIDIA retain their
normal scheduling. A first pass can still qualify for the cursor retry.
Fullscreen and direct scanout do not train the averages. A prior estimate
can still apply briefly when entering fullscreen.

## Checks

From the repository root with native dependencies available to the linker,
use the same Cargo target directory for the build and harnesses.

```sh
export CARGO_TARGET_DIR="$PWD/target"
export RUSTFLAGS="-C target-cpu=native"
src=$(verification/adaptive-frames/prepare.sh)
cargo build --manifest-path "$src/Cargo.toml" --offline --release
cargo test --manifest-path "$src/Cargo.toml" --offline --release --lib
verification/adaptive-frames/history.sh "$src"
python3 verification/cursor-merge/check.py "$src"
python3 verification/adaptive-frames/replay.py "$src" "$PROBE" "$TRACE"
```

Replay accepts paired 3840 × 2160 fixed-refresh probe and timing files.
It runs the actual forecast function against recorded waits, ignoring
predicted cursor and retry timers. It assumes unchanged costs and frame
order. It cannot recover every scheduling guard, unknown client commits,
or whether rendering earlier would change the scene. The risk check counts
probe commits between the estimated new start and the old start.

For one 60 Hz v49 run, 60 of 1,043 frames qualified, with no measured
probe commits crossed. The single late frame would start 524 µs earlier,
leaving an estimated 257 µs before refresh at submission. This is a timing
estimate only. The physical display can still miss its deadline.
