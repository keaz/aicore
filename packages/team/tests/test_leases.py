"""Real expiry with two worker processes. No override of the server clock."""
import multiprocessing
from pathlib import Path
import time
from tempfile import TemporaryDirectory
import unittest

from client import Coordinator, call
from shop import shop, git_state
from test_views import get, save, read


def alive(member, pipe):
    try:
        pipe.send(get(member, "reserve", selectors=["price", "price"]))
        while not pipe.poll(1):
            get(member, "heartbeat")
    finally:
        pipe.close()


def disappears(member, pipe):
    pipe.send(get(member, "reserve", selectors=["tax"]))
    pipe.close()


class Leases(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory(prefix="owner clock ")
        self.addCleanup(temp.cleanup)
        self.root = shop(Path(temp.name).resolve() / "project")
        self.original = git_state(self.root)
        self.server = Coordinator(self.root, env={"LIYANA_TEAM_LEASE_MS": "12000"})
        self.addCleanup(self.server.stop)
        self.assertTrue(self.server.ready())
        self.a = self.server.join(transport="daemon", label="shared")
        self.b = self.server.join(label="shared")

    def test_atomic_reserve_pause_and_reassign(self):
        prior = get(self.a, "reserve", selectors=["tax"])["locks"]
        second = get(self.b, "reserve", selectors=["price", "price"])
        self.assertEqual(len(second["locks"]), 1)
        for missing in ["price", "missing"]:
            response = call(self.a, "reserve", selectors=["total", missing])
            self.assertFalse(response["ok"])
            self.assertTrue(response["blockers"])
            self.assertEqual(get(self.a, "heartbeat")["locks"], prior)
        self.assertEqual(len(get(self.b, "reserve", selectors=["total"])["locks"]), 1)
        self.assertEqual(self.server.control("pause")["state"], "paused")
        self.assertEqual(self.server.control("resume")["state"], "ready")
        self.assertEqual(get(self.a, "heartbeat")["lease_state"], "paused")
        grant = get(self.b, "reserve", selectors=["price"])
        self.assertNotEqual(grant["lease"], second["lease"])
        self.assertEqual(call(self.b, "release", lease=second["lease"])["error"]["kind"], "stale_generation")
        self.assertEqual(get(self.b, "heartbeat")["locks"], grant["locks"])
        get(self.b, "release", lease=grant["lease"])
        self.assertTrue(get(self.a, "reserve", selectors=["price", "total", "tax"])["ok"])
        self.assertEqual(git_state(self.root), self.original)

    def test_live_renewal_lost_heartbeat_and_late_reply(self):
        save(self.b, get(self.b, "view"), "mine.txt", "retained")
        context = multiprocessing.get_context("spawn")
        pipes = []
        for participant, run in [(self.a, alive), (self.b, disappears)]:
            first, second = context.Pipe()
            self.addCleanup(first.close)
            child = context.Process(target=run, args=(participant, second), daemon=True)
            child.start()
            second.close()
            self.addCleanup(child.join, 5)
            self.addCleanup(lambda proc=child: proc.terminate() if proc.is_alive() else None)
            self.assertTrue(first.poll(20))
            pipes.append((child, first, first.recv()))
        (healthy, stop, earlier), (lost, _, expired) = pipes
        lost.join(5)
        self.assertEqual(lost.exitcode, 0)
        deadline = time.monotonic() + 16
        while True:
            observed = get(self.a, "heartbeat")
            self.assertEqual(observed["lease_state"], "active")
            if observed["lease"] != earlier["lease"]:
                break
            if time.monotonic() > deadline:
                self.fail("active grant not renewed")
            time.sleep(0.4)
        self.assertEqual(len(observed["locks"]), 1)
        self.assertEqual(observed["locks"][0]["handle"], earlier["locks"][0]["handle"])
        self.assertGreater(observed["locks"][0]["generation"], earlier["locks"][0]["generation"])
        self.assertFalse(call(self.a, "release", lease=earlier["lease"])["ok"])
        late = get(self.b, "heartbeat")
        self.assertIn(late["lease_state"], ["unreachable", "expired"])
        self.assertEqual(late["locks"], [])
        stop.send("stop")
        healthy.join(5)
        self.assertEqual(healthy.exitcode, 0)
        new = get(self.a, "reserve", selectors=["tax"])
        self.assertNotEqual(new["locks"][0]["handle"], expired["locks"][0]["handle"])
        self.assertFalse(call(self.b, "release", lease=expired["lease"])["ok"])
        self.assertEqual(get(self.b, "heartbeat")["owners"][0]["owner"], new["session_id"])
        self.assertEqual(read(self.b, "mine.txt")["mine.txt"], "retained")
        self.assertEqual(len(get(self.a, "heartbeat")["locks"]), 2)
        self.assertEqual(git_state(self.root), self.original)


if __name__ == "__main__":
    unittest.main()
