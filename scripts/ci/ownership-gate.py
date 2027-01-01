#!/usr/bin/env python3
"""Compares what some programs can do with memory with reports that a person reviewed.

    ownership-gate.py                compare this build with benchmarks/memory/ownership/
    ownership-gate.py --against REF  also compare with the commit where this branch left REF
    ownership-gate.py --update       write the reports of this build, and print what changed

`liyana check --report-ownership=full` says for each function which operations it can do and
which values get a second owner, and `liyana diff --ownership` compares two such reports.
Both only read the source, so this gate runs no program. The programs are those of
`memory-counts.py`, which counts what they really do.

Each program gets a verdict: worse, review, better, changed, same, or not compared with
the reason. Two kinds of findings can stop a build, because they make a program slow or
hide why it is slow:

- a second owner that a loop makes on every turn, and that it did not make before
- an operation that was absent and that nobody knows now, or one more reason for that

The last line and `target/e8/ownership.json` have the result:

- passed: every program was compared, and there is no finding of these two kinds.
- failed: there is one.
- unmeasured: there is no verdict for a program.
- skipped: this is another system than Linux or macOS.

The last three only warn. With LIYANA_REQUIRE_OWNERSHIP=1 they are an error. The gate also
fails without that variable when there are no reviewed reports, or when it stops itself.
`benchmarks/memory/exceptions.json` can accept a finding until a day.

`--against` makes two more comparisons. The reviewed reports of the older commit show what
a change of them hides. And the modules of `std` in both versions, read by this compiler,
show what a change of `std` costs. docs/verification-quality/memory-gates.md has more.
"""

from __future__ import annotations

import argparse
import json
import platform
import subprocess
import sys
import tempfile
from collections.abc import Iterable
from pathlib import Path
from typing import NamedTuple

import example_programs as examples
import liyana_names
from exemptions import Exemption, Exemptions
from gate_report import (
    OlderCommit,
    Result,
    ReviewGate,
    Unusable,
    first_error,
    is_on_github,
    markdown_cell,
    write_summary,
)

ROOT = examples.ROOT
FOLDERS = ("benchmarks/memory/counts", "benchmarks/memory/speed")
REVIEWED = "benchmarks/memory/ownership"
RESULTS = ROOT / "target/e8/ownership.json"
COMMAND = "python3 scripts/ci/ownership-gate.py"
STD = "std"

SHOWN_FUNCTIONS = 8

# The verdicts of `liyana diff --ownership`, and the word for a program that has one.
WORDS = {
    "worse": "worse",
    "review": "review",
    "better": "better",
    "added": "changed",
    "removed": "changed",
}
# From the one that matters most.
ORDER = ("not compared", "worse", "review", "better", "changed", "same")

# The kinds of changes that can stop a build. A second owner only does so in a loop.
STOPPING = ("share_added", "answer_lost", "reason_added")

# What a change means, by its `kind`.
MEANINGS = {
    "share_added": "a second owner",
    "share_removed": "a second owner less",
    "share_left_loop": "a second owner that no loop makes any more",
    "parameter_mode_changed": "another way to take a parameter",
    "operation_added": "new",
    "operation_removed": "gone",
    "answer_lost": "nobody knows any more",
    "answer_gained": "known to be absent now",
    "reason_added": "one more reason why nobody knows the answers",
    "place_added": "one more place",
    "place_removed": "one place less",
    "place_changed": "a place that changed",
    "share_count_changed": "another number of second owners",
}


class NotCompared(Exception):
    """Why a program has no verdict."""


class Verdict(NamedTuple):
    word: str
    reason: str = ""
    # The functions of `liyana diff --ownership`, the worst first. `can_stop` has the kinds of
    # findings that can stop a build, and `accepted` the exceptions for such findings.
    functions: list[dict] = []
    # What made a program worse: `the compiler`, `std`, or both.
    cause: str = ""

    def stopping(self) -> list[str]:
        return [function["key"] for function in self.functions if function["can_stop"]]


# ---------------------------------------------------------------------------------------
# The reports


def make_report(aic: str, source: Path, std: Path | None = None) -> bytes:
    """The ownership report of a program, or of a module of `std`."""
    env = {"LIYANA_STD_ROOT": str(std)} if std else None
    options = ("--report-ownership=full", "--json")
    with tempfile.TemporaryDirectory(prefix="liyana-ownership.") as scratch:
        try:
            result = examples.run_aic(
                aic, "check", str(source), *options, scratch=Path(scratch), env=env
            )
        except subprocess.TimeoutExpired as error:
            raise NotCompared(f"`liyana check` did not end after {error.timeout:.0f} s") from error
    if result.returncode != 0:
        raise NotCompared(f"`liyana check` ended with {result.returncode}: {problem(result)}")
    return result.stdout


def problem(result: subprocess.CompletedProcess[bytes]) -> str:
    """The first error of a check. A warning can come before it."""
    try:
        diagnostics = json.loads(result.stdout)["diagnostics"]
        error = next(it for it in diagnostics if it["severity"] == "error")
        return f"{error['code']}: {error['message']}"
    except (ValueError, KeyError, StopIteration, TypeError):
        return first_error(result)


def make_reports(
    aic: str, sources: dict[str, Path], jobs: int, std: Path | None = None
) -> dict[str, bytes | NotCompared]:
    def one(source: Path) -> bytes | NotCompared:
        try:
            return make_report(aic, source, std)
        except NotCompared as reason:
            return reason

    # To the end of the results: `map_parallel` takes an early end for a stop of the gate.
    return dict(zip(sources, list(examples.map_parallel(one, sources.values(), jobs))))


def readable(value: object, indent: int = 0) -> str:
    """JSON with a line for everything that fits into one, so that a diff is easy to read."""
    line = json.dumps(value, ensure_ascii=False)
    if not isinstance(value, (dict, list)) or indent + len(line) <= 120 and indent > 0:
        return line
    inner = " " * (indent + 2)
    if isinstance(value, dict):
        parts = [
            f"{inner}{json.dumps(name)}: {readable(it, indent + 2)}" for name, it in value.items()
        ]
        start, end = "{}"
    else:
        parts = [f"{inner}{readable(it, indent + 2)}" for it in value]
        start, end = "[]"
    return "\n".join((start, ",\n".join(parts), " " * indent + end))


# ---------------------------------------------------------------------------------------
# Comparing


def stopping_kinds(function: dict) -> list[str]:
    # `liyana diff` is not sure that this is the function of before.
    if function.get("match") == "maybe_renamed":
        return []
    kinds = [
        change["kind"]
        for change in function.get("changes", ())
        if change["kind"] in STOPPING
        and (change["kind"] != "share_added" or change["new"]["in_loop"])
    ]
    return list(dict.fromkeys(kinds))


def accept(
    exemptions: Exemptions, among: list[Exemption], verdicts: dict[str, Verdict]
) -> dict[str, Verdict]:
    """The verdicts without the findings that one of these exceptions accepts."""

    def one(program: str, function: dict) -> dict:
        # An exception for a function also counts for its callers.
        names = {function["key"], function.get("begins_in")}
        found = {
            kind: exemptions.find(program, names, kind, among) for kind in function["can_stop"]
        }
        return function | {
            "can_stop": [kind for kind, it in found.items() if it is None],
            "accepted": [it._asdict() for it in found.values() if it],
        }

    return {
        name: it._replace(functions=[one(name, function) for function in it.functions])
        for name, it in verdicts.items()
    }


def verdict_of_functions(functions: list[dict]) -> Verdict:
    words = {WORDS[function["verdict"]] for function in functions}
    return Verdict(next((word for word in ORDER if word in words), "same"), "", functions)


def compare(aic: str, before: bytes | NotCompared | None, now: bytes | NotCompared) -> Verdict:
    if before is None:
        return Verdict("not compared", f"no reviewed report, `{COMMAND} --update` writes it")
    for report in (before, now):
        if isinstance(report, NotCompared):
            return Verdict("not compared", str(report))
    if before == now:
        return Verdict("same")
    with tempfile.TemporaryDirectory(prefix="liyana-ownership.") as folder:
        scratch = Path(folder)
        (scratch / "before.json").write_bytes(before)
        (scratch / "now.json").write_bytes(now)
        files = ("--before", str(scratch / "before.json"), "--after", str(scratch / "now.json"))
        try:
            result = examples.run_aic(aic, "diff", "--ownership", *files, "--json", scratch=scratch)
        except subprocess.TimeoutExpired as error:
            return Verdict("not compared", f"`liyana diff` did not end after {error.timeout:.0f} s")
    try:
        comparison = json.loads(result.stdout)
        version = comparison["schema_version"]
    except (ValueError, KeyError, TypeError):
        reason = f"`liyana diff` ended with {result.returncode}: {first_error(result)}"
        return Verdict("not compared", reason)
    if version.split(".")[0] != "1":
        return Verdict("not compared", f"the comparison has the form {version}, this needs 1.x")
    if not comparison["ok"]:
        error = comparison["error"]
        return Verdict("not compared", f"{error['code']}: {error['message']}")
    # The others only have another name.
    functions = [it for it in comparison["functions"] if it["verdict"] in WORDS]
    verdict = verdict_of_functions([
        it | {"can_stop": stopping_kinds(it), "accepted": []} for it in functions
    ])
    if verdict.word == "worse" and comparison["same_source"]:
        return verdict._replace(cause="the compiler")
    return verdict


def compare_all(
    aic: str,
    before: dict[str, bytes | NotCompared],
    now: dict[str, bytes | NotCompared],
    jobs: int,
) -> dict[str, Verdict]:
    names = sorted(before.keys() | now.keys())
    gone = NotCompared("the program is gone, but it has a reviewed report")

    def one(name: str) -> Verdict:
        return compare(aic, before.get(name), now.get(name, gone))

    return dict(zip(names, list(examples.map_parallel(one, names, jobs))))


def result_of(verdicts: Iterable[tuple[str, Verdict]]) -> tuple[str, str]:
    verdicts = dict(verdicts)
    stopping = [name for name, verdict in verdicts.items() if verdict.stopping()]
    missing = [name for name, verdict in verdicts.items() if verdict.word == "not compared"]
    if stopping:
        what = "a new second owner in a loop, or an answer that nobody knows any more"
        return "failed", f"{what}, in {', '.join(stopping)}"
    if missing:
        return "unmeasured", f"no verdict for {', '.join(missing)}"
    return "passed", f"{len(verdicts)} programs: {numbers(verdicts)}"


def numbers(verdicts: dict[str, Verdict]) -> str:
    words = [verdict.word for verdict in verdicts.values()]
    return ", ".join(f"{words.count(word)} {word}" for word in reversed(ORDER) if word in words)


# ---------------------------------------------------------------------------------------
# Output


def in_repository(program: str, file: str) -> str:
    """The report names a file from the folder of the program, and one of `std` from the
    root of the repository."""
    return file if file.startswith(f"{STD}/") else (Path(program).parent / file).as_posix()


def shown_change(program: str, change: dict) -> str:
    text = MEANINGS.get(change["kind"], change["kind"])
    now = change.get("new") or change.get("old")
    if change["kind"].startswith("share_") and isinstance(now, dict):
        keeper = now["kept_by"]
        name = f" `{keeper['name']}`" if keeper["name"] else ""
        loop = " on every turn of a loop" if now["in_loop"] else ""
        text += f"{loop}: {now['value']}, kept by the {keeper['kind'].replace('_', ' ')}{name}"
    elif change["kind"] == "parameter_mode_changed":
        text += f": it {now['mode']} `{now['name']}`"
    elif change.get("operations"):
        text += f": {', '.join(change['operations'])}"
    if reasons := change.get("reasons"):
        names = [" ".join(filter(None, (it["reason"], it.get("name")))) for it in reasons]
        text += f" ({', '.join(dict.fromkeys(names))})"
    steps = change.get("way", {}).get("steps") or [{}]
    if at := steps[-1].get("at"):
        file = in_repository(program, at["file"])
        text += f", at {file}:{at['line']}:{at['column']}"
    return text


def groups(functions: list[dict]) -> list[list[dict]]:
    """The functions with one cause together, the one with the cause first. The callers of a
    function that got worse are worse too."""
    found: dict[str, list[dict]] = {}
    for function in functions:
        found.setdefault(function.get("begins_in") or function["key"], []).append(function)
    for cause, group in found.items():
        group.sort(key=lambda it: it["key"] != cause)
    return list(found.values())


def shown_functions(program: str, verdict: Verdict) -> list[tuple[str, str]]:
    """For each group of functions: where it is, and what changed."""
    lines = []
    for first, *callers in groups(verdict.functions):
        changes = first.get("changes")
        what = shown_change(program, changes[0]) if changes else f"{first['verdict']}"
        if changes and len(changes) > 1:
            what += f", and {len(changes) - 1} more"
        if callers:
            what += f"; also in {', '.join(it['key'] for it in callers)}"
        if any(it["can_stop"] for it in (first, *callers)):
            what += " (can stop a build)"
        accepted = [Exemption(**it).text() for one in (first, *callers) for it in one["accepted"]]
        what += "".join(f" ({text})" for text in dict.fromkeys(accepted))
        place = f"{in_repository(program, first['file'])}:{first['line']}"
        lines.append((f"{place} {first['key']}", f"{first['verdict']}: {what}"))
    return lines


def print_verdict(program: str, verdict: Verdict) -> None:
    reason = f": {verdict.reason}" if verdict.reason else ""
    cause = f", because of {verdict.cause}" if verdict.cause else ""
    word = verdict.word if verdict.word == "same" else verdict.word.upper()
    print(f"  {word:12} {program}{reason}{cause}")
    lines = shown_functions(program, verdict)
    for place, what in lines[:SHOWN_FUNCTIONS]:
        print(f"    {place}\n      {what}")
    if len(lines) > SHOWN_FUNCTIONS:
        print(f"    and {len(lines) - SHOWN_FUNCTIONS} more functions, see {RESULTS.name}")


def commands(title: str, program: str) -> list[str]:
    """How a person gets the same comparison."""
    if title == REVIEWED:
        before = f"{REVIEWED}/{Path(program).stem}.json"
    elif program == STD:
        return []
    else:
        before = "before.json"
    lines = [
        f"liyana check {program} --report-ownership=full --json > now.json",
        f"liyana diff --ownership --before {before} --after now.json",
    ]
    if before == "before.json":
        file = f"{REVIEWED}/{Path(program).stem}.json"
        lines.insert(0, f"git show {title.split()[-1]}:{file} > before.json")
    return lines


def as_json(title: str, program: str, verdict: Verdict) -> dict:
    return {
        "verdict": verdict.word.replace(" ", "_"),
        "reason": verdict.reason or None,
        "cause": verdict.cause or None,
        "can_stop": verdict.stopping(),
        "functions": verdict.functions,
        "commands": commands(title, program) if verdict.functions else [],
    }


def summary(title: str, verdicts: dict[str, Verdict]) -> list[str]:
    """The result as Markdown, for the page of a run on GitHub."""
    against = "" if title == REVIEWED else f" --against {title.split()[-1]}"
    lines = [f"### Ownership, compared with {title}", ""]
    lines.append(f"{numbers(verdicts)}. Run `{COMMAND}{against}` to get the same result.")
    different = {name: it for name, it in verdicts.items() if it.word != "same"}
    if different:
        lines += ["", "| Program | Verdict | Function | What changed |", "|---|---|---|---|"]
    for name, it in different.items():
        word = f"**{it.word}**" if it.word == "worse" else it.word
        word += f", because of {it.cause}" if it.cause else ""
        found = shown_functions(name, it) or [("", it.reason)]
        for place, what in found[:SHOWN_FUNCTIONS]:
            cells = (name, word, f"`{place}`" if place else "", what)
            lines.append(f"| {' | '.join(markdown_cell(cell) for cell in cells)} |")
            name = word = ""
    return [*lines, ""]


def print_comparison(title: str, verdicts: dict[str, Verdict]) -> None:
    print(f"ownership: compared with {title}:")
    for name, verdict in verdicts.items():
        print_verdict(name, verdict)
    write_summary(summary(title, verdicts))


# ---------------------------------------------------------------------------------------
# The commands


def find_programs(root: Path) -> dict[str, Path]:
    return {
        source.relative_to(root).as_posix(): source
        for folder in FOLDERS
        for source in liyana_names.sources(root / folder, "*", can_be_empty=root != ROOT)
    }


def reviewed_reports(root: Path, programs: dict[str, Path], where: str) -> dict[str, bytes]:
    """The reviewed reports with the names of their programs."""
    known = {Path(name).stem: name for name in programs}
    files = sorted((root / REVIEWED).glob("*.json"))
    if not files:
        raise Unusable(f"{where} has no reviewed reports, `{COMMAND} --update` writes them")
    return {
        known.get(file.stem, f"{REVIEWED}/{file.name}"): file.read_bytes() for file in files
    }


def cause_of(aic: str, older: Path, program: Path, verdicts: dict[str, bytes]) -> str:
    """Why the report of a program of the older commit is worse now. In the middle between
    `before` and `now` is what this compiler says about it with the older `std`."""
    try:
        middle = make_report(aic, program, older / STD)
    except NotCompared:
        # The older `std` needs its own compiler.
        return "the compiler and std"
    steps = (("the compiler", verdicts["before"], middle), ("std", middle, verdicts["now"]))
    causes = [name for name, old, new in steps if compare(aic, old, new).word == "worse"]
    return " and ".join(causes)


def compare_with_commit(
    aic: str, commit: OlderCommit, older: Path, here: dict[str, bytes | NotCompared], jobs: int
) -> dict[str, Verdict]:
    """The programs of the older commit with this compiler and this `std`, next to the
    reports that were reviewed there."""
    programs = with_names_here(find_programs(older))
    reviewed = reviewed_reports(older, programs, commit.title)
    now = {name: here[name] for name in programs if is_same(name, programs) and name in here}
    others = {name: path for name, path in programs.items() if name not in now}
    now |= make_reports(aic, others, jobs)
    verdicts = compare_all(aic, reviewed, now, jobs)
    for name, verdict in verdicts.items():
        if verdict.word == "worse" and not verdict.cause:
            reports = {"before": reviewed[name], "now": now[name]}
            cause = cause_of(aic, older, programs[name], reports)
            verdicts[name] = verdict._replace(cause=cause)
    return verdicts


def compare_std(aic: str, older: Path, jobs: int) -> Verdict:
    """The modules of `std` in both versions, both read by this compiler."""
    files = {path.relative_to(older).as_posix(): path for path in liyana_names.sources(older / STD)}
    files = with_names_here(files)
    if all(is_same(name, files) for name in files):
        return Verdict("same")
    both = {name: path for name, path in files.items() if (ROOT / name).is_file()}
    before = make_reports(aic, both, jobs, older / STD)
    now = make_reports(aic, {name: ROOT / name for name in both}, jobs)
    verdicts = compare_all(aic, before, now, jobs)
    functions = [it for verdict in verdicts.values() for it in verdict.functions]
    functions.sort(key=lambda it: ORDER.index(WORDS[it["verdict"]]))
    verdict = verdict_of_functions(functions)
    missing = [f"{name}: {it.reason}" for name, it in verdicts.items() if it.word == "not compared"]
    if missing and verdict.word == "same":
        verdict = verdict._replace(word="not compared")
    return verdict._replace(reason="; ".join(missing))


def with_names_here(files: dict[str, Path]) -> dict[str, Path]:
    """The files of an older commit with the names that they have in this checkout."""
    return {liyana_names.name_here(ROOT, name): path for name, path in files.items()}


def is_same(name: str, older: dict[str, Path]) -> bool:
    """Whether the file has the text that it had in the older commit."""
    here = ROOT / name
    return here.is_file() and here.read_bytes() == older[name].read_bytes()


def update(aic: str, programs: dict[str, Path], here: dict[str, bytes | NotCompared], jobs) -> str:
    problems = [f"  {name}: {it}" for name, it in here.items() if isinstance(it, NotCompared)]
    if problems:
        raise Unusable("nothing written, because of:\n" + "\n".join(problems))
    folder = ROOT / REVIEWED
    folder.mkdir(parents=True, exist_ok=True)
    try:
        old = reviewed_reports(ROOT, programs, REVIEWED)
    except Unusable:
        old = {}
    verdicts = compare_all(aic, old, here, jobs)
    print_comparison(f"the old {REVIEWED}", {name: verdicts[name] for name in sorted(old)})
    written = []
    for name, verdict in verdicts.items():
        if name not in here:
            (ROOT / name).unlink()
        # Lines that moved are no difference, and would hide the others in the review.
        elif verdict.word != "same":
            text = readable(json.loads(here[name])) + "\n"
            (folder / f"{Path(name).stem}.json").write_text(text, encoding="utf-8")
        else:
            continue
        written.append(name)
    if not written:
        return "all reports are the same, nothing written"
    return f"wrote {len(written)} reports in {REVIEWED}. Commit them with the reason for each loss"


def judge(gate: ReviewGate, options: argparse.Namespace, report: dict) -> tuple[str, str]:
    """Makes the reports, and compares or writes them."""
    if platform.system() not in ("Darwin", "Linux"):
        raise Result("skipped", f"not for {platform.system()}, only for Linux and macOS")
    if options.update and is_on_github():
        raise Unusable("a person reviews the reports, so CI does not write them")
    programs = find_programs(ROOT)
    exemptions = Exemptions(ROOT, STOPPING)
    reviewed_exemptions = None
    reviewed = {} if options.update else reviewed_reports(ROOT, programs, "this commit")
    aic = examples.compiler(options)
    here = make_reports(aic, programs, options.jobs)
    if options.update:
        return "passed", update(aic, programs, here, options.jobs)

    verdicts = compare_all(aic, reviewed, here, options.jobs)
    verdicts = accept(exemptions, exemptions.here, verdicts)
    comparisons = [(REVIEWED, verdicts)]
    judged = dict(verdicts)
    if options.against:
        try:
            commit = OlderCommit(ROOT, options.against)
            reviewed_exemptions = exemptions.of_commit(commit)
            with tempfile.TemporaryDirectory(prefix="liyana-ownership-base.") as folder:
                older = Path(folder)
                commit.extract(older, STD, *FOLDERS, REVIEWED)
                of_std = {STD: compare_std(aic, older, options.jobs)}
                # No update can accept a loss in `std`, so a new exception counts too.
                of_std = accept(exemptions, exemptions.here, of_std)
                comparisons.append((f"{STD} of {commit.title}", of_std))
                if of_std[STD].stopping():
                    judged |= of_std
                of_commit = compare_with_commit(aic, commit, older, here, options.jobs)
                of_commit = accept(exemptions, reviewed_exemptions, of_commit)
                comparisons.append((commit.title, of_commit))
        except Unusable as problem:
            gate.warn(f"not compared with {options.against}: {problem}")
            report["not_compared"] = {"ref": options.against, "reason": str(problem)}
    for title, of_title in comparisons:
        print_comparison(title, of_title)
        words = {verdict.word for verdict in of_title.values()}
        if words & {"worse", "review", "not compared"}:
            gate.warn(f"compared with {title}: {numbers(of_title)}. A reviewer must agree")
        of_programs = {name: as_json(title, name, it) for name, it in of_title.items()}
        report["comparisons"].append({"with": title, "programs": of_programs})
    without = {name for name, verdict in verdicts.items() if verdict.word == "not compared"}
    if STD not in {name for _, of_title in comparisons for name in of_title}:
        without.add(STD)
    exemptions.warn(gate, reviewed_exemptions, without)
    status, reason = result_of(judged.items())
    if any(verdict.functions for verdict in verdicts.values()):
        reason += f"; `{COMMAND} --update` accepts the new reports"
    return status, reason


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    examples.add_common_options(parser)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--against", metavar="REF", help="also compare with an older commit")
    mode.add_argument("--update", action="store_true", help="write the reports of this build")
    options = parser.parse_args()
    gate = ReviewGate("ownership", "Ownership", "REQUIRE_OWNERSHIP", RESULTS)
    return gate.run(lambda report: judge(gate, options, report))


if __name__ == "__main__":
    sys.exit(main())
