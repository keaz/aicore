#!/usr/bin/env python3
"""Measures the commands that analyze ownership and costs, and compares compilers.

    report-times.py                              this compiler, both programs, 5 runs
    report-times.py --liyana old=a/aic --liyana new=b/liyana    two compilers in turn
    report-times.py --input large --run full     only the full report of the large program
    report-times.py --run review --state edited    `liyana review` of the edited program
    report-times.py --phases                     how long each phase takes, and how often it runs
    report-times.py --json times.json            writes all runs to a file

Without `--run`, it measures `liyana check` and the two ownership reports. `context`, `query` and
`review` are the requests of an agent, and the first two ask for `--ownership`.

The small program is `benchmarks/speed/orders.liy`. The large one is the compiler that is
written in Liyana. The script changes copies of them. Each program is there with and without
a promise (`#[no_alloc]`), and `edited` changes a text in the body of a function before each
run, as an agent does it.

A folder `std` next to a compiler is its standard library. The compilers run one after the
other in each round, after a round that does not count. Another program at the same time makes
the times longer, and the processor time a little. The number of instructions changes least:
macOS counts them for each process.

The last column says whether all compilers wrote the same report.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from collections import defaultdict
from dataclasses import dataclass, field
from pathlib import Path

import example_programs as examples
import liyana_names

RUNS = {
    "check": ["check", "PROGRAM"],
    "short": ["check", "PROGRAM", "--report-ownership", "--json"],
    "full": ["check", "PROGRAM", "--report-ownership=full", "--json"],
    "context": [
        *["context", "--project", "PROGRAM", "--for", "function", "FUNCTION"],
        *["--ownership", "--json"],
    ],
    "query": ["query", "--project", "PROGRAM", "--name", "FUNCTION", "--ownership", "--json"],
    "review": ["review", "PROGRAM", "--base", "HEAD", "--json"],
}
REPORTS = ["check", "short", "full"]
PROGRAMS = ["plain", "promise"]
STATES = ["unchanged", "edited"]
PROMISE = "\n#[no_alloc]\nfn with_a_promise(n: Int) -> Int {\n    n\n}\n"
INSTRUCTIONS = re.compile(rb"(\d+)\s+instructions retired")
REVISION = re.compile(rb'"revision": "[0-9a-f]+"')


@dataclass
class Input:
    """A program, and a text in it that an edit changes to another one with a number."""

    folder: str
    target: str
    file: str
    text: str
    edited: str
    function: str


INPUTS = {
    "small": Input(
        "benchmarks/speed", "orders.liy", "orders.liy", 'city: "Colombo"', 'city: "Colombo {n}"', "order"
    ),
    "large": Input(
        "compiler/liyanac",
        "tools/liyanac",
        "tools/liyanac/src/main.liy",
        "`liyanac` does not have this command",
        "`liyanac` does not have this command {n}",
        "unknown_command",
    ),
}


@dataclass
class Compiler:
    name: str
    path: Path
    environment: dict[str, str] = field(default_factory=dict)

    @staticmethod
    def of(text: str) -> Compiler:
        name, _, path = text.rpartition("=")
        file = Path(path).resolve()
        std = file.parent / "std"
        settings = {"STD_ROOT": str(std)} if std.is_dir() else {}
        return Compiler(name or file.name, file, liyana_names.for_any_compiler(settings))


def measured(compiler: Compiler, arguments: list[str], events: Path | None = None) -> dict:
    """The numbers of one run."""
    environment = {**os.environ, **compiler.environment}
    if events:
        events.unlink(missing_ok=True)
        environment |= liyana_names.for_any_compiler({"TELEMETRY_PATH": str(events)})
    command = [str(compiler.path), *arguments]
    if sys.platform == "darwin":
        command = ["/usr/bin/time", "-l", *command]
    with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as errors:
        started = time.monotonic()
        process = subprocess.Popen(command, env=environment, stdout=output, stderr=errors)
        _, status, usage = os.wait4(process.pid, 0)
        seconds = time.monotonic() - started
        process.returncode = os.waitstatus_to_exitcode(status)
        output.seek(0)
        errors.seek(0)
        report, messages = output.read(), errors.read()
    # A review with findings, or with a check that has no answer, is a review too.
    if process.returncode != 0 and not (arguments[0] == "review" and process.returncode in (1, 3)):
        text = (report + messages)[-2000:].decode("utf-8", "replace")
        raise SystemExit(f"report-times: {command} failed\n{text}")
    counted = INSTRUCTIONS.search(messages)
    # The revision in an answer of `context` depends on the folder of `std`.
    report = REVISION.sub(b"", report)
    run = {
        "seconds": seconds,
        "processor": usage.ru_utime + usage.ru_stime,
        # macOS counts bytes, and Linux 1,024 of them.
        "memory_mb": usage.ru_maxrss / (1 << 20 if sys.platform == "darwin" else 1 << 10),
        "instructions": int(counted[1]) if counted else None,
        "report": hashlib.sha256(report).hexdigest(),
    }
    if events:
        run["phases"] = phases_in(events)
    return run


def phases_in(events: Path) -> dict[str, list[float]]:
    """The time of each phase in milliseconds, once for each time that it ran."""
    phases = defaultdict(list)
    for line in events.read_text(encoding="utf-8").splitlines():
        event = json.loads(line)
        if event["kind"] == "phase":
            phases[f"{event['command']}.{event['phase']}"].append(event["duration_ms"])
    return dict(phases)


def commit(folder: Path) -> None:
    """Makes the files in `folder` the base of a review."""
    options = ["user.name=t", "user.email=t@example.invalid", "commit.gpgsign=false"]
    options = [part for option in options for part in ("-c", option)]
    for command in [["init", "--quiet"], ["add", "."], ["commit", "--quiet", "-m", "base"]]:
        subprocess.run(["git", *options, *command], cwd=folder, check=True)


def measure(compilers: list[Compiler], name: str, options: argparse.Namespace) -> list[dict]:
    source = INPUTS[name]
    rows = []
    with tempfile.TemporaryDirectory(prefix="liyana-report-times.") as folder:
        scratch = Path(folder)
        copy = scratch / "source"
        if source.target == source.file:
            # A review needs a package.
            copy.mkdir()
            shutil.copy(examples.ROOT / source.folder / source.file, copy)
            manifest = f'[package]\nname = "{name}"\nmain = "{source.file}"\n'
            (copy / "liyana.toml").write_text(manifest, encoding="utf-8")
            target = str(copy)
        else:
            shutil.copytree(examples.ROOT / source.folder, copy)
            target = str(copy / source.target)
        file = copy / source.file
        original = file.read_text(encoding="utf-8")
        if original.count(source.text) != 1:
            raise SystemExit(f"report-times: {source.file} does not have {source.text!r} once")
        for program in options.program or PROGRAMS:
            text = original + (PROMISE if program == "promise" else "")
            file.write_text(text, encoding="utf-8")
            commit(copy)
            for state in options.state or STATES:
                for run in options.run or REPORTS:
                    runs = {compiler.name: [] for compiler in compilers}
                    for number in range(options.runs + 1):
                        new = source.edited.replace("{n}", str(number))
                        is_edited = state == "edited"
                        now = text.replace(source.text, new) if is_edited else text
                        file.write_text(now, encoding="utf-8")
                        for compiler in compilers:
                            names = {"PROGRAM": target, "FUNCTION": source.function}
                            arguments = [names.get(part, part) for part in RUNS[run]]
                            events = scratch / "events.jsonl" if options.phases else None
                            result = measured(compiler, arguments, events)
                            if number > 0:
                                runs[compiler.name].append(result)
                    row = {"input": name, "program": program, "state": state, "run": run}
                    row["compilers"] = runs
                    print(text_of(row), flush=True)
                    rows.append(row)
    return rows


def text_of(row: dict) -> str:
    reports = [[run["report"] for run in runs] for runs in row["compilers"].values()]
    same = "same" if all(it == reports[0] for it in reports) else "other report"
    lines = [f"{row['input']}, {row['program']}, {row['state']}, {row['run']}: {same}"]
    for name, runs in row["compilers"].items():

        def median(key: str) -> float:
            return statistics.median(run[key] for run in runs)

        seconds = [run["seconds"] for run in runs]
        processor = [run["processor"] for run in runs]
        line = (
            f"  {name:12} {median('seconds'):6.2f} s ({min(seconds):.2f} to {max(seconds):.2f}), "
            f"processor {median('processor'):6.2f} s ({min(processor):.2f} to "
            f"{max(processor):.2f}), memory {median('memory_mb'):4.0f} MB"
        )
        if runs[0]["instructions"]:
            line += f", {median('instructions') / 1e9:.2f} G instructions"
        lines.append(line)
        for phase in runs[0].get("phases", {}):
            times = [run["phases"].get(phase, []) for run in runs]
            total = statistics.median(sum(it) for it in times)
            lines.append(f"    {phase:26} {len(times[0])} times, {total:7.1f} ms")
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--liyana",
        "--aic",
        dest="aic",
        action="append",
        metavar="[NAME=]PATH",
        help="a compiler; without one, builds it",
    )
    parser.add_argument("--input", action="append", choices=INPUTS)
    parser.add_argument("--run", action="append", choices=RUNS)
    parser.add_argument("--program", action="append", choices=PROGRAMS)
    parser.add_argument("--state", action="append", choices=STATES)
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--phases", action="store_true", help="also show each phase")
    parser.add_argument("--json", type=Path, help="write all runs to this file")
    options = parser.parse_args()
    if options.aic:
        compilers = [Compiler.of(text) for text in options.aic]
    else:
        compilers = [Compiler.of(examples.compiler(argparse.Namespace(aic=None)))]
    if len({compiler.name for compiler in compilers}) < len(compilers):
        parser.error("give each compiler another name: --liyana old=PATH")
    rows = []
    for name in options.input or INPUTS:
        rows += measure(compilers, name, options)
    if options.json:
        options.json.write_text(json.dumps(rows, indent=1) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
