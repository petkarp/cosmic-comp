#!/usr/bin/env bash
set -euo pipefail
export TIMINGS_RS="$(realpath "$1/src/backend/kms/surface/timings.rs")"
deps="${CARGO_TARGET_DIR:-target}/release/deps"
args=()
for crate in smithay tracing;do
    lib=$(ls -t "$deps"/lib"$crate"-*.rlib | sed -n '1p')
    args+=(--extern "$crate=$lib")
done
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
rustc --test --edition=2024 -Ctarget-cpu=native -Ldependency="$deps" "${args[@]}" "$(dirname "$0")/history.rs" -o "$tmp/history"
"$tmp/history"
