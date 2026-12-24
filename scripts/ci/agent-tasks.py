#!/usr/bin/env python3
"""Test with AI agents: can an agent write programs that follow the memory rules,
with the guide for agents and the compiler as its only help?

    agent-tasks.py self-test            test the tasks themselves, without an agent
    agent-tasks.py prepare DIR          make a folder for each task
    agent-tasks.py run DIR --agent CMD  run CMD in each folder, with the text of
                                        the task as its input, then score
    agent-tasks.py score DIR            judge the answers in the folders

`benchmarks/agent-tasks/` has the tasks, and its README says how to run the test.

Every folder has a compiler `./aic` of its own, which keeps a copy of the answer
for each command. So the script knows afterwards how many versions of the answer
did not compile, and with which errors.
"""

from __future__ import annotations

import argparse
import contextlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from collections import defaultdict
from dataclasses import dataclass, field
from pathlib import Path

import example_programs as examples

TASKS = examples.ROOT / "benchmarks/agent-tasks"
GUIDE = examples.ROOT / "docs/agent-recipes/memory-ownership.md"

# The check replaces everything from this line on.
END_OF_ANSWER = "// ---- The end of your code. The check puts other code below this line. ----"

PROGRAM_SECONDS = 20
AGENT_SECONDS = 900

SECTION = re.compile(r"^## (.+)$", re.MULTILINE)
BLOCK = re.compile(r"^```(\w+)([^\n]*)\n(.*?)^```$", re.MULTILINE | re.DOTALL)
ERROR_CODE = re.compile(r"error\[(E\d{4})\]")
IMPORT = re.compile(r"^import [\w.]+;$", re.MULTILINE)

PROMPT = """\
You write a small program in AICore, a language that you do not know yet.

- `guide.md` explains its memory rules. Read it first.
- `./aic` is the compiler: `./aic check task.aic` looks for errors, and
  `./aic run task.aic` runs the program. `./aic explain E1277` explains an error,
  and `./aic context --for function map.insert` shows a function of the library.
- Change only `task.aic`. Use no other files and no other help.
- Keep the line "{end}" and the
  names and types that are there. A check puts other code below this line and
  calls your functions, so `main` only shows one example.
- You are done when the program compiles and does what the task says.

# {title}

{text}
"""

# The compiler in the folder of a task.
WRAPPER = '''\
#!{python}
import json, os, pathlib, signal, subprocess, sys

log = pathlib.Path({log!r})
number = len(list(log.glob("*.json"))) + 1
while True:
    try:
        entry = open(log / f"{{number:03}}.json", "x")
        break
    except FileExistsError:
        number += 1
answer = pathlib.Path(__file__).with_name("task.aic")
text = answer.read_text(errors="replace") if answer.is_file() else ""
environment = dict(os.environ, **{environment!r})
command = subprocess.Popen([{aic!r}, *sys.argv[1:]], env=environment, start_new_session=True)
running = log / f"{{number:03}}.pid"
running.write_text(str(command.pid))
try:
    code = command.wait(timeout={seconds})
except subprocess.TimeoutExpired:
    os.killpg(command.pid, signal.SIGKILL)
    print("aic: stopped after {seconds} seconds", file=sys.stderr)
    code = 124
running.unlink()
json.dump({{"arguments": sys.argv[1:], "exit": code, "answer": text}}, entry)
entry.close()
sys.exit(code)
'''


@dataclass
class Task:
    """One file of `benchmarks/agent-tasks/`."""

    name: str
    title: str
    text: str  # for the agent
    example: str  # what the program prints with the `main` of the start file
    start: str
    main: str  # the end of the start file
    check: str
    output: str  # what the program prints with the check
    keep: str  # what must still be in the answer
    answer: str
    mistakes: list[tuple[str, str]]  # what the check says, and the wrong answer


@dataclass
class Result:
    task: str
    problem: str | None  # None: the answer is right
    corrected: list[list[str]] = field(default_factory=list)  # the errors of each version
    commands: int = 0


def read_task(path: Path) -> Task:
    title, rest = path.read_text(encoding="utf-8").removeprefix("# ").split("\n", 1)
    _, *parts = SECTION.split(rest)
    sections = dict(zip(parts[::2], parts[1::2]))

    def block(section: str) -> str:
        blocks = BLOCK.findall(sections.get(section, ""))
        return blocks[0][2] if blocks else ""

    start = block("Start")
    own, end, main = start.partition(END_OF_ANSWER)
    if not end:
        raise SystemExit(f"{path.name}: the start file has no line for the end of the answer")
    return Task(
        name=path.stem,
        title=title,
        text=sections["Task"].strip(),
        example=block("Task"),
        start=start,
        main=main,
        check=block("Check"),
        output=block("Output"),
        keep=block("Keep").strip(),
        answer=block("Answer") or own,
        mistakes=[
            (info.strip(), text) for _, info, text in BLOCK.findall(sections.get("Mistake", ""))
        ],
    )


def read_tasks() -> list[Task]:
    return [read_task(path) for path in sorted(TASKS.glob("*.md")) if path.name != "README.md"]


def tasks_in(folder: Path) -> list[Task]:
    """The tasks that `prepare` put into this folder."""
    return [task for task in read_tasks() if (folder / "tasks" / task.name).is_dir()]


def with_check(answer: str, check: str) -> str:
    """The answer with `check` in place of the end of the file."""
    imports = [line for line in IMPORT.findall(check) if line not in answer]
    return "\n".join([*imports, answer.rstrip(), "", IMPORT.sub("", check).strip(), ""])


def error_codes(output: bytes) -> list[str]:
    codes = ERROR_CODE.findall(output.decode("utf-8", "replace"))
    return sorted(set(codes)) or ["no code"]


def compile_errors(
    aic: str, text: str, program: Path, env: dict[str, str] | None = None
) -> list[str]:
    """Builds a program. The codes of its errors, and nothing when it compiles."""
    source = program.with_suffix(".aic")
    source.write_text(text, encoding="utf-8")
    arguments = ("build", str(source), "-o", str(program))
    try:
        built = examples.run_aic(aic, *arguments, scratch=program.parent, env=env)
    except subprocess.TimeoutExpired:
        return [f"no result in {examples.TIMEOUT_SECONDS} seconds"]
    return error_codes(built.stdout + built.stderr) if built.returncode else []


def run_problem(aic: str, text: str, expected: str, scratch: Path) -> str | None:
    """Why a program is wrong: it does not compile, does not end, prints something
    else, or leaves something open."""
    program, leaks = scratch / "checked", {"AIC_CHECK_LEAKS": "1"}
    if codes := compile_errors(aic, text, program, leaks):
        return f"does not compile: {', '.join(codes)}"
    try:
        ran = examples.run_aic(str(program), scratch=scratch, timeout=PROGRAM_SECONDS, env=leaks)
    except subprocess.TimeoutExpired:
        return f"does not end: stopped after {PROGRAM_SECONDS} seconds"
    printed = ran.stdout.decode("utf-8", "replace")
    if printed != expected:
        return f"wrong output: {printed!r}"
    if ran.returncode != 0:
        last = ran.stderr.decode("utf-8", "replace").strip().splitlines()[-1:]
        return f"exit code {ran.returncode}: {''.join(last)}"
    return None


def answer_problem(aic: str, task: Task, text: str, scratch: Path) -> str | None:
    own, end, _ = text.partition(END_OF_ANSWER)
    if not end:
        return "the line for the end of the answer is gone"
    if task.keep not in own:
        return f"changed what must stay: {task.keep!r}"
    return run_problem(aic, with_check(own, task.check), task.output, scratch)


def self_test_task(aic: str, task: Task) -> list[str]:
    """The answer is right, the start file is not, and each mistake is found."""
    problems = []
    with tempfile.TemporaryDirectory(prefix="aic-agent-task.") as name:
        scratch = Path(name)
        whole = task.answer + END_OF_ANSWER + task.main
        if problem := answer_problem(aic, task, whole, scratch):
            problems.append(f"{task.name}: the answer is wrong: {problem}")
        if problem := run_problem(aic, whole, task.example, scratch):
            problems.append(f"{task.name}: the example in the text is wrong: {problem}")
        if answer_problem(aic, task, task.start, scratch) is None:
            problems.append(f"{task.name}: the start file passes the check already")
        if not task.mistakes:
            problems.append(f"{task.name}: has no mistake")
        for expected, text in task.mistakes:
            problem = answer_problem(aic, task, text + END_OF_ANSWER + task.main, scratch)
            if problem is None or not expected or expected not in problem:
                problems.append(f"{task.name}: the mistake should give {expected!r}: {problem}")
    return problems


def self_test(options: argparse.Namespace) -> int:
    aic, started, tasks = examples.compiler(options), time.monotonic(), read_tasks()
    problems = [
        problem
        for found in examples.map_parallel(lambda t: self_test_task(aic, t), tasks, options.jobs)
        for problem in found
    ]
    print(f"agent-tasks: {len(tasks)} tasks in {time.monotonic() - started:.0f} s")
    for problem in problems:
        print(f"agent-tasks: FAILED {problem}", file=sys.stderr)
    return 1 if problems else 0


def prepare(options: argparse.Namespace) -> int:
    folder, chosen = options.folder.resolve(), read_tasks()
    if options.task:
        chosen = [task for task in chosen if task.name in options.task]
    if unknown := set(options.task or ()) - {task.name for task in chosen}:
        raise SystemExit(f"agent-tasks: no task {', '.join(sorted(unknown))}")
    if folder.is_relative_to(examples.ROOT):
        raise SystemExit("agent-tasks: use a folder outside of the repository, without other help")
    if folder.exists() and any(folder.iterdir()):
        raise SystemExit(f"agent-tasks: {folder} is not empty")
    tools = folder / "compiler"
    (tools / "runtime").mkdir(parents=True)
    aic = shutil.copy2(examples.compiler(options), tools / "aic")
    shutil.copytree(examples.ROOT / "std", tools / "std")
    clang = shutil.copy2(examples.ROOT / "scripts/ci/clang-with-cached-runtime.sh", tools)
    environment = {
        "AIC_STD_ROOT": str(tools / "std"),
        "AIC_CLANG": str(clang),
        "AIC_REAL_CLANG": os.environ.get("AIC_CLANG") or "clang",
        "AIC_RUNTIME_CACHE": str(tools / "runtime"),
        "TMPDIR": tempfile.gettempdir(),
    }
    for task in chosen:
        work, log = folder / "tasks" / task.name, folder / "log" / task.name
        work.mkdir(parents=True)
        log.mkdir(parents=True)
        prompt = PROMPT.format(end=END_OF_ANSWER, title=task.title, text=task.text)
        (work / "TASK.md").write_text(prompt, encoding="utf-8")
        (work / "task.aic").write_text(task.start, encoding="utf-8")
        shutil.copy2(GUIDE, work / "guide.md")
        wrapper = work / "aic"
        wrapper.write_text(
            WRAPPER.format(
                python=sys.executable,
                log=str(log),
                environment=environment,
                aic=str(aic),
                seconds=examples.TIMEOUT_SECONDS,
            ),
            encoding="utf-8",
        )
        wrapper.chmod(0o755)
    print(f"agent-tasks: the tasks are in {folder / 'tasks'}")
    return 0


def stop_commands(log: Path) -> None:
    """Stops what `./aic` still runs. It is not in the process group of the agent."""
    for path in log.glob("*.pid"):
        with contextlib.suppress(FileNotFoundError, ValueError):
            examples.stop_group(int(path.read_text()))


def run(options: argparse.Namespace) -> int:
    prepare(options)
    for task in tasks_in(options.folder.resolve()):
        work = options.folder.resolve() / "tasks" / task.name
        started = time.monotonic()
        transcript = work.parent / f"{task.name}.txt"
        with (work / "TASK.md").open() as prompt, transcript.open("w") as out:
            agent = subprocess.Popen(
                options.agent,
                shell=True,
                cwd=work,
                stdin=prompt,
                stdout=out,
                stderr=subprocess.STDOUT,
                start_new_session=True,
            )
            try:
                end = f"exit code {agent.wait(timeout=options.agent_seconds)}"
            except subprocess.TimeoutExpired:
                end = "stopped"
            finally:
                examples.stop_group(agent.pid)
                agent.wait()
                stop_commands(options.folder.resolve() / "log" / task.name)
        print(f"  {task.name}: {end} after {time.monotonic() - started:.0f} s", flush=True)
    return score(options)


def score_task(aic: str, folder: Path, task: Task) -> Result:
    commands = [
        json.loads(path.read_text(encoding="utf-8"))
        for path in sorted((folder / "log" / task.name).glob("*.json"))
        if path.stat().st_size > 0
    ]
    path = folder / "tasks" / task.name / "task.aic"
    answer = path.read_text(encoding="utf-8", errors="replace") if path.is_file() else ""
    with tempfile.TemporaryDirectory(prefix="aic-agent-task.") as name:
        scratch = Path(name)
        result = Result(task.name, answer_problem(aic, task, answer, scratch))
        result.commands = len(commands)
        # Several commands for one version of the answer count once. The errors
        # of the start file are not the agent's.
        for text in dict.fromkeys(command["answer"] for command in commands):
            if text != task.start and (codes := compile_errors(aic, text, scratch / "version")):
                result.corrected.append(codes)
    return result


def score(options: argparse.Namespace) -> int:
    folder = options.folder.resolve()
    aic = str(folder / "compiler/aic")
    os.environ["AIC_STD_ROOT"] = str(folder / "compiler/std")
    tasks = tasks_in(folder)
    results = list(
        examples.map_parallel(lambda t: score_task(aic, folder, t), tasks, options.jobs)
    )
    tasks_with: dict[str, set[str]] = defaultdict(set)
    for result in results:
        errors = " / ".join(" ".join(codes) for codes in result.corrected)
        status = "right" if result.problem is None else "WRONG"
        print(f"  {status} {result.task:18} {len(result.corrected)} times errors  {errors}")
        if result.problem:
            print(f"        {result.problem}")
        for codes in result.corrected:
            for code in codes:
                tasks_with[code].add(result.task)
    right = sum(result.problem is None for result in results)
    first_try = sum(result.problem is None and not result.corrected for result in results)
    times = sum(len(result.corrected) for result in results)
    print(f"agent-tasks: {right} of {len(results)} right, {first_try} of them without an error")
    print(f"agent-tasks: {times} versions did not compile")
    for code, names in sorted(tasks_with.items(), key=lambda item: (-len(item[1]), item[0])):
        if len(names) > 1:
            print(f"agent-tasks: {code} in {len(names)} tasks: {', '.join(sorted(names))}")
    judged = [
        {
            "task": result.task,
            "right": result.problem is None,
            "problem": result.problem,
            "versions_with_errors": result.corrected,
            "commands": result.commands,
        }
        for result in results
    ]
    report = {"agent": getattr(options, "agent", None), "tasks": judged}
    (folder / "results.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    commands = parser.add_subparsers(required=True)
    for function in (self_test, prepare, run, score):
        command = commands.add_parser(function.__name__.replace("_", "-"))
        command.set_defaults(function=function)
        examples.add_common_options(command)
        if function is not self_test:
            command.add_argument("folder", type=Path)
        if function in (prepare, run):
            command.add_argument("--task", action="append", help="only this task; more than once")
        if function is run:
            command.add_argument("--agent", required=True, help="a shell command")
            command.add_argument("--agent-seconds", type=int, default=AGENT_SECONDS)
    options = parser.parse_args()
    return options.function(options)


if __name__ == "__main__":
    sys.exit(main())
