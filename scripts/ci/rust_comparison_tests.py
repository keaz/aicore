#!/usr/bin/env python3
"""Tests of `rust-comparison.py`: a report says how it was made, a pair without numbers is
no part of an average, and two reports that do not fit are not compared. `make memory-speed`
runs them.

The compiler and the programs are small shell scripts here, and nothing is measured for real.
"""

from __future__ import annotations

import contextlib
import copy
import io
import json
import os
import re
import unittest
from pathlib import Path
from unittest import mock

import example_programs as examples
import gate_report
import memory_speed_tests as speed
import speed_gate

module = speed.script("rust-comparison.py")

# Copies the "program" that the source is. `--bin NAME --manifest-path FILE --target-dir FOLDER`.
CARGO = """#!/bin/sh
[ "$1 $2 $3 $4" = "build --release --locked --bin" ] || exit 1
echo "$5 $CARGO_PROFILE_RELEASE_OPT_LEVEL $CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS ${RUSTFLAGS-}" >> "$FAKE_CALLS"
crate=$(dirname "$7")
grep -q "does not compile" "$crate/src/bin/$5.rs" && { echo "error: broken" >&2; exit 1; }
mkdir -p "$9/release" && cp "$crate/src/bin/$5.rs" "$9/release/$5" && chmod +x "$9/release/$5"
# The probe follows the profile, as a real Rust program does.
if [ "$5" = overflow ] && [ "$CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS" = "${FAKE_WRAPS-false}" ]; then
  printf '#!/bin/sh\\necho 0\\n' > "$9/release/$5"
fi
exit 0
"""
STOPS = "#!/bin/sh\necho 'overflow' >&2\nexit 101\n"


class Comparison(unittest.TestCase):
    """A set of two pairs, `one` and `two`."""

    set = speed.Fixture.set
    tool = speed.Fixture.tool

    def setUp(self):
        folder = speed.tempfile.TemporaryDirectory(prefix="aic-comparison-tests.")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.comparison = self.root / "comparison"
        self.programs = self.comparison / "programs"
        self.crate = self.comparison / "rust"
        self.programs.mkdir(parents=True)
        (self.crate / "src/bin").mkdir(parents=True)
        (self.root / "std").mkdir()
        (self.root / "std/vec.aic").write_text("module std.vec;", encoding="utf-8")
        for name in ("Cargo.toml", "Cargo.lock"):
            (self.crate / name).write_text(name, encoding="utf-8")
        for name, output in (("one", "11"), ("two", "22"), ("empty", "")):
            self.pair(name, speed.program(output))
        self.pair("overflow", STOPS)
        (self.root / "speed.json").write_text('{"outputs": {}}', encoding="utf-8")
        self.manifest = {
            "profiles": {
                "checked": {"opt_level": 3, "overflow_checks": True, "about": ""},
                "release": {"opt_level": 3, "overflow_checks": False, "about": ""},
            },
            "sets": {"both": {"about": "", "cases": ["one", "two"]}, "first": {"about": "", "cases": ["one"]}},
            "cases": {
                name: {"folder": str(self.programs), "origin": "repository", "work": {}, "output": output}
                for name, output in (("one", "11"), ("two", "22"))
            },
        }
        self.aic = self.tool("aic", speed.COMPILER)
        self.tool("cargo", CARGO)
        self.calls = self.root / "calls"
        self.set(module, "FOLDER", self.comparison)
        self.set(module, "SPEED", self.root / "speed")
        self.set(module, "RESULTS", self.root / "results")
        counts = {"instructions": re.compile(speed_gate.CACHEGRIND_COUNT, re.MULTILINE)}
        host = speed_gate.Host("Linux test", (self.tool("counter", speed.COUNTER),), counts, 1, 1)
        self.set(speed_gate, "this_host", lambda: host)
        self.set(gate_report, "clang_version", lambda: "clang version 1")
        answers = {"HEAD": "abcdef0123", "rustc": "rustc 1"}
        first_line = lambda *command: next((answers[it] for it in command if it in answers), None)  # noqa: E731
        self.set(gate_report, "first_line", first_line)
        # The peak of a shell script is below that of Python.
        self.set(module, "drop_inherited_peaks", lambda runs, own_peak: None)

    def pair(self, name: str, aic: str, rust: str | None = None):
        (self.programs / f"{name}.aic").write_text(aic, encoding="utf-8")
        (self.crate / f"src/bin/{name}.rs").write_text(aic if rust is None else rust, encoding="utf-8")

    def call(self, *arguments: str, **env: str) -> tuple[int, str]:
        (self.comparison / "manifest.json").write_text(json.dumps(self.manifest), encoding="utf-8")
        output = io.StringIO()
        path = f"{self.root}{os.pathsep}{os.environ['PATH']}"
        with (
            mock.patch.dict(os.environ, {"PATH": path, "FAKE_CALLS": str(self.calls), **env}),
            mock.patch("sys.argv", ["rust-comparison.py", *map(str, arguments)]),
            contextlib.redirect_stdout(output),
            contextlib.redirect_stderr(output),
        ):
            code = module.main()
        return code, output.getvalue()

    def run_set(self, *arguments: str, name: str = "both", profile: str = "checked", **env: str):
        """The exit code, the report and the output."""
        file = self.root / "report.json"
        code, output = self.call(
            "run", "--set", name, "--profile", profile, "--rounds", "4", "--aic", self.aic,
            "--std", self.root / "std", "--output", file, *arguments, **env,
        )  # fmt: skip
        return code, json.loads(file.read_text(encoding="utf-8")), output

    def compare(self, before: dict, after: dict) -> tuple[int, str]:
        files = []
        for name, report in (("before", before), ("after", after)):
            files.append(self.root / f"{name}.json")
            files[-1].write_text(json.dumps(report), encoding="utf-8")
        return self.call("compare", *files)

    def test_a_report_says_how_it_was_made(self):
        code, report, output = self.run_set(RUSTFLAGS="-C target-cpu=native")
        self.assertEqual((code, report["status"]), (0, "measured"), output)
        self.assertEqual(report["set"], {"name": "both", "cases": ["one", "two"]})
        self.assertEqual(report["profile"], {"name": "checked", "opt_level": 3, "overflow_checks": True})
        self.assertEqual(report["overflow"], {"aic": "stops", "rust": "stops"})
        self.assertEqual(report["revision"]["commit"], "abcdef0123")
        self.assertEqual((report["tools"]["rustc"], report["tools"]["clang"]), ("rustc 1", "clang version 1"))
        self.assertEqual((report["machine"]["host"], len(report["load"])), ("Linux test", 2))
        method = report["method"]
        self.assertEqual((method["rounds"], method["warmups"], method["statistic"]), (4, 1, "median"))
        self.assertEqual(set(method["units"]), set(module.UNITS))
        for name in ("one", "two"):
            self.assertEqual(set(report["sources"][name]), {"origin", "aic", "rust", "crate"})
        self.assertEqual(len(report["compiler"]["std_sha256"]), 64)
        # No local path, no name of a user.
        self.assertNotIn(str(self.root), json.dumps(report))

        # Raw numbers in the order of the runs: one warmup, and the first side changes.
        times = [run for run in report["runs"] if run["kind"] == "times"]
        first = [(run["case"], run["side"]) for run in times if run["round"] == 0]
        second = [(run["case"], run["side"]) for run in times if run["round"] == 1]
        pairs = [("empty", "aic"), ("empty", "rust"), ("one", "aic"), ("one", "rust")]
        self.assertEqual(first[:4], pairs)
        self.assertEqual(second[:4], [pairs[1], pairs[0], pairs[3], pairs[2]])
        self.assertEqual((len(times), sum(run["warmup"] for run in times)), (30, 6))

        # The start of a program is apart, and all metrics too.
        self.assertGreater(report["startup"]["elapsed"]["aic"], 0)
        metrics = report["pairs"]["one"]["metrics"]
        self.assertEqual(set(metrics), set(module.UNITS))
        self.assertEqual((metrics["instructions"]["aic"], metrics["instructions"]["ratio"]), (1_000_000, 1))
        # Each build got the settings of the profile, and nothing from the environment.
        calls = self.calls.read_text(encoding="utf-8").splitlines()
        self.assertEqual(calls, [f"{name} 3 true " for name in ("overflow", "empty", "one", "two")])

    def test_a_profile_must_do_what_it_says(self):
        code, report, output = self.run_set(profile="release")
        self.assertEqual((code, report["overflow"]["rust"]), (0, "wraps"), output)
        self.assertIn("an overflow wraps", output)
        # Rust stops here, although the profile says that it wraps.
        code, report, _ = self.run_set(profile="release", FAKE_WRAPS="never")
        self.assertEqual((code, report["status"]), (1, "failed"))
        self.assertIn("the profile says", report["reason"])
        self.assertNotIn("averages", report)

    def test_a_pair_without_numbers_leaves_the_set_without_an_average(self):
        broken = {
            "two-rust printed '23' instead of '22'": speed.program("23"),
            "two-rust ended with 3": speed.program("22", code=3),
            "two.rs does not compile: error: broken": "# does not compile",
        }
        for reason, rust in broken.items():
            with self.subTest(reason):
                self.pair("two", speed.program("22"), rust)
                code, report, output = self.run_set()
                self.assertEqual((code, report["status"]), (1, "failed"), output)
                self.assertEqual(report["pairs"]["one"]["status"], "measured")
                self.assertEqual(report["pairs"]["two"]["status"], "failed")
                self.assertIn(reason, report["pairs"]["two"]["reason"])
                self.assertEqual(report["averages"]["user_cpu"], {"unavailable": "no numbers for two"})
        self.pair("two", speed.program("22"))
        code, report, output = self.run_set("--skip", "two")
        self.assertEqual((code, report["status"]), (0, "incomplete"), output)
        self.assertEqual(report["pairs"]["two"]["status"], "skipped")
        self.assertIn("unavailable", report["averages"]["instructions"])
        self.assertIn("no average: no numbers for two", output)
        self.assertEqual(self.run_set("--skip", "three")[0], 1)

    def test_a_metric_that_the_machine_does_not_count_has_no_number(self):
        _, report, _ = self.run_set()
        # Cachegrind counts instructions, and no cycles.
        cycles = {"unavailable": "Linux test does not count them"}
        self.assertEqual(report["pairs"]["one"]["metrics"]["cycles"], cycles)
        self.assertIn("unavailable", report["averages"]["cycles"])
        self.assertEqual(report["averages"]["instructions"]["ratio"], 1)

        def no_counter():
            raise gate_report.Result("unmeasured", "Linux needs `valgrind`")

        self.set(speed_gate, "this_host", no_counter)
        code, report, output = self.run_set()
        self.assertEqual((code, report["status"]), (0, "measured"), output)
        for metric in module.COUNTS:
            reason = {"unavailable": "Linux needs `valgrind`"}
            self.assertEqual(report["pairs"]["one"]["metrics"][metric], reason)
        self.assertIn("ratio", report["averages"]["elapsed"])

    def test_a_noisy_number_is_marked(self):
        def runs(name: str, aic: list[float]) -> list[dict]:
            both = {"aic": aic, "rust": [1.0] * len(aic)}
            return [
                {"case": name, "side": side, "warmup": number == 0, "user_cpu": value}
                for side, values in both.items()
                for number, value in enumerate(values)
            ]

        # The first run is a warmup.
        quiet = module.summary_of(runs("one", [9.0, 2.0, 2.0, 2.01, 2.0]), "one", "median", {})["user_cpu"]
        noisy = module.summary_of(runs("two", [9.0, 1.0, 2.0, 3.0, 4.0]), "two", "median", {})["user_cpu"]
        best = module.summary_of(runs("two", [9.0, 1.0, 2.0, 3.0, 4.0]), "two", "best", {})["user_cpu"]
        self.assertEqual((quiet["ratio"], quiet["noisy"]), (2.0, False))
        self.assertEqual((noisy["ratio"], noisy["noisy"], best["ratio"]), (2.5, True, 1.0))
        pairs = {
            name: {"status": "measured", "metrics": dict.fromkeys(module.UNITS, entry)}
            for name, entry in (("one", quiet), ("two", {**noisy, "ratio": 8.0}))
        }
        # The geometric mean of 2 and 8.
        average = module.averages_of(pairs)["user_cpu"]
        self.assertAlmostEqual(average["ratio"], 4.0)
        self.assertEqual(average["noisy"], ["two"])
        self.assertEqual(module.spread_of([1.0]), None)

    def test_linux_has_no_peak_below_the_one_of_this_script(self):
        runs = [
            {"case": "one", "side": side, "warmup": False, "peak_rss": peak}
            for side, peak in (("aic", 100), ("aic", 90), ("rust", 300))
        ]
        ORIGINAL_DROP(runs, 95)
        self.assertEqual([run.get("peak_rss") for run in runs], [None, None, 300])
        self.assertIn("unavailable", module.summary_of(runs, "one", "median", {})["peak_rss"])

    def test_two_reports_that_fit_are_compared(self):
        report = self.run_set()[1]
        code, output = self.compare(report, report)
        self.assertEqual(code, 0, output)
        self.assertIn("each change is noise", output)
        after = copy.deepcopy(report)
        after["compiler"]["sha256"] = "0" * 64
        after["revision"]["commit"] = "bbbbbb0123"
        entry = after["pairs"]["one"]["metrics"]["instructions"]
        entry.update(aic=2_000_000, ratio=2)
        after["pairs"]["two"]["metrics"]["instructions"]["rust"] *= 1.5
        code, output = self.compare(report, after)
        self.assertEqual(code, 0, output)
        self.assertNotIn("each change is noise", output)
        self.assertIn("after: commit bbbbbb0123 with another compiler (0000000000)", output.replace("0123,", "0123"))
        self.assertIn("one              1.0 M to 2.0 M, +100.0%; times Rust 1.00 to 2.00\n", output)
        self.assertIn("Rust changed by +50.0%, so the machine was different", output)
        # The mean of 2 and 1.
        self.assertIn("average          +41.4% (with 1 of 2 changes that have a note)", output)
        self.assertIn("not compared, no number before: Linux test does not count them", output)

    def test_a_value_of_zero_has_no_part_in_a_comparison(self):
        report = self.run_set()[1]
        for when, side in (("before", "aic"), ("before", "rust"), ("after", "aic"), ("after", "rust")):
            with self.subTest(when=when, side=side):
                reports = {"before": report, "after": report}
                reports[when] = copy.deepcopy(report)
                reports[when]["pairs"]["one"]["metrics"]["instructions"][side] = 0
                code, output = self.compare(reports["before"], reports["after"])
                self.assertEqual(code, 0, output)
                self.assertIn("one              not compared, a value is 0", output)
                self.assertIn("average          none, a pair is missing", output)

    def test_a_missing_pair_has_no_part_in_a_comparison(self):
        report, less = self.run_set()[1], self.run_set("--skip", "two")[1]
        code, output = self.compare(report, less)
        self.assertEqual(code, 0, output)
        self.assertIn("two              not compared, skipped: left out with --skip", output)
        self.assertIn("average          none, a pair is missing", output)
        self.assertNotIn("average          +", output)

    def test_two_reports_that_do_not_fit_are_refused(self):
        report = self.run_set()[1]

        def refuse(expected: str, after: dict):
            with self.subTest(expected):
                code, output = self.compare(report, after)
                self.assertEqual(code, 1, output)
                self.assertIn("NOT COMPARED", output)
                self.assertIn(expected, output)
                self.assertNotIn("average", output)

        refuse("set: both and first", self.run_set(name="first")[1])
        refuse("profile, overflow_checks: True and False", self.run_set(profile="release")[1])
        refuse("method, statistic: median and best", self.run_set("--statistic", "best")[1])
        refuse("method, rounds: 4 and 5", self.run_set("--rounds", "5")[1])
        for what, *path in (
            ("programs of the set", "set", "cases"),
            ("profile, opt_level", "profile", "opt_level"),
            ("machine, host", "machine", "host"),
            ("machine, release", "machine", "release"),
            ("rustc", "tools", "rustc"),
            ("clang", "tools", "clang"),
            ("one: another source (rust)", "sources", "one", "rust"),
            ("two: another source (aic)", "sources", "two", "aic"),
        ):
            after = copy.deepcopy(report)
            place = after
            for key in path[:-1]:
                place = place[key]
            place[path[-1]] = "other"
            refuse(what, after)
        self.pair("two", speed.program("22"), speed.program("22", code=3))
        refuse("has no complete result", self.run_set()[1])
        refuse("is no report in the form", {**report, "format": 1})
        refuse("is no report", {})

    def test_the_work_must_change_the_output_of_both(self):
        def pair(aic: str, rust: str | None = None):
            self.pair("one", f"#!/bin/sh\n{aic}\n", f"#!/bin/sh\n{rust or aic}\n")

        self.manifest["cases"]["one"].update(work={"rounds": 2000}, output="2000\n", not_in_output={"items": 7})
        arguments = ("check-work", "--set", "first", "--aic", self.aic, "--std", self.root / "std")
        pair("echo 2000", "n=2_000; echo 2000")
        code, output = self.call(*arguments)
        self.assertEqual(code, 0, output)
        self.assertIn("1 of 1 amounts of work", output)
        self.assertIn("one, items: not checked", output)
        for aic, rust, expected in (
            ("echo 2000", "echo 2100 # 2000", "AICore printed '2200\\n', and Rust '2100\\n'"),
            ("echo 2000", "echo 200", "one.rs has no 2000"),
        ):
            with self.subTest(expected):
                pair(aic, rust)
                code, output = self.call(*arguments)
                self.assertEqual(code, 1, output)
                self.assertIn(expected, output)
        self.manifest["cases"]["one"]["output"] = "5\n"
        pair("echo 5 # 2000")
        code, output = self.call(*arguments)
        self.assertEqual(code, 1, output)
        self.assertIn("the output is the same as before", output)

    def test_a_number_in_a_source_is_found_in_each_form(self):
        source = "0..3000 3_000 3000i64 [3000] 3000.5 13000 x3000 2.3000 -3000"
        changed, places = module.with_number(source, 3000, 3300)
        self.assertEqual(changed, "0..3300 3300 3300i64 [3300] 3000.5 13000 x3000 2.3000 -3300")
        self.assertEqual(places, 5)


class Files(unittest.TestCase):
    """The real list."""

    manifest = module.read_manifest()

    def test_each_pair_is_complete(self):
        listed = {name for entry in self.manifest["sets"].values() for name in entry["cases"]}
        self.assertEqual(listed, set(self.manifest["cases"]))
        for case in module.cases_of(self.manifest, sorted(listed)):
            with self.subTest(case.name):
                self.assertIn(case.origin, self.manifest["origins"])
                self.assertTrue(case.output.endswith("\n"))
                self.assertTrue(case.work)
                self.assertLessEqual(set(case.changed), set(case.work))
                for source in (case.aic, case.rust):
                    text = source.read_text(encoding="utf-8")
                    for what, number in {**case.work, **case.not_in_output}.items():
                        self.assertTrue(module.with_number(text, number, 1)[1], f"{source}: {what}")

    def test_the_sets_are_the_ones_of_the_earlier_comparisons(self):
        sets = {name: set(entry["cases"]) for name, entry in self.manifest["sets"].items()}
        lists = "for_in read_fields change_element push pass_string verify_updates compound one two preone pretwo"
        self.assertEqual(sets["lists"], set(lists.split()))
        self.assertEqual(sets["program-speed"], {file.stem for file in module.SPEED.glob("*.aic")})
        self.assertEqual(sets["speed-plan"], sets["program-speed"] | {"shapes", "grid", "tasks", "server"})
        self.assertEqual([len(sets[name]) for name in sets], [11, 17, 21])

    def test_the_profiles_have_different_settings(self):
        settings = {
            name: (entry["opt_level"], entry["overflow_checks"])
            for name, entry in self.manifest["profiles"].items()
        }
        self.assertEqual(len(set(settings.values())), len(settings))
        # The one of the regression test is the one in its `Cargo.toml`.
        cargo = (module.SPEED / "rust/Cargo.toml").read_text(encoding="utf-8")
        self.assertIn("opt-level = 2\n", cargo)
        self.assertNotIn("overflow-checks", cargo)
        self.assertEqual(settings["program-speed"], (2, False))


ORIGINAL_DROP = module.drop_inherited_peaks

if __name__ == "__main__":
    unittest.main()
