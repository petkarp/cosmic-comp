#!/usr/bin/env bash
# Build the experiment on top of the existing isolated panel-damage pair.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
source_dir=$(bash "$here/../panel-damage/prepare.sh" "$@")
for part in source smithay; do
    patch --batch --fuzz=0 -s -d "$source_dir/../$part" -p1 < "$here/$part.patch"
done
echo "$source_dir"
