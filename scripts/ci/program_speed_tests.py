#!/usr/bin/env python3
"""Tests of `program-speed.py`: a slower program fails the nightly run, and both
programs of a pair must print the same. `make memory-speed` runs them, with the
tests of `speed_gate.py`, so that `make ci` has them too.

The compilers, the programs and Cachegrind are small shell scripts here.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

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
        report = self.assert_ends("passed", "all 2 programs are less than 20% slower")
        self.assertEqual(report["rust"]["two"], {"instructions": 800_000})
        self.assertEqual(report["tools"]["rustc"], "rustc 1")
        self.assertEqual(report["builds"]["one"]["bytes"], (self.programs / "one.liy").stat().st_size)
        self.assertGreaterEqual(report["builds"]["one"]["seconds"], 0)
        _, output = self.call("--aic", self.aic)
        self.assertRegex(output, r"one .* 1\.0 million instructions \( ?\+0\.0%\), 2\.00 times the instructions of Rust, 0 kB in")
        self.assertRegex(output, r"two .*, 1\.25 times the instructions of Rust,")

    def test_a_program_that_is_20_percent_slower_fails(self):
        self.write("one", speed.program("11", "==7== I   refs:      1,199,999"))
        self.assert_ends("passed", "all 2 programs are less than 20% slower")
        for count in (1_200_000, 1_200_001):
            with self.subTest(count):
                self.write("one", speed.program("11", f"==7== I   refs:      {count:,}"))
                report = self.assert_ends("failed", "one: 1.2 million instructions (+20.0%), the limit is 1.2")
                self.assertEqual(report["programs"]["one"], {"instructions": count})

    def test_the_limit_is_exact_for_each_baseline(self):
        # 20% more than these is no whole number, or no exact `float`.
        for baseline, slowest in ((1, 1), (4, 4), (5, 5), (6, 7), (10**17 + 5, 12 * 10**16 + 5)):
            self.assertEqual(self.tested.most_allowed(baseline), slowest, baseline)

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


# Runs the program and prints what it says after `# count`.
VALGRIND = """#!/bin/sh
case $1 in --version) echo valgrind-1; exit 0 ;; esac
for program; do :; done
"$program" || exit $?
sed -n 's/^# count //p' "$program" >&2
"""
# Python as on the machine of the nightly job.
LINUX = """import platform, sys
sys.platform = "linux"
platform.machine = lambda: "x86_64"
"""


class NightlyCommand(unittest.TestCase):
    """The command of `nightly-speed.yml`, in a small copy of the repository."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="liyana-speed-command.")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.tools = self.root / "tools"
        self.checkout = self.root / "checkout"
        (self.checkout / "scripts/ci").mkdir(parents=True)
        scripts = ("program-speed", "speed_gate", "gate_report", "example_programs", "memory_limit")
        for name in (*scripts, "liyana_names"):
            script = f"scripts/ci/{name}.py"
            shutil.copy2(examples.ROOT / script, self.checkout / script)
        shutil.copy2(examples.ROOT / "Makefile", self.checkout / "Makefile")
        self.write("python/sitecustomize.py", LINUX)
        built = json.dumps({"reason": "compiler-artifact", "executable": str(self.root / "liyana")})
        release = CARGO.removeprefix("#!/bin/sh\n")
        cargo = f"#!/bin/sh\ncase \"$*\" in *json) echo '{built}'; exit 0 ;; esac\n{release}"
        self.write("liyana", speed.COMPILER)
        self.write("tools/cargo", cargo)
        self.write("tools/valgrind", VALGRIND)
        self.write("tools/clang", "#!/bin/sh\necho 'clang version 1'\n")
        self.write("tools/rustc", "#!/bin/sh\necho 'rustc 1'\n")
        for name, output in (("one", "11"), ("two", "22")):
            self.write(f"checkout/benchmarks/speed/{name}.liy", speed.program(output))
            self.write(f"checkout/benchmarks/speed/rust/bin/{name}", speed.program(output))
        self.baselines(1_000_000)

    def write(self, name: str, text: str):
        file = self.root / name
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text, encoding="utf-8")
        file.chmod(0o755)

    def baselines(self, count: int | None):
        programs = {name: {"instructions": count} for name in ("one", "two")}
        entry = {"targets": {}, "clang": "clang version 1", "rustc": "rustc 1", "programs": programs}
        baselines = {"Linux x86_64": entry} if count else {}
        data = {"outputs": {"one": "11", "two": "22"}, "baselines": baselines}
        self.write("checkout/benchmarks/speed.json", json.dumps(data))

    def run_step(self, required: str = "1") -> tuple[int, dict, str]:
        workflow = (examples.ROOT / ".github/workflows/nightly-speed.yml").read_text(encoding="utf-8")
        step = workflow.split("- name: Speed of whole programs\n")[1].split("- name:")[0]
        command = re.search(r"^ +run: (.*)$", step, re.MULTILINE).group(1)
        # Only these programs, so a real `valgrind` or `cargo` is never found.
        path = f"{self.tools}{os.pathsep}{self.root / 'python3'}{os.pathsep}/usr/bin{os.pathsep}/bin"
        self.write("python3/python3", f'#!/bin/sh\nexec "{speed.sys.executable}" "$@"\n')
        env = {"PATH": path, "HOME": str(self.root), "PYTHONPATH": str(self.root / "python")}
        env["LIYANA_REQUIRE_SPEED_VERDICT"] = required
        result = subprocess.run(
            ["/bin/sh", "-ec", command], cwd=self.checkout, env=env, capture_output=True, text=True
        )
        output = result.stdout + result.stderr
        # The next step uploads this file, also after a failure.
        report = self.checkout / "target/e8/program-speed.json"
        self.assertTrue(report.is_file(), output)
        return result.returncode, json.loads(report.read_text(encoding="utf-8")), output

    def test_a_clean_run_passes_and_a_slower_program_fails_the_job(self):
        code, report, output = self.run_step()
        self.assertEqual((code, report["status"], report["required"]), (0, "passed", True), output)

        self.write("checkout/benchmarks/speed/two.liy", speed.program("22", "==7== I   refs:      1,200,000"))
        code, report, output = self.run_step()
        self.assertNotEqual(code, 0, output)
        self.assertEqual(report["status"], "failed", output)
        self.assertIn("two: 1.2 million instructions (+20.0%)", report["reason"])
        self.assertNotIn("one:", report["reason"])
        self.assertEqual(report["programs"]["two"], {"instructions": 1_200_000})

    def test_a_missing_baseline_or_counter_fails_only_where_a_result_is_required(self):
        def assert_ends(status: str, reason: str):
            code, report, output = self.run_step()
            self.assertNotEqual(code, 0, output)
            self.assertEqual(report["status"], status, output)
            self.assertIn(reason, report["reason"])
            self.assertIn("LIYANA_REQUIRE_SPEED_VERDICT=1 needs a result", output)
            code, report, output = self.run_step(required="0")
            self.assertEqual((code, report["status"]), (0, status), output)

        self.baselines(None)
        assert_ends("skipped", "no baseline for Linux x86_64")
        self.baselines(1_000_000)
        (self.tools / "valgrind").unlink()
        if not shutil.which("valgrind", path="/usr/bin:/bin"):
            assert_ends("unmeasured", "Linux needs `valgrind`")
        # A counter that says nothing is broken, on each machine.
        self.write("tools/valgrind", '#!/bin/sh\nfor program; do :; done\nexec "$program"\n')
        for required in ("1", "0"):
            code, report, output = self.run_step(required)
            self.assertNotEqual(code, 0, output)
            self.assertIn("one: the report has no instructions", report["reason"])

    def test_another_clang_is_compared_and_the_result_names_it(self):
        self.write("tools/clang", "#!/bin/sh\necho 'clang version 2'\n")
        mismatch = "the baseline is from clang version 1, this is clang version 2"
        code, report, output = self.run_step()
        self.assertEqual((code, report["status"]), (0, "passed"), output)
        self.assertIn(mismatch, report["reason"])
        self.write("checkout/benchmarks/speed/two.liy", speed.program("22", "==7== I   refs:      1,300,000"))
        code, report, output = self.run_step()
        self.assertNotEqual(code, 0, output)
        self.assertIn(mismatch, report["reason"])


class Files(unittest.TestCase):
    def test_each_program_has_a_rust_program_and_an_output(self):
        gate = module.GATE
        rust = {source.stem for source in (gate.rust / "src/bin").glob("*.rs")}
        self.assertEqual(gate.names(), rust)
        self.assertEqual(len(rust), 17)
        gate.read_baselines()

    def test_linux_on_github_needs_a_result(self):
        workflow = (examples.ROOT / ".github/workflows/nightly-speed.yml").read_text(encoding="utf-8")
        step = workflow.split("- name: Speed of whole programs\n")[1].split("- name:")[0]
        required = "LIYANA_REQUIRE_SPEED_VERDICT: ${{ runner.os == 'Linux' && '1' || '0' }}\n"
        self.assertIn(required, step)
        baseline = module.GATE.read_baselines()["baselines"]["Linux x86_64"]
        # Retrying a job in the same workflow run gives it another attempt number.
        runs = {run.split("/attempts/")[0] for run in baseline["runs"]}
        self.assertGreaterEqual(len(runs), 3)

    def test_the_nightly_run_uploads_its_report_also_after_a_failure(self):
        workflow = (examples.ROOT / ".github/workflows/nightly-speed.yml").read_text(encoding="utf-8")
        step = workflow.split("- name: Upload program speed\n")[1]
        self.assertIn("        if: always()\n", step)
        self.assertIn("          path: target/e8/program-speed.json\n", step)

    def test_the_inputs_of_a_count_exist(self):
        for gate in (module.GATE, speed.REAL_GATE):
            for name in gate.all_inputs():
                self.assertTrue((examples.ROOT / name).exists(), name)
            self.assertIn("src", gate.all_inputs())
            self.assertIn(str(gate.programs.relative_to(examples.ROOT)), gate.all_inputs())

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
