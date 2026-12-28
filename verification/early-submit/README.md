# Coalescing updates after a display flip

This opt-in experiment builds on the layer-order branch (v49). It leaves
the pending flip alone. When another redraw was requested behind that flip,
the compositor may wait a little longer before sampling the next scene.
A second client update can then join that frame. The target refresh stays
fixed. This creates no new redraw, idle timer or extra queued buffer.

Set `COSMIC_KMS_POST_FLIP_OUTPUT` to an output name to test it. Leave it
unset to use the baseline. Only a successful hardware presentation of a
simple composited frame qualifies. Direct scanout, overlays, fullscreen,
capture, mirroring, cross-GPU output, animations and variable refresh on
that frame disqualify it. Existing immediate starts, forced redraws and
detected input keep their scheduling. Input arriving after scheduling and
unexpectedly expensive rendering still need live testing.

The wait is capped at half a refresh interval. Reserve the peak submission
time of the last five frames, 6 ms and the existing recovery margin.
Skip small extensions below 250 microseconds. The trace field
`post_flip_ns` records only the added planned wait in nanoseconds.

## Checks

From the repository root with the release dependencies built and the same
Rust build environment as the cursor-merge checks, run

```sh
src=$(bash verification/early-submit/prepare.sh)
python3 verification/cursor-merge/check.py "$src"
python3 verification/layer-order/check.py "$src"
python3 verification/early-submit/replay.py "$src" /path/to/run
```

Each run directory holds a single output's timing CSV named `trace.txt`
and matching scene probe CSV files. Replay skips the first presentation of
each probe. It estimates eligibility from callback timing and plane flags.
It counts a possible join when a blocked commit arrives at least 0.5 ms
before the revised sample and the preceding frame was on time. For joins
it uses the greater of the two measured costs to estimate remaining slack.

Replay cannot reconstruct all input, force or queue state, GPU completion
or the cost of combining updates. Extensions count display frames, while
joins count probe updates. Compare actual client presentation latency,
missed refreshes and power on the same display before enabling by default.
