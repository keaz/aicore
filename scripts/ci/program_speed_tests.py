#!/usr/bin/env python3
"""Tests of `program-speed.py`: a slower program fails the nightly run, and both
programs of a pair must print the same. `make memory-speed` runs them, with the
tests of `speed_gate.py`, so that `make ci` has them too.

The compilers, the programs and Cachegrind are small shell scripts here.
"""

from __future__ import annotations

import json
import os
import unittest

import example_programs as examples
import memory_speed_tests as speed

module = speed.script("program-speed.py")

# cargo build --release --locked --manifest-path FILE --target-dir FOLDER
CARGO = """#!/bin/sh
mkdir -p "$7/release" && cp "$(dirname "$5")"/bin/* "$7/release/" && chmod +x "$7"/release/*
"""


class Programs(speed.Fixture):
    def setUp(self):
        super().setUp()
        (self.root / "rust/bin").mkdir(parents=True)
        self.write_rust("one", speed.program("11", "==7== I   refs:      500,000"))
        self.write_rust("two", speed.program("22", "==7== I   refs:      800,000"))
        (self.root / "tools").mkdir()
        self.tool("tools/cargo", CARGO)
        path = f"{self.root / 'tools'}{os.pathsep}{os.environ['PATH']}"
        patch = speed.mock.patch.dict(os.environ, {"PATH": path})
        patch.start()
        self.addCleanup(patch.stop)
        self.set(module, "first_line", lambda *command: "rustc 1")

    def make_gate(self, **fields):
        folders = {"rust": self.root / "rust", "target": self.root / "target"}
        return module.ProgramSpeed(**fields, **folders)

    def write_rust(self, name: str, text: str):
        (self.root / "rust/bin" / name).write_text(text, encoding="utf-8")

    def test_the_report_has_the_factor_the_size_and_the_time_of_the_build(self):
        report = self.assert_ends("passed", "all 2 programs are within 20%")
        self.assertEqual(report["rust"]["two"], {"instructions": 800_000})
        self.assertEqual(report["tools"]["rustc"], "rustc 1")
        self.assertEqual(report["builds"]["one"]["bytes"], (self.programs / "one.aic").stat().st_size)
        self.assertGreaterEqual(report["builds"]["one"]["seconds"], 0)
        _, output = self.call("--aic", self.aic)
        self.assertRegex(output, r"one .* 1\.0 million instructions \( ?\+0\.0%\), 2\.00 times the instructions of Rust, 0 kB in")
        self.assertRegex(output, r"two .*, 1\.25 times the instructions of Rust,")

    def test_a_program_that_is_20_percent_slower_fails(self):
        self.write("one", speed.program("11", "==7== I   refs:      1,210,000"))
        report = self.assert_ends("failed", "one: 1.2 million instructions (+21.0%), the limit is 1.2")
        self.assertEqual(report["programs"]["one"], {"instructions": 1_210_000})

    def test_the_programs_of_a_pair_must_print_the_same(self):
        self.write_rust("two", speed.program("23"))
        self.assert_ends("failed", "two-rust printed '23' instead of '22'")
        self.write("two", speed.program("23"))
        self.assert_ends("failed", "two printed '23' instead of '22'")

    def test_a_rust_program_that_does_not_compile_fails(self):
        self.tool("tools/cargo", "#!/bin/sh\necho 'error: no such crate' >&2\nexit 101\n")
        self.assert_ends("failed", "the Rust programs do not compile:\nerror: no such crate")

    def test_a_baseline_of_linux_needs_reports_with_one_version_of_rust(self):
        self.data["baselines"] = {}
        files = [str(self.github_report(number)) for number in range(3)]
        self.set(module, "first_line", lambda *command: "rustc 2")
        other = str(self.github_report(3))
        code, output = self.call("--accept", *files[:2], other)
        self.assertEqual(code, 1, output)
        self.assertIn("different machines or versions of clang or rustc", output)
        code, output = self.call("--accept", *files)
        self.assertEqual(code, 0, output)
        entry = json.loads(self.tested.baselines.read_text(encoding="utf-8"))["baselines"]["Linux test"]
        self.assertEqual((entry["clang"], entry["rustc"]), ("clang version 1", "rustc 1"))


class Files(unittest.TestCase):
    def test_each_program_has_a_rust_program_and_an_output(self):
        gate = module.GATE
        rust = {source.stem for source in (gate.rust / "src/bin").glob("*.rs")}
        self.assertEqual(gate.names(), rust)
        self.assertEqual(len(rust), 17)
        gate.read_baselines()

    def test_the_nightly_runs_have_the_test(self):
        for file, text in (
            (".github/workflows/nightly-speed.yml", "        run: make program-speed\n"),
            ("scripts/ci/nightly-local.sh", "\nstep program-speed make program-speed\n"),
        ):
            self.assertIn(text, (examples.ROOT / file).read_text(encoding="utf-8"), file)
        # A loss there would fail a run of the memory gates.
        memory = examples.ROOT / ".github/workflows/nightly-fuzz.yml"
        self.assertNotIn("program-speed", memory.read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
