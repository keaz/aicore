#!/usr/bin/env python3
"""Tests for `liyana_names.py`: both layouts, a search without a result, and a source that is
there two times."""

from __future__ import annotations

import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import liyana_names as names


class Files(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def write(self, *paths: str, text: str = "") -> None:
        for path in paths:
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            (self.root / path).write_text(text, encoding="utf-8")

    def found(self, pattern: str = "**/*") -> list[str]:
        paths = names.sources(self.root, pattern)
        return [path.relative_to(self.root).as_posix() for path in paths]

    def test_both_layouts_have_the_same_sources(self):
        stems = ["a", "b/c", "b/d"]
        for ending in names.ENDINGS:
            with self.subTest(ending):
                self.setUp()
                self.write(*(f"{stem}{ending}" for stem in stems), f"b/._c{ending}", "b/c.txt")
                self.assertEqual(self.found(), [f"{stem}{ending}" for stem in stems])
                self.assertEqual(self.found("*"), [f"a{ending}"])

    def test_no_source_is_an_error(self):
        self.write("readme.md")
        with self.assertRaisesRegex(names.Unclear, "there is no source"):
            names.sources(self.root)
        self.assertEqual(names.sources(self.root, can_be_empty=True), [])

    def test_a_source_with_both_endings_is_an_error(self):
        self.write("a.aic", "a.liy", "b.aic")
        with self.assertRaisesRegex(names.Unclear, r"a\.aic and a\.liy"):
            names.sources(self.root)

    def test_the_main_file_of_a_project(self):
        self.write("old/src/main.aic", "new/src/main.liy")
        self.assertEqual(names.main_of(self.root / "old"), self.root / "old/src/main.aic")
        self.assertEqual(names.main_of(self.root / "new"), self.root / "new/src/main.liy")
        text = '[package]\nname = "app"\nmain = "src/start.aic"\n\n[tool]\nmain = "other"\n'
        self.write("named/aic.toml", text=text)
        self.assertEqual(names.main_of(self.root / "named"), self.root / "named/src/start.aic")

    def test_two_manifests_are_an_error(self):
        self.write("aic.toml")
        self.assertEqual(names.file_of(self.root, names.MANIFEST), self.root / "aic.toml")
        self.write("liyana.toml")
        with self.assertRaisesRegex(names.Unclear, "has both"):
            names.file_of(self.root, names.MANIFEST)
        self.assertIsNone(names.file_of(self.root, names.LOCKFILE))

    def test_the_name_of_an_older_commit_stands_for_the_file_here(self):
        self.write("a/b.liy", "c.aic", "e.json")
        for old, here in [("a/b.aic", "a/b.liy"), ("c.aic", "c.aic"), ("gone.aic", "gone.aic")]:
            self.assertEqual(names.name_here(self.root, old), here)
        for name in ("a/b.liy", "e.json", "std"):
            self.assertEqual(names.name_here(self.root, name), name)

    def test_a_new_ending_does_not_change_a_fingerprint(self):
        for name in ("push.aic", "push.liy"):
            self.assertEqual(names.name_in_fingerprint(Path("speed") / name), "push.aic")
        self.assertEqual(names.name_in_fingerprint(Path("push.rs")), "push.rs")


class Settings(unittest.TestCase):
    def test_the_present_name_counts_first(self):
        for given, expected in [
            ({}, None),
            ({"AIC_JOBS": "1"}, "1"),
            ({"AIC_JOBS": "1", "LIYANA_JOBS": "2"}, "2"),
            ({"AIC_JOBS": "1", "LIYANA_JOBS": ""}, ""),
        ]:
            with self.subTest(given), mock.patch.dict(os.environ, given, clear=True):
                self.assertEqual(names.setting("JOBS"), expected)
                names.set_default("JOBS", "3")
                self.assertEqual(names.setting("JOBS"), "3" if expected is None else expected)

    def test_an_older_compiler_gets_its_name_too(self):
        both = {"LIYANA_STD_ROOT": "std", "AIC_STD_ROOT": "std"}
        self.assertEqual(names.for_any_compiler({"STD_ROOT": "std"}), both)
        self.assertTrue(all(map(names.is_setting, both)))


if __name__ == "__main__":
    unittest.main()
