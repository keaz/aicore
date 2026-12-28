#!/usr/bin/env python3
"""Tests of the edits and executable checks in edit-builds.py."""
import runpy
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import example_programs as examples


script = runpy.run_path(str(Path(__file__).with_name("edit-builds.py")))


class EditBuilds(unittest.TestCase):
    def test_mixed_order_restores_both_files(self):
        source = script["INPUTS"]["large"]
        folder = examples.ROOT / source.folder
        with tempfile.TemporaryDirectory() as root:
            copy = Path(root)
            files = {}
            for name in (source.body_file, source.file):
                file = copy / name
                file.parent.mkdir(parents=True)
                files[file] = (folder / name).read_text(encoding="utf-8")
            body = copy / source.body_file
            semantics = copy / source.file
            for run, edit in enumerate(("type", "body", "line", "body", "unchanged"), 1):
                script["apply_edit"](source, files, copy, edit, run)
                self.assertEqual(body.read_text() != files[body], edit == "body")
                self.assertEqual(semantics.read_text() != files[semantics], edit in ("line", "type"))
                if edit == "body":
                    self.assertIn(f'write_stdout("edit-{2000 + run}")', body.read_text())
                    self.assertEqual(body.read_text().count("\n"), files[body].count("\n"))

    @unittest.skipUnless(sys.platform == "darwin", "Mach-O debug maps")
    def test_debug_comparison_preserves_literals_and_lines(self):
        with tempfile.TemporaryDirectory() as root:
            src = Path(root) / "marker.c"
            text = 'extern int puts(const char *);\nint main(void) { return puts("edit-2001"); }\n'

            def compile_in(folder):
                exe = Path(root) / folder / "program"
                exe.parent.mkdir()
                subprocess.run(["clang", "-g", src, "-o", exe], check=True)
                return script["macos_debug_content"](exe)

            src.write_text(text)
            baseline = compile_in("one")
            self.assertEqual(baseline, compile_in("two"))
            src.write_text(text.replace("2001", "2002"))
            self.assertNotEqual(baseline, compile_in("changed"))
            src.write_text("\n" + text)
            self.assertNotEqual(baseline, compile_in("moved"))

    def test_expected_marker_requires_a_new_object(self):
        verify = script["verify_marker"]
        with tempfile.TemporaryDirectory() as root:
            exe = Path(root) / "program"
            exe.write_text('#!/bin/sh\ntest "$1" = check && printf edit-2001\n')
            exe.chmod(0o700)
            run = {"new": 1}
            verify(exe, 1, run)
            self.assertEqual(run["marker"], "edit-2001")
            with self.assertRaisesRegex(SystemExit, "only cached objects"):
                verify(exe, 1, {"new": 0})
            with self.assertRaisesRegex(SystemExit, "expected"):
                verify(exe, 2, {"new": 1})
            for failure in ("exit 1", "echo warning >&2"):
                with self.subTest(failure=failure):
                    exe.write_text(f"#!/bin/sh\nprintf edit-2001\n{failure}\n")
                    with self.assertRaisesRegex(SystemExit, "expected"):
                        verify(exe, 1, {"new": 1})


if __name__ == "__main__":
    unittest.main()
