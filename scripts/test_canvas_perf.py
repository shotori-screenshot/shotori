"""Compositor-free tests for the canvas performance gate."""

from contextlib import redirect_stdout
from io import StringIO
import unittest

from canvas_perf import NAMES, compare, summarize
from canvas_trace import measure, read_trace


def report(fps=120, gap=8.3, motions=1000):
    rows = {
        name: {"fps": fps, "p95_ms": gap, "max_ms": 40, "motions": motions}
        for name in NAMES
    }
    return {"environment": {"suite": 1}, "runs": [rows]}


class ComparisonTests(unittest.TestCase):
    def test_thresholds_and_median(self):
        base = report()
        with redirect_stdout(StringIO()):
            self.assertEqual(compare(report(109, 10), base), 0)
            self.assertEqual(compare(report(105), base), 1)
            self.assertEqual(compare(report(gap=12), base), 1)
            noisy = report()
            noisy["runs"] += report()["runs"] + report(35)["runs"]
            self.assertEqual(compare(noisy, base), 0)

    def test_reject_incompatible_workload(self):
        other = report()
        other["environment"]["suite"] = 2
        with redirect_stdout(StringIO()), self.assertRaises(ValueError):
            compare(other, report())
        with redirect_stdout(StringIO()), self.assertRaises(ValueError):
            compare(report(motions=500), report())

    def test_missing_samples_cannot_pass(self):
        malformed = report()
        del malformed["runs"][0]["select"]
        for item in (malformed, report(gap=None), report(fps=float("nan"))):
            with self.assertRaises(ValueError):
                summarize(item["runs"])


class TraceTests(unittest.TestCase):
    trace = [
        "[23:59:59.970] wp_presentation#1.feedback(wl_surface#2, new id wp_presentation_feedback#3)",
        "[23:59:59.980] wl_pointer#4.button(1, 1000, 272, 1)",
        "[23:59:59.990] wp_presentation_feedback#3.presented(0, 20, 1000000, 0)",
        "[00:00:00.000] wl_pointer#4.motion(1001, 2, 3)",
        "[00:00:00.002] wp_presentation_feedback#5.presented(0, 20, 11000000, 0)",
        "[00:00:03.005] wl_pointer#4.button(2, 1010, 272, 0)",
    ]

    def test_clock_rollover_and_feedback_delay(self):
        drags, frames = read_trace(self.trace)
        row = measure(drags[0], frames)
        self.assertEqual(row["motions"], 1)
        self.assertEqual(row["seconds"], 3)
        self.assertEqual(row["frames"], 2)
        self.assertAlmostEqual(row["p95_ms"], 10)

    def test_reject_ambiguous_or_partial_input(self):
        for trace in ([], self.trace[:-1], self.trace + [self.trace[0].replace("#2", "#6")]):
            with self.assertRaises(ValueError):
                read_trace(trace)


if __name__ == "__main__":
    unittest.main()
