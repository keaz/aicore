#!/usr/bin/env python3
"""Tests of `memory-counts.py`: each program gets a verdict, and only a run that compared
everything passes. `make memory-counts` runs them before the gate.

The compiler and the programs are small shell scripts here. The source of a program is
its output and then its counts, one JSON object for each place.
"""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("memory_counts", HERE / "memory-counts.py")
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)
gate_report = sys.modules["gate_report"]
exemptions = sys.modules["exemptions"]

# `liyana build SOURCE --release --count-memory -o PROGRAM`: the program prints the first line
# of the source and writes the second one as its report. The file `change.sed` stands for a
# change of the compiler: it replaces a text in each report.
COMPILER = r"""#!/bin/sh
grep -q 'does not build' "$2" && { echo "error[E1000]: wrong" >&2; exit 1; }
cat > "$6" <<END
#!/bin/sh
sed -n 1p '$2'
sed -n 2p '$2' | sed -e 's/__/$(basename "$2")/g' -f '${0%/*}/change.sed' > "\$LIYANA_COUNT_MEMORY_OUTPUT"
exit $(sed -n 's/^ends with //p' "$2")
END
chmod +x "$6"
"""


def place(line: int, column: int = 1, function: str = "main", **counts) -> dict:
    where = {"module": "m", "file": "__", "line": line, "column": column}
    where |= {"function": function, "origin": "source"}
    return {"place": where, "counts": counts, "counts_while_unwinding": {}}


def report(*places: dict, **other) -> str:
    counts: dict = {}
    for entry in places:
        for operation, fields in entry["counts"].items():
            sums = counts.setdefault(operation, {})
            for field, number in fields.items():
                sums[field] = sums.get(field, 0) + number
    base = {"kind": "aicore_memory_counts", "schema_version": "1.1", "complete": True}
    base |= {"incomplete_reasons": [], "counts": counts, "counts_while_unwinding": {}}
    return json.dumps(base | {"places": list(places)} | other)


def copies(count: int, line: int = 3) -> dict:
    return place(line, copy={"count": count, "bytes": count * 10})


class Counts(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="liyana-counts-tests.")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        (self.root / "programs").mkdir()
        self.reviewed = self.root / "counts.json"
        self.summary = self.root / "summary.md"
        for name, value in {
            "ROOT": self.root,
            "FOLDERS": ("programs",),
            "REVIEWED": "counts.json",
            "RESULTS": self.root / "target" / "memory-counts.json",
        }.items():
            patch = mock.patch.object(gate, name, value)
            patch.start()
            self.addCleanup(patch.stop)
        # `git status` takes long.
        patch = mock.patch.object(gate_report, "first_line", lambda *command: None)
        patch.start()
        self.addCleanup(patch.stop)
        # A test that fails must not stop the others.
        self.addCleanup(setattr, gate.examples, "is_stopping", False)
        self.aic = self.root / "aic"
        self.aic.write_text(COMPILER)
        self.aic.chmod(0o755)
        self.compiler()
        self.write("one", copies(100))
        self.write("two", copies(5000, line=4))

    def compiler(self, change: str = "") -> None:
        """From now on, the reports of the programs have another text."""
        (self.root / "change.sed").write_text(f"{change}\n")

    def write(self, name: str, *places: dict, output: str = "42", end: str = "", **other):
        lines = [output, report(*places, **other), "let a = b;", "let c = d;", end]
        (self.root / "programs" / f"{name}.liy").write_text("\n".join(lines))

    def call(self, *arguments: str, **env: str) -> tuple[int, str]:
        output = io.StringIO()
        with (
            mock.patch.dict(os.environ, {"GITHUB_ACTIONS": "", "GITHUB_STEP_SUMMARY": "", **env}),
            mock.patch("sys.argv", ["memory-counts.py", "--aic", str(self.aic), *arguments]),
            contextlib.redirect_stdout(output),
            contextlib.redirect_stderr(output),
        ):
            code = gate.main()
        return code, output.getvalue()

    def update(self) -> str:
        code, output = self.call("--update")
        self.assertEqual(code, 0, output)
        return output

    def gate(self, *arguments: str, **env: str) -> tuple[int, dict, str]:
        """Runs the gate. The report and the last line must say the same."""
        code, output = self.call(*arguments, **env)
        result = json.loads(gate.RESULTS.read_text())
        last = output.strip().splitlines()[-1]
        self.assertTrue(last.startswith(f"memory-counts: {result['status'].upper()}: "), output)
        return code, result, output

    def verdicts(self, result: dict, which: int = 0) -> dict[str, str]:
        programs = result["comparisons"][which]["programs"]
        return {Path(name).stem: it["verdict"] for name, it in programs.items()}

    def assert_warns(self, status: str) -> tuple[dict, str]:
        """The result is a warning, and an error when a verdict is required."""
        code, result, _ = self.gate()
        self.assertEqual((code, result["status"]), (0, status))
        code, result, output = self.gate(LIYANA_REQUIRE_MEMORY_COUNTS="1")
        self.assertEqual((code, result["status"]), (1, status))
        return result, output

    def test_the_same_counts_pass(self):
        self.update()
        code, result, _ = self.gate(LIYANA_REQUIRE_MEMORY_COUNTS="1")
        self.assertEqual((code, result["status"]), (0, "passed"))
        self.assertEqual(self.verdicts(result), {"one": "same", "two": "same"})

    def test_a_regression_is_named_with_its_place_and_goes_away_again(self):
        self.update()
        self.compiler('s/"count": 5000/"count": 6000/g')
        result, output = self.assert_warns("failed")
        self.assertEqual(self.verdicts(result), {"one": "same", "two": "worse"})
        two = result["comparisons"][0]["programs"]["programs/two.liy"]
        self.assertEqual(two["changes"], {"copy.count": {"before": 5000, "now": 6000}})
        self.assertEqual(two["above_limits"], ["copy.count"])
        self.assertEqual(two["places"][0]["positions"], ["4:1"])
        self.assertIn("at programs/two.liy:4:1 in `main`: let c = d;", output)
        self.assertIn("copy.count 5000 -> 6000 (+20.0%)  above the limits", output)
        self.compiler()
        self.assertEqual(self.gate()[1]["status"], "passed")

    def test_fewer_operations_are_better_and_pass(self):
        self.update()
        self.compiler('s/"count": 5000/"count": 4000/g')
        code, result, output = self.gate(LIYANA_REQUIRE_MEMORY_COUNTS="1")
        self.assertEqual((code, result["status"]), (0, "passed"))
        self.assertEqual(self.verdicts(result)["two"], "better")
        self.assertIn("--update", output)

    def test_both_limits_count(self):
        for name, before, now, is_above in (
            ("copy.count", 5000, 5050, False),
            ("copy.count", 5000, 5051, True),
            ("copy.count", 20, 29, False),
            ("copy.count", 20, 30, True),
            ("copy.count", 0, 9, False),
            ("copy.count", 0, 10, True),
            ("copy.bytes", 0, 999, False),
            ("copy.bytes", 0, 1000, True),
            ("copy.count", 5000, 10, False),
        ):
            self.assertEqual(gate.is_above_limits(name, before, now), is_above, (name, before, now))

    def test_a_small_rise_is_worse_but_passes(self):
        self.update()
        self.compiler('s/"count": 5000/"count": 5001/g')
        code, result, _ = self.gate(LIYANA_REQUIRE_MEMORY_COUNTS="1")
        self.assertEqual((code, self.verdicts(result)["two"]), (0, "worse"))

    def test_a_rise_is_not_hidden_by_a_fall(self):
        self.write("two", place(3, copy={"count": 5000}), place(4, retain={"local": 70}))
        self.update()
        self.compiler('s/5000/1/g;s/"local": 70/"local": 170/g')
        result, _ = self.assert_warns("failed")
        two = result["comparisons"][0]["programs"]["programs/two.liy"]
        self.assertEqual((two["verdict"], two["above_limits"]), ("worse", ["retain.local"]))

    def test_the_same_sum_from_another_place_is_the_same(self):
        self.update()
        self.compiler('s/"line": 4/"line": 3/')
        _, result, output = self.gate()
        self.assertEqual(self.verdicts(result)["two"], "same")
        self.assertEqual(len(result["comparisons"][0]["programs"]["programs/two.liy"]["places"]), 2)
        self.assertIn("the same sum, from other places", output)

    def test_bytes_of_the_runtime_do_not_count(self):
        def counts(own: int) -> dict:
            own_part = {"count": 1, "bytes": own}
            return place(3, allocate={"count": 3, "bytes": 100 + own}, bookkeeping=own_part)

        self.write("two", counts(5000))
        self.update()
        reviewed = json.loads(self.reviewed.read_text())["programs"]["programs/two.liy"]
        expected = {"blocks.count": 2, "blocks.bytes": 100, "bookkeeping.count": 1}
        self.assertEqual(reviewed["counts"], expected)
        self.compiler('s/"bytes": 5100/"bytes": 9100/g;s/"bytes": 5000/"bytes": 9000/g')
        self.assertEqual(self.verdicts(self.gate()[1])["two"], "same")

    def test_each_reason_for_no_counts_is_said(self):
        self.update()
        old = self.reviewed.read_text()
        incomplete = {"complete": False, "incomplete_reasons": ["threads_running"]}
        for change, reason in (
            (lambda: self.write("two", copies(1), end="does not build"), "error[E1000]: wrong"),
            (lambda: self.write("two", copies(1), end="ends with 3"), "ended with 3"),
            (lambda: self.write("two", copies(1), **incomplete), "threads_running"),
            (lambda: self.write("two", copies(1), schema_version="2.0"), "2.0"),
            (lambda: self.write("two", copies(5001)), "changed after its counts were reviewed"),
            (lambda: self.write("three", copies(1)), "no reviewed counts"),
            (lambda: (self.root / "programs/two.liy").unlink(), "the program is gone"),
        ):
            with self.subTest(reason=reason):
                change()
                result, output = self.assert_warns("unmeasured")
                self.assertIn(reason, output)
                self.assertIn("not_measured", self.verdicts(result).values())
                (self.root / "programs/three.liy").unlink(missing_ok=True)
                self.write("two", copies(5000, line=4))
                self.assertEqual(self.reviewed.read_text(), old)
                self.assertEqual(self.gate()[1]["status"], "passed")

    def test_another_system_has_no_verdict(self):
        self.update()
        with mock.patch.object(gate.platform, "system", lambda: "Windows"):
            _, output = self.assert_warns("skipped")
        self.assertIn("no counts for Windows, only for Linux and macOS", output)

    def test_an_error_of_the_gate_is_an_error(self):
        self.update()
        self.compiler('s/"line": 4/"line": 400/')
        code, result, output = self.gate()
        self.assertEqual((code, result["status"]), (1, "failed"))
        self.assertIn("the gate stopped: IndexError", output)

    def test_counts_of_a_wrong_result_do_not_count(self):
        self.update()
        with mock.patch.object(gate, "fingerprint", lambda _: "the same"):
            self.update()
            self.write("two", copies(1), output="43")
            _, output = self.assert_warns("unmeasured")
            self.assertIn("it printed '43\\n' instead of '42\\n'", output)
            old = self.reviewed.read_text()
            code, output = self.call("--update")
            self.assertEqual((code, self.reviewed.read_text()), (1, old))
            self.assertIn("If that is right, change it in counts.json first", output)

    def test_an_unusable_file_is_an_error(self):
        self.update()
        good = json.loads(self.reviewed.read_text())
        wrong = json.loads(self.reviewed.read_text())
        wrong["programs"]["programs/one.liy"]["counts"]["copies"] = 1
        for text in ("{", "[]", json.dumps(good | {"format": 2}), json.dumps(wrong), None):
            with self.subTest(text=text and text[:20]):
                self.reviewed.unlink()
                if text is not None:
                    self.reviewed.write_text(text)
                code, result, _ = self.gate()
                self.assertEqual((code, result["status"]), (1, "failed"))
                self.reviewed.touch()

    def test_an_update_shows_what_changed(self):
        self.assertIn("counts.json is missing", self.update())
        self.write("two", copies(7000, line=4), output="43")
        output = self.update()
        self.assertIn("copy.count 5000 -> 7000 (+40.0%)", output)
        self.assertIn("same         programs/one.liy", output)
        self.assertEqual(self.gate()[1]["status"], "passed")
        # The same counts give the same file.
        old = self.reviewed.read_text()
        self.update()
        self.assertEqual(self.reviewed.read_text(), old)

    def test_an_update_needs_all_counts_and_a_person(self):
        self.update()
        old = self.reviewed.read_text()
        code, output = self.call("--update", GITHUB_ACTIONS="true")
        self.assertEqual((code, self.reviewed.read_text()), (1, old), output)
        self.write("one", copies(1), end="does not build")
        code, output = self.call("--update")
        self.assertEqual((code, self.reviewed.read_text()), (1, old), output)

    def git(self, *arguments: str) -> None:
        names = ("-c", "user.name=test", "-c", "user.email=test@localhost")
        command = ["git", *names, "-c", "commit.gpgsign=false", *arguments]
        subprocess.run(command, cwd=self.root, check=True, capture_output=True)

    def test_an_older_commit_shows_a_rise_that_a_new_file_accepts(self):
        self.git("init", "-q", "-b", "main")
        self.update()
        self.git("add", "programs", "counts.json")
        self.git("commit", "-q", "-m", "one")
        self.git("checkout", "-q", "-b", "change")
        # The change makes copies dearer, accepts that, and changes a program.
        self.compiler('s/"count": 5000/"count": 6000/g')
        self.write("one", copies(3))
        self.update()
        self.git("commit", "-q", "-a", "-m", "two")
        env = {"GITHUB_ACTIONS": "true", "GITHUB_STEP_SUMMARY": str(self.summary)}
        code, result, output = self.gate("--against", "main", LIYANA_REQUIRE_MEMORY_COUNTS="1", **env)
        self.assertEqual((code, result["status"]), (0, "passed"))
        self.assertEqual(self.verdicts(result), {"one": "same", "two": "same"})
        self.assertEqual(self.verdicts(result, 1), {"one": "same", "two": "worse"})
        self.assertRegex(output, "::warning .*::compared with commit .*: more memory operations in")
        summary = self.summary.read_text()
        self.assertIn("| programs/two.liy | **worse** | copy.count 5000 -> 6000", summary)
        self.assertIn("`programs/two.liy:4:1` in `main`", summary)
        self.assertRegex(summary, "Run `python3 scripts/ci/memory-counts.py --against [0-9a-f]+`")

    def test_a_file_with_the_old_ending_is_compared_with_the_one_that_has_the_new_ending(self):
        for name in ("one", "two"):
            path = self.root / f"programs/{name}.liy"
            path.rename(path.with_suffix(".aic"))
        self.git("init", "-q", "-b", "main")
        self.update()
        self.git("add", "programs", "counts.json")
        self.git("commit", "-q", "-m", "one")
        self.git("checkout", "-q", "-b", "change")
        for name in ("one", "two"):
            self.git("mv", f"programs/{name}.aic", f"programs/{name}.liy")
        self.update()
        self.git("commit", "-q", "-a", "-m", "two")
        code, result, output = self.gate("--against", "main", LIYANA_REQUIRE_MEMORY_COUNTS="1")
        self.assertEqual((code, result["status"]), (0, "passed"), output)
        self.assertEqual(self.verdicts(result, 1), {"one": "same", "two": "same"})
        # A loss of the same program is still one.
        self.compiler('s/"count": 5000/"count": 6000/g')
        self.update()
        _, result, output = self.gate("--against", "main")
        self.assertEqual(self.verdicts(result, 1), {"one": "same", "two": "worse"}, output)
        self.assertIn("programs/two.liy", result["comparisons"][1]["programs"])

    def test_an_older_commit_without_counts_is_said(self):
        self.git("init", "-q", "-b", "main")
        self.git("commit", "-q", "--allow-empty", "-m", "one")
        self.update()
        for ref in ("main", "missing"):
            code, result, output = self.gate("--against", ref)
            self.assertEqual((code, result["status"], result["not_compared"]["ref"]), (0, "passed", ref))
            self.assertIn(f"not compared with {ref}", output)

    def accept(self, **changes: str) -> None:
        entry = {"program": "programs/two.liy", "function": "main", "kind": "copy.count"}
        entry |= {"owner": "someone", "reason": "#1 removes it", "until": "2100-01-31"} | changes
        file = self.root / exemptions.FILE
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(json.dumps([entry]))

    def test_an_exception_accepts_what_rose_in_its_function(self):
        other = place(4, function="other", copy={"count": 70})
        self.write("two", place(3, copy={"count": 5000}), other)
        self.update()
        self.compiler("s/5070/6070/;s/5000/6000/")
        self.accept()
        code, result, output = self.gate(LIYANA_REQUIRE_MEMORY_COUNTS="1")
        self.assertEqual((code, self.verdicts(result)["two"]), (0, "worse"), output)
        self.assertIn(
            "copy.count in `main`: accepted until 2100-01-31 by someone: #1 removes it", output
        )
        two = result["comparisons"][0]["programs"]["programs/two.liy"]
        self.assertEqual((two["above_limits"], len(two["accepted"])), ([], 1))
        # The other function counts as before.
        self.compiler("s/5070/7070/;s/5000/6000/;s/70}/1070}/")
        self.assert_warns("failed")

    def test_an_exception_that_ended_or_is_not_needed_is_said(self):
        self.update()
        self.accept()
        code, _, output = self.gate(LIYANA_REQUIRE_MEMORY_COUNTS="1")
        self.assertEqual(code, 0)
        self.assertIn("in `main` of programs/two.liy fits nothing any more", output)
        self.compiler('s/"count": 5000/"count": 6000/g')
        self.accept(until="2026-01-31")
        _, output = self.assert_warns("failed")
        self.assertIn("ended on 2026-01-31, so the loss counts again", output)

    def test_variables_for_programs_are_not_passed_on(self):
        with mock.patch.dict(os.environ, {"LIYANA_TEST_MODE": "1", "AIC_TEST_SEED": "1", "LIYANA_CLANG": "clang"}):
            gate_report.set_environment()
            self.assertNotIn("LIYANA_TEST_MODE", os.environ)
            self.assertNotIn("AIC_TEST_SEED", os.environ)
            self.assertEqual(os.environ["LIYANA_CLANG"], "clang")


if __name__ == "__main__":
    unittest.main()
