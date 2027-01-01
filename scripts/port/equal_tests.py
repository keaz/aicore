#!/usr/bin/env python3
"""Tests of `equal.py` with small test compilers. `make port-equal` runs them first."""

import contextlib
import io
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import corpus as corpora
import equal as tool

# A test compiler: it writes its command and the texts of its input. The exit code is 1 for a
# text with `wrong`, and the input goes to standard error too.
COMPILER = """#!/bin/sh
for input; do :; done
echo "$1 $2"
cat "$input"
echo "read $input" >&2
if grep -q wrong "$input"; then exit 1; fi
"""
TEXTS = {"one": "fn a()\n", "two": "fn b()\nfn wrong()\nfn c()\n", "three": "fn d()\n"}
CHECK, AST = "check --json", "ast --json"


class Case(unittest.TestCase):
    """A repository with a corpus of one tracked file and the entries of `TEXTS`."""

    @classmethod
    def setUpClass(cls) -> None:
        """All tests of a class start with a copy of this repository."""
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        first = cls()
        first.use(Path(folder.name))
        (first.root / "std").mkdir(parents=True)
        (first.root / "examples").mkdir()
        (first.root / "examples/tracked.liy").write_text("fn tracked()\n")
        first.port.mkdir(parents=True)
        first.write_corpus(TEXTS)
        first.write_exceptions([])
        first.write_list({})
        first.git("init", "-q")
        first.commit("Add the corpus")
        cls.first = first

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.use(Path(os.path.realpath(folder.name)))
        shutil.copytree(self.first.root, self.root)
        self.compiler = self.program("reference", COMPILER)
        self.copy = self.program("copy", COMPILER)

    def use(self, folder: Path) -> None:
        self.root = folder / "repository"
        self.port = self.root / corpora.CORPUS

    def git(self, *arguments: str) -> None:
        who = ["-c", "user.name=Test", "-c", "user.email=test@example.invalid"]
        subprocess.run(["git", "-C", str(self.root), *who, *arguments], check=True)

    def commit(self, message: str) -> None:
        self.git("add", ".")
        self.git("commit", "-q", "--allow-empty", "--no-verify", "-m", message)

    def write_corpus(self, texts: dict[str, str]) -> None:
        corpus = corpora.Corpus(self.port)
        origin = corpora.Origin("tests/a_tests.rs", "first")
        for name, text in texts.items():
            entry = corpora.Entry("file", {"main.liy": text.encode()})
            entry.add(origin, [{"run": ["check", "{file}"]}])
            corpus.entries[name] = entry
        corpus.entries["examples/tracked.liy"] = corpora.Entry("file")
        corpus.write()

    def write_list(self, lines: dict[str, list[str]]) -> None:
        pairs = {tool.Pair(command, entry) for entry, of in lines.items() for command in of}
        (self.port / tool.LIST).write_text(tool.text_of_list(pairs))

    def write_exceptions(self, values: list[object]) -> None:
        (self.port / tool.EXCEPTIONS).write_text(json.dumps(values))

    def program(self, name: str, text: str) -> str:
        path = self.root.parent / name
        path.write_text(text)
        path.chmod(0o755)
        return str(path)

    def changed(self, old: str, new: str) -> str:
        """A test compiler that differs from the reference."""
        self.assertIn(old, COMPILER)
        return self.program("candidate", COMPILER.replace(old, new))

    def run_tool(self, what: str, candidate: str | None = None, *options: str) -> tuple[int, str]:
        output = io.StringIO()
        compilers = ["--reference", self.compiler, "--candidate", candidate or self.copy]
        arguments = [what] if what == "prune" else [what, *compilers, "--jobs", "2", *options]
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            code = tool.main(arguments, self.root)
        return code, output.getvalue()

    def report(self) -> dict[str, object]:
        return json.loads((self.root / tool.FOLDER / "report.json").read_text())

    def assert_fails(self, result: tuple[int, str], *texts: str) -> None:
        self.assertEqual(result[0], 1, result[1])
        for text in texts:
            self.assertIn(text, result[1])


class Comparison(Case):
    def test_the_candidate_runs_in_another_checkout(self) -> None:
        second = self.root.parent / "second"
        shutil.copytree(self.root, second)
        options = ("--command", CHECK, "--second-folder", str(second))
        self.compiler = self.changed('"$1 $2"', '"$1 $2 $(basename "$LIYANA_STD_ROOT")"')
        code, output = self.run_tool("all", self.compiler, *options)
        self.assertEqual(code, 0, output)
        self.assertEqual(self.report()["candidate"], [self.compiler, tool.RELATIVE])
        # A compiler that writes its folder, and one that writes the folder of `std`.
        for written in ('"$PWD"', '"$LIYANA_STD_ROOT"'):
            self.compiler = self.changed('"$1 $2"', written)
            result = self.run_tool("all", self.compiler, *options)
            self.assert_fails(result, "standard output, line 1", "/repository", "/second")
        for wrong in (self.root, self.root.parent):
            result = self.run_tool("all", self.copy, "--second-folder", str(wrong))
            self.assert_fails(result, "is not another checkout of this repository")

    def test_the_reference_is_equal_to_itself(self) -> None:
        code, output = self.run_tool("all", self.compiler)
        self.assertEqual(code, 0, output)
        self.assertIn("the reference is on both sides", output)
        for command in tool.COMMANDS:
            self.assertIn(f"`{command}`: 4 of 4 pairs are equal (100.00 %)", output)
        self.assertIn("exit codes of the reference: 0: 3, 1: 1", output)

    def test_one_different_byte_names_the_pair_and_the_line(self) -> None:
        candidate = self.changed('cat "$input"', "sed 's/fn wrong/fn Wrong/' \"$input\"")
        result = self.run_tool("all", candidate, "--command", CHECK)
        self.assert_fails(
            result,
            "`check --json` for two: standard output, line 3",
            "reference: 'fn wrong()\\n'",
            "candidate: 'fn Wrong()\\n'",
            f"/target/port-equal/entries/two && {candidate} check --json main.liy",
            "`check --json`: 3 of 4 pairs are equal (75.00 %)",
        )
        self.assertNotIn("for one:", result[1])
        self.write_list({"one": [CHECK]})
        self.assertEqual(self.run_tool("list", candidate)[0], 0)
        self.write_list({"one": [CHECK], "two": [CHECK]})
        self.assert_fails(self.run_tool("list", candidate), "`check --json` for two")

    def test_standard_error_the_exit_code_and_the_end_count(self) -> None:
        for old, new, texts in (
            ('"read $input" >&2', '"Read $input" >&2', ["standard error, line 1", "'Read main.liy"]),
            ("exit 1", "exit 2", ["exit code", "reference: 1", "candidate: 2"]),
            ("exit 1", "kill -9 $$", ["exit code", "reference: 1", "candidate: -9"]),
            (
                'cat "$input"',
                'head -n 2 "$input"',
                ["standard output, line 4", "candidate: (the output ends before this line)"],
            ),
            (
                'cat "$input"',
                'printf %s "$(cat "$input")"',
                ["line 4", "reference: 'fn c()\\n'", "candidate: 'fn c()'"],
            ),
        ):
            with self.subTest(new=new):
                result = self.run_tool("all", self.changed(old, new), "--command", CHECK)
                self.assert_fails(result, "`check --json` for two: ", *texts)

    def test_a_program_that_stops_early_says_how_it_ended(self) -> None:
        # Nothing of its output is there, and the reason is in the errors.
        stopped = "echo 'stack: 1' >&2; echo more >&2; kill -SEGV $$"
        candidate = self.changed('cat "$input"', stopped)
        self.assert_fails(
            self.run_tool("all", candidate, "--command", CHECK),
            "for two: standard output, line 2",
            "candidate: (the output ends before this line)",
            "the reference ended with exit code 1, its errors start with 'read main.liy'",
            "the candidate ended with signal 11 (SIGSEGV), its errors start with 'stack: 1'",
        )
        # The end says nothing when it is the same.
        candidate = self.changed('cat "$input"', "true")
        self.assertNotIn("ended with", self.run_tool("all", candidate, "--command", CHECK)[1])

    def test_a_long_line_shows_the_place_of_the_difference(self) -> None:
        self.write_corpus({"long": "x" * 5000 + "a" + "y" * 5000})
        result = self.run_tool("all", self.changed('cat "$input"', 'tr a b < "$input"'), "--command", CHECK)
        self.assert_fails(result, "for long: standard output, line 2", "xa" + "y" * 20, "xb")
        self.assertIn("(from byte 4921)", result[1])
        self.assertLess(max(map(len, result[1].splitlines())), 400)

    def test_a_program_without_an_end_is_different(self) -> None:
        candidate = self.changed("exit 1", "sleep 60")
        options = ["--command", CHECK, "--timeout", "1"]
        texts = ["`check --json` for two: timeout", "reference: 1", "candidate: timeout"]
        self.assert_fails(self.run_tool("all", candidate, *options), *texts)
        # Also when both have none.
        self.compiler = candidate
        texts[1] = "reference: timeout"
        self.assert_fails(self.run_tool("all", candidate, *options), *texts)

    def test_the_report_has_the_numbers_of_each_pair(self) -> None:
        candidate = self.changed("exit 1", "sleep 0.3; exit 1")
        code, output = self.run_tool("all", candidate, "--command", AST)
        self.assertEqual(code, 0, output)
        report = self.report()
        self.assertEqual([it["entry"] for it in report["pairs"]], sorted([*TEXTS, "examples/tracked.liy"]))
        for pair in report["pairs"]:
            for side in ("reference", "candidate"):
                self.assertGreater(pair[side]["seconds"], 0)
                self.assertGreater(pair[side]["peak"], 100_000)
        [two] = [it for it in report["pairs"] if it["entry"] == "two"]
        # Not against the reference: on a busy machine its start can take longer than the sleep.
        self.assertGreaterEqual(two["candidate"]["seconds"], 0.3)
        for name, key in (("time_ratio", "seconds"), ("memory_ratio", "sum_of_peaks")):
            sides = report["sides"]
            self.assertEqual(report[name], sides["candidate"][key] / sides["reference"][key])

    def test_no_peak_is_lower_than_the_one_that_the_report_names(self) -> None:
        self.assertEqual(self.run_tool("all", None, "--command", CHECK)[0], 0)
        report = self.report()
        peaks = [it[side]["peak"] for it in report["pairs"] for side in ("reference", "candidate")]
        self.assertLessEqual(report["least_peak"], min(peaks))

    def test_a_ratio_above_its_limit_fails(self) -> None:
        candidate = self.changed("exit 1", "sleep 1; exit 1")
        options = ["--command", CHECK]
        # Far below each ratio, because a busy machine can make both programs equally slow.
        result = self.run_tool("all", candidate, *options, "--time-limit", "0.01")
        self.assert_fails(result, "the time ratio is ", ", and the limit is 0.01")
        result = self.run_tool("all", candidate, *options, "--memory-limit", "0.01")
        self.assert_fails(result, "the memory ratio is ", ", and the limit is 0.01")
        limits = ["--time-limit", "10000", "--memory-limit", "100"]
        self.assertEqual(self.run_tool("all", candidate, *options, *limits)[0], 0)

    def limits_of_make(self) -> list[str]:
        """The limits that `make port-equal` gives to the tool."""
        listed = subprocess.run(
            ["make", "-n", "-C", str(corpora.ROOT), "port-equal", "CANDIDATE=x"],
            check=True, capture_output=True, text=True,
        )
        [command] = re.findall(r"equal\.py list .*?(--time-limit \S+ --memory-limit \S+)",
                               listed.stdout, re.DOTALL)
        return command.split()

    def test_a_slower_candidate_and_one_with_more_memory_fail(self) -> None:
        limits = self.limits_of_make()
        self.write_list({name: [CHECK] for name in TEXTS})
        self.commit("Add pairs")
        # On a busy machine the reference is slow too.
        self.assertEqual(self.run_tool("all", None, "--command", CHECK)[0], 0)
        seconds = max(2, 6 * self.report()["sides"]["reference"]["seconds"])
        slow = self.changed("exit 1", f"sleep {seconds:.1f}; exit 1")
        self.assert_fails(self.run_tool("list", slow, *limits), "the time ratio is ")
        python = shlex.quote(sys.executable)
        large = self.changed("exit 1", f"{python} -c 'b\"x\" * 300_000_000'; exit 1")
        self.assert_fails(self.run_tool("list", large, *limits), "the memory ratio is ")

    def test_the_large_files_have_ratios_of_their_own(self) -> None:
        """Many short files hide that a compiler is slow for a long one."""
        long = "fn wrong()\n" * (tool.LARGE // 10)
        self.write_corpus({**{f"short{at}": "fn a()\n" for at in range(20)}, "long": long})
        slow = self.changed("exit 1", "sleep 0.3; exit 1")
        code, output = self.run_tool("all", slow, "--command", CHECK)
        self.assertEqual(code, 0, output)
        self.assertIn("time of 1 pairs from 100 KB: ", output)
        report = self.report()
        all_pairs, large = report["time_ratio"], report["large"]["time_ratio"]
        self.assertGreater(large, all_pairs)
        limits = {"time_ratio": (all_pairs + large) / 2}
        [problem] = tool.problems_of_report(report, limits, None, None)
        self.assertTrue(problem.startswith("the time ratio of the large files is "), problem)

    def test_a_program_that_is_not_there_is_an_error(self) -> None:
        self.assert_fails(self.run_tool("all", "target/debug/nothing"), "there is no program")


class Lists(Case):
    def test_an_empty_list_needs_no_compiler(self) -> None:
        self.compiler = self.copy = "nothing"
        self.assertEqual(self.run_tool("list"), (0, "port-equal: ok, the ratchet list has no pair yet\n"))

    def test_the_reference_is_no_candidate_for_the_list(self) -> None:
        self.write_list({"one": [CHECK]})
        self.assert_fails(self.run_tool("list", self.compiler), "that proves nothing")
        self.assertEqual(self.run_tool("list")[0], 0)

    def test_a_run_adds_the_equal_pairs(self) -> None:
        candidate = self.changed('cat "$input"', "sed 's/fn wrong/fn Wrong/' \"$input\"")
        self.assertEqual(self.run_tool("all", candidate, "--command", CHECK, "--add")[0], 1)
        expected = {tool.Pair(CHECK, name) for name in ("one", "three", "examples/tracked.liy")}
        self.assertEqual(tool.read_list((self.port / tool.LIST).read_text(), "list"), expected)
        self.assertEqual(self.run_tool("list", candidate)[0], 0)
        # With all entries it is one line, which also counts for an entry that comes later.
        self.assertEqual(self.run_tool("all", None, "--command", CHECK, "--add")[0], 0)
        self.assertEqual((self.port / tool.LIST).read_text(), '{\n"*": ["check --json"],\n"version": 1\n}\n')
        self.write_corpus(TEXTS | {"four": "fn wrong()\n"})
        self.assert_fails(self.run_tool("list", candidate), "for four:", "for two:")

    def test_two_lines_for_one_entry_count_together(self) -> None:
        text = '{\n"one": ["ast --json"],\n"one": ["check --json"],\n"version": 1\n}\n'
        pairs = tool.read_list(text, "list")
        self.assertEqual(pairs, {tool.Pair(AST, "one"), tool.Pair(CHECK, "one")})
        self.assertIn('"one": ["ast --json", "check --json"],\n', tool.text_of_list(pairs))

    def test_a_wrong_list_is_an_error(self) -> None:
        for text, message in (
            ("{", "equal.json: "),
            ('{"version": 2}', "this tool reads version 1, not 2"),
            ('{"one": "check --json"}', "one needs a list of commands"),
            ('{"one": ["run"]}', "`run` for one: `equal.py` does not know this command"),
            ('{"gone": ["ast --json"]}', "`ast --json` for gone: the corpus has no such entry"),
        ):
            with self.subTest(text=text):
                (self.port / tool.LIST).write_text(text)
                self.assert_fails(self.run_tool("list"), message)

    def test_prune_takes_away_the_entries_that_are_gone(self) -> None:
        self.write_list({"one": [AST], "two": [AST]})
        self.commit("Add two pairs")
        self.write_corpus({"one": TEXTS["one"]})
        self.assert_fails(self.run_tool("list"), "for two: the corpus has no such entry", "prune")
        self.assertEqual(self.run_tool("prune"), (0, "port-equal: 1 pair left with their entries\n"))
        self.assertEqual(self.run_tool("list")[0], 0)
        # The commit needs no reason, because the entry left the corpus too.
        self.commit("Change a test")
        self.assertEqual(self.run_tool("list")[0], 0)


class Exceptions(Case):
    def exception(self, entry: str = "two", **changes: object) -> dict[str, object]:
        value = {"command": CHECK, "entry": entry, "reason": "It has another text.", "issue": 662}
        return value | changes

    def test_an_exception_may_be_different_until_it_is_equal(self) -> None:
        self.write_exceptions([self.exception()])
        candidate = self.changed('cat "$input"', "sed 's/fn wrong/fn Wrong/' \"$input\"")
        self.write_list({"*": [CHECK]})
        code, output = self.run_tool("list", candidate)
        self.assertEqual(code, 0, output)
        self.assertIn("3 of 4 pairs are equal", output)
        self.assert_fails(self.run_tool("list"), "`check --json` for two is equal, so take the exception away")

    def test_too_many_exceptions_are_an_error(self) -> None:
        names = [f"entry-{n}" for n in range(tool.MOST_EXCEPTIONS + 1)]
        self.write_corpus({name: f"fn {name}()" for name in names})
        self.write_exceptions([self.exception(name) for name in names[1:]])
        self.assertEqual(self.run_tool("list")[0], 0)
        self.write_exceptions([self.exception(name) for name in names])
        self.assert_fails(self.run_tool("list"), "21 exceptions, and 20 is the limit", "When The Port Stops")

    def test_an_exception_needs_a_reason_and_an_issue(self) -> None:
        for value, message in (
            (self.exception(reason=" "), "has no reason"),
            (self.exception(issue=0), "needs the number of an issue"),
            (self.exception(issue="662"), "needs the number of an issue"),
            ({"command": CHECK, "entry": "two"}, "'reason'"),
            (self.exception("gone"), "the corpus has no such entry"),
            (self.exception("*"), "the corpus has no such entry"),
            (self.exception(command="fmt"), "does not know this command"),
        ):
            with self.subTest(value=value):
                self.write_exceptions([value])
                self.assert_fails(self.run_tool("list"), message)
        self.write_exceptions([self.exception(), self.exception()])
        self.assert_fails(self.run_tool("list"), "is there two times")


class Ratchet(Case):
    """A pair that leaves the list makes the check fail."""

    def setUp(self) -> None:
        super().setUp()
        self.write_list({"one": [CHECK, AST], "two": [CHECK]})
        self.commit("Add three pairs")
        self.assertEqual(self.run_tool("list")[0], 0)

    def test_a_pair_needs_a_reason_to_leave(self) -> None:
        self.write_list({"one": [CHECK], "two": [CHECK]})
        texts = ["takes 1 pair out of the ratchet list", "`ast --json` for one", "Ratchet-Removed: "]
        self.assert_fails(self.run_tool("list"), "the change that is not committed", *texts)
        self.commit("Take a pair away\n\nRatchet-Removed:\n")
        self.assert_fails(self.run_tool("list"), "equal.json: commit ", *texts)
        # A later commit does not hide it.
        self.commit("Another change")
        self.assert_fails(self.run_tool("list"), *texts)
        self.git("reset", "-q", "--soft", "HEAD~2")
        self.commit("Take a pair away\n\nRatchet-Removed: `ast` has a new form.\n")
        self.assertEqual(self.run_tool("list")[0], 0)

    def test_the_line_for_every_entry_replaces_the_others(self) -> None:
        self.write_list({"one": [AST], "*": [CHECK]})
        self.commit("All pairs of `check` are equal")
        self.assertEqual(self.run_tool("list")[0], 0)
        self.write_list({"one": [AST, CHECK], "two": [CHECK]})
        self.assert_fails(self.run_tool("list"), "`check --json` for *")

    def test_a_merge_keeps_the_pairs_of_both_sides(self) -> None:
        self.git("checkout", "-q", "-b", "side")
        self.write_list({"one": [CHECK, AST], "two": [CHECK, AST]})
        self.commit("Add a pair")
        self.git("checkout", "-q", "-")
        self.write_list({"one": [CHECK, AST], "three": [CHECK]})
        self.commit("Another list\n\nRatchet-Removed: `check` for two is wrong.")
        self.git("merge", "-q", "--no-commit", "--strategy=ours", "side")
        self.commit("Merge, and lose a pair")
        result = self.run_tool("list")
        self.assert_fails(result, "takes 1 pair out", "`ast --json` for two")
        self.write_list({"one": [CHECK, AST], "two": [AST], "three": [CHECK]})
        self.git("add", ".")
        self.git("commit", "-q", "--amend", "--no-edit", "--no-verify")
        self.assertEqual(self.run_tool("list")[0], 0)

    def test_a_part_of_the_history_is_not_enough(self) -> None:
        clone = self.root.parent / "clone"
        source = f"file://{self.root}"
        subprocess.run(["git", "clone", "-q", "--depth=1", source, str(clone)], check=True)
        self.root = clone
        self.assert_fails(self.run_tool("list"), "git fetch --unshallow")

    def test_make_ci_runs_the_check(self) -> None:
        listed = subprocess.run(
            ["make", "-n", "-C", str(corpora.ROOT), "port-equal"],
            check=True, capture_output=True, text=True,
        )
        self.assertIn("scripts/port/equal.py list ", listed.stdout)
        makefile = (corpora.ROOT / "Makefile").read_text()
        [targets] = [it for it in makefile.splitlines() if it.startswith("check: ")]
        self.assertIn("port-equal", targets.split())


class Inputs(unittest.TestCase):
    def test_each_kind_of_entry_has_its_inputs(self) -> None:
        manifest, library = b'[package]\nname = "a"\n', b'[package]\nmain = "src/lib.liy"\n'
        # `main` names a file that has another ending now, so the package has no program.
        old = b'[package]\nmain = "src/lib.aic"\n'
        for files, expected in (
            ({"main.liy": b""}, ["main.liy"]),
            ({"main.liy": b"", "items.liy": b""}, ["main.liy"]),
            ({"src/main.liy": b"", "src/a/b.liy": b""}, ["src/main.liy"]),
            ({"left.liy": b"", "right.liy": b""}, ["left.liy", "right.liy"]),
            ({"main.liy": b"", "items.aic": b""}, ["main.liy"]),
            ({"left.liy": b"", "right.aic": b""}, ["left.liy", "right.aic"]),
            ({"aic.toml": manifest, "src/main.liy": b"", "src/a.liy": b""}, ["."]),
            ({"aic.toml": old, "src/lib.liy": b""}, [".", "src/lib.liy"]),
            ({"liyana.toml": old, "src/lib.liy": b""}, [".", "src/lib.liy"]),
            ({"liyana.toml": manifest, "src/main.liy": b"", "src/a.liy": b""}, ["."]),
            ({"liyana.toml": library, "src/lib.liy": b""}, ["."]),
            ({"liyana.toml": manifest, "src/a.liy": b""}, [".", "src/a.liy"]),
            ({"liyana.toml": b"[package", "src/a.liy": b""}, [".", "src/a.liy"]),
            (
                {"app/liyana.toml": manifest, "app/src/main.liy": b"", "util/liyana.toml": manifest,
                 "util/src/half.liy": b""},
                ["app", "util", "util/src/half.liy"],
            ),
            (
                {"liyana.workspace.toml": b"", "app/liyana.toml": manifest, "app/src/main.liy": b""},
                [".", "app"],
            ),
        ):
            with self.subTest(files=sorted(files)):
                self.assertEqual(tool.inputs_of(files, files.__getitem__), expected)


if __name__ == "__main__":
    unittest.main()
