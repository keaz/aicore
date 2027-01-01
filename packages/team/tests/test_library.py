"""Keep changed toolchain files outside approvals and pending installations."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import unittest

from client import call
from shop import REPO, TEAM, git_state
from test_publication import Project
from test_validation import wait_result, slowed
from test_views import MATH, get, save
from test_proposals import CART


class Library(Project):
    def connect(self):
        lib = self.parent / "matching modules"
        shutil.copytree(os.environ.get("LIYANA_STD_ROOT") or REPO / "std", lib)
        self.module = lib / "io.liy"
        self.old = self.module.read_bytes() + b"\n// edition A\n"
        self.module.write_bytes(self.old)
        self.options = {"LIYANA_STD_ROOT": str(lib)}
        super().connect()

    def replace(self):
        stat = self.module.stat()
        self.module.write_bytes(self.old.replace(b"edition A", b"edition B"))
        os.utime(self.module, ns=(stat.st_atime_ns, stat.st_mtime_ns))
        self.assertEqual(self.module.stat().st_size, stat.st_size)

    def test_new_library_invalidates_approval_and_enrollment(self):
        review = self.prepare()
        approval = self.approve(review)
        status = self.host.control("inspect")
        self.assertEqual(len(status["library"]), 64)
        self.assertEqual(status["library"], review["library"])
        self.assertEqual(status["library"], review["validation"]["library"])
        self.replace()
        self.assertEqual(self.host.control("inspect")["reason"], "stdlib_changed")
        self.assertEqual(self.host.control("enroll", role="worker")["error"]["kind"], "stdlib_changed")
        self.assertEqual(call(self.reviewer, "review", run=review["run"])["error"]["kind"], "stdlib_changed")
        blocked = self.publish(approval)
        self.assertEqual((blocked["state"], blocked["reason"]), ("rejected", "stdlib_changed"))
        self.assertFalse((self.store / "pending.json").exists())
        self.assertEqual((self.root / MATH).read_text(), self.original)
        self.assertEqual(git_state(self.root), self.initial)
        self.host.stop()
        cmd = [TEAM, "doctor", self.root, "--cooperative", "--json"]
        result = subprocess.run(cmd, env={**os.environ, **self.options, "LIYANA_TEAM_CATALOG": status["catalog"]},
                                timeout=60, capture_output=True, text=True)
        self.assertEqual(result.returncode, 1)
        after = json.loads(result.stdout)
        self.assertEqual(after["check"]["reason"], "stale_catalog")
        self.assertNotEqual(after["library"], status["library"])
        self.assertEqual(after["build"], status["build"])

    def test_replacement_while_testing_cannot_certify_the_old_inputs(self):
        view = get(self.a, "view")
        view = save(self.a, view, CART, slowed((self.root / CART).read_text(), 2500))
        check = get(self.a, "validate", tree=view["draft"]["tree"], required=["cart_total"])
        testing = wait_result(self.a, check, stage="test")
        self.assertEqual(testing["state"], "running")
        self.replace()
        result = wait_result(self.a, testing)
        self.assertEqual((result["state"], result["error_kind"]), ("failed", "stdlib_changed"))
        self.assertTrue(result["cleaned"])
        self.assertEqual(git_state(self.root), self.initial)


if __name__ == "__main__":
    unittest.main()
