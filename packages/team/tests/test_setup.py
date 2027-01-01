"""A disposable tutorial with no model accounts, global setup or external remotes."""
import hashlib
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
import unittest

from client import Coordinator, call
from shop import TEAM, git, git_state, shop
from test_doctor import tree
from test_matrix import Replay, snapshot
from test_publication import settled
from test_validation import managed, wait_result
from test_views import get, MATH

TUTORIAL = __name__ == "__main__" and "--tutorial" in sys.argv
ENVIRONMENT = dict(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", GIT_TERMINAL_PROMPT="0")


def checkpoint(step, **evidence):
    if TUTORIAL:
        print(json.dumps(dict(step=step, **evidence), sort_keys=True), flush=True)


class Setup(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory(prefix="operator guide ")
        self.addCleanup(tmp.cleanup)
        self.parent = Path(tmp.name).resolve()
        self.root = self.parent / "shop"
        self.store = self.root / ".git/liyana-team"
        self.profile = self.store / "setup.json"
        self.compiler = os.environ["LIYANA"]

    def run_cli(self, op, *args, ok=True, **env):
        result = subprocess.run([TEAM, op, self.root, *args, "--json"], text=True, timeout=90,
                                env={**os.environ, **ENVIRONMENT, **env}, cwd=self.parent, capture_output=True)
        status = json.loads(result.stdout)
        if op == "setup" and ok and not os.environ.get("TEAM_REQUIRE_ISOLATION") and (
                status.get("error", {}).get("kind") == "isolation_unverified"):
            self.skipTest("managed isolation unavailable")
        self.assertEqual(result.returncode, 0 if ok else 1, status.get("error"))
        self.assertEqual(status["check"]["ready"] if op == "doctor" else status["ok"], ok)
        return status

    def server(self, **env):
        host = Coordinator(self.root, managed=True, env={**ENVIRONMENT, **env})
        self.addCleanup(host.stop)
        return managed(host)

    def blocked(self, why, managed=True, **env):
        host = Coordinator(self.root, managed=managed, env={**ENVIRONMENT, **env})
        self.addCleanup(host.stop)
        self.assertFalse(host.ready())
        self.assertIn(why, host.proc.stderr.read())

    def test_legacy_registry_missing_capability_and_upgrade(self):
        shop(self.root)
        old = self.root / ".aic-sessions"
        old.mkdir()
        registry = old / "state.json"
        registry.write_text('{"schema_version":5,"sessions":[],"locks":[]}')
        cli = self.parent / "old liyana"
        cli.write_text('#!/bin/sh\nif [ "$1" = "contract" ]; then echo "{}"; exit 0; fi\n'
                       'exec ' + shlex.quote(self.compiler) + ' "$@"\n')
        cli.chmod(0o700)
        std = self.run_cli("doctor", "--cooperative")["std_root"]
        alternate = dict(LIYANA=str(cli), LIYANA_STD_ROOT=std)
        before = tree(self.root)
        failure = self.run_cli("setup", "--apply", ok=False, **alternate)
        self.assertEqual(failure["error"]["kind"], "session_contract")
        self.assertEqual(before, tree(self.root))
        self.blocked("session_contract", **alternate)
        self.assertEqual(before, tree(self.root))
        self.run_cli("setup", "--apply")
        previous = self.profile.read_bytes()
        self.blocked("managed_required", managed=False)
        cli.write_text('#!/bin/sh\nexec ' + shlex.quote(self.compiler) + ' "$@"\n')
        self.blocked("compiler_changed", **alternate)
        preview = self.run_cli("setup", **alternate)
        self.assertEqual(preview["change"], "upgrade")
        self.assertEqual(self.profile.read_bytes(), previous)
        self.assertNotEqual(preview["after"]["compiler"], preview["before"]["compiler"])
        self.assertEqual(self.run_cli("setup", "--apply", **alternate)["after"], preview["after"])
        self.blocked("compiler_changed")
        host = self.server(**alternate)
        original = cli.read_text()
        cli.write_text(original + "# a new build\n")
        for command in [dict(op="enroll", role="worker"), dict(op="client.prepare", provider="codex")]:
            self.assertEqual(host.control(**command)["error"]["kind"], "compiler_changed")
        self.assertFalse(list((self.store / "members").iterdir()))
        cli.write_text(original)
        host.stop()
        self.run_cli("setup", "--apply")
        self.assertEqual(self.profile.read_bytes(), previous)
        self.assertEqual(registry.read_text(), '{"schema_version":5,"sessions":[],"locks":[]}')
        self.assertFalse((self.root / ".liyana-sessions").exists())
        self.run_cli("remove", "--apply")

    def test_refuse_pending_and_preserve_unknown_configuration(self):
        shop(self.root)
        initial = git_state(self.root)
        self.run_cli("setup", "--apply")
        before = self.profile.read_bytes()
        for name, data, reason in [("pending.json", '{}', "pending_publication"),
                                   ("queue.json", '[{"state":"queued"}]', "drain_required"),
                                   ("queue.json", 'broken', "corrupt_queue")]:
            marker = self.store / name
            marker.write_text(data)
            for op in ("setup", "remove"):
                answer = self.run_cli(op, "--apply", ok=False)
                self.assertEqual(answer["error"]["kind"], reason)
                self.assertEqual(marker.read_text(), data)
                self.assertEqual(self.profile.read_bytes(), before)
            marker.unlink()
        self.profile.write_text('{"schema":2,"personal":"keep"}')
        self.assertEqual(self.run_cli("remove", "--apply", ok=False)["error"]["kind"], "unsafe_profile")
        self.assertIn("personal", self.profile.read_text())
        self.profile.unlink()
        self.profile.symlink_to(self.root / "notes")
        self.assertEqual(self.run_cli("setup", "--apply", ok=False)["error"]["kind"], "unsafe_profile")
        self.assertTrue(self.profile.is_symlink())
        self.assertEqual(initial, git_state(self.root))

    def editor(self, provider, resume=None):
        editor = Replay(self.root, provider, resume)
        self.addCleanup(editor.stop)
        editor.ready().write(matrix=True)
        self.assertEqual(editor.ok("status")["provider"], provider)
        return editor

    def outside(self, host):
        a, b = host.join(), host.join()
        old = get(a, "reserve", selectors=["price"])
        denied = call(b, "reserve", selectors=["price"])
        self.assertFalse(denied["ok"])
        self.assertEqual(denied["blockers"][0]["kind"], "lock_ownership")
        until = time.monotonic() + 21
        while time.monotonic() < until:
            fresh = get(a, "heartbeat")
            if fresh["lease"] != old["lease"]:
                break
            time.sleep(.6)
        self.assertEqual(fresh["lease_state"], "active")
        self.assertGreater(fresh["expires_ms"], old["expires_ms"])
        self.assertEqual(call(a, "release", lease=old["lease"])["error"]["kind"], "stale_generation")
        checkpoint("renew", conflict="lock_ownership", previous="stale_generation")
        (self.root / "owner.md").write_text("keep this manual change\n")
        self.assertFalse(call(a, "reserve", selectors=["tax"])["ok"])
        status = self.run_cli("inspect")
        self.assertEqual(status["reason"], "outside_edit")
        self.assertIn("editor.preview", status["recovery"])
        preview = host.control("editor.preview")
        self.assertEqual(preview["changes"][0]["paths"], ["owner.md"])
        self.assertTrue(host.control("editor.accept", observed=preview["observed"], choice="incorporate")["ok"])
        checkpoint("incorporate", paths=["owner.md"])
        self.assertEqual(host.control("pause")["state"], "paused")
        self.assertEqual(host.control("resume")["state"], "ready")
        self.assertEqual(host.control("drain")["state"], "draining")
        host.stop()

    def walk(self, dirty):
        root = shop(self.root, dirty=dirty)
        git(root, "config", "user.name", "Shop")
        git(root, "config", "user.email", "shop@example.invalid")
        git(root, "config", "commit.gpgSign", "false")
        credentials = root / ".git/local-private"
        credentials.write_text("private fixture value")
        config = (root / ".git/config").read_bytes()
        initial = snapshot(root)
        before = tree(root)
        self.assertEqual(self.run_cli("setup")["change"], "install")
        self.assertEqual(before, tree(root))
        self.assertEqual(self.run_cli("setup", "--apply")["change"], "install")
        self.assertEqual(self.profile.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.run_cli("setup", "--apply")["change"], "unchanged")
        self.assertEqual(snapshot(root), initial)
        self.assertEqual(set(tree(root)) - set(before), {".git/liyana-team", ".git/liyana-team/setup.json"})
        checkpoint("setup", dirty=dirty, files=sorted(initial), profile=".git/liyana-team/setup.json")
        self.outside(self.server(LIYANA_TEAM_LEASE_MS="12000"))
        owner = self.server(LIYANA_TEAM_QUEUE_MS="4000")
        self.assertEqual(owner.control("status")["state"], "draining")
        inspection = self.run_cli("inspect")
        self.assertEqual(inspection["reason"], "draining")
        self.assertIn("resume", inspection["recovery"])
        readout = subprocess.check_output([TEAM, "inspect", root], text=True, timeout=50,
                                          env={**os.environ, **ENVIRONMENT})
        for item in ("managed (draining)", "Project profile installed", "Session 1.2",
                     inspection["recovery"], inspection["build"], inspection["catalog"]):
            self.assertIn(item, readout)
        self.assertEqual(owner.control("resume")["state"], "ready")
        self.assertEqual(self.run_cli("remove", "--apply", ok=False)["error"]["kind"], "stop_required")
        a, b = self.editor("codex"), self.editor("claude")
        self.assertNotEqual(a.who, b.who)
        self.assertNotEqual(a.work, b.work)
        self.assertEqual(a.config["revision"], b.config["revision"])
        integrator = owner.join(role="integrator")
        reviewer = owner.join(role="reviewer")
        actor = owner.join(role="git")
        old = (root / MATH).read_text()
        price = old.replace("2 * units", "3 * units - 2")
        tax = old.replace("    units\n", "    2 * units - 2\n")
        expected = price.replace("    units\n", "    2 * units - 2\n")
        saved = []
        for editor, body in [(a, price), (b, tax)]:
            (editor.work / MATH).write_text(body)
            view = editor.ok("capture", tree=editor.config["tree"], delivery="ordinary")
            self.assertEqual(view["changed"], [MATH])
            self.assertEqual(view["draft"], editor.ok("request_status", delivery="ordinary")["result"]["draft"])
            if editor is b:
                conflict = b.invoke("reserve", selectors=["price"], delivery="contend")
                self.assertEqual(conflict["error"]["kind"], "lock_ownership")
            saved.append(editor.ok("propose", tree=view["draft"]["tree"], delivery="plan")["proposal"])
        dashboard = self.run_cli("inspect")
        self.assertTrue(dashboard["configured"] and dashboard["isolated"])
        self.assertEqual(dashboard["session"], "1.2")
        self.assertEqual(dashboard["root"], str(root))
        self.assertEqual(dashboard["build"], a.config["compiler"])
        self.assertEqual(dashboard["catalog"], a.config["catalog"])
        self.assertEqual(dashboard["mode"], "managed")
        self.assertEqual(dashboard["git"]["staged"], ["notes"] if dirty else [])
        self.assertIn(str(root / ".git/index"), dashboard["protected"])
        self.assertNotIn("private fixture value", str(dashboard))
        self.assertNotIn(reviewer["grant"]["key"], str(dashboard))
        self.assertNotIn("proof", str(dashboard))
        self.assertFalse(call(integrator, "inspect")["ok"])
        people = dashboard["participants"]
        self.assertEqual({row["role"] for row in people}, {"worker", "integrator", "reviewer", "git"})
        authors = [row for row in people if row["role"] == "worker" and row["attached"]]
        self.assertEqual({x["provider"] for x in authors}, {"codex", "claude"})
        self.assertEqual({x["client"] for x in authors}, {"offline replay"})
        self.assertEqual({x["locks"][0]["name"] for x in authors}, {"price", "tax"})
        self.assertTrue(all(x["expires_ms"] > 0 and x["changed"] == [MATH] for x in authors))
        self.assertEqual((root / MATH).read_text(), old)
        checkpoint("join and propose", mode=dashboard["mode"], cli=dashboard["version"], clients="offline replay",
                   workers=2, owners=["price", "tax"], lost_reply="completed")
        start = get(integrator, "validate", proposals=saved, required=["cart_total"])
        job = wait_result(integrator, start)
        self.assertEqual(job["state"], "passed")
        report = get(reviewer, "review", run=job["run"])
        self.assertEqual(report["diff"][0]["after"]["content"], expected)
        self.assertEqual(set(report["owners"]), {a.who, b.who})
        decision = get(reviewer, "approve", run=job["run"], review=report["review"])
        status = owner.control("inspect")
        self.assertEqual(status["approvals"][0]["approval"], decision["approval"])
        self.assertEqual(status["checks"][0]["state"], "passed")
        cursor = get(integrator, "activity")["next"]
        get(integrator, "publish", approval=decision["approval"], request="shop")
        self.assertEqual(owner.control("inspect")["queue"][0]["request"], "shop")
        published = settled(integrator, "shop")
        self.assertEqual(published["state"], "published")
        self.assertEqual((root / MATH).read_text(), expected)
        self.assertEqual(owner.control("inspect")["approvals"], [])
        successor = owner.join(role="integrator")
        changed = get(successor, "handover", after=cursor)["events"]
        self.assertEqual([row["state"] for row in changed if row["kind"] == "outcome"], ["published"])
        self.assertEqual(get(successor, "publication", request="shop"), published)
        self.assertEqual(git(root, "rev-parse", "HEAD").decode().strip(), status["git"]["head"])
        checkpoint("handover", test="cart_total", state="published", committed=False)
        request = dict(publication="shop", subject="Update shop math")
        plan = get(actor, "git.review", **request)
        approved = get(reviewer, "git.approve", review=plan["review"], **request)
        self.assertEqual(owner.control("inspect")["approvals"][0]["action"], "commit")
        get(actor, "commit", request="approved", approval=approved["approval"])
        committed = settled(actor, "approved")
        self.assertEqual(committed["state"], "committed")
        self.assertEqual(git(root, "rev-parse", "HEAD^{tree}").decode().strip(), plan["git_tree"])
        self.assertEqual(git(root, "rev-parse", "HEAD^").decode().strip(), status["git"]["head"])
        self.assertEqual(git(root, "show", "HEAD:" + MATH).decode(), expected)
        self.assertEqual(git(root, "diff", "--cached", "--name-only"), b"notes\n" if dirty else b"")
        self.assertEqual(git(root, "show", ":notes"), b"base\nstaged\n" if dirty else b"base\n")
        self.assertEqual(git(root, "worktree", "list", "--porcelain").count(b"worktree "), 1)
        self.assertEqual((root / "owner.md").read_text(), "keep this manual change\n")
        checkpoint("approve Git commit", worktrees=1, commits=1, approved_tree=plan["git_tree"],
                   math_sha256=hashlib.sha256(expected.encode()).hexdigest())
        for editor in (a, b):
            editor.release()
            self.assertEqual(editor.finish()["id"], editor.who)
        self.assertEqual(owner.control("drain")["state"], "draining")
        owner.stop()
        self.assertEqual(self.run_cli("inspect", ok=False)["error"]["kind"], "offline")
        preserved = tree(root)
        self.assertEqual(self.run_cli("remove")["change"], "remove")
        self.assertEqual(preserved, tree(root))
        self.assertEqual(self.run_cli("remove", "--apply")["change"], "remove")
        self.assertEqual(self.run_cli("remove", "--apply")["change"], "unchanged")
        del preserved[".git/liyana-team/setup.json"]
        self.assertEqual(tree(root), preserved)
        self.assertEqual((root / ".git/config").read_bytes(), config)
        self.assertEqual(credentials.read_text(), "private fixture value")
        self.assertEqual((a.work / MATH).read_text(), price)
        self.assertEqual((b.work / MATH).read_text(), tax)
        checkpoint("remove", removed=[".git/liyana-team/setup.json"], files=sorted(snapshot(root)),
                   preserved=["credentials", "drafts", "receipts", "user files", "Git config"])

    def test_clean_checkout(self):
        self.walk(False)

    def test_existing_checkout(self):
        self.walk(True)


if __name__ == "__main__":
    if TUTORIAL:
        sys.argv = [sys.argv[0], "Setup.test_clean_checkout", "Setup.test_existing_checkout", "-v"]
    unittest.main()
