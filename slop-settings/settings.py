#!/usr/bin/python3
# SPDX-License-Identifier: GPL-3.0-only
import subprocess
import sys

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, GLib, Gtk

import motion
import policy


def group(page, title, description=None):
    g = Adw.PreferencesGroup(title=title)
    if description:
        g.set_description(description)
    page.add(g)
    return g


def spin(g, title, value, low, high, step):
    row = Adw.SpinRow.new_with_range(low, high, step)
    row.set_title(title)
    row.set_value(value)
    g.add(row)
    return row


def toggle(g, title, subtitle, active):
    row = Adw.SwitchRow(title=title, subtitle=subtitle, active=active)
    g.add(row)
    return row


def action(g, title, func):
    button = Gtk.Button(label=title, valign=Gtk.Align.CENTER)
    button.add_css_class("suggested-action")
    button.connect("clicked", lambda *_: func())
    g.set_header_suffix(button)
    return button


def service(*args):
    return subprocess.run(
        ["systemctl", "--user", *args, policy.SERVICE],
        capture_output=True,
        text=True,
        timeout=22,
        check=False,
    )


class Settings(Adw.PreferencesWindow):
    def __init__(self, app):
        super().__init__(
            application=app,
            title="COSMIC SLOP Settings",
            default_width=700,
            default_height=760,
            search_enabled=True,
        )
        self.controls = {}
        self.power_page()
        self.dock_page()
        try:
            self.motion_page()
        except (ValueError, OSError) as exc:
            self.notice(str(exc))
        self.refresh()
        timer = GLib.timeout_add_seconds(5, self.refresh)
        self.connect("close-request", lambda *_: GLib.source_remove(timer) and False)

    def notice(self, text):
        self.add_toast(Adw.Toast(title=text))

    def page(self, name, icon):
        page = Adw.PreferencesPage(title=name, icon_name=icon)
        self.add(page)
        return page

    def power_page(self):
        page = self.page("Power", "battery-good-symbolic")
        g = group(page, "This laptop")
        self.battery = Adw.ActionRow(title="Battery")
        self.battery_value = Gtk.Label()
        self.battery_value.add_css_class("title-2")
        self.battery.add_suffix(self.battery_value)
        g.add(self.battery)
        g = group(
            page,
            "Adaptive power",
            "Uses System76 power profiles. Battery mode limits CPU performance and disables Turbo on this laptop.",
        )
        self.automatic = toggle(
            g,
            "Manage power on battery",
            "Restore the previous profile on AC. A manual profile change takes priority until you plug in.",
            service("is-active", "--quiet").returncode == 0,
        )
        self.automatic.connect("notify::active", self.change_policy)
        self.low = spin(
            g, "Stay in Battery mode below (%)", policy.threshold(), 5, 80, 5
        )
        self.low.connect("notify::value", self.save_threshold, "low_percent")
        self.core = spin(
            g, "Boost when one core reaches (%)", policy.core_threshold(), 60, 100, 5
        )
        self.core.connect("notify::value", self.save_threshold, "core_percent")
        g = group(page, "How it adapts")
        for name, detail in [
            (
                "Battery",
                "Default when unplugged. Also used after one minute at 25% CPU or less with no busy core.",
            ),
            (
                "Balanced",
                "Used above the low battery threshold after two 10-second samples at 55% total CPU or the single-core threshold.",
            ),
            (
                "Plugged in",
                "Automatic switching pauses. Your normal power settings apply.",
            ),
        ]:
            g.add(Adw.ActionRow(title=name, subtitle=detail))

    def refresh(self):
        try:
            unplugged, percent = policy.source()
            self.battery_value.set_text(f"{percent}%")
            label = "On battery" if unplugged else "Plugged in"
            if self.automatic.get_active():
                if policy.STATUS.exists():
                    label = policy.STATUS.read_text()
                else:
                    label += " · checking controller"
            else:
                label += " · manual profiles"
            self.battery.set_subtitle(GLib.markup_escape_text(label))
        except (OSError, ValueError) as exc:
            self.battery.set_subtitle(GLib.markup_escape_text(str(exc)))
        return True

    def change_policy(self, row, *_):
        enabled = row.get_active()
        try:
            result = service("enable" if enabled else "disable", "--now")
            if result.returncode:
                raise ValueError(result.stderr[:160])
            self.refresh()
        except (OSError, ValueError, subprocess.SubprocessError) as exc:
            row.handler_block_by_func(self.change_policy)
            row.set_active(not enabled)
            row.handler_unblock_by_func(self.change_policy)
            self.notice(str(exc))

    def save_threshold(self, row, spec, key):
        try:
            motion.atomic(policy.ROOT / key, f"{round(row.get_value())}\n")
        except OSError as exc:
            self.notice(str(exc))

    def dock_page(self):
        page = self.page("Dock", "view-grid-symbolic")
        g = group(
            page,
            "Window peek",
            "Hover over a running app for thumbnails. Rest on a thumbnail to see a larger still image without changing focus.",
        )
        path = policy.ROOT / "peek_ms"
        try:
            delay = int(path.read_text())
        except (ValueError, OSError):
            delay = 350
        self.peek = toggle(
            g,
            "Show a larger preview",
            "Move away to dismiss it. Click the thumbnail to activate the window.",
            delay != 0,
        )
        self.delay = spin(g, "Hover delay (ms)", delay or 350, 100, 2000, 50)
        self.delay.set_sensitive(delay != 0)
        self.peek.connect("notify::active", self.change_peek)
        self.delay.connect("notify::value", self.change_peek)

    def change_peek(self, *_):
        on = self.peek.get_active()
        self.delay.set_sensitive(on)
        try:
            motion.atomic(
                policy.ROOT / "peek_ms",
                str(round(self.delay.get_value()) if on else 0) + "\n",
            )
        except OSError as exc:
            self.notice(str(exc))

    def motion_page(self):
        self.before = motion.read()
        values = motion.values(self.before)
        page = self.page("Animations", "preferences-desktop-display-symbolic")
        g = group(
            page,
            "Window motion",
            "Apply changes to the running compositor. Durations are in milliseconds.",
        )
        action(g, "Apply", self.apply_motion)
        for key, title, desc in [
            (
                "live_resize",
                "Live resize",
                "Follow the divider while applications redraw.",
            ),
            (
                "auto_battery_saver",
                "Shorter animations on battery",
                "Limit durations to 120 ms and use Scale while unplugged.",
            ),
            (
                "battery_saver",
                "Always shorten animations",
                "Apply the same limit on AC power.",
            ),
            (
                "reduce_motion",
                "Reduce motion",
                "Use minimal durations and Scale on all power sources.",
            ),
        ]:
            self.controls[key] = toggle(g, title, desc, values[key] == "true")
        g = group(page, "Style and easing")
        for key, title in [
            ("minimize_style", "Minimize and restore"),
            ("open_curve", "Window opening"),
            ("workspace_curve", "Workspace switching"),
        ]:
            items = motion.OPTIONS[key]
            model = Gtk.StringList.new(
                ["Ease in and out" if i == "EaseInOut" else i for i in items]
            )
            row = Adw.ComboRow(
                title=title, model=model, selected=items.index(values[key])
            )
            self.controls[key] = row
            g.add(row)
        g = group(page, "Timing")
        action(g, "Apply", self.apply_motion)
        for key, (title, _) in motion.TIMES.items():
            self.controls[key] = spin(g, title, int(values[key]), 1, 2000, 5)
        g = group(page, "Defaults", "Review the defaults before applying them.")
        action(g, "Load defaults", self.defaults)

    def defaults(self):
        for key, row in self.controls.items():
            value = motion.DEFAULTS[key]
            if key in motion.TIMES:
                row.set_value(int(value))
            elif key in motion.OPTIONS:
                row.set_selected(motion.OPTIONS[key].index(value))
            else:
                row.set_active(value == "true")
        self.notice("Defaults loaded. Select Apply to save.")

    def apply_motion(self):
        edits = {}
        for key, row in self.controls.items():
            if key in motion.TIMES:
                edits[key] = str(round(row.get_value()))
            elif key in motion.OPTIONS:
                edits[key] = motion.OPTIONS[key][row.get_selected()]
            else:
                edits[key] = str(row.get_active()).lower()
        try:
            self.before = motion.save(self.before, edits)
            self.notice("Animation settings saved")
        except (OSError, ValueError) as exc:
            self.notice(str(exc))


def activate(app):
    (app.get_active_window() or Settings(app)).present()


if __name__ == "__main__":
    app = Adw.Application(application_id="io.github.petkarp.CosmicSlop")
    app.connect("activate", activate)
    sys.exit(app.run(sys.argv))
