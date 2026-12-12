"""Series use Stage 3 outings as units and remain proposals until explicitly named."""
from datetime import datetime
import unittest

from skrynia import series
from skrynia.facts import Facts
from tests import bench_fusion


class Series(unittest.TestCase):
    def test_cafe_benchmark_and_unrelated_visits(self):
        frames, truth = bench_fusion.make(6)
        cases = bench_fusion.outing_cases(frames, truth)
        def visits(indices):
            by_visit = {}
            for i in indices:
                by_visit.setdefault(truth[i], []).append(frames[i])
            return [series.summarise(frames) for frames in by_visit.values()]

        cafe = visits(cases["café"])
        controls = visits(cases["other places"])
        self.assertEqual(series.find(controls), [])
        found = series.find(cafe + controls)
        self.assertEqual(found, [[v.files for v in cafe]])
        self.assertEqual(sum(map(len, found[0])), 90)

    def test_calendar_wraps_and_copy_clocks_abstain(self):
        def visit(day, hour, source):
            return series.summarise([Facts(id="f", t=datetime(2025, 4, day, hour).timestamp(), t_src=source)])
        a, b = visit(9, 23, "exif"), visit(16, 0, "video")
        self.assertTrue(dict(series.calendar_levels(a.calendar, b.calendar))["hour"])
        self.assertNotIn("hour", visit(9, 23, "mtime").calendar)
        self.assertEqual(series.find([a, b]), [])

    def test_generic_label_does_not_join_unrelated_visits(self):
        visits = [series.summarise([Facts(id=str(i), user_labels={"common"})]) for i in range(8)]
        self.assertEqual(series.find(visits), [])
