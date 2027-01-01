#!/usr/bin/env python3
"""Memory fuzz gate: random programs that move, share, borrow and change values.

Each program runs three times:

- `--count-every-copy --check-leaks`: the reference. It borrows nothing and
  hands nothing over at a last use, except values that hold a channel or a
  lock, so no mistake of the analysis can reach it.
- `--check-leaks`: the program with the analysis. Its output, with the order of
  the `drop` methods, must be the same.
- `--asan`: the same program with AddressSanitizer, which sees each use of a
  released block, also when the output is right.

In these builds the runtime does each read, write and count of a value, so that
it can check them. In a normal build, generated code does most of them itself. So
the first cases of some programs also run in normal builds, with `--release` and with
`--system-allocator`, and must print the same again. In the second one the system
overwrites released memory, so a late read changes the output. These are few cases,
because clang needs about a second for each of them with `--release`.

The compiler builds a program of 25 cases in many parts, so that a later build after a
small change is fast. Here nothing is built again, and the parts need about 50% more
processor time. So the nightly run has parts in one of five programs, and builds the
others as one (`--parts-every 5`).

The time of a build grows with the number of its cases, so more cases in one program
(`--batch`) save nothing and only bring each build nearer to the time limit. The result
says how near the slowest one came.

A failing program is printed and saved at once, so its seeds stay when the job reaches
its time limit. The search for the one case that fails comes after the last program.

`memory_programs.py` makes the programs. Every case in them depends only on its
seed. For a failure the gate prints the seed, the command that repeats it, and
a reduced program that still fails.

    memory-fuzz.py                               the cases of `make ci`
    memory-fuzz.py --panics calls                the same cases, which can panic
    memory-fuzz.py --first-seed 7 --count 1      one case
    memory-fuzz.py --count 10000 --batch 25 --normal-every 20 --parts-every 5
                                                 a part of the nightly run
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import time
from collections.abc import Iterator
from dataclasses import dataclass
from pathlib import Path

import example_programs as examples
from memory_programs import (
    MARKER,
    PANICS,
    PRELUDE,
    Case,
    indented,
    make_case,
    program,
    reductions,
    with_panics,
)

TIMEOUT_SECONDS = 120

# The cases of `make ci`. Among these are cases that find the two mistakes that
# "Keep the values of a match apart from what its guards do" corrected.
FIRST_SEED = 3000
COUNT = 200

# The failures for which the gate looks for the one case that fails.
MOST_SEARCHES = 10

REFERENCE = ("--check-leaks", "--count-every-copy")
CHECKED = ("--check-leaks",)
ADDRESS = ("--asan",)
NORMAL = [("--system-allocator",), ("--release",)]
NORMAL_CASES = 10

# Released memory gets a pattern, on macOS and with the C library of GNU.
OVERWRITE_RELEASED = {"MallocScribble": "1", "MALLOC_PERTURB_": "165"}

# The compiler then does not divide a large program.
ONE_PART = {"LIYANA_BUILD_PARTS": "1"}

# Clang itself stops at some large functions with AddressSanitizer and without
# optimization ("Incomplete scavenging after 2nd pass"). Such a program is built
# again with this flag. In a build without the sanitizer, this is a failure.
CLANG_CRASH = b"error in backend"
CLANG_RETRY_FLAG = "-O1"
# That build takes about four times as long.
CLANG_RETRY_TIMEOUT_SECONDS = 4 * TIMEOUT_SECONDS

RECORD = re.compile(
    r'^.*(?:"code":"(?:memory_error|memory_leak|open_handle)_detected"|ERROR: AddressSanitizer).*$',
    re.MULTILINE,
)

# The name of an error in such a line, or in a message of the compiler.
NAME = re.compile(r'error\[E\d+\]|"kind":"\w+"|"code":"\w+"|Liyana panic|AddressSanitizer: [\w-]+')

# The value of a `dyn` type can hide a `drop` method. A name for such a value
# borrows it or shares it, so `drop` can run earlier or later. The programs
# print these lines with a `~`, and only the set of them has to be the same.
UNORDERED = "~"


@dataclass(frozen=True)
class Problem:
    kind: str
    detail: str
    seed: int | None = None

    def signature(self) -> tuple[str, str]:
        """What stays the same when the program gets smaller."""
        name = NAME.search(self.detail) if self.kind != "output" else None
        return self.kind, name.group(0) if name else ""


@dataclass
class Run:
    code: int
    # The output of each case.
    cases: dict[str, list[str]]
    error: str = ""


class Runner:
    """Runs programs with one compiler."""

    def __init__(
        self,
        aic: str,
        runs: list[tuple[str, ...]],
        panics: str | None,
        env: dict[str, str] | None = None,
    ):
        self.aic = aic
        self.runs = runs
        self.panics = panics
        self.env = env or {}
        self.retried: set[str] = set()
        # Which part of its time limit each build needed, together with the run, and its flags.
        self.parts_of_limit: list[tuple[float, str]] = []

    def source(self, cases: list[Case], prelude: str = PRELUDE) -> str:
        source = program(cases, prelude)
        return with_panics(source, self.panics) if self.panics else source

    def run(self, source: str, flags: tuple[str, ...]) -> Run:
        with examples.scratch_folder("liyana-memory-fuzz.") as scratch:
            file = scratch / "case.liy"
            file.write_text(source, encoding="utf-8")
            env = {"ASAN_OPTIONS": "detect_leaks=0:abort_on_error=0"} | self.env
            if flags in NORMAL:
                env |= OVERWRITE_RELEASED
            timeout = TIMEOUT_SECONDS
            try:
                result = self.run_file(file, flags, env, timeout)
                if flags == ADDRESS and CLANG_CRASH in result.stderr:
                    self.retried.add(source)
                    timeout = CLANG_RETRY_TIMEOUT_SECONDS
                    env |= {
                        "LIYANA_CLANG": str(examples.ROOT / "scripts/ci/clang-with-last-flag.sh"),
                        "LIYANA_REAL_CLANG": os.environ.get("LIYANA_CLANG") or "clang",
                        "LIYANA_CLANG_LAST_FLAG": CLANG_RETRY_FLAG,
                    }
                    result = self.run_file(file, flags, env, timeout)
            except subprocess.TimeoutExpired:
                return Run(-1, {}, f"no result after {timeout} s")
        stdout = result.stdout.decode("utf-8", "replace")
        stderr = result.stderr.decode("utf-8", "replace")
        error = RECORD.search(stderr)
        run = Run(result.returncode, cases_of(stdout), error.group(0) if error else "")
        if run.code != 0 and not run.error:
            lines = (stdout + stderr).splitlines()
            errors = [line for line in lines if "error" in line or "panic" in line]
            run.error = (errors or lines[-1:] or ["no output"])[0][:300]
            run.error += f" (exit code {run.code})"
        return run

    def run_file(self, file: Path, flags: tuple[str, ...], env: dict[str, str], timeout: int):
        started = time.monotonic()
        try:
            return examples.run_aic(
                self.aic, "run", str(file), *flags,
                scratch=file.parent, timeout=timeout, env=env,
            )
        finally:
            part = (time.monotonic() - started) / timeout
            self.parts_of_limit.append((part, " ".join(flags)))

    def command(self, first_seed: int, count: int) -> str:
        """Runs these cases again, in one program."""
        words = [f"{name}={value}" for name, value in self.env.items()]
        words += [f"python3 scripts/ci/memory-fuzz.py --first-seed {first_seed} --count {count}"]
        if count > 1:
            words.append(f"--batch {count}")
        if self.panics:
            words.append(f"--panics {self.panics}")
        return " ".join(words)

    def judge(self, cases: list[Case], runs: list[tuple[str, ...]]) -> Problem | None:
        """The first problem with a program of these cases."""
        return next(self.problems(cases, PRELUDE, "", runs), None)

    def has(self, problem: Problem, cases: list[Case], prelude: str = PRELUDE) -> bool:
        """Whether a program of these cases has the same kind of problem."""
        runs = self.runs + NORMAL if len(cases) <= NORMAL_CASES else self.runs
        found = self.problems(cases, prelude, problem.kind, runs)
        return any(other.signature() == problem.signature() for other in found)

    def problems(
        self, cases: list[Case], prelude: str, kind: str, runs: list[tuple[str, ...]]
    ) -> Iterator[Problem]:
        """With a `kind`, leaves out the runs that cannot show such a problem."""
        source = self.source(cases, prelude)
        reference = None
        if kind in ("", "reference", "output"):
            reference = self.run(source, REFERENCE)
            if reference.error:
                yield Problem("reference", reference.error)
                return
        for flags in runs:
            name = " ".join(flags) or "a normal build"
            if kind not in ("", "output", name):
                continue
            run = self.run(source, flags)
            if run.error:
                yield Problem(name, run.error)
            elif reference and (problem := difference(reference, run, name)):
                yield problem


def cases_of(stdout: str) -> dict[str, list[str]]:
    """The lines of each case, with the unordered ones at the end."""
    found: dict[str, list[str]] = {}
    for part in stdout.split(MARKER)[1:]:
        seed, *lines = part.splitlines()
        ordered = [line for line in lines if not line.startswith(UNORDERED)]
        found[seed] = ordered + sorted(line for line in lines if line.startswith(UNORDERED))
    return found


def difference(reference: Run, run: Run, flags: str) -> Problem | None:
    for seed, expected in reference.cases.items():
        actual = run.cases.get(seed, [])
        if expected == actual:
            continue
        lines = zip(expected + ["the end"], actual + ["the end"])
        left, right = next((pair for pair in lines if pair[0] != pair[1]), ("the end", "more"))
        return Problem("output", f"{flags} prints {right!r} instead of {left!r}", int(seed))
    return None


def find_case(runner: Runner, cases: list[Case], problem: Problem) -> Case | None:
    """The case in a failing program that fails alone too."""
    if problem.seed is not None:
        case = next(case for case in cases if case.seed == problem.seed)
        if runner.has(problem, [case]):
            return case
    while len(cases) > 1:
        half = len(cases) // 2
        parts = [cases[:half], cases[half:]]
        cases = next((part for part in parts if runner.has(problem, part)), [])
    return cases[0] if cases else None


def reduce(
    runner: Runner, case: Case, problem: Problem, jobs: int, seconds: float
) -> tuple[Case, str]:
    """Makes a failing case smaller while it still has the same kind of problem.
    Returns the prelude that it needs too."""
    end = time.monotonic() + seconds
    tested: set[str] = set()

    def fails(candidate: tuple[Case, str]) -> bool:
        if time.monotonic() > end:
            return False
        return runner.has(problem, [candidate[0]], candidate[1])

    def search(best: tuple[Case, str], smaller) -> tuple[Case, str]:
        """Takes the first smaller version that fails, until there is none."""
        position, is_first_round = 0, True
        while time.monotonic() < end:
            found = None
            fresh = []
            for index, candidate in enumerate(smaller(best)):
                text = candidate[0].text() + candidate[1]
                if index >= position and text not in tested:
                    fresh.append((index, candidate, text))
                if len(fresh) == jobs:
                    found = first_failing(fresh)
                    fresh = []
                    if found or time.monotonic() > end:
                        break
            found = found or (first_failing(fresh) if fresh else None)
            if found:
                position, best = found
                is_first_round = False
            elif position == 0 or is_first_round:
                break
            else:
                position, is_first_round = 0, True
        return best

    def first_failing(fresh) -> tuple[int, tuple[Case, str]] | None:
        tested.update(text for _, _, text in fresh)
        results = list(examples.map_parallel(fails, [item[1] for item in fresh], jobs))
        return next((item[:2] for item, failed in zip(fresh, results) if failed), None)

    def smaller_case(best: tuple[Case, str]) -> Iterator[tuple[Case, str]]:
        functions = best[0].functions
        for index, node in enumerate(functions):
            yield Case(case.seed, functions[:index] + functions[index + 1 :]), best[1]
            for smaller in reductions(node):
                yield Case(case.seed, functions[:index] + [smaller] + functions[index + 1 :]), best[1]

    def smaller_prelude(best: tuple[Case, str]) -> Iterator[tuple[Case, str]]:
        items = best[1].split("\n\n")
        size = len(items)
        while size:
            for start in range(1, len(items), size):
                yield best[0], "\n\n".join(items[:start] + items[start + size :])
            size //= 2

    return search(search((case, PRELUDE), smaller_case), smaller_prelude)


def save(runner: Runner, name: str, cases: list[Case], prelude: str, output: Path) -> Path:
    output.mkdir(parents=True, exist_ok=True)
    file = output / (f"{name}-{runner.panics}.liy" if runner.panics else f"{name}.liy")
    file.write_text(indented(runner.source(cases, prelude)), encoding="utf-8")
    return file


def announce(runner: Runner, cases: list[Case], problem: Problem, output: Path | None) -> str:
    """What must stay when the job ends early: the seeds, the command and the whole program."""
    lines = [
        f"FAILED {problem.kind}: {problem.detail}",
        f"seeds {cases[0].seed} to {cases[-1].seed}; repeat them with:",
        f"    {runner.command(cases[0].seed, len(cases))}",
    ]
    if output:
        file = save(runner, f"program-{cases[0].seed}", cases, PRELUDE, output)
        lines.append(f"saved as {file}")
    return "\n".join(lines)


def explain(runner: Runner, cases: list[Case], problem: Problem, options, number: int) -> str:
    """The report of a failure: seed, command, and the reduced program."""
    # With many failures, look only into the first ones.
    case = find_case(runner, cases, problem) if number < MOST_SEARCHES else None
    seeds = [case.seed] if case else [cases[0].seed, len(cases)]
    count = 1 if case else len(cases)
    lines = [
        f"FAILED {problem.kind}: {problem.detail}",
        f"seed {seeds[0]}; repeat it with:",
        f"    {runner.command(seeds[0], count)}",
    ]
    prelude = PRELUDE
    if case and number < options.reduce:
        case, prelude = reduce(runner, case, problem, options.jobs, options.reduce_seconds)
        lines.append(f"reduced program ({problem.kind}):")
        lines.append(indented(runner.source([case], prelude)))
    if options.output:
        name = f"seed-{seeds[0]}"
        file = save(runner, name, [case] if case else cases, prelude, options.output)
        lines.append(f"saved as {file}")
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--first-seed", type=int, default=FIRST_SEED)
    parser.add_argument("--count", type=int, default=COUNT, help="number of cases")
    parser.add_argument("--batch", type=int, default=25, help="cases in one program")
    parser.add_argument("--panics", choices=PANICS, help="let the cases panic there")
    parser.add_argument("--minutes", type=float, help="start no new program after this time")
    parser.add_argument("--no-asan", action="store_true", help="leave the run with --asan out")
    parser.add_argument(
        "--normal-every", type=int, default=2, help="one of so many programs has normal builds"
    )
    parser.add_argument(
        "--parts-every",
        type=int,
        default=1,
        help="the compiler may divide one of so many programs into parts",
    )
    parser.add_argument("--reduce", type=int, default=2, help="number of failures to reduce")
    parser.add_argument("--reduce-seconds", type=float, default=180)
    parser.add_argument("--output", type=Path, help="save the failing programs here")
    examples.add_common_options(parser)
    options = parser.parse_args()

    runs = [CHECKED] if options.no_asan else [CHECKED, ADDRESS]
    aic = examples.compiler(options)
    divides = Runner(aic, runs, options.panics)
    builds_as_one = Runner(aic, runs, options.panics, ONE_PART)
    started = time.monotonic()
    end = started + options.minutes * 60 if options.minutes else float("inf")
    last = options.first_seed + options.count
    failures: list[tuple[Runner, list[Case], Problem]] = []
    done = 0

    def run_batch(first: int) -> tuple[int, Runner, list[Case], Problem | None]:
        number = (first - options.first_seed) // options.batch
        runner = divides if number % options.parts_every == 0 else builds_as_one
        if time.monotonic() > end:
            return 0, runner, [], None
        cases = [make_case(seed) for seed in range(first, min(first + options.batch, last))]
        count = len(cases)
        problem = runner.judge(cases, runner.runs)
        if not problem and number % options.normal_every == 0:
            cases = cases[:NORMAL_CASES]
            problem = runner.judge(cases, NORMAL)
        return count, runner, cases, problem

    firsts = range(options.first_seed, last, options.batch)
    for count, runner, cases, problem in examples.map_parallel(run_batch, firsts, options.jobs):
        done += count
        if problem:
            failures.append((runner, cases, problem))
            text = announce(runner, cases, problem, options.output)
            print(f"memory-fuzz: {text}", file=sys.stderr, flush=True)
    seconds = time.monotonic() - started
    panics = f" with panics in {options.panics}" if options.panics else ""
    print(
        f"memory-fuzz: {done} cases{panics} from seed {options.first_seed} in {seconds:.0f} s: "
        f"{len(failures)} of {-(-done // options.batch)} programs failed"
    )
    if parts := divides.parts_of_limit + builds_as_one.parts_of_limit:
        part, flags = max(parts)
        slowest = f"the slowest of {len(parts)} builds ({flags})"
        print(f"memory-fuzz: {slowest} needed {part:.0%} of its time limit")
    if retried := len(divides.retried | builds_as_one.retried):
        print(f"memory-fuzz: clang stopped at {retried} programs, built with {CLANG_RETRY_FLAG}")
    for number, (runner, cases, problem) in enumerate(failures):
        print(f"memory-fuzz: {explain(runner, cases, problem, options, number)}", file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
