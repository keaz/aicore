"""The list of the places that the compiler proves, for `checks-gate.py` and `packages.py`.

For each function of a program and each kind of place, a list has the numbers of the proved
places and how many places there are: `1 3 of 4`.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import NamedTuple

PROVED = ("proved", "not_reached")

# The functions of a program, each with its kinds of places: `{"main": {"index": "1 of 2"}}`.
Functions = dict[str, dict[str, str]]


class Places(NamedTuple):
    proved: set[int]
    count: int

    @staticmethod
    def read(text: str) -> Places:
        numbers, count = text.split("of")
        return Places({int(number) for number in numbers.split()}, int(count))

    def __str__(self) -> str:
        return " ".join([*map(str, sorted(self.proved)), "of", str(self.count)])


def functions_of(report: dict) -> Functions:
    found: Functions = {}
    for program in report["programs"]:
        for function in program["functions"]:
            kinds: dict[str, Places] = {}
            for place in function["places"]:
                places = kinds.get(place["kind"], Places(set(), 0))
                is_proved = place["answer"] in PROVED
                numbers = places.proved | ({place["number"]} if is_proved else set())
                kinds[place["kind"]] = Places(numbers, places.count + 1)
            # Two functions can have one name, such as a method in two `impl` blocks.
            key = function["key"]
            copies = 2
            while key in found:
                key = f"{function['key']} ({copies})"
                copies += 1
            found[key] = {kind: str(places) for kind, places in sorted(kinds.items())}
    return found


def compared(name: str, before: Functions, now: Functions) -> tuple[list[str], list[str]]:
    """The proofs that a program lost, and notes about what else changed."""
    lost, notes = [], []
    for function, kinds in before.items():
        if function not in now:
            notes.append(f"{name}: {function} is not there any more")
            continue
        for kind, text in kinds.items():
            where = f"{name}: {function}: {kind}"
            if kind not in now[function]:
                notes.append(f"{where}: there is no place any more")
                continue
            old, places = Places.read(text), Places.read(now[function][kind])
            if old.count != places.count:
                difference = len(places.proved) - len(old.proved)
                what = f"{where}: {places} places are proved, and {old} before"
                (lost if difference < 0 else notes).append(what)
                continue
            for number in sorted(old.proved - places.proved):
                lost.append(f"{where}: number {number} is not proved any more")
            for number in sorted(places.proved - old.proved):
                notes.append(f"{where}: number {number} is proved now")
    return lost, notes


def report_of(output: str | bytes, code: int) -> Functions | str:
    """The functions of the output of `aic check --show-checks=all --json`, or an error."""
    try:
        report = json.loads(output)
    except ValueError:
        return f"`aic check` ended with {code}"
    if not report["ok"]:
        errors = [it["message"] for it in report["diagnostics"] if it["severity"] == "error"]
        return f"the program has an error: {errors[0]}"
    return functions_of(report)


def all_places(programs: dict[str, Functions]) -> tuple[int, int]:
    """How many places are proved, and how many there are."""
    places = [
        Places.read(text)
        for functions in programs.values()
        for kinds in functions.values()
        for text in kinds.values()
    ]
    return sum(len(it.proved) for it in places), sum(it.count for it in places)


def read_programs(file: Path) -> dict[str, Functions]:
    return json.loads(file.read_text(encoding="utf-8")) if file.is_file() else {}


def written(programs: dict[str, Functions]) -> str:
    """JSON with one line for each function."""
    parts = []
    for name, functions in sorted(programs.items()):
        functions = sorted(functions.items())
        lines = [f"    {json.dumps(key)}: {json.dumps(kinds)}" for key, kinds in functions]
        parts.append(f"  {json.dumps(name)}: {{\n" + ",\n".join(lines) + "\n  }")
    return "{\n" + ",\n".join(parts) + "\n}\n"
