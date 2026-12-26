#!/usr/bin/python3
# SPDX-License-Identifier: GPL-3.0-only
"""Correlate KMS primary damage with Xe render activity, without driving frames."""
import argparse
from bisect import bisect_left, bisect_right
from collections import Counter
import csv
import time

from metrics import cycles, gpu_files


def observe(seconds):
    files = gpu_files()
    names = {}
    for key, path in files.items():
        try:
            name = (path.parents[1] / 'comm').read_text(errors='replace').strip()
        except OSError:
            continue
        if name != 'cosmic-comp':
            names[key] = ''.join(c for c in name if c.isprintable()) or '?'
    files = {k: files[k] for k in names}
    before = cycles(files)
    start = time.monotonic_ns()
    times, active = [], []
    while time.monotonic_ns() < start + seconds * 1e9:
        time.sleep(.008)
        after = cycles(files)
        times.append(time.monotonic_ns())
        active.append({names[k] for (k, engine), (busy, _) in after.items()
                       if engine == 'rcs' and (k, engine) in before
                       and busy > before[k, engine][0]})
        before = after
    return start, times, active


def correlate(stream, start, times, active, lead_ms=20):
    frames, pixels = Counter(), Counter()
    rows = csv.DictReader(stream)
    keys = ('start_ns', 'damage_pixels', 'primary_direct', 'postprocess', 'fullscreen')
    if not set(keys).issubset(rows.fieldnames or ()):
        raise ValueError('expected a COSMIC KMS presentation trace')
    for row in rows:
        if not all(row[k] for k in keys):
            continue
        t = int(row['start_ns'])
        if not start + lead_ms*1000000 <= t <= times[-1]-8000000:
            continue
        if any(int(row[k]) for k in keys[2:]):
            continue
        area = int(row['damage_pixels'])
        if not area:
            frames[()] += 1
            continue
        # The poll following render start can include work just before it.
        left = bisect_left(times, t - lead_ms*1000000)
        right = bisect_right(times, t + 8000000)
        group = tuple(sorted(set().union(*active[left:right]))) or ('<unmatched>',)
        frames[group] += 1
        pixels[group] += area
    return frames, pixels


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('traces', nargs='+')
    parser.add_argument('--seconds', default=20, type=int, choices=range(1,121), metavar='1..120')
    args = parser.parse_args()
    start, times, active = observe(args.seconds)
    time.sleep(.5)
    print('Nearby Xe clients, not causal attribution. Damage rectangles may overlap.')
    for path in args.traces:
        with open(path) as stream:
            frames, pixels = correlate(stream, start, times, active)
        total = sum(pixels.values())
        print(path, sum(frames.values()), 'composited desktop presentations,',
              frames[()], 'without primary damage')
        for group, area in pixels.most_common(10):
            print(f'{frames[group]:5} frames  {area/frames[group]/1e6:6.3f} MP/frame  '
                  f'{100*area/total:5.1f}% of damage  {" + ".join(group)}')


if __name__ == '__main__':
    main()
