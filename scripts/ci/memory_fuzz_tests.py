#!/usr/bin/env python3
"""Tests of `memory-fuzz.py`: a program without a result is a failure with a seed, and never an
error of the script. `make memory-fuzz` runs them before the gate.

The compiler is a small shell script here, so the tests need only a few seconds.
"""

from __future__ import annotations

import argparse
import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import example_programs as examples

SCRIPT = Path(__file__).with_name("memory-fuzz.py")
specification = importlib.util.spec_from_file_location("memory_fuzz", SCRIPT)
memory_fuzz = importlib.util.module_from_spec(specification)
sys.modules["memory_fuzz"] = memory_fuzz
specification.loader.exec_module(memory_fuzz)

# Starts a program in a session of its own, which the end of the group does not reach. For two
# seconds it makes new files in the temporary folder. Then waits longer than the time limit.
SLOW_COMPILER = """#!/bin/sh
"{python}" -c '
import os, sys, time
if os.fork():
    sys.exit()
os.setsid()
for name in (0, 1, 2):
    os.close(name)
end = time.monotonic() + 2
number = 0
while time.monotonic() < end:
    number += 1
    folder = os.path.join(sys.argv[1], "work", str(number % 50))
    try:
        os.makedirs(folder, exist_ok=True)
        open(os.path.join(folder, str(number)), "w").close()
    except OSError:
        pass
' "$TMPDIR"
echo "$TMPDIR" > "{seen}"
sleep 60
"""


class NoResult(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory(prefix="aic-memory-fuzz-tests.")
        self.addCleanup(folder.cleanup)
        self.seen = Path(folder.name) / "seen"
        compiler = Path(folder.name) / "aic"
        text = SLOW_COMPILER.format(python=sys.executable, seen=self.seen)
        compiler.write_text(text, encoding="utf-8")
        compiler.chmod(0o755)
        self.runner = memory_fuzz.Runner(str(compiler), [memory_fuzz.CHECKED], None)
        limit = mock.patch.object(memory_fuzz, "TIMEOUT_SECONDS", 1)
        limit.start()
        self.addCleanup(limit.stop)

    def test_a_program_that_still_writes_does_not_hide_the_result(self) -> None:
        run = self.runner.run("fn main() -> Int { 0 }", memory_fuzz.CHECKED)
        self.assertEqual((run.code, run.error), (-1, "no result after 1 s"))
        self.assertFalse(Path(self.seen.read_text().strip()).exists(), "the folder stays")

    def test_the_report_has_the_seed(self) -> None:
        cases = [memory_fuzz.make_case(14025000)]
        problem = self.runner.judge(cases, self.runner.runs)
        self.assertEqual(problem, memory_fuzz.Problem("reference", "no result after 1 s"))
        options = argparse.Namespace(reduce=0, output=None)
        report = memory_fuzz.explain(self.runner, cases, problem, options, memory_fuzz.MOST_SEARCHES)
        self.assertIn("FAILED reference: no result after 1 s", report)
        self.assertIn("memory-fuzz.py --first-seed 14025000 --count 1", report)


class ScratchFolder(unittest.TestCase):
    def test_a_folder_that_stays_is_a_warning(self) -> None:
        with mock.patch.object(examples.shutil, "rmtree"), mock.patch.object(
            examples, "REMOVE_SECONDS", 0
        ), mock.patch("sys.stderr") as errors:
            with examples.scratch_folder("aic-memory-fuzz-tests.") as folder:
                pass
        folder.rmdir()
        written = "".join(call.args[0] for call in errors.write.call_args_list)
        self.assertIn("is still in use", written)


if __name__ == "__main__":
    unittest.main()
