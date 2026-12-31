#!/usr/bin/env python3
"""Tests of `agent-pairs.py` with recorded steps and with agents that are small scripts. No
test needs a model or a network. `--aic` uses a compiler instead of building one."""

from __future__ import annotations

import argparse
import contextlib
import copy
import importlib.util
import io
import json
import shlex
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from typing import Any

import agent_pairs as pairs
import agent_pairs_report as pages
import agent_task_record as record
import agent_trial_tool as trial_tool
import example_programs as examples

SCRIPT = Path(__file__).with_name("agent-pairs.py")
EXAMPLE = examples.ROOT / "benchmarks/agent-tasks/example"

spec = importlib.util.spec_from_file_location("agent_pairs_script", SCRIPT)
harness = importlib.util.module_from_spec(spec)
sys.modules["agent_pairs_script"] = harness
spec.loader.exec_module(harness)

PAIRS = {pair.name: pair for pair in pairs.read_pairs()}

# Does for each trial what the test wrote down for it.
AGENT = """\
import json, os, pathlib, subprocess, sys, time

plan = json.loads(pathlib.Path(sys.argv[1]).read_text())
for action, value in plan.get(pathlib.Path.cwd().name, []):
    if action == "write":
        for path, text in value.items():
            pathlib.Path(path).write_text(text)
    elif action == "call":
        print("exit", subprocess.run(value).returncode, flush=True)
    elif action == "usage":
        pathlib.Path(os.environ["LIYANA_TRIAL_USAGE"]).write_text(value)
    elif action == "sleep":
        time.sleep(value)
    elif action == "exit":
        sys.exit(value)
"""

SECRET = "not-a-real-key-5e1f"

aic = ""


def state(pair: str, language: str, name: str) -> pairs.Files:
    return pairs.state_of(PAIRS[pair].sides[language], name)


class Runs(unittest.TestCase):
    """Runs of the script."""

    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory(prefix="liyana-agent-pairs-test.")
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

    def run_agent(self, pair: str, actions: dict[str, Any], *more: str, code: int = 0) -> str:
        script, plan = self.scratch / "agent.py", self.scratch / "plan.json"
        script.write_text(AGENT)
        plan.write_text(json.dumps(actions))
        command = f"API_KEY={SECRET} {shlex.join([sys.executable, str(script), str(plan)])}"
        options = ("--aic", aic, "--pair", pair, "--repetitions=1", "--agent", command)
        return self.call("run", *options, *more, code=code)

    def results(self) -> dict[str, Any]:
        return json.loads((self.folder / "results.json").read_text())

    def trial(self, name: str) -> dict[str, Any]:
        return next(trial for trial in self.results()["trials"] if trial["trial"] == name)

    def test_a_replay_from_the_start_to_the_report(self) -> None:
        replay = self.scratch / "replay.toml"
        replay.write_text(
            "[trials]\n"
            'cancel-worker-aic-1 = ["unrelated-error", "worker-goes-on", "reference"]\n'
            'cancel-worker-rust-1 = ["unrelated-error", "reference"]\n'
            'edit-by-another-aic-1 = ["old-files-written-back"]\n'
        )
        names = ("--pair=cancel-worker", "--pair=edit-by-another", "--repetitions=1")
        self.call("run", "--aic", aic, *names, "--replay", str(replay), "--min-correct=60%", code=1)
        results = self.results()
        self.assertEqual(results["verdict"], "not-reached")
        # The trial that did not run is in the number of all trials.
        self.assertEqual(results["score"]["tasks"], 4)
        self.assertEqual((results["score"]["right"], results["score"]["not_run"]), (2, 1))
        self.assertEqual(results["languages"]["rust"]["tasks"], 2)

        first = self.trial("cancel-worker-aic-1")
        self.assertEqual((first["outcome"], first["reason"]), ("right", None))
        # The tests of the project do not find the second version. Only the judge would.
        self.assertEqual((first["first_build"], first["repair_attempts"]), ("failed", 1))
        self.assertEqual((first["feedback_commands"], len(first["versions_with_errors"])), (4, 1))
        self.assertFalse(first["first_pass"])
        self.assertIsNone(first["lost_edits"])
        self.assertEqual(first["agent"]["input_tokens"], "unknown")
        self.assertEqual(self.trial("cancel-worker-rust-1")["repair_attempts"], 1)
        lost = self.trial("edit-by-another-aic-1")
        self.assertEqual((lost["outcome"], lost["reason"]), ("wrong", "lost-edit"))
        changes = len(PAIRS["edit-by-another"].sides["aic"].events)
        self.assertEqual((lost["lost_edits"], lost["weakened_checks"]), (changes, 0))
        idle = self.trial("edit-by-another-rust-1")
        self.assertEqual((idle["outcome"], idle["answer"]), ("not-run", "unchanged"))
        # The two languages take turns.
        order = [(trial["pair"], trial["language"]) for trial in results["trials"]]
        self.assertNotEqual(order[0][1], order[2][1])

        # Scoring again gives the same, and nothing in the result names a folder.
        self.call("score")
        self.assertEqual(self.results()["trials"], results["trials"])
        self.assertNotIn(str(self.scratch), (self.folder / "results.json").read_text())
        printed = self.call("report")
        self.assertIn("recorded steps, and not the work of an agent", printed)
        self.assertIn("| **all** | 1 of 2 | 1 of 2 | none | 1 not run |", printed)
        self.assertIn("Not measured", printed)
        self.assertIn("the steps are recorded", self.call("report", "--publish", code=1))

        # Another pair, and another compiler, than in `prepare`.
        manifest = self.folder / "run.json"
        value = json.loads(manifest.read_text())
        changed = copy.deepcopy(value)
        changed["pairs"]["files"]["cancel-worker"] = "0" * 64
        manifest.write_text(json.dumps(changed))
        self.call("score", code=3)
        self.assertEqual(self.trial("cancel-worker-aic-1")["outcome"], "broken-task")
        manifest.write_text(json.dumps({**value, "extra": "a value that nobody checked"}))
        self.call("score", code=3)
        self.assertEqual(self.results()["problem"], "broken-manifest")
        manifest.write_text(json.dumps(value))
        (self.folder / "tools/std/new.aic").write_text("module std.new;\n")
        self.call("score", code=3)
        self.assertEqual(self.results()["problem"], "changed-compiler")

    def test_the_folders_have_no_answers_and_both_languages_get_the_same_text(self) -> None:
        self.call("prepare", "--aic", aic, "--pair=permission-change", "--repetitions=1")
        texts = {}
        for language, tool in (("aic", "./liyana"), ("rust", "./cargo")):
            work = self.folder / "work" / f"permission-change-{language}-1"
            files = {path.name for path in work.rglob("*")}
            self.assertFalse(files & {"answers.toml", "output.txt", "check.txt", "pair.toml"})
            self.assertFalse({name for name in files if name.startswith("check.")})
            prompt = (work / "TASK.md").read_text()
            self.assertIn(tool, prompt)
            self.assertIn("limited to 40 together", prompt)
            self.assertNotIn(str(examples.ROOT), prompt)
            texts[language] = prompt.partition("\n# ")[2].partition("The names and types")[0]
        self.assertEqual(texts["aic"], texts["rust"])
        self.call("prepare", "--aic", aic, code=2)

    def test_commands_are_limited_and_a_slow_agent_is_stopped(self) -> None:
        name = "rename-across-modules"
        right = [
            ("call", ["./liyana", "check", "."]),
            ("call", ["./liyana", "explain", "E1277"]),
            ("write", state(name, "aic", "reference")),
            ("call", ["./liyana", "check", "."]),
            ("call", ["./liyana", "check", "."]),
            ("usage", json.dumps({"input_tokens": 1200, "output_tokens": 30})),
        ]
        slow = [("write", state(name, "rust", "reference")), ("sleep", 60)]
        actions = {f"{name}-aic-1": right, f"{name}-rust-1": slow}
        self.run_agent(name, actions, "--budget=2", "--agent-seconds=3", "--min-correct=100%")
        first, second = self.trial(f"{name}-aic-1"), self.trial(f"{name}-rust-1")
        self.assertEqual((first["feedback_commands"], first["other_commands"]), (2, 1))
        self.assertEqual((first["first_build"], first["first_pass"]), ("passed", True))
        self.assertEqual(first["agent"]["input_tokens"], 1200)
        self.assertEqual(first["agent"]["tool_calls"], "unknown")
        printed = (self.folder / "work" / f"{name}-aic-1.txt").read_text()
        self.assertIn("No command is left: all 2 are used.", printed)
        self.assertIn(f"exit {trial_tool.NOTHING_LEFT}", printed)
        # What a stopped agent leaves is its answer. Without a command nothing is known of the
        # way there.
        self.assertEqual((second["outcome"], second["agent"]["end"]), ("right", "stopped"))
        self.assertEqual((second["first_build"], second["first_pass"]), ("unknown", True))
        self.assertNotIn(SECRET, (self.folder / "results.json").read_text())

    def test_the_other_person_comes_when_an_agent_uses_no_command(self) -> None:
        name = "edit-by-another"
        start = PAIRS[name].sides["aic"].start
        event = PAIRS[name].sides["rust"].events[0]
        # This agent edits, waits, and then writes its old copy of the project.
        old = {path: text + "\n" for path, text in start.items()}
        # This one takes away the place of the change before the other person comes.
        gone = {event.file: "// nothing\n"}
        actions = {
            f"{name}-aic-1": [("write", old), ("sleep", 1), ("write", old)],
            f"{name}-rust-1": [("write", gone), ("sleep", 1)],
        }
        self.run_agent(name, actions, code=3)
        self.assertEqual(self.trial(f"{name}-aic-1")["reason"], "lost-edit")
        missed = self.trial(f"{name}-rust-1")
        self.assertEqual(missed["outcome"], "broken-harness")
        self.assertEqual(missed["reason"], "event-not-applied")

    def test_an_agent_that_cannot_start_is_no_wrong_answer(self) -> None:
        name = "weak-test"
        self.run_agent(name, {f"{name}-aic-1": [("exit", 7)]}, code=3)
        self.assertEqual(self.trial(f"{name}-aic-1")["reason"], "agent-failed")
        idle = self.trial(f"{name}-rust-1")
        self.assertEqual((idle["outcome"], idle["answer"]), ("wrong", "unchanged"))

    def test_only_aicore_programs_have_a_policy(self) -> None:
        """What the README says about the protection of a machine."""
        side = PAIRS["weak-test"].sides["aic"]
        code = """module tariff.main;

import std.io;
import std.net;
import std.proc;

fn main() -> Int effects { env, io, net, proc } capabilities { env, io, net, proc } {
    let listens = net.tcp_listen("127.0.0.1:0").is_ok();
    let starts = proc.run("true").is_ok();
    println_str(f"net {listens}, proc {starts}");
    0
}
"""
        files = {**side.start, "src/main.aic": code}
        language = pairs.languages(aic)["aic"]
        folder = pairs.write_project(self.scratch / "project", files, side.other)
        ran, program = language.build(folder, "main")
        self.assertEqual(ran.code, 0, ran.output)
        free = language.run([str(program)], folder, pairs.PROGRAM_SECONDS)
        self.assertEqual(free.printed, "net true, proc true\n")
        problem = pairs.run_problem(language, folder, program, "net false, proc false\n")
        self.assertIsNone(problem)
        self.assertEqual(pairs.languages(aic)["rust"].policy, {})

    def test_command_lines_that_cannot_work(self) -> None:
        self.call("prepare", "--aic", aic, "--pair=no-such-pair", code=2)
        self.call("run", "--aic", aic, code=2)
        self.call("run", "--aic", aic, "--agent=true", "--replay=file", code=2)
        self.call("score", code=2)
        self.call("report", code=2)
        replay = self.scratch / "replay.toml"
        replay.write_text("[trials]\nno-such-pair-aic-1 = []\n")
        self.call("run", "--aic", aic, "--pair=weak-test", "--replay", str(replay), code=2)


class Parts(unittest.TestCase):
    """Parts of the script that need no compiler."""

    def folder(self) -> Path:
        scratch = tempfile.TemporaryDirectory(prefix="liyana-agent-pairs-test.")
        self.addCleanup(scratch.cleanup)
        return Path(scratch.name)

    def test_the_first_language_alternates(self) -> None:
        trials = harness.trials_of(["a", "b"], 2)
        first = [trial.language for trial in trials if trial.position == 1]
        self.assertEqual(first, ["aic", "rust", "rust", "aic"])
        self.assertEqual(len({trial.name for trial in trials}), 8)

    def test_versions_in_the_log(self) -> None:
        log, start = self.folder(), {"src/a.rs": "start"}

        def entry(number: int, text: str, code: int, errors: list[str], judges=True) -> None:
            files = {"src/a.rs": text}
            value = {"files": files, "feedback": judges, "exit": code, "errors": errors}
            (log / f"{number:03}.json").write_text(json.dumps(value))

        entry(1, "start", 1, ["E0001"])
        entry(2, "one", 1, ["E0002"])
        entry(3, "one", 1, ["E0002"])
        entry(4, "two", 1, [])  # a test fails
        entry(5, "three", 0, [], judges=False)
        entry(6, "three", 0, [])
        (log / "007.json").touch()
        read = harness.read_log(log, [start])
        self.assertEqual((read["first_build"], read["repair_attempts"]), ("failed", 2))
        self.assertEqual(read["versions_with_errors"], [["E0002"]])
        self.assertEqual((read["feedback_commands"], read["other_commands"]), (5, 1))
        self.assertEqual(read["interrupted_commands"], 1)
        # A compiler that ran out of time says nothing about the first build.
        for path in log.glob("*.json"):
            path.unlink()
        entry(1, "one", 124, [])
        self.assertEqual(harness.read_log(log, [start])["first_build"], "unknown")
        (log / "002.json").write_text("{}")
        with self.assertRaises(record.BrokenRecord):
            harness.read_log(log, [start])
        with self.assertRaises(record.BrokenRecord):
            harness.read_log(log / "gone", [start])

    def test_only_errors_of_the_compiler_are_failed_builds(self) -> None:
        self.assertEqual(trial_tool.error_codes("error[E0308]: x\nerror[E0308]"), ["E0308"])
        broken = "error: expected `;`\nerror: could not compile `a`"
        self.assertEqual(trial_tool.error_codes(broken), ["no code"])
        self.assertEqual(trial_tool.error_codes("test a ... FAILED\nerror: test failed"), [])

    def test_a_program_with_too_much_memory_is_stopped(self) -> None:
        # The memory is in a program that the first one started, in a group of its own.
        eats = "import time; x = bytearray(300_000_000); time.sleep(60)"
        code = f"import subprocess, sys; c = [sys.executable, '-c', {eats!r}]\n"
        code += "subprocess.run(c, start_new_session=True)"
        started = time.monotonic()
        with self.assertRaises(examples.OutOfMemory):
            examples.run_aic(sys.executable, "-c", code, scratch=self.folder(), memory=10**8)
        state = {"tool": sys.executable, "environment": {}, "seconds": 50, "memory": 10**8}
        ended, output = trial_tool.call(state, ["-c", code], self.folder() / "001.pid")
        self.assertEqual(ended, trial_tool.TOO_MUCH_MEMORY)
        self.assertIn("more than 100,000,000 bytes", output)
        self.assertLess(time.monotonic() - started, 30)
        state["seconds"] = 0.5
        code = "import time; time.sleep(60)"
        ended, _ = trial_tool.call(state, ["-c", code], self.folder() / "001.pid")
        self.assertEqual(ended, trial_tool.TOO_SLOW)

    def test_a_task_names_all_that_the_hidden_check_uses(self) -> None:
        for language in ("aic", "rust"):
            pair = copy.deepcopy(PAIRS["edit-by-another"])
            side = pair.sides[language]
            self.assertEqual(pairs.unnamed_parts(pair, side), [])
            side.signatures = ""
            pair.text = pair.text.replace("`is_heavy`", "").replace("two people`", "`")
            self.assertEqual(
                pairs.unnamed_parts(pair, side),
                ["the hidden check uses `is_heavy`", "the reference prints `, two people`"],
            )
            pair = copy.deepcopy(PAIRS["rename-across-modules"])
            pair.text = pair.text.replace("on_hand", "")
            found = pairs.unnamed_parts(pair, pair.sides[language])
            self.assertEqual(found, ["the hidden check uses `on_hand`"])

    def test_the_second_answer_is_another_one(self) -> None:
        for pair in PAIRS.values():
            for side in pair.sides.values():
                first, second = pairs.state_of(side, "reference"), pairs.state_of(side, "another")
                changed = {p for p in first if first[p] != side.start.get(p) and "src/" in p}
                same = {path for path in changed if first[path] == second.get(path)}
                self.assertLess(len(same), len(changed), pair.name)

    def test_code_in_a_comment_or_a_text_is_no_test(self) -> None:
        text = '// #[test]\n// fn no() {}\nconst A: &str = "#[test] fn no() {}";\n'
        text += "#[test]\nfn yes() {}\n"
        self.assertEqual(list(pairs.tests_of({"tests/a.rs": text})), ["yes"])

    def results(self) -> dict[str, Any]:
        """The results of a run of an agent with three right answers for each language."""
        value = json.loads((EXAMPLE / "results.json").read_text())
        right = next(trial for trial in value["trials"] if trial["outcome"] == "right")
        value["run"] |= {"is_replay": False, "repetitions": 3}
        value["run"]["agent"] = {"runner": "fake", "model": "model-1", "settings": "unknown"}
        value["trials"] = [
            {
                **copy.deepcopy(right),
                "trial": f"{right['pair']}-{language}-{number}",
                "language": language,
                "repetition": number,
            }
            for number in (1, 2, 3)
            for language in ("aic", "rust")
        ]
        return value

    def report(self, *results: dict[str, Any], publish: bool = False) -> tuple[int, str]:
        folders = []
        for number, value in enumerate(results):
            folders.append(self.folder() / f"run{number}")
            record.write(folders[-1] / "results.json", value)
        options = argparse.Namespace(
            folder=folders, diagnostics=None, output=None, publish=publish
        )
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = harness.report(options)
        return code, out.getvalue()

    def test_a_comparison_for_others_needs_three_finished_trials(self) -> None:
        value = self.results()
        self.assertEqual(self.report(value, publish=True)[0], record.REACHED)
        value["trials"][5]["outcome"] = "not-run"
        code, printed = self.report(value, publish=True)
        self.assertEqual(code, record.NOT_REACHED)
        self.assertIn("in Rust has 2 finished trials, and 3 are needed", printed)
        self.assertIn("**Not a comparison to publish:**", printed)
        self.assertIn("| **all** | 3 of 3 | 2 of 3 | none | 1 not run |", printed)
        value = self.results()
        value["run"]["agent"]["model"] = "unknown"
        self.assertIn("nobody said which model", self.report(value, publish=True)[1])

    def test_tokens_that_nobody_knows_are_not_zero(self) -> None:
        value = self.results()
        for trial in value["trials"]:
            trial["agent"]["input_tokens"] = "unknown"
        for number, tokens in ((0, 300), (2, 100)):
            value["trials"][number]["agent"]["input_tokens"] = tokens
        printed = self.report(value)[1]
        self.assertIn("| **all** | Liyana | 100 / 200 / 300 (2 of 3) |", printed)
        self.assertIn("| **all** | Rust | unknown (0 of 3) |", printed)

    def test_runs_with_different_tools_are_not_added_up(self) -> None:
        first, same, other = self.results(), self.results(), self.results()
        same["run"]["id"], other["run"]["id"] = record.new_run_id(), record.new_run_id()
        printed = self.report(first, same)[1]
        self.assertIn("| **all** | 6 of 6 | 6 of 6 |", printed)
        self.assertNotIn("## Version 2", printed)
        other["run"]["compiler"]["sha256"] = "1" * 64
        printed = self.report(first, same, other)[1]
        self.assertIn("so they are not added up", printed)
        self.assertIn("| **all** | 3 of 3 | 3 of 3 |", printed.partition("## Version 2")[2])
        self.assertNotIn("The pairs differ too", printed)
        other["run"]["pairs"]["sha256"] = "2" * 64
        self.assertIn("the versions cannot be compared", self.report(first, other)[1])
        with self.assertRaises(SystemExit):
            self.report(first, first)

    def test_a_cost_that_nobody_could_count(self) -> None:
        folder, value = self.folder(), self.results()
        record.write(folder / "results.json", value)
        entry = {"pair": value["trials"][0]["pair"], "language": "aic", "answer": "reference"}
        entry |= {"state": "unavailable", "reason": "this machine cannot count", "counts": None}
        costs = {"run": value["run"]["id"], "machine": "unknown", "programs": [entry]}
        record.write(folder / "runtime.json", costs)
        text = "\n".join(pages.cost_of_programs(pages.read_versions([folder])[0]))
        self.assertIn("| Liyana | unavailable | unavailable | unavailable (0 of 0) |", text)
        record.write(folder / "runtime.json", {**costs, "run": "another"})
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            pages.read_versions([folder])

    def test_the_example_is_what_the_commands_make(self) -> None:
        steps = harness.read_replay(pairs.PAIRS / "example-replay.toml")
        trials = json.loads((EXAMPLE / "results.json").read_text())["trials"]
        self.assertEqual({t["pair"] for t in trials}, PAIRS.keys())
        for trial in trials:
            side = PAIRS[trial["pair"]].sides[trial["language"]]
            if trial["trial"] not in steps:
                reason = "not-run"
            elif not (names := steps[trial["trial"]]):
                reason = side.start_reason
            elif names[-1] in pairs.COMMON_DEFECTS:
                reason = pairs.COMMON_DEFECTS[names[-1]][1]
            else:
                reason = side.answers[names[-1]].get("reason")
            self.assertEqual(trial["reason"], reason, trial["trial"])
        page = self.folder() / "report.md"
        files = [EXAMPLE, "--diagnostics", EXAMPLE / "diagnostics.json", "--output", page]
        subprocess.run([sys.executable, SCRIPT, "report", *files], check=True)
        self.assertEqual(page.read_text(), (EXAMPLE / "report.md").read_text())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    examples.add_common_options(parser)
    options, rest = parser.parse_known_args()
    aic = examples.compiler(options)
    unittest.main(argv=[sys.argv[0], *rest])
