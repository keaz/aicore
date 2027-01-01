"""Repeatable offline schedules with launcher isolation, real MCP, Git and Session 1.2."""
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import stat
import threading
import time
import unittest

from client import call
from shop import EDITS, git, git_state
from test_clients import Editor
from test_gitcommit import GitProject
from test_proposals import CART, MAIN
from test_publication import settled
from test_validation import wait_result
from test_views import MATH, get, read


def race(*operations):
    barrier = threading.Barrier(len(operations))

    def invoke(op):
        barrier.wait(45)
        return op()

    with ThreadPoolExecutor(max_workers=len(operations)) as pool:
        return list(pool.map(invoke, operations, timeout=180))


class Replay(Editor):
    """Per-worker files inside the isolated test project synchronize each step."""
    sequence = 0

    def invoke(self, op, **args):
        key = self.sequence
        self.sequence += 1
        pending = self.work / ".sending"
        pending.write_text(json.dumps(dict(operation=op, **args)))
        pending.rename(self.work / f".request-{key}")
        reply = self.work / f".answer-{key}"
        deadline = time.monotonic() + 75
        while not reply.exists():
            if self.proc.poll() is not None:
                raise AssertionError(self.finish())
            if time.monotonic() >= deadline:
                raise TimeoutError((op, key))
            time.sleep(.03)
        return json.loads(reply.read_text())

    def ok(self, op, **args):
        result = self.invoke(op, **args)
        if not result["ok"]:
            raise AssertionError((op, result["error"]))
        return result


def snapshot(root):
    return {str(p.relative_to(root)): (stat.S_IMODE(p.stat().st_mode), p.read_bytes())
            for p in root.rglob("*") if p.is_file() and not any(
                x.startswith((".git", ".liyana", ".aic")) for x in p.relative_to(root).parts)}


class Matrix(GitProject):
    options = {**GitProject.options, "LIYANA_TEAM_QUEUE_MS": "1200"}

    def setUp(self):
        self.result = {"replay": "python3 -B packages/team/tests/test_matrix.py Matrix." + self._testMethodName}
        self.report(result="incomplete", stage="admission")
        super().setUp()

    def report(self, **fields):
        self.result.update(fields)
        if os.environ.get("TEAM_MATRIX_REPORT"):
            path = Path(os.environ["TEAM_MATRIX_REPORT"])
            path.mkdir(parents=True, exist_ok=True)
            (path / (self._testMethodName + ".json")).write_text(
                json.dumps(self.result, sort_keys=True, indent=2) + "\n")

    def launch(self, order):
        people = [Replay(self.root, provider) for provider in order]
        for child in people:
            self.addCleanup(child.stop)
        with ThreadPoolExecutor(max_workers=8) as pool:
            list(pool.map(Replay.ready, people, timeout=120))
        self.assertEqual(len({p.who for p in people}), 8)
        self.assertEqual(len({p.work for p in people}), 8)
        self.assertEqual(len({p.config["revision"] for p in people}), 1)
        for worker in people:
            worker.write(matrix=True)
        for index, status in enumerate(race(*(lambda w=w: w.ok("status") for w in people))):
            self.assertTrue(status["isolated"])
            self.assertEqual(status["provider"], order[index])
        return people

    def contention(self, people):
        rows = race(*(lambda w=w: w.invoke("reserve", selectors=["price"], delivery="race") for w in people))
        winners = [i for i, row in enumerate(rows) if row["ok"]]
        self.assertEqual(len(winners), 1)
        self.assertEqual([r["error"]["kind"] for r in rows if not r["ok"]], ["lock_ownership"] * 7)
        first = winners[0]
        other = people[(first + 1) % 8]
        tax = other.ok("reserve", selectors=["tax"], delivery="parallel")
        self.assertEqual(len(tax["locks"]), 1)
        view = get(self.a, "view")
        moved = get(self.a, "move", tree=view["draft"]["tree"], path=MATH, to="src/renamed.liy")
        blocked = call(self.a, "reserve", paths=[MATH, "src/renamed.liy"])
        self.assertEqual(blocked["error"]["kind"], "path_ownership")
        self.assertEqual(get(self.a, "heartbeat")["paths"], [])
        self.assertEqual(get(self.a, "view")["draft"], moved["draft"])
        self.assertFalse((self.root / "src/renamed.liy").exists())
        for actor, row in [(people[first], rows[first]), (other, tax)]:
            actor.ok("release", lease=row["lease"], delivery="free")
        self.report(won=1, blocked=7, move="path_ownership", stage="chain")

    def chain(self, people, baseline):
        names = ["price", "tax", "total", "test"]
        selectors = ["math.price", "math.tax", "main.total", "cart_test.cart_total"]
        tasks = [dict(task=names[i], selectors=["function shop." + target], owner=people[i].who,
                      depends_on=[[], [], ["tax", "price"], ["total"]][i])
                 for i, target in enumerate(selectors)]
        board = self.host.control("schedule", tasks=tasks, required=["cart_total"], participant=people[0].who,
                                  previous="", revision=people[0].ok("tasks")["revision"])
        self.assertTrue(board["ok"], board)
        schedule = board["schedule"]
        self.assertEqual(people[2].invoke("task_start", task="total", schedule=schedule,
                                          delivery="early")["error"]["kind"], "needs_tax")
        expected = baseline.copy()

        def start(i):
            return people[i].ok("task_start", task=names[i], schedule=schedule, delivery="start")
        race(lambda: start(0), lambda: start(1))
        for i, (name, before, after) in enumerate(EDITS):
            worker = people[i]
            if i >= 2:
                start(i)
            inputs = next(t["inputs"] for t in worker.ok("tasks")["tasks"] if t["task"] == names[i])
            current = worker.ok("view")["draft"]["tree"]
            target = worker.work / name
            self.assertEqual(target.read_bytes(), baseline[name][1])
            target.write_text(target.read_text().replace(before, after))
            mode, old = expected[name]
            expected[name] = mode, old.replace(before.encode(), after.encode())
            draft = worker.ok("capture", tree=current, delivery="save")
            self.assertEqual(worker.ok("request_status", delivery="save")["result"]["draft"], draft["draft"])
            item = worker.ok("propose", tree=draft["draft"]["tree"], depends_on=inputs, delivery="plan")
            state = worker.ok("task_submit", task=names[i], schedule=schedule,
                              proposal=item["proposal"], delivery="submit")
        self.assertEqual([t["state"] for t in state["tasks"]], ["finished"] * 4)
        job = wait_result(self.writer, get(self.writer, "validate", proposals=state["proposals"]))
        self.assertEqual(job["state"], "passed", job.get("error_kind"))
        self.assertEqual(job["required"], ["cart_total"])
        report = get(self.reviewer, "review", run=job["run"])
        self.assertEqual(set(report["owners"]), {p.who for p in people[:4]})
        self.assertEqual({d["path"]: d["after"]["content"] for d in report["diff"]},
                         {k: v[1].decode() for k, v in expected.items() if baseline[k] != v})
        self.report(tasks=4, stage="publish")
        return expected, self.approve(report)

    def schedule(self, number):
        order = [("codex", "claude")[(number + i) % 2] for i in range(8)]
        self.report(stage="launch", providers=order, result="incomplete")
        baseline = snapshot(self.root)
        people = self.launch(order)
        self.report(stage="contention")
        self.contention(people)
        expected, approval = self.chain(people, baseline)
        self.assertEqual(git_state(self.root), self.initial)
        self.assertEqual(self.initial["worktrees"], 1)
        self.assertEqual(snapshot(self.root), baseline)
        old = people[4].ok("view")["draft"]["tree"]
        reader = people[5]
        paths = [MAIN, MATH, CART]
        disconnected = self.host.join()
        queued, duplicate, check, contents, pulse, closed, refused, point = race(
            lambda: get(self.writer, "publish", request="files", approval=approval),
            lambda: get(self.writer, "publish", request="files", approval=approval),
            lambda: people[4].ok("validate", tree=old, required=["cart_total"], delivery="verify"),
            lambda: reader.ok("read", paths=paths)["contents"],
            lambda: people[0].ok("heartbeat"),
            lambda: get(disconnected, "leave"),
            lambda: call(self.actor, "commit", request="premature", approval=approval),
            lambda: get(self.writer, "checkpoint", request="compare"))
        self.assertEqual(queued["request"], duplicate["request"])
        self.assertEqual(point["request"], "compare")
        self.assertEqual(contents, {k: baseline[k][1].decode() for k in paths})
        self.assertIn(pulse["lease_state"], ["active", "published"])
        self.assertFalse(refused["ok"])
        self.assertTrue(closed["ok"])
        self.assertEqual(settled(self.writer, "files")["state"], "published")
        self.assertEqual(settled(self.writer, "compare")["state"], "saved")
        test = people[4].ok("wait", run=check["run"], timeout_ms=40000)
        self.assertEqual((test["state"], test["tree"]), ("passed", old))
        restored = self.host.control("checkpoint.restore", request="compare")
        self.assertTrue(restored["ok"])
        copy = Path(restored["directory"])
        self.assertIn([(copy / k).read_bytes() for k in paths],
                      [[version[k][1] for k in paths] for version in (baseline, expected)])
        self.assertEqual(reader.ok("read", paths=paths)["contents"], contents)
        self.assertEqual(snapshot(self.root), expected)
        self.assertEqual(git_state(self.root), self.initial)
        self.report(stage="commit")
        plan, permit = self.permission()
        committed, replay, readback = race(
            lambda: self.request("commit", permit), lambda: self.request("commit", permit),
            lambda: reader.ok("read", paths=paths)["contents"])
        self.assertEqual(committed, replay)
        self.assertEqual(committed["state"], "committed")
        self.assertEqual(committed["git_tree"], plan["git_tree"])
        self.assertEqual(readback, contents)
        self.assertEqual(git(self.root, "rev-parse", "HEAD^").decode().strip(), self.initial["head"])
        self.assertEqual(git(self.root, "rev-parse", "HEAD^{tree}").decode().strip(), plan["git_tree"])
        self.assertEqual(git(self.root, "diff", "--cached", "--name-only"), b"notes\n")
        self.assertEqual(git(self.root, "show", ":notes"), b"base\nstaged\n")
        after = git_state(self.root)
        for key in ["branch", "notes", "untracked", "worktrees"]:
            self.assertEqual(after[key], self.initial[key])
        for path in paths:
            self.assertEqual(git(self.root, "show", "HEAD:" + path), expected[path][1])
        self.assertEqual(snapshot(self.root), expected)
        for worker in people:
            worker.release()
        for worker in people:
            self.assertEqual(worker.finish()["id"], worker.who)
        log = get(self.writer, "activity", limit=128)
        self.assertFalse(log["gap"])
        self.assertEqual(log["latest"], log["next"])
        events = log["events"]
        self.assertCountEqual([e["request"] for e in events if e["kind"] == "outcome"], ["files", "compare", "commit"])
        counts = Counter(e["kind"] for e in events)
        self.assertEqual(counts, {"approve": 1, "capture": 4, "checked": 2, "git.approve": 1,
                                  "leave": 9, "move": 1, "outcome": 3, "propose": 4, "queued": 3,
                                  "release": 2, "reserve": 2, "task.start": 4, "task.submit": 4, "validate": 2})
        self.assertEqual(len(list((self.store / "outcomes").iterdir())), 3)
        self.assertFalse((self.store / "pending.json").exists())
        self.report(stage="finished", result="passed", events=counts, worktrees=after["worktrees"],
                    output=hashlib.sha256(b"".join(expected[k][1] for k in paths)).hexdigest())


def build_round(n):
    def check(self):
        self.schedule(n)
    return check


for index in range(5):
    setattr(Matrix, f"test_round_{index + 1}", build_round(index))


class OutsideEdit(GitProject):
    options = {**GitProject.options, "LIYANA_TEAM_QUEUE_MS": "5000"}

    def test_no_queue_is_stranded_by_pause_or_drain(self):
        for action, reason in [("pause", "paused"), ("drain", "draining")]:
            keys = [action + str(i) for i in range(3)]
            for key in keys:
                self.assertEqual(get(self.writer, "checkpoint", request=key)["state"], "queued")
            self.assertEqual(self.host.control(action)["state"], reason)
            for key in keys:
                result = settled(self.writer, key, timeout=12)
                self.assertEqual((result["state"], result["reason"]), ("rejected", reason))
            self.assertEqual(self.host.control("resume")["state"], "ready")
            self.assertEqual(get(self.writer, "checkpoint", request=keys[-1]), result)
        self.assertEqual(len(list((self.store / "outcomes").iterdir())), 6)
        self.assertEqual(git_state(self.root), self.initial)

    def test_waiting_writer_keeps_outside_edit_and_draft(self):
        approval = self.approve(self.prepare())
        queued = get(self.writer, "publish", request="files", approval=approval)
        self.assertEqual(queued["state"], "queued")
        ours = self.original + "\n// human change\n"
        (self.root / MATH).write_text(ours)
        outcome = settled(self.writer, "files", timeout=15)
        self.assertEqual(outcome["state"], "rejected")
        self.assertEqual(outcome["reason"], "outside_edit")
        self.assertEqual(get(self.writer, "publish", request="files", approval=approval), outcome)
        self.assertEqual((self.root / MATH).read_text(), ours)
        self.assertEqual(read(self.a, MATH)[MATH], self.price)
        self.assertEqual(git_state(self.root), self.initial)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Enable assertions to run the matrix")
    unittest.main()
