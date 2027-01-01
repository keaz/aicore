"""An opt-in host relay. Disconnects must not confer authority or renew work."""
import os
import subprocess
import time

from client import call, Coordinator
from mcp_client import Pipe, ticket_file, initialize
from shop import TEAM, git_state
from test_publication import Project, settled
from test_validation import wait_result
from test_views import MATH, get, save
from test_proposals import propose


class Relay(Project):
    options = dict(LIYANA_TEAM_QUEUE_MS="1800")

    def issue(self, **args):
        ticket = self.host.control("remote.enroll", role="worker", **args)
        self.assertTrue(ticket.get("relay"), ticket)
        self.current = ticket_file(self.parent, ticket)
        return ticket["grant"]["id"]

    def client(self, ready=True):
        peer = Pipe(self.parent, None, command=[TEAM, "relay", self.current], ready=ready)
        self.addCleanup(peer.stop)
        return peer

    def rejected(self, file, reason, *, env=None):
        result = subprocess.run([TEAM, "relay", file], stdin=subprocess.DEVNULL, timeout=10,
                                capture_output=True, env={**os.environ, **(env or {})})
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")
        self.assertIn(reason.encode(), result.stderr)

    def test_admission_revoke_and_retained_draft(self):
        self.rejected(ticket_file(self.parent, self.a), "wrong_transport")
        self.assertFalse(self.host.control("remote.enroll", role="git")["ok"])
        self.assertFalse(self.host.control("remote.enroll", role="worker", resume=self.a["grant"]["id"])["ok"])
        who = self.issue()
        self.rejected(self.current, "stdio_only", env={"SSH_ORIGINAL_COMMAND": "unexpected"})
        old = self.client(ready=False)
        self.assertEqual(old.exchange("initialize", initialize("1999-01-01"))["error"]["code"], -32602)
        old.stop()
        peer = self.client()
        self.rejected(self.current, "relay_busy")
        tools = {t["name"] for t in peer.exchange("tools/list", {})["result"]["tools"]}
        self.assertFalse({"liyana_commit", "liyana_approve", "liyana_publish", "liyana_enroll"} & tools)
        self.assertEqual(peer.call("status")["participant"], who)
        self.assertTrue(peer.call("status")["relay"])
        view = peer.call("view")
        self.assertNotIn(str(self.root), str(view))
        self.assertFalse(peer.call("read", paths=[".git/index"])["ok"])
        self.assertFalse(peer.call("read", paths=["../personal"])["ok"])
        edit = peer.call("edit", tree=view["draft"]["tree"], path="work.md", content="saved", delivery="save")
        self.assertTrue(edit["ok"])
        self.assertFalse(self.host.control("remote.revoke", participant=who, epoch="old")["ok"])
        epoch = self.host.endpoint["epoch"]
        self.assertTrue(self.host.control("remote.revoke", participant=who, epoch=epoch)["ok"])
        self.assertEqual(peer.call("heartbeat")["error"]["kind"], "retired_connection")
        peer.stop()
        self.rejected(self.current, "coordinator_unavailable")
        self.assertEqual(self.issue(resume=who), who)
        self.assertEqual(self.client().call("view")["draft"], edit["draft"])
        self.assertEqual(self.initial, git_state(self.root))

    def test_one_checkout_across_partitions(self):
        who = self.issue()
        first = self.client()
        a = get(self.a, "view")
        view = first.call("view")
        self.assertEqual(a["revision"], view["revision"])
        self.assertNotEqual(a["id"], view["id"])
        mine = propose(self.a, save(self.a, a, MATH, self.price))
        deny = first.call("reserve", selectors=["price"], delivery="denied")
        self.assertEqual(deny["error"]["kind"], "lock_ownership")
        self.assertEqual(deny["blockers"][0]["selector"], "shop.math.price")
        # Close before a complete frame, then after acceptance without reading.
        first.raw(b'{"jsonrpc":"2.0","method":"tools/call"')
        first.stop()
        second = self.client()
        self.assertEqual(second.call("request_status", delivery="tax-save")["state"], "unknown")
        args = dict(tree=view["draft"]["tree"], path=MATH, content=self.tax, delivery="tax-save")
        second.start("tools/call", dict(name="liyana_edit", arguments=args))
        second.stop()
        third = self.client()
        saved = third.call("request_status", delivery="tax-save")["result"]
        self.assertTrue(third.call("edit", **args)["replayed"])
        theirs = third.call("propose", tree=saved["draft"]["tree"], delivery="tax-plan")
        self.assertTrue(theirs["ok"], theirs)
        self.assertNotIn(str(self.root), str(theirs))
        self.assertNotEqual(theirs["proposal"], mine["proposal"])
        batch = [mine["proposal"], theirs["proposal"]]
        job = wait_result(self.writer, get(self.writer, "validate", proposals=batch, required=["cart_total"]))
        report = get(self.reviewer, "review", run=job["run"])
        self.assertIn(who, report["owners"])
        start = get(self.writer, "publish", request="two-hosts", approval=self.approve(report))
        self.assertEqual(start["state"], "queued")
        self.assertEqual(third.call("publication", request="two-hosts")["state"], "queued")
        third.stop()
        result = settled(self.writer, "two-hosts")
        self.assertEqual(result["state"], "published", result)
        last = self.client()
        self.assertEqual(last.call("publication", request="two-hosts")["revision"], result["revision"])
        self.assertIn("error", last.invoke("commit", request="new", approval="unknown"))
        self.assertEqual((self.root / MATH).read_text(), self.price.replace("    units\n", "    2 * units - 2\n"))
        self.assertEqual(git_state(self.root), self.initial)
        last.stop()
        self.host.stop()
        self.connect()
        self.rejected(self.current, "coordinator_unavailable")


class Partition(Project):
    options = dict(LIYANA_TEAM_LEASE_MS="10000")

    def test_an_idle_relay_cannot_renew_for_a_partitioned_peer(self):
        ticket = self.host.control("remote.enroll", role="worker")
        with Pipe(self.parent, None, command=[TEAM, "relay", ticket_file(self.parent, ticket)]) as peer:
            lease = peer.call("reserve", selectors=["price"], delivery="take")
            self.assertTrue(lease["ok"], lease)
            deadline = time.monotonic() + 16
            while time.monotonic() < deadline:
                answer = call(self.a, "reserve", selectors=["price"])
                if answer["ok"]:
                    break
                time.sleep(.4)
            self.assertTrue(answer["ok"], answer)
            self.assertNotEqual(answer["lease"], lease["lease"])
            self.assertNotEqual(peer.call("heartbeat").get("lease_state"), "active")
            self.assertFalse(peer.call("reserve", selectors=["price"], delivery="again")["ok"])
