# COSMIC SLOP Settings

Run `./install.sh` as your desktop user. Launch **COSMIC SLOP Settings** or
`~/.local/bin/cosmic-slop-settings`. The app uses system Python 3, PyGObject,
GTK 4 and libadwaita 1.5. Installation registers a user service but leaves
activation to the Power switch. To stop automatic switching from a terminal,
run `systemctl --user disable --now cosmic-slop-power.service`.

## Power

The controller is designed for a single laptop battery, System76 Power,
systemd and logind. It listens for UPower source changes and logind
resume events. While plugged in it skips CPU sampling and checks the supply
every two minutes in case an event was missed. On battery it reads CPU
counters every ten seconds. Two consecutive samples with either 55% total
utilization or a busy logical CPU select Balanced. The busiest CPU may
change between samples. Set the single-core threshold in Power (default
90%, range 60–100%, stored in `core_percent`). Six samples at 25% aggregate
or below with no busy core return to Battery. At or below the configured
charge threshold (default 25%), Battery takes priority. A manual profile
change pauses automation until AC reconnects. Reconnecting AC or stopping
the controller restores the previous profile unless overridden. The controller
attempts to restore display and keyboard brightness after profile changes.
Profile checks reuse a D-Bus connection to the System76 daemon. Only profile
changes invoke the System76 CLI. The controller leaves Intel watt limits and
charging thresholds to the platform. A warning identifies the first Intel
policy whose maximum is below its reported hardware limit during managed
Balanced or Performance operation. It leaves external limits alone.

## Dock and animations

Window peek needs the patched cosmic-app-list. Hover over the thumbnail
to show a single larger, input-transparent snapshot on the dock output.
The delay is read on each thumbnail entry from
`$XDG_CONFIG_HOME/cosmic-slop/peek_ms` (350 by default, zero disables peek).
The power threshold lives alongside it in `low_percent`.

Animations require the patched compositor. Apply writes the existing
`cosmic/com.system76.CosmicComp/v1/animations` record under the configuration
directory and keeps the previous version in `animations.slop-backup`.
The editor handles flat records with line comments and refuses unfamiliar
fields. The configuration directory defaults to `~/.config`.

Run `/usr/bin/python3 -m unittest` in this directory for isolated policy
and configuration tests.
