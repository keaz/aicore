#!/usr/bin/env python3
"""Proof fuzz: random programs that look for a wrong proof.

`proof_programs.py` makes the programs. Their functions calculate, loop, index and change
values, and get many arguments, also the limits of the types. Each program is built with
`LIYANA_CHECK_PROOFS=1`, so it keeps the checks that the compiler proves. When one of them
fails, the program ends with "Liyana compiler error: a proof is wrong at ...".

The first program also runs with `LIYANA_CHECK_PROOFS=wrong`, which says that each place is
proved. It must end with this message. So the run also shows that it would find a fault.

With `--compare`, each program also runs in a normal build, which leaves out the overflow
checks of proved steps. It must print the same line, which also depends on each result and on the place of each panic.

For a failure, the run prints the seed and a reduced program that still fails.

    proof-fuzz.py                               the programs of `make ci`
    proof-fuzz.py --first-seed 7 --count 1      one program
    proof-fuzz.py --count 20000                 a long run
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import example_programs as examples
from proof_programs import program

WRONG_PROOF = "Liyana compiler error: a proof is wrong at "
HEAD = re.compile(r"^fn (f\d+)\(")
# A program with a mistake in a function gets checked again without it.
ATTEMPTS = 8


def functions_of(lines: list[str]) -> dict[int, tuple[int, int]]:
    """The first and the last line of each generated function, by each of its lines."""
    found = {}
    start = None
    for number, line in enumerate(lines, 1):
        if HEAD.match(line):
            start = number
        elif line == "}" and start is not None:
            found.update({it: (start, number) for it in range(start, number + 1)})
            start = None
    return found


def check(aic: str, file: Path, scratch: Path) -> dict:
    result = examples.run_aic(
        aic, "check", str(file), "--json", "--show-checks", scratch=scratch, timeout=120
    )
    return json.loads(result.stdout)


def errors_of(report: dict) -> list[dict]:
    return [it for it in report["diagnostics"] if it["severity"] == "error"]


def without_mistakes(aic: str, text: str, scratch: Path) -> tuple[str, dict]:
    """The program without the functions that the compiler rejects, and its report. Some
    always break a clause, or shift by 64."""
    file = scratch / "program.liy"
    for _ in range(ATTEMPTS):
        file.write_text(text, encoding="utf-8")
        report = check(aic, file, scratch)
        errors = errors_of(report)
        if not errors:
            return text, report
        lines = text.split("\n")
        functions = functions_of(lines)
        for error in errors:
            place = functions.get(error["spans"][0]["start_line"]) if error["spans"] else None
            if place is None:
                raise SystemExit(f"proof-fuzz: the generator is wrong: {error}")
            first, last = place
            name = HEAD.match(lines[first - 1]).group(1)
            lines[first - 1] = f"fn {name}(a: Int, b: Int, c: UInt8, v: Vec[Int]) -> Int {{"
            lines[first : last - 1] = ["    0", *[""] * (last - first - 2)]
        text = "\n".join(lines)
    raise SystemExit("proof-fuzz: a program still has mistakes")


def run(aic: str, text: str, scratch: Path, mode: str = "1", *flags: str) -> tuple[str, str]:
    """What the program prints, and the message about a wrong proof or nothing."""
    file = scratch / "program.liy"
    file.write_text(text, encoding="utf-8")
    env = {"LIYANA_CHECK_PROOFS": mode, "LIYANA_BACKTRACE": "0"}
    result = examples.run_aic(
        aic, "run", str(file), *flags, scratch=scratch, env=env, timeout=120
    )
    output = result.stdout.decode("utf-8", "replace")
    stderr = result.stderr.decode("utf-8", "replace")
    for line in stderr.splitlines():
        if WRONG_PROOF in line:
            return output, line
    if result.returncode != 0:
        return output, f"the program ended with {result.returncode}: {stderr[-500:]}"
    return output, ""


def reduced(aic: str, text: str, message: str, scratch: Path) -> str:
    """A smaller program with the same kind of failure. It leaves out lines and blocks."""

    def still_fails(candidate: str) -> bool:
        file = scratch / "program.liy"
        file.write_text(candidate, encoding="utf-8")
        try:
            if errors_of(check(aic, file, scratch)):
                return False
            return WRONG_PROOF in run(aic, candidate, scratch)[1]
        except (subprocess.TimeoutExpired, json.JSONDecodeError):
            return False

    if WRONG_PROOF not in message:
        return text
    lines = text.split("\n")
    size = len(lines) // 2
    limit = time.monotonic() + 240
    while size >= 1 and time.monotonic() < limit:
        start = 0
        while start < len(lines) and time.monotonic() < limit:
            candidate = lines[:start] + lines[start + size :]
            if still_fails("\n".join(candidate)):
                lines = candidate
            else:
                start += size
        size //= 2
    return "\n".join(line for line in lines if line.strip())


def difference(aic: str, text: str, output: str, scratch: Path) -> str:
    """What a normal build does in another way than the one with all checks."""
    for flags in [(), ("--release",)]:
        normal, message = run(aic, text, scratch, "0", *flags)
        if message or normal != output:
            build = " ".join(["a normal build", *flags])
            return f"{build} prints {normal!r}, and not {output!r}. {message}"
    return ""


def one_program(
    aic: str, seed: int, functions: int, compares: bool
) -> tuple[int, dict, str, str]:
    with tempfile.TemporaryDirectory(prefix="liyana-proofs.") as name:
        scratch = Path(name)
        text, report = without_mistakes(aic, program(seed, functions), scratch)
        counts = report["programs"][0]["counts"]
        try:
            output, message = run(aic, text, scratch)
            if compares and not message:
                message = difference(aic, text, output, scratch)
        except subprocess.TimeoutExpired:
            message = "the program does not end"
        return seed, counts, message, text


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--first-seed", type=int, default=1)
    parser.add_argument("--count", type=int, default=24)
    parser.add_argument("--functions", type=int, default=40, help="functions in each program")
    parser.add_argument("--output", type=Path, help="folder for the programs that fail")
    parser.add_argument("--compare", action="store_true", help="also run normal builds")
    examples.add_common_options(parser)
    options = parser.parse_args()

    aic = examples.compiler(options)
    started = time.monotonic()
    seeds = range(options.first_seed, options.first_seed + options.count)
    failures = []
    places = proved = without_check = 0
    results = examples.map_parallel(
        lambda seed: one_program(aic, seed, options.functions, options.compare), seeds, options.jobs
    )
    first_text = None
    for seed, counts, message, text in results:
        first_text = first_text or text
        for of_kind in counts.values():
            without = of_kind.pop("without_check")
            without_check += without
            places += sum(of_kind.values())
            proved += of_kind["proved"] + of_kind["not_reached"]
            proved += of_kind["proved_with_invariant"]
        if not message:
            continue
        with tempfile.TemporaryDirectory(prefix="liyana-proofs.") as name:
            small = reduced(aic, text, message, Path(name))
        failures.append(f"seed {seed}: {message}")
        print(f"proof-fuzz: seed {seed}: {message}\n{small}\n", file=sys.stderr)
        if options.output:
            options.output.mkdir(parents=True, exist_ok=True)
            (options.output / f"seed-{seed}.liy").write_text(text, encoding="utf-8")
            (options.output / f"seed-{seed}-small.liy").write_text(small, encoding="utf-8")
    with tempfile.TemporaryDirectory(prefix="liyana-proofs.") as name:
        if WRONG_PROOF not in run(aic, first_text, Path(name), mode="wrong")[1]:
            failures.append("LIYANA_CHECK_PROOFS=wrong did not report a wrong proof")
    print(
        f"proof-fuzz: {options.count} programs in {time.monotonic() - started:.0f} s: "
        f"{proved} of {places} places proved, {without_check} without a check, {len(failures)} failures"
    )
    for failure in failures:
        print(f"proof-fuzz: FAILED {failure}", file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
