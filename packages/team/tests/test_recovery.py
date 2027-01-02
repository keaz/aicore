"""Kill real coordinator processes at durable boundaries in a test-only build."""
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
from tempfile import TemporaryDirectory
import unittest

import client
from client import Coordinator
from shop import git, git_state, REPO
from test_gitcommit import GitProject
from test_validation import managed
from test_views import get, MATH


def setUpModule():
    # Compile a private copy. The production executable has no crash
    # argument, environment variable or failure injection interface.
    tmp = TemporaryDirectory()
    unittest.addModuleCleanup(tmp.cleanup)
    source = REPO / "packages/team"
    # Exercise both sides of Make's dependency rule with spaces in the
    # checkout, compiler name and output path, even on a short CI path.
    project = Path(tmp.name).resolve() / "team recovery"
    project.mkdir()
    for name in ("Makefile", "liyana.toml"):
        shutil.copy(source / name, project)
    shutil.copytree(source / "src", project / "src")
    (project / "native").mkdir()
    native = project / "native/host.c"
    native.write_text((source / "native/host.c").read_text() + """
int64_t stop_test_process(PATH_ARG) {
    READ_PATH(name, 0);
    const char *target = getenv("FIXTURE_BOUNDARY");
    if (target && !strcmp(target, name)) raise(SIGKILL);
    return 0;
}
""")
    ledger = project / "src/ledger.liy"
    anchor = "    Ok(next)"
    text = ledger.read_text()
    assert text.count(anchor) == 1
    text = text.replace(anchor, "    let _ = unsafe { stop_test_process(step) };\n" + anchor)
    for anchor, injected in [
        ("    history_event(server,", '    let _ = unsafe { stop_test_process(text(entry, "state")) };\n'),
        ("    save_record(queue_path(server), entries(items))", None),
        ("    fs.delete(journal_path(server)).unwrap_or(false) && fs.sync_dir(server.store).unwrap_or(false)", None),
    ]:
        assert text.count(anchor) == 1
        if injected:
            text = text.replace(anchor, injected + anchor)
        else:
            condition = 'items.len > 0' if "queue_path" in anchor else 'true'
            point = 'queued' if "queue_path" in anchor else 'cleared'
            text = text.replace(anchor, f'    let done = {anchor.strip()};\n'
                                       f'    if done && {condition} {{ let _ = unsafe {{ stop_test_process("{point}") }}; }};\n'
                                       '    done')
    ledger.write_text(text + '\nextern "C" fn stop_test_process(step: String) -> Int effects { fs };\n')
    compiler = project / "test compiler"
    compiler.symlink_to(Path(os.environ["LIYANA"]).resolve(strict=True))
    team = project / "test team"
    subprocess.run(["make", "-C", project, "LIYANA=" + str(compiler), "BIN=" + str(team)],
                   stdout=subprocess.DEVNULL, timeout=240, check=True)
    if not team.is_file():
        raise AssertionError("Make did not create the requested recovery executable")
    unittest.addModuleCleanup(setattr, client, "TEAM", client.TEAM)
    client.TEAM = str(team)


class Crash(GitProject):
    def setUp(self):
        self.options = {**GitProject.options, "FIXTURE_BOUNDARY": self.boundary}
        super().setUp()

    def restart(self, point=None):
        self.assertEqual(self.host.proc.wait(90), -signal.SIGKILL)
        prior = self.host.endpoint["control"]
        self.assertTrue((self.store / "pending.json").is_file())
        self.host.stop()
        opts = dict(GitProject.options)
        if point:
            opts["FIXTURE_BOUNDARY"] = point
        self.host = Coordinator(self.root, managed=True, env=opts)
        self.addCleanup(self.host.stop)
        managed(self.host)
        self.assertFalse(Path(prior).parent.exists())
        self.assertEqual(self.host.control("status")["state"], "recovering")
        self.assertFalse(self.host.control("resume")["ok"])
        self.assertFalse(self.host.control("enroll", role="worker")["ok"])
        return self.preview()

    def preview(self):
        result = self.host.control("recovery.preview")
        self.assertTrue(result["ok"], result)
        return result

    def accept(self, status, choice=None):
        return self.host.control("recovery.accept", observed=status["observed"],
                                 request=status["request"], choice=choice or status["choice"])

    def interrupt(self, files_only=False, next_boundary=None):
        report = self.prepare(body="" if files_only else self.price,
                              extra={"first.md": "one\n", "second.md": "two\n"})
        self.approval = self.approve(report)
        get(self.writer, "publish", request="finish", approval=self.approval)
        return self.restart(next_boundary)

    def recovered(self, preview, state, choice=None):
        result = self.accept(preview, choice)
        self.assertEqual(result.get("state"), state, result)
        self.assertEqual(self.accept(preview, choice), result)
        self.assertEqual(self.host.control("status")["state"], "ready")
        self.assertFalse((self.store / "pending.json").exists())
        client = self.host.join()
        self.assertEqual(get(client, "publication", request=preview["request"]), result)
        timeline = get(client, "activity")
        matches = [event for event in timeline["events"]
                   if event["kind"] == "outcome" and event["request"] == preview["request"]]
        self.assertEqual(len(matches), 1, matches)
        return result


class BeforeStage(Crash):
    boundary = "staging"

    def test_before_staging(self):
        report = self.interrupt()
        self.assertEqual(report["choice"], "abort_files", report)
        self.recovered(report, "rolled_back")
        self.assertEqual((self.root / MATH).read_text(), self.original)
        self.assertFalse((self.root / "first.md").exists())
        self.assertEqual(git_state(self.root), self.initial)


class BeforeApply(BeforeStage):
    boundary = "prepared"


class AfterRegistry(Crash):
    boundary = "typed"

    def test_registry_committed_before_file_side(self):
        report = self.interrupt()
        self.assertEqual(report["registry"], "published")
        self.assertEqual((self.root / MATH).read_text(), self.price)
        self.assertFalse((self.root / "first.md").exists())
        self.assertFalse(self.accept(report, "rollback")["ok"])
        answer = self.recovered(report, "published")
        self.assertEqual((self.root / "first.md").read_text(), "one\n")
        self.assertEqual((self.root / "second.md").read_text(), "two\n")
        self.assertEqual(git_state(self.root), self.initial)
        new = self.host.join(role="integrator")
        self.assertEqual(get(new, "publish", request="finish", approval=self.approval), answer)
        self.assertEqual(client.call(new, "publish", request="new", approval=self.approval)["error"]["kind"], "unknown_approval")


class DurableResult(Crash):
    boundary = "published"

    def test_receipt_precedes_activity(self):
        report = self.interrupt()
        self.assertEqual(report["choice"], "finish_files")
        self.recovered(report, "published")
        self.assertEqual((self.root / MATH).read_text(), self.price)
        self.assertEqual(git_state(self.root), self.initial)


class DurableQueue(Crash):
    boundary = "queued"

    def test_unacknowledged_request_is_fenced(self):
        approval = self.approve(self.prepare())
        with self.assertRaises((OSError, RuntimeError)):
            get(self.writer, "publish", request="pending", approval=approval)
        self.assertEqual(self.host.proc.wait(30), -signal.SIGKILL)
        self.host.stop()
        self.options = GitProject.options
        self.connect()
        result = get(self.writer, "publish", request="pending", approval=approval)
        self.assertEqual((result["state"], result["reason"]), ("rejected", "stale_epoch"))
        self.assertEqual((self.root / MATH).read_text(), self.original)
        self.assertEqual(git_state(self.root), self.initial)


class Cleared(Crash):
    boundary = "cleared"

    def test_restart_after_journal_removal(self):
        approval = self.approve(self.prepare())
        get(self.writer, "publish", request="finish", approval=approval)
        self.assertEqual(self.host.proc.wait(90), -signal.SIGKILL)
        self.host.stop()
        self.assertFalse((self.store / "pending.json").exists())
        self.options = GitProject.options
        self.connect()
        result = get(self.writer, "publish", request="finish", approval=approval)
        self.assertEqual(result["state"], "published")
        self.assertEqual((self.root / MATH).read_text(), self.price)
        self.assertEqual(git_state(self.root), self.initial)
        events = get(self.a, "activity")["events"]
        self.assertEqual(sum(e["kind"] == "outcome" for e in events), 1)
        self.assertFalse(list(self.store.glob(".team-*")))


class BetweenFiles(Crash):
    boundary = "installing"

    def test_later_manual_edit_retains_the_backup(self):
        report = self.interrupt()
        self.assertEqual(report["choice"], "finish_files", report)
        self.assertTrue(report["partial"])
        first = self.root / "first.md"
        self.assertEqual(first.read_text(), "one\n")
        installed_mode = first.stat().st_mode & 0o777
        first.write_text("my later edit\n")
        self.assertFalse(self.accept(report)["ok"])
        changed = self.preview()
        self.assertEqual(changed["choice"], "inspect_divergence")
        self.assertEqual(changed["diverged"], ["first.md"])
        self.assertFalse(self.accept(changed)["ok"])
        self.assertEqual(first.read_text(), "my later edit\n")
        tx = json.loads((self.store / "pending.json").read_text())
        self.assertTrue((Path(tx["staging"]) / "review.json").exists())
        first.rename(self.parent / "preserved.md")
        first.write_text("one\n")
        # Recovery checks permissions as well as content. Recreating the file
        # under a different umask must not silently authorize a mode change.
        first.chmod(installed_mode ^ 0o100)
        self.assertEqual(self.preview()["diverged"], ["first.md"])
        first.chmod(installed_mode)
        self.recovered(self.preview(), "published")
        self.assertEqual((self.parent / "preserved.md").read_text(), "my later edit\n")
        self.assertEqual((self.root / "second.md").read_text(), "two\n")

    def test_stopped_during_rollback_can_resume(self):
        report = self.interrupt(files_only=True, next_boundary="rolling_back")
        self.assertTrue(report["can_rollback"])
        with self.assertRaises((OSError, RuntimeError)):
            self.accept(report, "rollback")
        final = self.restart()
        self.recovered(final, "rolled_back", "rollback")
        self.assertFalse((self.root / "first.md").exists())
        self.assertFalse((self.root / "second.md").exists())
        self.assertEqual(git_state(self.root), self.initial)


class GitCrash(Crash):
    def interrupted_commit(self):
        self.reviewed()
        report, approval = self.permission()
        self.assertEqual(report["head"], self.initial["head"])
        get(self.actor, "commit", request="ack", approval=approval)
        current = self.restart()
        expected = "rolled_back" if self.boundary in ("git_prepared", "git_locked") else "committed"
        answer = self.recovered(current, expected)
        self.assertFalse((self.root / ".git/index.lock").exists())
        if expected == "committed":
            self.assertEqual(git(self.root, "rev-parse", "HEAD").decode().strip(), answer["commit"])
            self.assertEqual(git(self.root, "rev-parse", "HEAD^").decode().strip(), self.initial["head"])
            self.assertEqual(git(self.root, "rev-parse", "HEAD^{tree}").decode().strip(), report["git_tree"])
            self.assertEqual(git(self.root, "diff", "--cached", "--name-only"), b"notes\n")
            actor = self.host.join(role="git")
            self.assertEqual(get(actor, "commit", request="ack", approval=approval), answer)
        else:
            self.assertEqual(git_state(self.root), self.initial)
        self.assertEqual((self.root / MATH).read_text(), self.price)
        self.assertEqual(git(self.root, "show", ":notes"), b"base\nstaged\n")


class BeforeGit(GitCrash):
    boundary = "git_locked"

    def test_before_branch_update(self):
        self.interrupted_commit()


class BeforeIndexLock(BeforeGit):
    boundary = "git_prepared"


class DurableCommit(BeforeGit):
    boundary = "committed"


class AfterGit(GitCrash):
    boundary = "git_ref"

    def test_after_branch_before_index(self):
        self.interrupted_commit()


class AfterIndex(GitCrash):
    boundary = "git_index"

    def test_after_index_before_ack(self):
        self.interrupted_commit()


if __name__ == "__main__":
    unittest.main()
