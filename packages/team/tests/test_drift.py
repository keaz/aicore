"""Outside changes with no file watcher and an explicit editor handoff."""
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import time
import unittest

from client import Coordinator, call
from shop import git, git_state, shop
from test_views import get, read, save, MATH
from test_proposals import propose
from test_validation import managed


class OutsideEdits(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory(prefix="external edits ")
        self.addCleanup(tmp.cleanup)
        self.root = shop(Path(tmp.name).resolve() / "project")
        self.server = Coordinator(self.root, managed=True)
        self.addCleanup(self.server.stop)
        managed(self.server)
        self.a = self.server.join()
        self.opened = get(self.a, "view")
        self.math = self.root / MATH
        self.original = self.math.read_text()

    def accept(self, preview, **args):
        result = self.server.control("editor.accept", observed=preview["observed"], **args)
        self.assertTrue(result["ok"], result)
        return result

    def test_same_size_edit_between_review_and_use(self):
        initial = git_state(self.root)
        mine = self.original.replace("    units\n", "    2 * units\n")
        saved = save(self.a, self.opened, MATH, mine)
        proposal = propose(self.a, saved)
        stamp = self.math.stat()
        other = self.original.replace("2 *", "4 *")
        self.math.write_text(other)
        os.utime(self.math, ns=(stamp.st_atime_ns, stamp.st_mtime_ns))
        self.assertEqual(self.math.stat().st_size, stamp.st_size)
        refusal = call(self.a, "validate", proposals=[proposal["proposal"]])
        self.assertIn(refusal["error"]["kind"], ["outside_edit", "not_ready"])
        self.assertFalse(get(self.a, "status")["ready"])
        self.assertFalse(self.server.control("resume")["ok"])
        self.assertFalse(self.server.control("pause")["ok"])
        self.assertEqual(read(self.a, MATH)[MATH], mine)
        report = self.server.control("editor.preview")
        self.assertEqual(report["changes"][0]["paths"], [MATH])
        self.assertFalse(report["changes"][0]["git_changed"])
        diff = report["changes"][0]["diff"][0]
        self.assertEqual(diff["before"]["content"], self.original)
        self.assertEqual(diff["after"]["content"], other)
        self.assertEqual(self.accept(report, choice="preserve")["state"], "paused")
        (self.root / "future.md").write_text("outside")
        stale = self.server.control("editor.accept", observed=report["observed"], choice="incorporate")
        self.assertEqual(stale["error"]["kind"], "stale_revision")
        report = self.server.control("editor.preview")
        self.assertEqual(set(report["changes"][0]["paths"]), {MATH, "future.md"})
        self.accept(report, choice="withdraw", proposal=proposal["proposal"])
        self.assertEqual(get(self.a, "view"), saved)
        self.assertFalse(call(self.a, "validate", proposals=[proposal["proposal"]])["ok"])
        self.assertEqual(get(self.a, "refresh")["overlap"], [MATH])
        self.assertEqual(self.math.read_text(), other)
        self.assertEqual(git_state(self.root), initial)

    def test_editor_handoff_and_periodic_checks(self):
        hold = get(self.a, "reserve", paths=["next.md"])
        self.assertEqual(self.server.control("editor.begin")["error"]["kind"], "busy")
        get(self.a, "release", lease=hold["lease"])
        self.assertEqual(self.server.control("editor.begin")["state"], "paused")
        self.assertFalse(call(self.a, "reserve", selectors=["price"])["ok"])
        (self.root / "next.md").write_text("outside")
        manifest = self.root / "liyana.toml"
        manifest.write_text(manifest.read_text() + 'version = "1.1.0"\n')
        self.math.chmod(0o755)
        report = self.server.control("editor.preview")
        self.assertEqual(set(report["changes"][0]["paths"]), {"liyana.toml", "next.md", MATH})
        self.accept(report, choice="incorporate")
        refresh = get(self.a, "refresh")
        refreshed = get(self.a, "refresh.accept", tree=refresh["tree"], revision=refresh["revision"])
        self.assertNotEqual(refreshed["revision"], self.opened["revision"])
        self.assertEqual(read(self.a, "next.md")["next.md"], "outside")
        self.assertEqual(refreshed["draft"]["modes"][MATH], 0o755)
        (self.root / "next.md").unlink()
        deadline = time.monotonic() + 15
        while self.server.control("status")["state"] == "ready" and time.monotonic() < deadline:
            time.sleep(0.25)
        self.assertEqual(self.server.control("status")["reason"], "outside_edit")
        current = self.server.control("editor.preview")
        self.assertIsNone(current["changes"][0]["diff"][0]["after"])

    def test_staged_entry_branch_and_head_change_without_source_change(self):
        for step in ["index", "head", "branch"]:
            if step == "index":
                git(self.root, "add", "notes")
            elif step == "head":
                git(self.root, "-c", "user.name=Editor", "-c", "user.email=user@example.invalid",
                    "commit", "-qm", "edits from user")
            else:
                git(self.root, "checkout", "-qb", "user-choice")
            expected = git_state(self.root)
            self.assertFalse(call(self.a, "reserve", selectors=["price"])["ok"])
            report = self.server.control("editor.preview")
            self.assertTrue(report["changes"][0]["git_changed"])
            self.assertEqual(report["changes"][0]["paths"], [])
            self.accept(report, choice="incorporate")
            self.assertEqual(expected, git_state(self.root))
            self.assertEqual(read(self.a, MATH)[MATH], self.original)


if __name__ == "__main__":
    unittest.main()
