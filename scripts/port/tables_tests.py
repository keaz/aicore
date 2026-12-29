#!/usr/bin/env python3
"""Tests of `tables.py` with the compiler in `AIC`. `make port-tables-check` runs them first."""

import contextlib
import io
import json
import os
import stat
import subprocess
import tempfile
import unittest
from pathlib import Path

import tables as tool
from corpus import Unusable

AIC = os.environ["AIC"]

# Prints a line of JSON for each row, and an empty line after each table.
PROGRAM = """module app.main;

import std.io;
import std.json;
import std.string;
import std.vec;
import tables.diagnostic_codes;
import tables.intrinsics;
import tables.keywords;
import tables.runtime_declarations;
import tables.std_policy;
import tables.version;

fn show[T: Serialize](rows: Vec[T]) -> Result[Int, JsonError] effects { io } capabilities { io } {
    for row in rows {
        println_str(json.stringify(json.encode(row)?)?);
    };
    println_str("");
    Ok(0)
}

fn show_all() -> Result[Int, JsonError] effects { io } capabilities { io } {
    println_str(COMPILER_VERSION);
SHOWN
}

fn main() -> Int effects { io } capabilities { io } {
    match show_all() {
        Ok(_) => 0,
        Err(_) => 1,
    }
}
"""
NAMES = [
    "keywords",
    "diagnostic_codes",
    "runtime_intrinsics",
    "lowered_intrinsics",
    "runtime_declarations",
    "deprecated_apis",
    "removed_modules",
    "removed_items",
    "removed_fields",
]


class Tables(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.tables = json.loads(tool.run(AIC, "port-tables"))

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(os.path.realpath(folder.name))
        self.root = self.folder / "repository"
        self.package = self.root / tool.PACKAGE

    def compiler_with(self, tables: dict) -> str:
        """The compiler of a repository in which somebody changed a table."""
        (self.folder / "tables.json").write_text(json.dumps(tables))
        program = self.folder / "aic"
        program.write_text(
            f'#!/bin/sh\nif [ "$1" = port-tables ]; then exec cat "{self.folder}/tables.json"; fi\n'
            f'exec "{AIC}" "$@"\n'
        )
        program.chmod(program.stat().st_mode | stat.S_IXUSR)
        return str(program)

    def run_tool(self, command: str, aic: str = AIC) -> tuple[int, str]:
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = tool.main([command, "--aic", aic], self.root)
        return code, out.getvalue()

    def assert_old(self, aic: str, *names: str) -> None:
        code, out = self.run_tool("check", aic)
        self.assertEqual(code, 1, out)
        named = [line.strip() for line in out.splitlines() if line.startswith("    compiler/")]
        self.assertEqual(named, [str(tool.PACKAGE / name) for name in names])
        self.assertIn("make port-tables\n", out)

    def test_new_files_pass_the_check(self) -> None:
        self.assertEqual(self.run_tool("write")[0], 0)
        self.assertEqual(self.run_tool("check"), (0, "port-tables: ok (7 files)\n"))

    def test_a_new_diagnostic_code_makes_the_files_old(self) -> None:
        self.run_tool("write")
        new = {**self.tables["diagnostic_codes"][-1], "code": "E9998"}
        codes = [*self.tables["diagnostic_codes"], new]
        aic = self.compiler_with({**self.tables, "diagnostic_codes": codes})
        self.assert_old(aic, "src/diagnostic_codes.aic")
        self.assertEqual(self.run_tool("write", aic)[0], 0)
        self.assertEqual(self.run_tool("check", aic)[0], 0)
        # The files are too new for the compiler without the code.
        self.assert_old(AIC, "src/diagnostic_codes.aic")

    def test_a_file_that_somebody_edits_adds_or_removes_is_wrong(self) -> None:
        self.run_tool("write")
        with open(self.package / "src/keywords.aic", "a") as file:
            file.write("// more\n")
        (self.package / "src/more.aic").write_text("module tables.more;\n")
        (self.package / "aic.toml").unlink()
        self.assert_old(AIC, "aic.toml", "src/keywords.aic", "src/more.aic")
        self.run_tool("write")
        self.assertEqual(self.run_tool("check")[0], 0)

    def test_a_table_of_another_form_is_refused(self) -> None:
        row = {**self.tables["keywords"][0], "group": "items"}
        code, out = self.run_tool("write", self.compiler_with({**self.tables, "keywords": [row]}))
        self.assertEqual(code, 1)
        self.assertIn("`Keyword` has the fields ['token', 'word'], and not", out)
        code, out = self.run_tool("write", self.compiler_with({**self.tables, "version": 2}))
        self.assertEqual(code, 1)
        self.assertIn("reads version 1 of the tables, not 2", out)
        code, out = self.run_tool("check", "/usr/bin/false")
        self.assertEqual((code, out), (1, "port-tables: `aic port-tables`:\n"))

    def test_a_program_reads_the_values_of_the_rust_compiler(self) -> None:
        # Texts with each escape, and one that looks like a part of an f-string.
        word = {"word": '"\\ {x} \n\t\r é `', "token": "\\n"}
        tables = {**self.tables, "keywords": [*self.tables["keywords"], word]}
        self.assertEqual(self.run_tool("write", self.compiler_with(tables))[0], 0)
        for file in self.package.glob("src/*.aic"):
            text = file.read_text().replace("\npub struct", "\n#[derive(Serialize)]\npub struct")
            text = text.replace("\npub enum", "\n#[derive(Serialize)]\npub enum")
            file.write_text(text.replace("\nimport ", "\nimport std.json;\nimport ", 1))
        app = self.folder / "app"
        (app / "src").mkdir(parents=True)
        (app / "aic.toml").write_text(
            '[package]\nname = "app"\nmain = "src/main.aic"\n\n'
            f'[dependencies]\ntables = {{ path = "{self.package}" }}\n'
        )
        shown = "".join(f"    show({name}())?;\n" for name in NAMES)
        (app / "src/main.aic").write_text(PROGRAM.replace("SHOWN", shown + "    Ok(0)"))
        done = subprocess.run([AIC, "run", str(app)], capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stdout[-500:] + done.stderr)
        version, _, lists = done.stdout.partition("\n")
        self.assertEqual(version, tables["compiler_version"])
        printed = [table.splitlines() for table in lists.removesuffix("\n\n").split("\n\n")]
        self.assertEqual({"version", "compiler_version", *NAMES}, tables.keys())
        for name, lines in zip(NAMES, printed, strict=True):
            rows = [json.loads(line) for line in lines]
            self.assertEqual(rows, [as_in_aicore(row) for row in tables[name]], name)


def as_in_aicore(row: object) -> object:
    """A row with the names of the fields in AICore, and the enum as `std.json` writes it."""
    if not isinstance(row, dict):
        return row
    names = {"module": "module_name", "type": "type_name"}
    row = {names.get(name, name): value for name, value in row.items()}
    if successor := row.get("successor"):
        if "advice" in successor:
            row["successor"] = {"tag": "Advice", "value": successor["advice"]}
        else:
            value = {"0": successor["address"], "1": successor["module"]}
            row["successor"] = {"tag": "Package", "value": value}
    return row


class Texts(unittest.TestCase):
    def test_a_control_character_has_no_literal(self) -> None:
        with self.assertRaises(Unusable):
            tool.text("\x07")


if __name__ == "__main__":
    unittest.main()
