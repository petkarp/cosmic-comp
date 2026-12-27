#!/usr/bin/python3
# SPDX-License-Identifier: GPL-3.0-only
"""Join a fixed-refresh latency probe with an optional COSMIC_KMS_TRACE file."""
import argparse
import csv
from collections import Counter
from pathlib import Path
from statistics import median


def rows(path):
    with path.open() as stream:
        for record in csv.DictReader(stream):
            # The optional attribution field is empty or a list of PID:count
            # pairs. Neither is required to match presentation timestamps.
            yield {k: v if k == 'output' else int(v)
                   for k, v in record.items() if k != 'client_commits'}


def key(row):
    return row['sequence'], row['presented_ns']


def effective_target(frame, previous, period):
    target = frame['target_ns']
    if (previous and target and previous['dropped'] == frame['dropped']
            and previous['hw_clock'] and target == previous['presented_ns']
            and 0 < target - frame['scheduled_ns'] < period):
        return target + period
    return target


def stage(frame, deadline):
    # The first refresh available after the client commit can be earlier
    # than the one the compositor actually targeted.
    if frame['scheduled_ns'] >= deadline:
        return 'scheduled after refresh'
    if frame['planned_ns'] >= deadline:
        return 'timer planned after refresh'
    if frame['start_ns'] >= deadline:
        return 'timer dispatched after refresh'
    if frame['renderer_ns'] >= deadline:
        return 'renderer acquisition'
    if frame['elements_ns'] >= deadline:
        return 'scene preparation'
    if frame.get('capture_ns', 0) >= deadline:
        return 'capture preparation'
    if frame.get('render_ns', 0) >= deadline:
        return 'output setup and postprocessing'
    if frame['draw_ns'] >= deadline:
        if frame.get('render_ns'):
            return 'render_frame'
        return 'draw and postprocessing'
    if frame['queue_ns'] >= deadline:
        if 0 < frame['sync_start_ns'] <= deadline:
            return 'explicit fence wait'
        return 'feedback preparation'
    if frame['submitted_ns'] >= deadline:
        return 'queue_frame call'
    return 'queue_frame returned before refresh'


def draw_summary(frames):
    """Split matched v11 draws by primary damage and blur activity."""
    for name, group in [
        ('unchanged or unknown', [r for r in frames if not r['primary_changed']]),
        ('1–4096 px', [r for r in frames if r['primary_changed'] and r['damage_pixels'] <= 4096]),
        ('over 4096 px', [r for r in frames if r['damage_pixels'] > 4096]),
        ('blur active', [r for r in frames if r['blur_count']]),
        ('no blur', [r for r in frames if not r['blur_count']]),
    ]:
        if group:
            times = sorted((r['draw_ns'] - r['render_ns']) / 1e6 for r in group)
            yield (f'{name}: {len(times)} draws, median {median(times):.2f} ms, '
                   f'p95 {times[int(.95 * len(times))]:.2f} ms, '
                   f'{sum(t > 4 for t in times)} over 4 ms')


def pending_flip(probe, frame, previous):
    """Was the previous submission still pending when this client committed?"""
    return bool(previous and previous['dropped'] == frame['dropped']
                and (frame['sequence'] - previous['sequence']) % (1 << 32) == 1
                and previous['submitted_ns'] <= probe['commit_ns'] < previous['callback_ns']
                and previous['callback_ns'] <= frame['scheduled_ns'])


def stage_times(frame):
    """Elapsed times within a frame. A target timestamp is not a GPU fence."""
    pairs = [
        ('planned wait', 'scheduled_ns', 'planned_ns'),
        ('dispatch lag', 'planned_ns', 'start_ns'),
        ('renderer acquisition', 'start_ns', 'renderer_ns'),
        ('scene preparation', 'renderer_ns', 'elements_ns'),
        ('render frame', 'render_ns', 'draw_ns'),
        ('explicit sync', 'sync_start_ns', 'queue_ns'),
        ('queue call', 'queue_ns', 'submitted_ns'),
        ('submission to presentation', 'submitted_ns', 'presented_ns'),
    ]
    for label, start, end in pairs:
        if frame.get(start, 0) > 0 and frame.get(end, 0) >= frame[start]:
            yield label, (frame[end] - frame[start]) / 1e6


def idle_summary(probe):
    """Use actual idle periods so a late client wakeup is counted correctly."""
    buckets = {}
    for previous, row in zip(probe, probe[1:]):
        period = row['refresh_ns']
        idle = (row['commit_ns'] - previous['presented_ns']) // period
        elapsed = row['presented_ns'] - row['commit_ns']
        buckets.setdefault(idle, []).append((elapsed / 1e6, elapsed >= period))
    for idle, values in sorted(buckets.items()):
        times = sorted(t for t, _ in values)
        count = len(times)
        late = sum(over for _, over in values)
        yield (f'Idle intervals since prior presentation = {idle}: {count} samples, '
               f'median {median(times):.2f} ms, p95 {times[int(.95 * count)]:.2f} ms, '
               f'{late} beyond one refresh')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('probe', type=Path)
    parser.add_argument('trace', nargs='?', type=Path)
    parser.add_argument('--by-idle', action='store_true',
                        help='group latency by time since the previous probe presentation')
    args = parser.parse_args()
    probe = list(rows(args.probe))
    if len(probe) != 193 or len({r['output'] for r in probe}) != 1:
        parser.error('expected one complete probe run with 193 rows')
    frames = {}
    previous = None
    if args.trace:
        for record in rows(args.trace):
            if record['hw_clock']:
                frames[key(record)] = record, previous
            previous = record
    latencies, waits, queue = [], [], []
    draws = []
    counts = Counter()
    durations = {}
    missed = matched = after_target = stale = post = pending = 0
    for prev, r in zip(probe, probe[1:]):
        period = r['refresh_ns']
        interval = (r['sequence'] - prev['sequence']) % (1 << 32)
        elapsed = r['presented_ns'] - prev['presented_ns']
        if not period or not r['flags'] & 2 or abs(elapsed - interval * period) > period // 8:
            parser.error('requires fixed refresh and hardware timestamps')
        latency = r['presented_ns'] - r['commit_ns']
        latencies.append(latency / 1e6)
        extra = latency // period
        missed += extra > 0
        frame, previous = frames.get(key(r), (None, None))
        if not frame:
            continue
        matched += 1
        for label, duration in stage_times(frame):
            durations.setdefault(label, []).append(duration)
        if frame.get('render_ns'):
            draws.append(frame)
        post += frame['postprocess']
        if frame['sync_start_ns']:
            waits.append((frame['queue_ns'] - frame['sync_start_ns']) / 1e6)
        queue.append((frame['submitted_ns'] - frame['queue_ns']) / 1e6)
        target = effective_target(frame, previous, period)
        stale += target != frame['target_ns']
        if target and frame['presented_ns'] > target + period // 2:
            after_target += 1
        if extra:
            pending += pending_flip(r, frame, previous)
            counts[stage(frame, r['presented_ns'] - extra * period)] += 1
    print(probe[0]['output'], f'{len(latencies)} samples, median {median(latencies):.2f} ms, '
          f'p95 {sorted(latencies)[int(.95 * len(latencies))]:.2f} ms, {missed} beyond one refresh')
    if args.by_idle:
        for line in idle_summary(probe):
            print(line)
    if args.trace:
        if not matched:
            parser.error('no matching presentation timestamps and sequences')
        print(f'{matched} matched, {stale} stale targets, {after_target} late after correction, {post} postprocessed')
        print(f'{len(waits)} explicit waits, peak {max(waits, default=0):.3f} ms, '
              f'peak queue call {max(queue):.3f} ms')
        print(f'{pending} beyond one refresh with a prior flip pending at client commit')
        for label, count in counts.most_common():
            print(count, label)
        for label, samples in durations.items():
            samples.sort()
            print(f'{label} ({len(samples)}): median {median(samples):.2f} ms, '
                  f'p95 {samples[int(.95 * len(samples))]:.2f} ms')
        for summary in draw_summary(draws):
            print(summary)


if __name__ == '__main__':
    main()
