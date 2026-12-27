# SPDX-License-Identifier: GPL-3.0-only
"""Edit flat COSMIC animation records, retaining comments and omitted defaults."""

import os
import re
import tempfile
from pathlib import Path

from policy import CONFIG

FILE = CONFIG / "cosmic/com.system76.CosmicComp/v1/animations"
TIMES = {
    "window_open_ms": ("Open window", 110),
    "window_close_ms": ("Close tiled window", 180),
    "floating_close_ms": ("Close floating window", 140),
    "resize_ms": ("Resize tiles", 180),
    "close_reflow_ms": ("Fill a closed tile", 260),
    "minimize_ms": ("Minimize", 380),
    "restore_ms": ("Restore", 340),
    "workspace_ms": ("Switch workspace", 180),
    "focus_ms": ("Focus border", 100),
}
CURVES = ["Smooth", "Linear", "EaseInOut", "Spring"]
OPTIONS = {
    "minimize_style": ["Genie", "Scale"],
    "open_curve": CURVES,
    "workspace_curve": CURVES,
}
DEFAULTS = {k: str(v) for k, (_, v) in TIMES.items()}
DEFAULTS.update(
    minimize_style="Genie",
    open_curve="Smooth",
    workspace_curve="EaseInOut",
    live_resize="true",
    auto_battery_saver="true",
    battery_saver="false",
    reduce_motion="false",
)
FIELD = re.compile(r"(\w+)\s*:\s*(\w+)\s*(,|(?=\)))")


def atomic(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as f:
        try:
            f.write(text)
            f.flush()
            os.replace(f.name, path)
        finally:
            Path(f.name).unlink(missing_ok=True)


def parse(text):
    # Mask comments without moving offsets into the original file.
    plain = re.sub(r"//[^\n]*", lambda m: " " * len(m[0]), text)
    if not plain.strip().startswith("(") or not plain.strip().endswith(")"):
        raise ValueError("Unrecognized animation file. Original preserved.")
    found = {}
    pos = plain.index("(") + 1
    while plain[pos:].strip() != ")":
        pos += len(plain[pos:]) - len(plain[pos:].lstrip())
        match = FIELD.match(plain, pos)
        if not match:
            raise ValueError("Unsupported animation syntax. Original preserved.")
        key, value, _ = match.groups()
        valid = value in OPTIONS.get(key, ("true", "false"))
        if key in TIMES:
            valid = value.isdecimal() and 1 <= int(value) <= 2000
        if key not in DEFAULTS or key in found or not valid:
            raise ValueError(f"Check the animation setting {key}. Original preserved.")
        found[key] = match
        pos = match.end()
    return found


def read(path=FILE):
    return path.read_text() if path.exists() else "(\n)\n"


def values(text):
    return DEFAULTS | {k: m[2] for k, m in parse(text).items()}


def update(text, edits):
    fields = parse(text)
    changes = []
    missing = []
    for key, value in edits.items():
        if key in fields:
            changes.append((*fields[key].span(2), value))
        elif DEFAULTS[key] != value:
            missing.append(f"    {key}: {value},\n")
    for start, end, value in sorted(changes, reverse=True):
        text = text[:start] + value + text[end:]
    if missing:
        start = re.sub(r"//[^\n]*", lambda m: " " * len(m[0]), text).index("(") + 1
        text = text[:start] + "\n" + "".join(missing) + text[start:]
    parse(text)
    return text


def save(before, edits, path=FILE):
    after = update(before, edits)
    if read(path) != before:
        raise ValueError(
            "Settings changed elsewhere. Reopen this window before saving."
        )
    if after != before:
        if path.exists():
            atomic(path.with_name("animations.slop-backup"), before)
        atomic(path, after)
    return after
