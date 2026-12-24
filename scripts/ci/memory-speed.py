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
  that one needs too many cycles only after 80 rounds.

macOS counts both for every process. Linux needs `perf` for it, and most virtual
machines do not count at all. So on Linux Cachegrind, a tool of `valgrind`, runs
each program once and counts its instructions. The number hardly depends on the
machine, so all Linux machines of one kind (`Linux x86_64`) share a baseline.
There are no cycles: only macOS finds a step that just takes longer.

Without `valgrind`, on a machine that does not count, and without a baseline the
gate says so and judges nothing. `target/e8/memory-speed.json` always gets the
numbers, in the form of a baseline, so the ones of another machine can be copied.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import NamedTuple

import example_programs as examples

PROGRAMS = examples.ROOT / "benchmarks/memory/speed"
BASELINES = examples.ROOT / "benchmarks/memory/speed.json"
RESULTS = examples.ROOT / "target/e8/memory-speed.json"
ALLOWED_LOSS = 1.20

TIME_COUNTS = r"^\s*(?P<{}>\d+)\s+{}$"
CACHEGRIND_COUNT = r"^==\d+== I\s+refs:\s+(?P<instructions>[\d,]+)$"

# For each program, the limit or the best count of each metric.
Counts = dict[str, dict[str, float]]


class Host(NamedTuple):
    """How this machine counts."""

    name: str
    # The program that runs a program and prints its counts.
    counter: tuple[str, ...]
    # Where the output has each metric.
    metrics: dict[str, re.Pattern[str]]
    fewest_rounds: int
    most_rounds: int


def this_host() -> Host | None:
    if sys.platform == "darwin":
        command = ["sysctl", "-n", "machdep.cpu.brand_string"]
        result = subprocess.run(command, capture_output=True, text=True, check=True)
        metrics = {
            "instructions": TIME_COUNTS.format("instructions", "instructions retired"),
            "cycles": TIME_COUNTS.format("cycles", "cycles elapsed"),
        }
        name, counter, rounds = result.stdout.strip(), ("/usr/bin/time", "-l"), (12, 80)
    elif sys.platform == "linux" and shutil.which("valgrind"):
        metrics = {"instructions": CACHEGRIND_COUNT}
        name, rounds = f"Linux {platform.machine()}", (1, 1)
        counter = ("valgrind", "--tool=cachegrind", "--cache-sim=no")
        counter += ("--cachegrind-out-file=/dev/null",)
    else:
        return None
    patterns = {metric: re.compile(text, re.MULTILINE) for metric, text in metrics.items()}
    return Host(name, counter, patterns, *rounds)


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


def run(host: Host, program: Path) -> dict[str, float]:
    """Runs the program once and returns its counts, without the ones that the
    system does not have, as in some virtual machines."""
    result = examples.run_aic(*host.counter, str(program), scratch=program.parent)
    output = result.stderr.decode("utf-8", "replace")
    if result.returncode != 0:
        raise SystemExit(
            f"memory-speed: {program.name} ended with {result.returncode}:\n{output}"
        )
    counts = {}
    for metric, pattern in host.metrics.items():
        found = pattern.search(output)
        if found and (count := int(found[metric].replace(",", ""))):
            counts[metric] = count
    return counts


def measure(
    host: Host, programs: dict[str, Path], limits: Counts, most_rounds: int
) -> tuple[Counts, int]:
    """Runs the programs in turns, until each one is within its limits or has too
    many instructions, which more rounds do not change. Returns the best counts
    and the number of rounds."""
    best: Counts = {name: dict.fromkeys(host.metrics, float("inf")) for name in programs}
    running = list(programs)
    rounds = 0
    while running and rounds < most_rounds:
        rounds += 1
        for name in running:
            counts = run(host, programs[name])
            best[name] = {metric: min(best[name][metric], counts[metric]) for metric in best[name]}
        if rounds >= host.fewest_rounds and "cycles" in host.metrics:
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
    host = this_host()
    if host is None:
        print("memory-speed: not judged: Linux needs `valgrind`, other systems do not count")
        return 0

    aic = examples.compiler(options)
    started = time.monotonic()
    data = json.loads(BASELINES.read_text(encoding="utf-8"))
    recorded = data["baselines"].get(host.name)
    with tempfile.TemporaryDirectory(prefix="aic-speed.") as scratch:
        programs = build(aic, Path(scratch))
        if set(run(host, next(iter(programs.values())))) != set(host.metrics):
            print(f"memory-speed: not judged: no {' and '.join(host.metrics)} on this machine")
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
                name: {metric: old[name][metric] * ALLOWED_LOSS for metric in host.metrics}
                for name in programs
            }
        # Without a baseline the fewest rounds are enough to show the numbers.
        most_rounds = host.most_rounds if options.record or old else host.fewest_rounds
        best, rounds = measure(host, programs, limits, most_rounds)

    seconds = time.monotonic() - started
    load = os.getloadavg()[0]
    print(f"memory-speed: {host.name}: {rounds} rounds in {seconds:.0f} s, load average {load:.0f}")
    failures = []
    for name in programs:
        line = f"  {name:15}"
        for metric in host.metrics:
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
    measured = {"clang": clang, "programs": best}
    RESULTS.parent.mkdir(parents=True, exist_ok=True)
    RESULTS.write_text(json.dumps({host.name: measured}, indent=2) + "\n", encoding="utf-8")
    if options.record:
        entry = data["baselines"].setdefault(host.name, {"targets": {}})
        for name, target in entry["targets"].items():
            if best[name]["cycles"] > target:
                print(f"memory-speed: FAILED {name} misses its target: {target}", file=sys.stderr)
                return 1
        entry.update(measured)
        BASELINES.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
        print(f"memory-speed: wrote {BASELINES.relative_to(examples.ROOT)}")
    elif recorded is None:
        print(f"memory-speed: not judged: no baseline for {host.name}, see --record")
    for failure in failures:
        print(f"memory-speed: FAILED {failure}", file=sys.stderr)
    if failures and recorded and recorded["clang"] != clang:
        was = recorded["clang"]
        print(f"memory-speed: the baseline is from {was}, this is {clang}", file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
