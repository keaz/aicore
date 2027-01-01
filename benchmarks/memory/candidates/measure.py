#!/usr/bin/env python3
"""Measures the workloads of docs/prod-readiness/ownership-optimizations.md.

    measure.py AIC LABEL [--runs N] [--raw FILE] [--system-allocator] [PROGRAM[:ARGUMENT,ARGUMENT...]]...

Builds each program in this folder with `--release` and with `--count-memory`, runs it
with each argument of its header, and prints one line for each argument. The time comes
from the release build, which counts nothing: one run to warm up, then N runs. A line has
the best run, and how far the worst one is away from it. The numbers of memory operations
come from the build that counts, which has to print the same.

`--raw` adds one JSON object for each line to FILE, with every run. LABEL says there which
compiler it was. The std library is the one of this checkout, or of LIYANA_STD_ROOT.

Only macOS counts instructions and cycles for every process. Elsewhere there are only
seconds. This is no gate: nothing compares the numbers with an earlier run.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import re
import resource
import subprocess
import sys
import tempfile
import time
from pathlib import Path

FOLDER = Path(__file__).resolve().parent
ROOT = FOLDER.parents[2]
sys.path.insert(0, str(ROOT / "scripts/ci"))

import liyana_names  # noqa: E402

SECONDS = 300
# The time is part of what this program prints.
CHANGING_OUTPUT = {"release"}


def arguments_of(program: Path) -> list[str]:
    """The names after `// Argument:` in the comment at the start of the program."""
    comment = program.read_text(encoding="utf-8").split("// Argument:", 1)[1]
    lines = comment.split("\n\n", 1)[0].splitlines()
    text = " ".join(line.removeprefix("//") for line in lines)
    return re.findall(r"`(\w+)`", text.split(".", 1)[0])


def build(aic: str, program: Path, binary: Path, *options: str) -> None:
    command = [aic, "build", str(program), "-o", str(binary), *options]
    done = subprocess.run(command, capture_output=True, text=True, stdin=subprocess.DEVNULL)
    if done.returncode != 0:
        sys.exit(f"{program.name} does not build:\n{done.stdout}{done.stderr}")


def run(binary: Path, argument: str, report: Path | None = None) -> tuple[str, dict]:
    command = [str(binary), argument]
    counts_instructions = report is None and platform.system() == "Darwin"
    if counts_instructions:
        command = ["/usr/bin/time", "-l", *command]
    env = dict(os.environ)
    if report is not None:
        env["LIYANA_COUNT_MEMORY_OUTPUT"] = str(report)
    before = resource.getrusage(resource.RUSAGE_CHILDREN).ru_utime
    started = time.monotonic()
    done = subprocess.run(command, capture_output=True, text=True, env=env, timeout=SECONDS)
    seconds = time.monotonic() - started
    if done.returncode != 0:
        sys.exit(f"{binary.name} {argument} ends with {done.returncode}:\n{done.stderr}")
    user = resource.getrusage(resource.RUSAGE_CHILDREN).ru_utime - before
    result = {"seconds": round(seconds, 4), "user_seconds": round(user, 4)}
    if counts_instructions:
        for key, text in [
            ("instructions", "instructions retired"),
            ("cycles", "cycles elapsed"),
            ("peak_bytes", "peak memory footprint"),
        ]:
            result[key] = int(re.search(rf"(\d+)\s+{text}", done.stderr).group(1))
    return done.stdout, result


def spread(values: list[float]) -> float:
    return 100 * (max(values) - min(values)) / min(values) if min(values) else 0.0


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("aic")
    parser.add_argument("label")
    parser.add_argument("programs", nargs="*")
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--raw", type=Path)
    parser.add_argument("--system-allocator", action="store_true",
                        help="build the release programs with this option of `aic build`")
    options = parser.parse_args()
    liyana_names.set_default("STD_ROOT", str(ROOT / "std"))
    aic = str(Path(options.aic).resolve())
    programs = options.programs or [path.stem for path in liyana_names.sources(FOLDER, "*")]
    key = "instructions" if platform.system() == "Darwin" else "user_seconds"
    print(f"{'program':28}{'M instr':>10}{'spread':>8}{'M cycles':>10}{'peak MB':>9}"
          f"{'blocks':>10}{'grown':>9}{'copied KB':>11}{'retains':>10}{'questions':>11}")
    with tempfile.TemporaryDirectory() as folder:
        for item in programs:
            name, _, chosen = item.partition(":")
            program = liyana_names.same(FOLDER / f"{name}.aic")
            timed, counting = Path(folder) / name, Path(folder) / f"{name}_counts"
            build(aic, program, timed, "--release",
                  *(["--system-allocator"] if options.system_allocator else []))
            build(aic, program, counting, "--count-memory")
            for argument in chosen.split(",") if chosen else arguments_of(program):
                printed, _ = run(timed, argument)
                runs = [run(timed, argument)[1] for _ in range(options.runs)]
                report = Path(folder) / "report.json"
                counted, _ = run(counting, argument, report)
                if counted != printed and name not in CHANGING_OUTPUT:
                    sys.exit(f"{name} {argument} prints {counted!r} when it counts, not {printed!r}")
                counts = json.loads(report.read_text(encoding="utf-8"))["counts"]
                best = {field: min(one[field] for one in runs) for field in runs[0]}
                retains = sum(counts["retain"].values())
                blocks = counts["allocate"]["count"] - counts["bookkeeping"]["count"]
                print(f"{name + ' ' + argument:28}{best.get('instructions', 0) / 1e6:10.1f}"
                      f"{spread([one[key] for one in runs]):7.1f}%"
                      f"{best.get('cycles', 0) / 1e6:10.1f}{best.get('peak_bytes', 0) / 2**20:9.1f}"
                      f"{blocks:10}{counts['reallocate']['count']:9}"
                      f"{counts['copy']['bytes'] / 1024:11.0f}{retains:10}"
                      f"{counts['check_unique']['count']:11}", flush=True)
                if options.raw:
                    row = {"compiler": options.label, "program": name, "argument": argument,
                           "prints": printed.strip(), "runs": runs, "counts": counts}
                    with options.raw.open("a", encoding="utf-8") as raw:
                        raw.write(json.dumps(row) + "\n")


if __name__ == "__main__":
    main()
