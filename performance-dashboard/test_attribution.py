# SPDX-License-Identifier: GPL-3.0-only
from pathlib import Path
import tempfile
import time
import unittest

from attribution import Attribution, snapshot
from history import History, WEEK, summary


class Estimates(unittest.TestCase):
    def test_share_and_reuse(self):
        meter = Attribution()
        def sample(ticks, start=1):
            return ticks*4, {(42, start): ('app', ticks)}
        self.assertEqual(meter.sample(sample(0), '-', 1), [])
        rows = meter.sample(sample(2), '1,8000000', 3)
        self.assertEqual(rows[0][:3], ('app',42,1.0))
        self.assertAlmostEqual(rows[0][3], 2/3600)
        self.assertEqual(meter.sample(sample(4,2), '3,8000000', 4), [])
        self.assertEqual(meter.sample(sample(6,2), '5,8000000', 6), [])
        self.assertFalse(meter.shares)

    def test_bounded_and_all_apps(self):
        meter = Attribution()
        for i in range(2):
            rows = meter.sample((i, {(pid,1): ('test',i) for pid in range(10)}),
                                '1,3600000', i+1)
        self.assertEqual(len(rows),5)
        self.assertAlmostEqual(meter.shares['test'],0.001)

    def test_proc(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            (root/'stat').write_text('cpu  1 2 3 4 5')
            (root/'9').mkdir()
            (root/'9/stat').write_text('9 (a) b) S ' + '0 '*10 + '7 8 ' + '0 '*6 + '23')
            self.assertEqual(snapshot(root), (6, {(9,23): ('a) b',15)}))

    def test_history(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d)/'power.sqlite'
            self.assertIn('No saved', summary(path))
            self.assertFalse(path.exists())
            now = int(time.time()//60)*60
            for _ in range(2):
                db = History(path)
                db.add(now, 2, [9,None,4,None,None], {'app':.001})
                db.add(now, 5, [2], {'app':1})
                db.close()
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            text = summary(path)
            self.assertIn('0.01000 Wh',text)
            self.assertIn('0.00200 Wh',text)
            self.assertNotIn('Platform',text)
            db = History(path)
            db.prune(now + WEEK + 1)
            db.close()
            self.assertIn('No saved', summary(path))


class Reader(unittest.TestCase):
    def test_components(self):
        from power import READER
        import sys
        import subprocess
        with tempfile.TemporaryDirectory() as d:
            for i, name in enumerate(('core','uncore','dram')):
                folder = Path(d)/f'intel-rapl:0:{i}'
                folder.mkdir()
                (folder/'name').write_text(name)
                (folder/'max_energy_range_uj').write_text('100000000')
                (folder/'energy_uj').write_text('0')
            script = READER.replace('/sys/class/powercap',d)
            script = script.replace("int(os.environ['PKEXEC_UID'])",'os.getuid()').replace('os.setgroups([])','pass')
            with subprocess.Popen([sys.executable,'-I','-S','-u','-c',script,'--parts'],
                                  stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True) as child:
                first = child.stdout.readline().split()
                for i in range(2):
                    (Path(d)/f'intel-rapl:0:{i}/energy_uj').write_text(str((i+1)*1000000))
                row = child.stdout.readline().split()
                child.stdin.close()
                self.assertEqual(child.wait(timeout=2),0)
                self.assertEqual(row[8], first[2]+',1000000')
                self.assertEqual(row[7],'-')
                self.assertAlmostEqual(float(row[5]),1,delta=.2)
                self.assertAlmostEqual(float(row[6]),2,delta=.4)


class TrendTests(unittest.TestCase):
    def test_weighted_with_gaps(self):
        from history import series
        with tempfile.TemporaryDirectory() as d:
            path = Path(d)/'power.sqlite'
            now = int(time.time()//3600)*3600
            db = History(path)
            db.add(now-3600,1,[2],{},60)
            db.add(now-3540,3,[10],{},60)
            db.close()
            self.assertEqual(series('Package',168,path,now)[2][-2:], [8,None])
            self.assertEqual(series('Health',168,path,now)[2][-2:], [60,None])
            self.assertIsNone(series('Package',1,path,now)[2][-1])

    def test_legacy(self):
        import sqlite3
        from history import series
        with tempfile.TemporaryDirectory() as d:
            path = Path(d)/'power.sqlite'
            db = sqlite3.connect(path)
            db.execute('CREATE TABLE energy(minute INTEGER,kind TEXT,name TEXT,wh REAL,seconds REAL, PRIMARY KEY(minute,kind,name))')
            db.execute("INSERT INTO energy VALUES(?,'component','Uncore',0.001,18)",(int(time.time()//60)*60,))
            db.commit()
            db.close()
            self.assertFalse(any(series('Health',24,path)[2]))
            self.assertIn('GPU (PP1)',summary(path))
            History(path).close()
            self.assertAlmostEqual(series('Uncore',24,path)[2][-1],.2)

    def test_health(self):
        from energy import battery
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            (root/'energy_full').write_text('34830000')
            (root/'energy_full_design').write_text('0')
            self.assertIsNone(battery(root)['health_pct'])
            (root/'energy_full_design').write_text('58020000')
            (root/'cycle_count').write_text('183')
            self.assertEqual(round(battery(root)['health_pct'],1),60.0)
            self.assertEqual(battery(root)['cycles'],183)
