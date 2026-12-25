#!/usr/bin/python3
# SPDX-License-Identifier: GPL-3.0-only
"""Measure COSMIC presentation pacing and cost with a 1-pixel Wayland client."""
import argparse
from collections import defaultdict
import os
from pathlib import Path
import statistics
import subprocess
import sys
import time

from metrics import compositor_clients, cycles, gpu_files, utilization

HERE = Path(__file__).resolve().parent


def pacing(samples):
    gaps = sorted(gap for gap, _, _ in samples)
    periods = {period for _, period, _ in samples}
    late = None
    if len(periods) == 1 and 0 not in periods:
        late = sum(2 * gap > 3 * period for gap, period, _ in samples)
    return (len(gaps) * 1e9 / sum(gaps), gaps[int(.95 * len(gaps))] / 1e6,
            gaps[-1] / 1e6, late)


def snapshot(proc, files):
    fields = (proc / 'stat').read_text().rsplit(')', 1)[1].split()
    return time.monotonic(), (int(fields[11]) + int(fields[12])) / os.sysconf('SC_CLK_TCK'), cycles(files)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', type=Path, help='new directory for timing files')
    parser.add_argument('--seconds', default=15, type=int, choices=range(5, 121), metavar='5..120')
    parser.add_argument('--probe', type=Path, default=HERE.parent / 'target/dashboard/probe')
    args = parser.parse_args()
    pid = subprocess.check_output(['pgrep', '-u', str(os.getuid()), '-xo', 'cosmic-comp'], text=True).strip()
    proc = Path('/proc') / pid
    print('Running', (proc / 'exe').resolve())
    files = gpu_files()
    files = {k: files[k] for k in compositor_clients(files) if files[k].parents[1] == proc}
    args.directory.mkdir(mode=0o700)
    path = args.directory / 'intervals.txt'
    with path.open('w') as stream, subprocess.Popen([args.probe, '--intervals'], stdout=stream) as client:
        try:
            start, cpu, gpu = snapshot(proc, files)
            try:
                client.wait(timeout=args.seconds)
            except subprocess.TimeoutExpired:
                pass
            else:
                parser.error('probe exited early, run performance-dashboard/build.sh in a COSMIC session')
            end, used, current = snapshot(proc, files)
        finally:
            client.terminate()
    busy = utilization(gpu, current, 'rcs')
    print(f'Compositor CPU {(used-cpu)*100/(end-start):.2f}% of one core, Xe render',
          'unavailable' if busy is None else f'{busy:.2f}%')
    outputs = defaultdict(list)
    for line in path.read_text().splitlines():
        name, gap, period, flags = line.split()
        outputs[name].append((int(gap), int(period), int(flags)))
    if not outputs:
        parser.error('no presentation feedback')
    for name, samples in outputs.items():
        fps, p95, worst, late = pacing(samples)
        print(f'{name} {fps:.2f} FPS, p95 {p95:.2f} ms, worst {worst:.2f} ms, '
              f'late intervals {late if late is not None else "unknown"}/{len(samples)}', flush=True)
    for index, name in enumerate(outputs):
        if len({s[1] for s in outputs[name]}) != 1 or not outputs[name][0][1]:
            continue
        csv = args.directory / f'latency-{index}.csv'
        with csv.open('w') as stream:
            subprocess.run([args.probe, '--latency', name], stdout=stream, timeout=60, check=True)
        subprocess.run([sys.executable, HERE / 'latency.py', csv], check=True)


if __name__ == '__main__':
    main()
