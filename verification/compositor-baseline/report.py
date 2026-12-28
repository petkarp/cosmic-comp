# SPDX-License-Identifier: GPL-3.0-only
"""Summarize measured work and estimate commit-to-parent time from private host logs."""
import csv
import math
from pathlib import Path
import re
from statistics import median
import sys


def read(path):
    with path.open() as stream:
        return list(csv.DictReader(stream))


def commits(path):
    pending = {}
    for line in path.read_text().splitlines():
        match = re.search(r'wl_surface#(\d+)\.(attach|damage_buffer|commit)\(([^)]*)\)',line)
        if not match:
            continue
        surface, op, args = match.groups()
        if op == 'damage_buffer':
            pending[surface] = args
        elif op == 'commit':
            region = pending.pop(surface, None)
            if region:
                yield int(line.split()[0]), region


def summarize(run):
    records = read(run/'frames.csv')
    parent = list(commits(run/'host.log'))
    for stat in read(run/'stats.csv'):
        phase = stat['phase']
        start, end = float(stat['start']), float(stat['end'])
        samples = [r for r in records if r['phase'] == phase]
        delays = []
        feedback = []
        for row in samples:
            a, b = int(row['commit']), int(row['feedback'])
            feedback.append((b-a)/1e6)
            # Winit timestamps immediately after swap. Weston reports later,
            # after the host callback. Exclude ambiguous matches.
            if run.name.startswith('cosmic'):
                candidates = [t for t, _ in parent if t>=a and abs(t-b)<5_000_000]
            else:
                candidates = [t for t, _ in parent if a<=t<=b+1_000_000]
            if len(candidates)==1:
                delays.append((candidates[0]-a)/1e6)
        hz = sum(start <= t/1e9 < end for t,_ in parent)/(end-start)
        print(run.name,phase,'cpu',round(float(stat['cpu']),2),'xe',round(float(stat['xe']),2),
              'host/s',round(hz,1),'matched',len(delays),'/',len(samples),
              'host med/p95',*[round(x,2) for x in stats(delays)],'feedback',*[round(x,2) for x in stats(feedback)])
        yield phase,stat,hz,delays,feedback


def stats(v):
    return (median(v),sorted(v)[math.ceil(.95*len(v))-1]) if v else ()


def report(directory):
    power = directory/'power.txt'
    data = {}
    for run in sorted(p for p in directory.iterdir() if p.is_dir()):
        name = run.name.rstrip('0123456789')
        for phase,stat,hz,delays,feedback in summarize(run):
            group = data.setdefault((name,phase),[0,0,0,0,[],[],0,0])
            start,end=float(stat['start']),float(stat['end'])
            group[0]+=end-start
            for i,k in enumerate(['cpu','xe'],1):
                group[i]+=float(stat[k])*(end-start)
            group[3]+=hz*(end-start)
            group[4].extend(delays)
            group[5].extend(feedback)
            if power.exists():
                for line in power.read_text().splitlines():
                    _,_,until,_,platform = line.split()
                    if platform == '-':
                        continue
                    since,uj=platform.split(',')
                    if start<=float(since)<float(until)<=end:
                        group[6]+=float(until)-float(since)
                        group[7]+=int(uj)/1e6
    print('Combined CPU%, Xe%, submissions/s, matches, host median/p95 ms, feedback median/p95 ms')
    for key,(secs,cpu,xe,hz,delays,feedback,measured,joules) in sorted(data.items()):
        print(*key,round(cpu/secs,2),round(xe/secs,2),round(hz/secs,1),len(delays),len(feedback),
              *[round(x,2) for x in stats(delays)+stats(feedback)],
              *(['W',round(joules/measured,2),'J',round(joules,2),'s',round(measured,2)] if measured else []))


if __name__ == '__main__':
    report(Path(sys.argv[1]))
