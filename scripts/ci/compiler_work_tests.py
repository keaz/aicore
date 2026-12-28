"""The exclusive clock, opt-in counters and scaling gate. No time limit."""
from pathlib import Path
import runpy
import unittest

from compiler_work import summarize, verify_counts


def event(number, name, elapsed, own, cpu, parent=None, parallel=False, **counts):
    return dict(version=1, process=321, id=number, phase=name, elapsed_ns=elapsed, self_ns=own,
                self_cpu_ns=cpu, parent=parent, parallel=parallel, work=counts)


class WorkTests(unittest.TestCase):
    def test_new_phases_are_kept_and_missing_is_not_zero(self):
        log = [event(3, "future_lowering", 0, 0, 0, 2), event(2, "parse", 3, 3, None, 1),
               event(1, "load", 8, 5, 1)]
        result = summarize(log)
        self.assertEqual(result["phases"]["future_lowering"]["self_cpu_ns"], 0)
        self.assertEqual(result["phases"]["load"]["self_ns"], 5)
        self.assertIsNone(result["phases"]["parse"]["self_cpu_ns"])
        self.assertIsNone(result["phases"]["sign"])

    def test_two_workers_do_not_take_time_from_the_caller(self):
        log = [event(1, "objects", 10, 10, 1),
               event(2, "worker", 9, 9, 6, 1, True, objects=1),
               event(3, "worker", 8, 8, 3, 1, True, objects=2)]
        result = summarize(log)
        self.assertEqual(result["phases"]["worker"]["self_ns"], 17)
        self.assertEqual(result["phases"]["objects"]["self_ns"], 10)
        self.assertEqual(result["counts"]["objects"], 3)

    def test_reject_incomplete_or_invalid_input(self):
        sample = event(1, "parse", 2, 2, 0)
        for log in ([], [sample, sample], [dict(sample, parent=0)], [dict(sample, version=2)],
                    [dict(sample, work={"parses": -1})], [dict(sample, elapsed_ns=3)]):
            with self.subTest(events=log), self.assertRaises(ValueError):
                summarize(log)

    def test_edit_summary_keeps_old_rows_and_shows_new_phases(self):
        runner = runpy.run_path(str(Path(__file__).with_name("edit-builds.py")))
        old = dict(seconds=1, processor=1, new=1, objects=2, memory_mb=3,
                   steps=dict.fromkeys(runner["STEPS"], 0.0))
        row = dict(input="small", profile="debug", edit="body", runs=[old], cache_mb=4)
        old_text = runner["text_of"](row)
        self.assertIn("new 1 of 2", old_text)
        self.assertNotIn("self ", old_text)
        sample = summarize([event(1, "new_proof_pass", 0, 0, None, files_parsed=1)])
        other = summarize([event(1, "parse", 0, 0, 0, files_parsed=1)])
        row["runs"] = [dict(old, compiler_work=sample), dict(old, compiler_work=other)]
        text = runner["text_of"](row)
        self.assertIn("new_proof_pass self 0.000 ms, CPU n/a ms (1/2)", text)
        self.assertIn("parse self 0.000 ms, CPU 0.000 ms (1/2)", text)
        self.assertIn("files_parsed 1", text)
        self.assertNotIn("sign self", text)

    def test_extra_parse_in_the_last_size_fails_then_recovers(self):
        for size in (4, 8, 16):
            allowed = {"files_parsed": size + 1, "checker_passes": 1}
            verify_counts(allowed, allowed)
            for invalid in (dict(allowed, files_parsed=size + 2), dict(allowed, checker_passes=2), {}):
                with self.assertRaises(ValueError):
                    verify_counts(invalid, allowed)
            verify_counts(allowed, allowed)


if __name__ == "__main__":
    unittest.main()
