"""The result and the report of a gate that compares numbers with reviewed ones,
such as `memory-speed.py`."""

from __future__ import annotations

import os
import platform
import subprocess

import example_programs as examples

REPORT_FORMAT = 1


class Result(Exception):
    """Ends the gate. The text is the reason."""

    def __init__(self, status: str, reason: str):
        super().__init__(reason)
        self.status = status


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


def about_this_run() -> dict:
    """What a person needs to judge the numbers of a report."""
    commit = first_line("git", "rev-parse", "HEAD")
    run = None
    if os.environ.get("GITHUB_ACTIONS") == "true":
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
    return first_line(os.environ.get("AIC_CLANG") or "clang", "--version")
