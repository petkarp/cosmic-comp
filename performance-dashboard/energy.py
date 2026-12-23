# SPDX-License-Identifier: GPL-3.0-only
"""Battery readings and private, opt-in energy logs."""
import csv
import os
import tempfile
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
    return dict(status=status, battery_W=abs(power)/1e6 if power else None,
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
        if self.writer is None:
            self.writer = csv.DictWriter(self.file, fieldnames=row)
            self.writer.writeheader()
        self.writer.writerow(row)
        self.file.flush()

    def close(self):
        self.file.close()
