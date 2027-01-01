"""Build proposals from whole editor saves, then exercise the real compiler."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from client import Coordinator, call
from shop import git_state, shop, workflow
from test_views import get, read, save, MATH

MAIN = "src/main.liy"
CART = "tests/cart_test.liy"


def propose(member, view, **extra):
    return get(member, "propose", tree=view["draft"]["tree"], **extra)


def compile_pair(root, proposals):
    # Independent Session 1.2 control. No companion publication privileges.
    directory = root / ".git" / "replay"
    directory.mkdir()
    entries = []
    for record in proposals:
        patch = directory / (record["operation_id"] + ".json")
        patch.write_text(json.dumps(record["patch"]))
        entries.append(dict(session_id=record["session"], operation_id=record["operation_id"],
                            patch=str(patch), depends_on=[]))
    plan = directory / "plan.json"
    plan.write_text(json.dumps(dict(protocol_version="1.2", operations=entries)))
    review = workflow.run(root, "session", "plan", str(plan), "--groups")
    if not review["valid"]:
        raise AssertionError(review["conflicts"])
    receipt = directory / "receipt.json"
    receipt.write_text(json.dumps(review["receipt"]))
    workflow.run(root, "session", "apply", str(plan), "--receipt", str(receipt),
                 "--request-id", "control")
    return review


class Proposals(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory(prefix="typed project ")
        self.addCleanup(temp.cleanup)
        self.root = shop(Path(temp.name).resolve() / "project")
        self.initial = git_state(self.root)
        self.math = (self.root / MATH).read_text()

    def test_two_bodies_one_path_and_stable_identity(self):
        for reverse in [False, True]:
            if reverse:
                self.root = shop(self.root.parent / "reverse")
                self.initial = git_state(self.root)
            with self.subTest(reverse=reverse), Coordinator(self.root) as owner:
                a, b = owner.join(), owner.join(transport="daemon")
                x, y = get(a, "view"), get(b, "view")
                price = self.math.replace("2 * units", "3 * units")
                tax = self.math.replace("    units\n", "    2 * units\n")
                requests = [(a, save(a, x, MATH, tax if reverse else price)),
                            (b, save(b, y, MATH, price if reverse else tax))]
                one, two = [propose(member, view) for member, view in requests]
                self.assertEqual([one["selectors"][0], two["selectors"][0]],
                                 ["function shop.math." + s for s in (["tax", "price"] if reverse else ["price", "tax"])])
                self.assertNotEqual(one["operation_id"], two["operation_id"])
                self.assertEqual(propose(*requests[0]), one)
                self.assertEqual(one["patch"]["operations"][0]["kind"], "replace_function_body")
                self.assertFalse(call(b, "proposal", proposal=one["proposal"])["ok"])
                edited = tax.replace("2 *", "4 *") if reverse else price.replace("3 *", "4 *")
                # Save again after submission. The previous immutable operation
                # must survive even when the later edit crosses ownership.
                saved = save(a, requests[0][1], MATH, edited)
                new = call(a, "propose", tree=saved["draft"]["tree"])
                if reverse:
                    self.assertFalse(new["ok"])
                else:
                    self.assertNotEqual(new["operation_id"], one["operation_id"])
                self.assertEqual(get(a, "proposal", proposal=one["proposal"]), one)
                self.assertEqual(self.math, (self.root / MATH).read_text())
                self.assertEqual(git_state(self.root), self.initial)
                review = compile_pair(self.root, [one, two])
                self.assertTrue(review["impact"]["complete"])
                self.assertEqual((self.root / MATH).read_text(), price.replace("    units\n", "    2 * units\n"))
                self.assertEqual(git_state(self.root), self.initial)

    def test_signatures_tests_and_incomplete_index(self):
        with Coordinator(self.root) as owner:
            a, b = owner.join(), owner.join()
            start = get(a, "view")
            prior = get(a, "reserve", selectors=["price"])["locks"]
            change = self.math.replace("price(units: Int)", "price(units: Int, rate: Int)").replace(
                "2 * units", "rate * units")
            view = save(a, start, MATH, change)
            failure = call(a, "propose", tree=view["draft"]["tree"])
            self.assertEqual(failure["error"]["kind"], "compiler_semantics")
            self.assertEqual(get(a, "heartbeat")["locks"], prior)
            main = read(a, MAIN)[MAIN].replace("price(units)", "price(units, 3)")
            view = save(a, view, MAIN, main)
            test = read(a, CART)[CART].replace("total(2), 6", "total(2), 8")
            view = save(a, view, CART, test)
            record = propose(a, view)
            self.assertIn("replace_item", [op["kind"] for op in record["patch"]["operations"]])
            self.assertEqual(set(record["selectors"]), {"function shop.math.price",
                             "function shop.cart_test.cart_total", "function shop.main.total"})
            self.assertEqual(len(record["diff"]), 3)
            self.assertEqual({d["path"]: d["after"]["content"] for d in record["diff"]},
                             {MAIN: main, MATH: change, CART: test})
            competing = save(b, get(b, "view"), MATH, self.math.replace("2 * units", "9 * units"))
            refusal = call(b, "propose", tree=competing["draft"]["tree"])
            self.assertEqual(refusal["blockers"][0]["kind"], "lock_ownership")
            self.assertEqual(read(b, MATH)[MATH], self.math.replace("2 * units", "9 * units"))
            grants = get(a, "heartbeat")["locks"]
            broken = save(a, view, "src/invalid.liy", "module x;\nfn ???")
            result = call(a, "propose", tree=broken["draft"]["tree"])
            self.assertEqual(result["error"]["kind"], "incomplete_index")
            self.assertEqual(grants, get(a, "heartbeat")["locks"])
            self.assertFalse((self.root / "src/invalid.liy").exists())
            self.assertEqual(git_state(self.root), self.initial)

    def test_method_import_add_remove_and_explicit_file_review(self):
        base = self.math + """
pub struct Cost { amount: Int }

impl Cost {
    pub fn fee(self) -> Int {
        self.amount
    }
}

pub fn unused() -> Int {
    0
}
"""
        (self.root / MATH).write_text(base)
        with Coordinator(self.root) as owner:
            a, b = owner.join(), owner.join()
            start = get(a, "view")
            method = save(a, start, MATH, base.replace("self.amount", "self.amount + 1"))
            result = propose(a, method)
            self.assertEqual(result["selectors"], ["function shop.math.Cost::fee"])
            competing = call(b, "reserve", selectors=["impl shop.math.Cost"])
            self.assertEqual(competing["error"]["kind"], "enclosing_declaration")
            view = method
            for content, kind in [
                (base.replace("module shop.math;", "module shop.math;\n\nimport std.vec;"), "add_import"),
                (base + "\npub fn sale() -> Int {\n    1\n}\n", "add_item"),
                (base[:base.index("\npub fn unused()")], "remove_item"),
            ]:
                view = save(a, view, MATH, content)
                record = propose(a, view)
                self.assertEqual(record["patch"]["operations"][0]["kind"], kind)
                self.assertEqual(record["diff"][0]["after"]["content"], content)
            formatted = save(a, view, MATH, "// preserve comment\n" + base)
            result = call(a, "propose", tree=formatted["draft"]["tree"])
            self.assertEqual(result["error"]["kind"], "file_review_required")
            reviewed = propose(a, formatted, files=[MATH])
            self.assertEqual(reviewed["files"], [MATH])
            self.assertEqual(reviewed["patch"]["operations"], [])
            self.assertEqual(read(a, MATH)[MATH], "// preserve comment\n" + base)
            self.assertEqual((self.root / MATH).read_text(), base)
            self.assertEqual(git_state(self.root), self.initial)


if __name__ == "__main__":
    unittest.main()
