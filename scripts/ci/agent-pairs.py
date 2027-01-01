#!/usr/bin/env python3
"""Lets agents make the same change in the same project in Liyana and in Rust, and compares.

    agent-pairs.py self-test               test the pairs and the judge, without an agent
    agent-pairs.py prepare DIR             make a folder for each trial
    agent-pairs.py run DIR --agent CMD     run CMD in each folder, with the text of the task
                                           as its input, then score
    agent-pairs.py run DIR --replay FILE   the same with recorded steps, without an agent
    agent-pairs.py score DIR               judge the answers in the folders
    agent-pairs.py measure DIR             count what the right programs of a run cost
    agent-pairs.py time-diagnostics FILE   time the compilers, without an agent
    agent-pairs.py report DIR...           a page with the results of one or more runs

A trial is one pair, one language and one repetition. `benchmarks/agent-tasks/README.md`
says how to read the results. The exit codes are the ones of `agent-tasks.py`.
"""

from __future__ import annotations

import argparse
import json
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib
import traceback
from collections.abc import Callable, Iterable, Iterator
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import agent_pairs as pairs
import agent_runs as runs
import agent_task_record as record
import agent_trial_tool as trial_tool
import example_programs as examples
import liyana_names
import memory_limit
import speed_gate
from agent_pairs import BrokenPair, BrokenTool, Files, Language, Pair, Problem, Side
from agent_pairs_report import MANIFEST, NAMES, TOOL_VERSION, UNKNOWN, count_of, report
from gate_report import Result as GateResult

GUIDE = examples.ROOT / "docs/agent-recipes/memory-ownership.md"

# How often an agent may let the compiler judge its code.
BUDGET = 40
REPETITIONS = 3

PROMPT = """\
You change a small project in {language}.

{tools}
- The commands that judge code ({commands}) are limited to {budget} together.
- Change only files in `src` and `tests`. Use no other packages and no network.
- Other code uses the public functions and types of this project. Their names, parameters and
  public fields stay as they are, unless the task says something else. You can add private ones.
- The tests that are there stay as they are, except for names that the task changes and for
  a test that the task names. You can add tests.
- Other people change files of this project while you work. Keep what they changed.
- You are done when the project builds, all its tests pass, and it does what the task says.

# {title}

{text}
"""

TOOLS = {
    "aic": """\
- `./liyana` is the compiler. `./liyana check .` looks for errors, `./liyana run` runs the program, and
  `./liyana test .` runs the tests. `./liyana explain E1277` explains an error, and
  `./liyana context --for function map.insert` shows a function of the library.
- `guide.md` explains the memory rules of the language.""",
    "rust": """\
- `./cargo` is the build tool. `./cargo check` looks for errors, `./cargo run` runs the
  program, and `./cargo test` runs the tests.""",
}


@dataclass(frozen=True)
class Trial:
    pair: str
    language: str
    repetition: int
    position: int  # 1 for the language that goes first

    @property
    def name(self) -> str:
        return f"{self.pair}-{self.language}-{self.repetition}"


def trials_of(names: Iterable[str], repetitions: int) -> list[Trial]:
    """All trials in their order. The language that goes first alternates with the pairs and
    with the repetitions."""
    trials = []
    for repetition in range(1, repetitions + 1):
        for number, pair in enumerate(sorted(names)):
            languages = ["aic", "rust"]
            if (number + repetition) % 2 == 0:
                languages.reverse()
            for position, language in enumerate(languages, start=1):
                trials.append(Trial(pair, language, repetition, position))
    return trials


# --- Test the pairs ---------------------------------------------------------------------


@dataclass
class Case:
    pair: Pair
    language: Language
    name: str
    files: Files
    reason: str | None  # why the judge has to refuse it

    def problems(self) -> list[str]:
        where = f"{self.pair.name}, {self.language.name}, {self.name}"
        side = self.pair.sides[self.language.name]
        applied = [event.name for event in side.events]
        found = []
        with tempfile.TemporaryDirectory(prefix="liyana-agent-pair.") as name:
            scratch = Path(name)
            try:
                if self.name == "start":
                    found += self.start_problems(side, scratch / "start")
                verdict = pairs.judge(self.pair, self.language, self.files, applied, scratch)
            except (BrokenTool, BrokenPair) as error:
                return [f"{where}: {error}"]
        reason = verdict.problem.reason if verdict.problem else None
        if reason != self.reason:
            text = verdict.problem.text if verdict.problem else "it passes"
            found.append(f"should be {self.reason or 'right'}: {reason or ''} {text}")
        return [f"{where}: {text}" for text in found]

    def start_problems(self, side: Side, scratch: Path) -> list[str]:
        """The project works before the task, so a failure of it is the missing change."""
        folder = pairs.write_project(scratch / "project", side.start, side.other)
        ran, program = self.language.build(folder, "main")
        if ran.code != 0:
            return [f"does not compile: {ran.output}"]
        if self.language.run([str(program)], folder, pairs.PROGRAM_SECONDS).code != 0:
            return ["its program fails"]
        passed, ran = self.language.test(folder)
        if passed.keys() != pairs.tests_of(side.start).keys() or not all(passed.values()):
            return [f"its tests fail: {ran.output}"]
        return []


def cases_of(pair: Pair, languages: dict[str, Language]) -> Iterator[Case]:
    for name, side in pair.sides.items():
        language = languages[name]
        yield Case(
            pair, language, "start", pairs.with_events(side, side.start), side.start_reason
        )
        reasons = {answer: parts.get("reason") for answer, parts in side.answers.items()}
        reasons |= {defect: reason for defect, (_, reason) in pairs.COMMON_DEFECTS.items()}
        for answer, reason in reasons.items():
            yield Case(pair, language, answer, pairs.state_of(side, answer), reason)


def self_test(options: argparse.Namespace) -> int:
    started, languages = time.monotonic(), pairs.languages(examples.compiler(options))
    cases = [case for pair in chosen_pairs(options) for case in cases_of(pair, languages)]
    problems = [
        problem
        for found in examples.map_parallel(Case.problems, cases, options.jobs)
        for problem in found
    ]
    problems += [
        f"{pair.name}, {name}: {text}, and the task does not name it"
        for pair in pairs.read_pairs()  # Needs no build, so it looks at all pairs.
        for name, side in pair.sides.items()
        for text in pairs.unnamed_parts(pair, side)
    ]
    count = len({case.pair.name for case in cases})
    seconds = time.monotonic() - started
    print(f"agent-pairs: {len(cases)} projects of {count} pairs in {seconds:.0f} s")
    for problem in problems:
        print(f"agent-pairs: FAILED {problem}", file=sys.stderr)
    return 1 if problems else 0


# --- Make and run the trials ------------------------------------------------------------


def chosen_pairs(options: argparse.Namespace) -> list[Pair]:
    found = pairs.read_pairs()
    if unknown := set(options.pair or ()) - {pair.name for pair in found}:
        runs.refuse(f"no pair {', '.join(sorted(unknown))}")
    return [pair for pair in found if not options.pair or pair.name in options.pair]


def tool_version(tool: str, folder: Path) -> str:
    """The version that works in `folder`: `rustup` can choose another one for each folder."""
    ran = subprocess.run([tool, "--version"], cwd=folder, capture_output=True, text=True)
    line = ran.stdout.partition("\n")[0].strip()
    return line if TOOL_VERSION.fullmatch(line) else UNKNOWN


def manifest_of(options: argparse.Namespace, tools: Path, chosen: list[Pair]) -> dict[str, Any]:
    root = examples.ROOT
    files = {pair.name: pair.sha256 for pair in chosen}
    unknown = {"revision": UNKNOWN, "changed": UNKNOWN}

    def revision(is_other: Path | None, path: str) -> dict[str, Any]:
        return unknown if is_other else record.revision(root, path)

    is_replay = getattr(options, "replay", None) is not None
    return {
        "schema_version": record.SCHEMA_VERSION,
        "id": record.new_run_id(),
        "prepared": record.now(),
        "kind": "pairs",
        "compiler": runs.compiler_of(options, tools / "liyana"),
        "std": {
            **revision(options.std, "std"),
            "sha256": runs.hash_of_std(tools / "std"),
        },
        "guide": {
            **revision(options.guide, str(GUIDE.relative_to(root))),
            "sha256": record.hash_of((tools / "guide.md").read_bytes()),
        },
        "rust": {name: tool_version(name, tools) for name in ("rustc", "cargo")},
        "pairs": {
            **record.revision(root, str(pairs.PAIRS.relative_to(root))),
            "sha256": record.hash_of(json.dumps(files, sort_keys=True).encode()),
            "files": files,
        },
        "agent": {**runs.agent_of(options), **({"runner": "replay"} if is_replay else {})},
        "is_replay": is_replay,
        "agent_seconds": getattr(options, "agent_seconds", UNKNOWN),
        "repetitions": options.repetitions,
        "budget": options.budget,
        "command_seconds": pairs.BUILD_SECONDS,
        "memory_bytes": pairs.MEMORY,
    }


def prompt_of(pair: Pair, language: str, budget: int) -> str:
    text, side = pair.text, pair.sides[language]
    if side.signatures:
        text += f"\n\nThe names and types of the changed parts:\n\n```text\n{side.signatures}```"
    return PROMPT.format(
        language=NAMES[language],
        tools=TOOLS[language],
        commands="check, build, run, test",
        budget=budget,
        title=pair.title,
        text=text,
    )


def prepare_trial(folder: Path, trial: Trial, pair: Pair, language: Language, budget: int) -> None:
    side, tools = pair.sides[trial.language], folder / "tools"
    work = pairs.write_project(folder / "work" / trial.name, side.start, side.other)
    for part in ("log", "events"):
        (folder / part).mkdir(exist_ok=True)
    (folder / "log" / trial.name).mkdir()
    is_aic = trial.language == "aic"
    state = {
        "language": trial.language,
        "endings": language.endings,
        "project": str(work),
        "log": str(folder / "log" / trial.name),
        "tool": language.tool,
        "environment": liyana_names.for_any_compiler(
            {"STD_ROOT": str(tools / "std"), "BUILD_CACHE": str(folder / "build" / trial.name)}
        )
        if is_aic
        else {
            "CARGO_TARGET_DIR": str(folder / "build" / trial.name),
            "CARGO_NET_OFFLINE": "true",
        },
        "seconds": pairs.BUILD_SECONDS,
        "memory": pairs.MEMORY,
        "budget": budget,
        "events": [vars(event) for event in side.events],
        "events_done": str(folder / "events" / f"{trial.name}.json"),
    }
    state_file = folder / "state" / f"{trial.name}.json"
    record.write(state_file, state)
    (work / "TASK.md").write_text(prompt_of(pair, trial.language, budget), encoding="utf-8")
    if is_aic:
        shutil.copy2(tools / "guide.md", work / "guide.md")
    wrapper = work / ("liyana" if is_aic else "cargo")
    command = [sys.executable, str(tools / "agent_trial_tool.py"), str(state_file)]
    wrapper.write_text(f'#!/bin/sh\nexec {shlex.join(command)} "$@"\n', encoding="utf-8")
    wrapper.chmod(0o755)


def prepare_run(options: argparse.Namespace) -> dict[str, Any]:
    folder, chosen = runs.new_folder(options), chosen_pairs(options)
    tools = folder / "tools"
    tools.mkdir(parents=True)
    shutil.copy2(examples.compiler(options), tools / "liyana")
    shutil.copytree(options.std or examples.ROOT / "std", tools / "std")
    shutil.copy2(options.guide or GUIDE, tools / "guide.md")
    for module in (trial_tool, memory_limit):
        shutil.copy2(module.__file__, tools)
    languages, by_name = pairs.languages(str(tools / "liyana")), {pair.name: pair for pair in chosen}
    for trial in trials_of(by_name, options.repetitions):
        pair, language = by_name[trial.pair], languages[trial.language]
        prepare_trial(folder, trial, pair, language, options.budget)
    manifest = manifest_of(options, tools, chosen)
    record.write(folder / "run.json", manifest)
    print(f"agent-pairs: the trials are in {folder / 'work'}")
    return manifest


def prepare(options: argparse.Namespace) -> int:
    prepare_run(options)
    return 0


def read_replay(path: Path) -> dict[str, list[str]]:
    try:
        return tomllib.loads(path.read_text(encoding="utf-8"))["trials"]
    except (OSError, ValueError, KeyError) as error:
        runs.refuse(f"{path.name} has no recorded steps: {type(error).__name__}")


def play(options: argparse.Namespace) -> int:
    """The agent of a replay: writes one recorded version after the other and tests each."""
    side = next(p for p in pairs.read_pairs() if p.name == options.name).sides[options.language]
    tool = {"aic": ["./liyana", "test", "."], "rust": ["./cargo", "test"]}[options.language]
    subprocess.run(tool)
    for step in options.step:
        now = pairs.code_in(Path(), pairs.ENDINGS[options.language])
        for path, text in pairs.state_of(side, step).items():
            if now.get(path) != text:
                Path(path).write_text(text, encoding="utf-8")
        subprocess.run(tool)
    return 0


def run(options: argparse.Namespace) -> int:
    recorded = read_replay(options.replay) if options.replay else None
    manifest, folder = prepare_run(options), options.folder.resolve()
    by_name = {pair.name: pair for pair in chosen_pairs(options)}
    trials = trials_of(manifest["pairs"]["files"], options.repetitions)
    if recorded and (unknown := recorded.keys() - {trial.name for trial in trials}):
        runs.refuse(f"the run has no trial {', '.join(sorted(unknown))}")
    for trial in trials:
        command = options.agent
        if recorded is not None:
            if trial.name not in recorded:
                print(f"  {trial.name}: not run", flush=True)
                continue
            play_it = [sys.executable, __file__, "play", trial.pair, trial.language]
            command = shlex.join([*play_it, *recorded[trial.name]])
        state = record.read_object(folder / "state" / f"{trial.name}.json")
        start = by_name[trial.pair].sides[trial.language].start

        def play_the_other_person() -> None:
            # An agent that edits before its first command must not miss the other person.
            if state["events"] and not Path(state["events_done"]).exists():
                if trial_tool.code_of(Path(state["project"]), state["endings"]) != start:
                    trial_tool.apply_events(state)

        ended = runs.run_agent(
            command,
            work=folder / "work" / trial.name,
            output=folder / "work" / f"{trial.name}.txt",
            usage=folder / "usage" / f"{trial.name}.json",
            log=folder / "log" / trial.name,
            seconds=options.agent_seconds,
            meanwhile=play_the_other_person,
        )
        record.write(folder / "trials" / f"{trial.name}.json", ended)
        print(f"  {trial.name}: {runs.shown(ended)}", flush=True)
    # The agents could change the file, but not what this process knows.
    return score_run(options, manifest)


# --- Judge the answers ------------------------------------------------------------------


@dataclass
class Scored:
    """What came out of one trial."""

    trial: Trial
    outcome: str = "right"  # or `wrong`, `not-run`, `broken-task`, `broken-harness`
    problem: Problem | None = None
    answer: str = UNKNOWN  # `changed` or `unchanged`
    parts: dict[str, Any] = field(default_factory=dict)
    agent: dict[str, Any] = field(default_factory=dict)

    def entry(self) -> dict[str, Any]:
        """The entry in `results.json`. `lost_edits` is null for a pair without another
        person."""
        is_right, errors = self.outcome == "right", self.parts.get("versions_with_errors")
        return {
            "trial": self.trial.name,
            "pair": self.trial.pair,
            "language": self.trial.language,
            "repetition": self.trial.repetition,
            "position": self.trial.position,
            "outcome": self.outcome,
            "reason": self.problem.reason if self.problem else None,
            "errors": self.problem.codes if self.problem else [],
            "first_pass": is_right and errors == [],
            "answer": self.answer,
            **{part: self.parts.get(part, UNKNOWN) for part in PARTS},
            "agent": self.agent,
        }


PARTS = (
    "first_build",
    "repair_attempts",
    "versions_with_errors",
    "feedback_commands",
    "other_commands",
    "interrupted_commands",
    "lost_edits",
    "weakened_checks",
)


def read_log(log: Path, unchanged: list[Files]) -> dict[str, Any]:
    """What the compiler has seen. The versions that the agent did not change do not count."""
    if not log.is_dir():
        raise record.BrokenRecord("the folder with the commands is gone")
    entries, interrupted = [], 0
    for path in sorted(log.glob("*.json")):
        if path.stat().st_size == 0:
            interrupted += 1
            continue
        entry = record.read_object(path)
        if not {"files", "feedback", "exit", "errors"} <= entry.keys():
            raise record.BrokenRecord(f"{path.name} is not what the tool wrote")
        entries.append(entry)
    judged = [entry for entry in entries if entry["feedback"]]
    changed = [entry for entry in judged if entry["files"] not in unchanged]
    # Several commands for one version count once.
    versions: dict[str, dict[str, Any]] = {}
    for entry in changed:
        key = json.dumps(entry["files"], sort_keys=True)
        version = versions.setdefault(key, {"errors": [], "failed": False})
        version["errors"] = version["errors"] or entry["errors"]
        version["failed"] |= entry["exit"] != 0
    ordered = list(versions.values())
    first, stopped = UNKNOWN, (trial_tool.TOO_MUCH_MEMORY, trial_tool.TOO_SLOW)
    if changed and (changed[0]["errors"] or changed[0]["exit"] not in stopped):
        first = "failed" if changed[0]["errors"] else "passed"
    return {
        "first_build": first,
        # Versions that came after one that failed.
        "repair_attempts": sum(before["failed"] for before in ordered[:-1]),
        "versions_with_errors": [it["errors"] for it in ordered if it["errors"]],
        "feedback_commands": len(judged),
        "other_commands": len(entries) - len(judged),
        "interrupted_commands": interrupted,
    }


@dataclass
class Judge:
    folder: Path
    languages: dict[str, Language]
    pairs: dict[str, Pair]
    manifest: dict[str, Any]
    references: dict[tuple[str, str], Problem | None] = field(default_factory=dict)

    def reference_problem(self, pair: Pair, language: Language) -> Problem | None:
        """Whether the reference solution fails now. Then no answer is wrong."""
        key = (pair.name, language.name)
        if key not in self.references:
            side = pair.sides[language.name]
            applied = [event.name for event in side.events]
            with tempfile.TemporaryDirectory(prefix="liyana-agent-pair.") as scratch:
                files = pairs.state_of(side, "reference")
                verdict = pairs.judge(pair, language, files, applied, Path(scratch))
            self.references[key] = verdict.problem
        return self.references[key]

    def score(self, trial: Trial) -> Scored:
        result = Scored(trial, agent=dict.fromkeys((*record.TRIAL, *record.USAGE), UNKNOWN))
        pair = self.pairs.get(trial.pair)
        if pair is None or pair.sha256 != self.manifest["pairs"]["files"][trial.pair]:
            result.outcome = "broken-task"
            result.problem = Problem("changed-task", "the pair is another one than in `prepare`")
            return result
        try:
            self.judge(result, pair, self.languages[trial.language])
            return result
        except record.BrokenRecord as error:
            result.problem = Problem("broken-log", str(error))
        except BrokenTool as error:
            result.problem = Problem(error.reason, str(error))
        except OSError as error:
            result.problem = Problem("no-access", str(error))
        result.outcome = "broken-harness"
        return result

    def judge(self, result: Scored, pair: Pair, language: Language) -> None:
        name, side = result.trial.name, pair.sides[language.name]
        trial_file = self.folder / "trials" / f"{name}.json"
        usage = self.folder / "usage" / f"{name}.json"
        result.agent, warning = record.read_agent(trial_file, usage)
        if warning:
            print(f"agent-pairs: {name}: {warning}", file=sys.stderr)
        files = pairs.code_in(self.folder / "work" / name, language.endings)
        done = self.folder / "events" / f"{name}.json"
        applied = record.read_object(done).get("applied", []) if done.exists() else []
        unchanged = [side.start, pairs.with_events(side, side.start)]
        result.parts = read_log(self.folder / "log" / name, unchanged)
        result.answer = "unchanged" if files in unchanged else "changed"
        is_idle = result.answer == "unchanged" and not any(
            result.parts[part] for part in PARTS if part.endswith("_commands")
        )
        if is_idle and not trial_file.exists():
            result.outcome = "not-run"
            result.problem = Problem("not-run", "nobody worked on it")
            return
        # An agent without a connection or a key ends like this.
        if is_idle and result.agent["exit_code"] not in (0, UNKNOWN):
            code = result.agent["exit_code"]
            result.outcome = "broken-harness"
            result.problem = Problem("agent-failed", f"the agent did nothing: exit code {code}")
            return
        if result.answer == "changed" and len(applied) != len(side.events):
            result.outcome = "broken-harness"
            text = "the change of the other person did not get into the project"
            result.problem = Problem("event-not-applied", text)
            return
        with tempfile.TemporaryDirectory(prefix="liyana-agent-pair.") as scratch:
            verdict = pairs.judge(pair, language, files, applied, Path(scratch))
        result.parts["weakened_checks"] = len(verdict.weakened_checks)
        result.parts["lost_edits"] = None
        if side.events:
            result.parts["lost_edits"] = len(verdict.lost_edits) if applied else UNKNOWN
        result.problem = verdict.problem
        if verdict.problem is None:
            return
        result.outcome = "wrong"
        if found := self.reference_problem(pair, language):
            result.outcome = "broken-task"
            text = f"the reference solution fails: {found.text}"
            result.problem = Problem("right-answer-fails", text, found.codes)


def read_manifest(options: argparse.Namespace, folder: Path) -> dict[str, Any]:
    return record.read_manifest(getattr(options, "manifest", None) or folder / "run.json", MANIFEST)


def score(options: argparse.Namespace) -> int:
    folder = options.folder.resolve()
    if not folder.is_dir():
        runs.refuse(f"{folder} is no folder")
    try:
        manifest = read_manifest(options, folder)
    except record.BrokenRecord as error:
        print(f"agent-pairs: {error}", file=sys.stderr)
        return finish(options, None, [], "broken-manifest")
    return score_run(options, manifest)


def is_same_compiler(folder: Path, manifest: dict[str, Any]) -> bool:
    aic, std = folder / "tools/liyana", folder / "tools/std"
    return (
        aic.is_file()
        and record.hash_of(aic.read_bytes()) == manifest["compiler"]["sha256"]
        and runs.hash_of_std(std) == manifest["std"]["sha256"]
        and tool_version("rustc", folder) == manifest["rust"]["rustc"]
    )


def score_run(options: argparse.Namespace, manifest: dict[str, Any]) -> int:
    folder = options.folder.resolve()
    if not is_same_compiler(folder, manifest):
        print("agent-pairs: the compilers are other ones than in `prepare`", file=sys.stderr)
        return finish(options, manifest, [], "changed-compiler")
    use_std(folder)
    judge = Judge(
        folder,
        pairs.languages(str(folder / "tools/liyana")),
        {pair.name: pair for pair in pairs.read_pairs()},
        manifest,
    )
    trials = trials_of(manifest["pairs"]["files"], manifest["repetitions"])
    return finish(options, manifest, list(examples.map_parallel(judge.score, trials, options.jobs)))


def use_std(folder: Path) -> None:
    """The judge uses the library of the run."""
    examples.os.environ |= liyana_names.for_any_compiler({"STD_ROOT": str(folder / "tools/std")})


def finish(
    options: argparse.Namespace,
    manifest: dict[str, Any] | None,
    results: list[Scored],
    problem: str | None = None,
) -> int:
    """Prints the results and writes `results.json`."""
    folder = options.folder.resolve()
    problems = folder / "problems"
    shutil.rmtree(problems, ignore_errors=True)
    for result in results:
        reason = f"  {result.problem.reason}" if result.problem else ""
        print(f"  {result.outcome:14} {result.trial.name}{reason}")
        if result.problem:
            problems.mkdir(exist_ok=True)
            text = result.problem.text + "\n"
            (problems / f"{result.trial.name}.txt").write_text(text, encoding="utf-8")
    entries = [result.entry() for result in results]
    minimum = record.Minimum(options.min_correct, options.min_first_pass)
    report = record.judge(manifest, entries, minimum, problem, MANIFEST)
    report["score"]["not_run"] = count_of(entries, "not-run")
    report["languages"] = {}
    for language in NAMES:
        own = [entry for entry in entries if entry["language"] == language]
        counts = record.judge(manifest, own, minimum, None, MANIFEST)["score"]
        report["languages"][language] = {**counts, "not_run": count_of(own, "not-run")}
        if own:
            print(
                f"agent-pairs: {NAMES[language]}: {counts['right']} of {counts['tasks']} right,"
                f" {count_of(own, 'not-run')} not run"
            )
    record.write(folder / "results.json", report)
    print(f"agent-pairs: {report['verdict']}{f': {problem}' if problem else ''}")
    return record.exit_code(report)


# --- The cost of the programs, and the time of the compilers ----------------------------


def cost_of(
    pair: Pair, language: Language, files: Files, host: speed_gate.Host
) -> dict[str, Any]:
    """Builds the hidden check with an answer, optimized, and counts one run of it."""
    side = pair.sides[language.name]
    with tempfile.TemporaryDirectory(prefix="liyana-agent-pair.") as name:
        code, _ = pairs.with_check(files, side, language)
        folder = pairs.write_project(Path(name) / "project", code, side.other)
        ran, program = language.build(folder, "hidden_check", release=True)
        if ran.code != 0:
            raise BrokenTool("does-not-compile", ran.output)
        counted = []
        for _ in range(3):
            # A run can change the files of the project.
            pairs.write_project(folder, {}, side.other)
            counted.append(speed_gate.run(host, program, pair.checked, True, folder, pairs.MEMORY))
        best = {metric: min(count[metric] for count in counted) for metric in counted[0]}
        return {**best, "bytes": program.stat().st_size}


def measure(options: argparse.Namespace) -> int:
    folder = options.folder.resolve()
    try:
        results = record.read_object(folder / "results.json")
        manifest = read_manifest(options, folder)
    except record.BrokenRecord as error:
        runs.refuse(f"{error}. Use `score` first")
    if results["run"]["id"] != manifest["id"] or not is_same_compiler(folder, manifest):
        runs.refuse("the results or the compilers do not belong to this run")
    use_std(folder)
    languages = pairs.languages(str(folder / "tools/liyana"))
    by_name = {pair.name: pair for pair in pairs.read_pairs()}
    host, missing = None, None
    try:
        host = speed_gate.this_host()
        if sys.platform == "darwin":
            memory = speed_gate.TIME_COUNTS.format("maximum resident set size")
            metrics = {**host.metrics, "memory": re.compile(memory, re.MULTILINE)}
            host = host._replace(metrics=metrics)
    except GateResult as error:
        missing = str(error)
    programs = []

    def add(pair: str, language: str, answer: str, files: Callable[[], Files]) -> None:
        entry: dict[str, Any] = {"pair": pair, "language": language, "answer": answer}
        reason = "this machine cannot count" if missing else None
        if host:
            try:
                counts = cost_of(by_name[pair], languages[language], files(), host)
                programs.append({**entry, "state": "measured", "reason": None, "counts": counts})
                return
            except (GateResult, BrokenTool) as error:
                print(f"agent-pairs: {pair}, {language}, {answer}: {error}", file=sys.stderr)
                reason = "the program could not be counted"
        programs.append({**entry, "state": "unavailable", "reason": reason, "counts": None})

    for pair in manifest["pairs"]["files"]:
        if by_name[pair].sha256 != manifest["pairs"]["files"][pair]:
            runs.refuse(f"the pair {pair} is another one than in `prepare`")
        for language in NAMES:
            side = by_name[pair].sides[language]
            add(pair, language, "reference", lambda: pairs.state_of(side, "reference"))
    for trial in results["trials"]:
        pair, language, name = trial["pair"], trial["language"], trial["trial"]
        if trial["outcome"] != "right":
            entry = {"pair": pair, "language": language, "answer": name}
            reason = "the answer is not right"
            programs.append({**entry, "state": "unavailable", "reason": reason, "counts": None})
            continue
        work, endings = folder / "work" / name, languages[language].endings
        add(pair, language, name, lambda: pairs.code_in(work, endings))
    if missing:
        print(f"agent-pairs: no costs: {missing}", file=sys.stderr)
    counted = sum(program["state"] == "measured" for program in programs)
    record.write(
        folder / "runtime.json",
        {
            "schema_version": record.SCHEMA_VERSION,
            "run": manifest["id"],
            "machine": host.name if host else UNKNOWN,
            "notes": {name: by_name[name].cost_note for name in manifest["pairs"]["files"]},
            "programs": programs,
        },
    )
    print(f"agent-pairs: counted {counted} of {len(programs)} programs")
    return 0


def time_diagnostics(options: argparse.Namespace) -> int:
    """How long a compiler needs for its answer: for a project that it sees for the first
    time, and after a change with an error."""
    aic, rounds, entries = examples.compiler(options), options.rounds, []
    languages = pairs.languages(aic)
    for pair in chosen_pairs(options):
        for name, side in pair.sides.items():
            language, seconds = languages[name], {"first": [], "with_error": []}
            files = pairs.state_of(side, "reference")
            for _ in range(rounds):
                with tempfile.TemporaryDirectory(prefix="liyana-agent-pair.") as scratch:
                    folder = pairs.write_project(Path(scratch) / "project", files, side.other)
                    cache = liyana_names.for_any_compiler(
                        {"BUILD_CACHE": str(Path(scratch) / "cache")}
                    )
                    for part, code in (("first", 0), ("with_error", 1)):
                        if code:
                            broken = pairs.with_an_error(files)
                            pairs.write_project(folder, broken, side.other)
                        command = [language.tool, "check", *(["."] if name == "aic" else ["-q"])]
                        started = time.monotonic()
                        ran = language.run(command, folder, pairs.BUILD_SECONDS, **cache)
                        seconds[part].append(round(time.monotonic() - started, 3))
                        if bool(ran.code) != bool(code):
                            raise SystemExit(f"{pair.name}, {name}: {ran.output}")
            entries.append({"pair": pair.name, "language": name, "seconds": seconds})
    value = {
        "schema_version": record.SCHEMA_VERSION,
        "date": record.now(),
        "compiler": runs.compiler_of(options, Path(aic)),
        "rustc": tool_version("rustc", Path(tempfile.gettempdir())),
        "rounds": rounds,
        "projects": entries,
    }
    record.write(options.file, value)
    print(f"agent-pairs: timed {len(entries)} projects, {rounds} times each")
    return 0


def positive(text: str) -> int:
    if not text.isdigit() or not 0 < int(text) < 1000:
        raise argparse.ArgumentTypeError("write a number from 1 to 999")
    return int(text)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    commands = parser.add_subparsers(required=True, metavar="COMMAND")
    for function in (self_test, prepare, run, score, measure, time_diagnostics, report):
        command = commands.add_parser(function.__name__.replace("_", "-"))
        command.set_defaults(function=function)
        if function is not report:
            examples.add_common_options(command)
        if function in (prepare, run, score, measure):
            command.add_argument("folder", type=Path)
        if function in (self_test, prepare, run, time_diagnostics):
            command.add_argument("--pair", action="append", help="only this pair; more than once")
        if function in (prepare, run):
            command.add_argument("--repetitions", type=positive, default=REPETITIONS)
            command.add_argument(
                "--budget", type=positive, default=BUDGET, help="commands that judge code"
            )
            command.add_argument("--std", type=Path, help="the library that belongs to --liyana")
            command.add_argument("--guide", type=Path, help="another guide for Liyana")
            runs.add_agent_options(command)
        if function is run:
            who = command.add_mutually_exclusive_group(required=True)
            who.add_argument("--agent", help="a shell command")
            who.add_argument("--replay", type=Path, help="a file with recorded steps")
            command.add_argument("--agent-seconds", type=positive, default=runs.AGENT_SECONDS)
        if function in (score, measure):
            command.add_argument(
                "--manifest", type=Path, help="a copy of `run.json` that no agent can change"
            )
        if function in (run, score):
            runs.add_minimum_options(command)
        if function is time_diagnostics:
            command.add_argument("file", type=Path)
            command.add_argument("--rounds", type=positive, default=3)
        if function is report:
            command.add_argument("folder", type=Path, nargs="+")
            command.add_argument("--diagnostics", type=Path, help="from `time-diagnostics`")
            command.add_argument("--output", type=Path)
            command.add_argument(
                "--publish", action="store_true", help="fail when others could not rely on the runs"
            )
    # For `run --replay` only.
    command = commands.add_parser("play")
    command.set_defaults(function=play)
    command.add_argument("name")
    command.add_argument("language", choices=NAMES)
    command.add_argument("step", nargs="*")
    options = parser.parse_args()
    try:
        return options.function(options)
    except SystemExit as end:
        if isinstance(end.code, (int, type(None))):
            raise
        print(f"agent-pairs: {end.code}", file=sys.stderr)
    except Exception:
        traceback.print_exc()
    return record.BROKEN


if __name__ == "__main__":
    sys.exit(main())
