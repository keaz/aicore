#!/usr/bin/env python3
"""The rules for the source of the new compiler in compiler/liyanac/ (#667).

    candidate.py rules --liyana PATH   formatted, nothing unused, no long function
                                   (`make port-rules-check`)
    candidate.py names             no text names a file, a function or a package of this
                                   repository (`make port-names-check`)

`docs/selfhost/port-plan.md` says why.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from collections.abc import Iterable, Iterator
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path, PurePosixPath
from typing import NamedTuple

import corpus as corpora
from corpus import MANIFEST, ROOT, Unusable
from ledger import CANDIDATE, files_of
from liyana_names import is_source

MOST_LINES = 150
# `make port-tables` writes them, so their functions are as long as the lists in the reference, and
# their texts are those of the reference.
GENERATED = (
    f"{CANDIDATE}/libs/tables/",
    f"{CANDIDATE}/libs/ast/src/nodes.liy",
    f"{CANDIDATE}/libs/ast/src/written.liy",
)
STD = "std/"
# The program may say its own name.
PROGRAM = "liyanac"


# ---- Form, unused code and long functions ----


def run(aic: str, *arguments: str, root: Path) -> subprocess.CompletedProcess[str]:
    command = [aic, *arguments]
    return subprocess.run(command, cwd=root, capture_output=True, text=True, encoding="utf-8")


def long_functions(aic: str, file: str, root: Path) -> Iterator[str]:
    done = run(aic, "metrics", file, root=root)
    if done.returncode:
        yield f"{file}: `liyana metrics` fails:\n{done.stdout}{done.stderr}".rstrip()
        return
    for function in json.loads(done.stdout)["functions"]:
        if function["lines"] > MOST_LINES:
            yield (
                f"{file}: `{function['name']}` has {function['lines']} lines, and a function has "
                f"at most {MOST_LINES}. Divide it"
            )


def problems_of_file(aic: str, file: str, root: Path) -> list[str]:
    found = []
    if run(aic, "fmt", "--check", file, root=root).returncode:
        found.append(f"{file}: not formatted, or wrong syntax. Run `liyana fmt {file}`")
    if not file.startswith(GENERATED):
        found += long_functions(aic, file, root)
    return found


def problems_of_check(aic: str, root: Path) -> list[str]:
    done = run(aic, "check", "--warn-unused", "--json", str(CANDIDATE), root=root)
    if done.returncode == 0 and json.loads(done.stdout) == []:
        return []
    shown = run(aic, "check", "--warn-unused", str(CANDIDATE), root=root)
    return [f"`liyana check --warn-unused {CANDIDATE}` has findings:\n{shown.stdout}{shown.stderr}"]


def rules(aic: str, root: Path) -> list[str]:
    files = sources_of(root)
    with ThreadPoolExecutor(min(4, os.cpu_count() or 1)) as pool:
        whole = pool.submit(problems_of_check, aic, root)
        found = list(pool.map(lambda file: problems_of_file(aic, file, root), files))
        return [*(it for problems in found for it in problems), *whole.result()]


def sources_of(root: Path) -> list[str]:
    files = sorted(it for it in files_of(root, str(CANDIDATE)) if is_source(it))
    if not files:
        raise Unusable(f"there is no source in {CANDIDATE}")
    return files


# ---- Names ----

# The parts of a source, in Liyana and in Rust, that matter to find its texts.
CODE = re.compile(
    r"""(?P<skip>//[^\n]*|'(?:\\.[^']*|[^'\\])')"""
    r"""|\bb?r(?P<marks>\#*)"(?P<raw>.*?)"(?P=marks)"""
    r"""|(?P<template>(?:\bf|\$)")"""
    r"""|"(?P<text>(?:\\.|[^"\\])*)\""""
    r"""|(?P<open>\{)|(?P<close>\})""",
    re.DOTALL | re.VERBOSE,
)
# The text of an f-string up to its end, or up to the next code in it.
TEMPLATE = re.compile(r"""(?P<part>(?:\\.|\{\{|[^"\\{])*)(?P<end>["{])""", re.DOTALL)
# The value that a format of Rust shows is code, too.
SHOWN = re.compile(r"\{\w*(?::[^{}]*)?\}")
RUST_TESTS = re.compile(r"^#\[cfg\(test\)\]\nmod \w+ \{.*", re.DOTALL | re.MULTILINE)
FUNCTION = re.compile(r"\bfn\s+(\w+)")
MODULE = re.compile(r"^\s*module\s+([\w.]+)\s*;", re.MULTILINE)
PACKAGE = re.compile(r'^\s*name\s*=\s*"([^"]+)"', re.MULTILINE)
# A path, a name with points, or a word.
WORD = re.compile(r"[\w.\-/]*\w")
ESCAPE = re.compile(r"\\(?:u\{[0-9a-fA-F]+\}|x[0-9a-fA-F]{2}|.)", re.DOTALL)


class Text(NamedTuple):
    line: int
    value: str


def texts_of(source: str) -> Iterator[Text]:
    """The texts of a source without their escapes, each with its line. The code in an f-string is
    no text, but the texts in that code are."""
    # For each f-string around this place: how many braces are open in its code.
    braces: list[int] = []
    at = 0
    while found := CODE.search(source, at):
        at = found.end()
        if found["open"] and braces:
            braces[-1] += 1
        elif found["close"] and braces and braces[-1]:
            braces[-1] -= 1
        elif found["template"] or (found["close"] and braces):
            if found["close"]:
                braces.pop()
            part = TEMPLATE.match(source, at)
            if part is None:
                return  # `liyana fmt` shows the error.
            yield Text(source.count("\n", 0, at) + 1, ESCAPE.sub(" ", part["part"]))
            at = part.end()
            if part["end"] == "{":
                braces.append(0)
        elif found["raw"] is not None:
            yield Text(source.count("\n", 0, found.start()) + 1, found["raw"])
        elif found["text"] is not None:
            line = source.count("\n", 0, found.start()) + 1
            yield Text(line, ESCAPE.sub(" ", found["text"]))


def words_of(text: str) -> set[str]:
    """Each path and each name in a text, and the parts of a name with points."""
    whole = {word.removeprefix("./") for word in WORD.findall(text)}
    return whole | {part for word in whole for part in re.split(r"[./\-]", word) if part}


class Names(NamedTuple):
    """What a text must not have, with the word for it in a message."""

    known: dict[str, str]
    folders: tuple[str, ...]

    def of(self, word: str) -> str | None:
        if word.startswith(self.folders):
            return "a path"
        return self.known.get(word)


def names_of(root: Path) -> Names:
    known: dict[str, str] = {}
    files = files_of(root, ".")
    for file in sorted(files):
        path = PurePosixPath(file)
        if file.startswith(STD):
            continue
        known[file] = "a file"
        if path.suffix:
            known.setdefault(path.name, "a file")
        if is_source(path):
            text = (root / file).read_text(encoding="utf-8", errors="replace")
            known |= dict.fromkeys(FUNCTION.findall(text), "a function")
            known |= dict.fromkeys(MODULE.findall(text), "a module")
        elif path.name in MANIFEST:
            text = (root / file).read_text(encoding="utf-8", errors="replace")
            known |= dict.fromkeys(PACKAGE.findall(text), "a package")
    for file in (root / corpora.CORPUS / corpora.TEXTS).glob("*.jsonl"):
        known |= dict.fromkeys(FUNCTION.findall(file.read_text(encoding="utf-8")), "a function")
    folders = {f"{PurePosixPath(it).parts[0]}/" for it in files if "/" in it} - {STD, "src/"}
    return Names(known, tuple(sorted(folders)))


def words_of_the_reference(root: Path) -> set[str]:
    """The candidate has the texts of the reference, and these name no source on purpose."""
    words: set[str] = set()
    for file in files_of(root, "src"):
        if file.endswith(".rs") and not file.endswith("tests.rs"):
            source = RUST_TESTS.sub("", (root / file).read_text(encoding="utf-8"))
            for text in texts_of(source):
                words |= words_of(SHOWN.sub(" ", text.value))
    return words


def names(root: Path) -> list[str]:
    forbidden, allowed = names_of(root), words_of_the_reference(root) | {PROGRAM}
    found = []
    for file in sources_of(root):
        if file.startswith(GENERATED):
            continue
        for text in texts_of((root / file).read_text(encoding="utf-8")):
            for word in sorted(words_of(text.value) - allowed):
                if what := forbidden.of(word):
                    found.append(f"{file}:{text.line}: a text has `{word}`, the name of {what}")
    return found


# ---- The commands ----


def report(what: str, found: Iterable[str]) -> int:
    if found := list(found):
        print(f"{what}: these rules are broken:", *found, sep="\n", file=sys.stderr)
        print("`docs/selfhost/port-plan.md` says what the rules are.", file=sys.stderr)
        return 1
    print(f"{what}: ok")
    return 0


def main(arguments: list[str], root: Path = ROOT) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0], allow_abbrev=False)
    commands = parser.add_subparsers(dest="command", required=True)
    checking = commands.add_parser("rules")
    checking.add_argument("--liyana", "--aic", dest="aic", required=True,
                          help="the reference, such as target/debug/liyana")
    commands.add_parser("names")
    given = parser.parse_args(arguments)
    try:
        if given.command == "rules":
            return report("port-rules-check", rules(os.path.abspath(given.aic), root))
        return report("port-names-check", names(root))
    except Unusable as error:
        print(f"candidate.py: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
