#!/usr/bin/env python3
"""Compares the places that the compiler proves with a list that a person reviewed.

    checks-gate.py            compare this build with benchmarks/checks/examples.json
    checks-gate.py --update   write the list of this build, and print what changed

`liyana check --show-checks` says for each place that can stop a program whether the compiler
proves that it does not. A change of the compiler can lose such a proof, and nobody sees it,
because the program still has its check. This gate fails then. A place with a new proof is
only a note, except when the program has no check there any more: then somebody has to look at
the proof, and the gate fails until the list has it.

The list has the examples and the modules of `std`. For each function and each kind of
place, it has the numbers of the proved places and how many places there are: `1* 3 of 4`. The
program has no check at the places with a `*`. A number counts the places of that kind in the function, so another line changes nothing. When
a function gets another number of places, the gate only compares how many are proved.
"""

from __future__ import annotations

import argparse
import sys
import tempfile
import time
from pathlib import Path

import example_programs as examples
import liyana_names
from proved_places import (
    Functions,
    all_places,
    compared,
    read_programs,
    report_of,
    without_check,
    written,
)

REVIEWED = examples.ROOT / "benchmarks/checks/examples.json"
UPDATE = "make checks-update"


def programs() -> list[str]:
    """The examples without errors, and `std`."""
    root = examples.ROOT
    not_checked = examples.read_check_failures()
    std = sorted(file.relative_to(root).as_posix() for file in liyana_names.sources(root / "std"))
    return [it for it in examples.find_programs() if it not in not_checked] + std


def checked(aic: str, program: str) -> tuple[str, Functions | str]:
    """The functions of the program, or why there are none."""
    with tempfile.TemporaryDirectory(prefix="liyana-checks.") as scratch:
        options = ("--show-checks=all", "--json")
        result = examples.run_aic(aic, "check", program, *options, scratch=Path(scratch))
    return program, report_of(result.stdout, result.returncode)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--update", action="store_true", help="write the list of this build")
    examples.add_common_options(parser)
    options = parser.parse_args()

    aic = examples.compiler(options)
    started = time.monotonic()
    failures = []
    found: dict[str, Functions] = {}
    names = programs()
    for name, functions in examples.map_parallel(lambda it: checked(aic, it), names, options.jobs):
        if isinstance(functions, str):
            failures.append(f"{name}: {functions}")
        elif functions:
            found[name] = functions
    before = read_programs(REVIEWED)
    if not before and not options.update:
        failures.append(f"there is no list, `{UPDATE}` writes it")
    notes = []
    for name in sorted(before.keys() & found.keys()):
        lost, others = compared(name, before[name], found[name])
        (notes if options.update else failures).extend(f"lost a proof: {it}" for it in lost)
        notes.extend(others)
        gone = without_check(name, before[name], found[name])
        (notes if options.update else failures).extend(gone)
    if options.update:
        REVIEWED.parent.mkdir(parents=True, exist_ok=True)
        REVIEWED.write_text(written(found), encoding="utf-8")
    proved, with_invariant, count = all_places(found)
    print(
        f"checks-gate: {len(names)} programs in {time.monotonic() - started:.0f} s: "
        f"{proved} of {count} places proved, and {with_invariant} with an invariant"
    )
    for note in notes:
        print(f"checks-gate: {note}")
    if notes and not options.update:
        print(f"checks-gate: `{UPDATE}` writes the new list")
    for failure in failures:
        print(f"checks-gate: FAILED {failure}", file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
