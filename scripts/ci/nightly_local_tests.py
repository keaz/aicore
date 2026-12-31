#!/usr/bin/env python3
"""Tests of `nightly-local.sh`: only a complete run with a measured memory speed ends
with the line `GREEN`. `make memory-speed` runs them.

`make`, `uname` and `pkg-config` are small shell scripts here, so no gate runs.
"""

from __future__ import annotations

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "nightly-local.sh"

# Writes the report that the test asks for, in the place of `make memory-speed`.
MAKE = """#!/bin/sh
echo "$1 required=${LIYANA_REQUIRE_SPEED_VERDICT-}" >> "$FAKE/calls"
[ "$1" = "${FAKE_FAILS-}" ] && { echo "$1 broke"; exit 2; }
if [ "$1" = memory-speed ]; then
  mkdir -p target/e8
  [ -f "$FAKE/report.json" ] && cp "$FAKE/report.json" target/e8/memory-speed.json
  exit "${FAKE_SPEED_CODE-0}"
fi
exit 0
"""
UNAME = """#!/bin/sh
case $1 in -s) echo "$FAKE_SYSTEM" ;; -m) echo "$FAKE_MACHINE" ;; esac
"""


class NightlyLocal(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="liyana-nightly-tests.")
        self.addCleanup(folder.cleanup)
        self.fake = Path(folder.name).resolve()
        self.checkout = self.fake / "checkout"
        self.checkout.mkdir()
        tools = self.fake / "tools"
        tools.mkdir()
        for name, text in (("make", MAKE), ("uname", UNAME), ("pkg-config", "#!/bin/sh\n")):
            (tools / name).write_text(text, encoding="utf-8")
            (tools / name).chmod(0o755)
        self.env = {
            **os.environ,
            "PATH": f"{tools}{os.pathsep}{os.environ['PATH']}",
            "FAKE": str(self.fake),
            "FAKE_SYSTEM": "Linux",
            "FAKE_MACHINE": "x86_64",
        }
        for name in ("LIYANA_REQUIRE_SPEED_VERDICT", "GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"):
            self.env.pop(name, None)
        self.git("init", "-q")
        (self.checkout / ".gitignore").write_text("target/\n", encoding="utf-8")
        self.git("add", ".gitignore")
        self.git("-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qm", "one")
        self.commit = self.git("rev-parse", "HEAD")
        self.report("passed", "all 7 programs are within 20% of the baseline")

    def git(self, *arguments: str) -> str:
        command = ["git", *arguments]
        result = subprocess.run(
            command, cwd=self.checkout, env=self.env, check=True, capture_output=True, text=True
        )
        return result.stdout.strip()

    def report(self, status: str, reason: str, **revision) -> None:
        report = {
            "status": status,
            "reason": reason,
            "revision": {"commit": self.commit, "changed_files": False, **revision},
        }
        (self.fake / "report.json").write_text(json.dumps(report), encoding="utf-8")

    def run_script(self, count: str = "50000", **env: str) -> tuple[int, str, str]:
        """The exit code, the last line and the whole output."""
        result = subprocess.run(
            ["bash", str(SCRIPT), "HEAD", "900000000", count],
            cwd=self.checkout,
            env={**self.env, **env},
            capture_output=True,
            text=True,
        )
        output = result.stdout + result.stderr
        return result.returncode, result.stdout.strip().splitlines()[-1], output

    def test_a_complete_run_with_a_measured_speed_is_green(self):
        code, last, output = self.run_script()
        self.assertEqual((code, last), (0, "GREEN"), output)
        self.assertIn(f"memory-speed: passed at {self.commit[:8]}: all 7 programs", output)
        calls = (self.fake / "calls").read_text(encoding="utf-8")
        self.assertIn("memory-speed required=1\n", calls)
        # The other steps, also the speed of whole programs, need no result here.
        self.assertIn("\nprogram-speed required=\n", calls)

    def test_a_run_without_a_measured_speed_is_red_and_says_why(self):
        for status, reason in (
            ("skipped", "no baseline for Linux x86_64"),
            ("unmeasured", "Linux needs `valgrind`"),
            ("failed", "push: 5.0 million instructions (+25.0%)"),
        ):
            # Also when the step itself ends well.
            for exit_code in ("1", "0"):
                with self.subTest(status, exit_code=exit_code):
                    self.report(status, reason)
                    code, last, output = self.run_script(FAKE_SPEED_CODE=exit_code)
                    self.assertEqual((code, last), (1, "RED speed"), output)
                    self.assertIn(f"memory-speed: {status} at {self.commit[:8]}: {reason}", output)

    def test_a_report_that_is_not_from_this_run_does_not_count(self):
        old = self.checkout / "target/e8/memory-speed.json"
        old.parent.mkdir(parents=True)
        old.write_text((self.fake / "report.json").read_text(encoding="utf-8"), encoding="utf-8")
        (self.fake / "report.json").unlink()
        code, last, output = self.run_script()
        self.assertEqual((code, last), (1, "RED speed"), output)
        self.assertIn("memory-speed: no report", output)

        self.report("passed", "all good", commit="0" * 40)
        code, last, output = self.run_script()
        self.assertEqual((code, last), (1, "RED speed"), output)
        self.assertIn("memory-speed: the report is from another commit", output)

        self.report("passed", "all good", changed_files=True)
        self.assertEqual(self.run_script()[:2], (1, "RED speed"))

        (self.fake / "report.json").write_text("{", encoding="utf-8")
        code, last, output = self.run_script()
        self.assertEqual((code, last), (1, "RED speed"), output)
        self.assertIn("memory-speed: the report is broken", output)

    def test_a_short_run_is_no_full_run(self):
        code, last, output = self.run_script(count="49999")
        self.assertEqual((code, last), (0, "GREEN but no full run: 49999 of 50000 programs"), output)
        # A short run needs a result too.
        self.report("skipped", "no baseline for Linux x86_64")
        self.assertEqual(self.run_script(count="200")[:2], (1, "RED speed"))

    def test_another_machine_says_that_its_speed_is_not_measured(self):
        for system, machine, reason in (
            ("Linux", "aarch64", "no baseline for Linux aarch64"),
            ("Darwin", "arm64", "no baseline for Apple M1"),
        ):
            with self.subTest(system):
                self.report("skipped", reason)
                code, last, output = self.run_script(FAKE_SYSTEM=system, FAKE_MACHINE=machine)
                self.assertEqual(code, 0, output)
                self.assertEqual(last, f"GREEN without a measured memory speed: skipped: {reason}")
                calls = (self.fake / "calls").read_text(encoding="utf-8")
                self.assertNotIn("memory-speed required=1", calls)
        # A loss fails on each machine, and a measured result is a complete one.
        self.report("failed", "push: slower")
        self.assertEqual(self.run_script(FAKE_SYSTEM="Darwin", FAKE_SPEED_CODE="1")[0], 1)
        self.report("passed", "all good")
        self.assertEqual(self.run_script(FAKE_SYSTEM="Darwin")[1], "GREEN")

    def test_a_failed_step_is_red_and_the_other_steps_run(self):
        code, last, output = self.run_script(FAKE_FAILS="memory-soak-nightly")
        self.assertEqual((code, last), (1, "RED soak"), output)
        self.assertIn("memory-soak-nightly broke", output)
        self.assertIn("STEP fuzz exit=0", output)

    def test_the_speed_of_whole_programs_does_not_decide(self):
        code, last, output = self.run_script(FAKE_FAILS="program-speed")
        self.assertEqual((code, last), (0, "GREEN"), output)
        self.assertIn("NOTE program-speed failed", output)

    def test_wrong_arguments_and_a_changed_checkout_are_red(self):
        for count in ("", "many", "-1", "5e4"):
            with self.subTest(count):
                code, last, output = self.run_script(count=count)
                self.assertEqual(code, 1, output)
                self.assertTrue(last.startswith("RED "), output)
        self.assertFalse((self.fake / "calls").exists())
        (self.checkout / "new.txt").write_text("x", encoding="utf-8")
        self.assertEqual(self.run_script()[:2], (1, "RED changed files"))


if __name__ == "__main__":
    unittest.main()
