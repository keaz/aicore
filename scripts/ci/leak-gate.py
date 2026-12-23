#!/usr/bin/env python3
"""Leak gate: runs every example program under `aic run --check-leaks`.

The gate takes every `examples/**/*.aic` file that has a `main` function. A
program passes when it finishes and the runtime reports no live heap block and
no open resource handle. It fails when it leaks, and also when the runtime
detects a double release, a use of a released block or a write to one.

`AIC_LEAK_STATS=1` makes the runtime print a `memory_usage` record when a
program finishes. A program without that record was not checked. It must then
be listed in NOT_CHECKED or in `example-check-failures.txt`, so that no example
drops out of the gate unseen.

A program that passes runs once more without `--check-leaks`, and its output
and exit code must be the same. The checked run fills a released block with a
pattern, so this finds a plain read of such a block, which the runtime cannot
see. Programs in NOT_COMPARED print something else in each run.

Entries that no longer apply fail the gate too: remove them.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import itertools
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TIMEOUT_SECONDS = 60

# Programs that may leak, each with the reason. Every value has an owner that
# releases it, so nothing belongs here: fix the leak instead.
LEAK_ALLOWLIST: dict[str, str] = {}

# Examples that do not pass `aic check`, on purpose.
CHECK_FAILURES = ROOT / "scripts/ci/example-check-failures.txt"

STOPS = "stops with a panic, on purpose"

# Other programs that do not run to their end.
NOT_CHECKED = {
    "examples/contracts_abs_fail.aic": STOPS,
    "examples/core/integer_division_by_zero.aic": STOPS,
    "examples/core/integer_overflow_trap.aic": STOPS,
    "examples/core/repeated_contract_clause_violation.aic": STOPS,
    "examples/e4/contracts_all_returns.aic": STOPS,
    "examples/e4/non_empty_string_ctor.aic": STOPS,
    "examples/e5/panic_line_map.aic": STOPS,
    "examples/verify/method_contract_violation.aic": STOPS,
    "examples/pkg/ffi_zlib.aic": "needs zlib on the linker command line",
}

# Programs that would only run into the timeout.
SKIPPED = {
    "examples/io/signal_shutdown.aic": "waits for a signal",
}

# Programs whose output differs between two runs, each with the reason.
NOT_COMPARED = {
    "examples/e6/std_docs_walkthrough.aic": "prints the current time",
}

MAIN = re.compile(r"^\s*(pub\s+)?(async\s+)?fn\s+main\b", re.MULTILINE)
MEMORY_ERROR = re.compile(r'^.*"memory_error_detected".*$', re.MULTILINE)
LEAK = re.compile(r'^.*"(?:memory_leak|open_handle)_detected".*$', re.MULTILINE)
USAGE = '"code":"memory_usage"'


def find_programs() -> list[str]:
    files = sorted((ROOT / "examples").rglob("*.aic"))
    return [
        file.relative_to(ROOT).as_posix()
        for file in files
        if MAIN.search(file.read_text(encoding="utf-8"))
    ]


def build_compiler() -> str:
    command = ["cargo", "build", "--locked", "--bin", "aic", "--message-format=json"]
    result = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, text=True)
    if result.returncode != 0:
        raise SystemExit("leak-gate: cargo build failed")
    for line in result.stdout.splitlines():
        message = json.loads(line)
        if message.get("reason") == "compiler-artifact" and message.get("executable"):
            return message["executable"]
    raise SystemExit("leak-gate: cargo did not report the path of `aic`")


def prepare_native_package(program: str, scratch: Path) -> Path | None:
    """Copies a package with C sources and compiles them next to the copy."""
    package = (ROOT / program).parent.parent
    sources = sorted((package / "native").glob("*.c"))
    if not (package / "aic.toml").is_file() or not sources:
        return None
    copy = scratch / package.name
    shutil.copytree(package, copy)
    for source in sources:
        native = copy / "native" / source.name
        subprocess.run(
            ["clang", "-O0", "-c", str(native), "-o", str(native.with_suffix(".o"))],
            check=True,
        )
    return copy


def run_aic(aic: str, target: str, *options: str) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(
        [aic, "run", target, *options],
        cwd=ROOT,
        env=dict(os.environ, AIC_LEAK_STATS="1"),
        stdin=subprocess.DEVNULL,
        capture_output=True,
        timeout=TIMEOUT_SECONDS,
    )


def first_difference(checked: bytes, normal: bytes) -> str:
    """The first line that differs between the two outputs."""
    pairs = itertools.zip_longest(checked.splitlines(), normal.splitlines())
    for number, (left, right) in enumerate(pairs, 1):
        if left != right:
            return f"line {number} is {left!r:.120} with --check-leaks and {right!r:.120} without"
    return "the line ends differ"


def run_program(aic: str, program: str) -> tuple[str, str, str]:
    """Returns the program, its status and the line that explains it."""
    with tempfile.TemporaryDirectory(prefix="aic-leak-gate.") as scratch:
        target = str(prepare_native_package(program, Path(scratch)) or program)
        try:
            result = run_aic(aic, target, "--check-leaks")
            stderr = result.stderr.decode("utf-8", "replace")
            is_compared = USAGE in stderr and program not in NOT_COMPARED
            normal = run_aic(aic, target) if is_compared else None
        except subprocess.TimeoutExpired:
            return program, "not checked", f"no result after {TIMEOUT_SECONDS} s"
    if error := MEMORY_ERROR.search(stderr):
        return program, "memory error", error.group(0)
    if leak := LEAK.search(stderr):
        return program, "leak", leak.group(0)
    if normal and normal.returncode != result.returncode:
        codes = f"{result.returncode} with --check-leaks and {normal.returncode} without"
        return program, "other output", f"the exit code is {codes}"
    if normal and normal.stdout != result.stdout:
        return program, "other output", first_difference(result.stdout, normal.stdout)
    if USAGE in stderr:
        return program, "clean", ""
    output = result.stdout.decode("utf-8", "replace") + stderr
    lines = [line for line in output.splitlines() if line.strip()]
    errors = [line for line in lines if "error" in line or "panic" in line]
    return program, "not checked", (errors or lines or ["no output"])[0][:300]


def read_check_failures() -> set[str]:
    lines = CHECK_FAILURES.read_text(encoding="utf-8").splitlines()
    return {line.split()[0] for line in lines if line.strip() and not line.startswith("#")}


def judge(program: str, status: str, detail: str, not_checked: set[str]) -> str | None:
    """Returns what is wrong with the result, or None."""
    if status == "clean":
        if program in LEAK_ALLOWLIST:
            return "no longer leaks: remove it from LEAK_ALLOWLIST"
        if program in NOT_CHECKED:
            return "now runs to its end: remove it from NOT_CHECKED"
        return None
    if status == "leak" and program in LEAK_ALLOWLIST:
        return None
    if status == "not checked" and program in not_checked:
        return None
    return f"{status}: {detail}"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("programs", nargs="*", help="check only these files")
    parser.add_argument("--aic", help="use this compiler instead of building one")
    parser.add_argument("--jobs", type=int, default=min(8, os.cpu_count() or 2))
    options = parser.parse_args()

    aic = str(Path(options.aic).resolve()) if options.aic else build_compiler()
    programs = options.programs or find_programs()
    missing = [
        name
        for name in [*LEAK_ALLOWLIST, *SKIPPED, *NOT_CHECKED, *NOT_COMPARED]
        if not (ROOT / name).is_file()
    ]
    failures = [f"{name}: listed in the leak gate, but the file is gone" for name in missing]

    not_checked = read_check_failures() | set(NOT_CHECKED)
    started = time.monotonic()
    counts: dict[str, int] = {}
    with concurrent.futures.ThreadPoolExecutor(max_workers=options.jobs) as pool:
        selected = [program for program in programs if program not in SKIPPED]
        for program, status, detail in pool.map(lambda name: run_program(aic, name), selected):
            counts[status] = counts.get(status, 0) + 1
            if problem := judge(program, status, detail, not_checked):
                failures.append(f"{program}: {problem}")
    elapsed = time.monotonic() - started

    summary = ", ".join(f"{count} {status}" for status, count in sorted(counts.items()))
    print(f"leak-gate: {len(selected)} programs in {elapsed:.0f} s: {summary}")
    for program, reason in LEAK_ALLOWLIST.items():
        if program in selected:
            print(f"leak-gate: allowed leak: {program} ({reason})")
    for failure in failures:
        print(f"leak-gate: FAILED {failure}", file=sys.stderr)
    if failures:
        print(
            "leak-gate: run one program with AIC_LEAK_TRACE=1 and --check-leaks to list its blocks",
            file=sys.stderr,
        )
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
