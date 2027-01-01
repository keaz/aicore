"""Check exclusive path and declaration coverage, including nested packages."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from client import Coordinator, call
from shop import git_state, shop, workflow
from test_views import get, save, read, MATH
from test_proposals import CART, propose


class PathChanges(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory(prefix="path scope ")
        self.addCleanup(temp.cleanup)
        self.root = shop(Path(temp.name).resolve() / "project")
        self.initial = git_state(self.root)

    def test_conflicts_are_symmetric_including_aliases_and_absences(self):
        with Coordinator(self.root) as owner:
            a, b = owner.join(), owner.join(transport="daemon")
            hold = get(a, "reserve", selectors=["price"])
            for path in [MATH, "src/math.aic", "src/MATH.liy"]:
                refusal = call(b, "reserve", paths=[path, "README.md"])
                self.assertEqual(refusal["error"]["kind"], "path_ownership", refusal)
                self.assertEqual(get(b, "heartbeat")["paths"], [])
            get(a, "release", lease=hold["lease"])
            grant = get(b, "reserve", paths=[MATH, "README.md"])
            response = call(a, "reserve", selectors=["function shop.math.tax", "total"])
            self.assertEqual(response["error"]["kind"], "path_ownership")
            self.assertFalse(get(a, "heartbeat")["locks"])
            self.assertFalse(call(a, "reserve", paths=["readme.md"])["ok"])
            get(b, "release", lease=grant["lease"])
            self.assertEqual(get(a, "reserve", paths=["README.md"])["paths"], ["README.md"])
            self.assertEqual(git_state(self.root), self.initial)

    def test_mixed_exact_content_and_new_destination(self):
        guide = self.root / "guide.md"
        guide.write_bytes(b"original\r\n")
        guide.chmod(0o755)
        with Coordinator(self.root) as owner:
            a, b = owner.join(), owner.join()
            initial = get(a, "view")
            other = get(b, "view")
            blocked = call(a, "move", tree=initial["draft"]["tree"], path="guide.md", to=MATH)
            self.assertEqual(blocked["error"]["kind"], "destination_exists")
            state = get(a, "move", tree=initial["draft"]["tree"], path="guide.md", to="docs/new.md")
            old = read(a, MATH, CART, "liyana.toml")
            state = save(a, state, MATH, old[MATH].replace("2 * units", "3 * units"))
            state = save(a, state, CART, old[CART].replace("total(2), 6", "total(2), 8"))
            state = save(a, state, "liyana.toml", old["liyana.toml"] + 'version = "1.0.0"\n')
            state = save(a, state, "liyana.lock", "# local\n")
            record = propose(a, state)
            self.assertEqual(set(record["selectors"]), {"function shop.math.price",
                                                         "function shop.cart_test.cart_total"})
            self.assertEqual(set(record["paths"]), {"docs/new.md", "guide.md", "liyana.toml", "liyana.lock"})
            affected = {item["path"]: item for item in record["diff"]}
            self.assertIsNone(affected["docs/new.md"]["before"])
            self.assertIsNone(affected["guide.md"]["after"])
            self.assertEqual(affected["docs/new.md"]["after"]["mode"], 0o755)
            self.assertEqual(affected["docs/new.md"]["after"]["content"], "original\r\n")
            competing = save(b, other, "docs/new.md", "also mine\n")
            failure = call(b, "propose", tree=competing["draft"]["tree"])
            self.assertEqual(failure["error"]["kind"], "path_ownership")
            self.assertFalse((self.root / "docs/new.md").exists())
            self.assertEqual(guide.read_bytes(), b"original\r\n")
            self.assertEqual(git_state(self.root), self.initial)

    def test_package_boundary_and_ignored_or_reserved_names(self):
        nested = self.root / "sub"
        nested.mkdir()
        workflow.copy_example(nested)
        with Coordinator(self.root) as owner:
            a = owner.join()
            b = owner.join(package="sub")
            view = get(a, "view")
            self.assertNotIn("sub/src/math.liy", view["draft"]["files"])
            self.assertIn(MATH, get(b, "view")["draft"]["files"])
            for path in ["sub/src/math.liy", "sub/README.md", ".git/config", "src/../README.md",
                         "target/report.txt", "AGENTS.md", "CLAUDE.md", "liyana-team.json",
                         ".aic-sessions/state.json", "plan.json", "new/liyana.toml", "image.png"]:
                self.assertFalse(call(a, "reserve", paths=[path])["ok"], path)
                self.assertFalse(call(a, "edit", path=path, content="not here", tree=view["draft"]["tree"])["ok"], path)
            bad = call(a, "edit", path="binary.txt", content="a\x00b", tree=view["draft"]["tree"])
            self.assertFalse(bad["ok"])
            self.assertEqual(get(a, "view"), view)
            self.assertEqual(git_state(self.root), self.initial)


if __name__ == "__main__":
    unittest.main()
