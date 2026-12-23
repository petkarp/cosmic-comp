# SPDX-License-Identifier: GPL-3.0-only
import unittest
from latency import effective_target, key, stage


class LatencyTests(unittest.TestCase):
    def test_deadline_locations(self):
        frame = dict(scheduled_ns=10, planned_ns=20, start_ns=30, renderer_ns=40,
                     elements_ns=50, draw_ns=60, sync_start_ns=70, queue_ns=80,
                     submitted_ns=90)
        for deadline, label in [
            (5, 'scheduled after refresh'), (15, 'timer planned after refresh'),
            (25, 'timer dispatched after refresh'), (35, 'renderer acquisition'),
            (45, 'scene preparation'), (55, 'draw and postprocessing'),
            (65, 'feedback preparation'), (75, 'explicit fence wait'),
            (85, 'queue_frame call'), (95, 'queue_frame returned before refresh'),
        ]:
            with self.subTest(deadline=deadline):
                self.assertEqual(stage(frame, deadline), label)
        frame['sync_start_ns'] = 0
        self.assertEqual(stage(frame, 75), 'feedback preparation')

    def test_stale_target_requires_contiguous_early_feedback(self):
        previous = dict(presented_ns=100, hw_clock=1, dropped=0)
        frame = dict(target_ns=100, scheduled_ns=99, dropped=0)
        self.assertEqual(effective_target(frame, previous, 16), 116)
        self.assertEqual(effective_target(frame, None, 16), 100)
        for changes in (dict(scheduled_ns=100), dict(scheduled_ns=84), dict(dropped=1)):
            self.assertEqual(effective_target(frame | changes, previous, 16), 100)
        self.assertEqual(effective_target(frame | dict(target_ns=116), previous, 16), 116)

    def test_sequence_reuse(self):
        self.assertNotEqual(key(dict(sequence=100, presented_ns=123)),
                            key(dict(sequence=100, presented_ns=234)))
