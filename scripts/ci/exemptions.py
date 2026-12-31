"""Losses that a person accepts for some time: `benchmarks/memory/exceptions.json`.

`ownership-gate.py` and `memory-counts.py` use the file. An update of a reviewed file accepts
a loss for good. An exception accepts it until a day, and the reviewed file stays the good one.
In the code it is an `Exemption`, because Python has other exceptions.
"""

from __future__ import annotations

import datetime
import json
from collections.abc import Collection
from pathlib import Path
from typing import NamedTuple

from gate_report import OlderCommit, ReviewGate, Unusable
from liyana_names import name_here

FILE = "benchmarks/memory/exceptions.json"


class Exemption(NamedTuple):
    # The path of the program, or `std`.
    program: str
    # The function as the gate names it.
    function: str
    # A `kind` of `liyana diff --ownership`, or a count such as `copy.count`.
    kind: str
    owner: str
    reason: str
    # The last day.
    until: str

    def has_ended(self) -> bool:
        return self.until < today().isoformat()

    def text(self) -> str:
        return f"accepted until {self.until} by {self.owner}: {self.reason}"

    def name(self) -> str:
        return f"the exception for {self.kind} in `{self.function}` of {self.program}"


def today() -> datetime.date:
    return datetime.datetime.now(datetime.timezone.utc).date()


def is_day(text: str) -> bool:
    try:
        return datetime.date.fromisoformat(text).isoformat() == text
    except ValueError:
        return False


def is_count(kind: str) -> bool:
    """The counts of `memory-counts.py` have a point in their name, the kinds of
    `liyana diff --ownership` have none."""
    return "." in kind


def parse(text: str, name: str, kinds: Collection[str]) -> list[Exemption]:
    """Those of one gate, which knows these `kinds`."""
    of_counts = any(is_count(kind) for kind in kinds)
    found = []
    try:
        for number, entry in enumerate(json.loads(text), 1):
            if not isinstance(entry, dict) or entry.keys() != set(Exemption._fields):
                raise ValueError(f"entry {number} needs {', '.join(Exemption._fields)}")
            it = Exemption(**entry)
            if not all(isinstance(value, str) and value.strip() for value in it):
                raise ValueError(f"entry {number} has a field without a text")
            if not is_day(it.until):
                raise ValueError(f"entry {number} needs a day such as 2027-01-31 in `until`")
            if is_count(it.kind) != of_counts:
                continue
            if it.kind not in kinds:
                raise ValueError(f"entry {number} has the kind {it.kind}, not {', '.join(kinds)}")
            found.append(it)
    except (ValueError, TypeError) as error:
        raise Unusable(f"{name} is broken: {error}") from error
    return found


class Exemptions:
    """The exceptions of one gate, and which of them a comparison used."""

    def __init__(self, root: Path, kinds: Collection[str]):
        self.root = root
        self.kinds = kinds
        file = root / FILE
        text = file.read_text(encoding="utf-8") if file.is_file() else "[]"
        self.here = parse(text, FILE, kinds)
        self.used: set[Exemption] = set()

    def of_commit(self, commit: OlderCommit) -> list[Exemption]:
        """Those that were reviewed before. A new one hides nothing from the reviewer."""
        if not commit.git("ls-tree", "--name-only", commit.name, "--", FILE).strip():
            return []
        text = commit.read(FILE).decode()
        found = parse(text, f"{FILE} of {commit.title}", self.kinds)
        return [it._replace(program=name_here(self.root, it.program)) for it in found]

    def find(
        self, program: str, functions: Collection[str], kind: str, among: list[Exemption]
    ) -> Exemption | None:
        for it in among:
            if (it.program, it.kind) == (program, kind) and it.function in functions:
                self.used.add(it)
                if not it.has_ended():
                    return it
        return None

    def warn(
        self, gate: ReviewGate, reviewed: list[Exemption] | None, without: Collection[str]
    ) -> None:
        """What a person has to do about the file. `reviewed` are those of the older commit,
        and `without` the programs that this run did not compare."""
        for it in self.here:
            if it not in self.used and it.program not in without:
                gate.warn(f"{it.name()} fits nothing any more. Remove it from {FILE}")
            elif it in self.used and it.has_ended():
                gate.warn(f"{it.name()} ended on {it.until}, so the loss counts again")
            if reviewed is not None and it not in reviewed:
                gate.warn(f"{it.name()} is new. A reviewer must agree: {it.text()}")
