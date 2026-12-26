# SPDX-License-Identifier: GPL-3.0-only
"""Allocate measured CPU core energy by CPU time. No command lines or disk logs."""
import os
from pathlib import Path


def snapshot(root=Path('/proc')):
    fields = (root / 'stat').read_text().splitlines()[0].split()[1:]
    # User + nice + system, excluding idle, wait, steal and duplicate guest time.
    total = sum(map(int, fields[:3]))
    processes = {}
    for entry in root.iterdir():
        if not entry.name.isdecimal():
            continue
        try:
            if entry.stat().st_uid != os.getuid():
                continue
            text = (entry / 'stat').read_text(errors='replace')
            name, rest = text.rsplit(')', 1)
            fields = rest.split()
            key = int(entry.name), int(fields[19])  # PID and start tick
            processes[key] = (' '.join(name.partition('(')[2].split()),
                              int(fields[11]) + int(fields[12]))
        except (OSError, ValueError, IndexError):
            continue
    return total, processes


class Attribution:
    def __init__(self):
        self.previous = None
        self.wh = {}
        self.shares = {}

    def sample(self, current, interval, end):
        self.shares = {}
        previous, self.previous = self.previous, (end, current)
        if previous is None or interval == '-':
            return []
        start, microjoules = interval.split(',')
        dt = end - float(start)
        if previous[0] != float(start) or not 0 < dt < 4:
            return []
        total, processes = current
        before, old = previous[1]
        ticks = {k: max(0, v[1] - old[k][1]) for k, v in processes.items() if k in old}
        denominator = max(total - before, sum(ticks.values()))
        self.wh = {k: val for k, val in self.wh.items() if k in processes}
        if not denominator:
            return []
        joules = int(microjoules) / 1e6
        rows = []
        for key, delta in ticks.items():
            share = joules * delta / denominator
            if delta:
                name = processes[key][0]
                self.shares[name] = self.shares.get(name, 0.) + share / 3600
            if delta or key in self.wh:
                self.wh[key] = self.wh.get(key, 0.) + share / 3600
                rows.append((processes[key][0], key[0], share / dt, self.wh[key]))
        return sorted(rows, key=lambda row: (-row[2], -row[3], row[1]))[:5]
