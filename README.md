# cosmic-comp
Compositor for the COSMIC desktop environment

## Live animation settings

Copy [the editable example](examples/animations) to
`~/.config/cosmic/com.system76.CosmicComp/v1/animations` (or use your
`XDG_CONFIG_HOME`). Save the file to reload. Use `()` to restore defaults.
Missing fields use defaults. An invalid edit keeps the last working settings.

For example, to speed up opening and switch to a simpler minimize effect, use

```ron
(window_open_ms: 85, open_curve: Smooth, minimize_style: Scale)
```

- Durations are in milliseconds and clamped to 1–2000. The tiled split
  fade ends by the resize deadline. `resize_ms` controls animated layout
  changes. Pointer resizing follows the divider directly.
- `open_curve` and `workspace_curve` accept `Smooth`, `EaseInOut`,
  `Spring` and `Linear`. Workspace settings apply to keyboard switches.
  Workspace Grid and touchpad gestures have separate motion controls.
- `live_resize` previews tiled dividers while clients redraw. Existing
  content is clipped at native size. The GPU samples three points near the
  window edge to fill uncovered pixels. Complex surfaces use the desktop
  theme color. Both fills are temporary
  until the app supplies its larger buffer. Set this to `false`
  to wait for the client before moving the divider.
- `reduce_motion` sets the configurable durations to 1 ms.
  `battery_saver` manually caps them at 120 ms. Both select Scale and
  leave the system power profile unchanged.
- The separate [window replacement](#tiled-window-replacement) setting
  controls the delay before a closing tile starts to expand its neighbors.

## Minimize animation

This build uses a Genie effect for tiled and floating windows. Minimize
takes 380 ms and restore takes 340 ms. The window bends toward the
rectangle reported by the dock on its display, or toward the bottom
center if no rectangle is available. Maximizing is a separate action.

For a startup override that forces the scale effect, set `COSMIC_MINIMIZE_ANIMATION=scale` in the
compositor's launch environment before logging in. Unset it to use the editable
setting. Environment changes take effect when the compositor starts.

The effect uses a snapshot of the window's own surfaces. Windows without
a compatible preview, including tab stacks, use the scale animation.
Fullscreen surfaces keep their existing transition.

## Tiled window replacement

When a tiled window closes, its neighbors briefly keep their sizes so a
new window can take its place. This avoids resizing twice when a profile
picker or splash screen hands off to the main window. The next new tiled
window in that workspace can reuse the slot, even from a different app.

Edit `~/.config/cosmic/com.system76.CosmicComp/v1/window_replacement`
to change the timing for future closes. The built-in defaults are

```ron
(
    default_ms: 150,
    rules: [
        (app_id: "google-chrome", title: "Google Chrome", delay_ms: 450),
    ],
)
```

Rules match the **closing** window in order. The first match wins.
App IDs ignore ASCII case. Titles match exactly, so the Chrome rule
also applies to any other Chrome window titled simply `Google Chrome`.
Omit `title` or use an empty string to cover an entire app. For example,
add `(app_id: "example-app", delay_ms: 600),` inside `rules`.
Delays are capped at 2000 ms. Use `(default_ms: 0, rules: [])` for
immediate reflow everywhere.

## Development

This project uses [just](https://github.com/casey/just) as a command runner.

### Available Commands

#### Building
- `just build-debug` - Compile with debug profile
- `just build-release` - Compile with release profile (default)
- `just build-vendored` - Compile release profile with vendored dependencies
    - Requires vendoring first, which can be done with `just vendor`

#### Code Quality
- `just check` - Run clippy linter with pedantic warnings

#### Installation
- `just install` - Install binary and configuration files
- `just install-bare-session` - Install with bare session files (wayland session, systemd units)
- `just uninstall` - Remove installed files
- `just uninstall-bare-session` - Remove installed files including bare session files

#### Cleanup
- `just clean` - Run `cargo clean`
- `just clean-dist` - Run `cargo clean` and remove vendored dependencies

#### Vendoring
- `just vendor` - Vendor dependencies locally and create vendor.tar
- `just vendor-extract` - Extract vendored dependencies from vendor.tar
