#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Read CPU, scheduler and Xe render activity without restarting COSMIC."""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "performance-dashboard"))
from benchmark import snapshot
from metrics import gpu_files, compositor_clients, utilization


def sample(proc, files):
    threads = {}
    for task in (proc / 'task').iterdir():
        try:
            name = (task / 'comm').read_text().strip()
            if task.name == proc.name or name.startswith('surface-'):
                threads[name] = tuple(map(int, (task / 'schedstat').read_text().split()))
        except FileNotFoundError:
            continue
    return *snapshot(proc, files), threads


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--seconds', default=10, type=int, choices=range(1, 301), metavar='1..300')
    args = parser.parse_args()
    proc = Path('/proc') / subprocess.check_output(
        ['pgrep', '-u', str(os.getuid()), '-xo', 'cosmic-comp'], text=True).strip()
    files = gpu_files()
    files = {k: files[k] for k in compositor_clients(files) if files[k].parents[1] == proc}
    t, cpu, gpu, threads = sample(proc, files)
    time.sleep(args.seconds)
    end, new_cpu, new_gpu, current = sample(proc, files)
    busy = utilization(gpu, new_gpu, 'rcs')
    print(f'{end-t:.2f}s CPU (one core) {100*(new_cpu-cpu)/(end-t):.2f}% Xe render',
          'unavailable' if busy is None else f'{busy:.2f}%')
    for name in sorted(current.keys() & threads.keys()):
        run, wait, slices = (a-b for a,b in zip(current[name], threads[name]))
        print(f'{name} CPU {run/1e6:.2f} ms runnable wait {wait/1e6:.2f} ms slices {slices}')
