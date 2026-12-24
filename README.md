# cosmic-comp
Compositor for the COSMIC desktop environment

## Minimize animation

This build uses a Genie effect for tiled and floating windows. Minimize
takes 380 ms and restore takes 340 ms. The window bends toward the
rectangle reported by the dock on its display, or toward the bottom
center if no rectangle is available. Maximizing is a separate action.

To use the scale effect, set `COSMIC_MINIMIZE_ANIMATION=scale` in the
compositor's launch environment before logging in. Unset it to restore
Genie. Changes take effect when the compositor starts.

The effect uses a snapshot of the window's own surfaces. Windows without
a compatible preview, including tab stacks, use the scale animation.
Fullscreen surfaces keep their existing transition.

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
