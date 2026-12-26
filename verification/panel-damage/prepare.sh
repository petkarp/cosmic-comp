#!/usr/bin/env bash
# Prepare an isolated source pair. Never modify a shared Cargo checkout.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
cd "$here/../.."
pin=f97827540296ee82bba4b9b41df72f13a930aa0e
cache=${CARGO_HOME:-$HOME/.cargo}
checkout=("$cache"/git/checkouts/smithay-*/f978275)
repo=${1:-${checkout[0]}}
if [[ $(git -C "$repo" rev-parse HEAD) != "$pin" ]]; then
    echo "Expected a Smithay checkout at $pin. Pass its path as the first argument." >&2
    exit 1
fi
mkdir -p target
dest=$(mktemp -d "$PWD/target/panel-damage.XXXXXXXX")
mkdir "$dest"/{smithay,source}
git -C "$repo" archive "$pin" | tar -x -C "$dest/smithay"
cp -a Cargo.{toml,lock} build.rs src cosmic-comp-{config,ipc} resources data i18n.toml "$dest/source/"
patch --batch --fuzz=0 -s -d "$dest/smithay" -p1 < "$here/smithay.patch"
patch --batch --fuzz=0 -s -d "$dest/source" -p1 < "$here/cosmic-comp.patch"
sed -i '/^smithay = { git = .*rev = "f978275" }$/csmithay = { path = "../smithay" }' "$dest/source/Cargo.toml"
grep -Fqx 'smithay = { path = "../smithay" }' "$dest/source/Cargo.toml"
echo "$dest/source"
