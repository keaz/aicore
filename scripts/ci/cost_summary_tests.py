#!/usr/bin/env python3
"""Tests of `cost-summary.py`: a report counts only for the commit that made it.
`make ownership-check` runs them."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("cost_summary", HERE / "cost-summary.py")
script = importlib.util.module_from_spec(spec)
spec.loader.exec_module(script)


class CostSummary(unittest.TestCase):
    def test_the_table_has_only_results_of_this_commit(self):
        def report(status: str, commit: str = "this", changed: bool = False) -> str:
            revision = {"commit": commit, "changed_files": changed}
            return json.dumps({"status": status, "reason": "a | b", "revision": revision})

        with tempfile.TemporaryDirectory(prefix="liyana-cost-summary.") as folder:
            reports = Path(folder) / "target/e8"
            reports.mkdir(parents=True)
            (reports / "ownership.json").write_text(report("failed", changed=True))
            (reports / "memory-counts.json").write_text(report("passed", commit="older"))
            (reports / "memory-speed.json").write_text("{}")
            page, output = Path(folder) / "page.md", io.StringIO()
            with (
                mock.patch.object(script, "ROOT", Path(folder)),
                mock.patch.object(script, "first_line", lambda *command: "this"),
                mock.patch.dict(os.environ, {"GITHUB_STEP_SUMMARY": str(page)}),
                contextlib.redirect_stdout(output),
            ):
                self.assertEqual(script.main(), 0)
            rows = page.read_text().strip().splitlines()[4:]
        self.assertEqual(
            [row.split(" | ")[1:3] for row in rows],
            [
                ["**failed**", "a \\| b (with changed files)"],
                ["no result", "the report is from another commit"],
                ["no result", "the report is broken: KeyError('status')"],
                ["no result", "did not run here"],
            ],
        )
        self.assertIn("FAILED     make ownership-check: a | b", output.getvalue())


if __name__ == "__main__":
    unittest.main()
