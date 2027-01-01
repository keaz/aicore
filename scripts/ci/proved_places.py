"""The list of the places that the compiler proves, for `checks-gate.py` and `packages.py`.

For each function of a program and each kind of place, a list has the numbers of the proved
places and how many places there are: `1 3 of 4`. A proof that counts on the invariant of a
struct from other code is less, so its number is behind a `+`: `1 3 + 2 of 4`. A `*` behind a
number says that the program has no check there: `1* 3 of 4`.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import NamedTuple

PROVED = ("proved", "not_reached")
WITH_INVARIANT = "proved_with_invariant"

# The functions of a program, each with its kinds of places: `{"main": {"index": "1 of 2"}}`.
Functions = dict[str, dict[str, str]]


class Places(NamedTuple):
    proved: set[int]
    with_invariant: set[int]
    count: int
    without_check: set[int]

    @staticmethod
    def read(text: str) -> Places:
        numbers, count = text.split("of")
        proved, _, others = numbers.partition("+")
        bare = {int(number[:-1]) for number in numbers.split() if number.endswith("*")}
        numbers = [
            {int(number.rstrip("*")) for number in part.split()} for part in (proved, others)
        ]
        return Places(*numbers, int(count), bare)

    def __str__(self) -> str:
        def texts(numbers: set[int]) -> list[str]:
            return [f"{it}*" if it in self.without_check else str(it) for it in sorted(numbers)]

        others = ["+", *texts(self.with_invariant)] if self.with_invariant else []
        return " ".join([*texts(self.proved), *others, "of", str(self.count)])

    def claimed(self) -> set[int]:
        return self.proved | self.with_invariant


def functions_of(report: dict) -> Functions:
    found: Functions = {}
    for program in report["programs"]:
        for function in program["functions"]:
            kinds: dict[str, Places] = {}
            for place in function["places"]:
                places = kinds.get(place["kind"], Places(set(), set(), 0, set()))
                if place["answer"] in PROVED:
                    places.proved.add(place["number"])
                elif place["answer"] == WITH_INVARIANT:
                    places.with_invariant.add(place["number"])
                if place.get("has_check") is False:
                    places.without_check.add(place["number"])
                kinds[place["kind"]] = places._replace(count=places.count + 1)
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
                is_less = len(places.proved) < len(old.proved)
                is_less |= len(places.claimed()) < len(old.claimed())
                what = f"{where}: {places} places are proved, and {old} before"
                (lost if is_less else notes).append(what)
                continue
            for number in sorted(old.claimed() - places.claimed()):
                lost.append(f"{where}: number {number} is not proved any more")
            for number in sorted(old.proved & places.with_invariant):
                lost.append(f"{where}: the proof of number {number} needs an invariant now")
            for number in sorted(places.proved - old.proved):
                notes.append(f"{where}: number {number} is proved now")
            for number in sorted(old.without_check - places.without_check):
                notes.append(f"{where}: the program checks number {number} again")
            for number in sorted(places.with_invariant - old.claimed()):
                notes.append(f"{where}: number {number} is proved with an invariant now")
    return lost, notes


def without_check(name: str, before: Functions, now: Functions) -> list[str]:
    """The checks that the program had before and has not now."""
    found = []
    for function, kinds in before.items():
        for kind, text in kinds.items():
            old, places = Places.read(text), now.get(function, {}).get(kind)
            places = Places.read(places) if places else old
            if old.count == places.count:
                where = f"{name}: {function}: {kind}"
                for number in sorted(places.without_check - old.without_check):
                    found.append(f"{where}: the program does not check number {number} any more")
    return found


def report_of(output: str | bytes, code: int) -> Functions | str:
    """The functions of the output of `liyana check --show-checks=all --json`, or an error."""
    try:
        report = json.loads(output)
    except ValueError:
        return f"`liyana check` ended with {code}"
    if not report["ok"]:
        errors = [it["message"] for it in report["diagnostics"] if it["severity"] == "error"]
        return f"the program has an error: {errors[0]}"
    return functions_of(report)


def all_places(programs: dict[str, Functions]) -> tuple[int, int, int]:
    """How many places are proved, how many more with an invariant, and how many there are."""
    places = [
        Places.read(text)
        for functions in programs.values()
        for kinds in functions.values()
        for text in kinds.values()
    ]
    proved = sum(len(it.proved) for it in places)
    return proved, sum(len(it.with_invariant) for it in places), sum(it.count for it in places)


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
