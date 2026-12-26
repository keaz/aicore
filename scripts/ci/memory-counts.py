#!/usr/bin/env python3
"""Compares the memory operations of some programs with counts that a person reviewed.

    memory-counts.py                compare this build with benchmarks/memory/counts.json
    memory-counts.py --against REF  also compare with the commit where this branch left REF
    memory-counts.py --update       write the counts of this build, and print what changed

The programs in `benchmarks/memory/counts/` and `benchmarks/memory/speed/` have a fixed
input. `aic build --count-memory` counts what they do: blocks, bytes, copies, references.
The counts do not depend on the machine or its load, so each difference comes from a
change of the compiler, of the runtime, of `std` or of the program. Time is the matter of
`memory-speed.py`.

Each program gets a verdict: better, same, worse, or not measured with the reason. A
program with one count that rises is worse, also when others fall. The places in the
source whose counts changed are named, with the line that they have now.

The last line and `target/e8/memory-counts.json` have the result:

- passed: every program was measured, and no count rose above the limits.
- failed: a count rose by more than 1% and by at least 10 operations or 1000 bytes. For a
  count that was 0, only the second part matters.
- unmeasured: there is no verdict for a program.
- skipped: this is another system than Linux or macOS.

The last three only warn. With AIC_REQUIRE_MEMORY_COUNTS=1 they are an error. The gate
also fails without that variable when counts.json cannot be used, or when it stops itself.

A higher count can be right. Then `--update` writes it, and the reviewer of the change
sees it in the diff of counts.json. `--against` compares with the programs and the counts
of the older commit, so a change cannot hide a higher count behind a new counts.json or a
new program. That comparison warns, and the reviewer decides.
docs/verification-quality/memory-gates.md has more about it.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import subprocess
import sys
import tempfile
import time
import traceback
from collections.abc import Iterable
from pathlib import Path
from typing import NamedTuple

import example_programs as examples
from gate_report import Result, about_this_run

ROOT = examples.ROOT
FOLDERS = ("benchmarks/memory/counts", "benchmarks/memory/speed")
REVIEWED = "benchmarks/memory/counts.json"
RESULTS = ROOT / "target/e8/memory-counts.json"
# Of the file with the reviewed counts.
FORMAT = 1
COMMAND = "python3 scripts/ci/memory-counts.py"

# What is compared, with the names of docs/reference/memory-counts.md. `blocks` is
# `allocate` without `bookkeeping`. The bytes of `bookkeeping` are left out: the runtime
# keeps structs of the system, and these have another size on Linux than on macOS. `free`,
# `release.last` and `check_unique.unique` follow from the others.
COMPARED = (
    "blocks.count",
    "blocks.bytes",
    "reallocate.count",
    "reallocate.bytes",
    "copy.count",
    "copy.bytes",
    "detach.count",
    "retain.local",
    "retain.atomic",
    "retain.owner",
    "release.local",
    "release.atomic",
    "release.owner",
    "check_unique.count",
    "cross_thread.marked",
    "cross_thread.copied",
    "static_data.retain",
    "static_data.release",
    "bookkeeping.count",
)

# The rule. A program starts with a few operations of its own, and only something that
# happens again and again makes it slow.
ALLOWED_GROWTH = 0.01
FEWEST_OPERATIONS = 10
FEWEST_BYTES = 1000

SHOWN_PLACES = 8

# The numbers that are not 0.
Counts = dict[str, int]
# The file, the function, and the text of the source from the place to the end of its
# line. This stays the same when lines above it come or go.
PlaceKey = tuple[str, str, str]


class NotMeasured(Exception):
    """Why a program has no counts."""


class Unusable(Result):
    """There is nothing to compare with. This is more than a warning."""

    def __init__(self, reason: str):
        super().__init__("failed", reason)


class Place(NamedTuple):
    counts: Counts
    # Where it is now, as `line:column`.
    positions: tuple[str, ...] = ()


class Measured(NamedTuple):
    source: str
    output: str
    counts: Counts
    places: dict[PlaceKey, Place]


class Verdict(NamedTuple):
    word: str
    reason: str = ""
    # The counts that are different, before and now.
    changes: dict[str, tuple[int, int]] = {}
    places: list[tuple[PlaceKey, Place, dict[str, tuple[int, int]]]] = []

    def above_limits(self) -> list[str]:
        """The counts that rose too much."""
        return [name for name, change in self.changes.items() if is_above_limits(name, *change)]


def is_above_limits(name: str, before: int, now: int) -> bool:
    fewest = FEWEST_BYTES if name.endswith(".bytes") else FEWEST_OPERATIONS
    return now - before >= fewest and now > before * (1 + ALLOWED_GROWTH)


def fingerprint(source: bytes) -> str:
    return hashlib.sha256(source).hexdigest()


def compared(*parts: dict) -> Counts:
    """The numbers of the parts of a report that count here, added up."""
    counts: Counts = {}
    for part in parts:
        for operation, fields in part.items():
            for field, number in fields.items():
                name = f"{operation}.{field}"
                counts[name] = counts.get(name, 0) + number
    for field in ("count", "bytes"):
        blocks = counts.get(f"allocate.{field}", 0) - counts.get(f"bookkeeping.{field}", 0)
        counts[f"blocks.{field}"] = blocks
    return {name: counts[name] for name in COMPARED if counts.get(name)}


def differences(before: Counts, now: Counts) -> dict[str, tuple[int, int]]:
    pairs = {name: (before.get(name, 0), now.get(name, 0)) for name in COMPARED}
    return {name: pair for name, pair in pairs.items() if pair[0] != pair[1]}


# ---------------------------------------------------------------------------------------
# Measuring


def first_error(result: subprocess.CompletedProcess[bytes]) -> str:
    lines = (result.stdout + result.stderr).decode("utf-8", "replace").splitlines()
    errors = [line for line in lines if "error" in line.lower()]
    return (errors or lines or ["no message"])[0].strip()


def run(what: str, *arguments: str, scratch: Path, env: dict[str, str] | None = None) -> bytes:
    try:
        result = examples.run_aic(*arguments, scratch=scratch, env=env)
    except subprocess.TimeoutExpired as error:
        raise NotMeasured(f"{what} did not end after {error.timeout:.0f} s") from error
    if result.returncode != 0:
        raise NotMeasured(f"{what} ended with {result.returncode}: {first_error(result)}")
    return result.stdout


def read_report(path: Path) -> dict:
    try:
        report = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise NotMeasured(f"no report of the counts: {error}") from error
    kind, version = report.get("kind"), str(report.get("schema_version"))
    if kind != "aicore_memory_counts" or version.split(".")[0] != "1" or version == "1.0":
        raise NotMeasured(f"the report has the form {kind} {version}, this needs 1.1 or later")
    if not report["complete"]:
        reasons = ", ".join(report["incomplete_reasons"])
        raise NotMeasured(f"the counts are not complete: {reasons}")
    return report


def places_of(report: dict, folder: Path) -> dict[PlaceKey, Place]:
    texts: dict[str, list[bytes]] = {}
    places: dict[PlaceKey, Place] = {}
    for entry in report["places"]:
        place = entry["place"]
        file, line, column = place["file"], place["line"], place["column"]
        if file not in texts:
            path = ROOT / file if file.startswith("std/") else folder / file
            texts[file] = path.read_bytes().split(b"\n")
        code = texts[file][line - 1][column - 1 :].decode("utf-8", "replace").strip()
        key = (file, place["function"], code)
        counts = compared(entry["counts"], entry["counts_while_unwinding"])
        old = places.get(key, Place({}))
        names = [name for name in COMPARED if name in counts or name in old.counts]
        places[key] = Place(
            {name: counts.get(name, 0) + old.counts.get(name, 0) for name in names},
            (*old.positions, f"{line}:{column}"),
        )
    return {key: place for key, place in places.items() if place.counts}


def measure(aic: str, source: Path) -> Measured:
    text = source.read_bytes()
    with tempfile.TemporaryDirectory(prefix="aic-counts.") as name:
        scratch = Path(name)
        program, path = scratch / "program", scratch / "counts.json"
        options = ("--release", "--count-memory", "-o", str(program))
        run("`aic build`", aic, "build", str(source), *options, scratch=scratch)
        env = {"AIC_COUNT_MEMORY_OUTPUT": str(path)}
        output = run("the program", str(program), scratch=scratch, env=env)
        report = read_report(path)
    return Measured(
        fingerprint(text),
        output.decode("utf-8", "replace"),
        compared(report["counts"], report["counts_while_unwinding"]),
        places_of(report, source.parent),
    )


# ---------------------------------------------------------------------------------------
# The file with the reviewed counts


def parse_reviewed(text: str, name: str) -> dict[str, Measured]:
    try:
        data = json.loads(text)
        if data["format"] != FORMAT:
            raise Unusable(f"{name} has the format {data['format']}, not {FORMAT}")
        programs = {}
        for program, entry in data["programs"].items():
            places = {
                (place["file"], place["function"], place["code"]): Place(place["counts"])
                for place in entry["places"]
            }
            for counts in (entry["counts"], *(place.counts for place in places.values())):
                if not all(key in COMPARED and type(it) is int for key, it in counts.items()):
                    raise Unusable(f"{name} has wrong counts for {program}")
            programs[program] = Measured(
                entry["source"], entry["output"], entry["counts"], places
            )
        return programs
    except (ValueError, KeyError, TypeError, AttributeError) as error:
        raise Unusable(f"{name} is broken: {error!r}") from error


def read_reviewed(path: Path) -> dict[str, Measured]:
    try:
        return parse_reviewed(path.read_text(encoding="utf-8"), REVIEWED)
    except FileNotFoundError as error:
        raise Unusable(f"{REVIEWED} is missing, `{COMMAND} --update` writes it") from error


def reviewed_text(programs: dict[str, Measured]) -> str:
    """The file, with a line for each place, so that a diff is easy to read."""

    def dump(value) -> str:
        return json.dumps(value, ensure_ascii=False)

    entries = []
    for name, it in sorted(programs.items()):
        counts = ",\n".join(f"        {dump(key)}: {count}" for key, count in it.counts.items())
        places = ",\n".join(
            "        "
            + dump({"file": key[0], "function": key[1], "code": key[2], "counts": place.counts})
            for key, place in sorted(it.places.items())
        )
        entries.append(
            f"    {dump(name)}: {{\n"
            f'      "source": {dump(it.source)},\n'
            f'      "output": {dump(it.output)},\n'
            f'      "counts": {{\n{counts}\n      }},\n'
            f'      "places": [\n{places}\n      ]\n'
            "    }"
        )
    body = ",\n".join(entries)
    return f'{{\n  "format": {FORMAT},\n  "programs": {{\n{body}\n  }}\n}}\n'


# ---------------------------------------------------------------------------------------
# Comparing


def other_output(before: Measured, now: Measured) -> str | None:
    if before.source != now.source or before.output == now.output:
        return None
    return f"it printed {now.output[:80]!r} instead of {before.output[:80]!r}"


def compare(before: Measured, now: Measured) -> Verdict:
    if reason := other_output(before, now):
        return Verdict("not measured", reason)
    changes = differences(before.counts, now.counts)
    places = []
    for key in before.places.keys() | now.places.keys():
        old, new = before.places.get(key, Place({})), now.places.get(key, Place({}))
        if of_place := differences(old.counts, new.counts):
            places.append((key, new, of_place))
    # The largest change first, and operations before bytes.
    places.sort(
        key=lambda it: (
            -max((abs(b - a) for n, (a, b) in it[2].items() if not n.endswith("bytes")), default=0),
            it[0],
        )
    )
    if any(now > old for old, now in changes.values()):
        word = "worse"
    elif changes:
        word = "better"
    else:
        word = "same"
        if places:
            return Verdict(word, "the same sum, from other places", {}, places)
    return Verdict(word, "", changes, places)


def verdict_of(
    before: Measured | None, now: Measured | NotMeasured | None, is_here: bool = True
) -> Verdict:
    if isinstance(now, NotMeasured):
        return Verdict("not measured", str(now))
    if now is None:
        return Verdict("not measured", "the program is gone, but it has reviewed counts")
    if before is None:
        return Verdict("not measured", "the program has no reviewed counts")
    if is_here and before.source != now.source:
        return Verdict("not measured", "the program changed after its counts were reviewed")
    return compare(before, now)


# ---------------------------------------------------------------------------------------
# Output


def shown_change(name: str, before: int, now: int) -> str:
    growth = f" ({now / before - 1:+.1%})" if before else ""
    return f"{name} {before} -> {now}{growth}"


def location(program: str, key: PlaceKey, place: Place) -> str:
    file = key[0] if key[0].startswith("std/") else str(Path(program).parent / key[0])
    return f"{file}:{place.positions[0]}" if place.positions else file


def print_verdict(program: str, verdict: Verdict) -> None:
    reason = f": {verdict.reason}" if verdict.reason else ""
    print(f"  {verdict.word.upper() if verdict.word != 'same' else 'same':12} {program}{reason}")
    if verdict.word == "same":
        return
    above = verdict.above_limits()
    for name, change in verdict.changes.items():
        mark = "  above the limits" if name in above else ""
        print(f"      {shown_change(name, *change)}{mark}")
    for key, place, changes in verdict.places[:SHOWN_PLACES]:
        gone = "" if place.positions else " (not in this build)"
        print(f"    at {location(program, key, place)} in `{key[1]}`{gone}: {key[2]}")
        print(f"      {', '.join(shown_change(name, *it) for name, it in changes.items())}")
    if len(verdict.places) > SHOWN_PLACES:
        print(f"    and {len(verdict.places) - SHOWN_PLACES} more places, see {RESULTS.name}")


def as_json(program: str, verdict: Verdict) -> dict:
    def pairs(changes: dict[str, tuple[int, int]]) -> dict:
        return {name: {"before": old, "now": now} for name, (old, now) in changes.items()}

    return {
        "verdict": verdict.word.replace(" ", "_"),
        "reason": verdict.reason or None,
        "changes": pairs(verdict.changes),
        "above_limits": verdict.above_limits(),
        "places": [
            {
                "file": location(program, key, Place({})),
                "positions": list(place.positions),
                "function": key[1],
                "code": key[2],
                "changes": pairs(changes),
            }
            for key, place, changes in verdict.places
        ],
    }


def summary(title: str, verdicts: dict[str, Verdict]) -> list[str]:
    """The result as Markdown, for the page of a run on GitHub."""
    command = COMMAND if title == REVIEWED else f"{COMMAND} --against {title.split()[-1]}"

    def cell(text: str) -> str:
        return text.replace("|", "\\|").replace("\n", " ")

    lines = [f"### Memory operations, compared with {title}", ""]
    words = [verdict.word for verdict in verdicts.values()]
    lines.append(", ".join(f"{words.count(word)} {word}" for word in sorted(set(words))))
    lines[-1] += f". Run `{command}` to get the same result on Linux or macOS."
    different = {name: it for name, it in verdicts.items() if it.word != "same"}
    if different:
        lines += ["", "| Program | Verdict | Counts | Largest change |", "|---|---|---|---|"]
    for name, it in different.items():
        counts = it.reason or "<br>".join(shown_change(key, *old) for key, old in it.changes.items())
        place = ""
        if it.places:
            key, now, _ = it.places[0]
            place = f"`{location(name, key, now)}` in `{key[1]}`"
        verdict = f"**{it.word}**" if it.word == "worse" else it.word
        lines.append(f"| {cell(name)} | {verdict} | {cell(counts)} | {cell(place)} |")
    return [*lines, ""]


def print_comparison(title: str, verdicts: dict[str, Verdict]) -> None:
    print(f"memory-counts: compared with {title}:")
    for name, verdict in verdicts.items():
        print_verdict(name, verdict)
    if path := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(path, "a", encoding="utf-8") as file:
            file.write("\n".join(summary(title, verdicts)) + "\n")


# ---------------------------------------------------------------------------------------
# The commands


def git(*arguments: str) -> bytes:
    result = subprocess.run(["git", *arguments], cwd=ROOT, capture_output=True)
    if result.returncode != 0:
        message = result.stderr.decode("utf-8", "replace").strip().splitlines()
        raise Unusable(f"git {arguments[0]}: {message[-1] if message else 'failed'}")
    return result.stdout


def measure_all(
    aic: str, sources: Iterable[Path], jobs: int
) -> dict[Path, Measured | NotMeasured]:
    def one(source: Path) -> Measured | NotMeasured:
        try:
            return measure(aic, source)
        except NotMeasured as reason:
            return reason

    sources = list(sources)
    # To the end of the results: `map_parallel` takes an early end for a stop of the gate.
    results = list(examples.map_parallel(one, sources, jobs))
    return dict(zip(sources, results))


def compare_with_commit(
    aic: str, ref: str, here: dict[str, Measured | NotMeasured], jobs: int
) -> tuple[str, dict[str, Verdict]]:
    """Runs the programs of the older commit with this compiler, and compares with the
    counts that were reviewed there."""
    commit = git("merge-base", ref, "HEAD").decode().strip()
    title = f"commit {commit[:10]}"
    reviewed = parse_reviewed(git("show", f"{commit}:{REVIEWED}").decode(), f"{REVIEWED} of {title}")
    with tempfile.TemporaryDirectory(prefix="aic-counts-base.") as folder:
        files = {}
        now: dict[str, Measured | NotMeasured] = {}
        for name, entry in reviewed.items():
            known = here.get(name)
            if isinstance(known, Measured) and known.source == entry.source:
                now[name] = known
                continue
            files[name] = Path(folder) / name
            files[name].parent.mkdir(parents=True, exist_ok=True)
            files[name].write_bytes(git("show", f"{commit}:{name}"))
        measured = measure_all(aic, files.values(), jobs)
        now.update({name: measured[path] for name, path in files.items()})
    return title, {name: verdict_of(reviewed[name], now[name]) for name in reviewed}


def update(path: Path, here: dict[str, Measured | NotMeasured]) -> str:
    try:
        old = read_reviewed(path)
    except Unusable as reason:
        print(f"memory-counts: {reason}")
        old = {}
    problems = {}
    for name, it in here.items():
        if isinstance(it, NotMeasured):
            problems[name] = str(it)
        elif name in old and (reason := other_output(old[name], it)):
            problems[name] = f"{reason}. If that is right, change it in {REVIEWED} first"
    if problems:
        reasons = "\n".join(f"  {name}: {reason}" for name, reason in problems.items())
        raise Unusable(f"nothing written, because of:\n{reasons}")
    verdicts = {name: verdict_of(old.get(name), it, is_here=False) for name, it in here.items()}
    gone = {name: verdict_of(it, None) for name, it in old.items() if name not in here}
    print_comparison(f"the old {REVIEWED}", verdicts | gone)
    path.write_text(reviewed_text(here), encoding="utf-8")
    return f"wrote {REVIEWED}. Commit it with the reason for each higher count"


def result_of(verdicts: dict[str, Verdict]) -> tuple[str, str]:
    above = [name for name, verdict in verdicts.items() if verdict.above_limits()]
    missing = [name for name, verdict in verdicts.items() if verdict.word == "not measured"]
    if above:
        return "failed", f"more memory operations in {', '.join(above)}"
    if missing:
        return "unmeasured", f"no verdict for {', '.join(missing)}"
    if not verdicts:
        return "unmeasured", "there are no programs"
    words = [verdict.word for verdict in verdicts.values()]
    counts = [f"{words.count(it)} {it}" for it in ("same", "better", "worse") if it in words]
    return "passed", f"{len(words)} programs: {', '.join(counts)}"


def set_environment() -> None:
    """Variables for AICore programs can change what they do, and also the counts."""
    for name in list(os.environ):
        if name.startswith("AIC_") and name not in ("AIC_CLANG", "AIC_REQUIRE_MEMORY_COUNTS"):
            del os.environ[name]
    os.environ["AIC_STD_ROOT"] = str(ROOT / "std")


def warn(text: str) -> None:
    on_github = os.environ.get("GITHUB_ACTIONS") == "true"
    print(f"::warning title=Memory operations::{text}" if on_github else f"memory-counts: {text}")


def judge(options: argparse.Namespace, report: dict) -> tuple[str, str]:
    """Measures the programs, and compares or writes their counts."""
    if platform.system() not in ("Darwin", "Linux"):
        raise Result("skipped", f"no counts for {platform.system()}, only for Linux and macOS")
    if options.update and os.environ.get("GITHUB_ACTIONS") == "true":
        raise Unusable("a person reviews the counts, so CI does not write them")
    reviewed = None if options.update else read_reviewed(ROOT / REVIEWED)
    sources = {
        source.relative_to(ROOT).as_posix(): source
        for folder in FOLDERS
        for source in sorted((ROOT / folder).glob("*.aic"))
    }
    aic = examples.compiler(options)
    measured = measure_all(aic, sources.values(), options.jobs)
    here = {name: measured[source] for name, source in sources.items()}
    if reviewed is None:
        return "passed", update(ROOT / REVIEWED, here)

    names = sorted(reviewed.keys() | here.keys())
    verdicts = {name: verdict_of(reviewed.get(name), here.get(name)) for name in names}
    comparisons = [(REVIEWED, verdicts)]
    status, reason = result_of(verdicts)
    if any(verdict.changes for verdict in verdicts.values()):
        reason += f"; `{COMMAND} --update` accepts the new counts"
    if options.against:
        try:
            comparisons.append(compare_with_commit(aic, options.against, here, options.jobs))
        except Unusable as problem:
            warn(f"not compared with {options.against}: {problem}")
            report["not_compared"] = {"ref": options.against, "reason": str(problem)}
    for title, of_title in comparisons:
        print_comparison(title, of_title)
        of_commit, why = result_of(of_title)
        if title != REVIEWED and of_commit != "passed":
            warn(f"compared with {title}: {why}. A reviewer must agree")
        programs = {name: as_json(name, verdict) for name, verdict in of_title.items()}
        report["comparisons"].append({"with": title, "programs": programs})
    return status, reason


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    examples.add_common_options(parser)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--against", metavar="REF", help="also compare with an older commit")
    mode.add_argument("--update", action="store_true", help="write the counts of this build")
    options = parser.parse_args()
    set_environment()
    started = time.monotonic()

    # The report of an older run must not pass for one of this run.
    RESULTS.parent.mkdir(parents=True, exist_ok=True)
    RESULTS.unlink(missing_ok=True)
    report = about_this_run() | {"comparisons": []}
    required = os.environ.get("AIC_REQUIRE_MEMORY_COUNTS") == "1"
    is_error = False
    try:
        status, reason = judge(options, report)
    except Result as result:
        status, reason = result.status, str(result)
        is_error = isinstance(result, Unusable)
    except (Exception, SystemExit) as error:
        # Such as a compiler that does not build.
        traceback.print_exc()
        status, reason, is_error = "failed", f"the gate stopped: {error!r}", True
    print(f"memory-counts: {time.monotonic() - started:.0f} s", flush=True)

    limits = {"growth": ALLOWED_GROWTH, "operations": FEWEST_OPERATIONS, "bytes": FEWEST_BYTES}
    report |= {"status": status, "reason": reason, "required": required, "limits": limits}
    RESULTS.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    is_error |= required and status != "passed"
    if status != "passed" and not is_error:
        warn(f"{status}, only a warning because AIC_REQUIRE_MEMORY_COUNTS is not 1")
    stream = sys.stderr if is_error else sys.stdout
    print(f"memory-counts: {status.upper()}: {reason}", file=stream)
    return int(is_error)


if __name__ == "__main__":
    sys.exit(main())
