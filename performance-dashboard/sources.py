#!/usr/bin/python3
# SPDX-License-Identifier: GPL-3.0-only
"""Summarize compositor-side commit batches. No screen captures or GPU polling."""
import argparse
from collections import Counter
import csv
from pathlib import Path


def summarize(stream):
    rows = csv.DictReader(stream)
    keys = ('source_trace', 'client_commits', 'overflow_commits', 'damage_pixels',
            'primary_direct', 'postprocess', 'cursor_changed', 'overlays_changed',
            'animations', 'fullscreen', 'dropped')
    if not set(keys).issubset(rows.fieldnames or ()):
        raise ValueError('expected a v39 KMS trace')
    counts, groups, pixels, zero = Counter(), Counter(), Counter(), Counter()
    for r in rows:
        if any(r[k] in (None, '') for k in keys if k != 'client_commits'):
            continue
        counts['dropped'] = max(counts['dropped'], int(r['dropped']))
        if r['source_trace'] != '1':
            counts['disabled'] += 1
            continue
        if any(int(r[k]) for k in ('fullscreen', 'primary_direct', 'postprocess')):
            counts['excluded'] += 1
            continue
        counts['desktop'] += 1
        counts['animation'] += int(r['animations'])
        batch = {}
        for pair in filter(None, r['client_commits'].split('|')):
            pid, commits = map(int, pair.split(':'))
            batch[pid] = commits
        overflow = int(r['overflow_commits'])
        counts['commits'] += sum(batch.values()) + overflow
        counts['overflow'] += overflow
        group = ' + '.join(str(pid) if pid else 'unknown' for pid in sorted(batch))
        if overflow:
            group += ' + others'
        group = group or 'no client commit'
        groups[group] += 1
        area = int(r['damage_pixels'])
        pixels[group] += area
        if not area:
            flags = [name for name, key in [('cursor', 'cursor_changed'),
                                           ('overlay', 'overlays_changed')] if int(r[key])]
            zero[' + '.join(flags) or 'no detected plane change'] += 1
    return counts, groups, pixels, zero


def current_names(group, proc=Path('/proc')):
    """Look up names only at display time. PIDs might have exited or been reused."""
    labels = []
    for token in group.split(' + '):
        if token.isdecimal():
            try:
                raw = (proc / token / 'comm').read_text(errors='replace')
                name = ''.join(c for c in raw if c.isprintable())
                if name:
                    token = f'{name} ({token})'
            except OSError:
                pass
        labels.append(token)
    return ' + '.join(labels)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('traces', nargs='+')
    parser.add_argument('--live-names', action='store_true',
                        help='show current names for PIDs on this machine (may be reused)')
    args = parser.parse_args()
    for path in args.traces:
        with open(path) as f:
            try:
                counts, groups, pixels, zero = summarize(f)
            except ValueError as exc:
                parser.error(f'{path} — {exc}')
        print(path)
        print(dict(counts))
        print('No primary damage', dict(zero))
        print('Frames   MP/frame  Damage share   Wayland client PIDs')
        total = sum(pixels.values())
        for group, area in pixels.most_common(15):
            frames = groups[group]
            if args.live_names:
                group = current_names(group)
            print(f'{frames:6}  {area/frames/1e6:9.3f}  {100*area/max(1,total):10.1f}%   {group}')
