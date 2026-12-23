#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
out=../target/dashboard
mkdir -p "$out"
protocols=$(pkg-config --variable=pkgdatadir wayland-protocols)
generate() {
    wayland-scanner client-header "$1" "$out/$2.h"
    wayland-scanner private-code "$1" "$out/$2.c"
}
generate wlr-layer-shell-unstable-v1.xml layer
generate "$protocols/stable/xdg-shell/xdg-shell.xml" xdg
generate "$protocols/stable/presentation-time/presentation-time.xml" present
cc -std=c11 -O2 -Wall -Wextra -Wno-unused-parameter -I"$out" probe.c "$out"/{layer,xdg,present}.c $(pkg-config --cflags --libs wayland-client) -o "$out/probe"
