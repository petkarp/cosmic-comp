"""Synthetic Wayland client for a disposable nested compositor only.

Expose a changing 43x23 area underneath a fixed translucent layer. Hash each
complete output so stale pixels outside the reported damage also fail the test.
"""

import hashlib
import itertools
import mmap
import os
import socket
import struct
import time

if os.getenv("PANEL_TEST_NESTED") != "1":
    raise SystemExit("Run inside a disposable nested session with PANEL_TEST_NESTED=1")
s = socket.socket(socket.AF_UNIX)
s.settimeout(3)
assert not os.path.isabs(os.environ["WAYLAND_DISPLAY"])
s.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"]))


def ints(*v):
    return struct.pack("I" * len(v), *v)


def send(obj, op, *args, fd=None):
    data = b"".join(ints(v) if isinstance(v, int) else v for v in args)
    s.sendmsg(
        [ints(obj, op + ((8 + len(data)) << 16)), data],
        [] if fd is None else [(socket.SOL_SOCKET, socket.SCM_RIGHTS, ints(fd))],
    )


def recv():
    obj, h = struct.unpack("II", s.recv(8, socket.MSG_WAITALL))
    data = s.recv((h >> 16) - 8, socket.MSG_WAITALL) if h >> 16 > 8 else b""
    assert (obj, h & 65535) != (1, 0), data
    return obj, h & 65535, data


def until(o, ops):
    while True:
        obj, op, data = recv()
        if obj == o and op in ops:
            return op, data


send(1, 1, 2)
send(1, 0, 3)
bindings = {}
names = [
    b"wl_shm",
    b"wl_output",
    b"ext_output_image_capture_source_manager_v1",
    b"ext_image_copy_capture_manager_v1",
    b"wl_compositor",
    b"zwlr_layer_shell_v1",
    b"ext_background_effect_manager_v1",
]
while True:
    obj, op, data = recv()
    if obj == 3:
        break
    if obj == 2:
        _, length = struct.unpack("II", data[:8])
        name = data[8 : 8 + length - 1]
        if name in names:
            bindings[name] = data[:-4]
for i, name in enumerate(names):
    send(2, 0, bindings[name], 1, 4 + i)
# Map the fixed test object IDs to consecutive Wayland client IDs.
mapping = {i: i for i in range(11)}
new_id = itertools.count(11)
raw_send = send


def send(obj, op, *args, fd=None):
    a = list(args)
    if obj in (8, 9, 10, 4, 50, 52, 54, 56, 34, 44, 6, 7, 13, 12) or obj in range(
        52, 92, 2
    ):
        mapping[a[0]] = next(new_id)
        a[0] = mapping[a[0]]
    if obj in (9, 10, 7):
        a[1] = mapping[a[1]]
    if obj in (20, 30, 40, 32, 42) and op == 1 or obj >= 100 and op == 1:
        a[0] = mapping[a[0]]
    raw_send(mapping[obj], op, *a, fd=fd)


raw_until = until


def until(obj, ops):
    return raw_until(mapping[obj], ops)


def buf(idx, w, h, data):
    fd = os.memfd_create("test")
    os.ftruncate(fd, w * h * 4)
    if data:
        os.write(fd, data)
    send(4, 0, idx, w * h * 4, fd=fd)
    send(idx, 0, idx + 1, 0, w, h, w * 4, 0)
    if data:
        os.close(fd)
    else:
        return fd


def attach(idx, b, w, h):
    send(idx, 1, b, 0, 0)
    send(idx, 2, 0, 0, w, h)
    send(idx, 6)


def layer(idx, level, x, y, w, h):
    send(8, 0, idx)
    send(9, 0, idx + 1, idx, 5, level, 5, b"test\0\0\0\0")
    send(idx + 1, 0, w, h)
    send(idx + 1, 1, 5 if level else 15)
    send(idx + 1, 3, y, 0, 0, x)
    send(idx, 6)
    serial, w, h = struct.unpack("III", until(idx + 1, [0])[1])
    send(idx + 1, 6, serial)
    if level:
        if not os.getenv("NO_BLUR"):
            send(10, 1, idx + 2, idx)
            send(8, 1, idx + 3)
            send(idx + 3, 1, 0, 0, w, h)
            send(idx + 2, 1, idx + 3)
        buf(idx + 4, w, h, ints(0x30141414) * (w * h))
        attach(idx, idx + 5, w, h)
    return w, h


w, h = layer(20, 0, 0, 0, 0, 0)
print("size", w, h, flush=True)
row = b"".join(ints(0xFF001111 if (x // 8) % 2 else 0xFFDDDDFF) for x in range(w))
if os.getenv("FLAT"):
    row = ints(0xFF602010) * w
base = bytearray(
    b"".join(row if (y // 13) % 2 else row[32:] + row[:32] for y in range(h))
)
buf(50, w, h, base)
attach(20, 51, w, h)
layer(30, 2, 0, 0, w, 40)

time.sleep(0.4)
send(6, 0, 11, 5)
send(7, 0, 12, 11, 0)
assert (w, h) == struct.unpack("II", until(12, [0])[1])
until(12, [4])
fd = buf(13, w, h, None)
pixels = mmap.mmap(fd, w * h * 4, access=mmap.ACCESS_READ)
for j in range(20):
    if os.getenv("LAYER_ORDER"):
        # Map and destroy a small overlay, alternately crossing the panel
        # and sitting entirely outside it. Use fresh Wayland IDs each time.
        if j % 2 == 0:
            layer(40, 3, 32, 20 if j % 4 else 160, 96, 48)
        else:
            send(41, 7)
            send(40, 0)
    else:
        x = [0, 24, 319, 780, 972, 1547, w - 43, 700, w - 43, 0][j % 10]
        y = 4 if j % 3 else 37
        for yy in range(y, y + 23):
            i = 4 * (yy * w + x)
            base[i : i + 172] = ints(0xFF000000 | ((j + 1) * 746321)) * 43
        buf(52 + 2 * j, w, h, base)
        send(20, 1, 53 + 2 * j, 0, 0)
        if os.getenv("FULL"):
            send(20, 2, 0, 0, w, h)
        else:
            send(20, 2, x, y, 43, 23)
        send(20, 6)
    time.sleep(0.08)
    send(12, 0, 100 + j)
    send(100 + j, 1, 14)
    send(100 + j, 2, 0, 0, w, h)
    send(100 + j, 3)
    assert until(100 + j, [3, 4])[0] == 3
    send(100 + j, 0)
    print(j, hashlib.sha256(pixels).hexdigest(), flush=True)
    time.sleep(0.06)
