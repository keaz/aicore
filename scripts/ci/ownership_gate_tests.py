#!/usr/bin/env python3
"""Tests of `ownership-gate.py`: each program gets a verdict, and only a new second owner in
a loop or a lost answer stops a build. `make ownership-check` runs them before the gate.

The compiler is a small script here. A program is a JSON object: the names of its functions,
and a word for what each one costs. `use` in place of a word takes it from `std`.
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
spec = importlib.util.spec_from_file_location("ownership_gate", HERE / "ownership-gate.py")
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)
gate_report = sys.modules["gate_report"]
exemptions = sys.modules["exemptions"]

# `liyana check SOURCE --report-ownership=full --json` writes the program as its report, and
# `liyana diff --ownership --before OLD --after NEW --json` compares two of them. The file
# `compiler.json` next to it stands for a change of the compiler: other words for some words.
COMPILER = r"""#!%s
import json, os, sys
from pathlib import Path

ORDER = ["free", "copy", "share", "loop_share", "unknown"]

def way(line):
    at = {"file": "FILE", "line": line, "column": 5}
    return {"steps": [{"function": "main", "site": "call:f#1", "at": at, "in_loop": False}]}

def share(in_loop):
    keeper = {"kind": "call", "name": "keep"}
    return {"value": "'items'", "kept_by": keeper, "in_loop": in_loop}

CHANGES = {
    "copy": {"kind": "operation_added", "operations": ["copy", "allocate"]},
    "share": {"kind": "share_added", "new": share(False)},
    "loop_share": {"kind": "share_added", "new": share(True)},
    "unknown": {
        "kind": "answer_lost",
        "operations": ["copy"],
        "reasons": [{"reason": "extern", "name": "f"}],
    },
}

def check(source):
    program = json.loads(Path(source).read_text())
    if "error" in program:
        warning = {"code": "E1", "severity": "warning", "message": "no reason"}
        error = {"code": "E1000", "severity": "error", "message": program["error"]}
        print(json.dumps({"ok": False, "diagnostics": [warning, error]}))
        sys.exit(1)
    std = json.loads(next(Path(os.environ["LIYANA_STD_ROOT"]).glob("costs.*")).read_text())
    other = json.loads(Path(sys.argv[0]).with_name("compiler.json").read_text())
    words = {name: std["std.costs::f"] if word == "use" else word for name, word in program.items()}
    words = {name: other.get(word, word) for name, word in words.items()}
    file, source = Path(source).name, [Path(source).read_text(), std]
    print(json.dumps({"ok": True, "file": file, "source": source, "words": words}))

def diff(before, now):
    before, now = (json.loads(Path(name).read_text()) for name in (before, now))
    if "model" in before:
        error = {"code": "model_differs", "message": "make both reports with one compiler"}
        print(json.dumps({"schema_version": "1.0", "ok": False, "error": error}))
        sys.exit(2)
    functions = []
    for name, word in now["words"].items():
        old = before["words"].get(name)
        entry = {"key": name, "file": now["file"], "line": 3}
        if old is None:
            functions.append(entry | {"verdict": "added"})
        elif old != word and ORDER.index(word) < ORDER.index(old):
            change = {"kind": "operation_removed", "verdict": "better", "operations": [old]}
            functions.append(entry | {"verdict": "better", "begins_in": name, "changes": [change]})
        elif old != word:
            change = json.dumps(CHANGES[word] | {"way": way(7)}).replace("FILE", now["file"])
            change = json.loads(change) | {"verdict": "worse"}
            begins_in = "main" if name.startswith("caller") else name
            verdict = {"match": "key", "verdict": "worse", "begins_in": begins_in}
            functions.append(entry | verdict | {"changes": [change]})
    functions += [
        {"key": name, "file": before["file"], "line": 3, "verdict": "removed"}
        for name in before["words"].keys() - now["words"].keys()
    ]
    order = ["worse", "review", "better", "added", "removed"]
    functions.sort(key=lambda it: (order.index(it["verdict"]), it.get("begins_in") != it["key"]))
    answer = {"schema_version": "1.0", "ok": True, "functions": functions}
    print(json.dumps(answer | {"same_source": before["source"] == now["source"]}))

if sys.argv[1] == "check":
    check(sys.argv[2])
else:
    diff(sys.argv[4], sys.argv[6])
""" % sys.executable


class Ownership(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="liyana-ownership-tests.")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.summary = self.root / "summary.md"
        for module, name, value in (
            (gate, "ROOT", self.root),
            (gate, "FOLDERS", ("programs",)),
            (gate, "REVIEWED", "reviewed"),
            (gate, "RESULTS", self.root / "target" / "ownership.json"),
            (gate.examples, "ROOT", self.root),
            # `git status` takes long.
            (gate_report, "first_line", lambda *command: None),
        ):
            patch = mock.patch.object(module, name, value)
            patch.start()
            self.addCleanup(patch.stop)
        # A test that fails must not stop the others.
        self.addCleanup(setattr, gate.examples, "is_stopping", False)
        self.aic = self.root / "aic"
        self.aic.write_text(COMPILER)
        self.aic.chmod(0o755)
        self.compiler()
        self.write("std/costs", {"std.costs::f": "free"})
        self.write("programs/one", {"main": "free"})
        self.write("programs/two", {"main": "copy", "caller": "use"})

    def compiler(self, **words: str) -> None:
        """From now on, the compiler makes other costs from the same source."""
        (self.root / "compiler.json").write_text(json.dumps(words))

    def write(self, name: str, functions: dict[str, str]) -> None:
        path = self.root / f"{name}.liy"
        path.parent.mkdir(exist_ok=True)
        path.write_text(json.dumps(functions))

    def reports(self) -> dict[str, str]:
        return {path.stem: path.read_text() for path in (self.root / "reviewed").glob("*.json")}

    def call(self, *arguments: str, **env: str) -> tuple[int, str]:
        output = io.StringIO()
        with (
            mock.patch.dict(os.environ, {"GITHUB_ACTIONS": "", "GITHUB_STEP_SUMMARY": "", **env}),
            mock.patch("sys.argv", ["ownership-gate.py", "--aic", str(self.aic), *arguments]),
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
        self.assertTrue(last.startswith(f"ownership: {result['status'].upper()}: "), output)
        return code, result, output

    def verdicts(self, result: dict, which: int = 0) -> dict[str, str]:
        programs = result["comparisons"][which]["programs"]
        return {Path(name).stem: it["verdict"] for name, it in programs.items()}

    def assert_warns(self, status: str) -> tuple[dict, str]:
        """The result is a warning, and an error when a verdict is required."""
        code, result, output = self.gate()
        self.assertEqual((code, result["status"]), (0, status), output)
        code, result, output = self.gate(LIYANA_REQUIRE_OWNERSHIP="1")
        self.assertEqual((code, result["status"]), (1, status), output)
        return result, output

    def test_the_same_reports_pass(self):
        self.update()
        code, result, output = self.gate(LIYANA_REQUIRE_OWNERSHIP="1")
        self.assertEqual((code, result["status"]), (0, "passed"), output)
        self.assertEqual(self.verdicts(result), {"one": "same", "two": "same"})

    def test_a_new_share_in_a_loop_is_named_and_goes_away_again(self):
        self.update()
        self.compiler(copy="loop_share")
        result, output = self.assert_warns("failed")
        self.assertEqual(self.verdicts(result), {"one": "same", "two": "worse"})
        two = result["comparisons"][0]["programs"]["programs/two.liy"]
        self.assertEqual((two["can_stop"], two["cause"]), (["main"], "the compiler"))
        self.assertEqual(two["functions"][0]["can_stop"], ["share_added"])
        self.assertIn(
            "    programs/two.liy:3 main\n"
            "      worse: a second owner on every turn of a loop: 'items', kept by the call "
            "`keep`, at programs/two.liy:7:5 (can stop a build)\n",
            output,
        )
        self.assertEqual(
            two["commands"],
            [
                "liyana check programs/two.liy --report-ownership=full --json > now.json",
                "liyana diff --ownership --before reviewed/two.json --after now.json",
            ],
        )
        self.compiler()
        self.assertEqual(self.gate()[1]["status"], "passed")

    def test_a_lost_answer_stops_a_build_too(self):
        self.update()
        self.write("programs/one", {"main": "unknown"})
        _, output = self.assert_warns("failed")
        self.assertIn("nobody knows any more: copy (extern f), at", output)

    def test_other_losses_only_warn(self):
        self.update()
        for word in ("copy", "share"):
            with self.subTest(word=word):
                self.write("programs/one", {"main": word})
                code, result, output = self.gate(LIYANA_REQUIRE_OWNERSHIP="1")
                self.assertEqual((code, self.verdicts(result)["one"]), (0, "worse"), output)
                self.assertIn("1 worse. A reviewer must agree", output)
                self.assertNotIn("can stop a build", output)

    def test_a_guess_does_not_stop_a_build(self):
        share = {"kind": "share_added", "new": {"in_loop": True}}
        for match, change, expected in (
            ("key", share, ["share_added"]),
            ("moved", share, ["share_added"]),
            ("maybe_renamed", share, []),
            ("key", {"kind": "share_added", "new": {"in_loop": False}}, []),
            ("key", {"kind": "reason_added"}, ["reason_added"]),
            ("key", {"kind": "place_added"}, []),
        ):
            function = {"match": match, "changes": [{"kind": "operation_added"}, change]}
            self.assertEqual(gate.stopping_kinds(function), expected, function)

    def test_callers_are_in_the_line_of_the_function_that_changed(self):
        self.write("programs/two", {"caller": "free", "main": "free", "caller2": "free"})
        self.update()
        self.write("programs/two", {"caller": "copy", "main": "copy", "caller2": "copy"})
        _, result, output = self.gate()
        two = result["comparisons"][0]["programs"]["programs/two.liy"]
        self.assertEqual(len(two["functions"]), 3)
        self.assertIn(
            "    programs/two.liy:3 main\n      worse: new: copy, allocate, "
            "at programs/two.liy:7:5; also in caller, caller2\n",
            output,
        )

    def test_better_and_other_functions_pass(self):
        self.update()
        self.write("programs/one", {"main": "free", "new": "copy"})
        self.write("programs/two", {"main": "free", "caller": "use"})
        code, result, output = self.gate(LIYANA_REQUIRE_OWNERSHIP="1")
        self.assertEqual((code, result["status"]), (0, "passed"), output)
        self.assertEqual(self.verdicts(result), {"one": "changed", "two": "better"})
        self.assertIn("--update` accepts the new reports", output)

    def test_each_reason_for_no_verdict_is_said(self):
        self.update()
        old = self.reports()
        reviewed = self.root / "reviewed/two.json"
        other = json.dumps(json.loads(old["two"]) | {"model": 2})
        for change, reason in (
            (lambda: self.write("programs/two", {"error": "wrong"}), "E1000: wrong"),
            (lambda: self.write("programs/three", {"main": "free"}), "no reviewed report"),
            (lambda: (self.root / "programs/two.liy").unlink(), "the program is gone"),
            (lambda: reviewed.write_text(other), "model_differs: make both reports"),
            (lambda: reviewed.write_text("{"), "`liyana diff` ended with 1"),
        ):
            with self.subTest(reason=reason):
                change()
                result, output = self.assert_warns("unmeasured")
                self.assertIn(reason, output)
                self.assertIn("not_compared", self.verdicts(result).values())
                (self.root / "programs/three.liy").unlink(missing_ok=True)
                self.write("programs/two", {"main": "copy", "caller": "use"})
                reviewed.write_text(old["two"])
                self.assertEqual(self.gate()[1]["status"], "passed")

    def test_another_system_has_no_verdict(self):
        self.update()
        with mock.patch.object(gate.platform, "system", lambda: "Windows"):
            self.assert_warns("skipped")

    def test_no_reports_are_an_error(self):
        code, result, output = self.gate()
        self.assertEqual((code, result["status"]), (1, "failed"))
        self.assertIn("this commit has no reviewed reports", output)

    def test_an_update_writes_only_what_changed(self):
        self.update()
        old = self.reports()
        self.assertEqual(old.keys(), {"one", "two"})
        # The same costs from another source.
        (self.root / "programs/one.liy").write_text('{\n"main": "free"}')
        self.assertIn("nothing written", self.update())
        self.write("programs/two", {"main": "loop_share", "caller": "use"})
        output = self.update()
        self.assertIn("a second owner on every turn of a loop", output)
        self.assertIn("wrote 1 reports", output)
        self.assertEqual(self.reports()["one"], old["one"])
        self.assertNotEqual(self.reports()["two"], old["two"])
        self.assertEqual(self.gate()[1]["status"], "passed")
        (self.root / "programs/two.liy").unlink()
        self.update()
        self.assertEqual(self.reports(), {"one": old["one"]})

    def test_an_update_needs_all_reports_and_a_person(self):
        self.update()
        old = self.reports()
        self.write("programs/one", {"main": "copy"})
        code, output = self.call("--update", GITHUB_ACTIONS="true")
        self.assertEqual((code, self.reports()), (1, old), output)
        self.write("programs/two", {"error": "wrong"})
        code, output = self.call("--update")
        self.assertEqual((code, self.reports()), (1, old), output)

    def git(self, *arguments: str) -> None:
        names = ("-c", "user.name=test", "-c", "user.email=test@localhost")
        command = ["git", *names, "-c", "commit.gpgsign=false", *arguments]
        subprocess.run(command, cwd=self.root, check=True, capture_output=True)

    def commit(self) -> None:
        """Makes the reviewed reports and a commit, and starts a branch."""
        self.update()
        self.git("init", "-q", "-b", "main")
        self.git("add", "programs", "reviewed", "std")
        self.git("commit", "-q", "-m", "one")
        self.git("checkout", "-q", "-b", "change")

    def test_an_older_commit_shows_a_loss_that_an_update_accepts(self):
        self.commit()
        self.compiler(copy="loop_share")
        self.write("programs/one", {"main": "loop_share"})
        self.update()
        env = {"GITHUB_ACTIONS": "true", "GITHUB_STEP_SUMMARY": str(self.summary)}
        code, result, output = self.gate("--against", "main", LIYANA_REQUIRE_OWNERSHIP="1", **env)
        self.assertEqual((code, result["status"]), (0, "passed"), output)
        self.assertEqual(self.verdicts(result), {"one": "same", "two": "same"})
        self.assertEqual(self.verdicts(result, 1), {"std": "same"})
        # The program of the older commit, and not the one that changed with its report.
        self.assertEqual(self.verdicts(result, 2), {"one": "same", "two": "worse"})
        two = result["comparisons"][2]["programs"]["programs/two.liy"]
        self.assertEqual(two["cause"], "the compiler")
        self.assertRegex(two["commands"][0], "^git show [0-9a-f]+:reviewed/two.json > before.json$")
        self.assertRegex(output, "::warning .*::compared with commit .*: 1 same, 1 worse")
        summary = self.summary.read_text()
        self.assertRegex(summary, "Run `python3 scripts/ci/ownership-gate.py --against [0-9a-f]+`")
        self.assertIn(
            "| programs/two.liy | **worse**, because of the compiler | `programs/two.liy:3 main` "
            "| worse: a second owner on every turn of a loop",
            summary,
        )

    def test_a_file_with_the_old_ending_is_compared_with_the_one_that_has_the_new_ending(self):
        names = ("programs/one", "programs/two", "std/costs")
        for name in names:
            path = self.root / f"{name}.liy"
            path.rename(path.with_suffix(".aic"))
        self.commit()
        for name in names:
            self.git("mv", f"{name}.aic", f"{name}.liy")
        code, result, output = self.gate("--against", "main", LIYANA_REQUIRE_OWNERSHIP="1")
        self.assertEqual((code, result["status"]), (0, "passed"), output)
        self.assertEqual(self.verdicts(result, 1), {"std": "same"})
        self.assertEqual(self.verdicts(result, 2), {"one": "same", "two": "same"})
        self.assertIn("programs/two.liy", result["comparisons"][2]["programs"])
        # A loss of the same program is still one.
        self.compiler(copy="loop_share")
        _, result, output = self.gate("--against", "main")
        self.assertEqual(self.verdicts(result, 2), {"one": "same", "two": "worse"}, output)

    def test_a_loss_in_std_is_found_in_std(self):
        self.commit()
        self.write("std/costs", {"std.costs::f": "loop_share"})
        self.update()
        code, result, output = self.gate("--against", "main", LIYANA_REQUIRE_OWNERSHIP="1")
        self.assertEqual((code, result["status"]), (1, "failed"), output)
        self.assertEqual(self.verdicts(result), {"one": "same", "two": "same"})
        self.assertEqual(self.verdicts(result, 1), {"std": "worse"})
        self.assertEqual(self.verdicts(result, 2), {"one": "same", "two": "worse"})
        two = result["comparisons"][2]["programs"]["programs/two.liy"]
        self.assertEqual(two["cause"], "std")
        # A change of the compiler too.
        self.compiler(copy="share")
        two = self.gate("--against", "main")[1]["comparisons"][2]["programs"]["programs/two.liy"]
        self.assertEqual(two["cause"], "the compiler and std")

    def test_an_older_std_that_does_not_compile_is_said(self):
        self.commit()
        self.git("checkout", "-q", "main")
        self.write("std/costs", {"std.costs::f": "free", "error": "old"})
        self.git("commit", "-q", "-a", "-m", "two")
        self.write("std/costs", {"std.costs::f": "free"})
        code, result, output = self.gate("--against", "main", LIYANA_REQUIRE_OWNERSHIP="1")
        self.assertEqual((code, self.verdicts(result, 1)), (0, {"std": "not_compared"}), output)
        self.assertIn("std/costs.liy: `liyana check` ended with 1: E1000: old", output)

    def test_an_older_commit_without_reports_is_said(self):
        self.git("init", "-q", "-b", "main")
        self.git("add", "std")
        self.git("commit", "-q", "-m", "one")
        self.update()
        self.write("std/costs", {"std.costs::f": "copy"})
        for ref in ("main", "missing"):
            code, result, output = self.gate("--against", ref)
            self.assertEqual((code, result["not_compared"]["ref"]), (0, ref), output)
            self.assertIn(f"not compared with {ref}", output)
            is_known = ref == "main"
            self.assertEqual(len(result["comparisons"]), 2 if is_known else 1)

    def accept(self, *entries: dict) -> None:
        """Writes an exception for each entry, which has only what is different."""
        base = {"program": "programs/two.liy", "function": "main", "kind": "share_added"}
        base |= {"owner": "someone", "reason": "#1 removes it", "until": "2100-01-31"}
        file = self.root / exemptions.FILE
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(json.dumps([base | entry for entry in entries]))

    def test_an_exception_accepts_a_finding_until_its_day(self):
        self.write("programs/two", {"main": "copy", "caller": "copy"})
        self.update()
        self.compiler(copy="loop_share")
        self.accept({})
        code, result, output = self.gate(LIYANA_REQUIRE_OWNERSHIP="1")
        self.assertEqual((code, self.verdicts(result)["two"]), (0, "worse"), output)
        self.assertIn("(accepted until 2100-01-31 by someone: #1 removes it)", output)
        self.assertNotIn("can stop a build", output)
        two = result["comparisons"][0]["programs"]["programs/two.liy"]
        self.assertEqual([it["accepted"][0]["owner"] for it in two["functions"]], ["someone"] * 2)
        # The last day counts.
        for day, expected in (("2100-01-31", 0), ("2100-02-01", 1)):
            today = exemptions.datetime.date.fromisoformat(day)
            with mock.patch.object(exemptions, "today", lambda: today):
                code, _, output = self.gate(LIYANA_REQUIRE_OWNERSHIP="1")
                self.assertEqual(code, expected, output)
                self.assertEqual(self.gate()[0], 0)
        self.assertIn("ended on 2100-01-31, so the loss counts again", output)

    def test_an_exception_for_something_else_accepts_nothing(self):
        self.update()
        self.compiler(copy="loop_share")
        for other in (
            {"program": "programs/one.liy"},
            {"function": "caller"},
            {"kind": "answer_lost"},
        ):
            with self.subTest(other=other):
                self.accept(other)
                _, output = self.assert_warns("failed")
                self.assertIn("fits nothing any more. Remove it from", output)

    def test_a_broken_file_with_exceptions_is_an_error(self):
        self.update()
        file = self.root / exemptions.FILE
        for entry, reason in (
            ({"until": "2100-1-31"}, "entry 1 needs a day such as 2027-01-31 in `until`"),
            ({"until": "20270131"}, "entry 1 needs a day such as 2027-01-31 in `until`"),
            ({"owner": " "}, "entry 1 has a field without a text"),
            ({"kind": "place_added"}, "entry 1 has the kind place_added"),
            ({"more": "x"}, "entry 1 needs program, function, kind, owner, reason, until"),
        ):
            with self.subTest(entry=entry):
                self.accept(entry)
                code, result, output = self.gate()
                self.assertEqual((code, result["status"]), (1, "failed"), output)
                self.assertIn(reason, output)
        file.write_text("{")
        self.assertEqual(self.gate()[0], 1)
        # The counts gate reads this one.
        self.accept({"kind": "copy.count"})
        code, _, output = self.gate(LIYANA_REQUIRE_OWNERSHIP="1")
        self.assertEqual((code, "copy.count" in output), (0, False), output)

    def test_a_new_exception_does_not_hide_a_loss_from_the_reviewer(self):
        self.commit()
        self.compiler(copy="loop_share")
        self.write("std/costs", {"std.costs::f": "loop_share"})
        self.accept({}, {"program": "std", "function": "std.costs::f"})
        code, result, output = self.gate("--against", "main", LIYANA_REQUIRE_OWNERSHIP="1")
        self.assertEqual((code, result["status"]), (0, "passed"), output)
        self.assertEqual(output.count("is new. A reviewer must agree: accepted until"), 2)
        of_commit = result["comparisons"][2]["programs"]["programs/two.liy"]
        self.assertEqual(of_commit["can_stop"], ["main", "caller"])
        self.assertNotIn("fits nothing", output)
        # Without the older commit nothing says whether the one for `std` is needed.
        self.assertNotIn("fits nothing", self.gate()[2])
        self.git("add", "benchmarks")
        self.git("commit", "-q", "-m", "two")
        output = self.gate("--against", "HEAD", LIYANA_REQUIRE_OWNERSHIP="1")[2]
        self.assertNotIn("is new", output)


if __name__ == "__main__":
    unittest.main()
