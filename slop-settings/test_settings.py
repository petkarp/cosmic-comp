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
