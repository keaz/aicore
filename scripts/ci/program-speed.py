#!/usr/bin/env python3
"""Speed test of whole programs, each next to the same program in Rust (#564).

    program-speed.py                  compare with the baseline of this machine
    program-speed.py --record         write the baseline of this processor (macOS)
    program-speed.py --accept REPORT...  write the baseline of Linux from reports of GitHub

`benchmarks/speed/NAME.aic` and `benchmarks/speed/rust/src/bin/NAME.rs` do the same
work, and both must print what `benchmarks/speed.json` has under `outputs`. That
file has the baselines too, the numbers of the last version that a person accepted.
A program that needs 20% more than there, or more, makes the test fail. `speed_gate.py` says
how the test measures, and what its results mean.

For each program the test also shows how many times more than Rust it needs, how
large it is and how long its build took. These numbers decide nothing: another
version of Rust changes the first one, and other work on the machine the last one.
Linux only counts instructions, so there the first one says nothing about the time.
"""

from __future__ import annotations

import shutil
import subprocess
import sys
import time
from dataclasses import dataclass, field
from pathlib import Path

import example_programs as examples
from gate_report import failed, first_line
from speed_gate import Counts, Host, SpeedGate, measure


@dataclass
class ProgramSpeed(SpeedGate):
    rust: Path
    # Where cargo builds the Rust programs.
    target: Path
    builds: dict[str, dict[str, float]] = field(default_factory=dict)

    compilers = ("clang", "rustc")
    # #564 asks for a failure at a loss of 20%.
    allows_the_limit = False

    def build(self, aic: str, source: Path, scratch: Path) -> Path:
        started = time.monotonic()
        program = super().build(aic, source, scratch)
        self.builds[source.stem] = {
            "seconds": round(time.monotonic() - started, 2),
            "bytes": program.stat().st_size,
        }
        return program

    def build_rust(self, scratch: Path) -> dict[str, Path]:
        command = ["cargo", "build", "--release", "--locked"]
        command += ["--manifest-path", str(self.rust / "Cargo.toml"), "--target-dir", str(self.target)]
        result = subprocess.run(command, capture_output=True, text=True)
        if result.returncode != 0:
            raise failed(f"the Rust programs do not compile:\n{result.stderr}")
        programs = {}
        for name in self.names():
            # Messages about a program have the name of its file.
            programs[name] = scratch / f"{name}-rust"
            shutil.copy2(self.target / "release" / name, programs[name])
        return programs

    def notes(
        self, host: Host, programs: dict[str, Path], outputs: dict[str, str], best: Counts, report: dict
    ) -> dict[str, str]:
        rust = self.build_rust(next(iter(programs.values())).parent)
        # No limit: each program runs in the fewest rounds.
        limits: Counts = {name: {"instructions": float("inf"), "cycles": 0} for name in rust}
        counts, _ = measure(host, rust, outputs, limits, host.fewest_rounds, must_count=True)
        report["tools"]["rustc"] = first_line("rustc", "--version")
        report["rust"] = counts
        report["builds"] = self.builds
        notes = {}
        for name, build in self.builds.items():
            factors = [
                f"{best[name][metric] / counts[name][metric]:.2f} times the {metric}"
                for metric in host.metrics
            ]
            notes[name] = (
                f", {' and '.join(factors)} of Rust,"
                f" {build['bytes'] / 1000:.0f} kB in {build['seconds']:.1f} s"
            )
        return notes


GATE = ProgramSpeed(
    name="program-speed",
    about="Speed test of whole programs, each next to the same program in Rust.",
    programs=examples.ROOT / "benchmarks/speed",
    baselines=examples.ROOT / "benchmarks/speed.json",
    results=examples.ROOT / "target/e8/program-speed.json",
    rust=examples.ROOT / "benchmarks/speed/rust",
    target=examples.ROOT / "target/e8/program-speed-rust",
)

if __name__ == "__main__":
    sys.exit(GATE.main())
