# SPDX-License-Identifier: GPL-3.0-only
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from latency import draw_summary, effective_target, idle_summary, key, pending_flip, rows, stage, stage_times


class LatencyTests(unittest.TestCase):
    def test_pending_flip_requires_consecutive_frames(self):
        previous = dict(sequence=2**32-1, submitted_ns=5, callback_ns=10, dropped=1)
        frame = dict(sequence=0, scheduled_ns=11, dropped=1)
        probe = dict(commit_ns=8)
        self.assertTrue(pending_flip(probe, frame, previous))
        for change in (dict(sequence=1), dict(dropped=2), dict(scheduled_ns=9)):
            self.assertFalse(pending_flip(probe, frame | change, previous))
        for commit in (4, 10, 11):
            self.assertFalse(pending_flip(dict(commit_ns=commit), frame, previous))

    def test_optional_attribution_is_ignored(self):
        with TemporaryDirectory() as d:
            path = Path(d) / 'trace.csv'
            path.write_text('sequence,client_commits,hw_clock\n1,,1\n2,42:3,1\n')
            self.assertEqual(list(rows(path)), [dict(sequence=i, hw_clock=1) for i in (1, 2)])
            path.write_text('sequence,client_commits,hw_clock\n1,,broken\n')
            with self.assertRaises(ValueError):
                list(rows(path))

    def test_stage_times_skip_missing_and_reversed_timestamps(self):
        frame = dict(scheduled_ns=1, planned_ns=1000001, start_ns=900000,
                     queue_ns=4000000, submitted_ns=4500000, sync_start_ns=0)
        self.assertEqual(dict(stage_times(frame)), {'planned wait': 1.0, 'queue call': 0.5})

    def test_idle_uses_observed_gaps_and_skips_warmup(self):
        rows = [dict(presented_ns=0),
                dict(commit_ns=19_000_000, presented_ns=20_000_000, refresh_ns=10_000_000),
                dict(commit_ns=60_000_000, presented_ns=70_000_000, refresh_ns=10_000_000)]
        first, second = idle_summary(rows)
        self.assertIn('Idle intervals since prior presentation = 1', first)
        self.assertIn('median 1.00 ms', first)
        self.assertIn('Idle intervals since prior presentation = 4', second)
        self.assertIn('1 beyond one refresh', second)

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

    def test_render_stage_and_damage_buckets(self):
        frame = dict(scheduled_ns=1, planned_ns=2, start_ns=3, renderer_ns=4,
                     elements_ns=5, capture_ns=6, render_ns=7, draw_ns=5000007,
                     primary_changed=1, damage_pixels=1, blur_count=0)
        self.assertEqual(stage(frame, 6), 'capture preparation')
        self.assertEqual(stage(frame, 7), 'output setup and postprocessing')
        self.assertEqual(stage(frame, 8), 'render_frame')
        report = list(draw_summary([frame]))
        self.assertEqual(len(report), 2)
        self.assertIn('1–4096 px', report[0])
        self.assertIn('1 over 4 ms', report[0])
        self.assertIn('no blur', report[1])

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
