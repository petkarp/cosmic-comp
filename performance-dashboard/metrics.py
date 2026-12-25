# SPDX-License-Identifier: GPL-3.0-only
"""Read-only, user-session metrics for Intel Xe and COSMIC."""
import json
import os
import subprocess
import time
from pathlib import Path


def read(path):
    try:
        return int(path.read_text())
    except (OSError, ValueError):
        return None


def named(root, glob, field, name):
    for p in Path(root).glob(glob):
        try:
            if (p / field).read_text().strip() == name:
                return p
        except OSError:
            pass
    return Path('/nonexistent')


def camera():
    """Only keep format metadata for the active physical video source."""
    try:
        nodes = json.loads(subprocess.check_output(
            ['pw-dump'], stderr=subprocess.DEVNULL, timeout=2))
        for node in nodes:
            info = node.get('info') or {}
            props = info.get('props', {})
            if info.get('state') != 'running' or props.get('media.class') != 'Video/Source':
                continue
            if 'v4l2' not in str(props.get('device.api', '')) and not props.get('api.v4l2.path'):
                continue
            for fmt in info.get('params', {}).get('Format', []):
                size, rate = fmt.get('size', {}), fmt.get('framerate', {})
                if size and rate.get('denom'):
                    return f"{size['width']} × {size['height']}  ·  {rate['num']/rate['denom']:g} fps"
        return 'Inactive'
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError):
        return 'Unavailable'


def throttle_totals(paths):
    # Package notifications can appear on several CPUs. Keep separate counters.
    return {p: v for p in paths if (v := read(p)) is not None}


def throttle_delta(old, new):
    deltas = [v - old[p] for p, v in new.items() if p in old and v >= old[p]]
    return max(deltas, default=None)


def ticks():
    c = list(map(int, Path('/proc/stat').read_text().splitlines()[0].split()[1:9]))
    return sum(c), sum(c[3:5])


def gpu_files():
    clients = {}
    for p in Path('/proc').glob('[0-9]*'):
        try:
            if p.stat().st_uid != os.getuid():
                continue
            for fd in (p / 'fd').iterdir():
                try:
                    if not os.readlink(fd).startswith('/dev/dri/'):
                        continue
                    info = p / 'fdinfo' / fd.name
                    fields = dict(line.split(':', 1) for line in info.read_text().splitlines() if ':' in line)
                    if fields.get('drm-driver', '').strip() == 'xe':
                        clients[(fields.get('drm-pdev'), fields['drm-client-id'])] = info
                except (OSError, KeyError):
                    continue
        except OSError:
            continue
    return clients


def compositor_clients(files):
    """Select COSMIC render clients during discovery, outside the sampling loop."""
    clients = set()
    for key, path in files.items():
        try:
            if (path.parents[1] / 'comm').read_text().strip() == 'cosmic-comp':
                clients.add(key)
        except OSError:
            continue
    return clients


def cycles(files):
    result = {}
    for key, path in files.items():
        try:
            data = dict(line.split(':', 1) for line in path.read_text().splitlines() if ':' in line)
            if data.get('drm-client-id') != key[1]:
                continue
            for engine in ('rcs', 'vcs'):
                if 'drm-cycles-' + engine in data:
                    result[key, engine] = (int(data['drm-cycles-' + engine]),
                                           int(data['drm-total-cycles-' + engine]))
        except (OSError, ValueError, KeyError):
            continue
    return result


def utilization(prev, cur, engine):
    usage = []
    for key, (busy, total) in cur.items():
        if key[1] == engine and key in prev:
            b, t = prev[key]
            if total > t and busy >= b:
                usage.append(100 * (busy - b) / (total - t))
    return sum(usage) if usage else None


class Sensors:
    def __init__(self):
        self.temp = named('/sys/class/thermal', 'thermal_zone*', 'type', 'x86_pkg_temp') / 'temp'
        self.fan = named('/sys/class/hwmon', 'hwmon*', 'name', 'thinkpad') / 'fan1_input'
        self.freqs = list(Path('/sys/devices/system/cpu/cpufreq').glob('policy*/scaling_cur_freq'))
        self.gt = next(Path('/sys/class/drm').glob('card*/device/tile0/gt0/freq0'), Path('/nonexistent'))
        self.paths = list(Path('/sys/devices/system/cpu').glob('cpu*/thermal_throttle/package_throttle_count'))
        self.previous = throttle_totals(self.paths)
        self.total, self.idle = ticks()
        self.files = {}
        self.compositor = set()
        self.last = {}
        self.refresh = 0

    def sample(self, on_battery=False):
        now = time.monotonic()
        if now >= self.refresh:
            self.files = gpu_files()
            self.compositor = compositor_clients(self.files)
            self.refresh = now + (30 if on_battery else 10)
        gpu = cycles(self.files)
        comp = {key: value for key, value in gpu.items() if key[0] in self.compositor}
        counts = throttle_totals(self.paths)
        total, idle = ticks()
        cpu = 100 * (1 - (idle - self.idle) / max(total - self.total, 1))
        mhz = [v / 1000 for p in self.freqs if (v := read(p)) is not None]
        temp = read(self.temp)
        result = dict(cpu=cpu, clock=max(mhz, default=None), fan=read(self.fan),
                      temp=temp / 1000 if temp is not None else None,
                      throttle=throttle_delta(self.previous, counts),
                      gpu=utilization(self.last, gpu, 'rcs'),
                      compositor_gpu=utilization(self.last, comp, 'rcs'),
                      video=utilization(self.last, gpu, 'vcs'),
                      gpu_clock=read(self.gt / 'act_freq'),
                      gpu_throttle=read(self.gt / 'throttle/status'))
        self.previous, self.total, self.idle, self.last = counts, total, idle, gpu
        return result


def pacing_summary(samples):
    lines = []
    for name, reports in samples.items():
        if reports:
            fps, late, worst = zip(*reports)
            lines.append(f'{name}  {sum(fps)/len(fps):.1f} fps  ·  '
                         f'{sum(late)} late  ·  {max(worst):.1f} ms worst')
    return '\n'.join(lines) or 'No samples'
