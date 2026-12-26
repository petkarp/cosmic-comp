# SPDX-License-Identifier: GPL-3.0-only
from io import StringIO
import unittest

from redraws import correlate


class Redraws(unittest.TestCase):
    def test_group_simultaneous_clients_and_exclude_non_desktop(self):
        rows = StringIO('start_ns,damage_pixels,primary_direct,postprocess,fullscreen\n'
                        '30000000,400,0,0,0\n30000000,40,0,0,0\n'
                        '30000000,200,0,1,0\n30000000,200,1,0,0\n'
                        '30000000,200,0,0,1\n30000000,0,0,0,0\n'
                        '80000000,20,0,0,0\n100000000,100,0,0,0\n110000000,30')
        frames, pixels = correlate(rows, 0, [11000000,35000000,100000000],
                                   [{'a'}, {'a', 'b'}, {'c'}])
        self.assertEqual(frames, {('a','b'):2, ():1, ('<unmatched>',):1})
        self.assertEqual(pixels, {('a','b'):440, ('<unmatched>',):20})

    def test_missing_columns(self):
        with self.assertRaises(ValueError):
            correlate(StringIO('bad\n'), 0, [1], [set()])


class CommitAttribution(unittest.TestCase):
    def test_compositor_sources(self):
        from sources import summarize
        rows = StringIO('source_trace,client_commits,overflow_commits,damage_pixels,primary_direct,'
                        'postprocess,cursor_changed,overlays_changed,animations,fullscreen,dropped\n'
                        '1,21:3|15:1,0,500,0,0,0,0,1,0,0\n'
                        '1,15:1|21:1,0,100,0,0,0,0,0,0,0\n'
                        '1,,0,0,0,0,1,0,0,0,0\n'
                        '1,0:1,2,0,0,0,1,1,0,0,1\n'
                        '1,,0,0,0,0,0,0,0,1,1\n'
                        '0,,0,0,0,0,0,0,0,0,1\n1,123:2')
        counts, groups, pixels, zero = summarize(rows)
        self.assertEqual(groups['15 + 21'], 2)
        self.assertEqual(pixels['15 + 21'], 600)
        self.assertEqual(counts['commits'], 9)
        self.assertEqual(counts['desktop'], 4)
        self.assertEqual(counts['disabled'], 1)
        self.assertEqual(counts['excluded'], 1)
        self.assertEqual(counts['dropped'], 1)
        self.assertEqual(zero, {'cursor':1, 'cursor + overlay':1})

    def test_names_are_optional_and_control_characters_removed(self):
        from pathlib import Path
        import tempfile
        from sources import current_names
        with tempfile.TemporaryDirectory() as root:
            proc = Path(root)
            (proc/'17').mkdir()
            (proc/'17'/'comm').write_text('app\x1b\n')
            self.assertEqual(current_names('17 + 20 + others', proc), 'app (17) + 20 + others')
