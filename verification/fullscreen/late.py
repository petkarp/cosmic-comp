# SPDX-License-Identifier: GPL-3.0-only
"""Two synthetic xdg-shell clients. Delay the fullscreen commit past 200 ms."""
import ctypes as ct
import os
from pathlib import Path
import select
import socket
import struct
import time

runtime = Path(os.environ["XDG_RUNTIME_DIR"])
display = os.environ["TEST_DISPLAY"]
assert display == ":" + (runtime / "display").read_text().strip()
cursor_test = os.getenv("TEST_CURSOR") == "1"
x = ct.CDLL("libX11.so.6")
x.XOpenDisplay.restype = ct.c_void_p
conn = ct.c_void_p(x.XOpenDisplay(display.encode()))
assert conn.value
x.XDefaultRootWindow.restype = ct.c_ulong
root = ct.c_ulong(x.XDefaultRootWindow(conn))
x.XGetImage.restype = ct.c_void_p


class Image(ct.Structure):
    _fields_ = [("header", ct.c_int * 4), ("data", ct.c_void_p)]


def width():
    ptr = ct.c_void_p(x.XGetImage(conn, root, 0, 400, 1280, 1, ct.c_ulong(-1), 2))
    assert ptr.value
    try:
        row = ct.string_at(Image.from_address(ptr.value).data, 1280 * 4)
        return row.count(b"\x59\x41\xb5")
    finally:
        x.XDestroyImage(ptr)


def cursor_pixels():
    ptr = ct.c_void_p(x.XGetImage(conn, root, 880, 440, 120, 120, ct.c_ulong(-1), 2))
    assert ptr.value
    try:
        return ct.string_at(Image.from_address(ptr.value).data, 120*120*4).count(b"\xe8\x24\xfc")
    finally:
        x.XDestroyImage(ptr)


def pack(*values):
    return struct.pack(f"={len(values)}I", *values)


class Tile:
    def __init__(self, color):
        self.color = color
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(3)
        self.sock.connect(str(runtime / os.environ["WAYLAND_DISPLAY"]))
        self.size = (640, 480)
        self.configures = []
        self.pending = None
        self.hold = False
        self.buffer = 10
        self.send(1, 1, 2)  # registry
        self.send(1, 0, 3)  # sync
        while True:
            obj, op, data = self.recv()
            if obj == 3:
                break
            if obj == 2 and op == 0:
                length = struct.unpack_from("=I", data, 4)[0]
                interface = data[8:8+length-1]
                ids = {b"wl_compositor": 4, b"wl_shm": 5, b"xdg_wm_base": 6}
                if cursor_test and interface == b"wl_seat":
                    self.seat_global = data[:-4]
                if interface in ids:
                    self.send(2, 0, data[:-4], 1, ids[interface])
        self.send(4, 0, 7)  # wl_surface
        self.send(6, 2, 8, 7)  # xdg_surface
        self.send(8, 1, 9)  # xdg_toplevel
        if cursor_test:
            self.send(2, 0, self.seat_global, 1, 10)
            self.send(10, 0, 11)
            self.send(4, 0, 12)
            self.buffer = 13
        self.send(7, 6)

    def send(self, obj, op, *args, fd=None):
        data = b"".join(pack(a) if isinstance(a, int) else a for a in args)
        msg = pack(obj, op | ((8 + len(data)) << 16)) + data
        ancillary = [] if fd is None else [(socket.SOL_SOCKET, socket.SCM_RIGHTS, pack(fd))]
        if self.sock.sendmsg([msg], ancillary) != len(msg):
            raise RuntimeError("short Wayland write")

    def recv(self):
        obj, header = struct.unpack("=II", self.sock.recv(8, socket.MSG_WAITALL))
        data = self.sock.recv((header >> 16) - 8, socket.MSG_WAITALL)
        if obj == 1 and header & 65535 == 0:
            raise RuntimeError(data)
        return obj, header & 65535, data

    def dispatch(self):
        obj, op, data = self.recv()
        if op != 0:
            return
        if obj == 6:
            self.send(6, 3, data)  # pong
        elif cursor_test and obj == 11:  # wl_pointer.enter
            self.send(11, 0, data[:4], 12, 0, 0)
            self.attach(12, 24, 24, 0xfffc24e8)
        elif obj == 9:
            w, h = struct.unpack_from("=ii", data)
            if w and h:
                self.size = w, h
                self.configures.append(self.size)
        elif obj == 8:
            self.pending = data
            if not self.hold:
                self.paint()

    def paint(self):
        if self.pending:
            self.send(8, 4, self.pending)
        self.pending = None
        self.attach(7, *self.size, self.color)

    def attach(self, surface, w, h, color):
        fd = os.memfd_create("fullscreen-test")
        try:
            assert os.write(fd, pack(color) * (w*h)) == w*h*4
            pool = self.buffer
            self.buffer += 2
            self.send(5, 0, pool, w*h*4, fd=fd)
            self.send(pool, 0, pool+1, 0, w, h, w*4, 1)
            self.send(pool, 1)
            self.send(surface, 1, pool+1, 0, 0)
            self.send(surface, 2, 0, 0, w, h)
            self.send(surface, 6)
            self.send(pool+1, 0)
        finally:
            os.close(fd)


def sample(seconds):
    end = time.monotonic() + seconds
    values = []
    while time.monotonic() < end:
        ready, _, _ = select.select([tile.sock for tile in tiles], [], [], .01)
        for tile in tiles:
            if tile.sock in ready:
                tile.dispatch()
        values.append(width())
    return values


tiles = [Tile(0xff37aa44)]
sample(1)
target = Tile(0xffb54159)
tiles.append(target)
initial = sample(1.3)[-1]
assert 500 < initial < 700, initial
neighbor = tiles[0]
original = neighbor.size
neighbor.configures.clear()
target.hold = True
target.send(9, 11, 0)  # set_fullscreen
target.send(7, 6)
motion = sample(.30)
assert target.pending and target.size[0] == 1280
# An acknowledgement alone does not replace the tiled buffer.
target.send(8, 4, target.pending)
target.pending = None
held = sample(.20)
target.hold = False
fixed = os.getenv("TEST_FIXED_SIZE") == "1"
if fixed:
    target.size = (960, 600)
target.paint()
settled = sample(.40)
if cursor_test:
    # Private Xvfb only. The client exits fullscreen with no further input.
    x.XWarpPointer(conn, 0, root, 0, 0, 0, 0, 940, 480)
    x.XSync(conn, 0)
    sample(.35)
    before = cursor_pixels()
    sample(3.2)
    hidden = cursor_pixels()
    print("cursor visible / idle", before, hidden, flush=True)
    assert before > 400 and hidden == 0
target.send(9, 12)  # unset_fullscreen
target.send(7, 6)
restored = sample(.65)[-1]
if cursor_test:
    after = cursor_pixels()
    print("cursor after exit", after, flush=True)
    assert after == before
print("tile", initial, "hold minimum", min(held), "settled minimum", min(settled),
      "restored", restored, flush=True)
assert any(initial + 5 < n < 1275 for n in motion)
assert len(held) >= 5 and min(held) >= 1278
expected = 960 if fixed else 1280
assert min(settled) >= expected - 2
assert abs(settled[-1] - expected) <= 2
assert abs(restored - initial) <= 2
# The neighbor should never be asked to rewrap its text during the
# transition, even if its final size is the same as before.
changes = [size for size in neighbor.configures if size != original]
print("neighbor", original, "unexpected sizes", changes, flush=True)
assert not changes
# A fullscreen client that disconnects cannot remap its tile. Verify that
# the surviving client still receives its normal full-workspace configure.
target.send(9, 11, 0)
target.send(7, 6)
assert sample(.70)[-1] >= 1278
assert neighbor.size == original
tiles.remove(target)
target.sock.close()
sample(.95)
print("after disconnect", neighbor.size, flush=True)
assert neighbor.size[0] > original[0] * 1.8
(runtime / "passed").touch()
