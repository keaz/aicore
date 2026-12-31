#!/usr/bin/env python3
"""Tests of `rust-comparison.py`: a report says how it was made, a pair without numbers is
no part of an average, and two reports that do not fit are not compared. `make memory-speed`
runs them.

The compiler and the programs are small shell scripts here, and nothing is measured for real.
"""

from __future__ import annotations

import contextlib
import copy
import hashlib
import io
import itertools
import json
import math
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
# `-C opt-level=N -C overflow-checks=yes|no FILE.rs -o PROGRAM`, also the program that the source is.
RUSTC = """#!/bin/sh
[ "$1 $3 $6 $#" = "-C -C -o 7" ] || exit 1
echo "rustc $2 $4 $(basename "$5")" >> "$FAKE_CALLS"
cp "$5" "$7" && chmod +x "$7"
[ "$(basename "$5") $4" = "overflow.rs overflow-checks=no" ] && printf '#!/bin/sh\\necho 0\\n' > "$7"
exit 0
"""
STOPS = "#!/bin/sh\necho 'overflow' >&2\nexit 101\n"


class Comparison(unittest.TestCase):
    """A set of two pairs, `one` and `two`."""

    set = speed.Fixture.set
    tool = speed.Fixture.tool

    def setUp(self):
        folder = speed.tempfile.TemporaryDirectory(prefix="liyana-comparison-tests.")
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
        self.tool("rustc", RUSTC)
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

    def original_set(self):
        """A set `old` with a pair `one` of its own. It prints the same as the other `one`."""
        folder = self.comparison / "old"
        folder.mkdir()
        for file in ("one.aic", "one.rs"):
            (folder / file).write_text(speed.program("11") + "# old\n", encoding="utf-8")
        found = hashlib.sha256((folder / "one.rs").read_bytes()).hexdigest()
        case = {**self.manifest["cases"]["one"], "folder": str(folder), "origin": "original"}
        case.update(rust_build="rustc", sha256={"aic": found, "rust": found})
        self.manifest["sets"]["old"] = {"about": "", "own_cases": {"one": case}}
        return folder, case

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
        metrics = ", ".join(module.AVERAGED)
        self.assertIn(f"no average of {metrics}: no numbers for two", output)
        self.assertEqual(self.run_set("--skip", "three")[0], 1)

    def test_a_set_with_its_own_sources_builds_them_as_the_comparison_did(self):
        _, case = self.original_set()
        code, report, output = self.run_set(name="old")
        self.assertEqual((code, report["status"]), (0, "measured"), output)
        calls = self.calls.read_text(encoding="utf-8").splitlines()
        options = "opt-level=3 overflow-checks=yes"
        self.assertEqual(calls, [f"rustc {options} {name}.rs" for name in ("overflow", "empty", "one")])
        self.assertEqual(report["set"], {"name": "old", "cases": ["one"]})
        self.assertEqual(report["sources"]["one"]["sha256"], case["sha256"])
        self.assertIsNone(report["sources"]["one"]["crate"])
        rust = "rustc -C opt-level=3 -C overflow-checks=yes NAME.rs -o PROGRAM"
        self.assertEqual(report["method"]["builds"]["rust"], rust)
        self.assertNotIn(str(self.root), json.dumps(report))
        code, report, output = self.run_set(name="old", profile="release")
        self.assertEqual((code, report["overflow"]["rust"]), (0, "wraps"), output)

    def test_a_source_that_must_not_change_stops_the_run(self):
        folder, _ = self.original_set()
        self.assertEqual(self.call("check-sources")[0], 0)
        (folder / "one.rs").write_text(speed.program("11"), encoding="utf-8")
        code, report, _ = self.run_set(name="old")
        self.assertEqual((code, report["status"]), (1, "failed"))
        reason = "one.rs of the set old is not the source of the comparison"
        self.assertIn(reason, report["reason"])
        self.assertNotIn("runs", report)
        for command in (("check-sources",), ("check-work", "--set", "old", "--aic", self.aic)):
            code, output = self.call(*command)
            self.assertEqual(code, 1, output)
            self.assertIn(reason, output)
        (folder / "one.rs").unlink()
        self.assertIn("one.rs of the set old is missing", self.call("check-sources")[1])

    def test_a_report_has_the_checks_of_the_output(self):
        report = self.run_set()[1]
        # Each side ran five times for the times and once for the counts.
        self.assertEqual(report["pairs"]["one"]["output"], {"expected": "11", "right_runs": 12})
        self.pair("two", speed.program("22").replace("\n", "\necho warning >&2\n", 1))
        code, report, output = self.run_set()
        self.assertEqual(code, 1, output)
        self.assertEqual(report["pairs"]["two"]["reason"], "two-aic wrote an error: warning\n")

    def test_the_factor_of_the_rounds_is_not_the_one_of_the_medians(self):
        def summary(aic: list[float], rust: list[float]) -> dict:
            runs = [
                {"case": "one", "side": side, "round": number, "warmup": number == 0, "user_cpu": value}
                for side, values in (("aic", aic), ("rust", rust))
                for number, value in enumerate(values)
            ]
            return module.summary_of(runs, "one", "median", {})["user_cpu"]

        # The factors of the rounds are 4, 1 and 0.5, and the first round is a warmup.
        entry = summary([9.0, 4.0, 2.0, 3.0], [1.0, 1.0, 2.0, 6.0])
        self.assertEqual((entry["ratio"], entry["paired"]["ratio"]), (1.5, 1.0))
        self.assertEqual((entry["paired"]["low"], entry["paired"]["high"]), (0.5, 4.0))
        self.assertTrue(entry["paired"]["noisy"])
        zero = summary([9.0, 0.0, 2.0, 3.0], [1.0, 1.0, 2.0, 6.0])
        self.assertEqual(zero["paired"], {"unavailable": "a value is 0 in 1 of 3 rounds"})
        missing = summary([9.0, 4.0, 2.0], [1.0, 1.0, 2.0, 6.0])
        self.assertEqual(missing["paired"], {"unavailable": "a round has only one of both"})

        both = {"one": entry, "two": summary([1.0, 4.0], [1.0, 1.0])}
        pairs = {
            name: {"status": "measured", "metrics": dict.fromkeys(module.UNITS, it)} for name, it in both.items()
        }
        average = module.averages_of(pairs)["user_cpu"]
        self.assertAlmostEqual(average["paired_ratio"], 2.0)
        self.assertEqual((average["paired_noisy"], average["noisy"]), (["one"], ["one"]))
        self.assertAlmostEqual(average["ratio"], math.sqrt(6))
        pairs["two"]["metrics"] = dict.fromkeys(module.UNITS, zero)
        average = module.averages_of(pairs)["user_cpu"]
        self.assertIsNone(average["paired_ratio"])
        self.assertIsNotNone(average["ratio"])

        output = self.run_set()[2]
        self.assertIn("Liyana / Rust, the median of the factors of the rounds", output)
        self.assertIn("Liyana / Rust, the factor of both medians", output)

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
                {"case": name, "side": side, "round": number, "warmup": number == 0, "user_cpu": value}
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
            {"case": "one", "side": side, "round": number, "warmup": False, "peak_rss": peak}
            for number, side, peak in ((0, "aic", 100), (1, "aic", 90), (0, "rust", 300))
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
        entry = after["pairs"]["two"]["metrics"]["instructions"]
        entry.update(rust=1_500_000, ratio=1 / 1.5)
        code, output = self.compare(report, after)
        self.assertEqual(code, 0, output)
        self.assertNotIn("each change is noise", output)
        self.assertIn("after: commit bbbbbb0123 with another compiler (0000000000)", output.replace("0123,", "0123"))
        self.assertIn("one              1.0 M to 2.0 M, +100.0%; times Rust 1.00 to 2.00\n", output)
        self.assertIn("Rust changed by +50.0%, so the machine was different", output)
        # The mean of 2 and 1.
        self.assertIn("average          +41.4% (with 1 of 2 changes that have a note)", output)
        self.assertIn("not compared, no number before: Linux test does not count them", output)

    def fixed(self, *arguments: str) -> dict:
        """A report with the same times and memory on each machine. A real program of these
        tests can end before the clock has moved, and Linux need not know its peak memory."""
        report = self.run_set(*arguments)[1]
        same = {"aic": 0.004, "rust": 0.004, "ratio": 1.0, "spread": {"aic": 0.0, "rust": 0.0}, "noisy": False}
        for pair in report["pairs"].values():
            if "metrics" in pair:
                pair["metrics"].update({it: copy.deepcopy(same) for it in ("user_cpu", "system_cpu", "elapsed")})
                pair["metrics"]["peak_rss"] = {**copy.deepcopy(same), "aic": 2_000_000, "rust": 2_000_000}
        return report

    @staticmethod
    def with_values(report: dict, metric: str, **values: float) -> dict:
        """A copy of the report, in which the pair `one` has these values and their ratio."""
        report = copy.deepcopy(report)
        entry = report["pairs"]["one"]["metrics"][metric]
        entry.update(values)
        entry["ratio"] = entry["aic"] / entry["rust"] if entry["aic"] and entry["rust"] else None
        return report

    def part_of(self, output: str, metric: str) -> list[str]:
        """The lines of `compare` for this metric."""
        lines = output.splitlines()
        start = lines.index(f"  {metric}") + 1
        following = (at for at, line in enumerate(lines[start:], start) if not line.startswith("    "))
        return lines[start : next(following, len(lines))]

    def test_a_time_of_zero_has_no_part_in_a_comparison(self):
        full, less = self.fixed(), self.fixed("--skip", "two")
        changes = {"0.0 ms to 2.0 ms": (0.0, 0.002), "2.0 ms to 0.0 ms": (0.002, 0.0), "0.0 ms to 0.0 ms": (0.0, 0.0)}
        for base, metric, side, (shown, values) in itertools.product(
            (full, less), ("user_cpu", "system_cpu", "instructions"), ("aic", "rust"), changes.items()
        ):
            with self.subTest(metric=metric, side=side, values=values, status=base["status"]):
                other = "rust" if side == "aic" else "aic"
                before, after = (self.with_values(base, metric, **{side: it, other: 0.004}) for it in values)
                code, output = self.compare(before, after)
                self.assertEqual(code, 0, output)
                part = self.part_of(output, metric)
                self.assertIn("one              not compared, a value is 0", part[0])
                if metric != "instructions":
                    self.assertIn(shown, part[0])
                    self.assertIn("4.0 ms to 4.0 ms", part[0])
                self.assertNotIn("%", part[0])
                self.assertNotIn("the machine was different", part[0])
                # The other pair and the other metrics keep their numbers.
                self.assertEqual("%" in part[1], base is full, output)
                self.assertIn("%", self.part_of(output, "elapsed")[0])
                if metric == "system_cpu":
                    self.assertEqual(len(part), 2)
                else:
                    self.assertEqual(part[2:], ["    average          none, a pair is missing"])

    def test_a_report_with_a_wrong_number_is_refused(self):
        full, less = self.fixed(), self.fixed("--skip", "two")
        wrong = (-0.001, math.nan, math.inf, -math.inf, 10**400, None, "1", True)
        places = [(side, value) for side in ("aic", "rust", "ratio") for value in wrong]
        # A pair with two real times has a factor, and it is the one of these times.
        places = [it for it in places if it != ("ratio", None)] + [("ratio", 0), ("ratio", 7.0), ("ratio", None)]
        for base, metric, when, (place, value) in itertools.product(
            (full, less), ("user_cpu", "system_cpu", "elapsed"), ("before", "after"), places
        ):
            with self.subTest(metric=metric, when=when, place=place, value=value, status=base["status"]):
                reports = dict.fromkeys(("before", "after"), self.with_values(base, metric, aic=0.004, rust=0.004))
                reports[when] = copy.deepcopy(reports[when])
                reports[when]["pairs"]["one"]["metrics"][metric][place] = value
                code, output = self.compare(**reports)
                self.assertEqual(code, 1, output)
                self.assertIn("NOT COMPARED", output)
                self.assertIn(f"{when}: one, {metric}: ", output)
                self.assertNotIn("%", output)
        report = self.with_values(full, "user_cpu", aic=0.0)
        report["pairs"]["one"]["metrics"]["user_cpu"]["ratio"] = math.nan
        self.assertIn("one, user_cpu: the ratio is nan", self.compare(full, report)[1])
        report = copy.deepcopy(full)
        report["pairs"]["two"]["metrics"]["peak_rss"]["spread"]["rust"] = math.nan
        code, output = self.compare(report, full)
        self.assertEqual(code, 1, output)
        self.assertIn("before: two, peak_rss: the spread of rust is nan", output)

    def test_a_change_that_no_number_can_say_is_not_compared(self):
        report = self.fixed()
        small, large = (self.with_values(report, "user_cpu", aic=it, rust=it) for it in (1e-300, 1e300))
        for before, after in ((small, large), (large, small)):
            code, output = self.compare(before, after)
            self.assertEqual(code, 0, output)
            part = self.part_of(output, "user_cpu")
            self.assertIn("one              not compared, the change is too large for a number", part[0])
            self.assertEqual(part[2], "    average          none, a pair is missing")

    def test_a_run_with_a_wrong_number_fails(self):
        launch = module.launch
        for value in (-0.01, math.nan, math.inf):
            with self.subTest(value):

                def broken(program: Path):
                    code, output, errors, numbers = launch(program)
                    if program.name == "one-rust":
                        numbers["system_cpu"] = value
                    return code, output, errors, numbers

                with mock.patch.object(module, "launch", broken):
                    code, report, output = self.run_set()
                self.assertEqual((code, report["status"]), (1, "failed"), output)
                self.assertEqual(report["pairs"]["one"]["reason"], f"one-rust: system_cpu is {value}")
                self.assertEqual(report["pairs"]["two"]["status"], "measured")
                self.assertEqual(report["averages"]["user_cpu"], {"unavailable": "no numbers for one"})

    def test_a_time_of_zero_has_no_factor_and_no_average(self):
        def entry(aic: float, rust: float) -> dict:
            runs = [
                {"case": "one", "side": side, "round": 0, "warmup": False, "user_cpu": value}
                for side, value in (("aic", aic), ("rust", rust))
            ]
            return module.summary_of(runs, "one", "median", {})["user_cpu"]

        for values in ((0.0, 0.002), (0.002, 0.0), (0.0, 0.0)):
            with self.subTest(values):
                zero = entry(*values)
                self.assertEqual((zero["aic"], zero["rust"], zero["ratio"]), (*values, None))
                pairs = {
                    name: {"status": "measured", "metrics": dict.fromkeys(module.UNITS, it)}
                    for name, it in (("one", zero), ("two", entry(0.004, 0.002)))
                }
                averages = module.averages_of(pairs)
                self.assertEqual(averages["user_cpu"], {"unavailable": "one: a value is 0"})
                self.assertNotIn("system_cpu", averages)
        reason = "the ratio of 1e+300 and 1e-300 is too large for a number"
        self.assertEqual(entry(1e300, 1e-300), {"unavailable": reason})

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
            ("one: another source (crate)", "sources", "one", "crate"),
        ):
            after = copy.deepcopy(report)
            place = after
            for key in path[:-1]:
                place = place[key]
            place[path[-1]] = "other"
            refuse(what, after)
        for what, *path in (
            ("set: both and nothing", "set", "name"),
            ("profile, name: checked and nothing", "profile", "name"),
            ("profile, opt_level: 3 and nothing", "profile", "opt_level"),
            ("profile, opt_level: 3 and nothing", "profile"),
            ("method, order", "method", "order"),
            ("machine, host: Linux test and nothing", "machine", "host"),
            ("rustc: rustc 1 and nothing", "tools", "rustc"),
            ("one: no fingerprint of its source (rust)", "sources", "one", "rust"),
            ("two: no fingerprint of its source (aic, rust, crate)", "sources", "two"),
            ("one: no fingerprint of its source (aic, rust, crate)", "sources"),
            ("two: no result", "pairs", "two"),
            ("before: one, user_cpu: no entry", "pairs", "one", "metrics", "user_cpu"),
            ("is no report", "revision"),
        ):
            less = copy.deepcopy(report)
            place = less
            for key in path[:-1]:
                place = place[key]
            del place[path[-1]]
            if "nothing" in what or "before" not in what:
                refuse(what, less)
            # Two reports without it do not fit either.
            with self.subTest(what, both=True):
                code, output = self.compare(less, less)
                self.assertEqual(code, 1, output)
                self.assertIn("NOT COMPARED", output)
        # The programs print the same, and they are other ones.
        self.original_set()
        first, old = self.run_set(name="first")[1], self.run_set(name="old")[1]
        self.assertEqual(first["pairs"]["one"]["output"], old["pairs"]["one"]["output"])
        code, output = self.compare(first, old)
        self.assertEqual(code, 1, output)
        self.assertIn("set: first and old", output)
        old["set"]["name"] = "first"
        code, output = self.compare(first, old)
        self.assertEqual(code, 1, output)
        self.assertIn("one: another source (aic, rust, crate)", output)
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
            ("echo 2000", "echo 2100 # 2000", "Liyana printed '2200\\n', and Rust '2100\\n'"),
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

    def test_numbers_that_belong_together_change_together(self):
        folder, case = self.original_set()
        case.update(work={"items": 2000}, output="1999\n")
        arguments = ("check-work", "--set", "old", "--aic", self.aic, "--std", self.root / "std")
        for file in ("one.aic", "one.rs"):
            (folder / file).write_text("#!/bin/sh\n# 2000\necho 1999\n", encoding="utf-8")
        found = hashlib.sha256((folder / "one.rs").read_bytes()).hexdigest()
        case["sha256"] = {"aic": found, "rust": found}
        code, output = self.call(*arguments)
        self.assertEqual(code, 1, output)
        self.assertIn("the output is the same as before", output)
        case["also"] = {"items": {"1999": 2199}}
        code, output = self.call(*arguments)
        self.assertEqual(code, 0, output)
        self.assertIn("1 of 1 amounts of work", output)
        # The sources in the repository are the same as before.
        self.assertEqual(self.call("check-sources")[0], 0)
        case["also"] = {"items": {"1998": 2198}}
        code, output = self.call(*arguments)
        self.assertEqual(code, 1, output)
        self.assertIn("one.aic has no 1998", output)

    def test_a_number_in_a_source_is_found_in_each_form(self):
        source = "0..3000 3_000 3000i64 [3000] 3000.5 13000 x3000 2.3000 -3000"
        changed, places = module.with_number(source, 3000, 3300)
        self.assertEqual(changed, "0..3300 3300 3300i64 [3300] 3000.5 13000 x3000 2.3000 -3300")
        self.assertEqual(places, 5)


class Files(unittest.TestCase):
    """The real list."""

    manifest = module.read_manifest()

    def test_each_pair_is_complete(self):
        listed = {name for entry in self.manifest["sets"].values() for name in entry.get("cases", ())}
        self.assertEqual(listed, set(self.manifest["cases"]))
        cases = [(name, case) for name in self.manifest["sets"] for case in module.cases_of(self.manifest, name)]
        for name, case in cases:
            with self.subTest(set=name, case=case.name):
                self.assertIn(case.origin, self.manifest["origins"])
                self.assertTrue(case.output.endswith("\n"))
                self.assertTrue(case.work)
                self.assertLessEqual(set(case.changed) | set(case.also), set(case.work))
                for source in (case.aic, case.rust):
                    text = source.read_text(encoding="utf-8")
                    numbers = [*case.work.values(), *case.not_in_output.values()]
                    for number in (*numbers, *(old for it in case.also.values() for old in it)):
                        self.assertTrue(module.with_number(text, number, 1)[1], f"{source}: {number}")

    def test_the_sets_are_the_ones_of_the_earlier_comparisons(self):
        sets = {name: set(module.entries_of(self.manifest, name)) for name in self.manifest["sets"]}
        lists = "for_in read_fields change_element push pass_string verify_updates compound one two preone pretwo"
        self.assertEqual(sets["lists"], set(lists.split()))
        self.assertEqual(sets["program-speed"], {file.stem for file in module.liyana_names.sources(module.SPEED, "*")})
        self.assertEqual(sets["speed-plan"], sets["program-speed"] | {"shapes", "grid", "tasks", "server"})
        self.assertEqual(sets["original-2efa4857"], sets["lists"])
        self.assertEqual([len(sets[name]) for name in sets], [11, 11, 17, 21])

    def test_the_original_pairs_never_change(self):
        """This is the checksum of what `shasum -a 256 *` prints in the folder. The sources and
        their checksums in the list must not change together. A new program needs another set."""
        folder = module.FOLDER / "original-2efa4857"
        files = {file.name: hashlib.sha256(file.read_bytes()).hexdigest() for file in folder.iterdir()}
        lines = "".join(f"{files[name]}  {name}\n" for name in sorted(files))
        whole = "0053f8b2b73bad7b0973d59166546bfc47c4692cc5ca7c03153cf24ae3d8595f"
        self.assertEqual((len(files), hashlib.sha256(lines.encode()).hexdigest()), (22, whole))
        cases = module.entries_of(self.manifest, "original-2efa4857")
        listed = {
            f"{name}.{suffix}": case["sha256"][side]
            for name, case in cases.items()
            for side, suffix in (("aic", "aic"), ("rust", "rs"))
        }
        self.assertEqual(listed, files)
        self.assertEqual({case["rust_build"] for case in cases.values()}, {"rustc"})
        # The settings of the comparison: `rustc -C opt-level=2 -C overflow-checks=yes`.
        profile = self.manifest["profiles"]["checked-o2"]
        self.assertEqual((profile["opt_level"], profile["overflow_checks"]), (2, True))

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
