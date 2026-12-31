#!/usr/bin/env python3
"""Tests of `agent-tasks.py` with agents that are small scripts. No test needs a model
or a network. `--aic` uses a compiler instead of building one."""

from __future__ import annotations

import argparse
import dataclasses
import importlib.util
import json
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest
from fractions import Fraction
from pathlib import Path
from typing import Any
from unittest import mock

import agent_task_record as record
import example_programs as examples

SCRIPT = Path(__file__).with_name("agent-tasks.py")

spec = importlib.util.spec_from_file_location("agent_tasks", SCRIPT)
harness = importlib.util.module_from_spec(spec)
sys.modules["agent_tasks"] = harness
spec.loader.exec_module(harness)

TASKS = {task.name: task for task in harness.read_tasks()}

# Does for each task what the test wrote down for it.
AGENT = """\
import json, os, pathlib, subprocess, sys, time

name = pathlib.Path.cwd().name
for action, value in json.loads(pathlib.Path(sys.argv[1]).read_text())[name]:
    if action == "write":
        pathlib.Path("task.liy").write_text(value)
    elif action == "remove":
        pathlib.Path("task.liy").unlink()
    elif action == "check":
        subprocess.run(["./liyana", "check", "task.liy"], stdout=subprocess.DEVNULL)
    elif action == "usage":
        pathlib.Path(os.environ["LIYANA_TRIAL_USAGE"]).write_text(value)
    elif action == "sleep":
        time.sleep(value)
    elif action == "exit":
        sys.exit(value)
"""

SECRET = "not-a-real-key-5e1f"

aic = ""


def right(name: str) -> str:
    return harness.right_answer(TASKS[name])


class Harness(unittest.TestCase):
    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory(prefix="liyana-agent-tasks-test.")
        self.addCleanup(scratch.cleanup)
        self.scratch = Path(scratch.name).resolve()
        self.folder = self.scratch / "run"

    def call(self, command: str, *arguments: str, code: int = 0) -> str:
        """Runs the script, and returns what it printed."""
        result = subprocess.run(
            [sys.executable, str(SCRIPT), command, str(self.folder), *arguments],
            capture_output=True,
            text=True,
        )
        printed = result.stdout + result.stderr
        self.assertEqual(result.returncode, code, printed)
        return printed

    def prepare(self, *names: str) -> None:
        self.call("prepare", "--aic", aic, *(f"--task={name}" for name in names))

    def run_agent(self, actions: dict[str, list[tuple[str, Any]]], *more: str, code: int) -> str:
        script, plan = self.scratch / "agent.py", self.scratch / "plan.json"
        script.write_text(AGENT)
        plan.write_text(json.dumps(actions))
        command = f"API_KEY={SECRET} {shlex.join([sys.executable, str(script), str(plan)])}"
        names = [f"--task={name}" for name in actions]
        return self.call("run", "--aic", aic, "--agent", command, *names, *more, code=code)

    def results(self) -> dict[str, Any]:
        return json.loads((self.folder / "results.json").read_text())

    def trial(self, name: str) -> dict[str, Any]:
        return next(trial for trial in self.results()["trials"] if trial["task"] == name)

    def answer(self, name: str, text: str) -> None:
        (self.folder / "tasks" / name / "task.liy").write_text(text)

    def log(self, name: str) -> Path:
        return self.folder / "log" / name

    def test_a_wrong_answer_fails_only_with_a_minimum(self) -> None:
        printed = self.run_agent({"branch-move": []}, "--min-correct=100%", code=1)
        self.assertIn("0 of 1 right", printed)
        results = self.results()
        self.assertEqual(results["verdict"], "not-reached")
        self.assertEqual(results["minimum"], {"correct": "100%", "first_pass": None})
        self.assertEqual(results["score"]["wrong"], 1)
        trial = self.trial("branch-move")
        self.assertEqual((trial["outcome"], trial["answer"]), ("wrong", "unchanged"))
        self.assertEqual(trial["compiler_calls"], 0)
        # Without a minimum it is only a report.
        self.assertIn("0 of 1 right", self.call("score"))
        self.assertEqual(self.results()["verdict"], "report-only")
        self.call("score", "--min-correct=0%")
        self.assertEqual(self.results()["verdict"], "reached")

    def test_run_and_score_agree(self) -> None:
        first, second = right("branch-move"), right("store-map")
        broken = second + "\nfn broken() -> Int { missing_name }\n"
        usage = json.dumps({"tool_calls": 0, "input_tokens": 1200})
        actions = {
            "branch-move": [("write", first), ("check", None), ("usage", usage)],
            # The start file and the same text twice do not count.
            "store-map": [
                ("check", None),
                ("write", broken),
                ("check", None),
                ("check", None),
                ("write", second),
                ("check", None),
            ],
        }
        both = ("--min-correct=100%", "--min-first-pass=50%")
        known = ("--runner=fake", "--model=vendor/model-1", "--model-setting=effort=high")
        self.run_agent(actions, *both, *known, code=0)
        after_run = self.results()
        self.assertEqual(after_run["verdict"], "reached")
        self.assertEqual(after_run["score"]["right_percent"], 100.0)
        self.assertEqual(after_run["score"]["first_pass"], 1)
        self.assertTrue(self.trial("branch-move")["first_pass"])
        trial = self.trial("store-map")
        self.assertEqual(trial["compiler_calls"], 4)
        self.assertEqual(len(trial["versions_with_errors"]), 1)
        self.call("score", *both)
        self.assertEqual(self.results(), after_run)
        self.call("score", "--min-correct=100%", "--min-first-pass=50.01%", code=1)

        # What is not known is not 0.
        agent = self.trial("branch-move")["agent"]
        self.assertEqual((agent["tool_calls"], agent["input_tokens"]), (0, 1200))
        self.assertEqual(agent["output_tokens"], "unknown")
        self.assertEqual((agent["end"], agent["exit_code"]), ("finished", 0))
        self.assertEqual(self.trial("store-map")["agent"]["tool_calls"], "unknown")
        of_run = after_run["run"]
        self.assertEqual(
            of_run["agent"],
            {"runner": "fake", "model": "vendor/model-1", "settings": {"effort": "high"}},
        )
        self.assertEqual(of_run["compiler"]["revision"], "unknown")
        self.assertRegex(of_run["compiler"]["sha256"], "^[0-9a-f]{64}$")
        self.assertEqual(set(of_run["tasks"]["files"]), set(actions))

        # Nothing about this computer, and not the command of the agent.
        for name in ("run.json", "results.json"):
            text = (self.folder / name).read_text()
            for private in (SECRET, "API_KEY", str(self.scratch), str(Path.home()), "agent.py"):
                self.assertNotIn(private, text)

    def test_an_agent_that_does_not_end(self) -> None:
        actions = {
            "branch-move": [("write", right("branch-move")), ("sleep", 600)],
            "store-map": [("sleep", 600)],
        }
        self.run_agent(actions, "--agent-seconds=3", "--min-correct=50%", code=0)
        for name, outcome in (("branch-move", "right"), ("store-map", "wrong")):
            trial = self.trial(name)
            self.assertEqual(trial["outcome"], outcome)
            self.assertEqual(trial["agent"]["end"], "stopped")
            self.assertEqual(trial["agent"]["exit_code"], "unknown")
        self.call("score", "--min-correct=50.01%", code=1)

    def test_an_agent_that_cannot_work_is_no_wrong_answer(self) -> None:
        self.run_agent({"branch-move": [("exit", 7)]}, code=3)
        trial = self.trial("branch-move")
        self.assertEqual((trial["outcome"], trial["reason"]), ("broken-harness", "agent-failed"))
        self.assertEqual(self.results()["verdict"], "broken")
        # An agent that worked and then failed has an answer.
        self.answer("branch-move", right("branch-move"))
        self.call("score", "--min-correct=100%")

    def test_submissions_that_are_not_complete(self) -> None:
        self.prepare("branch-move", "store-map", "pass-file", "no-share")
        self.answer("branch-move", " \n")
        (self.folder / "tasks/store-map/task.liy").unlink()
        shutil.rmtree(self.folder / "tasks/pass-file")
        self.answer("no-share", right("no-share"))
        (self.log("no-share") / "001.json").touch()  # a command that was stopped
        self.call("score", "--min-correct=25%")
        self.assertEqual(self.results()["score"]["tasks"], 4)
        for name, answer in (
            ("branch-move", "empty"),
            ("store-map", "missing"),
            ("pass-file", "missing"),
        ):
            trial = self.trial(name)
            self.assertEqual((trial["outcome"], trial["reason"]), ("wrong", "no-answer"))
            self.assertEqual(trial["answer"], answer)
        trial = self.trial("no-share")
        self.assertEqual(trial["interrupted_compiler_calls"], 1)
        self.assertEqual(trial["agent"]["end"], "unknown")
        self.call("score", "--min-correct=25.01%", code=1)

    def test_broken_logs(self) -> None:
        self.prepare("branch-move")
        self.answer("branch-move", right("branch-move"))
        entry = self.log("branch-move") / "001.json"
        for text in ('{"answer": "fn', "[]", '{"arguments": []}', '{"answer": 5}'):
            entry.write_text(text)
            self.call("score", "--min-correct=0%", code=3)
            trial = self.trial("branch-move")
            self.assertEqual((trial["outcome"], trial["reason"]), ("broken-harness", "broken-log"))
            self.assertEqual(self.results()["score"]["right"], 0)
        shutil.rmtree(entry.parent)
        self.call("score", code=3)

    def test_numbers_of_the_runner_that_cannot_be_used(self) -> None:
        self.prepare("branch-move")
        self.answer("branch-move", right("branch-move"))
        usage = self.folder / "usage/branch-move.json"
        usage.parent.mkdir()
        for text in ('{"tool_calls": -1}', '{"tool_calls": true}', f'{{"{SECRET}": 1}}', "{"):
            usage.write_text(text)
            self.assertIn("branch-move.json", self.call("score"))
            self.assertEqual(self.trial("branch-move")["agent"]["tool_calls"], "unknown")
            self.assertNotIn(SECRET, json.dumps(self.results()))

    def test_the_manifest_says_which_tasks_count(self) -> None:
        self.prepare("branch-move", "store-map")
        self.answer("branch-move", right("branch-move"))
        inside, copy = self.folder / "run.json", self.scratch / "trusted.json"
        shutil.copy2(inside, copy)

        # An agent takes away the task that it did not solve.
        manifest = json.loads(inside.read_text())
        del manifest["tasks"]["files"]["store-map"]
        inside.write_text(json.dumps(manifest))
        shutil.rmtree(self.folder / "tasks/store-map")
        self.call("score", "--min-correct=100%")
        self.call("score", "--min-correct=100%", f"--manifest={copy}", code=1)
        self.assertEqual(self.results()["score"]["tasks"], 2)

        manifest["tasks"]["files"] = {}
        inside.write_text(json.dumps(manifest))
        self.call("score", "--min-correct=0%", code=3)
        self.assertEqual(self.results()["problem"], "no-tasks")
        self.assertEqual(self.results()["score"]["right_percent"], "unknown")

        # The task in the repository is another one now.
        manifest["tasks"]["files"] = {"branch-move": "0" * 64, "gone": "0" * 64}
        inside.write_text(json.dumps(manifest))
        self.call("score", code=3)
        self.assertEqual(self.results()["score"]["broken_task"], 2)
        self.assertEqual(self.trial("gone")["reason"], "changed-task")

        manifest["agent"]["model"] = str(self.scratch)
        for text in (json.dumps(manifest), "[]", "{"):
            inside.write_text(text)
            self.call("score", code=3)
            self.assertEqual(self.results()["problem"], "broken-manifest")
            self.assertNotIn(str(self.scratch), json.dumps(self.results()))
        inside.unlink()
        self.call("score", code=3)

        with (self.folder / "compiler/std/io.aic").open("a") as file:
            file.write("// changed\n")
        self.call("score", f"--manifest={copy}", code=3)
        self.assertEqual(self.results()["problem"], "changed-compiler")

    def test_command_lines_that_are_refused(self) -> None:
        for value in ("0.95", "95", "101%", "-1%", "95.123%", "%", "nan%"):
            self.call("score", f"--min-correct={value}", code=2)
        self.call("score", code=2)  # no folder
        self.call("prepare", "--aic", aic, "--task=no-such-task", code=2)
        self.assertFalse(self.folder.exists())
        for option in (
            "--model=/Users/somebody/model",
            "--model=somebody@example.org",
            "--runner=agent --key abc",
            "--model-setting=api_key=AbC123",
            "--model-setting=path=/tmp/x",
        ):
            printed = self.call("prepare", option, code=2)
            self.assertNotIn(option.split("=", 1)[1], printed)


class Judge(unittest.TestCase):
    """Whose fault it is that an answer does not pass."""

    def judge(self, task: Any, compiler: str) -> Any:
        result = harness.Result(task.name)
        with tempfile.TemporaryDirectory(prefix="liyana-agent-tasks-test.") as scratch:
            harness.judge_answer(compiler, task, task.start, Path(scratch), result)
        return result

    def test_a_task_with_a_wrong_answer_of_its_own(self) -> None:
        task = dataclasses.replace(TASKS["branch-move"], output="something else\n")
        result = self.judge(task, aic)
        self.assertEqual(result.outcome, "broken-task")
        self.assertEqual(result.problem.reason, "right-answer-fails")

    def test_a_compiler_that_does_not_work(self) -> None:
        with tempfile.TemporaryDirectory(prefix="liyana-agent-tasks-test.") as name:
            compiler = Path(name) / "aic"
            compiler.write_text("#!/bin/sh\nexit 1\n")
            compiler.chmod(0o755)
            result = self.judge(TASKS["branch-move"], str(compiler))
            self.assertEqual(result.outcome, "broken-harness")
            self.assertEqual(result.problem.reason, "compiler-fails")
            for script in ("exit 101", "kill -9 $$"):
                compiler.write_text(f"#!/bin/sh\n{script}\n")
                with self.assertRaises(harness.BrokenCompiler) as raised:
                    self.judge(TASKS["branch-move"], str(compiler))
                self.assertEqual(raised.exception.reason, "compiler-crash")

    def test_a_compiler_without_a_result(self) -> None:
        stopped = subprocess.TimeoutExpired("aic", 60)
        with mock.patch.object(harness.examples, "run_aic", side_effect=stopped):
            with self.assertRaises(harness.BrokenCompiler) as raised:
                self.judge(TASKS["branch-move"], aic)
        self.assertEqual(raised.exception.reason, "compiler-timeout")


class Record(unittest.TestCase):
    def test_a_minimum_is_compared_without_rounding(self) -> None:
        for count, total, minimum, expected in (
            (28, 29, "96.55%", True),
            (28, 29, "96.56%", False),
            (19, 20, "95%", True),
            (18, 20, "95%", False),
            (1999, 2000, "100%", False),
            (0, 1, "0%", True),
            (0, 0, "0%", False),
        ):
            is_reached = record.is_reached(count, total, record.percentage(minimum))
            self.assertEqual(is_reached, expected, (count, total, minimum))
        self.assertEqual(record.percentage("92.5%"), Fraction(185, 2))
        self.assertEqual(record.rounded_down(1999, 2000), 99.9)
        self.assertEqual(record.rounded_down(2, 3), 66.6)

    def test_the_revision_of_files(self) -> None:
        with tempfile.TemporaryDirectory(prefix="liyana-agent-tasks-test.") as name:
            root = Path(name)
            unknown = {"revision": "unknown", "changed": "unknown"}
            self.assertEqual(record.revision(root, "a"), unknown)
            # As in a hook of Git.
            hook = mock.patch.dict(os.environ, {"GIT_DIR": str(examples.ROOT / ".git")})
            hook.start()
            self.addCleanup(hook.stop)
            self.assertEqual(record.revision(root, "a"), unknown)

            def git(*arguments: str) -> None:
                who = ("-c", "user.name=test", "-c", "user.email=test@example.org")
                settings = (*who, "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null")
                self.assertIsNotNone(record.run_git(root, *settings, *arguments))

            git("init", "--quiet")
            for file in ("a", "b"):
                (root / file).write_text("1")
            git("add", ".")
            git("commit", "--quiet", "--message=test")
            self.assertRegex(record.revision(root, "a")["revision"], "^[0-9a-f]{40}$")
            (root / "b").write_text("2")
            self.assertIs(record.revision(root, "a")["changed"], False)
            self.assertIs(record.revision(root, "b")["changed"], True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument("--aic")
    options, rest = parser.parse_known_args()
    aic = examples.compiler(options)
    unittest.main(argv=[sys.argv[0], *rest])
