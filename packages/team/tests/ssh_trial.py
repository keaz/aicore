"""Two-machine test. The SSH client never receives the host ticket or a checkout."""
import hashlib
import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import time

from mcp_client import Pipe, ticket_file

MATH = "src/math.liy"


def host():
    from client import Coordinator
    from shop import shop, git_state, TEAM
    from test_views import get, save
    from test_proposals import propose
    from test_publication import settled
    from test_validation import wait_result

    with TemporaryDirectory() as tmp:
        folder = Path(tmp).resolve()
        root = shop(folder / "shop")
        initial = git_state(root)
        assert initial["worktrees"] == 1
        with Coordinator(root, managed=True) as owner:
            local, reviewer, writer = owner.join(), owner.join("reviewer"), owner.join("integrator")
            original = (root / MATH).read_text()
            change = original.replace("2 * units", "3 * units - 2")
            view = get(local, "view")
            ours = propose(local, save(local, view, MATH, change))
            remote = owner.control("remote.enroll", role="worker")
            who = remote["grant"]["id"]
            ticket = ticket_file(folder, remote)
            print(json.dumps(dict(command=[str(TEAM), "relay", str(ticket)], base=view["revision"])), flush=True)

            def await_event(kind):
                until = time.monotonic() + 55
                while time.monotonic() < until:
                    get(local, "heartbeat")
                    for event in get(local, "activity")["events"]:
                        if event["participant"] == who and event["kind"] == kind:
                            return event
                    time.sleep(.25)
                raise TimeoutError(kind)

            other = await_event("propose")
            proposals = [ours["proposal"], other["proposal"]]
            check = wait_result(writer, get(writer, "validate", proposals=proposals, required=["cart_total"]))
            report = get(reviewer, "review", run=check["run"])
            assert set(report["owners"]) == {who, local["grant"]["id"]}
            expected = change.replace("    units\n", "    2 * units - 2\n")
            assert len(report["diff"]) == 1 and report["diff"][0]["path"] == MATH
            assert report["diff"][0]["after"]["content"] == expected
            approval = get(reviewer, "approve", run=check["run"], review=report["review"])
            get(writer, "publish", request="ssh-shop", approval=approval["approval"])
            outcome = settled(writer, "ssh-shop")
            assert outcome["state"] == "published", outcome
            await_event("discard")
            assert (root / MATH).read_text() == expected
            assert git_state(root) == initial
            events = get(local, "activity")["events"]
            assert len([e for e in events if e["kind"] == "outcome"]) == 1
            print(json.dumps(dict(revision=outcome["revision"], state=outcome["state"], worktrees=1,
                                  index_unchanged=True, sha256=hashlib.sha256(expected.encode()).hexdigest())))


def client(transport):
    with TemporaryDirectory() as tmp:
        directory = Path(tmp)
        with Pipe(directory, None, command=transport) as pipe:
            assert pipe.call("status")["relay"]
            view = pipe.call("view")
            denied = pipe.call("reserve", selectors=["price"], delivery="try-price")
            assert denied["error"]["kind"] == "lock_ownership", denied
            source = pipe.call("read", paths=[MATH])["contents"][MATH]
            change = source.replace("    units\n", "    2 * units - 2\n")
            args = dict(path=MATH, content=change, tree=view["draft"]["tree"], delivery="save-tax")
            pipe.start("tools/call", dict(name="liyana_edit", arguments=args))
            # Ignore the reply, disconnect and reconcile through another SSH process.
        with Pipe(directory, None, command=transport) as pipe:
            saved = pipe.call("request_status", delivery="save-tax")["result"]
            draft = saved["draft"]["tree"]
            plan = pipe.call("propose", tree=draft, delivery="plan-tax")
            assert plan["ok"] and plan["selectors"] == ["function shop.math.tax"]
            until = time.monotonic() + 75
            while time.monotonic() < until:
                pipe.call("heartbeat")
                result = pipe.call("publication", request="ssh-shop")
                if result.get("state") == "published":
                    break
                time.sleep(.25)
            else:
                raise TimeoutError("ssh-shop")
            assert "error" in pipe.invoke("commit", request="forbidden")
            assert pipe.call("discard", tree=draft, id=view["id"], delivery="done")["ok"]
            assert not list(directory.iterdir())
            print(json.dumps(dict(base=view["revision"], revision=result["revision"], state=result["state"],
                                  conflict=denied["error"]["kind"], lost_reply="recovered", local_files=0)))


if __name__ == "__main__":
    if sys.argv[1:] == ["host"]:
        host()
    elif len(sys.argv) >= 3 and sys.argv[1] == "client":
        client(sys.argv[2:])
    else:
        sys.exit("Usage: ssh_trial.py host | client ssh -T <restricted-host>")
