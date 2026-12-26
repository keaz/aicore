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

`run` and `score` end with 0, with 1 when `--min-correct` or `--min-first-pass` is not
reached, and with 3 when a task or this test itself is broken. `agent_task_record.py`
has the files `run.json` and `results.json`.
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
import traceback
from collections import defaultdict
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, NoReturn

import agent_task_record as record
import example_programs as examples

TASKS = examples.ROOT / "benchmarks/agent-tasks"
GUIDE = examples.ROOT / "docs/agent-recipes/memory-ownership.md"

# The check replaces everything from this line on.
END_OF_ANSWER = "// ---- The end of your code. The check puts other code below this line. ----"

PROGRAM_SECONDS = 20
AGENT_SECONDS = 900

# The variable of an agent with the file for the numbers that only its runner knows.
USAGE_FILE = "AIC_TRIAL_USAGE"

# When this does not run, no answer can be judged.
PROBE = """\
import std.io;
fn main() -> Int effects { io } capabilities { io } {
    println_str("ok");
    0
}
"""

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
        open(log / f"{{number:03}}.json", "x").close()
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
# In one step, because the agent can be stopped at any time.
complete = log / f"{{number:03}}.new"
complete.write_text(json.dumps({{"arguments": sys.argv[1:], "exit": code, "answer": text}}))
complete.replace(log / f"{{number:03}}.json")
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
    sha256: str  # of the file


@dataclass
class Problem:
    """Why an answer is not right."""

    reason: str  # for the record
    text: str  # for a person: it can have parts of what the program printed
    codes: list[str] = field(default_factory=list)


@dataclass
class Result:
    """What came out of one task."""

    task: str
    outcome: str = "right"  # or `wrong`, `broken-task`, `broken-harness`
    problem: Problem | None = None
    answer: str = record.UNKNOWN  # `changed`, `unchanged`, `empty` or `missing`
    corrected: list[list[str]] = field(default_factory=list)  # the errors of each version
    commands: int | str = record.UNKNOWN
    interrupted: int | str = record.UNKNOWN
    agent: dict[str, Any] = field(default_factory=dict)

    def is_first_pass(self) -> bool:
        return self.outcome == "right" and not self.corrected

    def trial(self) -> dict[str, Any]:
        """The entry in `results.json`."""
        return {
            "task": self.task,
            "outcome": self.outcome,
            "reason": self.problem.reason if self.problem else None,
            "errors": self.problem.codes if self.problem else [],
            "first_pass": self.is_first_pass(),
            "answer": self.answer,
            "compiler_calls": self.commands,
            "interrupted_compiler_calls": self.interrupted,
            "versions_with_errors": self.corrected,
            "agent": self.agent,
        }


class BrokenCompiler(Exception):
    """The compiler does not say whether a program is right."""

    def __init__(self, reason: str, text: str) -> None:
        super().__init__(text)
        self.reason = reason


def refuse(message: str) -> NoReturn:
    """Ends like `argparse` for a command line that cannot work."""
    print(f"agent-tasks: {message}", file=sys.stderr)
    raise SystemExit(2)


def read_task(path: Path) -> Task:
    data = path.read_bytes()
    title, rest = data.decode("utf-8").removeprefix("# ").split("\n", 1)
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
        sha256=record.hash_of(data),
    )


def read_tasks() -> list[Task]:
    return [read_task(path) for path in sorted(TASKS.glob("*.md")) if path.name != "README.md"]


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
    """Builds a program. The codes of its errors, and nothing when it compiles. Raises
    `BrokenCompiler` when the compiler does not end by itself."""
    source = program.with_suffix(".aic")
    source.write_text(text, encoding="utf-8")
    arguments = ("build", str(source), "-o", str(program))
    try:
        built = examples.run_aic(aic, *arguments, scratch=program.parent, env=env)
    except subprocess.TimeoutExpired:
        seconds = examples.TIMEOUT_SECONDS
        text = f"the compiler has no result after {seconds} seconds"
        raise BrokenCompiler("compiler-timeout", text) from None
    # A signal, or a panic of a Rust program.
    if built.returncode < 0 or built.returncode == 101:
        text = f"the compiler crashed with the exit code {built.returncode}"
        raise BrokenCompiler("compiler-crash", text)
    return error_codes(built.stdout + built.stderr) if built.returncode else []


def run_problem(aic: str, text: str, expected: str, scratch: Path) -> Problem | None:
    """Why a program is wrong: it does not compile, does not end, prints something
    else, or leaves something open."""
    program, leaks = scratch / "checked", {"AIC_CHECK_LEAKS": "1"}
    if codes := compile_errors(aic, text, program, leaks):
        return Problem("does-not-compile", f"does not compile: {', '.join(codes)}", codes)
    try:
        ran = examples.run_aic(str(program), scratch=scratch, timeout=PROGRAM_SECONDS, env=leaks)
    except subprocess.TimeoutExpired:
        return Problem("does-not-end", f"does not end: stopped after {PROGRAM_SECONDS} seconds")
    printed = ran.stdout.decode("utf-8", "replace")
    if printed != expected:
        return Problem("wrong-output", f"wrong output: {printed!r}")
    if ran.returncode != 0:
        last = ran.stderr.decode("utf-8", "replace").strip().splitlines()[-1:]
        return Problem("wrong-exit", f"exit code {ran.returncode}: {''.join(last)}")
    return None


def answer_problem(aic: str, task: Task, text: str, scratch: Path) -> Problem | None:
    own, end, _ = text.partition(END_OF_ANSWER)
    if not end:
        return Problem("no-end-line", "the line for the end of the answer is gone")
    if task.keep not in own:
        return Problem("changed-start", f"changed what must stay: {task.keep!r}")
    return run_problem(aic, with_check(own, task.check), task.output, scratch)


def right_answer(task: Task) -> str:
    return task.answer + END_OF_ANSWER + task.main


def self_test_task(aic: str, task: Task) -> list[str]:
    """The answer is right, the start file is not, and each mistake is found."""
    problems = []
    with tempfile.TemporaryDirectory(prefix="aic-agent-task.") as name:
        scratch = Path(name)
        whole = right_answer(task)
        if problem := answer_problem(aic, task, whole, scratch):
            problems.append(f"{task.name}: the answer is wrong: {problem.text}")
        if problem := run_problem(aic, whole, task.example, scratch):
            problems.append(f"{task.name}: the example in the text is wrong: {problem.text}")
        if answer_problem(aic, task, task.start, scratch) is None:
            problems.append(f"{task.name}: the start file passes the check already")
        if not task.mistakes:
            problems.append(f"{task.name}: has no mistake")
        for expected, text in task.mistakes:
            problem = answer_problem(aic, task, text + END_OF_ANSWER + task.main, scratch)
            found = problem.text if problem else ""
            if not expected or expected not in found:
                problems.append(f"{task.name}: the mistake should give {expected!r}: {found}")
    return problems


def self_test_result(aic: str, task: Task) -> list[str]:
    try:
        return self_test_task(aic, task)
    except BrokenCompiler as error:
        return [f"{task.name}: {error}"]


def self_test(options: argparse.Namespace) -> int:
    aic, started, tasks = examples.compiler(options), time.monotonic(), read_tasks()
    problems = [
        problem
        for found in examples.map_parallel(lambda t: self_test_result(aic, t), tasks, options.jobs)
        for problem in found
    ]
    print(f"agent-tasks: {len(tasks)} tasks in {time.monotonic() - started:.0f} s")
    for problem in problems:
        print(f"agent-tasks: FAILED {problem}", file=sys.stderr)
    return 1 if problems else 0


def version_of(aic: str) -> str:
    with tempfile.TemporaryDirectory(prefix="aic-agent-task.") as scratch:
        printed = examples.run_aic(aic, "--version", scratch=Path(scratch)).stdout
    version = printed.decode("utf-8", "replace").strip()
    return version if record.VERSION.fullmatch(version) else record.UNKNOWN


def hash_of_std(folder: Path) -> str:
    return record.hash_of_files(folder, folder.rglob("*"))


def manifest_of(options: argparse.Namespace, tools: Path, chosen: list[Task]) -> dict[str, Any]:
    """Where the run comes from, for `run.json`."""
    aic, root = tools / "aic", examples.ROOT
    unknown = {"revision": record.UNKNOWN, "changed": record.UNKNOWN}
    # Nobody knows what a compiler from somewhere else was built from.
    sources = ("src", "Cargo.toml", "Cargo.lock")
    built_from = unknown if options.aic else record.revision(root, *sources)
    files = {task.name: task.sha256 for task in chosen}
    return {
        "schema_version": record.SCHEMA_VERSION,
        "id": record.new_run_id(),
        "prepared": record.now(),
        "compiler": {
            "version": version_of(str(aic)),
            **built_from,
            "sha256": record.hash_of(aic.read_bytes()),
        },
        "std": {**record.revision(root, "std"), "sha256": hash_of_std(tools / "std")},
        "guide": {
            **record.revision(root, str(GUIDE.relative_to(root))),
            "sha256": record.hash_of(GUIDE.read_bytes()),
        },
        "tasks": {
            **record.revision(root, str(TASKS.relative_to(root))),
            "sha256": record.hash_of(json.dumps(files, sort_keys=True).encode()),
            "files": files,
        },
        "agent": {
            "runner": options.runner or record.UNKNOWN,
            "model": options.model or record.UNKNOWN,
            "settings": dict(options.model_setting) or record.UNKNOWN,
        },
        "agent_seconds": getattr(options, "agent_seconds", record.UNKNOWN),
    }


def prepare_run(options: argparse.Namespace) -> dict[str, Any]:
    """Makes the folders of the tasks, and returns the content of `run.json`."""
    folder, chosen = options.folder.resolve(), read_tasks()
    if options.task:
        chosen = [task for task in chosen if task.name in options.task]
    if unknown := set(options.task or ()) - {task.name for task in chosen}:
        refuse(f"no task {', '.join(sorted(unknown))}")
    if folder.is_relative_to(examples.ROOT):
        refuse("use a folder outside of the repository, without other help")
    if folder.exists() and any(folder.iterdir()):
        refuse(f"{folder} is not empty")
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
    manifest = manifest_of(options, tools, chosen)
    record.write(folder / "run.json", manifest)
    print(f"agent-tasks: the tasks are in {folder / 'tasks'}")
    return manifest


def prepare(options: argparse.Namespace) -> int:
    prepare_run(options)
    return 0


def stop_commands(log: Path) -> None:
    """Stops what `./aic` still runs. It is not in the process group of the agent."""
    for path in log.glob("*.pid"):
        with contextlib.suppress(FileNotFoundError, ValueError):
            examples.stop_group(int(path.read_text()))


def run(options: argparse.Namespace) -> int:
    manifest, folder = prepare_run(options), options.folder.resolve()
    for name in manifest["tasks"]["files"]:
        work, usage = folder / "tasks" / name, folder / "usage" / f"{name}.json"
        usage.parent.mkdir(exist_ok=True)
        date, started = record.now(), time.monotonic()
        code: int | str = record.UNKNOWN
        with (work / "TASK.md").open() as prompt, (work.parent / f"{name}.txt").open("w") as out:
            agent = subprocess.Popen(
                options.agent,
                shell=True,
                cwd=work,
                env=dict(os.environ, **{USAGE_FILE: str(usage)}),
                stdin=prompt,
                stdout=out,
                stderr=subprocess.STDOUT,
                start_new_session=True,
            )
            try:
                code = agent.wait(timeout=options.agent_seconds)
            except subprocess.TimeoutExpired:
                pass
            finally:
                examples.stop_group(agent.pid)
                agent.wait()
                stop_commands(folder / "log" / name)
        seconds = time.monotonic() - started
        end = "stopped" if code == record.UNKNOWN else "finished"
        trial = {"started": date, "seconds": round(seconds, 1), "end": end, "exit_code": code}
        record.write(folder / "trials" / f"{name}.json", trial)
        shown = "stopped" if end == "stopped" else f"exit code {code}"
        print(f"  {name}: {shown} after {seconds:.0f} s", flush=True)
    # The agents could change the file, but not what this process knows.
    return score_run(options, manifest)


def read_log(log: Path) -> tuple[list[str], int]:
    """The answer at each command of `./aic`, and how many commands did not end."""
    answers, interrupted = [], 0
    if not log.is_dir():
        raise record.BrokenRecord("the folder with the commands is gone")
    for path in sorted(log.glob("*.json")):
        if path.stat().st_size == 0:
            interrupted += 1
            continue
        answer = record.read_object(path).get("answer")
        if not isinstance(answer, str):
            raise record.BrokenRecord(f"{path.name} has no answer")
        answers.append(answer)
    return answers, interrupted


def judge_answer(aic: str, task: Task, text: str | None, scratch: Path, result: Result) -> None:
    """Whether the answer is right. When it is not, the right answer of the task shows
    whose fault that is."""
    if text is None or not text.strip():
        result.outcome, result.answer = "wrong", "missing" if text is None else "empty"
        result.problem = Problem("no-answer", "there is no answer")
        return
    result.answer = "unchanged" if text == task.start else "changed"
    result.problem = answer_problem(aic, task, text, scratch)
    if result.problem is None:
        return
    result.outcome = "wrong"
    if found := answer_problem(aic, task, right_answer(task), scratch):
        works = run_problem(aic, PROBE, "ok\n", scratch) is None
        result.outcome = "broken-task" if works else "broken-harness"
        reason = "right-answer-fails" if works else "compiler-fails"
        result.problem = Problem(reason, f"the right answer fails: {found.text}", found.codes)


def score_task(aic: str, folder: Path, task: Task, result: Result) -> None:
    usage = folder / "usage" / f"{task.name}.json"
    result.agent, warning = record.read_agent(folder / "trials" / f"{task.name}.json", usage)
    if warning:
        print(f"agent-tasks: {task.name}: {warning}", file=sys.stderr)
    path = folder / "tasks" / task.name / "task.aic"
    text = path.read_text(encoding="utf-8", errors="replace") if path.is_file() else None
    with tempfile.TemporaryDirectory(prefix="aic-agent-task.") as name:
        scratch = Path(name)
        judge_answer(aic, task, text, scratch, result)
        answers, result.interrupted = read_log(folder / "log" / task.name)
        result.commands = len(answers) + result.interrupted
        # Several commands for one version of the answer count once. The errors
        # of the start file are not the agent's.
        for version in dict.fromkeys(answers):
            if version != task.start and (
                codes := compile_errors(aic, version, scratch / "version")
            ):
                result.corrected.append(codes)
    # An agent without a connection or a key ends like this. That says nothing about
    # what it can do.
    is_failed = result.agent["exit_code"] not in (0, record.UNKNOWN)
    if is_failed and result.answer == "unchanged" and result.commands == 0:
        result.outcome = "broken-harness"
        code = result.agent["exit_code"]
        result.problem = Problem("agent-failed", f"the agent did nothing: exit code {code}")


def score_name(aic: str, folder: Path, name: str, sha256: str, tasks: dict[str, Task]) -> Result:
    """The result for one task of the run, also when it cannot be judged."""
    agent = dict.fromkeys((*record.TRIAL, *record.USAGE), record.UNKNOWN)
    result = Result(name, agent=agent)
    if name not in tasks or tasks[name].sha256 != sha256:
        result.outcome = "broken-task"
        result.problem = Problem("changed-task", "the task is another one than in `prepare`")
        return result
    try:
        score_task(aic, folder, tasks[name], result)
        return result
    except record.BrokenRecord as error:
        result.problem = Problem("broken-log", str(error))
    except BrokenCompiler as error:
        result.problem = Problem(error.reason, str(error))
    except OSError as error:
        result.problem = Problem("no-access", str(error))
    result.outcome = "broken-harness"
    return result


def score(options: argparse.Namespace) -> int:
    folder = options.folder.resolve()
    if not folder.is_dir():
        refuse(f"{folder} is no folder")
    try:
        manifest = record.read_manifest(options.manifest or folder / "run.json")
    except record.BrokenRecord as error:
        print(f"agent-tasks: {error}", file=sys.stderr)
        return finish(options, None, [], "broken-manifest")
    return score_run(options, manifest)


def score_run(options: argparse.Namespace, manifest: dict[str, Any]) -> int:
    folder = options.folder.resolve()
    aic, std = folder / "compiler/aic", folder / "compiler/std"
    is_same = (
        aic.is_file()
        and record.hash_of(aic.read_bytes()) == manifest["compiler"]["sha256"]
        and hash_of_std(std) == manifest["std"]["sha256"]
    )
    if not is_same:
        print("agent-tasks: the compiler is another one than in `prepare`", file=sys.stderr)
        return finish(options, manifest, [], "changed-compiler")
    os.environ["AIC_STD_ROOT"] = str(std)
    tasks = {task.name: task for task in read_tasks()}
    results = list(
        examples.map_parallel(
            lambda item: score_name(str(aic), folder, *item, tasks),
            manifest["tasks"]["files"].items(),
            options.jobs,
        )
    )
    return finish(options, manifest, results)


def finish(
    options: argparse.Namespace,
    manifest: dict[str, Any] | None,
    results: list[Result],
    problem: str | None = None,
) -> int:
    """Prints the results and writes `results.json`."""
    folder = options.folder.resolve()
    names = {"right": "right", "wrong": "WRONG"}
    tasks_with: dict[str, set[str]] = defaultdict(set)
    problems = folder / "problems"
    shutil.rmtree(problems, ignore_errors=True)
    for result in results:
        errors = " / ".join(" ".join(codes) for codes in result.corrected)
        status = names.get(result.outcome, result.outcome.upper().replace("-", " "))
        print(f"  {status} {result.task:18} {len(result.corrected)} times errors  {errors}")
        if result.problem:
            print(f"        {result.problem.text}")
            problems.mkdir(exist_ok=True)
            text = result.problem.text + "\n"
            (problems / f"{result.task}.txt").write_text(text, encoding="utf-8")
        for codes in result.corrected:
            for code in codes:
                tasks_with[code].add(result.task)
    minimum = record.Minimum(options.min_correct, options.min_first_pass)
    report = record.judge(manifest, [result.trial() for result in results], minimum, problem)
    record.write(folder / "results.json", report)
    counts = report["score"]
    total, right, first_pass = counts["tasks"], counts["right"], counts["first_pass"]
    times = sum(len(result.corrected) for result in results)
    print(f"agent-tasks: {right} of {total} right, {first_pass} of them without an error")
    print(f"agent-tasks: {times} versions did not compile")
    for code, found in sorted(tasks_with.items(), key=lambda item: (-len(item[1]), item[0])):
        if len(found) > 1:
            print(f"agent-tasks: {code} in {len(found)} tasks: {', '.join(sorted(found))}")
    lines = {
        "report-only": "only a report: without a minimum, wrong answers are no failure",
        "reached": "the minimum is reached",
        "not-reached": "the minimum is NOT reached",
        "broken": "BROKEN: this is no score of an agent",
    }
    parts = [
        f"{count} of {total} {what}, {record.rounded_down(count, total)}%, at least {least}"
        for count, what, least in (
            (right, "right", report["minimum"]["correct"]),
            (first_pass, "without an error", report["minimum"]["first_pass"]),
        )
        if least
    ]
    print(f"agent-tasks: {'; '.join([lines[report['verdict']], *parts])}")
    return record.exit_code(report)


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
        if function is run:
            command.add_argument("--agent", required=True, help="a shell command")
            command.add_argument("--agent-seconds", type=int, default=AGENT_SECONDS)
        if function is score:
            command.add_argument(
                "--manifest", type=Path, help="a copy of `run.json` that no agent can change"
            )
        if function in (run, score):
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
    options = parser.parse_args()
    try:
        return options.function(options)
    except SystemExit as end:
        if isinstance(end.code, (int, type(None))):
            raise
        print(f"agent-tasks: {end.code}", file=sys.stderr)
    except Exception:
        traceback.print_exc()
    return record.BROKEN


if __name__ == "__main__":
    sys.exit(main())
