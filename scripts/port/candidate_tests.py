#!/usr/bin/env python3
"""Tests of `candidate.py` with a small repository and the compiler in `LIYANA`.
`make port-rules-check` runs them first."""

import contextlib
import io
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

import candidate as tool

LIYANA = os.environ["LIYANA"]
MAIN = "compiler/liyanac/tools/liyanac/src/main.liy"
SOURCE = """module liyanac.main;

import std.io;

fn main() -> Int effects { io } capabilities { io } {
    println_str("liyanac: no such command");
    0
}
"""
SAID = "liyanac: no such command"


def with_function(lines: int) -> str:
    """The source with one more function that has so many lines."""
    body = "    number += 1;\n" * (lines - 4)
    called = SOURCE.replace("    0\n", "    long(1)\n")
    function = f"fn long(start: Int) -> Int {{\n    let mut number = start;\n{body}    number\n}}\n"
    return f"{called}\n{function}"


class Rules(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(os.path.realpath(folder.name))
        subprocess.run(["git", "init", "-q", str(self.root)], check=True)
        self.put("compiler/liyanac/liyana.workspace.toml", '[workspace]\nmembers = ["tools/liyanac"]\n')
        manifest = '[package]\nname = "liyanac"\nversion = "0.1.0"\nmain = "src/main.liy"\n'
        self.put("compiler/liyanac/tools/liyanac/liyana.toml", manifest)
        self.put(MAIN, SOURCE)
        self.put("src/driver.rs", 'fn main() {\n    println!("the main entry {tea_house}");\n}\n')
        self.put("examples/shop/liyana.toml", '[package]\nname = "coffee_shop"\n')
        self.put("examples/shop/src/main.liy", "module shop.counter;\n\nfn pour_tea() -> Int { 1 }\n")
        self.put("tests/entry.liy", "fn entry() -> Int { 1 }\nfn tea_house() -> Int { 1 }\n")

    def put(self, name: str, text: str) -> None:
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def run_tool(self, *arguments: str) -> tuple[int, str]:
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = tool.main([*arguments], self.root)
        return code, out.getvalue()

    def assert_rules(self, source: str, *problems: str) -> None:
        self.put(MAIN, source)
        code, out = self.run_tool("rules", "--liyana", LIYANA)
        self.assertEqual(code, 1 if problems else 0, out)
        for problem in problems:
            self.assertIn(problem, out)

    def assert_names(self, text: str, *problems: str) -> None:
        """`text` is a literal of the source."""
        self.put(MAIN, SOURCE.replace(f'"{SAID}"', text))
        code, out = self.run_tool("names")
        self.assertEqual(code, 1 if problems else 0, out)
        self.assertEqual(out.count(f"{MAIN}:6: "), len(problems), out)
        for problem in problems:
            self.assertIn(problem, out)

    def test_a_good_source(self) -> None:
        self.assert_rules(SOURCE)
        self.assertEqual(self.run_tool("names"), (0, "port-names-check: ok\n"))

    def test_a_source_is_formatted(self) -> None:
        self.assert_rules(SOURCE.replace("    0\n", "  0\n"), f"{MAIN}: not formatted")

    def test_a_source_has_no_error_and_nothing_unused(self) -> None:
        self.assert_rules(SOURCE.replace("import std.io;", "import std.io;\nimport std.vec;"), "E6004")
        self.assert_rules(SOURCE.replace("    0\n", '    "no number"\n'), "has findings")

    def test_a_function_is_not_too_long(self) -> None:
        self.assert_rules(with_function(tool.MOST_LINES))
        lines = tool.MOST_LINES + 1
        self.assert_rules(with_function(lines), f"{MAIN}: `long` has {lines} lines")

    def test_a_text_names_nothing_of_the_repository(self) -> None:
        self.assert_names('"see examples/shop/src/main.liy"', "`examples/shop/src/main.liy`")
        self.assert_names('"see ./tests/entry.liy."', "`tests/entry.liy`")
        self.assert_names('"see entry.liy"', "`entry.liy`, the name of a file")
        # This file is not there, but it shows that the compiler knows a folder.
        self.assert_names('"tests/other"', "`tests/other`, the name of a path")
        self.assert_names('"pour_tea"', "`pour_tea`, the name of a function")
        self.assert_names('"shop.counter"', "`shop.counter`, the name of a module")
        self.assert_names('r#"the "coffee_shop""#', "`coffee_shop`, the name of a package")

    def test_the_texts_in_an_f_string_count_and_its_code_does_not(self) -> None:
        self.assert_names('f"{pour_tea()} and {{x}}"')
        self.assert_names('f"{{pour_tea}} {1}"', "`pour_tea`")
        self.assert_names('f"{1} pour_tea"', "`pour_tea`")
        self.assert_names('f"{match x { 1 => f"{1} pour_tea", _ => "" }} is"', "`pour_tea`")

    def test_a_comment_is_no_text(self) -> None:
        self.assert_names('"tea" // "pour_tea"')
        self.assert_names("'\"' + pour_tea + '\"'")

    def test_the_texts_of_the_reference_may_be_there(self) -> None:
        # The reference has `entry` in a text, and `tea_house` only as the name of a value.
        self.assert_names('"entry"')
        self.assert_names('"tea_house"', "`tea_house`")

    def test_a_candidate_without_a_source_is_an_error(self) -> None:
        (self.root / MAIN).unlink()
        for command in (["names"], ["rules", "--liyana", LIYANA]):
            code, out = self.run_tool(*command)
            self.assertEqual(code, 1)
            self.assertIn("there is no source", out)


if __name__ == "__main__":
    unittest.main()
