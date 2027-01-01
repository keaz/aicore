#!/usr/bin/env python3
"""Tests of `memory-fuzz.py`: a program without a result is a failure with a seed, and never an
error of the script. `make memory-fuzz` runs them before the gate.

The compiler is a small shell script here, so the tests need only a few seconds.
"""

from __future__ import annotations

import argparse
import contextlib
import importlib.util
import io
import re
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import example_programs as examples
from memory_programs import Looker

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


class MapSnapshots(unittest.TestCase):
    def test_insert_can_replace_m_without_consuming_the_other_snapshot(self) -> None:
        for seed, read in [(3028, "tl_get(cell)"), (3053, "arc_get(cell).unwrap_or(map.new_map())")]:
            with self.subTest(seed=seed):
                source = Looker(seed).function().text()
                self.assertIn(f"m = map.insert({read},", source)
                self.assertNotIn("m = map.insert(other,", source)
                self.assertIn("other,", source.split(f"m = map.insert({read},", 1)[1])


class NoResult(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory(prefix="liyana-memory-fuzz-tests.")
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


class Parts(unittest.TestCase):
    """The nightly run, with a function in place of the compiler."""

    def run_main(self, *arguments: str, fails=lambda cases: False) -> tuple[int, str, str]:
        self.calls: list[tuple[int, dict[str, str]]] = []

        def judge(runner, cases, runs):
            if runs != memory_fuzz.NORMAL:
                self.calls.append((cases[0].seed, runner.env))
            return memory_fuzz.Problem("--asan", "no result") if fails(cases) else None

        output, errors = io.StringIO(), io.StringIO()
        with mock.patch.object(memory_fuzz.Runner, "judge", judge), mock.patch.object(
            sys, "argv", ["memory-fuzz.py", "--aic", sys.executable, "--batch", "2", *arguments]
        ), contextlib.redirect_stdout(output), contextlib.redirect_stderr(errors):
            code = memory_fuzz.main()
        return code, output.getvalue(), errors.getvalue()

    def test_one_of_five_programs_can_have_parts(self) -> None:
        code, output, _ = self.run_main("--first-seed", "7", "--count", "12", "--parts-every", "5")
        self.assertEqual(code, 0, output)
        one = memory_fuzz.ONE_PART
        expected = [(7, {}), (9, one), (11, one), (13, one), (15, one), (17, {})]
        self.assertEqual(sorted(self.calls, key=lambda call: call[0]), expected)

    def test_without_the_option_the_compiler_decides(self) -> None:
        self.run_main("--count", "6")
        self.assertEqual([env for _, env in self.calls], [{}, {}, {}])

    def test_a_failure_is_printed_and_saved_before_the_search(self) -> None:
        with tempfile.TemporaryDirectory(prefix="liyana-memory-fuzz-tests.") as folder:
            # As when the job reaches its time limit in the search.
            stop = mock.patch.object(memory_fuzz, "explain", side_effect=KeyboardInterrupt)
            errors = io.StringIO()
            with stop, self.assertRaises(KeyboardInterrupt), mock.patch.object(
                memory_fuzz, "print", lambda *text, **_: errors.write(text[0]), create=True
            ):
                self.run_main(
                    "--first-seed", "20", "--count", "6", "--parts-every", "5", "--panics", "calls",
                    "--output", folder, fails=lambda cases: cases[0].seed == 22,
                )
            source = Path(folder, "program-22-calls.liy").read_text(encoding="utf-8")
        self.assertIn("seeds 22 to 23", errors.getvalue())
        command = "--first-seed 22 --count 2 --batch 2 --panics calls"
        self.assertIn(f"LIYANA_BUILD_PARTS=1 python3 scripts/ci/memory-fuzz.py {command}", errors.getvalue())
        self.assertIn("22", source)

    def test_the_compiler_gets_the_number_of_parts(self) -> None:
        with tempfile.TemporaryDirectory(prefix="liyana-memory-fuzz-tests.") as folder:
            compiler = Path(folder, "aic")
            compiler.write_text('#!/bin/sh\necho "error: parts=$LIYANA_BUILD_PARTS"\nexit 1\n', encoding="utf-8")
            compiler.chmod(0o755)
            runner = memory_fuzz.Runner(str(compiler), [], None, memory_fuzz.ONE_PART)
            run = runner.run("fn main() -> Int { 0 }", memory_fuzz.CHECKED)
        self.assertEqual(run.error, "error: parts=1 (exit code 1)")


class TimeLimit(unittest.TestCase):
    """The gate says how near its slowest build came to the limit."""

    def run_main(self, script: str, limit: int) -> tuple[int, str]:
        with tempfile.TemporaryDirectory(prefix="liyana-memory-fuzz-tests.") as folder:
            compiler = Path(folder, "aic")
            compiler.write_text(f"#!/bin/sh\n{script}\n", encoding="utf-8")
            compiler.chmod(0o755)
            output = io.StringIO()
            arguments = ["--count", "2", "--batch", "1", "--normal-every", "2", "--reduce", "0"]
            with mock.patch.object(memory_fuzz, "TIMEOUT_SECONDS", limit), mock.patch.object(
                memory_fuzz, "MOST_SEARCHES", 0
            ), mock.patch.object(
                sys, "argv", ["memory-fuzz.py", "--aic", str(compiler), "--jobs", "2", *arguments]
            ), contextlib.redirect_stdout(output), contextlib.redirect_stderr(io.StringIO()):
                code = memory_fuzz.main()
        return code, output.getvalue()

    def test_the_slowest_build_is_in_the_result(self) -> None:
        # Three builds for each program, and for the first one two normal builds with their
        # reference. Those with `--asan` need two of eight seconds.
        script = 'case "$*" in *--asan*) sleep 2 ;; esac'
        code, output = self.run_main(script, 8)
        self.assertEqual(code, 0, output)
        found = re.search(r"the slowest of 9 builds \(--asan\) needed (\d+)% of its time limit", output)
        self.assertIsNotNone(found, output)
        self.assertIn(int(found.group(1)), range(25, 101))

    def test_a_build_without_a_result_needed_all_of_it(self) -> None:
        code, output = self.run_main("sleep 60", 1)
        self.assertEqual(code, 1, output)
        self.assertRegex(output, r"the slowest of 2 builds \(--check-leaks .*\) needed \d{3,}% of its")


class ScratchFolder(unittest.TestCase):
    def test_a_folder_that_stays_is_a_warning(self) -> None:
        with mock.patch.object(examples.shutil, "rmtree"), mock.patch.object(
            examples, "REMOVE_SECONDS", 0
        ), mock.patch("sys.stderr") as errors:
            with examples.scratch_folder("liyana-memory-fuzz-tests.") as folder:
                pass
        folder.rmdir()
        written = "".join(call.args[0] for call in errors.write.call_args_list)
        self.assertIn("is still in use", written)


if __name__ == "__main__":
    unittest.main()
