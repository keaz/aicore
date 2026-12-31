#!/usr/bin/env python3
"""Proofs gate: runs every example program with the checks that are proved.

`liyana check --show-checks` says that some places cannot stop a program. With
`LIYANA_CHECK_PROOFS=1`, a program keeps the checks at these places, also in `std`. When one of
them fails, the proof is wrong, and the program ends with "Liyana compiler error: a proof is
wrong at ...". This gate builds and runs each example like this, and fails for that message.

When a program fails, it must also fail in a normal build. With `--compare`, each program
also runs in a normal build and must print the same, so that the kept checks change nothing
else. This takes twice as long.

    proofs-gate.py                                   all examples, as in `make ci`
    proofs-gate.py --compare                         the same with a normal build of each
    proofs-gate.py examples/verify/range_proofs.aic  one program
"""

from __future__ import annotations

import argparse
import subprocess
import sys
import time

import example_programs as examples

WRONG_PROOF = "Liyana compiler error: a proof is wrong"

# Programs whose output differs between two runs, each with the reason.
NOT_COMPARED = {
    "examples/e6/std_docs_walkthrough.aic": "prints the current time",
}


def run_program(aic: str, program: str, compares: bool) -> tuple[str, str, str]:
    """Returns the program, its status and the line that explains it."""
    with examples.example(program) as (target, scratch):

        def run(**env: str) -> subprocess.CompletedProcess[bytes]:
            return examples.run_aic(aic, "run", target, scratch=scratch, env=env)

        try:
            checked = run(LIYANA_CHECK_PROOFS="1")
            stderr = checked.stderr.decode("utf-8", "replace")
            for line in stderr.splitlines():
                if WRONG_PROOF in line:
                    return program, "wrong proof", line[:400]
            if checked.returncode == 0 and not compares:
                return program, "right", ""
            normal = run()
        except subprocess.TimeoutExpired:
            return program, "no result", f"no result after {examples.TIMEOUT_SECONDS} s"
        if checked.returncode != normal.returncode:
            codes = f"{checked.returncode}, and {normal.returncode} in a normal build"
            return program, "other output", f"the exit code is {codes}"
        if program not in NOT_COMPARED and checked.stdout != normal.stdout:
            return program, "other output", "the output is not that of a normal build"
    return program, "right", ""


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("programs", nargs="*", help="run only these files")
    parser.add_argument("--compare", action="store_true", help="also run a normal build")
    examples.add_common_options(parser)
    options = parser.parse_args()

    aic = examples.compiler(options)
    not_run = examples.read_check_failures() | set(examples.SKIPPED)
    programs = options.programs or [it for it in examples.find_programs() if it not in not_run]
    failures = examples.missing_files("proofs", NOT_COMPARED)
    started = time.monotonic()
    counts: dict[str, int] = {}
    results = examples.map_parallel(
        lambda name: run_program(aic, name, options.compare), programs, options.jobs
    )
    for program, status, detail in results:
        counts[status] = counts.get(status, 0) + 1
        if status != "right":
            failures.append(f"{program}: {status}: {detail}")
    hint = "`liyana check FILE --show-checks=all` lists the places and what the compiler proves"
    return examples.report("proofs-gate", counts, started, failures, hint)


if __name__ == "__main__":
    sys.exit(main())
