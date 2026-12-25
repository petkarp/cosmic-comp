# Workspace Grid

Workspace Grid is a standalone COSMIC app based on
[cosmic-workspaces-epoch 1.12.0](https://github.com/pop-os/cosmic-workspaces-epoch/tree/2d649141055844da53d8f76fe82b5bdf44b4517f).
It uses the same workspace and window protocols as the stock overview. It
runs under a separate application ID and leaves the standard launcher,
keyboard shortcuts and compositor untouched.

## Use

Launch **Workspace Grid** from the app library. Each display shows a grid of its
own workspaces. Drag a window by its preview onto a workspace, including an
empty one. Click a window to focus it, or click a workspace name to switch.
Press **Tab** to switch between the grid and the single-workspace view.
Press **Esc** to close the overview.

Each card scales the desktop layout to fit. Window names and close buttons
overlay the previews without taking layout space. On compositors supporting
Wayland alpha modification, controls and borders fade in as previews settle
and fade out during the return animation. Inactive workspace previews fade
in place. After the opening animation, inactive workspaces refresh changed
window previews at most eight times per second. Active previews follow
window updates. A translucent black layer dims the wallpaper by 25%. Hover over
a preview to reveal its close button. Desktop slots grow by up to 1.5%
on hover, capped at eight pixels to protect neighboring previews.

If coordinates are missing or the slots would be too small to use, the grid
falls back to compact rows.

By default, minimized windows are excluded from previews, counts and window
captures in both views. Restore them from the dock. When a visible tile
changes size, its preview follows the new layout over 140 ms.

To include minimized windows, set the following file to `true`. Grid reads
it each time you open the overview. Set it to `false` to hide them again.

```sh
dir="${XDG_CONFIG_HOME:-$HOME/.config}/cosmic/io.github.petkarp.WorkspaceGrid/v1"
mkdir -p "$dir"
echo true > "$dir/show_minimized"
```

The grid requests window previews for all workspaces while open. It skips
the desktop thumbnails used by the single-workspace sidebar. Closing the
overview stops the capture sessions.

## Build and install

Use the upstream Rust and native build dependencies. Run these commands
from the repository root. The build downloads the pinned source into
fresh directories under `target/grid`, applies the overview and iced
patches and copies in the three view modules. The Cargo overrides are
local to the grid build. This does not rebuild cosmic-comp.

```sh
workspace-grid/build.sh
install -Dm755 target/grid/cosmic-workspace-grid ~/.local/bin/cosmic-workspace-grid
install -Dm644 workspace-grid/io.github.petkarp.WorkspaceGrid.desktop \
  ~/.local/share/applications/io.github.petkarp.WorkspaceGrid.desktop
```

The desktop entry expects `~/.local/bin` in the session PATH. To uninstall,
remove those two installed files. The resident app exits at logout.

The upstream app and this modification are licensed under GPL-3.0-only.

## Opening transition

Previews on the active workspace move from their output-local window
geometry to their assigned slots over 200 ms. Each monitor starts on
its first available preview. The app moves Wayland subsurfaces and
updates their viewport sizes using the existing capture buffers.
One moving preview per output requests Wayland frame callbacks for
the group. The app commits preview geometry without requesting a
full UI redraw for each step. A short-lived fallback checks for a
missing callback after one refresh interval of the output’s current mode.
It uses 60 Hz if the mode has no usable refresh rate. Callbacks arriving
within two thirds of an interval after a step are rearmed to avoid bunching
updates together. Other UI events can still
cause redraws. The grid delays the second capture of each window by
200 ms after its first image arrives, then resumes live updates.
Pressing Esc or the shortcut again returns active previews to their window
positions over 180 ms. Reopening during that transition cancels the pending
close. Selecting a different workspace or a window still switches immediately.
Closing the grid cancels the capture session.
Dragging uses the final grid layout. Previews without known geometry
appear directly in the grid.

For a new instance, `cosmic-workspace-grid --background` initializes the
app without showing the grid. Window capture remains off until the grid
opens. With an existing instance the launcher toggles visibility.
