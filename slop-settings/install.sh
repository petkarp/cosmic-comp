#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
base="$HOME/.local/lib/cosmic-slop"
units="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
apps="$HOME/.local/share/applications"
mkdir -p "$base" "$units" "$apps" "$HOME/.local/bin"
install -m644 motion.py policy.py "$base/"
install -m755 settings.py "$base/"
ln -sfn "$base/settings.py" "$HOME/.local/bin/cosmic-slop-settings"
install -m644 cosmic-slop-power.service "$units/"
cat >"$apps/io.github.petkarp.CosmicSlop.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=COSMIC SLOP Settings
Comment=Adjust battery management, dock previews and window motion
Exec="$base/settings.py"
Icon=preferences-system
Categories=Settings;DesktopSettings;
Terminal=false
EOF
systemctl --user daemon-reload
