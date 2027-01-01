#!/usr/bin/env python3
"""Read `example-results.txt`, the list of what the examples do.

`examples.sh` runs this script. It prints a line `<kind><tab><path><tab><text>` for each
line of the list. When the list is wrong, it prints the problems and fails.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path
from typing import NamedTuple

import liyana_names

ROOT = Path(__file__).resolve().parents[2]
RESULTS = ROOT / "scripts/ci/example-results.txt"
LINE = re.compile(r"(\S+) ([a-z]+)(?: (\S.*))?")
# The kinds of a line, and if a text follows. The head of the list explains them.
KINDS = {
    "prints": True,
    "exits": True,
    "stops": True,
    "runs": False,
    "check": False,
    "fails": False,
    "fmt": False,
    "formatted": False,
}
# `liyana check` passes for the examples of these lines.
PASSING = {"prints", "exits", "runs", "check"}


class Result(NamedTuple):
    path: str
    kind: str
    text: str


def read_results(root: Path = ROOT, text: str | None = None) -> tuple[list[Result], list[str]]:
    """The lines of the list, and what is wrong with it."""
    if text is None:
        text = RESULTS.read_text(encoding="utf-8")
    results: list[Result] = []
    problems: list[str] = []
    seen: set[tuple[str, str]] = set()
    before = ""
    for number, line in enumerate(text.splitlines(), start=1):
        if not line or line.startswith("#"):
            continue
        place = f"{RESULTS.name}:{number}"
        match = LINE.fullmatch(line)
        if match is None or KINDS.get(match[2]) != (match[3] is not None):
            problems.append(f"{place}: write `<path> <kind>`, and the text for "
                            f"`prints`, `exits` and `stops`, not `{line}`")
            continue
        result = Result(match[1], match[2], match[3] or "")
        if not (root / result.path).exists():
            problems.append(f"{place}: {result.path} does not exist")
        if result.kind == "fails" and liyana_names.is_source(result.path):
            problems.append(f"{place}: a file that fails `liyana check` has its line, with the "
                            "codes, in example-check-failures.txt")
        if (result.path, result.kind) in seen:
            problems.append(f"{place}: {result.path} has two lines with `{result.kind}`")
        elif line < before:
            problems.append(f"{place}: the list is in the order of `LC_ALL=C sort`, so this "
                            f"line belongs before `{before}`")
        seen.add((result.path, result.kind))
        before = max(before, line)
        results.append(result)
    return results, problems


def main() -> int:
    results, problems = read_results()
    for problem in problems:
        print(f"example_results.py: {problem}", file=sys.stderr)
    for path, kind, text in results:
        print(f"{kind}\t{path}\t{text}")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
