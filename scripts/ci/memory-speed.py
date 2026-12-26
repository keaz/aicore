#!/usr/bin/env python3
"""Speed gate of the memory management: the programs of the steps 3.2, 3.8 and
3.9 must not get more than 20% slower.

    memory-speed.py                  compare with the baseline of this machine
    memory-speed.py --record         write the baseline of this processor (macOS)
    memory-speed.py --accept REPORT...  write the baseline of Linux from reports of GitHub

`benchmarks/memory/speed/` has the programs. `benchmarks/memory/speed.json` has
what each one prints, the baselines, and the targets of the steps in cycles.
`--record` writes no baseline that misses a target.

The last line and `target/e8/memory-speed.json` always have one of these results:

- passed: each program printed what it should, and none is more than 20% slower.
- failed: a program is slower, prints something else or does not run, or a number
  is missing that this machine should have.
- skipped: nothing to compare with: another system, or no baseline for this one.
- unmeasured: the machine could have a baseline, but it does not count, or a tool
  is missing.

The last two are no error on the machine of a developer. With
AIC_REQUIRE_SPEED_VERDICT=1, as on GitHub for Linux, they are.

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

One wrong machine would spoil a baseline that many machines share. So `--accept`
takes only reports that this script wrote on GitHub, and a person reviews and
commits the result. docs/verification-quality/memory-gates.md has the commands.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import re
import shutil
import statistics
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

# `--accept` needs so many reports, and their counts may differ by so much.
FEWEST_REPORTS = 3
ALLOWED_SPREAD = 0.02
REPORT_FORMAT = 1

# They also find a line whose count is broken.
TIME_COUNTS = r"^[ \t]*(?P<count>\S*)[ \t]+{}$"
CACHEGRIND_COUNT = r"^==\d+== I\s+refs:(?P<count>.*)$"

# For each program, the limit or the best count of each metric.
Counts = dict[str, dict[str, float]]


class Result(Exception):
    """Ends the gate. The text is the reason."""

    def __init__(self, status: str, reason: str):
        super().__init__(reason)
        self.status = status


def failed(reason: str) -> Result:
    return Result("failed", reason)


class Host(NamedTuple):
    """How this machine counts."""

    name: str
    # The program that runs a program and prints its counts.
    counter: tuple[str, ...]
    # Where the output has each metric.
    metrics: dict[str, re.Pattern[str]]
    fewest_rounds: int
    most_rounds: int


def this_host() -> Host:
    if sys.platform == "darwin":
        command = ["sysctl", "-n", "machdep.cpu.brand_string"]
        result = subprocess.run(command, capture_output=True, text=True, check=True)
        metrics = {
            "instructions": TIME_COUNTS.format("instructions retired"),
            "cycles": TIME_COUNTS.format("cycles elapsed"),
        }
        name, counter, rounds = result.stdout.strip(), ("/usr/bin/time", "-l"), (12, 80)
    elif sys.platform == "linux":
        if not shutil.which("valgrind"):
            raise Result("unmeasured", "Linux needs `valgrind`")
        metrics = {"instructions": CACHEGRIND_COUNT}
        name, rounds = f"Linux {platform.machine()}", (1, 1)
        counter = ("valgrind", "--tool=cachegrind", "--cache-sim=no")
        counter += ("--cachegrind-out-file=/dev/null",)
    else:
        raise Result("skipped", f"{platform.system()} is not supported, only Linux and macOS")
    patterns = {metric: re.compile(text, re.MULTILINE) for metric, text in metrics.items()}
    return Host(name, counter, patterns, *rounds)


def first_line(*command: str) -> str | None:
    """What a tool says about its version, or nothing."""
    try:
        result = subprocess.run(command, cwd=examples.ROOT, capture_output=True, text=True)
    except OSError:
        return None
    lines = result.stdout.splitlines()
    return lines[0] if result.returncode == 0 and lines else None


def about_this_run() -> dict:
    """What a person needs to judge the numbers of a report."""
    commit = first_line("git", "rev-parse", "HEAD")
    run = None
    if os.environ.get("GITHUB_ACTIONS") == "true":
        server, repository, number, attempt = (
            os.environ.get(f"GITHUB_{name}")
            for name in ("SERVER_URL", "REPOSITORY", "RUN_ID", "RUN_ATTEMPT")
        )
        run = f"{server}/{repository}/actions/runs/{number}/attempts/{attempt}"
    return {
        "format": REPORT_FORMAT,
        "machine": {
            "system": platform.system(),
            "release": platform.release(),
            "processor": platform.machine(),
            "host": None,
        },
        "tools": {"clang": clang_version(), "valgrind": first_line("valgrind", "--version")},
        "revision": {
            "commit": commit,
            "changed_files": bool(first_line("git", "status", "--porcelain", "-uno")),
        },
        "run": run,
    }


def clang_version() -> str | None:
    return first_line(os.environ.get("AIC_CLANG") or "clang", "--version")


def read_baselines(names: set[str]) -> dict:
    """The file with the baselines. It must have an output for each program, and
    each baseline must have all counts."""
    file = BASELINES.name
    try:
        data = json.loads(BASELINES.read_text(encoding="utf-8"))
        outputs, baselines = data["outputs"], data["baselines"]
        for name, baseline in baselines.items():
            metrics = {"instructions"} | (set() if name.startswith("Linux ") else {"cycles"})
            if set(baseline["programs"]) != names:
                raise failed(f"{file}: the baseline of {name} has other programs")
            for program, counts in baseline["programs"].items():
                if set(counts) != metrics or not all(
                    isinstance(count, int) and count > 0 for count in counts.values()
                ):
                    raise failed(f"{file}: the baseline of {name} has wrong counts for {program}")
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as error:
        raise failed(f"{file} is broken: {error!r}") from error
    if set(outputs) != names:
        raise failed(f"{file} needs `outputs` for exactly these programs: {sorted(names)}")
    return data


def build(aic: str, scratch: Path) -> dict[str, Path]:
    programs = {}
    for source in sorted(PROGRAMS.glob("*.aic")):
        program = programs[source.stem] = scratch / source.stem
        arguments = ("build", str(source), "--release", "-o", str(program))
        result = examples.run_aic(aic, *arguments, scratch=scratch)
        if result.returncode != 0:
            output = (result.stdout + result.stderr).decode("utf-8", "replace")
            raise failed(f"{source.name} does not compile:\n{output}")
    return programs


def run(host: Host, program: Path, expected: str, must_count: bool) -> dict[str, int]:
    """Runs the program once and returns its counts. A wrong output is an error:
    a program that does something else has no useful count."""
    name = program.name
    try:
        result = examples.run_aic(*host.counter, str(program), scratch=program.parent)
    except subprocess.TimeoutExpired as error:
        raise failed(f"{name} did not end after {error.timeout:.0f} s") from error
    output = result.stderr.decode("utf-8", "replace")
    if result.returncode != 0:
        raise failed(f"{name} ended with {result.returncode}:\n{output}")
    printed = result.stdout.decode("utf-8", "replace")
    if printed != expected:
        raise failed(f"{name} printed {printed[:200]!r} instead of {expected!r}")
    counts = {}
    for metric, pattern in host.metrics.items():
        found = pattern.findall(output)
        if len(found) > 1 or (found and not re.fullmatch(r"\s*[\d,]+", found[0])):
            raise failed(f"{name}: the report has a broken number of {metric}:\n{output}")
        count = int(found[0].replace(",", "")) if found else 0
        if not count:
            if must_count:
                raise failed(f"{name}: the report has no {metric}:\n{output}")
            raise Result("unmeasured", f"no {metric} on this machine")
        counts[metric] = count
    return counts


def measure(
    host: Host,
    programs: dict[str, Path],
    outputs: dict[str, str],
    limits: Counts,
    most_rounds: int,
    must_count: bool,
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
            counts = run(host, programs[name], outputs[name], must_count)
            best[name] = {metric: min(best[name][metric], counts[metric]) for metric in best[name]}
        if rounds >= host.fewest_rounds and "cycles" in host.metrics:
            running = [
                name
                for name in running
                if best[name]["cycles"] > limits[name]["cycles"]
                and best[name]["instructions"] <= limits[name]["instructions"]
            ]
    return best, rounds


def judge(options: argparse.Namespace, report: dict) -> str:
    """Measures the programs and returns why they pass. Each other result is a
    `Result`. `report` gets the numbers as soon as they are complete."""
    data = read_baselines({source.stem for source in PROGRAMS.glob("*.aic")})
    host = this_host()
    report["machine"]["host"] = host.name
    if options.record and host.name.startswith("Linux "):
        raise failed("the baseline of Linux comes from GitHub, see --accept")
    baseline = data["baselines"].get(host.name)

    aic = examples.compiler(options)
    started = time.monotonic()
    with tempfile.TemporaryDirectory(prefix="aic-speed.") as scratch:
        programs = build(aic, Path(scratch))
        if options.record or baseline is None:
            old: Counts = {}
            endless = {"instructions": float("inf"), "cycles": 0}
            limits: Counts = {name: endless for name in programs}
        else:
            old = baseline["programs"]
            limits = {
                name: {metric: old[name][metric] * ALLOWED_LOSS for metric in host.metrics}
                for name in programs
            }
        # Without a baseline the fewest rounds are enough to show the numbers.
        most_rounds = host.most_rounds if options.record or old else host.fewest_rounds
        # Cachegrind always counts. macOS does not in most virtual machines, and
        # then the machine has no baseline.
        must_count = baseline is not None or host.name.startswith("Linux ")
        best, rounds = measure(host, programs, data["outputs"], limits, most_rounds, must_count)
    report["rounds"] = rounds
    report["programs"] = best

    seconds = time.monotonic() - started
    load = os.getloadavg()[0]
    print(f"memory-speed: {host.name}: {rounds} rounds in {seconds:.0f} s, load average {load:.0f}")
    losses = []
    for name in programs:
        line = f"  {name:15}"
        for metric in host.metrics:
            count = best[name][metric]
            line += f" {count / 1e6:8.1f} million {metric}"
            if old:
                change = f"{count / old[name][metric] - 1:+6.1%}"
                line += f" ({change})"
                if count > (limit := limits[name][metric]):
                    losses.append(
                        f"{name}: {count / 1e6:.1f} million {metric} ({change.strip()}),"
                        f" the limit is {limit / 1e6:.1f}"
                    )
        print(line)

    clang = report["tools"]["clang"]
    if options.record:
        entry = data["baselines"].setdefault(host.name, {"targets": {}})
        for name, target in entry["targets"].items():
            if best[name]["cycles"] > target:
                raise failed(f"{name} misses its target: {target}")
        entry.update({"clang": clang, "programs": best})
        write_baselines(data)
        raise Result("skipped", "--record writes a baseline and compares nothing")
    if baseline is None:
        raise Result("skipped", f"no baseline for {host.name}")
    if losses:
        if (was := baseline["clang"]) != clang:
            losses.append(f"the baseline is from {was}, this is {clang}")
        raise failed("\n".join(losses))
    return f"all {len(programs)} programs are within {ALLOWED_LOSS - 1:.0%} of the baseline"


def write_baselines(data: dict) -> None:
    BASELINES.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    print(f"memory-speed: wrote {BASELINES}")


def accept(files: list[Path]) -> None:
    """Writes the baseline of Linux from reports of GitHub."""
    names = {source.stem for source in PROGRAMS.glob("*.aic")}
    data = read_baselines(names)
    reports = {}
    for file in files:
        try:
            report = json.loads(file.read_text(encoding="utf-8"))
            host, clang = report["machine"]["host"], report["tools"]["clang"]
            if report["format"] != REPORT_FORMAT or not (host or "").startswith("Linux "):
                raise failed(f"{file}: no report of Linux in the form {REPORT_FORMAT}")
            if not report["run"] or report["revision"]["changed_files"]:
                raise failed(f"{file}: not from a run on GitHub without changes")
            # A report has the counts only when each program printed what it should.
            if set(report.get("programs", ())) != names:
                raise failed(f"{file}: no counts for all programs: {report['reason']}")
            for counts in report["programs"].values():
                if not isinstance(counts["instructions"], int) or counts["instructions"] <= 0:
                    raise failed(f"{file}: a count is no number")
        except (OSError, ValueError, KeyError, TypeError, AttributeError) as error:
            raise failed(f"{file} is no report: {error!r}") from error
        reports[report["run"]] = report
    if len(reports) < FEWEST_REPORTS:
        raise failed(f"{len(reports)} different runs, a baseline needs {FEWEST_REPORTS}")
    if len({(it["machine"]["host"], it["tools"]["clang"]) for it in reports.values()}) > 1:
        raise failed("the reports are from different machines or versions of clang")
    programs = {}
    for name in sorted(names):
        counts = [it["programs"][name]["instructions"] for it in reports.values()]
        spread = max(counts) / min(counts) - 1
        print(f"  {name:15} {min(counts):>13} to {max(counts):>13} instructions ({spread:.4%})")
        if spread > ALLOWED_SPREAD:
            raise failed(f"{name}: the counts differ by {spread:.1%}, use runs of one revision")
        programs[name] = {"instructions": statistics.median_low(counts)}
    data["baselines"][host] = {
        "targets": {},
        "clang": clang,
        "runs": [f"{run} ({it['revision']['commit'][:8]})" for run, it in reports.items()],
        "programs": programs,
    }
    write_baselines(data)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--record", action="store_true", help="write the baseline of this processor")
    mode.add_argument(
        "--accept", nargs="+", type=Path, metavar="REPORT", help="write the baseline of Linux"
    )
    parser.add_argument("--aic", help="use this compiler instead of building one")
    options = parser.parse_args()
    if options.accept:
        try:
            accept(options.accept)
        except Result as result:
            print(f"memory-speed: no new baseline: {result}", file=sys.stderr)
            return 1
        return 0

    # The report of an older run must not pass for one of this run.
    RESULTS.parent.mkdir(parents=True, exist_ok=True)
    RESULTS.unlink(missing_ok=True)
    report = about_this_run()
    try:
        status, reason = "passed", judge(options, report)
    except Result as result:
        status, reason = result.status, str(result)
    except (Exception, SystemExit) as error:
        # Such as a compiler that does not build.
        status, reason = "failed", f"the gate stopped: {error!r}"
    required = os.environ.get("AIC_REQUIRE_SPEED_VERDICT") == "1"
    report.update({"status": status, "reason": reason, "required": required})
    RESULTS.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    judged = status in ("passed", "failed")
    if required and not judged:
        reason += "; AIC_REQUIRE_SPEED_VERDICT=1 needs a result"
    is_error = status == "failed" or (required and not judged)
    stream = sys.stderr if is_error else sys.stdout
    # In a file or a pipe, the numbers would come after the result.
    sys.stdout.flush()
    print(f"memory-speed: {status.upper()}: {reason}", file=stream, flush=True)
    return int(is_error)


if __name__ == "__main__":
    sys.exit(main())
