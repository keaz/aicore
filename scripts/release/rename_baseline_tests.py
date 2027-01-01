#!/usr/bin/env python3
"""Tests of `rename_baseline.py` with a small repository. `make docs-check` runs them."""

from __future__ import annotations

import contextlib
import io
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import rename_baseline  # noqa: E402

COMPILER = """#!/bin/sh
cat <<'END'
{"version": "1.0", "exit_codes": {"1": "failure", "0": "success"},
 "protocol": {"name": "p", "supported_versions": ["1.0"], "selected_version": "1.0"},
 "commands": [{"name": "check", "description": "text", "output_modes": ["json"],
               "stable_flags": ["--json"]}]}
END
"""
FILES = {
    "aic.toml": '[package]\nname = "a"\n',
    "examples/one.aic": "fn main() -> Int {\n    0\n}\n",
    "examples/library.aic": "module library;\n",
    "std/io.aic": "module std.io;\n",
    "compiler/aicc/tools/aicc/src/main.aic": "module aicc.main;\n",
    "src/lib.rs": "#[test]\nfn a() {}\n\n    #[test]\n    fn b() {}\n",
    "tests/c.rs": "#[test]\nfn c() {}\n",
}


class RenameBaseline(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory(prefix="liyana-rename-baseline-tests.")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        for name, text in FILES.items():
            file = self.root / name
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text(text, encoding="utf-8")
        self.git("init", "--quiet")
        self.git("add", ".")
        identity = ["-c", "user.name=test", "-c", "user.email=test@example.com"]
        self.git(*identity, "commit", "--quiet", "--message", "start")
        compiler = self.root / "program"
        compiler.write_text(COMPILER, encoding="utf-8")
        compiler.chmod(0o755)
        arguments = ["write", "--commit", "HEAD", "--program", str(compiler)]
        self.assertEqual(self.run_tool(*arguments)[0], 0)

    def git(self, *arguments: str) -> None:
        subprocess.run(["git", "-C", str(self.root), *arguments], check=True)

    def run_tool(self, *arguments: str) -> tuple[int, str]:
        output = io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            code = rename_baseline.main(list(arguments), self.root)
        return code, output.getvalue()

    def rename(self, name: str) -> None:
        file = self.root / name
        file.rename(file.with_suffix(".liy"))

    def test_the_baseline_has_the_counts_and_the_contract(self) -> None:
        text = (self.root / rename_baseline.BASELINE).read_text(encoding="utf-8")
        baseline = json.loads(text)
        self.assertEqual(baseline["sources"], {"compiler": 1, "examples": 2, "std": 1})
        self.assertEqual(baseline["manifests"]["aic.toml"], 1)
        self.assertEqual(baseline["manifests"]["aic.lock"], 0)
        self.assertEqual(baseline["example_programs"], 1)
        self.assertEqual(baseline["rust_tests"], {"src": 2, "tests": 1})
        contract = baseline["cli_contract"]
        self.assertEqual(contract["exit_codes"], ["0", "1"])
        check = {"output_modes": ["json"], "stable_flags": ["--json"]}
        self.assertEqual(contract["commands"], {"check": check})

    def test_a_renamed_source_counts_once(self) -> None:
        self.rename("std/io.aic")
        code, output = self.run_tool("compare")
        self.assertEqual(code, 0, output)
        self.assertIn("3 `.aic`, 1 `.liy`, 0 gone", output)

    def test_a_source_in_a_renamed_folder_is_not_lost(self) -> None:
        folder = self.root / "compiler"
        (folder / "aicc").rename(folder / "liyanac")
        (folder / "liyanac/tools/aicc").rename(folder / "liyanac/tools/liyanac")
        file = folder / "liyanac/tools/liyanac/src/main.aic"
        file.rename(file.with_suffix(".liy"))
        code, output = self.run_tool("compare")
        self.assertEqual(code, 0, output)
        self.assertIn("3 `.aic`, 1 `.liy`, 0 gone", output)

    def test_a_lost_source_is_an_error(self) -> None:
        (self.root / "std/io.aic").unlink()
        code, output = self.run_tool("compare")
        self.assertEqual(code, 1)
        self.assertIn("std/io.aic: gone", output)

    def test_a_source_with_both_endings_is_an_error(self) -> None:
        (self.root / "std/io.liy").write_text("module std.io;\n", encoding="utf-8")
        code, output = self.run_tool("compare")
        self.assertEqual(code, 1)
        self.assertIn("std/io.aic: `.liy` is there too", output)


if __name__ == "__main__":
    unittest.main()
