# SPDX-License-Identifier: GPL-3.0-only
"""Battery readings and private, opt-in energy logs."""
import csv
import os
import tempfile
import time
from datetime import datetime
from pathlib import Path
from metrics import read


def battery(path=Path('/sys/class/power_supply/BAT0')):
    try:
        status = (path/'status').read_text().strip()
    except OSError:
        status = 'Unavailable'
    power = read(path/'power_now') if status == 'Discharging' else None
    remaining = read(path/'energy_now')
    full = read(path/'energy_full')
    design = read(path/'energy_full_design')
    return dict(health_pct=100*full/design if full and design else None,
                design_Wh=design/1e6 if design else None,
                cycles=read(path/'cycle_count'), status=status, battery_W=abs(power)/1e6 if power else None,
                remaining_Wh=remaining/1e6 if remaining is not None else None,
                full_Wh=full/1e6 if full else None)


class Recording:
    def __init__(self, directory=None):
        if directory is None:
            directory = Path(os.getenv('XDG_STATE_HOME') or Path.home()/'.local/state')/'cosmic-performance'
        directory.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.file = tempfile.NamedTemporaryFile(mode='w', newline='', dir=directory,
            prefix=datetime.now().strftime('%Y%m%d-%H%M%S-'), suffix='.csv', delete=False)
        self.writer = None
        self.last = None
        self.joules = self.seconds = 0.0

        # Counter intervals use CLOCK_MONOTONIC, independently of BAT0.
        self.start = time.monotonic()
        self.counters = {}

    def add_counters(self, end, package, platform):
        for name, interval in [('package', package), ('platform', platform)]:
            if interval == '-':
                continue
            start, delta = interval.split(',')
            start = float(start)
            last, seconds, microjoules = self.counters.get(name, (self.start, 0., 0))
            # Only include complete intervals inside this recording. Never
            # integrate stale readings again when the UI refreshes.
            if start >= last and 0 < end - start < 4:
                self.counters[name] = end, seconds + (end - start), microjoules + int(delta)

    def summary(self):
        if self.seconds and (not self.counters or (self.last and self.last[1] is not None)):
            name, joules, seconds = 'Battery', self.joules, self.seconds
        elif self.counters:
            key = 'platform' if 'platform' in self.counters else 'package'
            _, seconds, microjoules = self.counters[key]
            name, joules = key.title(), microjoules / 1e6
        else:
            return 'Recording  ·  waiting for energy samples'
        return (f'{name}  ·  {joules:.0f} J  ·  {joules/3600:.3f} Wh  ·  '
                f'{joules/seconds:.2f} W avg')

    def append(self, now, sample, **metrics):
        power = sample['battery_W']
        if self.last:
            stamp, previous = self.last
            dt = now - stamp
            if previous is not None and power is not None and 0 < dt <= 3:
                self.joules += (power + previous) * dt / 2
                self.seconds += dt
        self.last = now, power
        row = dict(local_time=datetime.now().astimezone().isoformat(), **sample,
                   discharge_s=round(self.seconds, 3), battery_J=round(self.joules, 3),
                   battery_Wh=round(self.joules/3600, 6), **metrics)
        for name in ('package', 'platform'):
            counter = self.counters.get(name)
            row[name + '_s'] = round(counter[1], 3) if counter else None
            row[name + '_J'] = counter[2] / 1e6 if counter else None
        if self.writer is None:
            self.writer = csv.DictWriter(self.file, fieldnames=row)
            self.writer.writeheader()
        self.writer.writerow(row)
        self.file.flush()

    def close(self):
        self.file.close()
