#!/usr/bin/env python3
"""Tests of `memory-speed.py`: each run ends with a result, and only a run that
compared everything passes. `make memory-speed` runs them before the gate.

The compiler, the programs and Cachegrind are small shell scripts here, so the
tests give the same results on each machine.
"""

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

import gate_report

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("memory_speed", HERE / "memory-speed.py")
speed = importlib.util.module_from_spec(spec)
spec.loader.exec_module(speed)

REAL_BASELINES = speed.BASELINES
REAL_PROGRAMS = speed.PROGRAMS

COMPILER = """#!/bin/sh
# aic build SOURCE --release -o PROGRAM
cp "$2" "$5" && chmod +x "$5"
"""
# Prints what the program says after `# count`, in the form of Cachegrind.
COUNTER = """#!/bin/sh
"$1" || exit $?
sed -n 's/^# count //p' "$1" >&2
"""


def program(output: str, count: str = "==7== I   refs:      1,000,000", code: int = 0) -> str:
    return f"#!/bin/sh\n# count {count}\nprintf '%s' '{output}'\nexit {code}\n"


class Gate(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="aic-speed-tests.")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.programs = self.root / "programs"
        self.programs.mkdir()
        self.write("one", program("11"))
        self.write("two", program("22"))
        self.aic = self.tool("aic", COMPILER)
        self.data = {
            "outputs": {"one": "11", "two": "22"},
            "baselines": {
                "Linux test": {
                    "targets": {},
                    "clang": "clang version 1",
                    "programs": {name: {"instructions": 1_000_000} for name in ("one", "two")},
                }
            },
        }
        counts = {"instructions": speed.re.compile(speed.CACHEGRIND_COUNT, speed.re.MULTILINE)}
        counter = (self.tool("counter", COUNTER),)
        self.host = speed.Host("Linux test", counter, counts, 1, 1)
        self.set(speed, "PROGRAMS", self.programs)
        self.set(speed, "BASELINES", self.root / "speed.json")
        self.set(speed, "RESULTS", self.root / "results" / "report.json")
        self.set(speed, "this_host", lambda: self.host)
        self.set(gate_report, "clang_version", lambda: "clang version 1")
        # `git status` takes long, and a changed file would change the report.
        commit = lambda *command: "abcdef0123" if "HEAD" in command else None  # noqa: E731
        self.set(gate_report, "first_line", commit)

    def set(self, place, name, value):
        patch = mock.patch.object(place, name, value)
        patch.start()
        self.addCleanup(patch.stop)

    def tool(self, name: str, text: str) -> str:
        file = self.root / name
        file.write_text(text, encoding="utf-8")
        file.chmod(0o755)
        return str(file)

    def write(self, name: str, text: str):
        (self.programs / f"{name}.aic").write_text(text, encoding="utf-8")

    def call(self, *arguments: str, env: dict[str, str] | None = None) -> tuple[int, str]:
        output = io.StringIO()
        variables = {"AIC_REQUIRE_SPEED_VERDICT": "0", "GITHUB_ACTIONS": "", **(env or {})}
        with (
            mock.patch.dict(os.environ, variables),
            mock.patch("sys.argv", ["memory-speed.py", *arguments]),
            contextlib.redirect_stdout(output),
            contextlib.redirect_stderr(output),
        ):
            code = speed.main()
        return code, output.getvalue()

    def gate(self, *arguments: str, **env: str) -> tuple[int, dict]:
        """Runs the gate. The report and the last line must say the same."""
        if self.data is not None:
            speed.BASELINES.write_text(json.dumps(self.data), encoding="utf-8")
        code, output = self.call("--aic", self.aic, *arguments, env=env)
        report = json.loads(speed.RESULTS.read_text(encoding="utf-8"))
        self.assertIn(f"\nmemory-speed: {report['status'].upper()}: ", f"\n{output}")
        self.assertTrue(report["reason"])
        return code, report

    def assert_ends(self, status: str, reason: str) -> dict:
        """Checks the result, also on a runner that must measure."""
        code, report = self.gate()
        self.assertEqual((report["status"], report["required"]), (status, False), report)
        self.assertIn(reason, report["reason"])
        self.assertEqual(code, int(status == "failed"))
        code, again = self.gate(AIC_REQUIRE_SPEED_VERDICT="1")
        self.assertEqual((again["status"], again["required"]), (status, True), again)
        self.assertEqual(code, int(status != "passed"))
        return report

    def test_the_same_counts_pass_and_the_report_has_the_origin(self):
        report = self.assert_ends("passed", "all 2 programs are within 20%")
        self.assertEqual(report["programs"]["two"], {"instructions": 1_000_000})
        self.assertEqual(report["machine"]["host"], "Linux test")
        self.assertEqual(report["tools"]["clang"], "clang version 1")
        self.assertEqual(report["revision"], {"commit": "abcdef0123", "changed_files": False})
        self.assertIsNone(report["run"])

    def test_a_loss_above_the_limit_fails(self):
        self.write("two", program("22", "==7== I   refs:      1,200,000"))
        self.assert_ends("passed", "within 20%")
        self.write("two", program("22", "==7== I   refs:      1,200,001"))
        report = self.assert_ends("failed", "two: 1.2 million instructions (+20.0%), the limit is")
        self.assertEqual(report["programs"]["two"], {"instructions": 1_200_001})

    def test_a_wrong_output_fails_although_the_program_ends_well(self):
        self.write("two", program("23"))
        report = self.assert_ends("failed", "two printed '23' instead of '22'")
        self.assertNotIn("programs", report)
        # Also without a baseline: nobody may copy such numbers.
        self.data["baselines"] = {}
        self.assert_ends("failed", "two printed '23' instead of '22'")

    def test_a_program_that_fails_or_does_not_end_fails(self):
        self.write("one", program("11", code=3))
        self.assert_ends("failed", "one ended with 3")
        self.write("one", "#!/bin/sh\nexec sleep 30\n")
        run_aic = speed.examples.run_aic
        self.set(speed.examples, "run_aic", lambda *a, **k: run_aic(*a, **k, timeout=1))
        self.assert_ends("failed", "one did not end after 1 s")

    def test_a_program_that_does_not_compile_fails(self):
        self.aic = self.tool("aic", "#!/bin/sh\necho 'error[E1234]' >&2\nexit 1\n")
        self.assert_ends("failed", "one.aic does not compile:\nerror[E1234]")

    def test_a_broken_report_of_the_counter_fails(self):
        for line in ("==7== I   refs:      1,0x0", "==7== I   refs:", "==7== I   refs:  0", "none"):
            with self.subTest(line):
                self.write("two", program("22", line))
                self.assert_ends("failed", "two: the report has")
        self.write("two", program("22") + "# count ==7== I   refs:  5\n")
        self.assert_ends("failed", "two: the report has a broken number of instructions")

    def test_broken_baselines_fail(self):
        good = json.dumps(self.data)
        entry = '{"instructions": 1000000}'
        for text, reason in (
            ("{", "speed.json is broken"),
            ("[]", "speed.json is broken"),
            (good.replace(entry, '{"instructions": 0}', 1), "wrong counts for one"),
            (good.replace(entry, '{"instructions": "5"}', 1), "wrong counts for one"),
            (good.replace(entry, "{}", 1), "wrong counts for one"),
            (good.replace(f'"one": {entry}, ', ""), "has other programs"),
            (good.replace('"one": "11", ', ""), "needs `outputs`"),
        ):
            with self.subTest(text):
                self.data = None
                speed.BASELINES.write_text(text, encoding="utf-8")
                self.assert_ends("failed", reason)

    def test_no_baseline_is_skipped_and_shows_the_numbers(self):
        self.data["baselines"] = {}
        report = self.assert_ends("skipped", "no baseline for Linux test")
        self.assertEqual(report["programs"]["one"], {"instructions": 1_000_000})

    def test_a_missing_tool_or_system_has_a_result(self):
        self.set(speed, "this_host", ORIGINAL_HOST)
        self.set(speed.sys, "platform", "linux")
        self.set(speed.shutil, "which", lambda _: None)
        self.assert_ends("unmeasured", "Linux needs `valgrind`")
        self.set(speed.sys, "platform", "win32")
        self.assert_ends("skipped", "is not supported, only Linux and macOS")

    def test_a_virtual_mac_without_counts_is_unmeasured(self):
        text = speed.TIME_COUNTS.format("instructions retired")
        self.host = self.host._replace(
            name="Apple test", metrics={"instructions": speed.re.compile(text, speed.re.MULTILINE)}
        )
        for name, output in (("one", "11"), ("two", "22")):
            self.write(name, program(output, "           5000  instructions retired"))
        self.assertEqual(self.gate()[1]["programs"]["one"], {"instructions": 5000})
        for line in ("none", "              0  instructions retired"):
            self.write("one", program("11", line))
            self.assert_ends("unmeasured", "no instructions on this machine")
        self.write("one", program("11", "           50x0  instructions retired"))
        self.assert_ends("failed", "one: the report has a broken number")
        # A processor with a baseline did count before.
        self.write("one", program("11", "none"))
        counts = {"instructions": 5000, "cycles": 5000}
        self.data["baselines"]["Apple test"] = {
            "targets": {},
            "clang": "clang version 1",
            "programs": {"one": counts, "two": counts},
        }
        self.assert_ends("failed", "one: the report has no instructions")

    def test_an_error_of_the_gate_fails_and_removes_the_old_report(self):
        self.gate()
        self.set(speed.examples, "compiler", mock.Mock(side_effect=SystemExit("cargo build failed")))
        report = self.assert_ends("failed", "cargo build failed")
        self.assertNotIn("programs", report)

    def test_linux_takes_a_baseline_only_from_github(self):
        before = json.dumps(self.data)
        code, report = self.gate("--record")
        self.assertEqual((code, report["status"]), (1, "failed"))
        self.assertIn("--accept", report["reason"])
        self.assertEqual(speed.BASELINES.read_text(encoding="utf-8"), before)

        self.data["baselines"] = {}
        files = []
        for number, count in enumerate(("1,000,100", "1,000,000", "1,000,300")):
            self.write("two", program("22", f"==7== I   refs:  {count}"))
            _, report = self.gate(
                GITHUB_ACTIONS="true",
                GITHUB_SERVER_URL="https://github.com",
                GITHUB_REPOSITORY="a/b",
                GITHUB_RUN_ID=str(number),
                GITHUB_RUN_ATTEMPT="1",
            )
            files.append(self.root / f"{number}.json")
            files[-1].write_text(json.dumps(report), encoding="utf-8")

        def refuse(reason: str, *reports: Path):
            code, output = self.call("--accept", *map(str, reports))
            self.assertEqual(code, 1, output)
            self.assertIn(reason, output)
            self.assertEqual(json.loads(speed.BASELINES.read_text())["baselines"], {})

        def changed(change) -> Path:
            report = json.loads(files[2].read_text(encoding="utf-8"))
            change(report)
            file = self.root / "changed.json"
            file.write_text(json.dumps(report), encoding="utf-8")
            return file

        two = files[:2]
        refuse("2 different runs, a baseline needs 3", *two, files[0])
        refuse("not from a run on GitHub", *two, changed(lambda it: it.update(run=None)))
        refuse(
            "not from a run on GitHub",
            *two,
            changed(lambda it: it["revision"].update(changed_files=True)),
        )
        refuse("no counts for all programs", *two, changed(lambda it: it["programs"].pop("one")))
        refuse("versions of clang", *two, changed(lambda it: it["tools"].update(clang="2")))
        refuse(
            "two: the counts differ by 3.0%",
            *two,
            changed(lambda it: it["programs"]["two"].update(instructions=1_030_000)),
        )
        refuse("is no report", *two, changed(lambda it: it.pop("tools")))

        code, output = self.call("--accept", *map(str, files))
        self.assertEqual(code, 0, output)
        entry = json.loads(speed.BASELINES.read_text(encoding="utf-8"))["baselines"]["Linux test"]
        self.assertEqual(entry["programs"]["two"], {"instructions": 1_000_100})
        self.assertEqual(entry["runs"][0], "https://github.com/a/b/actions/runs/0/attempts/1 (abcdef01)")
        self.data = json.loads(speed.BASELINES.read_text(encoding="utf-8"))
        self.assert_ends("passed", "within 20%")


class Files(unittest.TestCase):
    def test_the_baselines_fit_the_programs(self):
        names = {source.stem for source in REAL_PROGRAMS.glob("*.aic")}
        self.assertEqual(len(names), 7)
        with mock.patch.object(speed, "BASELINES", REAL_BASELINES):
            speed.read_baselines(names)

    def test_linux_on_github_needs_a_result(self):
        workflows = speed.examples.ROOT / ".github/workflows"
        required = 'AIC_REQUIRE_SPEED_VERDICT: "1"'
        nightly = "AIC_REQUIRE_SPEED_VERDICT: ${{ runner.os == 'Linux' && '1' || '0' }}"
        for name, step, wanted in (
            ("ci.yml", "- name: Memory speed\n", required),
            ("nightly-fuzz.yml", "- name: Speed of the memory programs\n", nightly),
            ("release.yml", "- name: Full CI gate\n", required),
        ):
            text = (workflows / name).read_text(encoding="utf-8")
            self.assertIn(wanted, text.split(step)[1].split("- name:")[0], name)


ORIGINAL_HOST = speed.this_host

if __name__ == "__main__":
    unittest.main()
