"""The result and the report of a gate that compares something with a reviewed file,
such as `memory-speed.py`."""

from __future__ import annotations

import json
import os
import platform
import subprocess
import sys
import time
import traceback
from collections.abc import Callable
from pathlib import Path
from typing import NamedTuple

import example_programs as examples
import liyana_names

REPORT_FORMAT = 1


class Result(Exception):
    """Ends the gate. The text is the reason."""

    def __init__(self, status: str, reason: str):
        super().__init__(reason)
        self.status = status


class Unusable(Result):
    """There is nothing to compare with. This is more than a warning."""

    def __init__(self, reason: str):
        super().__init__("failed", reason)


def failed(reason: str) -> Result:
    return Result("failed", reason)


def first_line(*command: str) -> str | None:
    """What a tool says about its version, or nothing."""
    try:
        result = subprocess.run(command, cwd=examples.ROOT, capture_output=True, text=True)
    except OSError:
        return None
    lines = result.stdout.splitlines()
    return lines[0] if result.returncode == 0 and lines else None


def is_on_github() -> bool:
    return os.environ.get("GITHUB_ACTIONS") == "true"


def about_this_run() -> dict:
    """What a person needs to judge the numbers of a report."""
    commit = first_line("git", "rev-parse", "HEAD")
    run = None
    if is_on_github():
        server, repository, number, attempt = (
            os.environ.get(f"GITHUB_{name}")
            for name in ("SERVER_URL", "REPOSITORY", "RUN_ID", "RUN_ATTEMPT")
        )
        run = f"{server}/{repository}/actions/runs/{number}/attempts/{attempt}"
    return {
        "format": REPORT_FORMAT,
        "machine": {
            "system": platform.system(),
            "release": platform.release(),
            "processor": platform.machine(),
            "host": None,
        },
        "tools": {"clang": clang_version(), "valgrind": first_line("valgrind", "--version")},
        "revision": {
            "commit": commit,
            "changed_files": bool(first_line("git", "status", "--porcelain", "-uno")),
        },
        "run": run,
    }


def clang_version() -> str | None:
    return first_line(liyana_names.setting("CLANG") or "clang", "--version")


def set_environment(*kept: str) -> None:
    """Removes the settings, except `CLANG` and `kept`. They can change what a program does, and
    also what the compiler says about it."""
    for name in list(os.environ):
        if liyana_names.is_setting(name) and name.partition("_")[2] not in ("CLANG", *kept):
            del os.environ[name]
    os.environ["LIYANA_STD_ROOT"] = str(examples.ROOT / "std")


def first_error(result: subprocess.CompletedProcess[bytes]) -> str:
    """The line of the output that says why a command failed."""
    lines = (result.stdout + result.stderr).decode("utf-8", "replace").splitlines()
    errors = [line for line in lines if "error" in line.lower()]
    return (errors or lines or ["no message"])[0].strip()


def markdown_cell(text: str) -> str:
    return text.replace("|", "\\|").replace("\n", " ")


def write_summary(lines: list[str]) -> None:
    """Adds Markdown to the page of a run on GitHub."""
    if path := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(path, "a", encoding="utf-8") as file:
            file.write("\n".join(lines) + "\n")


class OlderCommit:
    """The commit where this branch left `ref`."""

    def __init__(self, root: Path, ref: str):
        self.root = root
        self.name = self.git("merge-base", ref, "HEAD").decode().strip()
        self.title = f"commit {self.name[:10]}"

    def git(self, *arguments: str) -> bytes:
        result = subprocess.run(["git", *arguments], cwd=self.root, capture_output=True)
        if result.returncode != 0:
            message = result.stderr.decode("utf-8", "replace").strip().splitlines()
            raise Unusable(f"git {arguments[0]}: {message[-1] if message else 'failed'}")
        return result.stdout

    def read(self, name: str) -> bytes:
        return self.git("show", f"{self.name}:{name}")

    def extract(self, target: Path, *folders: str) -> None:
        """Writes these folders to `target`, without those that the commit does not have."""
        known = self.git("ls-tree", "-d", "--name-only", self.name, "--", *folders).decode().split()
        if not known:
            raise Unusable(f"{self.title} has no {', '.join(folders)}")
        archive = self.git("archive", self.name, "--", *known)
        subprocess.run(["tar", "-xf", "-", "-C", str(target)], input=archive, check=True)


class ReviewGate(NamedTuple):
    """A gate whose result is a warning until a variable asks for more."""

    name: str
    # For the warnings on GitHub.
    title: str
    # With `1` in this setting, everything but a complete comparison without a loss is an
    # error.
    required: str
    results: Path

    def warn(self, text: str) -> None:
        print(f"::warning title={self.title}::{text}" if is_on_github() else f"{self.name}: {text}")

    def run(self, judge: Callable[[dict], tuple[str, str]], **about) -> int:
        """`judge` returns the status and the reason, and adds to the report. The result is
        the exit code."""
        set_environment(self.required)
        started = time.monotonic()
        # The report of an older run must not pass for one of this run.
        self.results.parent.mkdir(parents=True, exist_ok=True)
        self.results.unlink(missing_ok=True)
        report = about_this_run() | {"comparisons": []}
        required = liyana_names.setting(self.required) == "1"
        is_error = False
        try:
            status, reason = judge(report)
        except Result as result:
            status, reason = result.status, str(result)
            is_error = isinstance(result, Unusable)
        except (Exception, SystemExit) as error:
            # Such as a compiler that does not build.
            traceback.print_exc()
            status, reason, is_error = "failed", f"the gate stopped: {error!r}", True
        print(f"{self.name}: {time.monotonic() - started:.0f} s", flush=True)

        report |= {"status": status, "reason": reason, "required": required} | about
        self.results.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        is_error |= required and status != "passed"
        if status != "passed" and not is_error:
            self.warn(f"{status}, only a warning because {self.required} is not 1")
        stream = sys.stderr if is_error else sys.stdout
        print(f"{self.name}: {status.upper()}: {reason}", file=stream)
        return int(is_error)
