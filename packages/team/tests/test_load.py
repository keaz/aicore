"""Check aggregation and regression decisions without depending on wall time."""
import unittest

from load import summary, regressions


class Budgets(unittest.TestCase):
    def test_report_and_required_widths(self):
        rows = []
        for width in [1, 2, 4, 8]:
            for tick in [300, 100, 500, 200, 400]:
                rows.append(dict(workers=width, seconds=10, changes=8, queue_ms=tick, publish_ms=tick * 2,
                                 retries=0, stale_reviews=0, peak=dict(rss=4000000, scratch=tick),
                                 cooldown=dict(rss=100000, scratch=0, records=1000)))
        with self.assertRaises(ValueError):
            summary(rows[:15])
        report = dict(summary=summary(rows), isolation=dict(admission_and_isolation_ms=[1000] * 5))
        self.assertEqual(regressions(report), [])
        one = report["summary"]["1"]
        self.assertEqual(one["queue_ms"], [300, 500, 500])
        self.assertEqual(one["changes_per_minute"], 48)
        one["publish_ms"][2] = 5001
        one["cooldown"]["scratch"] = 1
        self.assertCountEqual(regressions(report), ["1 workers, publication p99", "1 workers, retained scratch"])


if __name__ == "__main__":
    unittest.main()
