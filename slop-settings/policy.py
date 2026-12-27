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


def core_threshold():
    try:
        return max(60, min(100, int((ROOT / "core_percent").read_text())))
    except (OSError, ValueError):
        return 90


def cpu(path=Path("/proc/stat")):
    samples = {}
    with path.open() as stream:
        for line in stream:
            name, *fields = line.split()
            if not name.startswith("cpu"):
                break
            ticks = list(map(int, fields[:8]))
            samples[name] = sum(ticks), sum(ticks[3:5])
    return samples


def utilization(old, new):
    rates = {}
    for key in old.keys() & new.keys():
        total, idle = (a - b for a, b in zip(new[key], old[key]))
        if total > 0 and 0 <= idle <= total:
            rates[key] = (total - idle) / total
    aggregate = rates.pop("cpu", None)
    return aggregate, max(rates.values(), default=0)


def limit_warning(current, root=Path("/sys/devices/system/cpu/cpufreq")):
    # Read only. Lower bounds may be intentional firmware or user limits.
    if current not in ("Balanced", "Performance"):
        return ""
    for directory in root.glob("policy[0-9]*"):
        try:
            if (directory / "scaling_driver").read_text().strip() != "intel_pstate":
                continue
            ceiling = int((directory / "scaling_max_freq").read_text())
            maximum = int((directory / "cpuinfo_max_freq").read_text())
            if ceiling < maximum:
                return f" · {directory.name} limited to {ceiling / 1e6:.2f} GHz"
        except (ValueError, OSError):
            continue
    return ""


@dataclass
class Policy:
    original: str = ""
    last: str = ""
    manual: bool = False
    busy: int = 0
    quiet: int = 0
    boost: bool = False

    def choose(self, unplugged, percent, load, current, low, peak=0, core_limit=90):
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
        if load is not None:
            hot = peak >= core_limit / 100
            self.busy = min(2, self.busy + 1) if load >= 0.55 or hot else 0
            self.quiet = min(6, self.quiet + 1) if load <= 0.25 and not hot else 0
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
    from gi.repository import Gio, GLib

    loop = GLib.MainLoop()
    policy = Policy()
    old = None
    timer = None

    def update():
        nonlocal policy, old, timer
        timer = None
        delay = 10
        try:
            unplugged, percent = source()
            if unplugged:
                new = cpu()
                load, peak = utilization(old or {}, new)
                old = new
            else:
                old = None
                load, peak = None, 0
            if not unplugged and not policy.original:
                report("Plugged in · waiting for battery use")
                delay = 120
            else:
                current = profile()
                target = policy.choose(
                    unplugged,
                    percent,
                    load,
                    current,
                    threshold(),
                    peak,
                    core_threshold(),
                )
                if target != current:
                    profile(target)
                policy.last = target
                if not unplugged:
                    policy = Policy()
                    report("Plugged in · " + target + limit_warning(target))
                    delay = 120
                elif policy.manual:
                    report("Manual override · " + current)
                else:
                    report("On battery · " + target + limit_warning(target))
        except (OSError, ValueError, subprocess.SubprocessError) as err:
            old = None
            report("Paused · " + str(err))
        timer = GLib.timeout_add_seconds(delay, update)
        return GLib.SOURCE_REMOVE

    def wake(*args):
        nonlocal old, timer
        # Coalesce source changes and discard CPU time spanning suspend or AC.
        old = None
        if timer is not None:
            GLib.source_remove(timer)
        timer = GLib.timeout_add(350, update)

    def changed(bus, sender, path, interface, name, params):
        _, props, invalid = params.unpack()
        if "OnBattery" in props or "OnBattery" in invalid:
            wake()

    def sleeping(bus, sender, path, interface, name, params):
        if not params.unpack()[0]:
            wake()

    bus = Gio.bus_get_sync(Gio.BusType.SYSTEM)
    bus.signal_subscribe(
        "org.freedesktop.UPower",
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
        "/org/freedesktop/UPower",
        "org.freedesktop.UPower",
        Gio.DBusSignalFlags.NONE,
        changed,
    )
    bus.signal_subscribe(
        "org.freedesktop.login1",
        "org.freedesktop.login1.Manager",
        "PrepareForSleep",
        "/org/freedesktop/login1",
        None,
        Gio.DBusSignalFlags.NONE,
        sleeping,
    )
    for sig in (signal.SIGINT, signal.SIGTERM):
        GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, sig, loop.quit)
    try:
        update()
        loop.run()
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
