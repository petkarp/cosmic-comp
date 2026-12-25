import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from metrics import camera, utilization, throttle_delta, pacing_summary
from power import READER


class Tests(unittest.TestCase):
    def test_pacing_summary(self):
        self.assertEqual(pacing_summary({}), 'No samples')
        samples = {'DP': [(60, 0, 16.7), (58, 2, 33.3)], 'eDP': [(100, 0, 10)]}
        self.assertEqual(pacing_summary(samples),
                         'DP  59.0 fps  ·  2 late  ·  33.3 ms worst\n'
                         'eDP  100.0 fps  ·  0 late  ·  10.0 ms worst')

    def test_overlapping_notifications(self):
        self.assertEqual(throttle_delta({0: 10, 1: 20}, {0: 12, 1: 22}), 2)
        self.assertIsNone(throttle_delta({0: 10}, {0: 2}))

    def test_compositor_clients(self):
        from metrics import compositor_clients
        with tempfile.TemporaryDirectory() as root:
            files = {}
            for pid, name in enumerate(['cosmic-comp', 'cosmic-term', None]):
                path = Path(root, str(pid))
                path.mkdir()
                if name:
                    (path/'comm').write_text(name + '\n')
                files[pid] = path/'fdinfo'/'3'
            self.assertEqual(compositor_clients(files), {0})

    def test_cycles(self):
        a = {(1,'vcs'): (30,100), (2,'vcs'): (50,100)}
        b = {(1,'vcs'): (35,200), (2,'vcs'): (53,200)}
        self.assertEqual(utilization(a,b,'vcs'), 8)
        self.assertIsNone(utilization(b,a,'vcs'))
        self.assertIsNone(utilization(a,b,'rcs'))

    @patch('metrics.subprocess.check_output')
    def test_camera(self, cmd):
        info = dict(props={'media.class':'Video/Source', 'device.api':'v4l2'},
                    state='running', params={'Format':[dict(
                        size=dict(width=1920,height=1080),framerate=dict(num=30,denom=1))]})
        cmd.return_value = json.dumps([dict(info=info)])
        self.assertEqual(camera(), '1920 × 1080  ·  30 fps')
        info['state']='idle'
        cmd.return_value = json.dumps([dict(info=info)])
        self.assertEqual(camera(), 'Inactive')

    def test_power_reader_without_privileges(self):
        # Use fixture files instead of RAPL. Verify rollover and shutdown on EOF.
        with tempfile.TemporaryDirectory() as root:
            d = Path(root,'intel-rapl:0')
            d.mkdir()
            for name,value in [('name','package-0'),('max_energy_range_uj','100000000'),('energy_uj','90000000')]:
                (d/name).write_text(value)
            script = READER.replace('/sys/class/powercap',root)
            script = script.replace("int(os.environ['PKEXEC_UID'])",'os.getuid()').replace('os.setgroups([])','pass')
            with subprocess.Popen([sys.executable,'-I','-S','-u','-c',script,'--energy'],stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE,text=True) as child:
                first = child.stdout.readline().split()
                self.assertEqual(first[:2], ['-', '-'])
                (d/'energy_uj').write_text('2000000')
                watts,psys,end,package,platform=child.stdout.readline().split()
                self.assertEqual(package, first[2] + ',12000000')
                self.assertEqual(platform, '-')
                child.stdin.close()
                self.assertEqual(child.wait(timeout=2),0)
                self.assertEqual(psys,'-')
                self.assertAlmostEqual(float(watts),12,delta=1)

class EnergyTests(unittest.TestCase):
    def test_counter_intervals(self):
        import csv
        from energy import Recording
        with tempfile.TemporaryDirectory() as root:
            r = Recording(Path(root))
            r.start = 10
            r.add_counters(10.5, '9.5,10000000', '-')
            r.append(10.5, dict(battery_W=None))
            r.add_counters(12, '10.5,12000000', '10.5,18000000')
            r.add_counters(12, '10.5,12000000', '10.5,18000000')
            r.add_counters(17, '12,50000000', '-')
            r.add_counters(18, '17,7000000', '-')
            r.append(18, dict(battery_W=None))
            self.assertIn('Platform  ·  18 J', r.summary())
            self.assertIn('12.00 W avg', r.summary())
            r.close()
            with open(r.file.name) as f:
                first, last = csv.DictReader(f)
            self.assertEqual(first['package_J'], '')
            self.assertEqual(float(last['package_J']), 19)
            self.assertEqual(float(last['package_s']), 2.5)
            self.assertEqual(float(last['platform_J']), 18)
            self.assertEqual(float(last['platform_s']), 1.5)

    def test_discharge_only(self):
        from energy import battery
        with tempfile.TemporaryDirectory() as root:
            path = Path(root)
            (path/'power_now').write_text('8250000')
            (path/'status').write_text('Charging')
            self.assertIsNone(battery(path)['battery_W'])
            (path/'status').write_text('Discharging')
            self.assertEqual(battery(path)['battery_W'], 8.25)

    def test_discontinuities(self):
        import csv
        from energy import Recording
        with tempfile.TemporaryDirectory() as root:
            session = Recording(Path(root))
            for stamp, power in [(0,8),(2,10),(3,None),(4,10),(40,12),(41,8)]:
                session.append(stamp, dict(battery_W=power))
            session.close()
            self.assertEqual(session.seconds, 3)
            self.assertEqual(session.joules, 28)
            path = Path(session.file.name)
            self.assertEqual(path.stat().st_mode & 0o077, 0)
            with path.open() as f:
                rows = list(csv.DictReader(f))
            self.assertEqual(len(rows), 6)
            self.assertAlmostEqual(float(rows[-1]['battery_Wh']), 28/3600, places=6)
