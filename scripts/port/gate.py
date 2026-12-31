#!/usr/bin/env python3
"""The numbers of a gate of the port: two compilers for the corpus and for single files (#671).

    gate.py --reference target/release/liyana --candidate target/port/liyanac

It prints tables for the record of the gate, and writes all numbers to
`target/port-equal/gate.json`. `make port-gate` starts it.

Most entries of the corpus are short, so the sum for the corpus shows mostly how fast a compiler
starts. The largest files show how fast it works. `equal.py` describes how a pair is measured.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import sys
from collections.abc import Iterator
from pathlib import Path
from statistics import median
from typing import Any

import corpus as corpora
import equal
from corpus import ROOT, Corpus, Repository, Unusable
from equal import Inputs, Options, Pair, Places

SIDES = ("reference", "candidate")
# The commands of the gate that is next: "Numbers Of The Gates" in docs/selfhost/port-plan.md.
COMMANDS = ("tokens", "syntax")
FILES = 5


def chosen_files(corpus: Corpus, root: Path) -> dict[str, list[str]]:
    """The entries that are measured alone."""
    sizes = equal.bytes_of_files(corpus, root)
    names = sorted(sizes, key=lambda name: (-sizes[name], name))
    tracked = [name for name in names if corpus.entries[name].files is None]
    return {
        "The largest files of the corpus": names[:FILES],
        "The largest files of the repository": tracked[:FILES],
        "The shortest file": names[-1:],
    }


class Measurement:
    def __init__(self, options: Options, root: Path):
        self.options = options
        self.root = root
        self.least_peak = 0
        self.folder = root / equal.FOLDER
        self.corpus = Corpus.read(root / corpora.CORPUS)
        inputs = Inputs(self.corpus, Repository(root), self.folder / "entries")
        self.places = Places(inputs, inputs)
        self.places.write(set(self.corpus.entries))
        equal.warm_up(options, equal.environment(root))

    def run(self, pairs: list[Pair], jobs: int) -> list[dict[str, Any]]:
        options = self.options._replace(jobs=jobs)
        ran = equal.run_pairs(pairs, self.places, options, self.folder)
        self.least_peak = max(self.least_peak, ran["least_peak"])
        results = ran["results"]
        for pair, result in zip(pairs, results):
            if result["difference"] is not None:
                raise Unusable(f"{pair} is not equal, so its numbers say nothing")
        return results

    def corpus_round(self, commands: list[str]) -> dict[str, Any]:
        """The sums for each command, and for all of them."""
        pairs = [Pair(command, name) for command in commands for name in self.corpus.entries]
        sums = {name: {side: [0.0, 0] for side in SIDES} for name in (*commands, "all")}
        for pair, result in zip(pairs, self.run(pairs, self.options.jobs)):
            for name in (pair.command, "all"):
                for side in SIDES:
                    sums[name][side][0] += result[side]["seconds"]
                    sums[name][side][1] += result[side]["peak"]
        return sums

    def file(self, command: str, name: str, runs: int) -> dict[str, list[float]]:
        """The median time and the highest peak. One process measures, and nothing beside it."""
        results = self.run([Pair(command, name)] * runs, 1)
        return {
            side: [
                median(it[side]["seconds"] for it in results),
                max(it[side]["peak"] for it in results),
            ]
            for side in SIDES
        }


def ratios(values: dict[str, list[float]]) -> tuple[float, float]:
    """Time and memory of the candidate, divided by those of the reference."""
    reference, candidate = values["reference"], values["candidate"]
    return candidate[0] / reference[0], candidate[1] / reference[1]


def table(head: str, rows: list[list[str]]) -> Iterator[str]:
    columns = head.split(" | ")
    yield f"| {head} |"
    yield "|" + "|".join(["---", *["---:"] * (len(columns) - 1)]) + "|"
    for row in rows:
        yield "| " + " | ".join(row) + " |"
    yield ""


def text_of(report: dict[str, Any]) -> Iterator[str]:
    yield f"{report['system']}, {report['processors']} processors, {report['jobs']} jobs"
    if report["least_peak"]:
        yield f"The system reports a peak of at least {report['least_peak'] / 1e6:.1f} MB"
    yield ""
    yield from table(
        "Program | Bytes", [[side, f"{report['bytes'][side]:,}"] for side in SIDES]
    )
    rows = []
    for at, sums in enumerate(report["corpus"], 1):
        for name, of in sums.items():
            time, memory = ratios(of)
            what = "all commands" if name == "all" else f"`{name}`"
            cells = [f"{of[side][0]:.1f} s" for side in SIDES] + [f"{time:.2f}"]
            cells += [f"{of[side][1] / 1e6:,.0f} MB" for side in SIDES] + [f"{memory:.2f}"]
            rows.append([f"{what}, round {at}", *cells])
    both = "Reference | Candidate | Time ratio | Reference | Candidate | Memory ratio"
    yield from table(f"Corpus | {both}", rows)
    for group, files in report["files"].items():
        rows = []
        for one in files:
            time, memory = ratios(one)
            cells = [f"{one[side][0] * 1000:.1f} ms" for side in SIDES] + [f"{time:.2f}"]
            cells += [f"{one[side][1] / 1e6:.1f} MB" for side in SIDES] + [f"{memory:.2f}"]
            rows.append([f"`{one['command']}` for `{one['entry']}`", f"{one['bytes']:,}", *cells])
        yield from table(f"{group} | Bytes | {both}", rows)


def problems_of(report: dict[str, Any], limits: tuple[float | None, float | None]) -> list[str]:
    """The middle round counts."""
    values = map(median, zip(*(ratios(sums["all"]) for sums in report["corpus"])))
    return [
        f"the {what} ratio of the corpus is {value:.3f}, and the limit is {limit:g}"
        for what, value, limit in zip(("time", "memory"), values, limits)
        if limit is not None and value > limit
    ]


def main(arguments: list[str], root: Path = ROOT) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0], allow_abbrev=False)
    parser.add_argument("--reference", required=True, help="the command of the compiler")
    parser.add_argument("--candidate", required=True, help="the command of the other one")
    parser.add_argument("--command", action="append", choices=equal.COMMANDS)
    parser.add_argument("--jobs", type=int, default=4, help="for the corpus; a file has one")
    parser.add_argument("--rounds", type=int, default=3, help="for the corpus")
    parser.add_argument("--runs", type=int, default=21, help="for each single file")
    parser.add_argument("--timeout", type=float, default=equal.TIMEOUT)
    parser.add_argument("--time-limit", type=float)
    parser.add_argument("--memory-limit", type=float)
    given = parser.parse_args(arguments)
    try:
        if min(given.jobs, given.rounds, given.runs) < 1:
            raise Unusable("`--jobs`, `--rounds` and `--runs` need a number above zero")
        programs = [equal.command_line(it) for it in (given.reference, given.candidate)]
        measurement = Measurement(Options(*programs, given.jobs, given.timeout), root)
        commands = given.command or list(COMMANDS)
        corpus = measurement.corpus
        sizes = equal.bytes_of_files(corpus, root)
        report = {
            "system": f"{platform.system()} {platform.machine()}",
            "processors": os.cpu_count(),
            "jobs": given.jobs,
            "runs": given.runs,
            "bytes": {side: os.stat(it[0]).st_size for side, it in zip(SIDES, programs)},
            "files": {
                group: [
                    {"command": command, "entry": name, "bytes": sizes[name]}
                    | measurement.file(command, name, given.runs)
                    for name in names
                    for command in commands
                ]
                for group, names in chosen_files(corpus, root).items()
            },
            "corpus": [measurement.corpus_round(commands) for _ in range(given.rounds)],
        }
        # Linux reports no lower peak than this.
        report["least_peak"] = measurement.least_peak
        corpora.write(measurement.folder / "gate.json", json.dumps(report, indent=1) + "\n")
        print("\n".join(text_of(report)))
        if problems := problems_of(report, (given.time_limit, given.memory_limit)):
            raise Unusable("\n".join(problems))
        return 0
    except Unusable as error:
        sys.stdout.flush()
        print(f"port-gate: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
