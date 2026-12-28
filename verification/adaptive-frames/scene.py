# SPDX-License-Identifier: GPL-3.0-only
"""Wayland layer benchmark. Two immutable buffers, no input or screen capture."""
import csv
import os
from pathlib import Path
import socket
import struct
import sys
import time

W, H = 1024, 48
sock = socket.socket(socket.AF_UNIX)
sock.settimeout(4)
sock.connect(str(Path(os.environ["XDG_RUNTIME_DIR"]) / os.environ["WAYLAND_DISPLAY"]))


def pack(*values):
    return struct.pack(f"={len(values)}I", *values)


def send(obj, op, *args, fd=None):
    data = b"".join(pack(v) if isinstance(v, int) else v for v in args)
    msg = pack(obj, op + ((8 + len(data)) << 16)) + data
    rights = [] if fd is None else [(socket.SOL_SOCKET, socket.SCM_RIGHTS, pack(fd))]
    if sock.sendmsg([msg], rights) != len(msg):
        raise RuntimeError("short Wayland write")


def events():
    while True:
        obj, h = struct.unpack("=II", sock.recv(8, socket.MSG_WAITALL))
        data = sock.recv((h >> 16) - 8, socket.MSG_WAITALL) if h >> 16 > 8 else b""
        op = h & 65535
        if obj == 1 and op == 0:
            raise RuntimeError(data)
        yield obj, op, data


def setup(name, glass):
    send(1, 1, 2)
    send(1, 0, 3)
    bindings = {}
    outputs = []
    for obj, op, data in events():
        if obj == 3:
            break
        if obj == 2 and op == 0:
            length = struct.unpack_from("=I", data, 4)[0]
            key = data[8:8+length-1].decode()
            if key == "wl_output" and struct.unpack_from("=I", data, len(data)-4)[0] >= 4:
                outputs.append(data[:-4])
            bindings[key] = data[:-4]
    for i, key in enumerate(["wl_compositor", "wl_shm", "zwlr_layer_shell_v1",
                             "wp_presentation", "ext_background_effect_manager_v1"], 4):
        send(2, 0, bindings[key], 1, i)
    for i, binding in enumerate(outputs, 9):
        send(2, 0, binding, 4, i)
    base = 9 + len(outputs)
    send(1, 0, base)
    clock = output = caps = None
    for obj, op, data in events():
        if obj == base:
            break
        if obj == 7 and op == 0:
            clock, = struct.unpack("=I", data)
        if obj == 8 and op == 0:
            caps, = struct.unpack("=I", data)
        if 9 <= obj < base and op == 4 and data[4:].split(b"\0", 1)[0].decode() == name:
            output = obj
    if not output or clock != time.CLOCK_MONOTONIC or (glass and not (caps and caps & 1)):
        raise RuntimeError((name, output, clock, caps))

    def layer(s, level):
        send(4, 0, s)
        send(4, 1, s+1)
        send(s, 5, s+1)  # empty input region
        send(6, 0, s+2, s, output, level, 8, b"ab-test\0")
        send(s+2, 0, W, H)
        send(s+2, 1, 1)
        send(s+2, 2, 0xffffffff)
        send(s+2, 3, 104, 0, 0, 0)
        send(s, 6)
        for obj, op, data in events():
            if obj == s+2 and op == 0:
                serial, w, h = struct.unpack("=III", data)
                if (w, h) != (W, H):
                    raise RuntimeError((w, h))
                send(s+2, 6, serial)
                break

    lower = base+1
    layer(lower, 2)
    upper = lower+3
    layer(upper, 3)
    pool = upper+3
    size = W*H*4
    fd = os.memfd_create("cosmic-benchmark")
    for color in [0xff223844, 0xff293f4b, 0x30101418]:
        if os.write(fd, pack(color)*(W*H)) != size:
            raise RuntimeError("short buffer write")
    send(5, 0, pool, size*3, fd=fd)
    os.close(fd)
    for i in range(3):
        send(pool, 0, pool+1+i, size*i, W, H, 4*W, 0)
    if glass:
        send(8, 1, pool+4, upper)
        send(4, 1, pool+5)
        send(pool+5, 1, 0, 0, W, H)
        send(pool+4, 1, pool+5)
    send(upper, 1, pool+3, 0, 0)
    send(upper, 2, 0, 0, W, H)
    send(upper, 6)
    return lower, pool+1, pool+(6 if glass else 4)


def run(name, mode, count):
    surface, first, feedback = setup(name, mode == "glass")
    writer = csv.writer(sys.stdout)
    writer.writerow("output,commit_ns,presented_ns,refresh_ns,sequence,flags".split(","))
    for n in range(count+1):
        if n:
            # Cycle through 16 phases without accumulating relative sleep drift.
            slot = ((n-1)*7) % 16
            target = previous + refresh + (2*slot+1)*refresh//32
            time.sleep(max(0, target-time.monotonic_ns())/1e9)
        send(surface, 1, first+n%2, 0, 0)
        send(surface, 2, 0, 0, W, H)
        send(7, 1, surface, feedback+n)
        committed = time.monotonic_ns()
        send(surface, 6)
        for obj, op, data in events():
            if obj != feedback+n or op == 0:
                continue
            if op != 1:
                raise RuntimeError("discarded presentation")
            hi, lo, ns, refresh, _, sequence, flags = struct.unpack("=7I", data)
            previous = ((hi << 32) + lo)*10**9 + ns
            if not refresh or previous < committed:
                raise RuntimeError("invalid presentation feedback")
            writer.writerow([name, committed, previous, refresh, sequence, flags])
            break


if __name__ == "__main__":
    if len(sys.argv) != 4 or sys.argv[2] not in ("plain", "glass"):
        raise SystemExit("scene.py OUTPUT plain|glass COUNT")
    run(sys.argv[1], sys.argv[2], int(sys.argv[3]))
