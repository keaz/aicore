#!/usr/bin/env python3
"""Tests of `ledger.py` with a small repository. `make port-ledger-check` runs them first."""

import contextlib
import io
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

import corpus as corpora
import ledger as tool

LEXER = {"state": "not-started", "package": "libs/lexer", "issue": 668}
RUNTIME = {"state": "stays-in-rust", "package": None, "issue": 563}


class Ledger(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(os.path.realpath(folder.name))
        subprocess.run(["git", "init", "-q", str(self.root)], check=True)
        self.put("src/lexer.rs", "a\nb\nc\n")
        self.put("src/runtime/part01.c", "d\n")
        self.write({"src/lexer.rs": LEXER, "src/runtime/part01.c": RUNTIME})

    def put(self, name: str, text: str) -> None:
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def write(self, rows: dict) -> None:
        self.put(str(tool.LEDGER), json.dumps({**rows, "version": 1}))

    def rows(self) -> dict:
        rows = json.loads((self.root / tool.LEDGER).read_text())
        self.assertEqual(rows.pop("version"), 1)
        return rows

    def run_tool(self, *arguments: str) -> tuple[int, str]:
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = tool.main([*arguments], self.root)
        return code, out.getvalue()

    def assert_wrong(self, *texts: str) -> None:
        code, out = self.run_tool("check")
        self.assertEqual(code, 1, out)
        for text in texts:
            self.assertIn(text, out)

    def test_each_file_has_an_entry(self) -> None:
        self.assertEqual(self.run_tool("check"), (0, "port-ledger-check: ok (2 files)\n"))
        # A new file counts before git tracks it, and an ignored one never does.
        self.put(".gitignore", "*.log\n")
        self.put("src/new.log", "")
        self.assertEqual(self.run_tool("check")[0], 0)
        self.put("src/new.rs", "")
        self.assert_wrong("these files have no entry:\n    src/new.rs\n")
        self.assert_wrong("ledger.py set src/new.rs --package")
        code, out = self.run_tool("set", "src/new.rs", "--package", "libs/lexer")
        self.assertEqual((code, out), (1, "port-ledger: src/new.rs: a new entry needs `--issue`\n"))
        self.run_tool("set", "src/new.rs", "--package", "libs/lexer", "--issue", "668")
        self.assertEqual(self.rows()["src/new.rs"], LEXER)
        self.assertEqual(self.run_tool("check")[0], 0)

    def test_an_entry_leaves_with_its_file(self) -> None:
        (self.root / "src/lexer.rs").unlink()
        self.assert_wrong("src/lexer.rs: there is no such file", "ledger.py prune")
        self.assertIn("src/lexer.rs", self.run_tool("prune")[1])
        self.assertEqual(self.rows(), {"src/runtime/part01.c": RUNTIME})
        self.assertEqual(self.run_tool("check")[0], 0)

    def test_a_file_with_a_partner_keeps_its_entry(self) -> None:
        self.run_tool("set", "src/lexer.rs", "--state", "equal")
        self.assertEqual(self.rows()["src/lexer.rs"], {**LEXER, "state": "equal"})
        self.assert_wrong("src/lexer.rs: `equal`, but compiler/liyanac/libs/lexer is no package")
        self.put("compiler/liyanac/libs/lexer/liyana.toml", "")
        self.assertEqual(self.run_tool("check")[0], 0)
        self.run_tool("set", "src/lexer.rs", "--state", "removed")
        self.assert_wrong("says `removed`, but the file is there")
        self.run_tool("set", "src/lexer.rs", "--state", "equal")
        (self.root / "src/lexer.rs").unlink()
        self.run_tool("prune")
        self.assert_wrong("set src/lexer.rs --state removed")
        self.run_tool("set", "src/lexer.rs", "--state", "removed")
        self.assertEqual(self.run_tool("check")[0], 0)

    def test_an_entry_of_another_form_is_refused(self) -> None:
        for change, text in (
            ({"state": "done"}, "`done` is no state"),
            ({"package": None}, "needs its package"),
            ({"package": "src/lexer"}, "'src/lexer' is no package"),
            ({"issue": "668"}, "`issue` is the number of an issue"),
            ({"issue": True}, "`issue` is the number of an issue"),
            ({"note": ""}, "and nothing else"),
            ({"state": "stays-in-rust"}, "has no package"),
        ):
            with self.subTest(change=change):
                self.write({"src/lexer.rs": {**LEXER, **change}, "src/runtime/part01.c": RUNTIME})
                self.assert_wrong("port-ledger.json: src/lexer.rs: ", text)
        for text in ("[]", "{", '{"version": 2}', "{}"):
            with self.subTest(text=text):
                self.put(str(tool.LEDGER), text)
                self.assertEqual(self.run_tool("check")[0], 1)

    def test_two_branches_that_change_one_file(self) -> None:
        line, other = json.dumps(LEXER), json.dumps({**LEXER, "state": "in-work"})
        runtime = f'"src/runtime/part01.c": {json.dumps(RUNTIME)}'
        text = '{{"src/lexer.rs": {}, "src/lexer.rs": {}, {}, "version": 1}}'
        self.put(str(tool.LEDGER), text.format(line, line, runtime))
        self.assertEqual(self.run_tool("check")[0], 0)
        self.put(str(tool.LEDGER), text.format(line, other, runtime))
        self.assert_wrong("src/lexer.rs: two lines, `not-started` and `in-work`")

    def test_the_report(self) -> None:
        port = corpora.CORPUS
        entries = {"a.liy": {"kind": "file"}, "b.liy": {"kind": "file"}}
        self.put(f"{port}/corpus.json", json.dumps({**entries, "version": 1}))
        self.put(f"{port}/equal.json", json.dumps({"a.liy": ["ast --json"], "version": 1}))
        code, out = self.run_tool("status")
        self.assertEqual(code, 0)
        rows = [line.split() for line in out.splitlines()]
        self.assertIn(["not-started", "1", "3", "75.00", "%"], rows)
        self.assertIn(["stays-in-rust", "1", "1", "25.00", "%"], rows)
        self.assertIn(["all", "2", "4", "100.00", "%"], rows)
        self.assertIn(["#668", "1", "3"], rows)
        self.assertIn(["`ast", "--json`", "1", "2", "50.00", "%"], rows)
        self.assertIn(["`check", "--json`", "0", "2", "0.00", "%"], rows)


if __name__ == "__main__":
    unittest.main()
