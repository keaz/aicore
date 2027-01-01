"""Parallel validation, isolation, exact attribution and cancellation."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import signal
from tempfile import TemporaryDirectory
import time
import unittest

from client import Coordinator, call
from shop import git_state, shop, workflow
from test_views import get, read, save, MATH
from test_proposals import CART, propose


def wait_result(member, started, *, stage=None, timeout=120):
    if not started.get("ok"):
        raise AssertionError(started)
    current = started
    deadline = time.monotonic() + timeout
    while current["state"] == "running" and current["stage"] != stage:
        if time.monotonic() >= deadline:
            raise TimeoutError(current)
        time.sleep(0.1)
        current = get(member, "result", run=started["run"])
    return current


def slowed(cart, delay):
    return cart.replace("import shop.main;", "import shop.main;\nimport std.time;").replace(
        "-> () {", "-> () effects { time } capabilities { time } {\n    time.sleep_ms(%d);" % delay)


def managed(owner):
    if not owner.ready(120):
        why = owner.proc.stderr.read()
        if not os.environ.get("TEAM_REQUIRE_ISOLATION") and "isolation_unverified" in why:
            raise unittest.SkipTest(why)
        raise RuntimeError(why)
    return owner


class Validation(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory(prefix="private builds ")
        self.addCleanup(temp.cleanup)
        self.root = shop(Path(temp.name).resolve() / "project")
        self.git = git_state(self.root)
        self.sources = workflow.sources(self.root)
        self.store = self.root / ".git/liyana-team"
        self.server = Coordinator(self.root, managed=True, env={"TEAM_PRIVATE_SENTINEL": "not-for-jobs"})
        self.addCleanup(self.server.stop)
        managed(self.server)
        self.a = self.server.join()
        self.b = self.server.join(transport="daemon")

    def stored(self, job):
        return json.loads((self.store / "validation" / job["run"]).read_text())

    def pristine(self):
        self.assertEqual(git_state(self.root), self.git)
        self.assertEqual(workflow.sources(self.root), self.sources)
        self.assertFalse(list((self.store / "running").iterdir()))

    def slow_group(self):
        view = get(self.a, "view")
        longer = slowed((self.root / CART).read_text(), 20000)
        view = save(self.a, view, CART, longer)
        run = get(self.a, "validate", tree=view["draft"]["tree"])
        job = wait_result(self.a, run, stage="test")
        self.assertEqual(job["state"], "running", job)
        info = self.stored(job)
        # Let the compiler enter its slow test before interrupting the host.
        time.sleep(1)
        self.assertGreater(info["leader"], 1)
        self.assertNotEqual(info["leader"], os.getpgrp())
        self.assertEqual(os.getpgid(info["child"]), info["leader"])
        self.assertEqual(os.getpgid(info["leader"]), info["leader"])
        return info, longer

    def assert_group_stopped(self, info):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            try:
                os.killpg(info["leader"], 0)
            except ProcessLookupError:
                return
            time.sleep(.05)
        self.fail("the private validation process group survived its owner")

    def test_coordinator_loss_stops_tests_and_retains_the_draft(self):
        info, draft = self.slow_group()
        self.server.proc.kill()
        self.server.proc.wait(5)
        self.assert_group_stopped(info)
        with Coordinator(self.root, managed=True) as replacement:
            worker = replacement.join(resume=self.a["grant"]["id"])
            outcome = wait_result(worker, get(worker, "result", run=info["run"]))
            self.assertEqual((outcome["state"], outcome["error_kind"]), ("interrupted", "previous_epoch"))
            self.assertTrue(outcome["cleaned"])
            self.assertFalse(Path(info["directory"]).exists())
            self.assertEqual(read(worker, CART)[CART], draft)
            self.pristine()

    def test_loss_of_the_watcher_cannot_pass_validation(self):
        info, _ = self.slow_group()
        os.kill(info["leader"], signal.SIGKILL)
        outcome = wait_result(self.a, get(self.a, "result", run=info["run"]), timeout=10)
        self.assertEqual(outcome["state"], "failed")
        self.assertEqual(outcome["error_kind"], "supervision_lost")
        self.assertTrue(outcome["cleaned"])
        self.assert_group_stopped(info)
        self.pristine()

    def test_parallel_cart_revisions_and_cancellation(self):
        first, second = get(self.a, "view"), get(self.b, "view")
        source = read(self.a, MATH, CART)
        first = save(self.a, first, CART, slowed(source[CART], 2200))
        second = save(self.b, second, MATH, source[MATH].replace("2 *", "3 *"))
        second = save(self.b, second, CART, slowed(source[CART].replace("total(2), 6", "total(2), 8"), 2200))
        def start(pair):
            member, view = pair
            return get(member, "validate", tree=view["draft"]["tree"], required=["cart_total"])
        with ThreadPoolExecutor(max_workers=2) as pool:
            x, y = list(pool.map(start, [(self.a, first), (self.b, second)]))
        self.assertNotEqual(x["tree"], y["tree"])
        self.assertNotEqual(x["participant"], y["participant"])
        directories = [Path(self.stored(run)["directory"]) for run in (x, y)]
        self.assertNotEqual(*directories)
        for root in directories:
            for suffix in (".home", ".tmp"):
                self.assertTrue((root / "work" / suffix).is_dir())
        self.assertFalse(call(self.a, "cancel", run=y["run"])["ok"])
        one, two = wait_result(self.a, x), wait_result(self.b, y)
        self.assertLess(max(one["started_ms"], two["started_ms"]), min(one["ended_ms"], two["ended_ms"]))
        for job, initial, folder in zip((one, two), (first, second), directories):
            self.assertEqual(job["state"], "passed", job)
            self.assertEqual(job["tree"], initial["draft"]["tree"])
            self.assertEqual([s["exit"] for s in job["results"]], [0, 0, 0])
            self.assertTrue(job["cleaned"])
            self.assertFalse(folder.exists())
            self.assertNotIn(str(self.root.parent), str(job))
            self.assertNotIn("not-for-jobs", str(job))
        slow = save(self.a, first, CART, slowed(source[CART], 30000))
        third = get(self.a, "validate", tree=slow["draft"]["tree"])
        testing = wait_result(self.a, third, stage="test")
        self.assertEqual(testing["state"], "running", testing)
        info = self.stored(testing)
        time.sleep(1)
        cancelled = get(self.a, "cancel", run=third["run"])
        self.assertEqual(cancelled["state"], "cancelled")
        self.assertFalse(Path(info["directory"]).exists())
        self.assertEqual(get(self.a, "cancel", run=third["run"]), cancelled)
        with self.assertRaises(ProcessLookupError):
            os.kill(info["child"], 0)
        self.assert_group_stopped(info)
        short = get(self.a, "validate", tree=slow["draft"]["tree"], timeout_ms=100)
        self.assertEqual(wait_result(self.a, short)["state"], "timeout")
        self.pristine()

    def test_combined_checks_bind_the_exact_proposals(self):
        data = read_after_open(self.a)
        first = save(self.a, get(self.a, "view"), MATH, data[MATH].replace("2 *", "3 *"))
        changed = propose(self.a, first)
        stale = get(self.a, "validate", proposals=[changed["proposal"]])
        failed = wait_result(self.a, stale)
        self.assertEqual(failed["scope"], "combined")
        self.assertEqual(failed["state"], "failed", failed)
        self.assertEqual(failed["error_kind"], "test_failed")
        second = save(self.b, get(self.b, "view"), CART, data[CART].replace("total(2), 6", "total(2), 8"))
        second = save(self.b, second, "README.md", "cart docs\n")
        fixed = propose(self.b, second, depends_on=[changed["proposal"]])
        ids = [fixed["proposal"], changed["proposal"]]
        job = get(self.a, "validate", proposals=ids, required=["cart_total"])
        combined = wait_result(self.a, job)
        self.assertEqual(combined["state"], "passed", combined)
        self.assertNotEqual(combined["candidate"], failed["candidate"])
        self.assertNotIn(combined["tree"], [first["draft"]["tree"], second["draft"]["tree"]])
        self.assertEqual(combined["results"][-1]["tests"]["covered"], ["cart_total"])
        record = json.loads((self.store / "candidates" / combined["candidate"] / "candidate.json").read_text())
        self.assertEqual(record["tree"], combined["tree"])
        self.assertEqual({d["path"] for d in record["diff"]}, {MATH, CART, "README.md"})
        self.assertEqual(record["proposals"], ids[::-1])
        repeated = wait_result(self.a, get(self.a, "validate", proposals=ids[::-1], required=["cart_total"]))
        self.assertEqual(repeated["state"], "passed", repeated)
        self.assertEqual(repeated["candidate"], combined["candidate"])
        missing = wait_result(self.a, get(self.a, "validate", proposals=ids, required=["different"]))
        self.assertEqual(missing["error_kind"], "missing_tests")
        self.assertFalse((self.root / "README.md").exists())
        self.pristine()

    def test_formatter_uses_a_private_draft(self):
        source = read_after_open(self.a)
        change = source[MATH].replace("2 * units", "3*units")
        view = save(self.a, get(self.a, "view"), MATH, change)
        result = wait_result(self.a, get(self.a, "format", tree=view["draft"]["tree"], path=MATH))
        self.assertEqual(result["state"], "formatted", result)
        self.assertEqual(result["changed"][0]["before"]["content"], change)
        current = get(self.a, "view")
        self.assertIn("3 * units", read(self.a, MATH)[MATH])
        self.assertNotEqual(current["draft"]["tree"], view["draft"]["tree"])
        self.assertEqual(propose(self.a, current)["selectors"], ["function shop.math.price"])
        reply = call(self.a, "validate", tree=view["draft"]["tree"])
        self.assertEqual(reply["error"]["kind"], "stale_draft")
        # Save against the same tree while the formatter is in flight.
        # Whichever finishes first must make a stale write impossible.
        version = save(self.a, current, MATH, change)
        race = get(self.a, "format", tree=version["draft"]["tree"], path=MATH)
        later = change.replace("3*", "7*")
        saved = call(self.a, "edit", tree=version["draft"]["tree"], path=MATH, content=later)
        done = wait_result(self.a, race)
        if saved["ok"]:
            self.assertEqual(read(self.a, MATH)[MATH], later)
            self.assertEqual(done["error_kind"], "stale_draft")
        else:
            self.assertEqual(saved["error"]["kind"], "stale_draft")
            self.assertEqual(done["state"], "formatted")
            self.assertIn("3 * units", read(self.a, MATH)[MATH])
        self.pristine()

    def test_an_extra_output_cannot_certify_the_previous_input(self):
        source = read_after_open(self.a)
        view = save(self.a, get(self.a, "view"), CART, slowed(source[CART], 900))
        started = get(self.a, "validate", tree=view["draft"]["tree"])
        checking = wait_result(self.a, started, stage="test")
        self.assertEqual(checking["state"], "running", checking.get("error_kind"))
        directory = Path(self.stored(checking)["directory"])
        self.assertTrue(directory.is_absolute() and self.root.parent in directory.parents)
        # Inject the output of a generator into exactly this scratch copy.
        (directory / "work/generated.md").write_text("regenerated\n")
        failed = wait_result(self.a, started)
        self.assertEqual(failed["error_kind"], "inputs_changed")
        self.assertEqual(failed["changed"][0]["path"], "generated.md")
        self.assertEqual(failed["changed"][0]["after"]["content"], "regenerated\n")
        self.assertNotIn("generated.md", get(self.a, "view")["draft"]["files"])
        self.assertFalse((self.root / "generated.md").exists())
        self.assertFalse(directory.exists())
        self.pristine()


def read_after_open(member):
    get(member, "view")
    return read(member, MATH, CART)


if __name__ == "__main__":
    unittest.main()
