# SPDX-License-Identifier: GPL-3.0-only
"""Run only this fixed reader under polkit, never the UI or a user-supplied path."""
READER = r'''
import os, pwd, select, sys, time
uid = int(os.environ['PKEXEC_UID'])
gid = pwd.getpwuid(uid).pw_gid
sensors = []
domains = [('0', 'package-0'), ('1', 'psys')]
if sys.argv[1:] == ['--parts']:
    domains.extend([('0:0', 'core'), ('0:1', 'uncore'), ('0:2', 'dram')])
for number, (suffix, label) in enumerate(domains):
    base = '/sys/class/powercap/intel-rapl:%s/' % suffix
    try:
        if open(base+'name').read().strip() != label:
            continue
        maximum = int(open(base+'max_energy_range_uj').read())
        sensors.append((number, os.open(base+'energy_uj', os.O_RDONLY), maximum))
    except OSError:
        pass
os.setgroups([])
os.setgid(gid)
os.setuid(uid)
if not sensors:
    raise SystemExit(1)
last = {}
# No input accepted. The dashboard owns the other end of the pipe.
while not select.select([0], [], [], 0)[0]:
    now = time.monotonic()
    watts = ['-'] * len(domains)
    intervals = ['-'] * len(domains)
    for number, fd, maximum in sensors:
        try:
            energy = int(os.pread(fd, 64, 0))
            if number in last:
                before, start = last[number]
                diff = (energy - before) % maximum
                power = diff / 1e6 / (now - start)
                if 0 < power < 500 and now-start < 4:
                    watts[number] = '%.3f' % power
                    intervals[number] = f'{start},{diff}'
            last[number] = (energy, now)
        except (OSError, ValueError):
            last.pop(number, None)
    if sys.argv[1:] == ['--parts']:
        print(*watts[:2], now, *intervals[:2], *watts[2:], intervals[2], flush=True)
    elif sys.argv[1:] == ['--energy']:
        print(*watts, now, *intervals, flush=True)
    else:
        print(*watts, flush=True)
    if select.select([0], [], [], 1)[0]:
        break
'''
