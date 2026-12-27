import tempfile
import unittest
from pathlib import Path

import motion
from policy import Policy


class Settings(unittest.TestCase):
    def test_roundtrip(self):
        old = "// (test)\n(\n    focus_ms: 88, // retain\n    live_resize: true\n)"
        self.assertEqual(motion.update(old, motion.values(old)), old)
        new = motion.update(old, {"focus_ms": "99", "auto_battery_saver": "false"})
        self.assertIn("99, // retain", new)
        self.assertEqual(motion.values(new)["auto_battery_saver"], "false")

    def test_bad_values(self):
        for text in [
            "(focus_ms: 0)",
            "(a: 3)",
            "(resize_ms: 2001)",
            "(focus_ms: 1, focus_ms: 2)",
            "(open_curve: Unknown)",
        ]:
            with self.assertRaises(ValueError):
                motion.parse(text)

    def test_external_change(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "animations"
            before = motion.read(path)
            motion.save(before, {"open_curve": "Spring"}, path)
            with self.assertRaises(ValueError):
                motion.save(before, {"open_curve": "Linear"}, path)
            self.assertEqual(motion.values(path.read_text())["open_curve"], "Spring")

    def test_ac_and_override(self):
        p = Policy()
        p.last = p.choose(True, 70, 0, "Balanced", 25)
        self.assertEqual(p.last, "Battery")
        self.assertEqual(p.choose(False, 70, 0, p.last, 25), "Balanced")
        self.assertEqual(p.choose(True, 70, 0, "Performance", 25), "Performance")
        self.assertEqual(p.choose(False, 70, 0, "Performance", 25), "Performance")

    def test_hysteresis(self):
        p = Policy()

        def step(load, pct=45):
            p.last = p.choose(True, pct, load, p.last or "Balanced", 25)
            return p.last

        self.assertEqual(step(0.7), "Battery")
        self.assertEqual(step(0.7), "Balanced")
        for _ in range(5):
            self.assertEqual(step(0.1), "Balanced")
        self.assertEqual(step(0.1), "Battery")
        for _ in range(4):
            self.assertEqual(step(0.95, 20), "Battery")


class Profiles(unittest.TestCase):
    def test_reads_without_spawning_commands(self):
        from unittest.mock import patch

        import policy

        with (
            patch.object(policy, "current_profile", return_value="Balanced"),
            patch.object(policy.subprocess, "run") as run,
        ):
            self.assertEqual(policy.profile(), "Balanced")
            run.assert_not_called()

    def test_restore_even_when_switch_fails(self):
        from unittest.mock import patch

        import policy

        with (
            patch.object(policy, "lights", return_value={"panel": 4}),
            patch.object(policy, "restore_lights") as restore,
            patch.object(policy.subprocess, "run", side_effect=OSError),
        ):
            with self.assertRaises(OSError):
                policy.profile("Battery")
            restore.assert_called_once_with({"panel": 4})

    def test_bus_connection_reused(self):
        from unittest.mock import Mock, patch

        from gi.repository import Gio

        import policy

        bus = Mock()
        bus.is_closed.return_value = False
        bus.call_sync.return_value.unpack.return_value = ("Battery",)
        reader = policy.ProfileReader()
        with patch.object(Gio, "bus_get_sync", return_value=bus) as connect:
            self.assertEqual(reader(), "Battery")
            self.assertEqual(reader(), "Battery")
            connect.assert_called_once()
            bus.is_closed.return_value = True
            self.assertEqual(reader(), "Battery")
            self.assertEqual(connect.call_count, 2)


class AdaptivePower(unittest.TestCase):
    def test_hot_core_and_release(self):
        p = Policy()

        def sample(peak, percent=60, limit=90, aggregate=0.125):
            p.last = p.choose(
                True, percent, aggregate, p.last or "Balanced", 25, peak, limit
            )
            return p.last

        self.assertEqual(sample(0.9), "Battery")
        self.assertEqual(sample(0, aggregate=None), "Battery")
        self.assertEqual(sample(1), "Balanced")
        for _ in range(7):
            self.assertEqual(sample(0.9), "Balanced")
        for _ in range(5):
            self.assertEqual(sample(0.85), "Balanced")
        self.assertEqual(sample(0.85), "Battery")
        self.assertEqual(sample(0.85, limit=80), "Battery")
        self.assertEqual(sample(0.85, limit=80), "Balanced")
        self.assertEqual(sample(1, percent=25), "Battery")

    def test_ticks_and_cpu_hotplug(self):
        import policy

        with tempfile.TemporaryDirectory() as d:
            stat = Path(d) / "stat"
            stat.write_text("cpu 0 0 0 0 0\ncpu0 0 0 0 0 0\ncpu1 8 0 0 10 0\nintr 12")
            old = policy.cpu(stat)
            stat.write_text(
                "cpu 100 0 0 690 10\ncpu0 100 0 0 0 0\ncpu2 1 0 0 0 0\nintr 32"
            )
            new = policy.cpu(stat)
            self.assertEqual(policy.utilization(old, new), (0.125, 1))
            self.assertEqual(policy.utilization(new, old), (None, 0))

    def test_limited_profile_is_only_reported(self):
        import policy

        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            cpu = root / "policy4"
            cpu.mkdir()
            (cpu / "scaling_driver").write_text("intel_pstate")
            (cpu / "cpuinfo_max_freq").write_text("3500000")
            ceiling = cpu / "scaling_max_freq"
            ceiling.write_text("2100000")
            self.assertIn("2.10 GHz", policy.limit_warning("Balanced", root))
            self.assertEqual(policy.limit_warning("Battery", root), "")
            self.assertEqual(ceiling.read_text(), "2100000")
            ceiling.write_text("3500000")
            self.assertEqual(policy.limit_warning("Balanced", root), "")

    def test_power_events(self):
        from unittest.mock import patch

        from gi.repository import Gio, GLib

        import policy

        callbacks = {}
        plugged = [True]
        current = ["Balanced"]
        calls = []

        def subscribe(sender, interface, name, *args):
            callbacks[name] = args[-1]

        def switch(target=None):
            if target:
                current[0] = target
                calls.append(target)
            return current[0]

        def event():
            plugged[0] = not plugged[0]
            args = GLib.Variant(
                "(sa{sv}as)",
                (
                    "org.freedesktop.UPower",
                    {"OnBattery": GLib.Variant("b", not plugged[0])},
                    [],
                ),
            )
            callbacks["PropertiesChanged"](None, None, None, None, None, args)
            return False

        def stop():
            callbacks["quit"]()
            return False

        with (
            tempfile.TemporaryDirectory() as d,
            patch.object(policy, "STATUS", Path(d) / "status"),
            patch.object(policy, "source", side_effect=lambda: (not plugged[0], 75)),
            patch.object(policy, "profile", side_effect=switch),
            patch.object(policy, "cpu", return_value={}) as cpu,
            patch.object(Gio, "bus_get_sync") as bus,
            patch.object(
                GLib,
                "unix_signal_add",
                side_effect=lambda _, sig, f: callbacks.update(quit=f),
            ),
        ):
            bus.return_value.signal_subscribe.side_effect = subscribe
            GLib.timeout_add(10, event)
            GLib.timeout_add(600, event)
            GLib.timeout_add(1200, stop)
            policy.run()
            self.assertEqual(calls, ["Battery", "Balanced"])
            cpu.assert_called_once()
            self.assertFalse(policy.STATUS.exists())
