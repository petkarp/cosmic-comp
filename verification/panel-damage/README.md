# Selective panel redraw experiment

A small update behind a blurred panel normally damages its entire padded
rectangle. These paired patches let a stable horizontal effect reuse the
unchanged part of its last filtered texture. They are isolated from normal
builds. Apply them together to this COSMIC tree and Smithay at
`f97827540296ee82bba4b9b41df72f13a930aa0e`.

## Build

From the repository root with the usual COSMIC dependencies installed, run

```sh
cargo fetch --locked
source_dir=$(verification/panel-damage/prepare.sh)
cargo build --manifest-path "$source_dir/Cargo.toml" --offline --release
cargo test --manifest-path "$source_dir/Cargo.toml" --offline --release --lib
```

The script also accepts the path to a local Smithay Git checkout. It
creates a fresh source pair under `target/` and changes only the copied
manifest. Cargo updates the copied lockfile for the path dependency.

## Verify

Use a disposable nested Wayland session with an empty desktop, one unscaled
output and no other clients. Run the reference and candidate on the same
driver and resolution. Start each nested compositor with
`COSMIC_HALF_RES_BLUR=1` and use this client as its child

```sh
PANEL_TEST_NESTED=1 python3 verification/panel-damage/pixels.py
```

The client attaches a striped background, places a translucent 40-pixel panel
above it, then changes a 43 × 23 area at 20 positions and times. It hashes
each whole output via the image-copy protocol. Compare every frame against
the reference. Repeat with `FLAT=1` to isolate glass noise, `FULL=1` to force
full damage, or `NO_BLUR=1` as a negative control. Check the parent surface's
Wayland damage requests to verify the optimization actually ran.

## Limits

Smithay expands changed pixels once for the affected output and again for
the filter's input. The conservative 400-pixel horizontal margin covers the
supported three-level half-resolution filter. The height stays unchanged.
The final pass writes only the affected strip with a small sampling guard.
Background capture and intermediate passes still use full-size textures.
An additional temporary RGBA texture can cost up to 4 MiB per EGL context.

Old or missing buffers, changed geometry, duplicate effects and unsupported
transforms or filter configurations use the full capture path. The current
experiment targets simple single-region panels. Test complex occlusion,
fractional scale and native KMS before considering deployment.

## Nested results on Intel LNL

With a 3720 × 40 translucent panel on a 3840 × 2160 Weston headless GL
output, a local Chrome page moved a 24 × 24 square back and forth by 20
pixels every 50 ms. Chrome reported 44 × 24 updates at (8, 8). Sampling
the nested compositor's Intel render engine for five seconds per run,
starting three seconds after launch, produced the following results.

| Run | Build | Most common host damage | GPU busy |
| --- | --- | --- | --- |
| 1 | candidate | 860 × 190 | 2.814% |
| 2 | reference v41 | 3840 × 190 | 3.105% |
| 3 | reference v41 | 3840 × 190 | 2.301% |
| 4 | candidate | 860 × 190 | 2.019% |

The common rectangle shrank by 77.6%. This measures submitted damage.
Some frames still needed a full redraw. The small GPU sample cannot
establish energy savings.

All 60 selective redraw comparisons matched v41 byte for byte across
striped and flat 1080p scenes and striped 4K. A separate edge test matched
64 blurred frames across full and half resolution on GL and software.
