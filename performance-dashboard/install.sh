#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
./build.sh
dst="$HOME/.local/lib/cosmic-performance"
mkdir -p "$dst" "$HOME/.local/bin" "$HOME/.local/share/applications"
install -m 644 history.py attribution.py energy.py metrics.py power.py "$dst/"
install -m 755 dashboard.py ../target/dashboard/probe "$dst/"
ln -sfn "$dst/dashboard.py" "$HOME/.local/bin/cosmic-performance"
cat > "$HOME/.local/share/applications/io.github.petkarp.CosmicPerformance.desktop" <<DESKTOP
[Desktop Entry]
Name=COSMIC Performance
Comment=Monitor display pacing, power, camera and Intel GPU activity
Exec="$dst/dashboard.py"
Icon=utilities-system-monitor
Type=Application
Categories=System;Monitor;
Terminal=false
DESKTOP
