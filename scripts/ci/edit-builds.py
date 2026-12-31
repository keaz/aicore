#!/usr/bin/env python3
"""Measures builds after an edit: how long each step takes, and what is built again.

    edit-builds.py                          both programs, all profiles, 5 runs
    edit-builds.py --input small --runs 9   only the small program
    edit-builds.py --profile debug-info     only one profile
    edit-builds.py --compare                also compares each program with a clean build
    edit-builds.py --json times.json        writes all runs to a file
    edit-builds.py --compiler-work         record exclusive phases and work counts

The small program is `benchmarks/speed/orders.aic`. The large one is the compiler that is
written in Liyana. The script changes copies of them. Each run has another edit, so an
object of the run before it does not help:

    clean      a build without the build cache
    unchanged  the same program again
    body       another text in one function, executed and verified for the large input
    line       new lines in one function, so all functions behind it move
    type       a new field in a struct

A build of another program at the same time makes the times longer. The processor time
changes less than the time on the clock.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path

import compiler_work as work
import example_programs as examples
import liyana_names

PROFILES = {"debug": [], "release": ["--release"], "debug-info": ["--debug-info"]}
EDITS = ["clean", "unchanged", "body", "line", "type"]
STEPS = ["frontend", "llvm_emit", "prepare", "objects", "link", "debug_symbols", "sign"]


@dataclass
class Input:
    """A program, and its edits. `{n}` in the new text is another number in each run. A line
    with `{i}` is there once in the first run, twice in the second one, and so on: the code
    of a program does not have the name of a field, so another name is no change."""

    folder: str
    target: str
    file: str
    edits: dict[str, list[tuple[str, str]]]
    body_file: str | None = None


INPUTS = {
    "small": Input(
        "benchmarks/speed",
        "orders.aic",
        "orders.aic",
        {
            "body": [('city: "Colombo"', 'city: "Colombo {n}"')],
            "line": [
                (
                    "    let mut lines: Vec[Line] = [];\n",
                    "    let mut lines: Vec[Line] = [];\n    let id = id + {i};\n",
                )
            ],
            "type": [
                ("    zip: Int,\n", "    zip: Int,\n    floor{i}: Int,\n"),
                ("zip: 10000 + id}", "zip: 10000 + id,\nfloor{i}: 1,\n}"),
            ],
        },
    ),
    "large": Input(
        "compiler/liyanac",
        "tools/liyanac",
        "libs/parser/src/functions.liy",
        {
            "body": [('println_str(f"liyanac {COMPILER_VERSION}")', 'print_str("edit-{n}")')],
            "line": [
                (
                    "        let block = self.parse_block()?;\n",
                    "        let block = self.parse_block()?;\n"
                    '        let _ = f"{contract.requires_count}-{i}";\n',
                )
            ],
            "type": [
                ("struct NoMeasure {\n", "struct NoMeasure {\n    edit{i}: Int,\n"),
                *(
                    (f'help: "{help}', f'edit{{i}}: 1,\nhelp: "{help}')
                    for help in [
                        "put the recursion into",
                        "write the clause at the methods",
                        "remove the clause; the compiler",
                        'remove the clause",',
                    ]
                ),
            ],
        },
        body_file="tools/liyanac/src/main.liy",
    ),
}


def edit_number(edit: str, run: int) -> str:
    # The edits of one kind must differ from those of another one.
    return str(1000 * EDITS.index(edit) + run)


def edited(text: str, edits: list[tuple[str, str]], edit: str, run: int) -> str:
    number = edit_number(edit, run)

    def lines(line: str) -> str:
        times = range(1, run + 1) if "{i}" in line else [0]
        return "".join(line.replace("{i}", str(i)) for i in times).replace("{n}", number)

    for old, new in edits:
        if text.count(old) != 1:
            raise SystemExit(f"edit-builds: the program has {old!r} {text.count(old)} times")
        text = text.replace(old, "".join(map(lines, new.splitlines(keepends=True))))
    return text


def build(aic: str, program: Path, output: Path, options: list[str], cache: str,
          *, compiler_work: bool = False) -> dict:
    """The numbers of one build."""
    telemetry = output.parent / "telemetry.jsonl"
    telemetry.unlink(missing_ok=True)
    environment = {
        **os.environ,
        "TMPDIR": str(output.parent),
        **liyana_names.for_any_compiler({"BUILD_CACHE": cache, "TELEMETRY_PATH": str(telemetry)}),
    }
    if compiler_work:
        events = output.parent / "compiler-work.jsonl"
        events.unlink(missing_ok=True)
        environment |= liyana_names.for_any_compiler({"COMPILER_WORK_PATH": str(events)})
    log = output.parent / "log.txt"
    command = [aic, "build", str(program), "-o", str(output), *options]
    with log.open("wb") as file:
        started = time.monotonic()
        process = subprocess.Popen(command, env=environment, stdout=file, stderr=file)
        # The numbers are for `liyana` and all programs that it started.
        _, status, usage = os.wait4(process.pid, 0)
        seconds = time.monotonic() - started
    process.returncode = os.waitstatus_to_exitcode(status)
    if process.returncode != 0:
        raise SystemExit(f"edit-builds: {command} failed\n{log.read_text()[-2000:]}")
    run: dict = {"seconds": seconds, "processor": usage.ru_utime + usage.ru_stime}
    # macOS counts bytes, and Linux 1,024 of them.
    run["memory_mb"] = usage.ru_maxrss / (1 << 20 if sys.platform == "darwin" else 1 << 10)
    steps = dict.fromkeys(STEPS, 0.0)
    for line in telemetry.read_text().splitlines():
        event = json.loads(line)
        if event["kind"] != "phase":
            continue
        step = "frontend" if event["command"] == "frontend" else event["phase"]
        if step in steps:
            steps[step] += event["duration_ms"] / 1000
        if "objects" in event["attrs"]:
            run["objects"] = event["attrs"]["objects"]
            run["new"] = run["objects"] - event["attrs"]["objects_from_cache"]
    if compiler_work:
        run["compiler_work"] = work.read(events)
    return {**run, "steps": steps}


def size_of(folder: Path) -> float:
    files = [file for file in folder.rglob("*") if file.is_file()]
    return sum(file.stat().st_size for file in files) / (1 << 20)


def macos_debug_content(program: Path) -> list[str]:
    # A Mach-O debug map includes temporary object paths and mtimes. Compare code
    # and DWARF as in tests/build_cache_tests.rs, plus the data and string literals.
    commands = [
        ["otool", "-t", program.name],
        ["otool", "-s", "__TEXT", "__cstring", program.name],
        ["otool", "-s", "__TEXT", "__const", program.name],
        ["otool", "-s", "__DATA_CONST", "__const", program.name],
        ["otool", "-s", "__DATA", "__data", program.name],
        ["dwarfdump", "--debug-info", "--debug-line", program.name + ".dSYM"],
    ]
    digests = []
    for command in commands:
        # A large program produces hundreds of MB of text. Keep only its digest.
        digest = hashlib.sha256()
        with subprocess.Popen(command, cwd=program.parent, stdout=subprocess.PIPE) as process:
            for chunk in iter(lambda: process.stdout.read(1 << 20), b""):
                digest.update(chunk)
            if process.wait() != 0:
                raise SystemExit(f"edit-builds: failed to compare {program} with {command}")
        digests.append(digest.hexdigest())
    return digests


def is_clean(aic: str, program: Path, output: Path, options: list[str]) -> bool:
    """Whether a build without the cache gives the program that is at `output`."""
    # The signature of a program for macOS has its name.
    clean = output.parent / "clean" / output.name
    clean.parent.mkdir(exist_ok=True)
    build(aic, program, clean, options, "off")
    if sys.platform == "darwin" and "--debug-info" in options:
        return macos_debug_content(clean) == macos_debug_content(output)
    return clean.read_bytes() == output.read_bytes()


def apply_edit(source: Input, files: dict[Path, str], copy: Path, edit: str, run: int) -> None:
    # Start every trial from the same sources, even with a user-specified edit order.
    name = source.body_file if edit == "body" and source.body_file else source.file
    for file, original in files.items():
        text = original
        if file == copy / name:
            text = edited(original, source.edits.get(edit, []), edit, run)
        file.write_text(text, encoding="utf-8")


def verify_marker(output: Path, number: int, run: dict) -> None:
    expected = "edit-" + edit_number("body", number)
    result = subprocess.run([output, "--version"], capture_output=True, timeout=20)
    if (result.returncode, result.stdout, result.stderr) != (0, expected.encode(), b""):
        raise SystemExit(f"edit-builds: expected {expected!r} after body edit, got {result}")
    if run["new"] == 0:
        raise SystemExit(f"edit-builds: changed marker {expected!r} used only cached objects")
    run["marker"] = expected


def measure(aic: str, name: str, profile: str, options: argparse.Namespace) -> list[dict]:
    source = INPUTS[name]
    flags = PROFILES[profile]
    rows = []
    with tempfile.TemporaryDirectory(prefix="liyana-edit-builds.") as folder:
        scratch = Path(folder)
        copy = scratch / "source"
        shutil.copytree(examples.ROOT / source.folder, copy)
        files = {copy / source.file}
        if source.body_file:
            files.add(copy / source.body_file)
        originals = {file: file.read_text(encoding="utf-8") for file in files}
        cache = scratch / "cache"
        output = scratch / "program"
        build(aic, copy / source.target, output, flags, str(cache))
        for edit in options.edit:
            runs = []
            for number in range(1, options.runs + 1):
                apply_edit(source, originals, copy, edit, number)
                used = "off" if edit == "clean" else str(cache)
                run = build(aic, copy / source.target, output, flags, used,
                            compiler_work=options.compiler_work)
                if options.compare and not is_clean(aic, copy / source.target, output, flags):
                    raise SystemExit(f"edit-builds: {name}, {profile}, {edit}: not a clean build")
                if edit == "body" and source.body_file:
                    verify_marker(output, number, run)
                runs.append(run)
            row = {"input": name, "profile": profile, "edit": edit, "runs": runs}
            row["cache_mb"] = size_of(cache)
            print(text_of(row), flush=True)
            rows.append(row)
    return rows


def median(runs: list[dict], key: str) -> float:
    return statistics.median(run[key] for run in runs)


def text_of(row: dict) -> str:
    runs = row["runs"]
    seconds = [run["seconds"] for run in runs]
    steps = [
        f"{step} {value:.2f}"
        for step in STEPS
        if (value := statistics.median(run["steps"][step] for run in runs)) >= 0.005
    ]
    if "compiler_work" in runs[0]:
        phases = [run["compiler_work"]["phases"] for run in runs]
        # Report only observed phases. Each run in the JSON preserves missing samples.
        for name in sorted(set.union(*(set(row) for row in phases))):
            observed = [row[name] for row in phases if row.get(name) is not None]
            if observed:
                cpu = [row["self_cpu_ns"] for row in observed]
                cpu_ms = "n/a" if None in cpu else f"{statistics.median(cpu) / 1e6:.3f}"
                elapsed_ms = median(observed, "self_ns") / 1e6
                steps.append(f"{name} self {elapsed_ms:.3f} ms, CPU {cpu_ms} ms "
                             f"({len(observed)}/{len(runs)})")
        counts = [run["compiler_work"]["counts"] for run in runs]
        for name in sorted(set.intersection(*(set(row) for row in counts))):
            steps.append(f"{name} {median(counts, name):g}")
    return (
        f"{row['input']:5} {row['profile']:10} {row['edit']:9} "
        f"{statistics.median(seconds):6.2f} s ({min(seconds):.2f} to {max(seconds):.2f}), "
        f"processor {median(runs, 'processor'):6.2f} s, "
        f"new {median(runs, 'new'):.0f} of {median(runs, 'objects'):.0f}, "
        f"memory {median(runs, 'memory_mb'):.0f} MB, cache {row['cache_mb']:.0f} MB: "
        + ", ".join(steps)
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--liyana", "--aic", dest="aic", help="use this compiler instead of building one"
    )
    parser.add_argument("--input", action="append", choices=INPUTS)
    parser.add_argument("--profile", action="append", choices=PROFILES)
    parser.add_argument("--edit", action="append", choices=EDITS)
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--compiler-work", action="store_true", help="record exclusive work by phase")
    parser.add_argument("--compare", action="store_true", help="compare with clean builds")
    parser.add_argument("--json", type=Path, help="write all runs to this file")
    options = parser.parse_args()
    options.edit = options.edit or EDITS
    aic = examples.compiler(options)
    rows = []
    for name in options.input or INPUTS:
        for profile in options.profile or PROFILES:
            rows += measure(aic, name, profile, options)
    if options.json:
        options.json.write_text(json.dumps(rows, indent=1) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
