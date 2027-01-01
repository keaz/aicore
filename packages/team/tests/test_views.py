"""Read old and new revisions across real Session 1.2 publication."""
from concurrent.futures import ThreadPoolExecutor
import fcntl
import hashlib
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from client import Coordinator, call
from shop import git_state, shop, workflow


MATH = "src/math.liy"


def get(member, op, **kwargs):
    result = call(member, op, **kwargs)
    if not result.get("ok"):
        raise AssertionError((op, result))
    return result


def save(member, view, name, content):
    return get(member, "edit", tree=view["draft"]["tree"], path=name, content=content)


def read(member, *names):
    return get(member, "read", paths=list(names))["contents"]


def digest(data):
    return hashlib.sha256(data).hexdigest()


class Views(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory(prefix="view project ")
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name).resolve()
        self.root = shop(self.base / "shop")
        self.math = (self.root / MATH).read_text()
        self.state = git_state(self.root)

    def test_private_changes_discard_and_resume(self):
        (self.root / "untracked.md").write_text("draft me")
        (self.root / "plan.json").write_text("private")
        (self.root / ".config.json").write_text("private")
        (self.root / MATH).write_text(self.math + "\n")
        with Coordinator(self.root) as owner:
            a, b = owner.join(), owner.join(transport="daemon")
            x, y = get(a, "view"), get(b, "view")
            self.assertNotEqual(x["id"], y["id"])
            self.assertEqual(x["revision"], y["revision"])
            self.assertEqual(x["draft"], y["draft"])
            self.assertEqual(x["materialized_bytes"], 2 * x["draft"]["bytes"])
            self.assertEqual(read(a, "untracked.md"), {"untracked.md": "draft me"})
            for name in ["plan.json", ".config.json", "../other.txt", ".git/HEAD",
                         "personal", ".liyana-sessions/state.json"]:
                self.assertFalse(call(a, "read", paths=[name])["ok"])
            one = (self.math + "\n").replace("2 * units", "3 * units")
            two = (self.math + "\n").replace("    units\n", "    4 * units\n")
            changed = save(a, x, MATH, one)
            save(b, y, MATH, two)
            self.assertEqual(read(a, MATH)[MATH], one)
            self.assertEqual(read(b, MATH)[MATH], two)
            self.assertEqual(changed["changed"], [MATH])
            for op in ["read", "edit", "discard"]:
                self.assertEqual(call(a, op, tree=x["draft"]["tree"])["error"]["kind"], "stale_draft")
            self.assertEqual((self.root / MATH).read_text(), self.math + "\n")
            self.assertEqual(self.state, git_state(self.root))
            get(a, "leave")
            a = owner.join(resume=a["grant"]["id"])
            self.assertEqual(get(a, "view"), changed)
            self.assertEqual(read(a, MATH)[MATH], one)
            for participant in [a, b]:
                view = get(participant, "view")
                get(participant, "discard", tree=view["draft"]["tree"], id=view["id"])
            self.assertFalse(list(self.base.glob(".team-*")))
        self.assertEqual(self.state, git_state(self.root))

    def test_race_publication_and_refresh(self):
        original = workflow.sources(self.root)
        names = sorted(original)
        with Coordinator(self.root) as owner:
            a, b, c = owner.join(), owner.join(), owner.join()
            x, y, z = get(a, "view"), get(b, "view"), get(c, "view")
            self.assertEqual(read(a, *names), {k: v.decode() for k, v in original.items()})
            saved = save(b, y, "mine.txt", "retained")
            blocked = save(c, z, MATH, self.math.replace("2 *", "5 *"))
            _, plan, _ = workflow.prepare(self.root)
            with ThreadPoolExecutor(max_workers=5) as pool:
                published = pool.submit(workflow.publish, self.root, original, plan)
                reads = [pool.submit(read, a, *names) for _ in range(3)]
                reports = [pool.submit(call, a, "refresh") for _ in range(5)]
                search = pool.submit(get, a, "search", query="2 * units")
                context = pool.submit(call, a, "context", selector="price")
                self.assertTrue(published.result()["restored"])
                for result in reads:
                    self.assertEqual(result.result(), {k: v.decode() for k, v in original.items()})
                self.assertIn(MATH, search.result()["matches"])
                answer = context.result()
                if os.environ.get("TEAM_REQUIRE_ISOLATION"):
                    self.assertEqual(answer["context"]["target"]["name"], "price", answer)
                    self.assertEqual(answer["revision"], x["revision"])
            final = workflow.sources(self.root)
            for event in reports:
                result = event.result()
                if not result["ok"]:
                    self.assertIn(result["error"]["kind"], ["retry_read", "pending_publication"])
                else:
                    self.assertIn([result["after"][n] for n in names],
                                  [[digest(tree[n]) for n in names] for tree in [original, final]])
            for participant in [a, b]:
                preview = get(participant, "refresh")
                self.assertEqual(sorted(preview["updated"]), names)
                for change in preview["diff"]:
                    self.assertEqual(change["before"]["content"].encode(), original[change["path"]])
                    self.assertEqual(change["after"]["content"].encode(), final[change["path"]])
                self.assertFalse(preview["overlap"])
                self.assertFalse(call(participant, "refresh.accept", tree=preview["tree"], revision="old")["ok"])
                self.assertEqual(get(participant, "view"), x if participant == a else saved)
                get(participant, "refresh.accept", tree=preview["tree"], revision=preview["revision"])
                self.assertEqual(read(participant, *names), {k: v.decode() for k, v in final.items()})
            self.assertEqual(read(b, "mine.txt")["mine.txt"], "retained")
            preview = get(c, "refresh")
            self.assertEqual(preview["overlap"], [MATH])
            failed = call(c, "refresh.accept", tree=preview["tree"], revision=preview["revision"])
            self.assertEqual(failed["error"]["kind"], "overlap_requires_review")
            self.assertEqual(get(c, "view"), blocked)
        self.assertEqual(self.state, git_state(self.root))

    def test_guard_and_limits(self):
        with Coordinator(self.root) as owner:
            participant = owner.join()
            with (self.root / ".liyana-sessions/.writer.lock").open("r+") as handle:
                fcntl.flock(handle, fcntl.LOCK_EX)
                result = call(participant, "view")
                self.assertEqual(result["error"]["kind"], "retry_read")
            file = self.root / "unsafe.txt"
            file.symlink_to(self.root / "personal")
            self.assertFalse(call(participant, "view")["ok"])
            file.unlink()
            os.link(self.root / MATH, file)
            self.assertFalse(call(participant, "view")["ok"])
            file.unlink()
            file.write_bytes(b"x" * 1048577)
            self.assertEqual(call(participant, "view")["error"]["kind"], "file_limit")
            self.assertFalse(list(self.base.glob(".team-*")))
            file.unlink()
            view = get(participant, "view")
            for name in ["../name.txt", ".liyana-sessions/state.json", "target/readme.md",
                         "src/.config.json", "/dev/null", "src/MATH.liy", "app.bin"]:
                reply = call(participant, "edit", tree=view["draft"]["tree"], path=name, content="x")
                self.assertFalse(reply["ok"], name)
            self.assertEqual(get(participant, "view"), view)
        self.assertEqual(self.state, git_state(self.root))


if __name__ == "__main__":
    unittest.main()
