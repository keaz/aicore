#!/usr/bin/env python3
"""Speed gate of the memory management: the programs of the steps 3.2, 3.8 and
3.9 must not get more than 20% slower.

    memory-speed.py             compare with the baseline of this processor
    memory-speed.py --record    write the baseline of this processor

`benchmarks/memory/speed/` has the programs. `benchmarks/memory/speed.json` has
the baselines, and the targets of the steps in cycles. `--record` writes no
baseline that misses a target.

Seconds say little on a machine that does other work or saves power, also
seconds of processor time. So the gate counts, for each program that it built
with `--release`:

- Instructions. They are the same to half a percent whatever else runs. They
  show each copy and each count that a program did not make before.
- Cycles of the processor. They show a step that takes longer although it is one
  instruction, such as an atomic one. Other programs can only add cycles, so the
  best run counts. The gate stops when each program is fast enough, and says
  that one needs too many cycles only after `MOST_ROUNDS` rounds.

macOS counts both for every process. Linux needs `perf` for it, and most virtual
machines do not count at all. There, and on a processor without a baseline, the
gate says so and judges nothing.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import example_programs as examples

PROGRAMS = examples.ROOT / "benchmarks/memory/speed"
BASELINES = examples.ROOT / "benchmarks/memory/speed.json"
ALLOWED_LOSS = 1.20
FEWEST_ROUNDS = 12
MOST_ROUNDS = 80

METRICS = ("instructions", "cycles")
COUNTS = re.compile(r"^\s*(\d+)\s+(instructions retired|cycles elapsed)$", re.MULTILINE)

# For each program, the limit or the best count of each metric.
Counts = dict[str, dict[str, float]]


def processor() -> str:
    command = ["sysctl", "-n", "machdep.cpu.brand_string"]
    return subprocess.run(command, capture_output=True, text=True, check=True).stdout.strip()


def clang_version() -> str:
    clang = os.environ.get("AIC_CLANG") or "clang"
    result = subprocess.run([clang, "--version"], capture_output=True, text=True, check=True)
    return result.stdout.splitlines()[0]


def build(aic: str, scratch: Path) -> dict[str, Path]:
    programs = {}
    for source in sorted(PROGRAMS.glob("*.aic")):
        program = programs[source.stem] = scratch / source.stem
        arguments = ("build", str(source), "--release", "-o", str(program))
        result = examples.run_aic(aic, *arguments, scratch=scratch)
        if result.returncode != 0:
            output = (result.stdout + result.stderr).decode("utf-8", "replace")
            raise SystemExit(f"memory-speed: {source.name} does not compile:\n{output}")
    return programs


def run(program: Path) -> dict[str, float]:
    """Runs the program once and returns its counts, or nothing when the system
    does not count, as in some virtual machines."""
    result = examples.run_aic("/usr/bin/time", "-l", str(program), scratch=program.parent)
    if result.returncode != 0:
        raise SystemExit(f"memory-speed: {program.name} ended with {result.returncode}")
    counts = COUNTS.findall(result.stderr.decode("utf-8", "replace"))
    return {name.split()[0]: int(count) for count, name in counts if count != "0"}


def measure(programs: dict[str, Path], limits: Counts, most_rounds: int) -> tuple[Counts, int]:
    """Runs the programs in turns, until each one is within its limits or has too
    many instructions, which more rounds do not change. Returns the best counts
    and the number of rounds."""
    best: Counts = {name: dict.fromkeys(METRICS, float("inf")) for name in programs}
    running = list(programs)
    rounds = 0
    while running and rounds < most_rounds:
        rounds += 1
        for name in running:
            counts = run(programs[name])
            best[name] = {metric: min(best[name][metric], counts[metric]) for metric in METRICS}
        if rounds >= FEWEST_ROUNDS:
            running = [
                name
                for name in running
                if best[name]["cycles"] > limits[name]["cycles"]
                and best[name]["instructions"] <= limits[name]["instructions"]
            ]
    return best, rounds


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--record", action="store_true", help="write the baseline")
    parser.add_argument("--aic", help="use this compiler instead of building one")
    options = parser.parse_args()
    if sys.platform != "darwin":
        print("memory-speed: not judged: this system does not count instructions and cycles")
        return 0

    aic = examples.compiler(options)
    started = time.monotonic()
    data = json.loads(BASELINES.read_text(encoding="utf-8"))
    host = processor()
    recorded = data["baselines"].get(host)
    with tempfile.TemporaryDirectory(prefix="aic-speed.") as scratch:
        programs = build(aic, Path(scratch))
        if any(set(run(program)) != set(METRICS) for program in programs.values()):
            print("memory-speed: not judged: this machine does not count instructions and cycles")
            return 0
        if options.record or recorded is None:
            old: Counts = {}
            endless = {"instructions": float("inf"), "cycles": 0}
            limits: Counts = {name: endless for name in programs}
        else:
            old = recorded["programs"]
            if set(old) != set(programs):
                raise SystemExit("memory-speed: the baseline has other programs: use --record")
            limits = {
                name: {metric: old[name][metric] * ALLOWED_LOSS for metric in METRICS}
                for name in programs
            }
        # Without a baseline the fewest rounds are enough to show the numbers.
        most_rounds = MOST_ROUNDS if options.record or old else FEWEST_ROUNDS
        best, rounds = measure(programs, limits, most_rounds)

    seconds = time.monotonic() - started
    load = os.getloadavg()[0]
    print(f"memory-speed: {host}: {rounds} rounds in {seconds:.0f} s, load average {load:.0f}")
    failures = []
    for name in programs:
        line = f"  {name:15}"
        for metric in METRICS:
            count = best[name][metric]
            line += f" {count / 1e6:8.1f} million {metric}"
            if old:
                change = f"{count / old[name][metric] - 1:+6.1%}"
                line += f" ({change})"
                if count > (limit := limits[name][metric]):
                    failures.append(
                        f"{name}: {count / 1e6:.1f} million {metric} ({change.strip()}),"
                        f" the limit is {limit / 1e6:.1f}"
                    )
        print(line)

    clang = clang_version()
    if options.record:
        entry = data["baselines"].setdefault(host, {"targets": {}})
        for name, target in entry["targets"].items():
            if best[name]["cycles"] > target:
                print(f"memory-speed: FAILED {name} misses its target: {target}", file=sys.stderr)
                return 1
        entry.update({"clang": clang, "programs": best})
        BASELINES.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
        print(f"memory-speed: wrote {BASELINES.relative_to(examples.ROOT)}")
    elif recorded is None:
        print("memory-speed: not judged: no baseline for this processor, see --record")
    for failure in failures:
        print(f"memory-speed: FAILED {failure}", file=sys.stderr)
    if failures and recorded and recorded["clang"] != clang:
        was = recorded["clang"]
        print(f"memory-speed: the baseline is from {was}, this is {clang}", file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
