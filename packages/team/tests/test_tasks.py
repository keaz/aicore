"""Four authors prepare the existing shop, including the test and caller."""
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from client import Coordinator, call
from shop import git_state, shop, workflow
from test_views import get, read, save, MATH
from test_proposals import propose, CART, MAIN
from test_validation import managed, wait_result


def assignment(member, task, selector, *parents):
    return dict(task=task, owner=member["grant"]["id"], selectors=["function shop." + selector],
                depends_on=list(parents))


class Schedule(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = shop(Path(temp.name).resolve() / "project")
        self.before = git_state(self.root), workflow.sources(self.root)
        self.host = Coordinator(self.root, managed=True)
        self.addCleanup(self.host.stop)
        managed(self.host)
        self.a, self.b = self.host.join(), self.host.join(transport="daemon")
        self.revision = get(self.a, "tasks")["revision"]
        self.price = assignment(self.a, "price", "math.price")
        self.tax = assignment(self.b, "tax", "math.tax")

    def assign(self, tasks, previous="", required=("cart_total",)):
        return self.host.control("schedule", tasks=tasks, participant=self.a["grant"]["id"],
                                 previous=previous, revision=self.revision, required=list(required))

    def test_cycles_overlap_reassignment_and_withdrawal(self):
        cycle = [dict(self.price, depends_on=["tax"]), dict(self.tax, depends_on=["price"])]
        self.assertEqual(self.assign(cycle)["error"]["kind"], "dependency_cycle")
        missing = self.assign(cycle[:1])
        self.assertEqual(missing["error"]["kind"], "missing_dependency")
        self.assertFalse(call(self.b, "schedule", tasks=[])["ok"])
        board = self.assign([self.price, dict(self.tax, selectors=self.price["selectors"])])
        self.assertTrue(board["ok"], board)
        self.assertEqual(get(self.a, "heartbeat")["lease_state"], "unreserved")
        task = dict(task="price", schedule=board["schedule"])
        self.assertEqual(call(self.b, "task.start", **task)["error"]["kind"], "different_assignment")
        started = get(self.a, "task.start", **task)
        self.assertEqual(started["tasks"][1]["reason"], "overlapping_target")
        self.assertEqual(started, get(self.a, "task.start", **task))
        draft = save(self.a, get(self.a, "view"), "README.md", "keep my work\n")
        changed = self.assign([dict(self.price, owner=self.b["grant"]["id"])], board["schedule"])
        self.assertTrue(changed["ok"], changed)
        self.assertEqual(call(self.a, "task.start", **task)["error"]["kind"], "stale_schedule")
        get(self.b, "task.start", task="price", schedule=changed["schedule"])
        self.assertEqual(self.assign([], board["schedule"])["error"]["kind"], "stale_schedule")
        self.assertEqual(self.assign([], changed["schedule"])["tasks"], [])
        self.assertEqual(get(self.a, "view")["draft"], draft["draft"])
        self.assertEqual(get(self.b, "heartbeat")["lease_state"], "reassigned")

    def test_combined_regression_and_correction(self):
        c, d = self.host.join(), self.host.join()
        tasks = [self.price, self.tax, assignment(c, "total", "main.total", "tax", "price"),
                 assignment(d, "test", "cart_test.cart_total", "total")]
        board = self.assign(tasks)
        self.assertTrue(board["ok"], board)
        self.assertEqual(self.assign(tasks[::-1]), board)
        key = board["schedule"]
        self.assertEqual(call(c, "task.start", task="total", schedule=key)["error"]["kind"], "needs_tax")
        workers = [self.a, self.b, c, d]
        views = [get(m, "view") for m in workers]
        source = read(c, MATH, MAIN, CART)
        edits = [(MATH, source[MATH].replace("2 * units", "3 * units - 2")),
                 (MATH, source[MATH].replace("    units\n", "    2 * units - 2\n")),
                 (MAIN, source[MAIN].replace("+ tax(units)", "+ tax(units) + units - 2")),
                 (CART, source[CART].replace("total(2), 6", "total(2) + total(3), 15"))]
        def start(i):
            return get(workers[i], "task.start", task=tasks[i]["task"], schedule=key)
        with ThreadPoolExecutor(max_workers=2) as pool:
            list(pool.map(start, [0, 1]))
        self.assertEqual([t["state"] for t in get(c, "tasks")["tasks"]], ["working", "working", "waiting", "waiting"])
        def submit(i, previous=None):
            task = tasks[i]["task"]
            current = next(t for t in get(workers[i], "tasks")["tasks"] if t["task"] == task)
            item = propose(workers[i], views[i], depends_on=current["inputs"], **({"previous": previous} if previous else {}))
            return get(workers[i], "task.submit", task=task, schedule=key, proposal=item["proposal"])
        runs = []
        for i, person in enumerate(workers):
            if i > 1:
                start(i)
            views[i] = save(person, views[i], *edits[i])
            runs.append(get(person, "validate", tree=views[i]["draft"]["tree"], required=["cart_total"]))
            progress = submit(i)
            if i == 1:
                denied = call(person, "validate", proposals=progress["proposals"])
                self.assertEqual(denied["error"]["kind"], "incomplete_schedule")
        for person, run in zip(workers, runs):
            result = wait_result(person, run)
            self.assertEqual(result["state"], "passed", result)
        self.assertEqual([t["state"] for t in progress["tasks"]], ["finished"] * 4)
        reviewer = self.host.join(role="integrator")
        job = wait_result(reviewer, get(reviewer, "validate", proposals=progress["proposals"]))
        self.assertEqual(job["required"], ["cart_total"])
        self.assertEqual(job["error_kind"], "test_failed", job)
        views[3] = save(d, views[3], CART, edits[3][1].replace("3), 15", "3), 18"))
        corrected = submit(3, progress["proposals"][-1])
        rerun = wait_result(reviewer, get(reviewer, "validate", proposals=corrected["proposals"]))
        self.assertEqual(rerun["state"], "passed", rerun)
        self.assertNotEqual(rerun["tree"], job["tree"])
        directory = self.root / ".git/liyana-team/candidates" / rerun["candidate"]
        record = json.loads((directory / "candidate.json").read_text())
        self.assertTrue(record["suggestions"]["groups"])
        self.assertIn("inferred_callers", record["risk"]["uncertainty"])
        self.assertEqual(record["schedule"], key)
        self.assertEqual(get(reviewer, "impact", run=rerun["run"])["risk"], record["risk"])
        get(self.a, "release", lease=get(self.a, "heartbeat")["lease"])
        self.assertFalse(call(reviewer, "impact", run=rerun["run"])["ok"])
        self.assertEqual(self.before, (git_state(self.root), workflow.sources(self.root)))

    def test_signature_and_coverage_notes(self):
        view = get(self.a, "view")
        data = read(self.a, MATH, MAIN)
        view = save(self.a, view, MATH, data[MATH].replace("price(units: Int)", "price(units: Int, rate: Int)")
                    .replace("2 * units", "rate * units"))
        view = save(self.a, view, MAIN, data[MAIN].replace("price(units)", "price(units, 2)"))
        item = propose(self.a, view)
        job = get(self.a, "validate", proposals=[item["proposal"]], required=["unwritten"])
        impact = get(self.a, "impact", run=job["run"])
        self.assertIn("shop.math.price signature_changed", impact["risk"]["reasons"])
        self.assertEqual(wait_result(self.a, job)["error_kind"], "missing_tests")
        self.assertNotIn(str(self.root), str(impact))


if __name__ == "__main__":
    unittest.main()
