"""A layer may move without a new client buffer, or repaint without moving."""

import tempfile
import unittest
from pathlib import Path

from report import geometry_changes, trace


class FrameTests(unittest.TestCase):
    def test_changed_bounds_and_buffer_reuse(self):
        frames = [
            (0.0, 10, "a", 0, 0),
            (0.1, 11, "a", 0, 0),
            (0.2, 12, "b", 50, 60),
            (0.3, 12, "c", 50, 60),
            (0.4, 13, "a", 50, 60),
        ]
        both = (0.2, 12, 50, 60)
        self.assertEqual(geometry_changes(frames, True, 0.1, 0.4), [both])
        self.assertEqual(
            geometry_changes(frames, False, 0.1, 0.4), [(0.1, 11, 0, 0), both]
        )

    def test_excludes_unpresented_builds_and_separates_clients(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "sway.log"
            log.write_text(
                "layer 1 23 45 0 0 1 1 1 a 0 0 1 1 0 0\n"
                "layer 2 23 45 0 0 1 1 2 b 1 0 2 1 3 4\n"
                "layer 2 24 45 0 0 1 1 3 c 0 0 1 1 0 0\n"
                "present 2 1.23\n"
            )
            self.assertEqual(trace(log)[23], [(1.23, "45", (1, 0, 2, 1), "b", 3, 4)])
