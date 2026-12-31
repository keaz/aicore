"""The shape of `run.json` of `agent-pairs.py`, and the page that `report` makes."""

from __future__ import annotations

import argparse
import json
import re
import statistics
import sys
from collections.abc import Iterable
from dataclasses import dataclass
from pathlib import Path
from typing import Any

import agent_runs as runs
import agent_task_record as record

# A comparison for others needs so many finished trials of each pair in each language.
FEWEST_REPETITIONS = 3

NAMES = {"aic": "Liyana", "rust": "Rust"}
UNKNOWN = record.UNKNOWN

TOOL_VERSION = re.compile(
    r"(?:rustc|cargo) [0-9A-Za-z.+-]{1,40}(?: \([0-9a-f]{7,12} \d{4}-\d\d-\d\d\))?"
)

# What one command of a trial may use, in both languages.
COMMAND_LIMITS = ("command_seconds", "memory_bytes")

MANIFEST = {
    **{part: record.MANIFEST[part] for part in ("schema_version", "id", "prepared")},
    "kind": lambda value: value == "pairs",
    **{part: record.MANIFEST[part] for part in ("compiler", "std", "guide")},
    "rust": {
        "rustc": record.known(record.is_text(TOOL_VERSION)),
        "cargo": record.known(record.is_text(TOOL_VERSION)),
    },
    "pairs": record.MANIFEST["tasks"],
    "agent": record.AGENT,
    # Recorded steps in the place of an agent.
    "is_replay": lambda value: isinstance(value, bool),
    "agent_seconds": record.MANIFEST["agent_seconds"],
    "repetitions": record.is_count,
    "budget": record.is_count,
    "command_seconds": record.is_count,
    "memory_bytes": record.is_count,
}


def count_of(entries: list[dict[str, Any]], outcome: str) -> int:
    return sum(entry["outcome"] == outcome for entry in entries)


def spread(values: list[float], total: int, digits: int = 0) -> str:
    """The smallest, the middle and the largest known value, and how many are known."""
    if not values:
        return f"unknown (0 of {total})"
    numbers = [min(values), statistics.median(values), max(values)]
    text = " / ".join(f"{number:,.{digits}f}" for number in numbers)
    return f"{text} ({len(values)} of {total})"


def table(head: list[str], rows: Iterable[list[str]]) -> list[str]:
    lines = [head, ["---"] * len(head), *rows]
    return [f"| {' | '.join(line)} |" for line in lines] + [""]


@dataclass
class Version:
    """All runs with the same tools, pairs and agent."""

    manifests: list[dict[str, Any]]
    trials: list[dict[str, Any]]
    programs: list[dict[str, Any]]
    machines: set[str]
    notes: dict[str, str]

    def of(self, pair: str | None, language: str) -> list[dict[str, Any]]:
        return [t for t in self.trials if t["language"] == language and pair in (None, t["pair"])]

    def names(self) -> list[str]:
        return sorted({trial["pair"] for trial in self.trials})

    def missing_for_others(self) -> list[str]:
        """Why this is no comparison to publish."""
        reasons = []
        if self.manifests[0]["is_replay"]:
            reasons.append("the steps are recorded, and no agent worked")
        elif UNKNOWN in (self.manifests[0]["agent"]["model"], self.manifests[0]["agent"]["runner"]):
            reasons.append("nobody said which model and which runner worked")
        for pair in self.names():
            for language in NAMES:
                entries = self.of(pair, language)
                finished = count_of(entries, "right") + count_of(entries, "wrong")
                if finished < FEWEST_REPETITIONS:
                    reasons.append(
                        f"{pair} in {NAMES[language]} has {finished} finished trials,"
                        f" and {FEWEST_REPETITIONS} are needed"
                    )
        if any(trial["outcome"].startswith("broken") for trial in self.trials):
            reasons.append("a trial is broken")
        return reasons


def key_of(manifest: dict[str, Any]) -> str:
    """What has to be equal before two runs are added up."""
    parts = {name: manifest[name]["sha256"] for name in ("compiler", "std", "guide", "pairs")}
    for name in ("rust", "agent", "is_replay", "agent_seconds", "budget", *COMMAND_LIMITS):
        parts[name] = manifest[name]
    return json.dumps(parts, sort_keys=True)


def read_versions(folders: list[Path]) -> list[Version]:
    versions: dict[str, Version] = {}
    seen = set()
    for folder in folders:
        try:
            results = record.read_object(folder / "results.json")
            manifest = {"schema_version": record.SCHEMA_VERSION, **results.get("run", {})}
            if not record.fits(manifest, MANIFEST) or results.get("problem"):
                raise record.BrokenRecord("results.json is not the result of a complete run")
            costs = folder / "runtime.json"
            runtime = record.read_object(costs) if costs.exists() else {}
        except record.BrokenRecord as error:
            runs.refuse(f"{folder.name}: {error}")
        if manifest["id"] in seen:
            runs.refuse(f"{folder.name}: this run is there twice")
        seen.add(manifest["id"])
        if runtime and runtime["run"] != manifest["id"]:
            runs.refuse(f"{folder.name}: runtime.json belongs to another run")
        version = versions.setdefault(key_of(manifest), Version([], [], [], set(), {}))
        version.manifests.append(manifest)
        version.trials += [{**trial, "run": manifest["id"][:12]} for trial in results["trials"]]
        # A count belongs to its machine, so each run has its own reference.
        version.programs += [{**it, "run": manifest["id"]} for it in runtime.get("programs", [])]
        version.machines |= {runtime["machine"]} if runtime else set()
        version.notes |= {pair: it for pair, it in runtime.get("notes", {}).items() if it}
    return list(versions.values())


def correctness(version: Version) -> list[str]:
    def right(entries: list[dict[str, Any]]) -> str:
        return f"{count_of(entries, 'right')} of {len(entries)}"

    def others(entries: list[dict[str, Any]]) -> str:
        names = ("not-run", "broken-task", "broken-harness")
        counts = {name.replace("-", " "): count_of(entries, name) for name in names}
        return ", ".join(f"{count} {name}" for name, count in counts.items() if count) or "none"

    rows = []
    for pair in [*version.names(), None]:
        aic, rust = version.of(pair, "aic"), version.of(pair, "rust")
        name = f"`{pair}`" if pair else "**all**"
        rows.append([name, right(aic), right(rust), others(aic), others(rust)])
    lines = ["### Right answers", ""]
    lines += ["All trials count, also those that did not run.", ""]
    lines += table(["Pair", "Liyana", "Rust", "No result, Liyana", "No result, Rust"], rows)
    wrong = [
        [f"`{trial['trial']}` of `{trial['run']}`", f"`{trial['reason']}`"]
        for trial in version.trials
        if trial["outcome"] != "right"
    ]
    return lines + (table(["Trial that is not right", "Reason"], wrong) if wrong else [])


def the_way_there(version: Version) -> list[str]:
    def known(entries: list[dict[str, Any]], part: str) -> list[Any]:
        return [entry[part] for entry in entries if entry[part] not in (UNKNOWN, None)]

    rows = []
    for name, show in (
        (
            "First build passes",
            lambda all_: f"{known(all_, 'first_build').count('passed')} of"
            f" {len(known(all_, 'first_build'))} known",
        ),
        ("Repair attempts", lambda all_: spread(known(all_, "repair_attempts"), len(all_), 1)),
        (
            "Commands that judge code",
            lambda all_: spread(known(all_, "feedback_commands"), len(all_)),
        ),
        (
            "Trials with a lost edit",
            lambda all_: f"{sum(n > 0 for n in known(all_, 'lost_edits'))} of"
            f" {len(known(all_, 'lost_edits'))} with another person",
        ),
        (
            "Trials with a weakened check",
            lambda all_: f"{sum(n > 0 for n in known(all_, 'weakened_checks'))} of"
            f" {len(known(all_, 'weakened_checks'))} judged",
        ),
    ):
        ran = {it: [t for t in version.of(None, it) if t["outcome"] != "not-run"] for it in NAMES}
        rows.append([name, show(ran["aic"]), show(ran["rust"])])
    return ["### The way there", "", "Only trials that ran.", ""] + table(
        ["", "Liyana", "Rust"], rows
    )


def tokens_and_time(version: Version) -> list[str]:
    rows = []
    for pair in [*version.names(), None]:
        for language in NAMES:
            entries = [t for t in version.of(pair, language) if t["outcome"] != "not-run"]
            row = [f"`{pair}`" if pair else "**all**", NAMES[language]]
            for part, digits in (("input_tokens", 0), ("output_tokens", 0), ("seconds", 1)):
                values = [t["agent"][part] for t in entries if t["agent"][part] != UNKNOWN]
                row.append(spread(values, len(entries), digits))
            rows.append(row)
    text = "A cheap wrong answer saves nothing, so read the right answers first."
    head = ["Pair", "Language", "Input tokens", "Output tokens", "Seconds"]
    return ["### Tokens and time", "", text, ""] + table(head, rows)


def cost_of_programs(version: Version) -> list[str]:
    lines = ["### Cost of the programs", ""]
    if not version.programs:
        return [*lines, "Not measured. `agent-pairs.py measure DIR` does it.", ""]
    lines += [
        f"One optimized run of the hidden check, counted on: {', '.join(sorted(version.machines))}."
        " Compare an answer with the reference solution of its language, and not one language"
        " with the other: the programs are small, and the start of a program is a large part.",
        "",
    ]
    rows = []
    for pair in version.names():
        for language in NAMES:
            own = [p for p in version.programs if (p["pair"], p["language"]) == (pair, language)]
            references = {
                p["run"]: p["counts"] for p in own if p["answer"] == "reference" and p["counts"]
            }
            answers = [p for p in own if p["answer"] != "reference"]
            factors = [
                p["counts"]["instructions"] / references[p["run"]]["instructions"]
                for p in answers
                if p["counts"] and p["run"] in references
            ]
            first = next(iter(references.values()), None)
            count = f"{first['instructions']:,}" if first else "unavailable"
            size = f"{first['bytes']:,}" if first else "unavailable"
            shown = f"unavailable (0 of {len(answers)})"
            if factors:
                shown = spread(factors, len(answers), 2)
            rows.append([f"`{pair}`", NAMES[language], count, size, shown])
    head = ["Pair", "Language", "Instructions, reference", "Bytes, reference"]
    lines += table([*head, "Instructions of the answers, as a factor"], rows)
    for pair, note in sorted(version.notes.items()):
        lines += [f"**`{pair}`:** {note}.", ""]
    return lines


def time_of_diagnostics(path: Path) -> list[str]:
    value = record.read_object(path)
    rows = []
    for language in NAMES:
        own = [p["seconds"] for p in value["projects"] if p["language"] == language]
        row = [NAMES[language]]
        for part in ("first", "with_error"):
            medians = [statistics.median(seconds[part]) for seconds in own]
            row.append(spread(medians, len(own), 2))
        rows.append(row)
    return [
        "## Time of the compilers",
        "",
        f"`check` without an agent, the middle one of {value['rounds']} rounds for each project,"
        f" with {value['compiler']['version']} (`{value['compiler']['sha256'][:12]}`) and"
        f" {value['rustc']}. The time of an agent has these seconds in it.",
        "",
        *table(["Seconds", "First check of a project", "Check after a change with an error"], rows),
    ]


def about(version: Version, number: int) -> list[str]:
    first = version.manifests[0]
    agent = first["agent"]
    settings = agent["settings"]
    if isinstance(settings, dict):
        settings = ", ".join(f"{name}={value}" for name, value in sorted(settings.items()))

    def source(part: str) -> str:
        found = first[part]
        revision = found["revision"] if found["revision"] == UNKNOWN else found["revision"][:12]
        changed = " with changes" if found["changed"] is True else ""
        return f"`{found['sha256'][:12]}`, revision {revision}{changed}"

    rows = [
        ["Model", f"{agent['model']}, settings: {settings}"],
        ["Runner", agent["runner"]],
        ["Liyana", f"{first['compiler']['version']}, {source('compiler')}"],
        ["Library", source("std")],
        ["Guide", source("guide")],
        ["Rust", first["rust"]["rustc"]],
        ["Pairs", source("pairs")],
        ["A trial", f"{first['budget']} commands and {first['agent_seconds']} seconds at most"],
        [
            "A command",
            f"{first['command_seconds']} seconds and {first['memory_bytes'] / 2**30:g} GiB of"
            " memory at most, in both languages",
        ],
        ["Runs", ", ".join(f"`{m['id'][:12]}` of {m['prepared'][:10]}" for m in version.manifests)],
        ["Repetitions", str(sum(m["repetitions"] for m in version.manifests))],
    ]
    lines = [f"## Version {number}", "", *table(["", ""], rows)]
    if version.manifests[0]["is_replay"]:
        lines += [
            "**These are recorded steps, and not the work of an agent.** They show how the judge"
            " and this report work, and say nothing about a language.",
            "",
        ]
    elif reasons := version.missing_for_others():
        lines += [f"**Not a comparison to publish:** {'; '.join(reasons)}.", ""]
    return lines


def report(options: argparse.Namespace) -> int:
    versions = read_versions([folder.resolve() for folder in options.folder])
    lines = ["# Agents change the same projects in Liyana and in Rust", ""]
    text = "smallest, middle and largest value, known for n of m trials."
    lines += [f"`a / b / c (n of m)`: {text}", ""]
    if len(versions) > 1:
        lines += ["The runs have different tools, pairs or agents, so they are not added up.", ""]
        if len({v.manifests[0]["pairs"]["sha256"] for v in versions}) > 1:
            lines += ["**The pairs differ too, so the versions cannot be compared.**", ""]
    for number, version in enumerate(versions, start=1):
        lines += about(version, number)
        for part in (correctness, the_way_there, tokens_and_time, cost_of_programs):
            lines += part(version)
    if options.diagnostics:
        lines += time_of_diagnostics(options.diagnostics)
    text = "\n".join(lines)
    if options.output:
        options.output.write_text(text, encoding="utf-8")
    else:
        print(text)
    if options.publish:
        reasons = [reason for version in versions for reason in version.missing_for_others()]
        for reason in reasons:
            print(f"agent-pairs: not to publish: {reason}", file=sys.stderr)
        return record.NOT_REACHED if reasons else record.REACHED
    return record.REACHED
