"""Exercise real Unix clients, locks, nested packages and restart fencing."""
import concurrent.futures
import json
from pathlib import Path
import socket
import subprocess
from tempfile import TemporaryDirectory
import time
import unittest

from client import Coordinator, call, send
from shop import TEAM, git_state, shop, workflow


class Authority(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory(prefix="team checkout ")
        self.addCleanup(tmp.cleanup)
        self.parent = Path(tmp.name).resolve()
        self.root = shop(self.parent / "live")
        self.alias = self.parent / "also live"
        self.alias.symlink_to(self.root, target_is_directory=True)
        self.inner = self.root / "packages/other"
        self.inner.mkdir(parents=True)
        workflow.copy_example(self.inner)
        self.state = self.root / ".git/liyana-team"

    def test_single_owner_and_one_contested_reservation(self):
        original = git_state(self.root)
        paths = [self.root, self.root / "src", self.root / "src/main.liy", self.alias,
                 self.alias / "src", self.inner, self.alias / "packages/other", self.inner / "src"]
        servers = []
        for path in paths:
            server = Coordinator(path)
            self.addCleanup(server.stop)
            servers.append(server)
        owners = [s for s in servers if s.ready()]
        self.assertEqual(len(owners), 1)
        owner = owners[0]
        for server in servers:
            if server != owner:
                self.assertEqual(server.proc.returncode, 3, server.proc.stderr.read())
        self.assertEqual(len(list(self.root.rglob("owner.lock"))), 1)
        self.assertFalse(list(self.root.rglob(".liyana-sessions")))
        clients = [owner.join(label="agent", package=".", transport=backend)
                   for backend in ["cli", "daemon"] * 4]
        self.assertEqual(len({m["grant"]["id"] for m in clients}), 8)
        with concurrent.futures.ThreadPoolExecutor(8) as group:
            offers = list(group.map(lambda m: call(m, "reserve", selectors=["price"]), clients))
        self.assertEqual(sum(reply["ok"] for reply in offers), 1, offers)
        winner = next(reply for reply in offers if reply["ok"])
        for reply in offers:
            if not reply["ok"]:
                blocker = reply["blockers"][0]
                self.assertEqual(blocker["kind"], "lock_ownership")
                self.assertEqual(blocker["details"]["owner"], winner["session_id"])
        other = owner.join(label="agent", package="packages/other", transport="daemon")
        self.assertTrue(call(other, "reserve", selectors=["price"])["ok"])
        self.assertEqual(len(list(self.root.rglob(".liyana-sessions"))), 2)
        self.assertEqual(git_state(self.root), original)
        result = subprocess.run([TEAM, "ctl", self.inner], input='{"op":"status"}\n',
                                capture_output=True, text=True, timeout=10, check=True)
        self.assertEqual(json.loads(result.stdout)["epoch"], owner.endpoint["epoch"])

    def test_roles_no_client_side_overrides_and_partial_frame(self):
        with Coordinator(self.root) as owner:
            worker = owner.join(label="same")
            for role in ["reviewer", "integrator", "git"]:
                member = owner.join(role, label="same")
                self.assertEqual(call(member, "status")["role"], role)
                self.assertFalse(call(member, "reserve", selectors=["price"])["ok"])
            before = (self.root / ".liyana-sessions/state.json").read_bytes()
            for extra in [{"now_ms": 10}, {"role": "git"}, {"project": "."},
                          {"session_id": "sess-0002"}, {"generation": 1}]:
                reply = call(worker, "reserve", selectors=["price"], **extra)
                self.assertFalse(reply["ok"])
            for op in ["enroll", "pause", "publish", "approve", "commit", "shutdown"]:
                self.assertFalse(call(worker, op)["ok"])
            self.assertFalse(owner.control("enroll", role="owner")["ok"])
            self.assertFalse(owner.control("enroll", role="worker", package="..")["ok"])
            self.assertEqual(before, (self.root / ".liyana-sessions/state.json").read_bytes())
            with socket.socket(socket.AF_UNIX) as stalled:
                stalled.connect(worker["address"])
                stalled.sendall(b'{"grant":')
                start = time.monotonic()
                self.assertTrue(call(worker, "status")["ready"])
                self.assertLess(time.monotonic() - start, 6)
            self.assertEqual(owner.control("pause")["state"], "paused")
            self.assertFalse(call(worker, "reserve", selectors=["price"])["ok"])
            self.assertEqual(owner.control("resume")["state"], "ready")
            self.assertTrue(call(worker, "leave")["ok"])
            self.assertEqual(call(worker, "status")["error"]["kind"], "retired_connection")

    def test_restart_retires_old_grants_and_isolates_same_labels(self):
        with Coordinator(self.root) as owner:
            old = owner.join(label="price")
            self.assertTrue(call(old, "reserve", selectors=["price"])["ok"])
            owner.proc.kill()
            owner.proc.wait(timeout=10)
        with Coordinator(self.alias) as restarted:
            new = restarted.join(label="price", resume=old["grant"]["id"])
            self.assertNotEqual(old["grant"]["epoch"], new["grant"]["epoch"])
            self.assertNotEqual(old["grant"]["key"], new["grant"]["key"])
            before = (self.root / ".liyana-sessions/state.json").read_bytes()
            for epoch in [old["grant"]["epoch"], new["grant"]["epoch"]]:
                rejected = send(new["address"], {"grant": {**old["grant"], "epoch": epoch},
                                "request": {"op": "reserve", "selectors": ["price"]}})
                self.assertEqual(rejected["error"]["kind"], "retired_connection")
            self.assertEqual(before, (self.root / ".liyana-sessions/state.json").read_bytes())
            self.assertTrue(call(new, "reserve", selectors=["price"])["ok"])

    def test_refuse_visible_or_linked_control_directory(self):
        for mode in ("visible", "linked"):
            with self.subTest(mode=mode):
                if mode == "visible":
                    self.state.mkdir()
                    self.state.chmod(0o755)
                else:
                    self.state.symlink_to(self.parent, target_is_directory=True)
                server = Coordinator(self.root)
                self.assertFalse(server.ready())
                self.assertEqual(server.proc.returncode, 3)
                server.stop()
                if self.state.is_symlink():
                    self.state.unlink()
                else:
                    self.state.rmdir()
                self.assertFalse((self.parent / "owner.lock").exists())
