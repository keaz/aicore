#!/usr/bin/env python3
"""Tests of `tables.py` with the compiler in `LIYANA`. `make port-tables-check` runs them first."""

import contextlib
import io
import json
import os
import stat
import subprocess
import tempfile
import unittest
from pathlib import Path

import nodes
import tables as tool
from corpus import Unusable

LIYANA = os.environ["LIYANA"]

# Prints a line of JSON for each row, and an empty line after each table.
PROGRAM = """module app.main;

import std.io;
import std.json;
import std.string;
import std.vec;
import tables.diagnostic_codes;
import tables.foreign_names;
import tables.intrinsics;
import tables.keywords;
import tables.runtime_declarations;
import tables.std_policy;
import tables.version;
import tables.words;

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
    "std_constructors",
    "foreign_types",
    "core_traits",
    "promises",
    "panic_kinds",
    "known_effects",
]


class Tables(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.tables = json.loads(tool.run(LIYANA, "port-tables"))

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(os.path.realpath(folder.name))
        self.root = self.folder / "repository"
        self.package = self.root / tool.PACKAGE
        self.source = self.root / nodes.SOURCE
        self.source.parent.mkdir(parents=True)
        self.source.write_text((tool.ROOT / nodes.SOURCE).read_text())

    def compiler_with(self, tables: dict) -> str:
        """The compiler of a repository in which somebody changed a table."""
        (self.folder / "tables.json").write_text(json.dumps(tables))
        program = self.folder / "aic"
        program.write_text(
            f'#!/bin/sh\nif [ "$1" = port-tables ]; then exec cat "{self.folder}/tables.json"; fi\n'
            f'exec "{LIYANA}" "$@"\n'
        )
        program.chmod(program.stat().st_mode | stat.S_IXUSR)
        return str(program)

    def run_tool(self, command: str, aic: str = LIYANA) -> tuple[int, str]:
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = tool.main([command, "--liyana", aic], self.root)
        return code, out.getvalue()

    def assert_old(self, aic: str, *names: str) -> None:
        code, out = self.run_tool("check", aic)
        self.assertEqual(code, 1, out)
        named = [line.strip() for line in out.splitlines() if line.startswith("    compiler/")]
        paths = [Path(name) if name.startswith("compiler/") else tool.PACKAGE / name for name in names]
        self.assertEqual(named, [str(path) for path in paths])
        self.assertIn("make port-tables\n", out)

    def test_new_files_pass_the_check(self) -> None:
        self.assertEqual(self.run_tool("write")[0], 0)
        self.assertEqual(self.run_tool("check"), (0, "port-tables: ok (11 files)\n"))

    def test_a_new_diagnostic_code_makes_the_files_old(self) -> None:
        self.run_tool("write")
        new = {**self.tables["diagnostic_codes"][-1], "code": "E9998"}
        codes = [*self.tables["diagnostic_codes"], new]
        aic = self.compiler_with({**self.tables, "diagnostic_codes": codes})
        self.assert_old(aic, "src/diagnostic_codes.liy")
        self.assertEqual(self.run_tool("write", aic)[0], 0)
        self.assertEqual(self.run_tool("check", aic)[0], 0)
        # The files are too new for the compiler without the code.
        self.assert_old(LIYANA, "src/diagnostic_codes.liy")

    def test_a_file_that_somebody_edits_adds_or_removes_is_wrong(self) -> None:
        self.run_tool("write")
        with open(self.package / "src/keywords.liy", "a") as file:
            file.write("// more\n")
        (self.package / "src/more.liy").write_text("module tables.more;\n")
        (self.package / "liyana.toml").unlink()
        self.assert_old(LIYANA, "liyana.toml", "src/keywords.liy", "src/more.liy")
        self.run_tool("write")
        self.assertEqual(self.run_tool("check")[0], 0)

    def test_a_new_field_of_a_node_makes_the_files_old(self) -> None:
        self.run_tool("write")
        by_hand = self.root / nodes.PACKAGE / "src/values.liy"
        by_hand.write_text("module ast.values;\n")
        self.assertEqual(self.run_tool("check")[0], 0)
        source = self.source.read_text()
        self.assertEqual(source.count("    pub tail: Option<Box<Expr>>,\n"), 1)
        field = "    pub tail: Option<Box<Expr>>,\n    pub is_new: bool,\n"
        self.source.write_text(source.replace("    pub tail: Option<Box<Expr>>,\n", field))
        files = [str(nodes.PACKAGE / f"src/{name}.liy") for name in ("nodes", "written")]
        self.assert_old(LIYANA, *files)
        self.assertEqual(self.run_tool("write")[0], 0)
        for file in files:
            self.assertIn("is_new", (self.root / file).read_text())
        self.assertTrue(by_hand.exists())

    def test_a_table_of_another_form_is_refused(self) -> None:
        row = {**self.tables["keywords"][0], "group": "items"}
        code, out = self.run_tool("write", self.compiler_with({**self.tables, "keywords": [row]}))
        self.assertEqual(code, 1)
        self.assertIn("`Keyword` has the fields ['token', 'word'], and not", out)
        code, out = self.run_tool("write", self.compiler_with({**self.tables, "version": 2}))
        self.assertEqual(code, 1)
        self.assertIn("reads version 1 of the tables, not 2", out)
        code, out = self.run_tool("check", "/usr/bin/false")
        self.assertEqual((code, out), (1, "port-tables: `liyana port-tables`:\n"))

    def test_a_program_reads_the_values_of_the_rust_compiler(self) -> None:
        # Texts with each escape, and one that looks like a part of an f-string.
        word = {"word": '"\\ {x} \n\t\r é `', "token": "\\n"}
        tables = {**self.tables, "keywords": [*self.tables["keywords"], word]}
        self.assertEqual(self.run_tool("write", self.compiler_with(tables))[0], 0)
        for file in self.package.glob("src/*.liy"):
            text = file.read_text().replace("\npub struct", "\n#[derive(Serialize)]\npub struct")
            text = text.replace("\npub enum", "\n#[derive(Serialize)]\npub enum")
            file.write_text(text.replace("\nimport ", "\nimport std.json;\nimport ", 1))
        app = self.folder / "app"
        (app / "src").mkdir(parents=True)
        (app / "liyana.toml").write_text(
            '[package]\nname = "app"\nmain = "src/main.liy"\n\n'
            f'[dependencies]\ntables = {{ path = "{self.package}" }}\n'
        )
        shown = "".join(f"    show({name}())?;\n" for name in NAMES)
        (app / "src/main.liy").write_text(PROGRAM.replace("SHOWN", shown + "    Ok(0)"))
        done = subprocess.run([LIYANA, "run", str(app)], capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stdout[-500:] + done.stderr)
        version, _, lists = done.stdout.partition("\n")
        self.assertEqual(version, tables["compiler_version"])
        printed = [table.splitlines() for table in lists.removesuffix("\n\n").split("\n\n")]
        self.assertEqual({"version", "compiler_version", *NAMES}, tables.keys())
        for name, lines in zip(NAMES, printed, strict=True):
            rows = [json.loads(line) for line in lines]
            self.assertEqual(rows, [as_in_aicore(row) for row in tables[name]], name)


def as_in_aicore(row: object) -> object:
    """A row with the names of the fields in Liyana, and the enum as `std.json` writes it."""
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


class Nodes(unittest.TestCase):
    """What `nodes.py` reads of a declaration, and what it refuses."""

    HEAD = "#[derive(Debug, Serialize, Deserialize)]\n"

    def sources(self, declaration: str) -> dict[str, str]:
        return nodes.sources(self.HEAD + declaration, {"module", "requires", "type"})

    def assert_refused(self, declaration: str, problem: str) -> None:
        with self.assertRaises(Unusable) as error:
            self.sources(declaration)
        self.assertIn(problem, str(error.exception))

    def test_the_attributes_say_what_is_in_the_json(self) -> None:
        made = self.sources(
            "pub struct A {\n    /// See [`B`].\n    #[serde(default)]\n    pub module: Vec<String>,\n"
            '    #[serde(default, skip_serializing_if = "Option::is_none")]\n    pub b: Option<A>,\n'
            "    #[serde(skip)]\n    pub c: bool, // no doc\n}\n"
        )
        self.assertIn(
            'pub struct A {\n/// See `B`.\n#[name("module")]\npub module_decl: Vec[String],\n'
            "pub b: Option[A],\npub c: Bool,\n}\n",
            made["nodes"],
        )
        self.assertIn('json.write_key("module");\njson.begin_array();\n', made["written"])
        self.assertIn('if node.b.is_some() {\njson.write_key("b");\n', made["written"])
        self.assertNotIn("node.c", made["written"])

    def test_what_it_does_not_know_is_an_error(self) -> None:
        self.assert_refused("pub struct A {\n    pub a: HashMap<String, A>,\n}\n", "`HashMap`")
        self.assert_refused("pub struct A {\n    pub a: u128,\n}\n", "a `u128`")
        self.assert_refused("pub struct A {\n    pub type: bool,\n}\n", "the name of a keyword")
        for attribute in ('rename = "b"', "flatten", 'skip_serializing_if = "is_small"'):
            declaration = f"pub struct A {{\n    #[serde({attribute})]\n    pub a: bool,\n}}\n"
            self.assert_refused(declaration, attribute.split()[0])
        self.assert_refused("#[serde(untagged)]\npub enum A {\n    B,\n}\n", "1 nodes")
        self.assert_refused("pub struct A(bool);\n", "1 nodes")
        self.assert_refused("pub struct A {\n    pub a: &'static str,\n}\n", "is no name")
        other = "pub struct A {\n    pub a: bool,\n}\n\nimpl Serialize for B {}\n"
        self.assert_refused(other, "['B']")


class Texts(unittest.TestCase):
    def test_a_control_character_has_no_literal(self) -> None:
        with self.assertRaises(Unusable):
            tool.text("\x07")


if __name__ == "__main__":
    unittest.main()
