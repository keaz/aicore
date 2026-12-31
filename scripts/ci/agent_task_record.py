"""The records of `agent-tasks.py`: where a run came from, and whether its score is
high enough.

`run.json` says which tasks belong to a run and what they were prepared with.
`results.json` has the result. Both can become public, so nothing gets into them that
comes from an agent or from this computer as free text: no command, no path, no output
of a program. What is not known is `"unknown"`, which is not the same as 0.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import subprocess
import uuid
from collections.abc import Callable, Iterable
from dataclasses import dataclass
from datetime import datetime, timezone
from fractions import Fraction
from pathlib import Path
from typing import Any

SCHEMA_VERSION = 1
UNKNOWN = "unknown"

# The exit codes. 2 is a wrong command line, as in every program with `argparse`.
REACHED = 0
NOT_REACHED = 1
BROKEN = 3

TASK_NAME = re.compile(r"[a-z0-9]+(-[a-z0-9]+)*")
RUN_ID = re.compile(r"[0-9a-f]{32}")
SHA256 = re.compile(r"[0-9a-f]{64}")
COMMIT = re.compile(r"[0-9a-f]{40}|[0-9a-f]{64}")
TIME = re.compile(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ")
VERSION = re.compile(r"aic [0-9A-Za-z.+-]{1,40}")
PERCENTAGE = re.compile(r"(\d{1,3}(?:\.\d{1,2})?)%")
# Short words, so no mail address, no path and no usual key fits.
WORDS = r"[A-Za-z0-9]{1,16}(?:[.:+-][A-Za-z0-9]{1,16}){0,8}"
IDENTITY = re.compile(rf"(?=.*[a-z]){WORDS}(?:/{WORDS})?")
SETTING_NAME = re.compile(r"[a-z][a-z0-9_-]{0,31}")
SETTING_VALUE = re.compile(r"-?\d{1,9}(?:\.\d{1,6})?|[a-z][a-z-]{0,15}")

USAGE = ("tool_calls", "input_tokens", "output_tokens")


class BrokenRecord(Exception):
    """A file of the run is missing or is not what the script wrote."""


def identity(text: str) -> str:
    """The name of a model or of a runner on the command line."""
    if not IDENTITY.fullmatch(text):
        raise argparse.ArgumentTypeError("write a name such as `sonnet-5.6` or `vendor/model`")
    return text


def setting(text: str) -> tuple[str, str]:
    name, _, value = text.partition("=")
    if not SETTING_NAME.fullmatch(name) or not SETTING_VALUE.fullmatch(value):
        raise argparse.ArgumentTypeError("write a setting such as `effort=high`")
    return name, value


def percentage(text: str) -> Fraction:
    match = PERCENTAGE.fullmatch(text)
    if not match or Fraction(match[1]) > 100:
        raise argparse.ArgumentTypeError("write a percentage from `0%` to `100%`, such as `92.5%`")
    return Fraction(match[1])


def is_reached(count: int, total: int, minimum: Fraction) -> bool:
    """Compares without rounding. A run without tasks reaches nothing."""
    return total > 0 and count * 100 >= minimum * total


def rounded_down(count: int, total: int) -> float | str:
    """The percentage with one digit. Only a complete result is 100."""
    return count * 1000 // total / 10 if total else UNKNOWN


def shown(minimum: Fraction | None) -> str | None:
    return None if minimum is None else f"{float(minimum):g}%"


def hash_of(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def hash_of_files(root: Path, files: Iterable[Path]) -> str:
    """One hash for the names and the contents of the files. Files such as `._io.liy`,
    which macOS adds on some drives, do not count."""
    lines = [
        f"{hash_of(file.read_bytes())}  {file.relative_to(root).as_posix()}\n"
        for file in files
        if file.is_file() and not any(it.startswith(".") for it in file.relative_to(root).parts)
    ]
    return hash_of("".join(sorted(lines)).encode())


def run_git(root: Path, *arguments: str) -> str | None:
    """What `git` prints for the repository in `root`, and nothing when it fails."""
    # Git sets variables such as `GIT_DIR` for a hook, and they win over `-C`.
    env = {name: value for name, value in os.environ.items() if not name.startswith("GIT_")}
    command = ["git", "-C", str(root), *arguments]
    try:
        result = subprocess.run(command, capture_output=True, text=True, timeout=60, env=env)
    except (OSError, subprocess.TimeoutExpired):
        return None
    return result.stdout.strip() if result.returncode == 0 else None


def revision(root: Path, *paths: str) -> dict[str, Any]:
    """The commit of the repository, and whether files in `paths` differ from it."""
    commit = run_git(root, "rev-parse", "HEAD")
    changes = run_git(root, "status", "--porcelain", "--", *paths)
    if commit is None or changes is None:
        return {"revision": UNKNOWN, "changed": UNKNOWN}
    return {"revision": commit, "changed": bool(changes)}


def now() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def new_run_id() -> str:
    return uuid.uuid4().hex


def read_object(path: Path) -> dict[str, Any]:
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise BrokenRecord(f"{path.name} cannot be read: {type(error).__name__}") from error
    if not isinstance(value, dict):
        raise BrokenRecord(f"{path.name} has no JSON object")
    return value


def write(path: Path, value: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")


def is_count(value: object) -> bool:
    return type(value) is int and value >= 0


def is_text(pattern: re.Pattern[str]) -> Callable[[object], bool]:
    return lambda value: isinstance(value, str) and pattern.fullmatch(value) is not None


def known(check: Callable[[object], bool]) -> Callable[[object], bool]:
    return lambda value: value == UNKNOWN or check(value)


def each(
    name: re.Pattern[str], value: Callable[[object], bool]
) -> Callable[[object], bool]:
    return lambda found: isinstance(found, dict) and all(
        name.fullmatch(key) and value(part) for key, part in found.items()
    )


def fits(value: object, shape: Any) -> bool:
    """Whether a value has exactly the parts of `shape`."""
    if not isinstance(shape, dict):
        return shape(value)
    return (
        isinstance(value, dict)
        and value.keys() == shape.keys()
        and all(fits(value[name], part) for name, part in shape.items())
    )


REVISION = {
    "revision": known(is_text(COMMIT)),
    "changed": known(lambda value: isinstance(value, bool)),
    "sha256": is_text(SHA256),
}

AGENT = {
    "runner": known(is_text(IDENTITY)),
    "model": known(is_text(IDENTITY)),
    "settings": known(each(SETTING_NAME, is_text(SETTING_VALUE))),
}

# An agent could write into the file, so a file with another part is refused: its text
# would get into the results.
MANIFEST = {
    "schema_version": lambda value: value == SCHEMA_VERSION,
    "id": is_text(RUN_ID),
    "prepared": is_text(TIME),
    "compiler": {"version": known(is_text(VERSION)), **REVISION},
    "std": REVISION,
    "guide": REVISION,
    "tasks": {**REVISION, "files": each(TASK_NAME, is_text(SHA256))},
    "agent": AGENT,
    "agent_seconds": known(is_count),
}

TRIAL = {
    "started": is_text(TIME),
    "seconds": lambda value: type(value) in (int, float) and value >= 0,
    "end": lambda value: value in ("finished", "stopped"),
    "exit_code": known(lambda value: type(value) is int),
}


def read_manifest(path: Path, shape: dict[str, Any] = MANIFEST) -> dict[str, Any]:
    """`run.json`, or a copy of it that no agent can change."""
    manifest = read_object(path)
    if not fits(manifest, shape):
        raise BrokenRecord(f"{path.name} is not a record that `prepare` wrote")
    return manifest


def read_agent(trial: Path, usage: Path) -> tuple[dict[str, Any], str | None]:
    """What is known about the work of the agent on one task, and a warning when the
    numbers of the runner cannot be used."""
    agent: dict[str, Any] = dict.fromkeys((*TRIAL, *USAGE), UNKNOWN)
    if trial.exists():
        found = read_object(trial)
        if not fits(found, TRIAL):
            raise BrokenRecord(f"{trial.name} does not describe a trial")
        agent |= found
    if not usage.exists():
        return agent, None
    try:
        found = read_object(usage)
    except BrokenRecord as error:
        return agent, str(error)
    if not found.keys() <= set(USAGE) or not all(map(is_count, found.values())):
        return agent, f"{usage.name} can only have whole numbers for {', '.join(USAGE)}"
    return agent | found, None


@dataclass
class Minimum:
    """The parts of all tasks that have to be right, as the command line says."""

    correct: Fraction | None = None
    first_pass: Fraction | None = None

    def is_set(self) -> bool:
        return self.correct is not None or self.first_pass is not None


def judge(
    manifest: dict[str, Any] | None,
    trials: list[dict[str, Any]],
    minimum: Minimum,
    problem: str | None = None,
    shape: dict[str, Any] = MANIFEST,
) -> dict[str, Any]:
    """`results.json`. All tasks of the run count, also those without an answer."""
    total = len(trials)
    outcomes = [trial["outcome"] for trial in trials]
    right = outcomes.count("right")
    first_pass = sum(trial["first_pass"] for trial in trials)
    if problem is None and total == 0:
        problem = "no-tasks"
    if problem or "broken-task" in outcomes or "broken-harness" in outcomes:
        verdict = "broken"
    elif not minimum.is_set():
        verdict = "report-only"
    else:
        counts = ((right, minimum.correct), (first_pass, minimum.first_pass))
        is_enough = all(is_reached(n, total, part) for n, part in counts if part is not None)
        verdict = "reached" if is_enough else "not-reached"
    return {
        "schema_version": SCHEMA_VERSION,
        "run": {
            part: (manifest or {}).get(part, UNKNOWN)
            for part in shape
            if part != "schema_version"
        },
        "minimum": {"correct": shown(minimum.correct), "first_pass": shown(minimum.first_pass)},
        "score": {
            "tasks": total,
            "right": right,
            "wrong": outcomes.count("wrong"),
            "broken_task": outcomes.count("broken-task"),
            "broken_harness": outcomes.count("broken-harness"),
            "first_pass": first_pass,
            "right_percent": rounded_down(right, total),
            "first_pass_percent": rounded_down(first_pass, total),
        },
        "verdict": verdict,
        "problem": problem,
        "trials": trials,
    }


def exit_code(results: dict[str, Any]) -> int:
    return {"broken": BROKEN, "not-reached": NOT_REACHED}.get(results["verdict"], REACHED)
