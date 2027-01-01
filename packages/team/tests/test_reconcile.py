"""Three-way, declaration-aware refresh on disposable shop projects."""
import hashlib
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from client import Coordinator, call
from shop import shop, git_state
from test_views import get, read, save, MATH
from test_proposals import propose
from test_validation import managed


def adopt(host, worker):
    call(worker, "reserve", selectors=["price"])
    preview = host.control("editor.preview")
    assert preview["ok"], preview
    approved = host.control("editor.accept", observed=preview["observed"], choice="incorporate")
    assert approved["ok"], approved


class Reconcile(unittest.TestCase):
    def project(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = shop(Path(temp.name).resolve() / "shop")
        self.math = self.root / MATH
        self.source = self.math.read_text()
        self.price = self.source.replace("2 * units", "3 * units - 2")
        self.tax = self.source.replace("    units\n", "    2 * units - 2\n")
        self.host = Coordinator(self.root, managed=True)
        self.addCleanup(self.host.stop)
        managed(self.host)
        self.a = self.host.join()
        self.view = get(self.a, "view")
        self.git = git_state(self.root)

    def prepare(self, name, content):
        self.draft = save(self.a, self.view, name, content)
        self.item = propose(self.a, self.draft)
        self.args = dict(proposal=self.item["proposal"], tree=self.item["tree"])

    def test_both_orders_preview_accept_and_replay(self):
        for order in [True, False]:
            with self.subTest(price_first=order):
                self.project()
                mine, theirs = (self.price, self.tax) if order else (self.tax, self.price)
                self.prepare(MATH, mine)
                self.math.write_text(theirs)
                adopt(self.host, self.a)
                preview = get(self.a, "reconcile", **self.args)
                self.assertEqual(preview["overlap"], [MATH])
                self.assertEqual(preview["outside"][0]["before"]["content"], self.source)
                self.assertEqual(preview["outside"][0]["after"]["content"], theirs)
                self.assertEqual(preview["diff"][0]["before"]["content"], theirs)
                combined = self.price.replace("    units\n", "    2 * units - 2\n")
                self.assertEqual(preview["diff"][0]["after"]["hash"], hashlib.sha256(combined.encode()).hexdigest())
                self.assertEqual(get(self.a, "reconcile", **self.args), preview)
                self.assertEqual(read(self.a, MATH)[MATH], mine)
                self.assertEqual(call(self.a, "reconcile.accept", token="wrong", **self.args)["error"]["kind"], "stale_review")
                self.assertEqual(get(self.a, "view"), self.draft)
                args = dict(token=preview["token"], **self.args)
                new = get(self.a, "reconcile.accept", **args)
                self.assertEqual(new, get(self.a, "reconcile.accept", **args))
                self.assertEqual(new["previous"], self.item["proposal"])
                self.assertNotEqual(new["proposal"], self.item["proposal"])
                self.assertEqual(new["tree"], preview["tree"])
                self.assertEqual(new["diff"], preview["diff"])
                self.assertEqual(get(self.a, "proposal", proposal=new["previous"]), self.item)
                self.assertEqual(read(self.a, MATH)[MATH], combined)
                self.assertEqual(self.math.read_text(), theirs)
                self.assertEqual(git_state(self.root), self.git)
                self.host.stop()

    def test_conflicts_are_specific_and_leave_draft_and_live_intact(self):
        for reason in ["symbol_conflict", "imports_changed", "destination_occupied", "deleted_or_moved"]:
            with self.subTest(reason=reason):
                self.project()
                if reason == "destination_occupied":
                    self.prepare("new.md", "proposed")
                    (self.root / "new.md").write_text("outside")
                else:
                    self.prepare(MATH, self.price)
                    if reason == "symbol_conflict":
                        self.math.write_text(self.source.replace("2 * units", "4 * units"))
                    elif reason == "imports_changed":
                        self.math.write_text(self.source.replace("module shop.math;", "module shop.math;\nimport std.int;"))
                    else:
                        self.math.rename(self.root / "src/replaced.liy")
                adopt(self.host, self.a)
                result = call(self.a, "reconcile", **self.args)
                self.assertEqual(result["error"]["kind"], reason, result)
                self.assertEqual(result["paths"], self.draft["changed"])
                self.assertEqual(get(self.a, "view"), self.draft)
                self.assertEqual(git_state(self.root), self.git)
                self.host.stop()

    def test_park_then_explicit_resume_or_withdraw(self):
        self.project()
        self.prepare(MATH, self.tax)
        for change in range(4):
            (self.root / "another.md").write_text(str(change))
            adopt(self.host, self.a)
            result = call(self.a, "reconcile", **self.args)
            if change == 0:
                token = result["token"]
            if change == 1:
                self.assertEqual(call(self.a, "reconcile.accept", token=token, **self.args)["error"]["kind"], "stale_review")
            if change < 3:
                self.assertTrue(result["ok"], result)
        self.assertEqual(result["error"]["kind"], "parked")
        self.assertFalse(call(self.a, "proposal.resume", proposal=self.args["proposal"])["ok"])
        self.assertTrue(self.host.control("proposal.resume", proposal=self.args["proposal"])["ok"])
        get(self.a, "reconcile", **self.args)
        self.assertTrue(self.host.control("proposal.withdraw", proposal=self.args["proposal"])["ok"])
        self.assertEqual(call(self.a, "reconcile", **self.args)["error"]["kind"], "withdrawn")
        self.assertEqual(get(self.a, "view"), self.draft)
        self.assertEqual(self.math.read_text(), self.source)


if __name__ == "__main__":
    unittest.main()
