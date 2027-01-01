#!/usr/bin/env python3
"""Tests of the build with a limit of time in `cached-builds.py`. `make cached-builds` runs
them before the gate.

The compiler is a small script here. It writes when it starts and ends, so the tests see
what ran at the same time. The limits are made short, and they need no fast computer: a
build that has to pass its limit has a minute for it.
"""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

PATH = Path(__file__).resolve().parent / "cached-builds.py"
SPEC = importlib.util.spec_from_file_location("cached_builds", PATH)
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)

PROGRAMS = gate.SELECTED[:3]
# `liyana build <target> -o <output> ..`. A target in the cache has all its objects there, and
# the changed compiler has all but one. The program ends with the number in the source.
COMPILER = """#!/usr/bin/env python3
import json, os, sys, time
from pathlib import Path

target, output, cache = Path(sys.argv[2]), Path(sys.argv[4]), os.environ["LIYANA_BUILD_CACHE"]
file = target / "src/main.liy"
is_changed = file.is_file() and "EXIT_USAGE_ERROR: Int = 3;" in file.read_text()
found = 0
if cache != "off":
    known = Path(cache) / target.name
    found = (2 if is_changed else 3) if known.exists() else 0
    known.parent.mkdir(parents=True, exist_ok=True)
    known.touch()
is_measured = is_changed and cache != "off"
start = time.monotonic()
time.sleep(float(os.environ["TEST_SECONDS"]) if is_measured else 0.2)
text = "changed" if is_changed else "same"
if is_measured:
    text = os.environ.get("TEST_TEXT", text)
output.write_text(f"#!/bin/sh\\n# {text}\\nexit {3 if is_changed else 0}\\n")
output.chmod(0o755)
event = {"attrs": {"objects": 3, "objects_from_cache": found}}
Path(os.environ["LIYANA_TELEMETRY_PATH"]).write_text(json.dumps(event) + "\\n")
with open(os.environ["TEST_LOG"], "a") as log:
    log.write(json.dumps([is_measured, start, time.monotonic()]) + "\\n")
"""


class CachedBuildsTests(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.aic = self.folder / "aic"
        self.aic.write_text(COMPILER, encoding="utf-8")
        self.aic.chmod(0o755)
        self.log = self.folder / "log"

    def run_gate(self, *options: str, seconds: float = 0, **variables: str) -> tuple[int, str]:
        environment = {"TEST_LOG": str(self.log), "TEST_SECONDS": str(seconds), **variables}
        text = io.StringIO()
        command = ["cached-builds.py", "--aic", str(self.aic), "--jobs", "4", *options]
        with (
            mock.patch.dict(os.environ, environment),
            mock.patch.object(gate, "SELECTED", PROGRAMS),
            mock.patch.object(sys, "argv", command),
            contextlib.redirect_stdout(text),
            contextlib.redirect_stderr(text),
        ):
            code = gate.main()
        return code, text.getvalue()

    def limits(self, debug: float, release: float):
        return mock.patch.multiple(gate, DEBUG_SECONDS=debug, RELEASE_SECONDS=release)

    def test_nothing_runs_beside_the_build_with_the_limit(self) -> None:
        code, text = self.run_gate(seconds=0.2)
        self.assertEqual(code, 0, text)
        self.assertRegex(text, r"a build after a change of one file needs \d+\.\d s, and the limit is 30 s")
        self.assertIn("4 programs", text)
        builds = [json.loads(line) for line in self.log.read_text().splitlines()]
        [[_, start, end]] = [build for build in builds if build[0]]
        others = [build for build in builds if not build[0]]
        self.assertGreater(len(others), len(PROGRAMS))
        for _, other_start, other_end in others:
            self.assertTrue(other_end <= start or other_start >= end)

    def test_each_profile_has_its_own_limit(self) -> None:
        with self.limits(debug=0.5, release=60):
            code, text = self.run_gate(seconds=0.6)
            self.assertEqual(code, 1, text)
            self.assertIn("compiler/liyanac: a build after a change of one file needs", text)
            code, text = self.run_gate("--option=--release", seconds=0.6)
            self.assertEqual(code, 0, text)
        with self.limits(debug=60, release=0.5):
            code, text = self.run_gate("--option=--release", seconds=0.6)
            self.assertEqual(code, 1, text)

    def test_the_debug_build_keeps_its_strict_limit(self) -> None:
        self.assertEqual(gate.limit_of([]), 30)
        self.assertEqual(gate.limit_of(["--debug-info"]), 30)
        self.assertEqual(gate.limit_of(["--release"]), 60)

    def test_another_program_from_the_cache_fails(self) -> None:
        code, text = self.run_gate(TEST_TEXT="wrong")
        self.assertEqual(code, 1, text)
        self.assertIn("another program when a changed file is built with the cache", text)

    def test_a_build_that_does_not_end_fails(self) -> None:
        with mock.patch.object(gate, "COMPILER_TIMEOUT_SECONDS", 3):
            code, text = self.run_gate(seconds=60)
        self.assertEqual(code, 1, text)
        self.assertIn("compiler/liyanac: no result after 3 s", text)


if __name__ == "__main__":
    unittest.main()
