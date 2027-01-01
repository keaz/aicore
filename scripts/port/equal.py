#!/usr/bin/env python3
"""The comparison of two compilers: the same bytes for the same command and input (#662).

    equal.py list   check each pair of the ratchet list (`make port-equal`)
    equal.py all    check each pair of the corpus (`make port-equal-all`)
    equal.py prune  take the entries out of the list that left the corpus

A pair is a command and an entry of the corpus. It is equal when both compilers write the same
bytes to standard output and to standard error and have the same exit code.

`tests/port/equal.json` is the ratchet list: these pairs must be equal. It only grows. A commit
that takes a pair away says why in a line of its message, `Ratchet-Removed: <reason>`.
`tests/port/exceptions.json` has the pairs that may be different, each with a reason and an issue.
`docs/selfhost/port-plan.md` describes both.
"""

from __future__ import annotations

import argparse
import functools
import json
import math
import os
import queue
import re
import shlex
import shutil
import subprocess
import sys
import threading
import tomllib
from collections import Counter
from collections.abc import Iterable, Iterator
from pathlib import Path, PurePosixPath
from typing import Any, NamedTuple

import corpus as corpora
import liyana_names
from corpus import ENDINGS, MANIFEST, ROOT, WORKSPACE, Corpus, Repository, Unusable

# The commands that can be compared, as they are in the lists. Each one gets an input of the
# entry as its last argument, and must not write into the folder of the entry.
# docs/selfhost/port-interfaces.md describes what each one writes.
COMMANDS = (
    "tokens",
    "syntax",
    "names",
    "check",
    "check --json",
    "ast --json",
    "check --report-ownership=full --json",
    "check --show-checks=all --json",
    "check --trust --json",
    "ir --emit json",
    "build --emit-llvm",
    "build --emit-llvm -O0",
    "build --emit-llvm -O1",
    "build --emit-llvm -O2",
    "build --emit-llvm -O3",
)
# For runs in two folders: without it, a diagnostic has the whole path of a file.
RELATIVE = "--relative-paths"
LIST = "equal.json"
EXCEPTIONS = "exceptions.json"
# With more exceptions the comparison proves nothing: "When The Port Stops" in
# docs/selfhost/port-decision.md.
MOST_EXCEPTIONS = 20
# In the ratchet list: each entry of the corpus, also one that comes later.
EVERY = "*"
VERSION = 1
FOLDER = Path("target/port-equal")
# Some entries have very deep code. `ast --json` writes 7 GB for one of them, because each level
# has its own indentation, and that takes most of a minute.
TIMEOUT = 300
# Most entries are short, so the ratios of the corpus show how fast a compiler starts. The ratios
# of the files with at least so many bytes show how fast it works.
LARGE = 100_000
REASON = re.compile(r"^Ratchet-Removed: *\S", re.MULTILINE)
SHOWN = 10


class Pair(NamedTuple):
    command: str
    entry: str

    def __str__(self) -> str:
        return f"`{self.command}` for {self.entry}"


# ---- The two lists ----


def read_list(text: str, name: str) -> set[Pair]:
    """The pairs of the ratchet list. After a merge an entry can have two lines."""
    try:
        lines = json.loads(text, object_pairs_hook=lambda pairs: pairs)
        pairs = set()
        for entry, commands in lines:
            if entry == "version":
                if commands != VERSION:
                    raise Unusable(f"{name}: this tool reads version {VERSION}, not {commands}")
                continue
            if not isinstance(commands, list) or not all(isinstance(it, str) for it in commands):
                raise Unusable(f"{name}: {entry} needs a list of commands")
            pairs |= {Pair(command, entry) for command in commands}
        return pairs
    except (ValueError, TypeError) as error:
        raise Unusable(f"{name}: {error}") from error


def text_of_list(pairs: Iterable[Pair]) -> str:
    """One line for each entry, so that two branches that add pairs merge."""
    commands: dict[str, list[str]] = {}
    for pair in sorted(pairs):
        commands.setdefault(pair.entry, []).append(pair.command)
    lines = [f"{corpora.line(it)}: {corpora.line(commands[it])},\n" for it in sorted(commands)]
    # The last line is always the same, so each other line ends with a comma.
    return "{\n" + "".join(lines) + f'"version": {VERSION}\n}}\n'


def covers(pairs: set[Pair], pair: Pair) -> bool:
    return pair in pairs or Pair(pair.command, EVERY) in pairs


def read_exceptions(path: Path) -> dict[Pair, dict[str, Any]]:
    try:
        values = json.loads(path.read_text(encoding="utf-8"))
        found: dict[Pair, dict[str, Any]] = {}
        for value in values:
            pair = Pair(value["command"], value["entry"])
            if pair in found:
                raise Unusable(f"{path}: {pair} is there two times")
            if not isinstance(value["reason"], str) or not value["reason"].strip():
                raise Unusable(f"{path}: {pair} has no reason")
            issue = value["issue"]
            if type(issue) is not int or issue < 1:
                raise Unusable(f"{path}: {pair} needs the number of an issue")
            found[pair] = value
    except (OSError, ValueError, TypeError, KeyError) as error:
        raise Unusable(f"{path}: {error!r}") from error
    if len(found) > MOST_EXCEPTIONS:
        raise Unusable(
            f"{path}: {len(found)} exceptions, and {MOST_EXCEPTIONS} is the limit. With more, the "
            'comparison proves nothing: see "When The Port Stops" in docs/selfhost/port-decision.md'
        )
    return found


def unknown_pairs(name: str, pairs: Iterable[Pair], corpus: Corpus) -> Iterator[str]:
    for pair in sorted(pairs):
        if pair.command not in COMMANDS:
            yield f"{name}: {pair}: `equal.py` does not know this command"
        elif pair.entry not in corpus.entries and (pair.entry != EVERY or name == EXCEPTIONS):
            yield f"{name}: {pair}: the corpus has no such entry"


# ---- The ratchet: no pair leaves the list without a reason ----


class History:
    """The ratchet list in the commits of the repository."""

    def __init__(self, root: Path, file: Path):
        self.root = root
        self.list = file.as_posix()
        self.index = (file.parent / corpora.INDEX).as_posix()

    def git(self, *arguments: str) -> str:
        command = ["git", "-C", str(self.root), *arguments]
        done = subprocess.run(command, capture_output=True, text=True, encoding="utf-8")
        if done.returncode:
            raise Unusable(f"{shlex.join(command)}: {done.stderr.strip()}")
        return done.stdout

    @functools.cache
    def pairs(self, commit: str) -> set[Pair]:
        text = self.file(commit, self.list)
        return set() if text is None else read_list(text, f"{commit}:{self.list}")

    def entries(self, commit: str) -> set[str]:
        return set(json.loads(self.file(commit, self.index) or "{}"))

    def file(self, commit: str, name: str) -> str | None:
        """The text of a file in a commit. `ls-tree` prints `<mode> blob <object>` and its name."""
        found = self.git("ls-tree", commit, "--", name)
        return self.git("cat-file", "blob", found.split()[2]) if found else None

    def problems(self, now: set[Pair], entries: Iterable[str]) -> Iterator[str]:
        """The pairs that a commit took away without a reason, and those that a change takes away."""
        head, is_shallow = self.git("rev-parse", "HEAD", "--is-shallow-repository").split()
        if is_shallow == "true":
            raise Unusable(
                "this clone has only a part of the history, so nobody knows whether a pair left "
                "the ratchet list. Run `git fetch --unshallow`"
            )
        # Each commit with another list than one of its parents.
        log = self.git("log", "--full-history", "--format=%H %P", head, "--", self.list)
        for line in log.splitlines():
            commit, *parents = line.split()
            before = self.before(parents)
            if lost := self.lost(before, self.pairs(commit), lambda: self.entries(commit)):
                if not REASON.search(self.git("log", "-1", "--format=%B", commit)):
                    yield from self.message(f"commit {commit[:10]}", lost)
        if lost := self.lost(self.pairs(head), now, lambda: set(entries)):
            yield from self.message("the change that is not committed", lost)

    def before(self, parents: list[str]) -> set[Pair]:
        """What a commit has to keep. A merge keeps what each side has or added."""
        lists = [self.pairs(parent) for parent in parents]
        if len(lists) < 2:
            return lists[0] if lists else set()
        bases = self.git("merge-base", "--octopus", *parents).split()
        old = self.pairs(bases[0]) if bases else set()
        return {
            pair
            for pair in set().union(*lists)
            if not covers(old, pair) or all(covers(pairs, pair) for pairs in lists)
        }

    @staticmethod
    def lost(before: set[Pair], after: set[Pair], entries: Any) -> list[Pair]:
        """A pair can leave together with its entry of the corpus."""
        lost = [pair for pair in sorted(before) if not covers(after, pair)]
        there = entries() if lost else set()
        return [pair for pair in lost if pair.entry == EVERY or pair.entry in there]

    def message(self, who: str, lost: list[Pair]) -> Iterator[str]:
        yield f"{LIST}: {who} takes {number(len(lost), 'pair')} out of the ratchet list:"
        yield from (f"    {pair}" for pair in lost[:SHOWN])
        if len(lost) > SHOWN:
            yield f"    and {len(lost) - SHOWN} more"
        yield "    The list only grows. Put them back, or say why in the message of the commit:"
        yield "    Ratchet-Removed: <reason>"


# ---- The inputs of an entry ----


def inputs_of(files: Iterable[str], text: Any) -> list[str]:
    """What a compiler gets for an entry with these files, below its folder.

    That is its package, or each one when it has more. A package without a program and a folder
    without `main.liy` have no file where a compiler starts, so each source is an input.
    `text` gives the text of a file.
    """
    files = sorted(files)
    sources = [file for file in files if file.endswith(ENDINGS)]
    manifests = [file for file in files if PurePosixPath(file).name in MANIFEST]
    packages = {str(PurePosixPath(file).parent): file for file in manifests}
    found = ["."] if set(WORKSPACE) & set(files) else []
    if not packages:
        names = [f"{stem}{ending}" for stem in ("main", "src/main") for ending in ENDINGS]
        main = [file for file in names if file in files]
        return found + (main[:1] or sources)
    of_package: dict[str, list[str]] = {folder: [] for folder in packages}
    for source in sources:
        around = [str(it) for it in PurePosixPath(source).parents if str(it) in packages]
        if around:
            of_package[around[0]].append(source)
    for folder, own in sorted(of_package.items()):
        if folder not in found:
            found.append(folder)
        if not set(mains_of(text(packages[folder]), folder)) & set(own):
            found += own
    return found


def mains_of(manifest: bytes, folder: str) -> list[str]:
    """The file that the manifest names, or both names that it can have without this line."""
    try:
        main = tomllib.loads(manifest.decode()).get("package", {}).get("main")
        names = [f"src/main{ending}" for ending in ENDINGS] if main is None else [main]
        return [str(PurePosixPath(folder) / name) for name in names]
    except (ValueError, AttributeError, TypeError):
        # The compiler reports the error of the manifest.
        return []


class Inputs:
    """The folder and the inputs of each entry. The own entries of the corpus become files."""

    def __init__(self, corpus: Corpus, repository: Repository, folder: Path):
        self.corpus = corpus
        self.repository = repository
        self.folder = folder

    def write(self, names: set[str]) -> None:
        shutil.rmtree(self.folder, ignore_errors=True)
        chosen = Corpus(self.corpus.folder)
        chosen.entries = {name: self.corpus.entries[name] for name in names}
        corpora.extract(chosen, self.repository, self.folder)

    def of(self, name: str) -> tuple[Path, list[str]]:
        files = self.corpus.entries[name].files
        if files is None:
            return self.repository.root, [name]
        folder = self.folder / name
        return folder, inputs_of(files, lambda file: (folder / file).read_bytes())


# ---- The runs ----


class Options(NamedTuple):
    reference: list[str]
    candidate: list[str]
    jobs: int
    timeout: float


class Places(NamedTuple):
    """Where each compiler runs. That is the same folder, or one in each of two checkouts."""

    reference: Inputs
    candidate: Inputs

    def write(self, names: set[str]) -> None:
        for inputs in {id(it): it for it in self}.values():
            inputs.write(names)


def environment(root: Path) -> dict[str, str]:
    """Both compilers use the `std` of this repository, and no setting of the user."""
    kept = {name: it for name, it in os.environ.items() if not liyana_names.is_setting(name)}
    std = liyana_names.for_any_compiler({"STD_ROOT": str(root / "std")})
    return kept | std | {"PYTHONDONTWRITEBYTECODE": "1"}


def warm_up(options: Options, variables: dict[str, str]) -> None:
    """The first start of a new program is slow: macOS checks the file. No pair pays for it."""
    for command in (options.reference, options.candidate):
        try:
            subprocess.run(
                [*command, "--version"],
                env=variables,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                timeout=options.timeout,
            )
        except subprocess.TimeoutExpired:
            pass  # Its pairs show it.


def run_pairs(pairs: list[Pair], places: Places, options: Options, folder: Path) -> dict[str, Any]:
    """Runs both compilers for each pair, `jobs` pairs at the same time."""
    tasks: queue.SimpleQueue[int] = queue.SimpleQueue()
    for at in range(len(pairs)):
        tasks.put(at)
    results: list[dict[str, Any] | None] = [None] * len(pairs)
    least: list[int] = []
    problems: list[str] = []

    def work(name: str) -> None:
        program = [sys.executable, "-S", str(Path(__file__).with_name("measure.py"))]
        with subprocess.Popen(
            [*program, str(folder / name)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            env=environment(places.reference.repository.root),
            text=True,
            encoding="utf-8",
        ) as process:
            least.append(json.loads(process.stdout.readline())["least_peak"])
            while not problems:
                try:
                    at = tasks.get_nowait()
                except queue.Empty:
                    break
                pair = pairs[at]
                task = {
                    "number": at,
                    "timeout": options.timeout,
                    "candidate_first": at % 2 == 1,
                }
                for side, inputs, compiler in zip(places._fields, places, options):
                    where, task["inputs"] = inputs.of(pair.entry)
                    task[side] = {
                        "command": [*compiler, *pair.command.split()],
                        "folder": str(where),
                        "std": str(inputs.repository.root / "std"),
                    }
                process.stdin.write(json.dumps(task) + "\n")
                process.stdin.flush()
                answer = process.stdout.readline()
                if not answer:
                    problems.append(f"{pair}: the measurement stopped, see the error above")
                    break
                results[at] = json.loads(answer)
            process.stdin.close()

    def guarded(name: str) -> None:
        try:
            work(name)
        except Exception as error:  # A thread cannot give it to the caller.
            problems.append(f"{type(error).__name__}: {error}")

    names = [f"job-{at}" for at in range(min(options.jobs, len(pairs)))]
    threads = [threading.Thread(target=guarded, args=(name,)) for name in names]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    for name in names:
        shutil.rmtree(folder / name, ignore_errors=True)
    if problems:
        raise Unusable("\n".join(problems))
    return {"results": results, "least_peak": max(least, default=0)}


# ---- The report ----


def ratio(candidate: float, reference: float) -> float | None:
    return candidate / reference if reference else None


def bytes_of_files(corpus: Corpus, root: Path) -> dict[str, int]:
    """The size of each entry that is one file."""
    return {
        name: sum(map(len, entry.files.values()))
        if entry.files is not None
        else (root / name).stat().st_size
        for name, entry in corpus.entries.items()
        if entry.kind == "file"
    }


def sums_of(results: list[dict[str, Any]]) -> dict[str, Any]:
    """What both compilers need for these pairs, and the two ratios."""
    sides = {
        side: {
            "seconds": sum(it[side]["seconds"] for it in results),
            "sum_of_peaks": sum(it[side]["peak"] for it in results),
            "highest_peak": max((it[side]["peak"] for it in results), default=0),
        }
        for side in ("reference", "candidate")
    }
    reference, candidate = sides["reference"], sides["candidate"]
    return {
        "sides": sides,
        "time_ratio": ratio(candidate["seconds"], reference["seconds"]),
        "memory_ratio": ratio(candidate["sum_of_peaks"], reference["sum_of_peaks"]),
    }


def report_of(
    pairs: list[Pair],
    ran: dict[str, Any],
    exceptions: Iterable[Pair],
    options: Options,
    sizes: dict[str, int],
) -> dict[str, Any]:
    results = ran["results"]
    commands: dict[str, Any] = {}
    for pair, result in zip(pairs, results):
        of = commands.setdefault(pair.command, {"pairs": 0, "equal": 0, "reference_exit": Counter()})
        of["pairs"] += 1
        of["equal"] += result["difference"] is None
        of["reference_exit"].update(str(code) for code in result["reference"]["exit"])
    for of in commands.values():
        of["share"] = of["equal"] / of["pairs"]
    excepted = set(exceptions)
    large = [it for pair, it in zip(pairs, results) if sizes.get(pair.entry, 0) >= LARGE]
    return {
        "version": VERSION,
        "reference": options.reference,
        "candidate": options.candidate,
        "jobs": options.jobs,
        "commands": commands,
        **sums_of(results),
        "large": {"least_bytes": LARGE, "pairs": len(large), **sums_of(large)},
        # Linux reports no lower peak than this.
        "least_peak": ran["least_peak"],
        "pairs": [
            {
                "command": pair.command,
                "entry": pair.entry,
                "equal": result["difference"] is None,
                "exception": pair in excepted,
                "difference": result["difference"],
                "reference": result["reference"],
                "candidate": result["candidate"],
            }
            for pair, result in zip(pairs, results)
        ],
    }


def percent(part: int, whole: int) -> str:
    """Two digits, and never 100 when a pair is missing."""
    return f"{math.floor(part * 10_000 / whole) / 100:.2f} %"


def number(count: int, noun: str) -> str:
    return f"{count} {noun}" + ("" if count == 1 else "s")


def explained(value: dict[str, Any], options: Options, inputs: Inputs) -> Iterator[str]:
    """One different pair: its name, the first difference, and how to see it."""
    found = value["difference"]
    pair = Pair(value["command"], value["entry"])
    line = f", line {found['line']}" if "line" in found else ""
    yield f"{pair}: {found['what']}{line}"
    yield f"    reference: {found['reference']}"
    yield f"    candidate: {found['candidate']}"
    for side, text in found.get("end", {}).items():
        yield f"    the {side} ended with {text}"
    where, _ = inputs.of(pair.entry)
    command = [*options.candidate, *pair.command.split(), found["input"]]
    yield f"    cd {shlex.quote(str(where))} && {shlex.join(command)}"


def print_summary(report: dict[str, Any]) -> None:
    for command, of in sorted(report["commands"].items()):
        codes = ", ".join(f"{code}: {n}" for code, n in sorted(of["reference_exit"].items()))
        print(
            f"port-equal: `{command}`: {of['equal']} of {of['pairs']} pairs are equal "
            f"({percent(of['equal'], of['pairs'])}); exit codes of the reference: {codes}"
        )
    large = report["large"]
    parts = [("all pairs", report)]
    if large["pairs"]:
        parts.append((f"{large['pairs']} pairs from {LARGE // 1000} KB", large))
    for which, of in parts:
        for what, key, name, unit, size in (
            ("time", "seconds", "time_ratio", "s", 1),
            ("peak memory", "sum_of_peaks", "memory_ratio", "MB", 1e6),
        ):
            print(
                f"port-equal: {what} of {which}: "
                f"reference {of['sides']['reference'][key] / size:.1f} {unit}, "
                f"candidate {of['sides']['candidate'][key] / size:.1f} {unit}, ratio {of[name]:.3f}"
            )


def problems_of_report(
    report: dict[str, Any], limits: dict[str, float | None], inputs: Inputs, options: Options
) -> list[str]:
    problems = []
    different = [it for it in report["pairs"] if not it["equal"] and not it["exception"]]
    for value in different[:SHOWN]:
        problems += explained(value, options, inputs)
    if len(different) > SHOWN:
        problems.append(f"{len(different) - SHOWN} more pairs are different, see the report")
    for value in report["pairs"]:
        if value["equal"] and value["exception"]:
            pair = Pair(value["command"], value["entry"])
            problems.append(f"{EXCEPTIONS}: {pair} is equal, so take the exception away")
    for name, limit in limits.items():
        what = name.replace("_", " ")
        for of, which in ((report, ""), (report["large"], " of the large files")):
            if limit is not None and of[name] is not None and of[name] > limit:
                problems.append(f"the {what}{which} is {of[name]:.3f}, and the limit is {limit:g}")
    return problems


# ---- The commands of this tool ----


def command_line(text: str) -> list[str]:
    """The words of a compiler command. The program gets its whole path."""
    words = shlex.split(text)
    program = shutil.which(words[0]) if words else None
    if program is None:
        raise Unusable(f"there is no program `{text}`. For `target/debug/liyana`, run `make build`")
    # The other words can be files too, such as the script of an interpreter.
    others = [str(Path(it).absolute()) if Path(it).is_file() else it for it in words[1:]]
    return [str(Path(program).absolute()), *others]


def with_new_pairs(listed: set[Pair], report: dict[str, Any], corpus: Corpus) -> set[Pair]:
    """The list with the equal pairs of a run. `*` when no entry is missing."""
    listed = set(listed)
    for command in report["commands"]:
        if Pair(command, EVERY) in listed:
            continue
        of = [it for it in report["pairs"] if it["command"] == command]
        done = {it["entry"] for it in of if it["equal"] or it["exception"]}
        if done == corpus.entries.keys():
            listed = {pair for pair in listed if pair.command != command}
            listed.add(Pair(command, EVERY))
        else:
            listed |= {Pair(command, it["entry"]) for it in of if it["equal"]}
    return listed


def main(arguments: list[str], root: Path = ROOT) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0], allow_abbrev=False)
    commands = parser.add_subparsers(dest="what", required=True)
    for name in ("list", "all"):
        running = commands.add_parser(name)
        running.add_argument("--reference", required=True, help="the command of the compiler")
        running.add_argument("--candidate", required=True, help="the command of the other one")
        running.add_argument("--jobs", type=int, default=os.cpu_count() or 1)
        running.add_argument("--timeout", type=float, default=TIMEOUT, help="seconds for one run")
        running.add_argument("--time-limit", type=float, help="the highest ratio of the times")
        running.add_argument("--memory-limit", type=float, help="the same for the peak memory")
        running.add_argument("--report", type=Path, default=root / FOLDER / "report.json")
        if name == "all":
            running.add_argument("--command", action="append", choices=COMMANDS)
            running.add_argument(
                "--add", action="store_true", help="add the equal pairs to the ratchet list"
            )
            running.add_argument(
                "--second-folder",
                type=Path,
                metavar="CHECKOUT",
                help="run the candidate in this other checkout of the same commit, "
                f"and both compilers with {RELATIVE}",
            )
    commands.add_parser("prune")
    given = parser.parse_args(arguments)
    try:
        return run(given, root)
    except Unusable as error:
        sys.stdout.flush()
        print(f"port-equal: {error}", file=sys.stderr)
        return 1


def run(given: argparse.Namespace, root: Path) -> int:
    folder = root / corpora.CORPUS
    file = folder / LIST
    listed = read_list(file.read_text(encoding="utf-8"), LIST)
    corpus = Corpus.read(folder)
    if given.what == "prune":
        kept = {it for it in listed if it.entry == EVERY or it.entry in corpus.entries}
        corpora.write(file, text_of_list(kept))
        print(f"port-equal: {number(len(listed - kept), 'pair')} left with their entries")
        return 0
    exceptions = read_exceptions(folder / EXCEPTIONS)
    problems = [
        *unknown_pairs(LIST, listed, corpus),
        *unknown_pairs(EXCEPTIONS, exceptions, corpus),
        *History(root, corpora.CORPUS / LIST).problems(listed, corpus.entries),
    ]
    if any("no such entry" in problem for problem in problems):
        problems.append("For entries that left the corpus: python3 scripts/port/equal.py prune")
    if problems:
        raise Unusable("\n".join(problems))
    if given.what == "all":
        pairs = [Pair(it, name) for it in given.command or COMMANDS for name in corpus.entries]
    else:
        pairs = [it for it in listed if it.entry != EVERY]
        every = [it.command for it in listed if it.entry == EVERY]
        pairs += [Pair(it, name) for it in every for name in corpus.entries]
    pairs = sorted(set(pairs))
    if not pairs:
        print("port-equal: ok, the ratchet list has no pair yet")
        return 0
    if given.jobs < 1 or given.timeout <= 0:
        raise Unusable("`--jobs` and `--timeout` need a number above zero")
    options = Options(
        command_line(given.reference), command_line(given.candidate), given.jobs, given.timeout
    )
    if options.reference == options.candidate:
        if given.what == "list":
            raise Unusable(
                "the reference is on both sides, and that proves nothing for the pairs of the "
                "ratchet list. Name the candidate, for example `make port-equal CANDIDATE=<file>`"
            )
        print("port-equal: the reference is on both sides: are its bytes the same in two runs?")
    work = root / FOLDER
    inputs = Inputs(corpus, Repository(root), work / "entries")
    places = Places(inputs, inputs)
    if given.what == "all" and given.second_folder:
        second = given.second_folder.resolve()
        if second == root.resolve() or not (second / "std").is_dir():
            raise Unusable(f"{second} is not another checkout of this repository")
        places = Places(inputs, Inputs(corpus, Repository(second), second / FOLDER / "entries"))
        both = [[*it, RELATIVE] for it in (options.reference, options.candidate)]
        options = options._replace(reference=both[0], candidate=both[1])
    places.write({pair.entry for pair in pairs})
    warm_up(options, environment(root))
    ran = run_pairs(pairs, places, options, work)
    report = report_of(pairs, ran, exceptions, options, bytes_of_files(corpus, root))
    given.report.parent.mkdir(parents=True, exist_ok=True)
    corpora.write(given.report, json.dumps(report, indent=1) + "\n")
    print_summary(report)
    print(f"port-equal: the report is {given.report}")
    if given.what == "all" and given.add:
        new = with_new_pairs(listed, report, corpus)
        corpora.write(file, text_of_list(new))
        print(f"port-equal: {number(len(new - listed), 'new line')} in {file}")
    limits = {"time_ratio": given.time_limit, "memory_ratio": given.memory_limit}
    if problems := problems_of_report(report, limits, places.candidate, options):
        raise Unusable("not equal:\n" + "\n".join(problems))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
