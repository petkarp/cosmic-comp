# Nested 4K compositor comparison

Run from the repository root with Python 3, dbus-run-session, Intel Xe
fdinfo counters, Weston 13 with its GL, headless, Wayland and kiosk modules,
and a release COSMIC binary. The script defaults to the local extracted
Weston under target/round4/tools/usr. For a system installation on x86-64
Debian or Ubuntu use

```sh
python3 verification/compositor-baseline/run.py target/comparison --prefix /usr --cosmic target/release/cosmic-comp
python3 verification/compositor-baseline/report.py target/comparison
```

Choose a fresh output directory. Optional `--power` starts the dashboard's
read-only polkit meter. Platform power includes the entire running system.
Only complete samples inside each measurement window count. Keep background
work and the power profile consistent. Run without other workloads for
cleaner comparisons.

Each candidate runs alone under a fresh 3840 × 2160 Weston GL headless
host while the actual desktop remains active. A single fullscreen xdg-shell
client alternates immutable XRGB shared memory buffers at 15 updates per
second. It damages a centered 1024 × 48 strip, then the whole image, then
idles. The default order is Weston, COSMIC, COSMIC, Weston. Each active
phase has eight warmup updates followed by 90 timed commits. The client
waits for feedback before starting its next update. Compare achieved rate
as well as scheduled rate.

CPU is a percentage of one core. Xe is the sum of render engine busy
fractions for the nested compositor's own DRM clients. Neither includes
the parent host or the test application. Idle zeroes are bounded by counter
resolution. The private host log includes only synthetic Wayland traffic.

Host times estimate client commit to observation of the nested compositor's
buffer submission in the parent server log. The collector timestamps lines
using the monotonic clock, so dispatch and pipe scheduling contribute noise.
COSMIC Winit sends presentation feedback just after swap and also submits
unrelated buffers. Match a unique damaged host commit within 5 ms of its
feedback timestamp. Weston reports later, so require a unique damaged host
commit between client submission and feedback plus 1 ms. Check the match
counts. Neither feedback nor log timing measures GPU completion or physical
presentation. Different nested backend policies and the host's synthetic
clock prevent extrapolation to native KMS or input-to-photon latency.

## Local v53 example

Two trials per candidate, 180 updates per active phase. The measured
submission times below are estimates in milliseconds. Both candidates
matched all 360 updates on the Intel Lunar Lake GPU.

| Workload | Compositor | CPU % | Xe render % | Host submissions/s | Median ms | P95 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Idle | Weston kiosk | 0.00 | 0.00 | 0.0 | — | — |
| Idle | COSMIC Winit | 2.50 | 0.59 | 39.3 | — | — |
| Strip | Weston kiosk | 1.42 | 0.19 | 15.1 | 19.22 | 19.84 |
| Strip | COSMIC Winit | 4.02 | 0.59 | 39.5 | 38.07 | 49.46 |
| Full | Weston kiosk | 8.38 | 3.13 | 15.1 | 23.97 | 25.71 |
| Full | COSMIC Winit | 9.69 | 5.24 | 39.4 | 38.80 | 49.74 |

The nested Winit event pump repeatedly schedules renders and submits
even without damage. Native COSMIC uses a different KMS backend. Both
COSMIC runs logged an initial EGL surface query error and then completed
all phases. This run collected no power readings.

## Native activity

Use `python3 verification/compositor-baseline/live.py --seconds 10` for a
passive sample of compositor CPU, Xe render utilization and per-thread
scheduler statistics. Slices count scheduling intervals, not frames.
The Xe sample covers DRM clients present at the start of the interval.

For a diagnostic login with `COSMIC_KMS_TRACE=1` and `COSMIC_KMS_SOURCES`
unset, inspect only this compositor's files with

```sh
pid=$(pgrep -u "$UID" -xo cosmic-comp)
python3 verification/compositor-baseline/work.py "$XDG_RUNTIME_DIR"/cosmic-kms-"$pid"-*.csv
```

Per-output counters accumulate through the last recorded presentation.
Redraw calls count render-thread queue requests after upstream coalescing.
Attempts include empty or failed renders. Empty frames are KMS EmptyFrame
results, and their wall time spans render start to queue return, including
waits. Nothing gets written during an entirely empty interval until the next
presentation. Lost trace rows indicate logging backpressure, not missed vsync.
The active seat is shared between outputs. Its hide reason is 0 for none,
1 for idle, 2 for typing and 3 for touch. The image-hidden flag separately
reports an invisible cursor image. Neither field proves hardware visibility.
Fullscreen is sampled per output, not per application.
