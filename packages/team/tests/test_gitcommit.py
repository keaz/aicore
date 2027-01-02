"""Use real local Git repositories. No remotes, live credentials, or push."""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import threading
import unittest

from client import call
from shop import git, git_state
from test_publication import Project, settled
from test_reconcile import adopt
from test_views import get, MATH


class GitProject(Project):
    options = dict(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", GIT_TERMINAL_PROMPT="0")

    def setUp(self):
        super().setUp()
        git(self.root, "config", "user.name", "Local Test")
        git(self.root, "config", "user.email", "local@example.invalid")
        git(self.root, "config", "commit.gpgSign", "false")
        self.actor = self.host.join(role="git")
        self.args = dict(publication="files", subject="Publish the reviewed cart")

    def reviewed(self, *args, **kwargs):
        result = self.publish(self.approve(self.prepare(*args, **kwargs)), "files")
        self.assertEqual(result["state"], "published", result)
        return result

    def permission(self):
        plan = get(self.actor, "git.review", **self.args)
        decision = get(self.reviewer, "git.approve", review=plan["review"], **self.args)
        return plan, decision["approval"]

    def request(self, key, approval):
        get(self.actor, "commit", request=key, approval=approval)
        return settled(self.actor, key)


class GitCommit(GitProject):
    def test_same_file_separate_hunks_commit_race_and_lost_acknowledgement(self):
        # The staged deletion, two unrelated edits to a published file,
        # another partly staged file and a binary untracked file all survive.
        (self.root / "earlier.txt").write_text("earlier\n")
        git(self.root, "add", "--", "earlier.txt")
        git(self.root, "-c", "user.name=Local", "-c", "user.email=test@example.invalid",
            "commit", "-qm", "Add unrelated file", "--only", "--", "earlier.txt")
        (self.root / "earlier.txt").unlink()
        git(self.root, "add", "-u", "--", "earlier.txt")
        staged = self.original + "\n// staged tail\n"
        local = staged + "// unsaved tail\n"
        (self.root / MATH).write_text(staged)
        git(self.root, "add", "--", MATH)
        (self.root / MATH).write_text(local)
        adopt(self.host, self.a)
        before = git_state(self.root)
        head = before["head"]
        self.reviewed(body=local.replace("2 * units", "3 * units - 2"), extra={"README.md": "accepted\n"})
        self.assertEqual(git_state(self.root), before)
        plan, approval = self.permission()
        self.assertEqual(plan["paths"], ["README.md", MATH])
        self.assertEqual(plan["head"], head)
        self.assertNotIn("tail", plan["diff"])
        self.assertIn("earlier.txt", plan["status"]["staged"])
        self.assertIn("personal", plan["status"]["untracked"])
        self.assertEqual(git_state(self.root), before)
        self.assertFalse(call(self.a, "git.approve", review=plan["review"], **self.args)["ok"])
        for unauthorized in (self.a, self.writer, self.reviewer):
            self.assertFalse(call(unauthorized, "commit", request="bad", approval=approval)["ok"])
        for method in ("stage", "reset", "stash", "push", "switch", "clean", "update-ref"):
            self.assertFalse(call(self.a, method)["ok"])
        other = self.host.join(role="git")
        barrier = threading.Barrier(2)
        def commit(pair):
            writer, key = pair
            barrier.wait(10)
            get(writer, "commit", request=key, approval=approval)
            return settled(writer, key)
        with ThreadPoolExecutor(max_workers=2) as pool:
            results = list(pool.map(commit, [(self.actor, "one"), (other, "two")]))
        self.assertEqual(sorted(r["state"] for r in results), ["committed", "rejected"], results)
        saved = next(r for r in results if r["state"] == "committed")
        self.assertEqual(saved["git_tree"], plan["git_tree"])
        self.assertEqual(git(self.root, "rev-parse", "HEAD").decode().strip(), saved["commit"])
        self.assertEqual(git(self.root, "rev-parse", "HEAD^").decode().strip(), head)
        self.assertEqual(git(self.root, "rev-parse", "HEAD^{tree}").decode().strip(), plan["git_tree"])
        self.assertEqual(git(self.root, "show", "HEAD:" + MATH).decode(), self.price)
        self.assertEqual(git(self.root, "show", ":" + MATH).decode(), self.price + "\n// staged tail\n")
        self.assertEqual((self.root / MATH).read_text(), self.price + "\n// staged tail\n// unsaved tail\n")
        self.assertEqual(git(self.root, "show", "HEAD:earlier.txt"), b"earlier\n")
        self.assertFalse((self.root / "earlier.txt").exists())
        self.assertEqual(git(self.root, "show", ":notes"), b"base\nstaged\n")
        self.assertEqual((self.root / "notes").read_bytes().hex(), before["notes"])
        self.assertEqual((self.root / "personal").read_bytes().hex(), before["untracked"])
        self.assertEqual(git(self.root, "remote"), b"")
        self.host.stop()
        self.connect()
        actor = self.host.join(role="git")
        replay = get(actor, "commit", request=saved["request"], approval=approval)
        self.assertEqual(replay, saved)
        self.assertEqual(git(self.root, "rev-parse", "HEAD^").decode().strip(), head)

    def test_overlap_requires_manual_handoff(self):
        mine = self.original.replace("2 * units", "4 * units - 4")
        (self.root / MATH).write_text(mine)
        git(self.root, "add", "--", MATH)
        adopt(self.host, self.a)
        self.reviewed()
        before = git_state(self.root)
        response = call(self.actor, "git.review", **self.args)
        self.assertEqual(response["error"], dict(kind="cannot_separate_head", recovery="manual_handoff"))
        self.assertEqual(git_state(self.root), before)
        self.assertEqual((self.root / MATH).read_text(), self.price)

    def test_tracked_move_deletion_and_mode(self):
        (self.root / "old.md").write_text("keep\n")
        (self.root / "retire.md").write_text("remove\n")
        (self.root / "old.md").chmod(0o755)
        git(self.root, "add", "--", "old.md", "retire.md")
        git(self.root, "commit", "-qm", "Add move fixtures", "--only", "--", "old.md", "retire.md")
        adopt(self.host, self.a)
        view = get(self.a, "view")
        view = get(self.a, "move", tree=view["draft"]["tree"], path="old.md", to="new name.md")
        get(self.a, "remove", tree=view["draft"]["tree"], path="retire.md")
        self.reviewed(body="")
        review, approval = self.permission()
        self.assertEqual(set(review["paths"]), {"old.md", "retire.md", "new name.md"})
        outcome = self.request("paths", approval)
        self.assertEqual(outcome["state"], "committed", outcome)
        self.assertEqual(git(self.root, "show", "HEAD:new name.md"), b"keep\n")
        self.assertTrue(git(self.root, "ls-tree", "HEAD", "--", "new name.md").startswith(b"100755 "))
        self.assertEqual(git(self.root, "ls-tree", "HEAD", "--", "old.md", "retire.md"), b"")
        self.assertEqual(git(self.root, "diff", "--cached", "--name-only"), b"notes\n")

    def test_detach_after_approval_preserves_head_index_and_files(self):
        self.reviewed()
        plan, approval = self.permission()
        git(self.root, "switch", "--quiet", "--detach", "HEAD")
        index = self.root / ".git/index"
        before = index.read_bytes()
        refused = call(self.actor, "git.review", **self.args)
        self.assertIn(refused["error"]["kind"], {"detached_head", "not_ready"})
        reply = call(self.actor, "commit", request="detached", approval=approval)
        if reply["ok"]:
            result = settled(self.actor, "detached")
            self.assertEqual(result["state"], "rejected")
            self.assertIn(result["reason"], {"outside_edit", "detached_head", "not_ready"})
        else:
            self.assertIn(reply["error"]["kind"], {"outside_edit", "not_ready", "detached_head"})
        # Whether the queue or the periodic scan ran first, the operator
        # must be able to tell a detached HEAD from a missing Git binary.
        preview = self.host.control("editor.preview")
        self.assertEqual(preview["error"]["kind"], "detached_head", preview)
        self.assertEqual(git(self.root, "rev-parse", "HEAD").decode().strip(), plan["head"])
        self.assertEqual(git(self.root, "rev-parse", plan["branch"]).decode().strip(), plan["head"])
        self.assertEqual(index.read_bytes(), before)
        self.assertEqual((self.root / MATH).read_text(), self.price)
        self.assertFalse((self.root / ".git/index.lock").exists())
        self.assertFalse((self.store / "pending.json").exists())

    def test_locks_hooks_signing_and_outside_work_refuse_without_commit(self):
        self.reviewed()
        plan, approval = self.permission()
        self.assertFalse(call(self.reviewer, "git.approve", review=plan["review"], publication="files", subject="Altered")["ok"])
        before = git_state(self.root)
        folder = self.root / ".git"
        for name, why in (("index.lock", "index_busy"), ("MERGE_HEAD", "git_operation_in_progress"),
                          ("rebase-apply", "git_operation_in_progress")):
            blocked = folder / name
            blocked.write_text("unrelated activity\n")
            self.assertEqual(call(self.actor, "git.review", **self.args)["error"]["kind"], why)
            self.assertEqual(blocked.read_text(), "unrelated activity\n")
            blocked.unlink()
            self.assertEqual(git_state(self.root), before)
        hook = folder / "hooks/pre-commit"
        hook.parent.mkdir(exist_ok=True)
        hook.write_text("#!/bin/sh\nexit 1\n")
        hook.chmod(0o700)
        refused = self.request("hook", approval)
        self.assertEqual(refused["reason"], "pre_commit_failed", refused)
        self.assertEqual(git_state(self.root), before)
        hook.write_text("#!/bin/sh\ngit add -- notes\n")
        rejected = self.request("edit", approval)
        self.assertEqual(rejected["reason"], "hook_changed_tree")
        hook.unlink()
        self.assertEqual(git_state(self.root), before)
        git(self.root, "config", "commit.gpgSign", "true")
        git(self.root, "config", "gpg.program", "/usr/bin/false")
        signed, required = self.permission()
        self.assertTrue(signed["sign"])
        self.assertEqual(self.request("sign", required)["reason"], "signing_failed")
        self.assertEqual(git_state(self.root), before)
        (self.root / "personal").write_bytes(b"more work")
        self.assertEqual(self.request("changed", required)["reason"], "stale_git_approval")
        self.assertEqual(git_state(self.root)["index"], before["index"])
        self.assertFalse((folder / "index.lock").exists())
        self.assertEqual(git(self.root, "rev-parse", "HEAD").decode().strip(), before["head"])


if __name__ == "__main__":
    unittest.main()
