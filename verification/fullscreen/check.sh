#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
# Run only against an isolated display. No access to the user's desktop.
set -eu
binary=$(realpath "${1:?Pass the path to cosmic-comp}")
here=$(dirname "$(realpath "$0")")
unset WAYLAND_DISPLAY DISPLAY WAYLAND_SOCKET COSMIC_SESSION_SOCK NOTIFY_SOCKET
tmp=$(mktemp -d)
export XDG_RUNTIME_DIR="$tmp" LIBGL_ALWAYS_SOFTWARE=1 LP_NUM_THREADS=2
"${XVFB:-Xvfb}" -noreset -displayfd 3 -screen 0 1280x960x24 -nolisten tcp 3>"$tmp/display" &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" || true; rm -rf "$tmp"' EXIT
for i in {1..50}; do test -s "$tmp/display" && break; sleep .1; done
test -s "$tmp/display"
export DISPLAY=:$(cat "$tmp/display") TEST_DISPLAY=:$(cat "$tmp/display")
mkdir -m700 "$tmp"/{config,cache,data,state}
export XDG_CONFIG_HOME="$tmp/config" XDG_CACHE_HOME="$tmp/cache" XDG_DATA_HOME="$tmp/data" XDG_STATE_HOME="$tmp/state"
conf="$XDG_CONFIG_HOME/cosmic/com.system76.CosmicComp/v1"
mkdir -p "$conf"
echo true >"$conf/autotile"
export RUST_LOG=error
timeout -k 2 16 dbus-run-session -- "$binary" --no-xwayland "${PYTHON:-/usr/bin/python3}" "$here/late.py"
test -f "$tmp/passed"
