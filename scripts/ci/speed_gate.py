"""Compares the speed of a set of programs with a reviewed baseline.

`memory-speed.py` and `program-speed.py` are such gates. Each has a folder with
programs, a file with the baselines, and a file for the result. In the file with
the baselines, `outputs` has what each program prints, `baselines` the counts for
each kind of machine, and `targets` can have a most number of cycles, which
`--record` checks.

The last line and the file with the result always have one of these results:

- passed: each program printed what it should, and none is too slow. `memory-speed.py`
  allows a loss of exactly 20%, and `program-speed.py` does not.
- failed: a program is slower, prints something else or does not run, or a number
  is missing that this machine should have.
- skipped: nothing to compare with: another system, or no baseline for this one.
- unmeasured: the machine could have a baseline, but it does not count, or a tool
  is missing.

The last two are no error on the machine of a developer. With
LIYANA_REQUIRE_SPEED_VERDICT=1, as on GitHub for Linux, they are.

Seconds say little on a machine that does other work or saves power, also
seconds of processor time. So the gate counts, for each program that it built
with `--release`:

- Instructions. They are the same to half a percent whatever else runs. They
  show each step that a program did not make before.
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
from dataclasses import dataclass
from pathlib import Path
from typing import NamedTuple

import example_programs as examples
import liyana_names
from gate_report import REPORT_FORMAT, Result, about_this_run, failed

LOSS_LIMIT_PERCENT = 20

# `--accept` needs so many reports, and their counts may differ by so much.
FEWEST_REPORTS = 3
ALLOWED_SPREAD = 0.02

# They also find a line whose count is broken.
TIME_COUNTS = r"^[ \t]*(?P<count>\S*)[ \t]+{}$"
CACHEGRIND_COUNT = r"^==\d+== I\s+refs:(?P<count>.*)$"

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


def this_host() -> Host:
    if sys.platform == "darwin":
        command = ["sysctl", "-n", "machdep.cpu.brand_string"]
        result = subprocess.run(command, capture_output=True, text=True, check=True)
        metrics = {
            "instructions": TIME_COUNTS.format("instructions retired"),
            "cycles": TIME_COUNTS.format("cycles elapsed"),
        }
        name, rounds = result.stdout.strip(), (12, 80)
        # Some applications set this variable for all that they start. `malloc` then has
        # no zone for small blocks, and a program needs more instructions.
        counter = ("/usr/bin/env", "-u", "MallocNanoZone", "/usr/bin/time", "-l")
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


def run(
    host: Host,
    program: Path,
    expected: str,
    must_count: bool,
    folder: Path | None = None,
    memory: int | None = None,
) -> dict[str, int]:
    """Runs the program once and returns its counts. A wrong output is an error:
    a program that does something else has no useful count."""
    name = program.name
    try:
        result = examples.run_aic(
            *host.counter, str(program), scratch=program.parent, folder=folder, memory=memory
        )
    except examples.OutOfMemory:
        raise failed(f"{name} uses more than {memory:,} bytes") from None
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


@dataclass
class SpeedGate:
    name: str
    about: str
    programs: Path
    baselines: Path
    results: Path

    # The tools whose versions change the counts in a report.
    compilers = ("clang",)
    # Whether a loss of exactly LOSS_LIMIT_PERCENT passes.
    allows_the_limit = True
    # What else the counts of a commit depend on, next to the folder with the programs.
    inputs = ("Cargo.lock", "Cargo.toml", "src", "std", "scripts/ci/speed_gate.py")

    def most_allowed(self, baseline: int) -> int:
        """The highest count that passes. In whole numbers, so the limit is exact."""
        limit = baseline * (100 + LOSS_LIMIT_PERCENT)
        return limit // 100 if self.allows_the_limit else (limit - 1) // 100

    def all_inputs(self) -> list[str]:
        return [*self.inputs, self.programs.relative_to(examples.ROOT).as_posix()]

    def inputs_of(self, commit: str) -> str | None:
        """The trees and files of `commit` that its counts depend on, or nothing when the
        repository does not have the commit."""
        command = ["git", "ls-tree", "--full-tree", commit, "--", *self.all_inputs()]
        result = subprocess.run(command, cwd=examples.ROOT, capture_output=True, text=True)
        return result.stdout if result.returncode == 0 else None

    def sources(self) -> list[Path]:
        return liyana_names.sources(self.programs, "*")

    def names(self) -> set[str]:
        return {source.stem for source in self.sources()}

    def read_baselines(self) -> dict:
        """The file with the baselines. It must have an output for each program, and
        each baseline must have all counts."""
        file = self.baselines.name
        names = self.names()
        try:
            data = json.loads(self.baselines.read_text(encoding="utf-8"))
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

    def build(self, aic: str, source: Path, scratch: Path) -> Path:
        program = scratch / source.stem
        arguments = ("build", str(source), "--release", "-o", str(program))
        result = examples.run_aic(aic, *arguments, scratch=scratch)
        if result.returncode != 0:
            output = (result.stdout + result.stderr).decode("utf-8", "replace")
            raise failed(f"{source.name} does not compile:\n{output}")
        return program

    def compilers_of(self, report: dict) -> dict[str, str]:
        """The versions that the counts of a report depend on."""
        return {name: report["tools"][name] for name in self.compilers}

    def notes(
        self, host: Host, programs: dict[str, Path], outputs: dict[str, str], best: Counts, report: dict
    ) -> dict[str, str]:
        """More for the lines of the programs, which decides nothing."""
        return {}

    def judge(self, options: argparse.Namespace, report: dict) -> str:
        """Measures the programs and returns why they pass. Each other result is a
        `Result`. `report` gets the numbers as soon as they are complete."""
        data = self.read_baselines()
        host = this_host()
        report["machine"]["host"] = host.name
        if options.record and host.name.startswith("Linux "):
            raise failed("the baseline of Linux comes from GitHub, see --accept")
        baseline = data["baselines"].get(host.name)

        aic = examples.compiler(options)
        started = time.monotonic()
        with tempfile.TemporaryDirectory(prefix="liyana-speed.") as scratch:
            programs = {
                source.stem: self.build(aic, source, Path(scratch)) for source in self.sources()
            }
            if options.record or baseline is None:
                old: Counts = {}
                endless = {"instructions": float("inf"), "cycles": 0}
                limits: Counts = {name: endless for name in programs}
            else:
                old = baseline["programs"]
                limits = {
                    name: {metric: self.most_allowed(old[name][metric]) for metric in host.metrics}
                    for name in programs
                }
            # Without a baseline the fewest rounds are enough to show the numbers.
            most_rounds = host.most_rounds if options.record or old else host.fewest_rounds
            # Cachegrind always counts. macOS does not in most virtual machines, and
            # then the machine has no baseline.
            must_count = baseline is not None or host.name.startswith("Linux ")
            best, rounds = measure(host, programs, data["outputs"], limits, most_rounds, must_count)
            notes = self.notes(host, programs, data["outputs"], best, report)
        report["rounds"] = rounds
        report["programs"] = best

        seconds = time.monotonic() - started
        load = os.getloadavg()[0]
        print(f"{self.name}: {host.name}: {rounds} rounds in {seconds:.0f} s, load average {load:.0f}")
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
            print(line + notes.get(name, ""))

        compilers = self.compilers_of(report)
        if options.record:
            entry = data["baselines"].setdefault(host.name, {"targets": {}})
            for name, target in entry["targets"].items():
                if best[name]["cycles"] > target:
                    raise failed(f"{name} misses its target: {target}")
            entry.update({**compilers, "programs": best})
            self.write_baselines(data)
            raise Result("skipped", "--record writes a baseline and compares nothing")
        if baseline is None:
            raise Result("skipped", f"no baseline for {host.name}")
        # Another clang can change each count. The result still counts, and says so.
        if (was := baseline["clang"]) != (clang := compilers["clang"]):
            mismatch = [f"the baseline is from {was}, this is {clang}"]
        else:
            mismatch = []
        if losses:
            raise failed("\n".join(losses + mismatch))
        close = f"within {LOSS_LIMIT_PERCENT}% of the baseline"
        if not self.allows_the_limit:
            close = f"less than {LOSS_LIMIT_PERCENT}% slower than the baseline"
        return "; ".join([f"all {len(programs)} programs are {close}", *mismatch])

    def refuse_mixed_commits(self, commits: list[str]) -> None:
        """The counts of two commits belong together only when both have the same compiler,
        `std` and programs."""
        first, *others = dict.fromkeys(commits)
        if not others:
            return
        inputs = {commit: self.inputs_of(commit) for commit in (first, *others)}
        for commit, found in inputs.items():
            if found is None:
                raise failed(
                    f"the reports are from several commits, and commit {commit[:8]} is not in this"
                    " repository, so nothing shows that they measure the same"
                )
            if found != inputs[first]:
                raise failed(
                    f"the reports do not measure the same: {first[:8]} and {commit[:8]} differ in"
                    f" the programs or in one of {', '.join(self.inputs)}"
                )

    def write_baselines(self, data: dict) -> None:
        self.baselines.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
        print(f"{self.name}: wrote {self.baselines}")

    def accept(self, files: list[Path]) -> None:
        """Writes the baseline of Linux from reports of GitHub."""
        data = self.read_baselines()
        names = set(data["outputs"])
        reports = {}
        for file in files:
            try:
                report = json.loads(file.read_text(encoding="utf-8"))
                host, compilers = report["machine"]["host"], self.compilers_of(report)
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
        origins = [(it["machine"]["host"], self.compilers_of(it)) for it in reports.values()]
        if any(origin != origins[0] for origin in origins):
            names_of_compilers = " or ".join(self.compilers)
            raise failed(f"the reports are from different machines or versions of {names_of_compilers}")
        self.refuse_mixed_commits([it["revision"]["commit"] for it in reports.values()])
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
            **compilers,
            "runs": [f"{run} ({it['revision']['commit'][:8]})" for run, it in reports.items()],
            "programs": programs,
        }
        self.write_baselines(data)

    def main(self) -> int:
        parser = argparse.ArgumentParser(description=self.about)
        mode = parser.add_mutually_exclusive_group()
        mode.add_argument("--record", action="store_true", help="write the baseline of this processor")
        mode.add_argument(
            "--accept", nargs="+", type=Path, metavar="REPORT", help="write the baseline of Linux"
        )
        parser.add_argument(
            "--liyana", "--aic", dest="aic", help="use this compiler instead of building one"
        )
        options = parser.parse_args()
        if options.accept:
            try:
                self.accept(options.accept)
            except Result as result:
                print(f"{self.name}: no new baseline: {result}", file=sys.stderr)
                return 1
            return 0

        # The report of an older run must not pass for one of this run.
        self.results.parent.mkdir(parents=True, exist_ok=True)
        self.results.unlink(missing_ok=True)
        report = about_this_run()
        try:
            status, reason = "passed", self.judge(options, report)
        except Result as result:
            status, reason = result.status, str(result)
        except (Exception, SystemExit) as error:
            # Such as a compiler that does not build.
            status, reason = "failed", f"the gate stopped: {error!r}"
        required = liyana_names.setting("REQUIRE_SPEED_VERDICT") == "1"
        report.update({"status": status, "reason": reason, "required": required})
        self.results.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        judged = status in ("passed", "failed")
        if required and not judged:
            reason += "; LIYANA_REQUIRE_SPEED_VERDICT=1 needs a result"
        is_error = status == "failed" or (required and not judged)
        stream = sys.stderr if is_error else sys.stdout
        # In a file or a pipe, the numbers would come after the result.
        sys.stdout.flush()
        print(f"{self.name}: {status.upper()}: {reason}", file=stream, flush=True)
        return int(is_error)
