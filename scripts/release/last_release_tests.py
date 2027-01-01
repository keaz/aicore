#!/usr/bin/env python3
"""Tests of `last_release.py` with a small repository. `make docs-check` runs them."""

from __future__ import annotations

import contextlib
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import last_release  # noqa: E402

POLICY = """
pub static DEPRECATED_APIS: &[DeprecatedApi] = &[
{deprecated}];

pub static REMOVED_MODULES: &[(&str, Successor)] = &[
{modules}];

pub static REMOVED_ITEMS: &[(&str, &[&str], &str)] = &[
{items}];
"""
PROGRAMS = """
MAIN = 1
NOT_FINISHING = {
    "examples/needs_library.aic": "needs a library",
}
"""
# `liyana check FILE` and `liyana build FILE -o OUTPUT`: a comment in the file says what fails.
COMPILER = """#!/bin/sh
grep -q "$1 fails" "$2" || exit 0
echo "error[E1234]: broken"
exit 1
"""


def symbol(kind: str, signature: str, **more: object) -> dict[str, object]:
    return {"module": "std.time", "kind": kind, "signature": signature, **more}


NOW = symbol("fn", "now() -> Int effects { time }")
NOW_MS = symbol("fn", "now_ms() -> Int effects { time }")
CLOCK = symbol("struct", "Clock[T] { ticks: T }")
TICKS = symbol("fn", "Clock::ticks[T](self: Clock[T]) -> T")
WARNED = 'DeprecatedApi {\n    module: "std.time",\n    symbol: "now",\n},\n'
HELP = '    (\n        "std.time",\n        &["now", "Clock"],\n        "use `now_ms`",\n    ),\n'


class LastRelease(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory(prefix="liyana-last-release-tests.")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.git("init", "--quiet")

    def git(self, *arguments: str) -> None:
        names = ["-c", "user.name=test", "-c", "user.email=test@example.com",
                 "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"]
        subprocess.run(["git", "-C", str(self.root), *names, *arguments], check=True)

    def write(self, name: str, text: str) -> None:
        file = self.root / name
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text, encoding="utf-8")

    def version(self, version: str, symbols: list[dict[str, object]], tag: bool = False,
                deprecated: str = "", modules: str = "", items: str = "", changes: str = "",
                ) -> None:
        self.write("Cargo.toml", f'[package]\nname = "liyana"\nversion = "{version}"\n')
        self.write(last_release.BASELINE, json.dumps({"symbols": symbols}))
        policy = POLICY.format(deprecated=deprecated, modules=modules, items=items)
        self.write(last_release.POLICY, policy)
        self.write(last_release.CHANGES, f"# Change Log\n\n{changes}\n## 0.1.0 (2027-01-02)\n\n"
                                         "`now` and `Clock` are new\n")
        self.git("add", "-A")
        self.git("commit", "--quiet", "-m", version)
        if tag:
            self.git("tag", f"v{version}")

    def removals(self) -> tuple[int, str]:
        text = io.StringIO()
        with contextlib.redirect_stdout(text), contextlib.redirect_stderr(text):
            code = last_release.check_removals(self.root)
        return code, text.getvalue()

    def test_the_last_release_is_older_than_this_commit(self) -> None:
        self.version("0.1.0", [NOW])
        self.assertIsNone(last_release.last_release(self.root))
        self.assertEqual(self.removals()[0], 0)
        self.git("tag", "v0.1.0")
        # The release itself has nothing to compare with.
        self.assertIsNone(last_release.last_release(self.root))
        self.version("0.2.0", [NOW], tag=True)
        self.version("0.10.0", [NOW], tag=True)
        self.git("tag", "vtest-3")
        self.assertEqual(last_release.last_release(self.root).tag, "v0.2.0")
        # A correction of an old version, although a newer one is there.
        self.version("0.2.1", [NOW])
        self.assertEqual(last_release.last_release(self.root).tag, "v0.2.0")
        self.version("0.10.0", [NOW, NOW_MS])
        self.assertEqual(last_release.last_release(self.root).tag, "v0.10.0")

    def test_a_function_goes_away_after_a_warning(self) -> None:
        self.version("0.1.0", [NOW, NOW_MS], tag=True, deprecated=WARNED)
        self.version("0.2.0", [NOW_MS], items=HELP, changes="## 0.2.0\n\n`now` is gone\n")
        self.assertEqual(self.removals(), (0, "last_release.py removals: ok, compared with v0.1.0\n"))

    def test_a_change_that_is_in_no_release_yet_has_a_file(self) -> None:
        self.version("0.1.0", [NOW, NOW_MS], tag=True, deprecated=WARNED)
        self.write("changes/README.md", "`now`\n")
        self.version("0.2.0", [NOW_MS], items=HELP)
        self.assertIn("a file in changes/ needs a line", self.removals()[1])
        self.write("changes/std-time-now.md", "| `now` is gone. | Use `now_ms`. |\n")
        self.assertEqual(self.removals()[0], 0)

    def test_a_function_without_a_warning_stays(self) -> None:
        self.version("0.1.0", [NOW, NOW_MS], tag=True)
        self.version("0.2.0", [NOW_MS], items=HELP, changes="## 0.2.0\n\n`now` is gone\n")
        code, text = self.removals()
        self.assertEqual(code, 1)
        self.assertEqual(text.splitlines(), [
            "last_release.py removals: the function `std.time.now` is gone, and v0.1.0 gave no "
            "warning: keep it for one more version, in `DEPRECATED_APIS`"])

    def test_what_is_gone_has_a_help_and_a_line_for_users(self) -> None:
        self.version("0.1.0", [NOW, CLOCK, TICKS], tag=True, deprecated=WARNED)
        self.version("0.2.0", [])
        text = self.removals()[1]
        for name in ("function `std.time.now`", "struct `std.time.Clock`"):
            self.assertIn(f"the {name} is gone: say in `REMOVED_ITEMS`", text)
            self.assertIn(f"the {name} is gone: a file in changes/ needs a line", text)
        self.assertNotIn("the method `std.time.Clock::ticks` is gone: say", text)
        # A type needs no warning before 1.0, and a whole module has a table of its own.
        self.version("0.2.0", [], modules='    (\n        "std.time",\n        Advice("x"),\n    ),\n',
                     changes="## 0.2.0\n\nThe module `std.time` is gone\n")
        self.assertEqual(self.removals()[0], 0)

    def test_a_patch_version_and_a_version_after_1_0_take_nothing_away(self) -> None:
        changes = "## next\n\n`now` is gone\n"
        self.version("0.1.0", [NOW], tag=True, deprecated=WARNED)
        self.version("0.1.1", [], items=HELP, changes=changes)
        self.assertIn("A patch version takes nothing away", self.removals()[1])
        self.version("1.0.0", [NOW], tag=True, deprecated=WARNED)
        self.version("1.1.0", [], items=HELP, changes=changes)
        self.assertIn("Since 1.0 a function stays in `std`", self.removals()[1])

    def test_nothing_is_promised_for_an_unstable_or_a_hidden_part(self) -> None:
        parts = [{**NOW, "unstable": True}, {**CLOCK, "visibility": "pub(crate)"},
                 symbol("impl", "Clock[Int];"), symbol("fn", "aic_now_intrinsic() -> Int")]
        self.version("0.1.0", parts, tag=True)
        self.version("0.2.0", [])
        self.assertEqual(self.removals()[0], 0)

    def examples(self, expected: str) -> tuple[int, str]:
        self.write(last_release.EXPECTED, expected)
        self.write("aic", COMPILER)
        (self.root / "aic").chmod(0o755)
        options = mock.Mock(aic=str(self.root / "aic"), jobs=2)
        text = io.StringIO()
        programs = last_release.programs
        wrapper = {"LIYANA_CLANG": "true"}
        with (
            mock.patch.object(programs, "ROOT", programs.ROOT),
            mock.patch.object(programs, "CHECK_FAILURES", programs.CHECK_FAILURES),
            mock.patch.dict(os.environ, wrapper),
            contextlib.redirect_stdout(text),
            contextlib.redirect_stderr(text),
        ):
            code = last_release.check_examples(self.root, options)
        return code, text.getvalue()

    def test_the_examples_of_the_last_release_work(self) -> None:
        main = "fn main() -> Int { 0 }\n"
        self.write("scripts/ci/example_programs.py", PROGRAMS)
        self.write("scripts/ci/example-check-failures.txt", "examples/wrong.aic E1000 # an error\n")
        self.write("examples/good.aic", main)
        self.write("examples/wrong.aic", main + "// check fails\n")
        self.write("examples/library.aic", "// build fails\n")
        self.write("examples/needs_library.aic", main + "// build fails\n")
        self.write("examples/old.aic", main + "// check fails\n")
        self.write("examples/deep/old_code.aic", main + "// build fails\n")
        self.version("0.1.0", [NOW], tag=True)
        # What is in the folder now does not count.
        self.write("examples/new.aic", main + "// check fails\n")
        self.version("0.2.0", [NOW])

        entries = ("examples/old.aic E1234 # `old` is gone\n"
                   "examples/deep/old_code.aic E1234 # another code\n")
        code, text = self.examples("# a comment\n" + entries)
        self.assertEqual(code, 0, text)
        self.assertIn("5 programs", text)
        self.assertIn("1 build failed, 1 build ok, 1 check failed, 2 check ok", text)

        code, text = self.examples("")
        self.assertEqual(code, 1)
        self.assertIn("examples/old.aic: it worked in v0.1.0, and `liyana check` fails now", text)
        self.assertIn("examples/deep/old_code.aic: it worked in v0.1.0, and `liyana build` fails", text)
        self.assertIn("error[E1234]: broken", text)

        wrong = entries.replace("E1234", "E1111") + "examples/good.aic E1234 # x\n" \
            "examples/wrong.aic E1000 # x\n"
        code, text = self.examples(wrong)
        self.assertIn("expects E1111, and `liyana check` reports E1234", text)
        self.assertIn("examples/good.aic: it works; remove it", text)
        self.assertIn("examples/wrong.aic: v0.1.0 has nothing with this name that worked", text)

    def test_the_packages_of_the_time_of_the_release_work(self) -> None:
        package = self.root / "package"
        self.write("package/aic.toml", "[package]\n")
        self.write("package/src/main.aic", "// works\n")
        at = {"GIT_COMMITTER_DATE": "2020-01-01T00:00:00Z"}
        steps = [["init", "--quiet"], ["add", "-A"], ["commit", "--quiet", "-m", "1"],
                 ["tag", "v0.1.0"]]
        names = ["-c", "user.name=test", "-c", "user.email=test@example.com",
                 "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"]
        for step in steps:
            subprocess.run(["git", "-C", str(package), *names, *step], check=True,
                           env=dict(os.environ, **at))
        self.write(".gitignore", "/package/\n/aic\n")
        self.write(last_release.PACKAGES, f"tools file://{package}\n")
        self.version("0.1.0", [NOW], tag=True)
        # A version after the release, which the compiler refuses.
        self.write("package/src/main.aic", "// fails\n")
        later = {"GIT_COMMITTER_DATE": "2037-01-01T00:00:00Z"}
        for step in [["commit", "--quiet", "-a", "-m", "2"], ["tag", "v0.2.0"]]:
            subprocess.run(["git", "-C", str(package), *names, *step], check=True,
                           env=dict(os.environ, **later))
        self.write(last_release.EXPECTED, "examples/a.aic E1234 # not a package\n")
        self.version("0.2.0", [NOW])

        def packages(compiler: str) -> tuple[int, str]:
            self.write("aic", compiler)
            (self.root / "aic").chmod(0o755)
            text = io.StringIO()
            with contextlib.redirect_stdout(text), contextlib.redirect_stderr(text):
                options = mock.Mock(aic=str(self.root / "aic"))
                code = last_release.check_packages(self.root, options)
            return code, text.getvalue()

        refuses_new = """#!/bin/sh
[ "$1" = lock ] && exit 0
grep -q fails "$2/src/main.aic" || exit 0
echo "error[E1234]: broken"
exit 1
"""
        code, text = packages(refuses_new)
        self.assertEqual(code, 0, text)
        self.assertIn("packages of v0.1.0: 1 programs", text)
        code, text = packages("#!/bin/sh\necho 'error[E1234]: broken'\nexit 1\n")
        self.assertEqual(code, 1)
        self.assertIn("package:tools: it worked in v0.1.0, and `liyana test` fails now", text)

    def test_the_list_is_empty_after_1_0(self) -> None:
        release = last_release.Release("v1.0.0", (1, 0, 0))
        outcome = last_release.Outcome("examples/a.aic", "check", frozenset({"E1234"}))
        problems = last_release.example_problems(
            [outcome], {"examples/a.aic": frozenset({"E1234"})}, release)
        self.assertEqual(len(problems), 1)
        self.assertIn("must be empty", problems[0])


if __name__ == "__main__":
    unittest.main()
