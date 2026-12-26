#!/usr/bin/python3
# SPDX-License-Identifier: GPL-3.0-only
"""Summarize COSMIC plane use without running a visible probe."""
import argparse
from collections import Counter
import csv
from pathlib import Path


def summarize(stream):
    rows = csv.DictReader(stream)
    required = {'fullscreen', 'primary_direct', 'overlays', 'overlay_allowed', 'postprocess'}
    if not required.issubset(rows.fieldnames or ()):
        raise ValueError('expected a v36 KMS trace')
    result = Counter()
    for row in rows:
        if any(row[key] in ('', None) for key in required):
            # The writer can still be flushing its last batch.
            continue
        if int(row['postprocess']):
            result['postprocessed'] += 1
            continue
        group = 'fullscreen' if int(row['fullscreen']) else 'desktop'
        groups = [group]
        if group == 'fullscreen' and row.get('elements_count') == '1':
            groups.append('fullscreen-single')
        for category in groups:
            result[category] += 1
            result[category, 'direct'] += int(row['primary_direct'])
            result[category, 'allowed'] += int(row['overlay_allowed'])
            result[category, 'used'] += int(row['overlays']) > 0
            result[category, 'composited'] += not (int(row['primary_direct']) or int(row['overlays']))
    return result


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('traces', type=Path, nargs='+')
    for path in parser.parse_args().traces:
        with path.open() as stream:
            counts = summarize(stream)
        print(path.name, 'postprocessed excluded', counts['postprocessed'])
        for group in ('desktop', 'fullscreen', 'fullscreen-single'):
            print(group, counts[group], 'presentations, direct primary', counts[group, 'direct'],
                  'overlay allowed', counts[group, 'allowed'], 'overlay used', counts[group, 'used'],
                  'neither', counts[group, 'composited'])
