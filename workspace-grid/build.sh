#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
rev=2d649141055844da53d8f76fe82b5bdf44b4517f
mkdir -p "$root/target/grid"
export CARGO_TARGET_DIR="$root/target/grid"
src=$(mktemp -d "$CARGO_TARGET_DIR/source.XXXXXXXX")
git -C "$src" init -q
git -C "$src" fetch -q --depth=1 https://github.com/pop-os/cosmic-workspaces-epoch "$rev"
git -C "$src" checkout -q --detach "$rev"
git -C "$src" apply "$here/overview.patch"
cp "$here/grid.rs" "$here/layout.rs" "$here/flight.rs" "$src/src/view/"
# Keep the patched Wayland client private to this build. The libcosmic
# revision pins iced through its submodule, as in the upstream Cargo.lock.
librev=be7937d5c2495d002311709d0e68c3f8f845265a
lib=$(mktemp -d "$CARGO_TARGET_DIR/libcosmic.XXXXXXXX")
git -C "$lib" init -q
git -C "$lib" fetch -q --depth=1 https://github.com/pop-os/libcosmic "$librev"
git -C "$lib" checkout -q --detach "$librev"
git -C "$lib" submodule update --init --depth=1 -- iced cosmic-icons
git -C "$lib/iced" apply "$here/iced.patch"
mkdir -p "$lib/.cargo"
cp "$here/paths.toml" "$lib/.cargo/paths.toml"
cargo rustc --config "$lib/.cargo/paths.toml" --manifest-path "$src/Cargo.toml" --locked --release -- --remap-path-prefix="$src"=.
install -m755 "$CARGO_TARGET_DIR/release/cosmic-workspaces" "$CARGO_TARGET_DIR/cosmic-workspace-grid"
echo "Built $CARGO_TARGET_DIR/cosmic-workspace-grid"
