"""Real Session 1.2 publication, checkpoint and CLI/MCP delivery races."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
from tempfile import TemporaryDirectory
import threading
import time
import unittest

from client import Coordinator, call
from mcp_client import Pipe, ticket_file
from shop import TEAM, git_state, shop
from test_validation import managed, wait_result
from test_views import get, read, save, MATH
from test_proposals import CART, propose


def settled(member, key, timeout=90):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        response = get(member, "publication", request=key)
        if response["state"] != "queued":
            return response
        time.sleep(.08)
    raise TimeoutError(response)


def send_tool(directory, ticket, name, args, lose=False):
    message = json.dumps(dict(name="liyana_" + name, arguments=args)) + "\n"
    result = subprocess.run([TEAM, "tool", ticket], input=message, cwd=directory, text=True,
                            stdout=subprocess.DEVNULL if lose else subprocess.PIPE,
                            stderr=subprocess.PIPE, timeout=60)
    if result.returncode or result.stderr:
        raise AssertionError((result.returncode, result.stdout, result.stderr))
    return None if lose else json.loads(result.stdout)


class Project(unittest.TestCase):
    options = {}

    def setUp(self):
        temp = TemporaryDirectory(prefix="queued work ")
        self.addCleanup(temp.cleanup)
        self.parent = Path(temp.name).resolve()
        self.root = shop(self.parent / "live")
        self.store = self.root / ".git/liyana-team"
        self.initial = git_state(self.root)
        self.original = (self.root / MATH).read_text()
        self.price = self.original.replace("2 * units", "3 * units - 2")
        self.tax = self.original.replace("    units\n", "    2 * units - 2\n")
        self.connect()

    def connect(self):
        self.host = Coordinator(self.root, managed=True, env=self.options)
        self.addCleanup(self.host.stop)
        managed(self.host)
        self.a = self.host.join()
        self.writer = self.host.join(role="integrator")
        self.reviewer = self.host.join(role="reviewer")

    def prepare(self, who=None, body=None, extra=None, required=("cart_total",)):
        worker = who or self.a
        view = get(worker, "view")
        if body != "":
            view = save(worker, view, MATH, body or self.price)
        for name, data in (extra or {}).items():
            view = save(worker, view, name, data)
        item = propose(worker, view)
        job = wait_result(worker, get(worker, "validate", proposals=[item["proposal"]], required=list(required)))
        report = get(self.reviewer, "review", run=job["run"])
        self.assertEqual(report["validation"], job)
        self.assertEqual(report["inputs"][0]["lease"], item["lease"])
        self.assertEqual(report["owners"], [worker["grant"]["id"]])
        self.assertEqual(report["diff"], item["diff"])
        self.assertNotIn(str(self.root), str(report))
        return report

    def approve(self, report, **opts):
        return get(self.reviewer, "approve", run=report["run"], review=report["review"], **opts)["approval"]

    def publish(self, approval, key="publish"):
        get(self.writer, "publish", request=key, approval=approval)
        return settled(self.writer, key)


class Publications(Project):
    def test_eight_deliveries_two_checkpoints_one_publication(self):
        self.delivery_race(busy=False)

    def test_admission_waits_behind_a_busy_writer_without_resubmitting(self):
        self.delivery_race(busy=True)

    def delivery_race(self, *, busy):
        report = self.prepare(extra={"README.md": "reviewed docs\n"})
        approval = self.approve(report)
        self.assertFalse(call(self.a, "publish", request="bad", approval=approval)["ok"])
        self.assertFalse(call(self.writer, "approve", run=report["run"], review=report["review"])["ok"])
        self.assertFalse(call(self.reviewer, "approve", run=report["run"], review="old")["ok"])
        pipes = [Pipe(self.parent, self.host.join(role="integrator")) for _ in range(4)]
        for pipe in pipes:
            self.addCleanup(pipe.stop)
        tickets = [ticket_file(self.parent, self.host.join(role="integrator")) for _ in range(4)]
        def hold_writer():
            # All ten callers are ready. Hold only this fixture's dispatcher
            # past the old five-second status timeout, then release the queue.
            owner = self.host.proc
            wake = threading.Timer(6.5, owner.send_signal, args=(signal.SIGCONT,))
            owner.send_signal(signal.SIGSTOP)
            try:
                wake.start()
            except BaseException:
                owner.send_signal(signal.SIGCONT)
                raise
            self.addCleanup(wake.join)

        barrier = threading.Barrier(10, action=hold_writer if busy else None)
        def race(i):
            args = dict(request="once", delivery="enqueue", approval=approval)
            barrier.wait(15)
            if i < 4:
                return send_tool(self.parent, tickets[i], "publish", args, lose=i == 3)
            if i < 8:
                return pipes[i - 4].call("publish", **args)
            return get(self.writer, "checkpoint", request="save-" + str(i))
        with ThreadPoolExecutor(max_workers=10) as pool:
            replies = list(pool.map(race, range(10)))
        for reply in replies[:8]:
            if reply is not None:
                self.assertIn(reply.get("state"), ["published", "queued"], reply)
        saved = settled(self.writer, "once")
        self.assertEqual(saved["state"], "published", saved)
        self.assertEqual(saved["tree"], report["tree"])
        self.assertEqual(get(self.writer, "publication.cancel", request="once"), saved)
        for pipe in pipes:
            state = pipe.call("publication", request="once")
            self.assertEqual(state.pop("operation"), "publication")
            self.assertEqual(state, saved)
        for ticket in tickets:
            state = send_tool(self.parent, ticket, "publication", dict(request="once"))
            self.assertEqual(state.pop("operation"), "publication")
            self.assertEqual(state, saved)
        restored = []
        for i in (8, 9):
            key = "save-" + str(i)
            entry = settled(self.writer, key)
            self.assertEqual(entry["state"], "saved", entry)
            result = self.host.control("checkpoint.restore", request=key)
            self.assertTrue(result["ok"], result)
            directory = Path(result["directory"])
            self.assertEqual(directory.parent, self.parent)
            self.assertIn((directory / MATH).read_text(), [self.original, self.price])
            restored.append(directory)
        self.assertNotEqual(*restored)
        self.assertEqual((self.root / MATH).read_text(), self.price)
        self.assertEqual((self.root / "README.md").read_text(), "reviewed docs\n")
        self.assertEqual(self.initial, git_state(self.root))
        for pipe in pipes:
            pipe.stop()
        self.host.stop()
        self.connect()
        self.assertEqual(get(self.writer, "publish", request="once", approval=approval), saved)
        self.assertEqual(get(self.a, "publication", request="once"), saved)
        self.assertEqual(call(self.writer, "checkpoint", request="once")["error"]["kind"], "request_mismatch")
        self.assertEqual(len(list((self.store / "outcomes").iterdir())), 3)
        self.assertFalse((self.store / "pending.json").exists())
        self.assertEqual((self.root / MATH).read_text(), self.price)
        self.assertEqual(self.initial, git_state(self.root))

    def test_two_reviewed_drafts_require_fresh_comparison_in_either_order(self):
        other = self.host.join(transport="daemon")
        a = self.prepare()
        b = self.prepare(other, self.tax)
        first, second = self.approve(a), self.approve(b)
        get(self.writer, "publish", request="p1", approval=first)
        get(self.writer, "publish", request="p2", approval=second)
        get(self.writer, "publish", request="p3", approval=first)
        self.assertEqual(settled(self.writer, "p1")["state"], "published")
        for request in ["p2", "p3"]:
            outcome = settled(self.writer, request)
            self.assertEqual((outcome["state"], outcome["reason"]), ("rejected", "stale_revision"))
        original = b["inputs"][0]["proposal"]
        args = dict(proposal=original, tree=b["tree"])
        preview = get(other, "reconcile", **args)
        updated = get(other, "reconcile.accept", token=preview["token"], **args)
        check = wait_result(other, get(other, "validate", proposals=[updated["proposal"]], required=["cart_total"]))
        report = get(self.reviewer, "review", run=check["run"])
        self.assertNotEqual(report["review"], b["review"])
        self.assertEqual(report["diff"][0]["before"]["content"], self.price)
        self.assertEqual(self.publish(self.approve(report))["state"], "published")
        expected = self.price.replace("    units\n", "    2 * units - 2\n")
        self.assertEqual((self.root / MATH).read_text(), expected)
        self.assertEqual(self.initial, git_state(self.root))

    def test_required_test_failure_coverage_and_mutated_receipt(self):
        failed = self.prepare(body=self.original.replace("2 * units", "8 * units"))
        refused = call(self.reviewer, "approve", run=failed["run"], review=failed["review"], acknowledge=True)
        self.assertEqual(refused["error"]["kind"], "checks_required")
        report = self.prepare(required=())
        decision = dict(run=report["run"], review=report["review"])
        self.assertEqual(call(self.reviewer, "approve", **decision)["error"]["kind"], "coverage_review_required")
        approval = self.approve(report, acknowledge=True)
        folder = self.store / "candidates" / report["candidate"]
        receipt = folder / "receipt.json"
        receipt.write_text("{}")
        self.assertEqual(self.publish(approval)["reason"], "plan_changed")
        self.assertEqual((self.root / MATH).read_text(), self.original)
        self.assertEqual(self.initial, git_state(self.root))

    def test_publish_code_test_guide_manifest_and_refreshed_lock_together(self):
        manifest = (self.root / "liyana.toml").read_text() + 'version = "1.0.0"\n'
        # Use the real compiler to refresh an empty dependency graph away from the checkout.
        source = self.parent / "package"
        source.mkdir()
        (source / "liyana.toml").write_text(manifest)
        subprocess.run([os.environ["LIYANA"], "lock"], cwd=source, timeout=30, check=True, capture_output=True)
        changes = {"liyana.toml": manifest, "liyana.lock": (source / "liyana.lock").read_text(),
                   CART: (self.root / CART).read_text().replace("total(2), 6", "total(2), 8"),
                   "docs/guide.md": "Prices include sales tax.\r\n"}
        math = self.original.replace("2 * units", "3 * units")
        report = self.prepare(body=math, extra=changes)
        expected = {**changes, MATH: math}
        self.assertEqual({row["path"]: row["after"]["content"] for row in report["diff"]}, expected)
        self.assertEqual(report["validation"]["options"], ["--offline"])
        self.assertEqual(report["validation"]["commands"], ["check", "build", "test"])
        self.assertFalse((self.root / "liyana.lock").exists())
        self.assertEqual((self.root / MATH).read_text(), self.original)
        result = self.publish(self.approve(report))
        self.assertEqual(result["state"], "published", result)
        for path, text in expected.items():
            self.assertEqual((self.root / path).read_bytes(), text.encode())
        self.assertEqual(git_state(self.root), self.initial)

    def test_dependency_change_needs_a_current_offline_lock(self):
        name = "liyana.toml"
        original = (self.root / name).read_text()
        body = original + '\n[dependencies]\nutil = { path = "deps/util" }\n'
        view = save(self.a, get(self.a, "view"), name, body)
        draft = propose(self.a, view)
        run = call(self.a, "validate", proposals=[draft["proposal"]], required=["cart_total"])
        self.assertEqual(run["error"]["kind"], "lock_required")
        stale = json.dumps(dict(schema_version=2, package="shop", dependencies=[])) + "\n"
        view = save(self.a, view, "liyana.lock", stale)
        updated = propose(self.a, view)
        self.assertNotEqual(draft["proposal"], updated["proposal"])
        job = wait_result(self.a, get(self.a, "validate", proposals=[updated["proposal"]], required=["cart_total"]))
        self.assertEqual(job["options"], ["--offline"])
        self.assertEqual(job["state"], "failed")
        report = get(self.reviewer, "review", run=job["run"])
        refusal = call(self.reviewer, "approve", run=job["run"], review=report["review"], acknowledge=True)
        self.assertEqual(refusal["error"]["kind"], "checks_required")
        self.assertEqual((self.root / name).read_text(), original)
        self.assertFalse((self.root / "liyana.lock").exists())
        self.assertEqual(git_state(self.root), self.initial)

    def test_file_only_create_move_delete(self):
        (self.root / "remove.md").write_text("delete\n")
        (self.root / "move.md").write_text("keep\n")
        from test_reconcile import adopt
        adopt(self.host, self.a)
        v = get(self.a, "view")
        v = get(self.a, "move", tree=v["draft"]["tree"], path="move.md", to="new/keep.md")
        v = get(self.a, "remove", tree=v["draft"]["tree"], path="remove.md")
        report = self.prepare(body="", extra={"README.md": "add\n"})
        self.assertEqual(report["plan_revision"], "")
        result = self.publish(self.approve(report))
        self.assertEqual(result["state"], "published", result)
        self.assertFalse((self.root / "move.md").exists())
        self.assertFalse((self.root / "remove.md").exists())
        self.assertEqual((self.root / "new/keep.md").read_text(), "keep\n")
        self.assertEqual((self.root / "README.md").read_text(), "add\n")
        self.assertEqual(self.initial, git_state(self.root))


class BoundedQueue(Project):
    # Allow time for an observation pass between approval and enqueue on
    # busy runners. Use the coordinator's timestamps to prove the order.
    options = dict(LIYANA_TEAM_QUEUE_LIMIT="1", LIYANA_TEAM_QUEUE_MS="7500")

    def test_saturation_cancellation_deadline_and_expired_review(self):
        get(self.writer, "checkpoint", request="first")
        self.assertEqual(call(self.writer, "checkpoint", request="another")["error"]["kind"], "queue_full")
        self.assertEqual(get(self.writer, "publication.cancel", request="first")["state"], "cancelled")
        get(self.writer, "checkpoint", request="slow", timeout_ms=200)
        self.assertEqual(settled(self.writer, "slow")["reason"], "queue_timeout")
        report = self.prepare()
        decision = get(self.reviewer, "approve", run=report["run"], review=report["review"], ttl_ms=5000)
        expires = decision["decision"]["expires_ms"]
        approval = decision["approval"]
        queued = get(self.writer, "publish", request="waiting", approval=approval)
        self.assertEqual(queued["state"], "queued")
        self.assertLess(queued["created_ms"], expires)
        result = settled(self.writer, "waiting")
        self.assertGreaterEqual(result["started_ms"], expires)
        self.assertEqual(result["state"], "rejected")
        self.assertEqual(result["reason"], "approval_expired")
        self.assertEqual(get(self.writer, "publish", request="waiting", approval=approval), result)
        refused = call(self.writer, "publish", request="expired", approval=approval)
        self.assertEqual(refused["error"]["kind"], "approval_expired")
        self.assertEqual(call(self.writer, "publication", request="expired")["error"]["kind"], "unknown_request")
        self.assertEqual((self.root / MATH).read_text(), self.original)
        self.assertEqual(git_state(self.root), self.initial)


class LeaseLoss(Project):
    # A debug compiler can spend more than ten seconds validating the
    # candidate. Keep review well clear of the first automatic renewal.
    options = dict(LIYANA_TEAM_LEASE_MS="60000", LIYANA_TEAM_QUEUE_MS="10000")

    def test_no_heartbeat_while_waiting(self):
        pipe = Pipe(self.parent, self.a)
        self.addCleanup(pipe.stop)
        approval = self.approve(self.prepare())
        pipe.proc.kill()
        pipe.proc.wait(timeout=10)
        # Start from a known final pulse and submit six seconds before
        # the half-term contact deadline. The queue spans that deadline.
        self.assertEqual(get(self.a, "heartbeat")["lease_state"], "active")
        time.sleep(24)
        queued = get(self.writer, "publish", request="late", approval=approval)
        self.assertEqual(queued["state"], "queued")
        person = self.a["grant"]["id"]
        def lease_state():
            return next(row["lease_state"] for row in get(self.writer, "handover")["workers"]
                        if row["participant"] == person)
        self.assertEqual(lease_state(), "active")
        result = settled(self.writer, "late")
        self.assertEqual(result["reason"], "stale_generation", result)
        self.assertEqual(lease_state(), "unreachable")
        self.assertEqual((self.root / MATH).read_text(), self.original)


if __name__ == "__main__":
    unittest.main()
