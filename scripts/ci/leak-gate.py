#!/usr/bin/env python3
"""Leak gate: runs every example program under `liyana run --check-leaks`.

The gate takes every source file in `examples` that has a `main` function. A
program passes when it finishes and the runtime reports no live heap block and
no open resource handle. It fails when it leaks, and also when the runtime
detects a double release, a use of a released block or a write to one.

`LIYANA_LEAK_STATS=1` makes the runtime print a `memory_usage` record when a
program finishes. A program without that record was not checked. It must then
be listed in NOT_FINISHING or in `example-check-failures.txt`, so that no
example drops out of the gate unseen.

A program that passes runs twice more, and its output and exit code must be the
same each time:

- Without `--check-leaks`. The checked run fills a released block with a
  pattern, so this finds a plain read of such a block, which the runtime cannot
  see.
- With `--count-every-copy`, also without leaks. This build borrows nothing and
  hands nothing over, except values that hold a channel or a lock, so it is
  right even where the analysis is wrong. The output has the order in which
  `drop` methods run.

Programs in NOT_COMPARED print something else in each run. Programs in
SHOWS_COUNTS print something that depends on the number of owners, which the
reference build changes.

Entries that no longer apply fail the gate too: remove them.
"""

from __future__ import annotations

import argparse
import itertools
import re
import subprocess
import sys
import time

import example_programs as examples

# Programs that may leak, each with the reason. Every value has an owner that
# releases it, so nothing belongs here: fix the leak instead.
LEAK_ALLOWLIST: dict[str, str] = {}

# Programs whose output differs between two runs, each with the reason.
NOT_COMPARED = {
    "examples/e6/std_docs_walkthrough.aic": "prints the current time",
}

# Programs that print something else in the reference build although the normal
# build is right, each with the reason.
SHOWS_COUNTS = {
    "examples/core/empty_place_after_panic.aic": (
        "a call takes the only copy out of a place, so a panic in it leaves the place empty"
    ),
    "examples/core/take_from_vec.aic": "a vector gives its room back only when it has one owner",
}

MEMORY_ERROR = re.compile(r'^.*"memory_error_detected".*$', re.MULTILINE)
LEAK = re.compile(r'^.*"(?:memory_leak|open_handle)_detected".*$', re.MULTILINE)
USAGE = '"code":"memory_usage"'

Run = subprocess.CompletedProcess[bytes]


def difference(checked: Run, other: Run, how: str) -> str:
    """What differs between two runs, or nothing."""
    if checked.returncode != other.returncode:
        codes = f"{checked.returncode} with --check-leaks and {other.returncode} {how}"
        return f"the exit code is {codes}"
    if checked.stdout == other.stdout:
        return ""
    pairs = itertools.zip_longest(checked.stdout.splitlines(), other.stdout.splitlines())
    for number, (left, right) in enumerate(pairs, 1):
        if left != right:
            return f"line {number} is {left!r:.120} with --check-leaks and {right!r:.120} {how}"
    return f"the line ends differ {how}"


def memory_problem(stderr: str) -> tuple[str, str] | None:
    if error := MEMORY_ERROR.search(stderr):
        return "memory error", error.group(0)
    if leak := LEAK.search(stderr):
        return "leak", leak.group(0)
    return None


def run_program(aic: str, program: str) -> tuple[str, str, str]:
    """Returns the program, its status and the line that explains it."""
    with examples.example(program) as (target, scratch):

        def run(*options: str) -> Run:
            env = {"LIYANA_LEAK_STATS": "1"}
            return examples.run_aic(aic, "run", target, *options, scratch=scratch, env=env)

        try:
            result = run("--check-leaks")
            stderr = result.stderr.decode("utf-8", "replace")
            if problem := memory_problem(stderr):
                return program, *problem
            if USAGE not in stderr:
                output = result.stdout.decode("utf-8", "replace") + stderr
                lines = [line for line in output.splitlines() if line.strip()]
                errors = [line for line in lines if "error" in line or "panic" in line]
                return program, "not checked", (errors or lines or ["no output"])[0][:300]
            counted = run("--check-leaks", "--count-every-copy")
            if problem := memory_problem(counted.stderr.decode("utf-8", "replace")):
                return program, problem[0], f"with --count-every-copy: {problem[1]}"
            if program not in NOT_COMPARED:
                found = difference(result, run(), "without it")
                if not found and program not in SHOWS_COUNTS:
                    found = difference(result, counted, "with --count-every-copy")
                if found:
                    return program, "other output", found
        except subprocess.TimeoutExpired:
            return program, "not checked", f"no result after {examples.TIMEOUT_SECONDS} s"
    return program, "clean", ""


def judge(program: str, status: str, detail: str, not_checked: set[str]) -> str | None:
    """Returns what is wrong with the result, or None."""
    if status == "clean":
        if program in LEAK_ALLOWLIST:
            return "no longer leaks: remove it from LEAK_ALLOWLIST"
        if program in examples.NOT_FINISHING:
            return "now runs to its end: remove it from NOT_FINISHING"
        return None
    if status == "leak" and program in LEAK_ALLOWLIST:
        return None
    if status == "not checked" and program in not_checked:
        return None
    return f"{status}: {detail}"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("programs", nargs="*", help="check only these files")
    examples.add_common_options(parser)
    options = parser.parse_args()

    aic = examples.compiler(options)
    programs = [name for name in options.programs or examples.find_programs()]
    selected = [name for name in programs if name not in examples.SKIPPED]
    failures = examples.missing_files(
        "leak",
        LEAK_ALLOWLIST,
        NOT_COMPARED,
        SHOWS_COUNTS,
        examples.SKIPPED,
        examples.NOT_FINISHING,
        examples.PANICKING,
    )
    not_checked = examples.read_check_failures() | set(examples.NOT_FINISHING)
    started = time.monotonic()
    counts: dict[str, int] = {}
    results = examples.map_parallel(lambda name: run_program(aic, name), selected, options.jobs)
    for program, status, detail in results:
        counts[status] = counts.get(status, 0) + 1
        if problem := judge(program, status, detail, not_checked):
            failures.append(f"{program}: {problem}")
        elif program in LEAK_ALLOWLIST:
            print(f"leak-gate: allowed leak: {program} ({LEAK_ALLOWLIST[program]})")
    hint = "run one program with LIYANA_LEAK_TRACE=1 and --check-leaks to list its blocks"
    return examples.report("leak-gate", counts, started, failures, hint)


if __name__ == "__main__":
    sys.exit(main())
