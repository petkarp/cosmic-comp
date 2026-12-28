# SPDX-License-Identifier: GPL-3.0-only
"""Fullscreen, immutable XRGB buffers. Only a centered strip or the full image changes."""
import csv
import os
from pathlib import Path
import struct
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'adaptive-frames'))
from scene import events, pack, send

W, H = 3840, 2160
N = int(sys.argv[1])
send(1, 1, 2)
send(1, 0, 3)
bindings = {}
for obj, op, data in events():
    if obj == 3:
        break
    if obj == 2 and op == 0:
        length = struct.unpack_from('=I', data, 4)[0]
        interface = data[8:8+length-1]
        ids = {b'wl_compositor': 4, b'wl_shm': 5, b'xdg_wm_base': 6, b'wp_presentation': 7}
        if interface in ids:
            bindings[ids[interface]] = data[:-4]
for i in range(4,8):
    send(2, 0, bindings[i], 1, i)
send(4, 0, 8)
send(6, 2, 9, 8)
send(9, 1, 10)
send(10, 11, 0)
send(8, 6)


def dispatch():
    global clock
    for obj, op, data in events():
        if obj == 6:
            send(6, 3, data)
        elif obj == 7:
            clock, = struct.unpack("=I",data)
            assert clock in (time.CLOCK_MONOTONIC, time.CLOCK_MONOTONIC_RAW)
        elif obj == 9:
            send(9, 4, data)
            yield obj, op, data
        elif obj == 10 and op == 0:
            w, h = struct.unpack_from('=ii', data)
            if w and h and (w, h) != (W, H):
                raise RuntimeError(f'unexpected configure {w}x{h}')
        elif obj > 14:
            yield obj, op, data


next(dispatch())
strip = ((W-1024)//2, (H-48)//2, 1024, 48)
full = (0, 0, W, H)
size = W*H*4
fd = os.memfd_create('probe')
base, changed = pack(0xff223844), pack(0xff36566a)
for color in [base, base, changed]:
    if os.write(fd, color*(W*H)) != size:
        raise RuntimeError('short write')
x, y, w, h = strip
for row in range(y, y+h):
    os.pwrite(fd, changed*w, size+4*(row*W+x))
send(5, 0, 11, size*3, fd=fd)
os.close(fd)
for i in range(3):
    send(11, 0, 12+i, i*size, W, H, 4*W, 1)

writer = csv.writer(sys.stdout)
writer.writerow(['phase','index','commit','feedback','received','period','flags'])
feedback = 15


def present(phase, n, buffer, damage):
    global feedback
    send(8, 1, buffer, 0, 0)
    send(8, 2, *damage)
    send(7, 1, 8, feedback)
    start = time.monotonic_ns()
    send(8, 6)
    for obj, op, data in dispatch():
        if obj != feedback or op == 0:
            continue
        if op != 1:
            raise RuntimeError('discarded frame')
        end = time.monotonic_ns()
        hi, lo, ns, period, _, _, flags = struct.unpack('=7I',data)
        writer.writerow([phase,n,start,((hi<<32)+lo)*10**9+ns+time.monotonic_ns()-time.clock_gettime_ns(clock),end,period,flags])
        feedback += 1
        return


present('init',0,12,full)
time.sleep(1)
for phase, alt, damage in [('strip',13,strip),('full',14,full)]:
    for j in range(8):
        present('warm',j,alt if j%2==0 else 12,damage)
        time.sleep(.035)
    print(phase,'begin',file=sys.stderr,flush=True)
    t = time.monotonic_ns()
    for j in range(N):
        # 15 Hz leaves room for both nested paths to finish before the next update.
        due = t + j*1_000_000_000//15
        time.sleep(max(0,due-time.monotonic_ns())/1e9)
        present(phase,j,alt if j%2==0 else 12,damage)
    print(phase,'end',file=sys.stderr,flush=True)
    sys.stdout.flush()
    time.sleep(.25)
print('idle begin',file=sys.stderr,flush=True)
time.sleep(max(1,N/30))
print('idle end',file=sys.stderr,flush=True)
