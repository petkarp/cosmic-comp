# Relative layer order and output damage

Smithay checks the absolute position of each visible element in the draw
list. Inserting a small layer can therefore invalidate every element behind
it, including a full-output background.

This experimental patch builds on the [cursor experiment](../cursor-merge/README.md).
On the first shifted index, it checks that the surviving elements still
appear in strictly increasing order of their old indices. The scan is
cached for that damage calculation. When order is preserved, an unchanged
element can use its own damage even after its index shifts. Geometry, alpha,
source, transform and effect checks still apply. Crossings or ambiguous old
instances keep the original index checks. Elements entering or leaving the
scene, exposure and buffer age still contribute damage.

## Reproduce

From the repository root with the usual dependencies available, run

```sh
src=$(verification/layer-order/prepare.sh)
python3 verification/layer-order/check.py "$src"
cargo test --manifest-path "$src/Cargo.toml" --offline --release --lib
cargo build --manifest-path "$src/Cargo.toml" --offline --release
```

Compare against the same source prepared with
`verification/cursor-merge/prepare.sh`. Keep the cursor experiment settings
identical. Use a disposable nested compositor on an unscaled output with
no other clients. Set `COSMIC_HALF_RES_BLUR=1` on both builds and run the
following as the nested compositor's child.

```sh
PANEL_TEST_NESTED=1 LAYER_ORDER=1 python3 verification/panel-damage/pixels.py
```

The client maps and destroys a 96 × 48 translucent overlay ten times,
alternating between a clear area and the edge of a translucent panel.
Compare all 20 whole-output hashes. Repeat with `NO_BLUR=1`. Inspect
`wl_surface.damage_buffer` on the parent surface to verify partial damage.
A full-buffer request from the parent EGL stack does not identify the area
the compositor actually shaded. Native presentation timestamps and power
measurements require separate runs.

For single-region glass on normal and vertically flipped outputs, the
paired compositor patch draws the same texture quad for each partial
rectangle and clips writes with the GL scissor. This keeps interpolation
of the noise coordinates consistent with a complete draw. The first
Smithay-only prototype changed some panel pixels by up to six channel
levels in a 1024 × 768 sample.

## Nested results

The paired build matched all 120 reference hashes. The overlay sequences
used 1024 × 768 and 3840 × 2160 with and without blur. Two additional
3840 × 2160 sequences exercised the original panel client with partial
and forced full damage. In the 4K plain overlay run, the candidate emitted
36 bounded 96 × 48 damage requests. The reference emitted no partial
requests. Both builds also emitted full and unbounded requests. Request
counts depend on timing and buffer age.

The separate Xvfb slow-client fullscreen check intermittently lost coverage
under concurrent compilation on both builds. Both also occasionally failed
the direction check when reversing an in-flight transition. After compilation,
the last two candidate repeats passed. These remain open timing issues.
