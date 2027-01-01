"""Run with make check or directly to print one redacted record per scenario."""
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest

from shop import TEAM, shop, state, workflow


class Boundary(unittest.TestCase):
    def test_mode_is_explicit(self):
        for args, code, mode, phase in [
                ([], 1, "managed", "degraded"),
                (["managed"], 1, "managed", "degraded"),
                (["cooperative"], 0, "cooperative", "ready")]:
            proc = subprocess.run([TEAM, "status", *args], capture_output=True, timeout=5)
            self.assertEqual(proc.returncode, code, proc.stderr)
            status = json.loads(proc.stdout)
            self.assertEqual((status["mode"], status["state"]), (mode, phase))
            self.assertEqual(status["ready"], code == 0)
            self.assertFalse(status["isolated"])
        for args in [["unknown"], ["managed", "--isolated"]]:
            self.assertEqual(subprocess.run([TEAM, "status", *args], capture_output=True,
                                            timeout=5).returncode, 2)

    def exercise(self, external):
        with TemporaryDirectory(prefix="team shop ") as temp:
            root = shop(Path(temp))
            original = workflow.sources(root)
            before = state(root)
            owners, review, order = workflow.prepare(root)
            self.assertEqual(order, [["price", "tax"], ["cart"]])
            self.assertEqual(len(set(owners.values())), 3)
            self.assertEqual(state(root), before)
            if external:
                path = root / "src/math.liy"
                changed = original["src/math.liy"].replace(b"2 * units", b"4 * units")
                path.write_bytes(changed)
                (root / "receipt.json").write_text(json.dumps(review["receipt"]))
                reply = workflow.run(root, "session", "apply", "plan.json", "--receipt",
                                     "receipt.json", "--request-id", "outside-edit",
                                     "--now-ms", "60", code=1)
                self.assertEqual(reply["error"]["kind"], "stale_revision")
                self.assertEqual(workflow.sources(root), {**original, "src/math.liy": changed})
            else:
                evidence = workflow.publish(root, original, review)
                self.assertEqual(evidence["passed"], 1)
                self.assertTrue(evidence["restored"])
            after = state(root)
            self.assertEqual(before["git"]["worktrees"], 1)
            self.assertEqual(before["git"], after["git"])
            self.assertEqual(len(after["publications"]), 0 if external else 1)
            if __name__ == "__main__":
                print(json.dumps(dict(outside_edit=external, before=before, after=after)))

    def test_cooperative_stale_receipt(self):
        self.exercise(True)

    def test_cooperative_publish_and_replay(self):
        self.exercise(False)


if __name__ == "__main__":
    unittest.main()
