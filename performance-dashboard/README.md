# COSMIC Performance

A local GTK 4 monitor for this ThinkPad's Intel Xe and COSMIC Wayland session.
Launch **COSMIC Performance** from the app library or run
`~/.local/bin/cosmic-performance`. Closing the window stops the probe and
energy reader. There is no background service or telemetry upload.

## Reading the dashboard

- Each display tile measures presentation feedback for a nearly invisible
  one-pixel Wayland surface. A late interval exceeds 1.5 refresh periods.
  The worst interval and late count cover the most recent probe report.
  This measures desktop pacing. It cannot measure a game's FPS or Meet's
  transmitted FPS. Turn **Display probe** off when measuring idle power.
  The probe forces redraws and can interfere with direct scanout.
- Charts retain up to 60 samples at approximately one-second intervals.
  CPU load covers all cores. The frequency is the fastest sampled core.
  Package thermal events show the largest counter increase across CPUs in
  the last sample, since package notifications can appear on multiple CPUs.
- **Enable watts** requests local authentication via polkit. A fixed Python
  reader opens the Intel package and PSys energy files read-only, drops
  privileges, and sends one-second averages through a pipe. **Disable watts**
  closes it. Missing or inactive counters display a dash. Platform power
  overlaps package power and is an estimate, not wall power.
- GPU and video engine estimates use differences in Intel Xe render and
  codec cycles across visible clients belonging to your user, deduplicated
  by DRM client. Clients are rediscovered every ten seconds. These values
  can omit work from inaccessible clients and combine multiple engines.
  The compositor percentage is the subset of render activity attributed to
  `cosmic-comp` by process name. It is included in the total. The CSV column
  is `compositor_gpu_pct`. Codec activity includes both encoding and decoding.
- Camera input shows the negotiated format of the first active PipeWire
  V4L2 source, checked about every five seconds. No camera frames or audio
  are opened. Actual resolution sent to other callers may differ.

## Install from source

Run `./performance-dashboard/install.sh` from the repository root.
Build dependencies include a C compiler, pkg-config, wayland-scanner,
wayland-protocols and libwayland-client development files. The included
wlr-layer-shell XML retains its original license. Runtime dependencies are
Python 3 with PyGObject, GTK 4 and Cairo bindings, pw-dump for camera status
and pkexec for optional energy readings. The install is per user and does
not change compositor or power settings.

Run `cd performance-dashboard && /usr/bin/python3 -m unittest` for the
counter, camera and energy-reader tests.

## Battery recording

The display probe starts off on both AC and battery. **Check FPS for 15 s** runs a short test,
stops requesting frames and shows each display’s mean reported FPS,
total late intervals and worst frame interval. Use
the switch for continuous monitoring. Switching off ends a check early.

The display probe pauses on battery by default. You can manually enable it
until reconnecting power, when the previous AC preference returns. On battery
the dashboard discovers GPU clients every 30 seconds and checks camera
metadata every 15 seconds. The charts still update once per second.

**Record CSV** saves a private local file in
`~/.local/state/cosmic-performance/` (or under `$XDG_STATE_HOME`).
Hover over the summary for the path. **Stop recording** or close the window
to finish. Battery discharge uses BAT0 directly and requires no authentication.
Optional Intel readings appear in separate columns. The three power readings
overlap and should never be summed.

With **Enable watts** active, the CSV includes separate `package_J` and
`platform_J` totals. Each sums complete Intel counter intervals inside the
recording, excluding missing or invalid readings. The corresponding
`package_s` and `platform_s` columns give the time covered. A blank
energy value means no complete reading is available. The live summary
prefers battery discharge when available, then platform, then package.

Battery joules integrate successive discharge power readings using elapsed
time and the trapezoidal rule. The average covers valid discharge intervals
only. Gaps over three seconds, unavailable readings and AC transitions are
excluded. One Wh equals 3600 J. The remaining Wh column comes directly from
the battery gauge, which can update in coarse steps.

## Fixed-refresh latency diagnosis

Run the compositor with `COSMIC_KMS_TRACE=1` for a diagnostic session.
It creates private files named `cosmic-kms-PID-OUTPUT-TIME.csv` in
`$XDG_RUNTIME_DIR`. The output thread sends timestamps to a bounded queue.
Each writer stops after 36,000 presented frames. The dropped column counts
samples the writer could not keep up with. No window names or inputs are saved.

Build the probe and run it using the actual output name. For example, from
the repository root on DP-5, with the continuous display probe turned off.

```sh
performance-dashboard/build.sh
timeout 35 target/dashboard/probe --latency DP-5 > target/dashboard/dp5.csv
python3 performance-dashboard/latency.py target/dashboard/dp5.csv
```

Append the matching trace file as a second argument to the Python command to
join presentations by DRM sequence and monotonic presentation time. The probe
varies the submission phase and idle interval for 192 updates after one warmup.
It measures client commit to presentation. Physical input, application work
before commit and panel response are outside its scope.

The analysis distinguishes an update taking more than one refresh from a
frame missing the compositor's predicted target. Stage counts show where the
first available refresh fell in the CPU timeline. A completed queue call does
not prove GPU work had finished. The explicit wait measures only the primary
plane fence before queueing. Postprocessing waits are included in draw time.

For fixed refresh, an early callback can cause older builds to predict the
timestamp of the preceding presentation. The analyzer counts these stale
targets separately and compares against the following refresh when adjacent
hardware records confirm the timestamp and no trace records were dropped.

V11 also records capture preparation end, render_frame start, input element
and pending capture counts, overlay count, primary damage, and blur captures.
Damage pixels sum the newest primary plane rectangles reported by Smithay.
Overlapping rectangles can count twice. The sum excludes overlay planes and
does not measure GPU fragment count. Direct scanout, unknown damage and
unchanged primary buffers share one group. Blur time covers successful
framebuffer captures within render_frame and includes CPU submission and
any blocking waits. It is already part of render time. The analyzer groups
matched draws by damage and blur independently. A one-pixel client commit
can coincide with other desktop updates.

### Optional half-resolution blur

Set `COSMIC_HALF_RES_BLUR=1` in the compositor's launch environment to test
half-resolution capture for blur filters with at least three pass pairs.
The compositor skips the outer downsample and upsample pair and retains
the original capture margin. Fine patterns can look different near edges.
Leave the variable unset to use full-resolution capture. Restart the
compositor session to apply a change.

To compare runs, enable `COSMIC_KMS_TRACE=1` in both sessions and compare
frames with similar damage and the same blur count on the same display.

## Repeatable presentation benchmark

Run from the repository root with other FPS probes closed and fixed refresh
enabled. Keep the display modes, power profile and application workload the
same across runs. Use a new output directory for each run.

```sh
bash performance-dashboard/build.sh
python3 performance-dashboard/benchmark.py target/dashboard/run-01
```

The first 15 seconds measure simultaneous one-pixel redraws on all outputs.
The report gives presentation FPS, p95 and worst frame intervals, and the
number of intervals over 1.5 refresh periods. A long interval can span
multiple missed refreshes. CPU is expressed relative to one core. Xe render
usage sums the compositor's reported render engine clients. The next phase
samples 192 commits per display separately at varied phases after idle gaps.
These measure client commit to presentation. Application rendering time and
physical keyboard, mouse and panel delays are outside the measurement.

## Hardware plane experiment

Launch COSMIC with `COSMIC_FULLSCREEN_OVERLAYS=1` to allow extra overlay
tests on layered fullscreen frames when local rendering, fixed refresh and
frame budget permit. Animations, pending capture, filtering and mirroring
keep the fullscreen skip rule. The device's existing scanout restrictions
still apply. Unset the variable to keep the default fullscreen policy.

For a separate passive measurement, enable `COSMIC_KMS_TRACE=1` at login.
Leave the display probe off during fullscreen playback because its surface
can change the plane assignment. Select the current compositor's CSV files.

```sh
python3 performance-dashboard/planes.py "$XDG_RUNTIME_DIR"/cosmic-kms-"$(pgrep -u "$(id -u)" -xo cosmic-comp)"-*.csv
```

Each trace stops after 36,000 recorded presentations. The counts distinguish
direct primary buffers, permission to try overlays and actual overlay use.
A frame can use both primary and overlay planes. Postprocessed frames are
excluded because their primary buffer can contain a composited image.
