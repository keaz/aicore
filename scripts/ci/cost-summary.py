#!/usr/bin/env python3
"""One table with the results of the gates about the cost of programs.

    cost-summary.py    read target/e8/*.json, print the table, and add it to the page of a
                       run on GitHub

It measures nothing. A gate that did not run for this commit has no result here, also when
the file of an older run is still there. It never fails: each gate has its own exit code.
"""

from __future__ import annotations

import json
import sys

import example_programs as examples
from gate_report import first_line, markdown_cell, write_summary

ROOT = examples.ROOT
# What the gate says, its command, and its report in `target/e8/`.
GATES = (
    ("what functions can do", "make ownership-check", "ownership.json"),
    ("memory operations of a run", "make memory-counts", "memory-counts.json"),
    ("speed of the memory programs", "make memory-speed", "memory-speed.json"),
    ("speed of whole programs", "make program-speed", "program-speed.json"),
)


def result_of(file: str, commit: str | None) -> tuple[str, str]:
    path = ROOT / "target/e8" / file
    if not path.is_file():
        return "no result", "did not run here"
    try:
        report = json.loads(path.read_text(encoding="utf-8"))
        status, reason = report["status"], report["reason"]
        if report["revision"]["commit"] != commit:
            return "no result", "the report is from another commit"
        if report["revision"]["changed_files"]:
            reason += " (with changed files)"
        return status, reason
    except (ValueError, KeyError, TypeError) as error:
        return "no result", f"the report is broken: {error!r}"


def main() -> int:
    commit = first_line("git", "rev-parse", "HEAD")
    lines = ["### Cost of programs", "", "| Question | Result | Reason | Command |"]
    lines.append("|---|---|---|---|")
    for question, command, file in GATES:
        status, reason = result_of(file, commit)
        print(f"cost-summary: {status.upper():10} {command}: {reason}")
        word = status if status in ("passed", "no result") else f"**{status}**"
        cells = (question, word, reason, f"`{command}`")
        lines.append(f"| {' | '.join(markdown_cell(cell) for cell in cells)} |")
    write_summary([*lines, ""])
    return 0


if __name__ == "__main__":
    sys.exit(main())
