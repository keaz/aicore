"""Offline protocol fixtures. Production framing and dispatch are in team.mcp."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import subprocess
import time
from tempfile import TemporaryDirectory
import unittest

from client import Coordinator, call
from mcp_client import Pipe, ticket_file
from shop import shop, TEAM, git_state
from test_validation import managed, slowed
from test_views import MATH
from test_proposals import CART


class MCP(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory(prefix="stdio trial ")
        self.addCleanup(temp.cleanup)
        self.parent = Path(temp.name).resolve()
        self.root = shop(self.parent / "shop")
        self.before = git_state(self.root)
        self.owner = Coordinator(self.root, managed=True)
        self.addCleanup(self.owner.stop)
        managed(self.owner)

    def pipe(self, member, **kwargs):
        p = Pipe(self.parent, member, **kwargs)
        self.addCleanup(p.stop)
        return p

    def test_lifecycle_schema_and_malformed_frames(self):
        member = self.owner.join()
        p = self.pipe(member, ready=False)
        self.assertEqual(p.exchange("tools/list", {})["error"]["code"], -32600)
        p.raw(b"broken\n")
        self.assertEqual(p.receive()["error"]["code"], -32700)
        p.raw(b"x" * 1048580 + b"\n")
        self.assertEqual(p.receive()["error"]["code"], -32700)
        p.raw(b"\xff\xff\n")
        self.assertEqual(p.receive()["error"]["code"], -32700)
        p.init("2099-12-01")
        self.assertEqual(p.version, "2025-11-25")
        self.assertEqual(p.exchange("ping", {})["result"], {})
        self.assertEqual(p.exchange("unknown", {})["error"]["code"], -32601)
        self.assertEqual(p.invoke("shell", command="anything")["error"]["code"], -32602)
        result = p.exchange("tools/list", {})["result"]
        tools = {tool["name"]: tool for tool in result["tools"]}
        self.assertTrue({"liyana_status", "liyana_edit", "liyana_view", "liyana_validate",
                         "liyana_request_status", "liyana_propose", "liyana_heartbeat"} <= tools.keys())
        for name, tool in tools.items():
            self.assertFalse(tool["inputSchema"]["additionalProperties"], name)
            self.assertEqual(tool["outputSchema"]["type"], "object", name)
            self.assertNotIn("grant", tool["inputSchema"]["properties"])
        for key in ["role", "grant", "now_ms", "package", "project", "session_id", "approval"]:
            refused = p.call("reserve", selectors=["price"], delivery="not-sent", **{key: "override"})
            self.assertEqual(refused["error"]["kind"], "unknown_argument")
        self.assertEqual(p.call("request_status", delivery="not-sent")["state"], "unknown")
        self.assertEqual(p.call("edit", tree="x", content="new")["error"]["kind"], "missing_argument")
        self.assertEqual(p.call("read", paths="/etc/hosts")["error"]["kind"], "invalid_argument")
        self.assertNotIn(str(self.root), str(result))
        self.assertNotIn(member["grant"]["key"], str(result))
        p.stop()
        self.assertEqual(p.log, b"")
        self.assertEqual(p.proc.returncode, 0)
        self.assertFalse(call(member, "status")["ok"])
        reviewer = self.pipe(self.owner.join(role="reviewer"), version="2025-06-18")
        self.assertEqual(reviewer.version, "2025-06-18")
        self.assertEqual(reviewer.invoke("edit", path=MATH)["error"]["code"], -32602)
        refused = call(reviewer.member, "deliver", delivery="forbidden", command={"op": "edit", "path": MATH})
        self.assertEqual(refused["error"]["kind"], "not_authorized")
        self.assertEqual(reviewer.call("request_status", delivery="forbidden")["state"], "unknown")
        self.assertEqual(git_state(self.root), self.before)

    def test_clients_share_one_host_and_recover_lost_delivery(self):
        members = [self.owner.join(transport=transport, label="same") for transport in ("cli", "daemon")]
        a, b = [self.pipe(member) for member in members]
        with ThreadPoolExecutor(max_workers=2) as pool:
            views = list(pool.map(lambda p: p.call("view"), (a, b)))
            reservations = list(pool.map(lambda p: p.call("reserve", selectors=["price"], delivery="same"), (a, b)))
        self.assertEqual(views[0]["revision"], views[1]["revision"])
        self.assertNotEqual(views[0]["id"], views[1]["id"])
        self.assertEqual(sum(r["ok"] for r in reservations), 1)
        conflict = next(r for r in reservations if not r["ok"])
        self.assertEqual(conflict["error"]["kind"], "lock_ownership")
        self.assertEqual(conflict["blockers"][0]["selector"], "shop.math.price")
        self.assertNotIn(str(self.root.parent), str(conflict))
        content = a.call("read", paths=[MATH])["contents"][MATH]
        body = content.replace("2 * units", "3 * units")
        current = views[0]["draft"]["tree"]
        edit = dict(tree=current, path=MATH, content=body, delivery="editor-save")
        saved = a.call("edit", **edit)
        self.assertTrue(saved["ok"])
        replay = a.call("edit", **edit)
        self.assertTrue(replay["replayed"])
        self.assertEqual(replay["draft"], saved["draft"])
        other = a.call("edit", **{**edit, "content": "new"})
        self.assertEqual(other["error"]["kind"], "delivery_mismatch")
        self.assertEqual(b.call("request_status", delivery="editor-save")["state"], "unknown")
        self.assertEqual(b.call("read", paths=[MATH])["contents"][MATH], content)
        args = dict(delivery="drop", path="unsent.md", content="hello 世界\n", tree=saved["draft"]["tree"])
        a.start("tools/call", dict(name="liyana_edit", arguments=args))
        # Wait for the host record without reading the MCP reply, then lose the pipe.
        proof = self.root / ".git/liyana-team/deliveries" / members[0]["grant"]["id"] / hashlib.sha256(b"drop").hexdigest()
        deadline = time.monotonic() + 10
        while not (proof.exists() and json.loads(proof.read_text())["state"] == "completed"):
            if time.monotonic() >= deadline:
                self.fail("delivery was not recorded")
            time.sleep(.02)
        a.proc.kill()
        a.stop()
        again = self.pipe(self.owner.join(resume=members[0]["grant"]["id"]))
        outcome = again.call("request_status", delivery="drop")
        self.assertEqual(outcome["state"], "completed")
        self.assertFalse(outcome["same_connection"])
        self.assertEqual(outcome["result"]["draft"], again.call("view")["draft"])
        self.assertEqual(again.call("edit", **args)["error"]["kind"], "earlier_connection")
        self.assertEqual(again.call("read", paths=["unsent.md"])["contents"]["unsent.md"], "hello 世界\n")
        self.assertEqual(git_state(self.root), self.before)
        self.assertFalse((self.root / "unsent.md").exists())

    def test_cancel_wait_and_refuse_bad_ticket(self):
        member = self.owner.join()
        for key in ["catalog", "role", "permissions"]:
            invalid = ticket_file(self.parent, {**member, key: "other"})
            if key == "permissions":
                invalid.chmod(0o644)
            p = subprocess.run([TEAM, "mcp", invalid], input="", capture_output=True, text=True, timeout=10)
            self.assertNotEqual(p.returncode, 0)
            self.assertEqual(p.stdout, "")
            self.assertNotIn(member["grant"]["key"], p.stderr)
            if key != "permissions":
                result = subprocess.run([TEAM, "tool", invalid], input="", capture_output=True,
                                        text=True, timeout=10)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, "")
                self.assertEqual(result.stderr, "connection_refused stale_catalog")
        pipe = self.pipe(member)
        state = pipe.call("view")
        program = slowed(pipe.call("read", paths=[CART])["contents"][CART], 20000)
        draft = pipe.call("edit", tree=state["draft"]["tree"], content=program, path=CART, delivery="slow")
        run = pipe.call("validate", tree=draft["draft"]["tree"], delivery="task")["run"]
        pending = pipe.start("tools/call", {"name": "liyana_wait", "arguments": {"run": run}})
        pipe.notify("notifications/cancelled", {"requestId": pending})
        self.assertEqual(pipe.call("result", run=run)["state"], "cancelled")
        self.assertEqual(git_state(self.root), self.before)


if __name__ == "__main__":
    unittest.main()
