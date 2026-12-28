#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Summarize bounded COSMIC KMS traces without listing client identifiers."""
import argparse
import csv
import math
from pathlib import Path


def summarize(path):
    with path.open() as stream:
        # A live writer may be partway through its final row.
        rows = list(csv.DictReader(line for line in stream if line.endswith('\n')))
    print(path.name, len(rows), 'presentations')
    if not rows:
        return
    last = rows[-1]
    if 'empty_frames' in last:
        print('  redraw calls', last['redraw_calls'], 'attempts', last['render_attempts'],
              'empty', last['empty_frames'], 'empty wall ms', round(int(last['empty_wall_ns']) / 1e6, 2))
    print('  lost trace rows', last['dropped'])
    for key in ('animations', 'fullscreen', 'primary_direct', 'cursor_changed', 'blur_count'):
        print(' ', key, sum(int(r[key]) > 0 for r in rows))
    for label, start, end in [('prepare', 'start_ns', 'render_ns'), ('draw', 'render_ns', 'draw_ns'),
                              ('explicit wait', 'sync_start_ns', 'queue_ns'),
                              ('start to submit', 'start_ns', 'submitted_ns')]:
        times = sorted((int(r[end])-int(r[start]))/1e6 for r in rows if 0 < int(r[start]) <= int(r[end]))
        if times:
            print(f'  {label} n={len(times)} median {times[(len(times)-1)//2]:.2f} ms '
                  f'p95 {times[math.ceil(.95*len(times))-1]:.2f} ms')
    if 'seat_hide_reason' in last:
        for i, (a, b) in enumerate(zip(rows, rows[1:]), 1):
            if a['fullscreen'] == '1' and b['fullscreen'] == '0':
                print('  fullscreen exit at row', i+1, 'seat hide / image hidden before and after',
                      *[r['seat_hide_reason']+'/'+r['seat_image_hidden'] for r in rows[i-1:i+4]])


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('traces', nargs='+', type=Path)
    for path in parser.parse_args().traces:
        summarize(path)
