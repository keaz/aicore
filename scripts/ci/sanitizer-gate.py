#!/usr/bin/env python3
"""Sanitizer gate: runs the example programs with AddressSanitizer or
ThreadSanitizer, which check both the generated code and the runtime.

    sanitizer-gate.py address    every example
    sanitizer-gate.py thread     every example that can start a thread

A program passes when it ends as usual and the sanitizer reports nothing. For any
other program, the gate prints the first report as a whole, because a race can be one
that the next run does not show, or one that only another system finds.

AddressSanitizer sees each read and write of a released block, also in the plain
loads of generated code, and accesses outside of a block. Leaks are the job of
`leak-gate.py`.

ThreadSanitizer sees two threads that use the same memory without a lock or an
atomic step between them, also when nothing went wrong in this run. It cannot
see atomic steps in a wrong order.
"""

from __future__ import annotations

import argparse
import glob
import re
import shutil
import subprocess
import sys
import time

import example_programs as examples

# What starts threads: tasks, and the workers behind sockets, TLS and async I/O.
USES_THREADS = re.compile(
    r"\basync\b|\bawait\b|\bimport\s+std\.(concurrent|http|http_server|net|pool|tls)\b"
)

REPORT = re.compile(r"^.*(?:ERROR|WARNING|FATAL): (?:Address|Thread)Sanitizer.*$", re.MULTILINE)
# The compiler refused the program, or it stopped with a panic.
STOPPED = re.compile(r"^.*(?:\berror(?:\[E\d+\])?:|AICore panic\b).*$", re.MULTILINE)
SUMMARY = re.compile(r"^SUMMARY: .*$", re.MULTILINE)

MODES = {
    "address": ("--asan", "ASAN_OPTIONS", "detect_leaks=0:abort_on_error=0"),
    "thread": ("--tsan", "TSAN_OPTIONS", "halt_on_error=1:abort_on_error=0:exitcode=66"),
}

# A report has about 40 lines. One with deep stacks can have several hundred.
MAX_REPORT_LINES = 150


def symbolizer_option() -> str:
    """The option that gives the stacks of a report names in place of addresses.

    A sanitizer looks for `llvm-symbolizer` in `PATH` only. Debian and Ubuntu have it
    in a folder of its own, or not at all.
    """
    if shutil.which("llvm-symbolizer"):
        return ""
    found = sorted(glob.glob("/usr/lib/llvm-*/bin/llvm-symbolizer"))
    return f":external_symbolizer_path={found[-1]}" if found else ":allow_addr2line=1"


def whole_report(stderr: str, start: int) -> str:
    """The report that begins at `start`, at most `MAX_REPORT_LINES` lines of it."""
    end = SUMMARY.search(stderr, start)
    lines = stderr[start : end.end() if end else len(stderr)].splitlines()
    if len(lines) > MAX_REPORT_LINES:
        left_out = len(lines) - MAX_REPORT_LINES
        lines = [*lines[: MAX_REPORT_LINES - 1], f"... {left_out} lines left out", lines[-1]]
    return "".join(f"\n    {line}" for line in lines)


def uses_threads(program: str) -> bool:
    return bool(USES_THREADS.search((examples.ROOT / program).read_text(encoding="utf-8")))


def run_program(aic: str, mode: str, program: str) -> tuple[str, str, str]:
    """Returns the program, its status and the lines that explain it."""
    flag, variable, options = MODES[mode]
    env = {variable: options + symbolizer_option()}
    with examples.example(program) as (target, scratch):
        try:
            result = examples.run_aic(aic, "run", target, flag, scratch=scratch, env=env)
        except subprocess.TimeoutExpired:
            return program, "stopped", f"no result after {examples.TIMEOUT_SECONDS} s"
    stderr = result.stderr.decode("utf-8", "replace")
    if found := REPORT.search(stderr):
        summary = (SUMMARY.search(stderr) or found).group(0)
        return program, "report", summary + whole_report(stderr, found.start())
    # Many examples end with a number of their own as the exit code.
    output = result.stdout.decode("utf-8", "replace") + stderr
    if result.returncode != 0 and (found := STOPPED.search(output)):
        return program, "stopped", found.group(0)[:300]
    return program, "clean", ""


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("mode", choices=sorted(MODES))
    parser.add_argument("programs", nargs="*", help="check only these files")
    examples.add_common_options(parser)
    options = parser.parse_args()

    aic = examples.compiler(options)
    may_stop = examples.read_check_failures() | set(examples.NOT_FINISHING)
    may_stop |= examples.PANICKING
    programs = options.programs
    if not programs:
        failing = examples.read_check_failures()
        programs = [name for name in examples.find_programs() if name not in failing]
        if options.mode == "thread":
            programs = [name for name in programs if uses_threads(name)]
    selected = [name for name in programs if name not in examples.SKIPPED]

    started = time.monotonic()
    counts: dict[str, int] = {}
    failures = []
    results = examples.map_parallel(
        lambda name: run_program(aic, options.mode, name), selected, options.jobs
    )
    for program, status, detail in results:
        counts[status] = counts.get(status, 0) + 1
        if status == "report" or (status == "stopped" and program not in may_stop):
            failures.append(f"{program}: {status}: {detail}")
    gate = f"{options.mode}-sanitizer-gate"
    hint = f"run one program again with `aic run PROGRAM {MODES[options.mode][0]}`"
    return examples.report(gate, counts, started, failures, hint)


if __name__ == "__main__":
    sys.exit(main())
