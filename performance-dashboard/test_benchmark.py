# SPDX-License-Identifier: GPL-3.0-only
from io import StringIO
import unittest

from benchmark import pacing
from planes import summarize


class PerformanceTests(unittest.TestCase):
    def test_pacing_counts_long_intervals(self):
        fps, p95, worst, late = pacing([(10_000_000, 10_000_000, 7)] * 98 +
                                      [(20_000_000, 10_000_000, 7)])
        self.assertEqual((fps, p95, worst, late), (99, 10, 20, 1))

    def test_variable_period(self):
        self.assertIsNone(pacing([(10, 10, 7), (20, 20, 7)])[3])
        self.assertIsNone(pacing([(10, 0, 7)])[3])

    def test_plane_assignments(self):
        data = StringIO('fullscreen,primary_direct,overlays,overlay_allowed,postprocess\n'
                        '1,1,0,0,0\n1,0,2,1,0\n0,0,0,1,0\n0,1,0,0,1\n0,1')
        counts = summarize(data)
        self.assertEqual(counts['fullscreen'], 2)
        self.assertEqual(counts['fullscreen', 'used'], 1)
        self.assertEqual(counts['fullscreen', 'direct'], 1)
        self.assertEqual(counts['desktop', 'direct'], 0)
        self.assertEqual(counts['desktop', 'allowed'], 1)
        self.assertEqual(counts['postprocessed'], 1)

    def test_single_element_is_a_subset_and_counts_each_plane_once(self):
        counts = summarize(StringIO(
            'fullscreen,primary_direct,overlays,overlay_allowed,postprocess,elements_count\n'
            '1,0,1,1,0,1\n1,0,0,1,0,1\n1,1,0,1,0,1\n1,0,2,1,0,3\n0,0,0,1,0,1\n'))
        self.assertEqual(counts['fullscreen'], 4)
        self.assertEqual(counts['fullscreen-single'], 3)
        for key in ('direct', 'used', 'composited'):
            self.assertEqual(counts['fullscreen-single', key], 1)

    def test_legacy_trace_is_not_direct_evidence(self):
        with self.assertRaises(ValueError):
            summarize(StringIO('primary_changed,overlays\n0,0\n'))
