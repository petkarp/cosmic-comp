# SPDX-License-Identifier: GPL-3.0-only
"""Minute totals. Store only opted-in samples, without PIDs or arguments."""
from collections import Counter
import os
from pathlib import Path
import sqlite3
import time

DOMAINS = ('Package', 'Platform', 'Cores', 'Uncore', 'Memory')
# Intel RAPL PP1 is named uncore by powercap and GPU by perf.
LABELS = {'Uncore': 'GPU (PP1)'}
WEEK = 7 * 86400


def location():
    return Path(os.environ.get('XDG_STATE_HOME') or Path.home()/'.local/state') / 'cosmic-performance' / 'power.sqlite'


class History:
    def __init__(self, path=None):
        path = path or location()
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        path.touch(mode=0o600, exist_ok=True)
        self.db = sqlite3.connect(path, timeout=1)
        self.db.execute('''CREATE TABLE IF NOT EXISTS energy(
            minute INTEGER, kind TEXT, name TEXT, wh REAL, seconds REAL,
            PRIMARY KEY(minute,kind,name)) WITHOUT ROWID''')
        self.db.execute("""CREATE TABLE IF NOT EXISTS health(
            minute INTEGER PRIMARY KEY, percent REAL)""")
        self.minute = None
        self.health = None
        self.energy = Counter()
        self.seconds = Counter()
        self.prune(time.time())

    def prune(self, now):
        with self.db:
            self.db.execute('DELETE FROM energy WHERE minute < ?', (int(now)-WEEK,))
            self.db.execute('DELETE FROM health WHERE minute < ?', (int(now)-WEEK,))

    def add(self, now, dt, values, shares, health=None):
        if not 0 < dt < 4:
            return
        minute = int(now // 60) * 60
        if self.minute != minute:
            self.flush()
            self.minute = minute
            self.health = health
        for name, value in zip(DOMAINS, values):
            if value is not None:
                self.energy['component', name] += value * dt / 3600
                self.seconds['component', name] += dt
        for name, wh in shares.items():
            self.energy['app', name] += wh

    def flush(self):
        if self.minute is None:
            return
        with self.db:
            if self.health is not None:
                self.db.execute('INSERT OR REPLACE INTO health VALUES(?,?)',
                                (self.minute, self.health))
            self.db.execute('DELETE FROM health WHERE minute < ?', (self.minute-WEEK,))
            self.db.executemany('''INSERT INTO energy VALUES(?,?,?,?,?)
                ON CONFLICT(minute,kind,name) DO UPDATE SET
                wh=wh+excluded.wh, seconds=seconds+excluded.seconds''',
                [(self.minute, *key, wh, self.seconds[key]) for key, wh in self.energy.items()])
            self.db.execute('DELETE FROM energy WHERE minute < ?', (self.minute-WEEK,))
        self.energy.clear()
        self.seconds.clear()

    def close(self):
        try:
            self.flush()
        finally:
            self.db.close()


def summary(path=None):
    path = path or location()
    if not path.exists():
        return 'No saved samples yet.'
    db = sqlite3.connect(path, timeout=0.1)
    try:
        with db:
            db.execute("DELETE FROM energy WHERE minute < ?", (int(time.time())-WEEK,))
            if db.execute("SELECT 1 FROM sqlite_master WHERE name='health'").fetchone():
                db.execute("DELETE FROM health WHERE minute < ?", (int(time.time())-WEEK,))
        lines = []
        for kind, title in [('component', 'Components · overlapping readings'),
                            ('app', 'Top apps · estimated CPU core energy')]:
            rows = db.execute('''SELECT name,sum(wh),sum(seconds) FROM energy
                WHERE minute>=? AND kind=? GROUP BY name ORDER BY sum(wh) DESC LIMIT 10''',
                (int(time.time())-WEEK, kind)).fetchall()
            if rows:
                lines.append(title)
                for name, wh, seconds in rows:
                    if kind == "component":
                        name = LABELS.get(name, name)
                    avg = f'   ·   {wh*3600/seconds:.2f} W avg' if seconds else ''
                    lines.append(f'{name}    {wh:.5f} Wh{avg}')
                lines.append('')
        return '\n'.join(lines) or 'No saved samples yet.'
    finally:
        db.close()


def series(name, hours, path=None, now=None):
    """Time-weighted bucket averages. Keep unobserved periods empty."""
    path = path or location()
    step = {1:60, 24:900, 168:3600}[hours]
    end = int((time.time() if now is None else now)//step + 1)*step
    start = end - hours*3600
    values = [None] * ((end-start)//step)
    if path.exists():
        db = sqlite3.connect(path.resolve().as_uri()+'?mode=ro', uri=True, timeout=.1)
        try:
            if name == 'Health':
                if db.execute("SELECT 1 FROM sqlite_master WHERE name='health'").fetchone():
                    for i, v in db.execute('''SELECT (minute-?)/?, avg(percent) FROM health
                            WHERE minute>=? AND minute<? GROUP BY 1''',(start,step,start,end)):
                        values[i] = v
            else:
                for i, v in db.execute('''SELECT (minute-?)/?, 3600*sum(wh)/sum(seconds)
                        FROM energy WHERE kind='component' AND name=? AND minute>=?
                        AND minute<? AND seconds>0 GROUP BY 1''',(start,step,name,start,end)):
                    values[i] = v
        finally:
            db.close()
    return start, step, values
