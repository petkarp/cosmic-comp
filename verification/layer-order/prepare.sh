#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
src=$(bash "$here/../cursor-merge/prepare.sh" "$@")
patch --batch --fuzz=0 -s -d "$src/../smithay" -p1 < "$here/smithay.patch"
patch --batch --fuzz=0 -s -d "$src" -p1 < "$here/source.patch"
echo "$src"
