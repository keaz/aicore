#!/usr/bin/env python3
"""Tests of `gate.py`, with the test compilers of `equal_tests.py`. `make port-equal` runs them."""

from __future__ import annotations

import contextlib
import io
import json
import unittest

import equal
import gate
from equal_tests import CHECK, Case

OPTIONS = ("--command", CHECK, "--jobs", "2", "--rounds", "2", "--runs", "3")


class Gate(Case):
    def measure(self, candidate: str, *options: str) -> tuple[int, str]:
        output = io.StringIO()
        compilers = ["--reference", self.compiler, "--candidate", candidate]
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            code = gate.main([*compilers, *OPTIONS, *options], self.root)
        return code, output.getvalue()

    def test_the_tables_have_the_corpus_and_the_files(self) -> None:
        code, output = self.measure(self.copy)
        self.assertEqual(code, 0, output)
        for line in (
            f"| `{CHECK}`, round 2 | ",
            "| all commands, round 1 | ",
            f"| `{CHECK}` for `two` | 25 | ",
            f"| `{CHECK}` for `examples/tracked.aic` | 13 | ",
            "| The shortest file | Bytes | ",
        ):
            self.assertIn(line, output)
        report = json.loads((self.root / equal.FOLDER / "gate.json").read_text())
        self.assertEqual(len(report["corpus"]), 2)
        files = report["files"]
        self.assertEqual([it["entry"] for it in files["The largest files of the corpus"]][0], "two")
        self.assertEqual(
            [it["entry"] for it in files["The largest files of the repository"]],
            ["examples/tracked.aic"],
        )

    def test_a_ratio_above_its_limit_fails(self) -> None:
        slow = self.changed("exit 1", "sleep 1; exit 1")
        self.assert_fails(self.measure(slow, "--time-limit", "2"), "the time ratio of the corpus")
        code, output = self.measure(slow, "--time-limit", "100000", "--memory-limit", "100")
        self.assertEqual(code, 0, output)

    def test_numbers_of_different_results_are_refused(self) -> None:
        wrong = self.changed("exit 1", "exit 3")
        self.assert_fails(self.measure(wrong), f"`{CHECK}` for two is not equal")


del Case  # Its class has no test, and `unittest` must not run it here.

if __name__ == "__main__":
    unittest.main()
