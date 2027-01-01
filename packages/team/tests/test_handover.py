"""History retention, private draft handover and audit redaction."""
import json
import os
from pathlib import Path
import unittest

from client import call, Coordinator, send
from mcp_client import Pipe
from test_publication import Project
from test_validation import managed
from test_views import get, save, read, MATH


class Activity(Project):
    options = dict(LIYANA_TEAM_HISTORY="8")

    def test_retention_draft_replacement_and_generation(self):
        secret = "do not copy these words"
        view = get(self.a, "view")
        held = get(self.a, "reserve", selectors=["price"])
        for i in range(12):
            view = save(self.a, view, "private.md", secret + str(i))
        before = self.host.endpoint["address"]
        self.host.proc.kill()
        self.host.proc.wait()
        self.host = Coordinator(self.root, managed=True, env=self.options)
        self.addCleanup(self.host.stop)
        managed(self.host)
        self.assertFalse(Path(before).parent.exists())
        old = send(self.host.endpoint["address"], dict(grant=self.a["grant"], request={"op": "status"}))
        self.assertEqual(old["error"]["kind"], "retired_connection")
        newcomer = self.host.join()
        with Pipe(self.parent, newcomer) as peer:
            status = peer.call("handover", after=0, limit=2)
            self.assertTrue(status["gap"])
            self.assertEqual(len(status["events"]), 2)
            previous = next(person for person in status["workers"] if person["participant"] == self.a["grant"]["id"])
            self.assertFalse(previous["attached"])
            self.assertTrue(previous["draft"])
            self.assertNotIn("view", previous)
            next_page = peer.call("activity", after=status["next"])
            self.assertFalse(next_page["gap"])
            self.assertEqual(next_page["next"], next_page["latest"])
            self.assertEqual(len(next_page["events"]), 6)
            for value in [status, next_page]:
                self.assertNotIn(secret, str(value))
                self.assertNotIn(self.a["grant"]["key"], str(value))
                self.assertNotIn(str(self.root), str(value))
                self.assertNotIn("private.md", str(value))
            self.assertFalse(peer.call("activity", after=999999)["ok"])
        replacement = self.host.join(resume=self.a["grant"]["id"], label="replacement")
        self.assertEqual(get(replacement, "view")["draft"], view["draft"])
        self.assertEqual(read(replacement, "private.md")["private.md"], secret + "11")
        new = get(replacement, "reserve", selectors=["price"])
        self.assertNotEqual(new["lease"], held["lease"])
        self.assertFalse(call(replacement, "release", lease=held["lease"])["ok"])

    def test_a_published_request_survives_activity_compaction(self):
        report = self.prepare()
        get(self.a, "review.request", run=report["run"])
        key = self.approve(report)
        saved = self.publish(key)
        self.assertEqual(saved["state"], "published")
        events = get(self.reviewer, "activity")["events"]
        self.assertEqual([r["kind"] for r in events][-4:], ["review.request", "approve", "queued", "outcome"])
        result = [r for r in events if r["kind"] == "outcome"]
        self.assertEqual(len(result), 1)
        self.assertEqual(result[0]["tree"], saved["tree"])
        self.assertNotIn(self.price, json.dumps(events))
        view = get(self.a, "view")
        for i in range(10):
            view = save(self.a, view, "discard.md", str(i))
        self.assertNotIn("outcome", str(get(self.a, "activity")))
        self.assertEqual(self.publish(key), saved)
        self.assertEqual(get(self.a, "publication", request="publish"), saved)


if __name__ == "__main__":
    unittest.main()
