#!/usr/bin/env python3
"""The ledger of the port: the state of each file of the Rust compiler (#664).

    ledger.py check               has each file in src/ an entry? (`make port-ledger-check`)
    ledger.py set FILE...         change the entries of files, or add them
    ledger.py prune               take the entries out whose files are gone
    ledger.py status              the lines in each state, and the share of the ratchet list
                                  (`make port-status`)

`docs/selfhost/port-ledger.json` has one line for each file. `docs/selfhost/port-plan.md`
describes the states, and when a change gives a file another one.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from collections.abc import Iterator
from pathlib import Path
from typing import Any, NamedTuple

import corpus as corpora
import equal
from corpus import MANIFEST, ROOT, Corpus, Unusable

LEDGER = Path("docs/selfhost/port-ledger.json")
SOURCES = "src"
CANDIDATE = "compiler/liyanac"
VERSION = 1

# The order is the way of a file. A file that the candidate never gets has the last one.
NOT_STARTED, IN_WORK, EQUAL, REMOVED, STAYS = STATES = (
    "not-started",
    "in-work",
    "equal",
    "removed",
    "stays-in-rust",
)
PACKAGE = re.compile(r"(libs|tools)/[a-z][a-z0-9_]*")
FIELDS = {"state", "package", "issue"}


class Row(NamedTuple):
    state: str
    package: str | None
    issue: int


def row_of(name: str, value: Any) -> Row:
    if not isinstance(value, dict) or value.keys() != FIELDS:
        raise Unusable(f"{name}: an entry has {', '.join(sorted(FIELDS))}, and nothing else")
    row = Row(**value)
    if row.state not in STATES:
        raise Unusable(f"{name}: `{row.state}` is no state. The states are {', '.join(STATES)}")
    if type(row.issue) is not int or row.issue < 1:
        raise Unusable(f"{name}: `issue` is the number of an issue, and not {row.issue!r}")
    if row.package is None:
        if row.state in (NOT_STARTED, IN_WORK, EQUAL):
            raise Unusable(f"{name}: a file that is `{row.state}` needs its package, see `set`")
    elif not isinstance(row.package, str) or not PACKAGE.fullmatch(row.package):
        raise Unusable(
            f"{name}: {row.package!r} is no package. It is a folder in {CANDIDATE}/, "
            "such as `libs/lexer`"
        )
    elif row.state == STAYS:
        raise Unusable(f"{name}: a file that `{STAYS}` has no package")
    return row


def read(text: str) -> dict[str, Row]:
    try:
        pairs = json.loads(text, object_pairs_hook=lambda pairs: pairs)
        rows: dict[str, Row] = {}
        version = None
        for name, value in pairs:
            if name == "version":
                version = value
                continue
            row = row_of(name, dict(value) if isinstance(value, list) else value)
            if rows.get(name, row) != row:
                raise Unusable(
                    f"{name}: two lines, `{rows[name].state}` and `{row.state}`. Two branches "
                    "changed the file: keep the line that is true for both"
                )
            rows[name] = row
    except (ValueError, TypeError) as error:
        raise Unusable(f"this is no ledger: {error}") from error
    if version != VERSION:
        raise Unusable(f"this tool reads version {VERSION}, not {version}")
    return rows


def text_of(rows: dict[str, Row]) -> str:
    """One line for each file, so that two branches that change it merge."""
    line = corpora.line
    lines = [f"{line(name)}: {line(row._asdict())},\n" for name, row in sorted(rows.items())]
    # The last line is always the same, so each other line ends with a comma.
    return "{\n" + "".join(lines) + f'"version": {VERSION}\n}}\n'


def files_of(root: Path, folder: str) -> set[str]:
    """The files that git tracks, and the new ones that it does not ignore."""
    command = ["git", "-C", str(root), "ls-files", "-z", "--cached", "--others"]
    command += ["--exclude-standard", "--", folder]
    listed = subprocess.run(command, check=True, capture_output=True).stdout
    names = (os.fsdecode(name) for name in listed.split(b"\0") if name)
    return {name for name in names if (root / name).is_file()}


def problems(rows: dict[str, Row], root: Path) -> Iterator[str]:
    there = files_of(root, SOURCES)
    if missing := sorted(there - rows.keys()):
        yield "these files have no entry:"
        yield from (f"    {name}" for name in missing)
        yield "    An entry has the package that gets the file, and the issue that ports it. Take"
        yield "    those of a file next to it. For example:"
        command = f"python3 scripts/port/ledger.py set {missing[0]}"
        yield f"    {command} --package libs/lexer --issue 668"
    candidate = files_of(root, CANDIDATE)
    for name, row in sorted(rows.items()):
        if row.state == REMOVED:
            if name in there:
                yield f"{name}: the entry says `{REMOVED}`, but the file is there"
        elif name not in there:
            command = f"set {name} --state {REMOVED}" if row.state == EQUAL else "prune"
            yield f"{name}: there is no such file: python3 scripts/port/ledger.py {command}"
        manifests = {f"{CANDIDATE}/{row.package}/{name}" for name in MANIFEST}
        if row.state == EQUAL and manifests.isdisjoint(candidate):
            yield f"{name}: `{EQUAL}`, but {CANDIDATE}/{row.package} is no package"


def prune(rows: dict[str, Row], root: Path) -> list[str]:
    """The files that are gone. One that is equal has a partner, so its entry stays."""
    gone = rows.keys() - files_of(root, SOURCES)
    names = sorted(name for name in gone if rows[name].state not in (EQUAL, REMOVED))
    for name in names:
        del rows[name]
    return names


def change(rows: dict[str, Row], given: argparse.Namespace) -> None:
    for name in given.files:
        old = rows.get(name)
        state = given.state or (old.state if old else NOT_STARTED)
        package = given.package or (old.package if old else None)
        issue = given.issue or (old.issue if old else None)
        if issue is None:
            raise Unusable(f"{name}: a new entry needs `--issue`")
        value = Row(state, None if state == STAYS else package, issue)
        rows[name] = row_of(name, value._asdict())


# ---- The report ----


def lines_of(file: Path) -> int:
    return file.read_bytes().count(b"\n") if file.is_file() else 0


def table(rows: list[tuple[str, ...]]) -> Iterator[str]:
    widths = [max(map(len, column)) for column in zip(*rows)]
    for first, *others in rows:
        cells = (cell.rjust(width) for cell, width in zip(others, widths[1:]))
        yield "  ".join((first.ljust(widths[0]), *cells))


def status(rows: dict[str, Row], root: Path) -> Iterator[str]:
    lines = {
        name: 0 if row.state == REMOVED else lines_of(root / name) for name, row in rows.items()
    }
    whole = sum(lines.values())

    def cells(names: list[str]) -> tuple[str, str]:
        return str(len(names)), f"{sum(lines[it] for it in names):,}"

    report = [("state", "files", "lines", "share")]
    for state in STATES:
        names = [name for name, row in rows.items() if row.state == state]
        share = equal.percent(sum(lines[it] for it in names), whole)
        report.append((state, *cells(names), share))
    report.append(("all", *cells(list(rows)), equal.percent(whole, whole)))
    yield from table(report)
    yield ""
    is_open = {name: row for name, row in rows.items() if row.state in (NOT_STARTED, IN_WORK)}
    report = [("open for", "files", "lines")]
    for issue in sorted({row.issue for row in is_open.values()}):
        report.append((f"#{issue}", *cells([it for it in is_open if is_open[it].issue == issue])))
    yield from table(report)
    yield ""
    folder = root / corpora.CORPUS
    corpus = Corpus.read(folder)
    listed = equal.read_list((folder / equal.LIST).read_text(encoding="utf-8"), equal.LIST)
    shares = [("ratchet list", "pairs", "of", "share")]
    for command in equal.COMMANDS:
        pairs = sum(equal.covers(listed, equal.Pair(command, it)) for it in corpus.entries)
        entries = len(corpus.entries)
        shares.append((f"`{command}`", str(pairs), str(entries), equal.percent(pairs, entries)))
    yield from table(shares)


def main(arguments: list[str], root: Path = ROOT) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0], allow_abbrev=False)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("check")
    commands.add_parser("status")
    commands.add_parser("prune")
    setting = commands.add_parser("set")
    setting.add_argument("files", nargs="+", metavar="file")
    setting.add_argument("--state", choices=STATES)
    setting.add_argument("--package", help=f"a folder in {CANDIDATE}/, such as `libs/lexer`")
    setting.add_argument("--issue", type=int, help="the issue that ports the file")
    given = parser.parse_args(arguments)
    try:
        try:
            rows = read((root / LEDGER).read_text(encoding="utf-8"))
        except Unusable as error:
            raise Unusable(f"{LEDGER}: {error}") from error
        if given.command == "status":
            print("\n".join(status(rows, root)))
            return 0
        if given.command in ("set", "prune"):
            if given.command == "set":
                change(rows, given)
            else:
                print("\n".join(["port-ledger: left with their files:", *prune(rows, root)]))
            corpora.write(root / LEDGER, text_of(rows))
            return 0
        if found := list(problems(rows, root)):
            raise Unusable("\n".join([f"{LEDGER} is not true:", *found]))
        print(f"port-ledger-check: ok ({len(rows)} files)")
        return 0
    except Unusable as error:
        print(f"port-ledger: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
