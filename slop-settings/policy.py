# SPDX-License-Identifier: GPL-3.0-only
"""Manage only System76 profiles. Never write firmware or raw power limits."""

import os
import signal
import subprocess
from dataclasses import dataclass
from pathlib import Path

CONFIG = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
ROOT = CONFIG / "cosmic-slop"
SERVICE = "cosmic-slop-power.service"
STATUS = (
    Path(os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}"))
    / "cosmic-slop-power.status"
)


def threshold():
    try:
        return max(5, min(80, int((ROOT / "low_percent").read_text())))
    except (OSError, ValueError):
        return 25


def source():
    supply = Path("/sys/class/power_supply")
    batteries = [p for p in supply.glob("BAT*") if (p / "capacity").exists()]
    if len(batteries) != 1:
        raise ValueError("Expected one laptop battery")
    battery = batteries[0]
    state = (battery / "status").read_text().strip()
    if state == "Discharging":
        unplugged = True
    elif state in ("Charging", "Full", "Not charging") and any(
        (p / "type").read_text().strip() in ("Mains", "USB", "USB_PD", "USB_C")
        and (p / "online").read_text().strip() == "1"
        for p in supply.iterdir()
        if (p / "online").exists()
    ):
        unplugged = False
    else:
        raise ValueError("Waiting for a stable power source")
    return unplugged, int((battery / "capacity").read_text())


def lights():
    values = {}
    for pattern in ("backlight/*/brightness", "leds/*:kbd_backlight/brightness"):
        for path in Path("/sys/class").glob(pattern):
            try:
                values[path] = int(path.read_text())
            except (OSError, ValueError):
                continue
    return values


def restore_lights(before):
    for path, current in lights().items():
        if path not in before or current == before[path]:
            continue
        try:
            session = subprocess.check_output(
                ["loginctl", "show-user", str(os.getuid()), "-p", "Display", "--value"],
                timeout=2,
                text=True,
            ).strip()
            if not session:
                continue
            result = subprocess.check_output(
                [
                    "busctl",
                    "--system",
                    "call",
                    "org.freedesktop.login1",
                    "/org/freedesktop/login1",
                    "org.freedesktop.login1.Manager",
                    "GetSession",
                    "s",
                    session,
                ],
                text=True,
                timeout=2,
            )
            obj = result.split('"')[1]
            subprocess.run(
                [
                    "busctl",
                    "--system",
                    "call",
                    "org.freedesktop.login1",
                    obj,
                    "org.freedesktop.login1.Session",
                    "SetBrightness",
                    "ssu",
                    path.parents[1].name,
                    path.parent.name,
                    str(before[path]),
                ],
                check=True,
                timeout=2,
            )
        except (IndexError, OSError, subprocess.SubprocessError) as err:
            print("Could not restore brightness", path, err, flush=True)


class ProfileReader:
    """Reuse the system bus between samples, reconnect after a bus restart."""

    def __init__(self):
        self.bus = None

    def __call__(self):
        from gi.repository import Gio, GLib

        daemon = "com.system76.PowerDaemon"
        try:
            if self.bus is None or self.bus.is_closed():
                self.bus = Gio.bus_get_sync(Gio.BusType.SYSTEM)
            (name,) = self.bus.call_sync(
                daemon,
                "/com/system76/PowerDaemon",
                daemon,
                "GetProfile",
                None,
                GLib.VariantType.new("(s)"),
                Gio.DBusCallFlags.NONE,
                2000,
                None,
            ).unpack()
        except GLib.Error as err:
            self.bus = None
            raise OSError("System76 power daemon unavailable") from err
        if name not in ("Battery", "Balanced", "Performance"):
            raise ValueError("Unknown System76 profile")
        return name


current_profile = ProfileReader()


def profile(target=None):
    if target is None:
        return current_profile()
    if target not in ("Battery", "Balanced", "Performance"):
        raise ValueError("Unsupported profile")
    before = lights()
    try:
        subprocess.run(
            ["system76-power", "profile", target.lower()],
            capture_output=True,
            text=True,
            timeout=7,
            check=True,
        )
    finally:
        restore_lights(before)
    if current_profile() != target:
        raise ValueError("Power daemon did not confirm the requested profile")
    return target


def cpu():
    with open("/proc/stat") as f:
        ticks = list(map(int, f.readline().split()[1:9]))
    return sum(ticks), sum(ticks[3:5])


@dataclass
class Policy:
    original: str = ""
    last: str = ""
    manual: bool = False
    busy: int = 0
    quiet: int = 0
    boost: bool = False

    def choose(self, unplugged, percent, load, current, low):
        if self.last and current != self.last:
            self.manual = True
        if not unplugged:
            return self.original if self.original and not self.manual else current
        if not self.original:
            self.original = current
        if self.manual:
            return current
        # Ten-second intervals. Require sustained load and use a longer
        # release period so a brief compiler or page load won't oscillate.
        self.busy = self.busy + 1 if load >= 0.55 else 0
        self.quiet = self.quiet + 1 if load <= 0.25 else 0
        if percent <= low:
            self.boost = False
            self.busy = 0
        elif self.busy >= 2:
            self.boost = True
        elif self.quiet >= 6:
            self.boost = False
        return "Balanced" if self.boost else "Battery"


def report(text):
    if not STATUS.exists() or STATUS.read_text() != text:
        STATUS.write_text(text)
        print(text, flush=True)


def run():
    from threading import Event

    stop = Event()
    signal.signal(signal.SIGTERM, lambda *_: stop.set())
    signal.signal(signal.SIGINT, lambda *_: stop.set())
    policy = Policy()
    old = None
    try:
        while not stop.is_set():
            try:
                new = cpu()
                load = (
                    1 - (new[1] - old[1]) / max(1, new[0] - old[0])
                    if old is not None and new[0] > old[0]
                    else 0
                )
                old = new
                unplugged, percent = source()
                if not unplugged and not policy.original:
                    report("Plugged in · waiting for battery use")
                else:
                    current = profile()
                    target = policy.choose(
                        unplugged, percent, load, current, threshold()
                    )
                    if target != current:
                        profile(target)
                    policy.last = target
                    if not unplugged:
                        policy = Policy()
                        report("Plugged in · " + target)
                    elif policy.manual:
                        report("Manual override · " + current)
                    else:
                        report("On battery · " + target)
            except (OSError, ValueError, subprocess.SubprocessError) as err:
                report("Paused · " + str(err))
            stop.wait(10)
    finally:
        if (
            policy.original
            and not policy.manual
            and policy.last
            and policy.last != policy.original
        ) and profile() == policy.last:
            profile(policy.original)
        STATUS.unlink(missing_ok=True)


if __name__ == "__main__":
    run()
