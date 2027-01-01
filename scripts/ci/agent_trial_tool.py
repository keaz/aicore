#!/usr/bin/env python3
"""The compiler in the folder of a trial: `./liyana` or `./cargo`.

    agent_trial_tool.py STATE ARGUMENT...

`agent-pairs.py prepare` copies this file and `memory_limit.py` into the folder of a run, so an
agent sees no path of the repository. STATE is a JSON file that says which program to call and
where the log is. The tool keeps the code of the project at each command, stops commands that judge code when
their number is used up, and plays the other person who changes the project meanwhile.
"""

from __future__ import annotations

import contextlib
import json
import os
import re
import signal
import subprocess
import sys
import time
from collections.abc import Sequence
from pathlib import Path
from typing import Any

from memory_limit import MemoryLimit

# The commands that say whether code is right. Others, such as `explain` and `context`, are free.
FEEDBACK = {
    "aic": {"build", "check", "run", "test"},
    "rust": {"b", "bench", "build", "c", "check", "clippy", "r", "run", "rustc", "t", "test"},
}

# The exit code when no command is left. No compiler uses it.
NOTHING_LEFT = 125

# The exit codes of a command that this tool stopped.
TOO_MUCH_MEMORY = 123
TOO_SLOW = 124

ERROR_CODE = re.compile(r"\berror\[(E\d{4})\]")


def error_codes(output: str) -> list[str]:
    """The errors of a compiler in what a command printed, and nothing for a failed test."""
    if codes := sorted(set(ERROR_CODE.findall(output))):
        return codes
    return ["no code"] if "error: could not compile" in output else []


def replaced(text: str, find: str, replace: str, times: int = 1) -> str | None:
    """The text after an edit, or nothing when `find` is not there as often as it should."""
    return text.replace(find, replace) if text.count(find) == times else None


def code_of(project: Path, endings: Sequence[str]) -> dict[str, str]:
    return {
        path.relative_to(project).as_posix(): path.read_text(encoding="utf-8", errors="replace")
        for part in ("src", "tests")
        for path in sorted((project / part).rglob("*"))
        if path.suffix in endings and path.is_file() and not path.name.startswith(".")
    }


def write_whole(path: Path, text: str) -> None:
    """In one step, because a program can be stopped at any time."""
    new = path.with_name(f".{path.name}.{os.getpid()}")
    new.write_text(text, encoding="utf-8")
    new.replace(path)


def apply_events(state: dict[str, Any]) -> None:
    """Changes the project like another person, once. An edit whose place is gone is not made."""
    done = Path(state["events_done"])
    try:
        os.close(os.open(done, os.O_CREAT | os.O_EXCL | os.O_WRONLY))
    except FileExistsError:
        return
    applied = []
    for event in state["events"]:
        path = Path(state["project"], event["file"])
        text = path.read_text(encoding="utf-8") if path.is_file() else ""
        if (new := replaced(text, event["find"], event["replace"])) is not None:
            write_whole(path, new)
            applied.append(event["name"])
    write_whole(done, json.dumps({"applied": applied}))


def next_number(log: Path) -> int:
    number = len(list(log.glob("*.json"))) + 1
    while True:
        try:
            os.close(os.open(log / f"{number:03}.json", os.O_CREAT | os.O_EXCL | os.O_WRONLY))
            return number
        except FileExistsError:
            number += 1


def used(log: Path) -> int:
    """How many commands have judged code. One that was stopped counts too."""
    count = 0
    for path in log.glob("*.json"):
        with contextlib.suppress(ValueError):
            text = path.read_text(encoding="utf-8")
            count += not text or json.loads(text)["feedback"]
    return count


def call(state: dict[str, Any], arguments: list[str], running: Path) -> tuple[int, str]:
    environment = dict(os.environ, **state["environment"])
    command = subprocess.Popen(
        [state["tool"], *arguments],
        env=environment,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        start_new_session=True,
    )
    running.write_text(str(command.pid))
    limited = MemoryLimit(command.pid, state["memory"])
    try:
        with limited:
            output, _ = command.communicate(timeout=state["seconds"])
        code = command.returncode
        if limited.is_exceeded:
            output += f"\nstopped with more than {state['memory']:,} bytes of memory\n".encode()
            code = TOO_MUCH_MEMORY
    except subprocess.TimeoutExpired:
        os.killpg(command.pid, signal.SIGKILL)
        output, _ = command.communicate()
        output += f"\nstopped after {state['seconds']} seconds\n".encode()
        code = TOO_SLOW
    running.unlink()
    return code, output.decode("utf-8", "replace")


def main() -> int:
    state = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
    arguments, log = sys.argv[2:], Path(state["log"])
    # `cargo +nightly test`: the first word is no command.
    command = next((word for word in arguments if word[:1] not in ("-", "+")), "")
    is_feedback = command in FEEDBACK[state["language"]]
    if is_feedback and used(log) >= state["budget"]:
        print(f"No command is left: all {state['budget']} are used.", file=sys.stderr)
        return NOTHING_LEFT
    number = next_number(log)
    if is_feedback:
        apply_events(state)
    files = code_of(Path(state["project"]), state["endings"])
    started = time.monotonic()
    code, output = call(state, arguments, log / f"{number:03}.pid")
    if command == "patch" and "--preview" in arguments:
        # The moment that matters for `liyana patch`: after the plan and before the change.
        apply_events(state)
    entry = {
        "command": command,
        "feedback": is_feedback,
        "exit": code,
        "seconds": round(time.monotonic() - started, 2),
        "errors": error_codes(output) if code else [],
        "files": files,
    }
    sys.stdout.write(output)
    write_whole(log / f"{number:03}.json", json.dumps(entry))
    return code


if __name__ == "__main__":
    sys.exit(main())
