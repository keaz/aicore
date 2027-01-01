"""What `agent-tasks.py` and `agent-pairs.py` share: the options of a run, where its tools
come from, and one agent at work with its time limit."""

from __future__ import annotations

import argparse
import contextlib
import os
import subprocess
import sys
import tempfile
import time
from collections.abc import Callable
from pathlib import Path
from typing import Any, NoReturn

import agent_task_record as record
import example_programs as examples

AGENT_SECONDS = 900

# The variable of an agent with the file for the numbers that only its runner knows.
USAGE_FILE = "LIYANA_TRIAL_USAGE"


def refuse(message: str) -> NoReturn:
    """Ends like `argparse` for a command line that cannot work."""
    print(f"{Path(sys.argv[0]).stem}: {message}", file=sys.stderr)
    raise SystemExit(2)


def add_agent_options(command: argparse.ArgumentParser) -> None:
    for name in ("--runner", "--model"):
        command.add_argument(name, type=record.identity, help="its name, for the record")
    command.add_argument(
        "--model-setting",
        action="append",
        default=[],
        type=record.setting,
        metavar="NAME=VALUE",
        help="for the record, such as effort=high; more than once",
    )


def add_minimum_options(command: argparse.ArgumentParser) -> None:
    for name, what in (
        ("--min-correct", "right answers"),
        ("--min-first-pass", "right answers without a version that did not compile"),
    ):
        command.add_argument(
            name,
            type=record.percentage,
            metavar="PERCENT",
            help=f"fail with fewer {what}, in percent of all tasks, such as 95%%",
        )


def agent_of(options: argparse.Namespace) -> dict[str, Any]:
    """Who works, for `run.json`."""
    return {
        "runner": options.runner or record.UNKNOWN,
        "model": options.model or record.UNKNOWN,
        "settings": dict(options.model_setting) or record.UNKNOWN,
    }


def new_folder(options: argparse.Namespace) -> Path:
    folder = options.folder.resolve()
    if folder.is_relative_to(examples.ROOT):
        refuse("use a folder outside of the repository, without other help")
    if folder.exists() and any(folder.iterdir()):
        refuse(f"{folder} is not empty")
    return folder


def version_of(aic: str) -> str:
    with tempfile.TemporaryDirectory(prefix="liyana-agent-task.") as scratch:
        printed = examples.run_aic(aic, "--version", scratch=Path(scratch)).stdout
    version = printed.decode("utf-8", "replace").strip()
    return version if record.VERSION.fullmatch(version) else record.UNKNOWN


def hash_of_std(folder: Path) -> str:
    return record.hash_of_files(folder, folder.rglob("*"))


def compiler_of(options: argparse.Namespace, aic: Path) -> dict[str, Any]:
    """The compiler of the run, for `run.json`."""
    unknown = {"revision": record.UNKNOWN, "changed": record.UNKNOWN}
    # Nobody knows what a compiler from somewhere else was built from.
    sources = ("src", "Cargo.toml", "Cargo.lock")
    built_from = unknown if options.aic else record.revision(examples.ROOT, *sources)
    return {
        "version": version_of(str(aic)),
        **built_from,
        "sha256": record.hash_of(aic.read_bytes()),
    }


def stop_commands(log: Path) -> None:
    """Stops what the compiler in the folder of a task still runs. It is not in the process
    group of the agent."""
    for path in log.glob("*.pid"):
        with contextlib.suppress(FileNotFoundError, ValueError):
            examples.stop_group(int(path.read_text()))


def run_agent(
    command: str,
    work: Path,
    output: Path,
    usage: Path,
    log: Path,
    seconds: int,
    meanwhile: Callable[[], None] | None = None,
) -> dict[str, Any]:
    """Starts an agent in `work`, with `TASK.md` as its input, and returns how it ended.
    `meanwhile` is called again and again as long as the agent works."""
    usage.parent.mkdir(exist_ok=True)
    date, started = record.now(), time.monotonic()
    code: int | str = record.UNKNOWN
    with (work / "TASK.md").open() as prompt, output.open("w") as out:
        agent = subprocess.Popen(
            command,
            shell=True,
            cwd=work,
            env=dict(os.environ, **{USAGE_FILE: str(usage)}),
            stdin=prompt,
            stdout=out,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        try:
            while code == record.UNKNOWN and (left := started + seconds - time.monotonic()) > 0:
                if meanwhile:
                    meanwhile()
                    left = min(left, 0.2)
                with contextlib.suppress(subprocess.TimeoutExpired):
                    code = agent.wait(timeout=left)
        finally:
            examples.stop_group(agent.pid)
            agent.wait()
            stop_commands(log)
    end = "stopped" if code == record.UNKNOWN else "finished"
    needed = round(time.monotonic() - started, 1)
    return {"started": date, "seconds": needed, "end": end, "exit_code": code}


def shown(trial: dict[str, Any]) -> str:
    end = "stopped" if trial["end"] == "stopped" else f"exit code {trial['exit_code']}"
    return f"{end} after {trial['seconds']:.0f} s"
