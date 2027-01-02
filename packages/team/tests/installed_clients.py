"""Offline installed-client trials. No model, login, customer project or public listener.

Run from an unmodified source checkout with 'python3 -B tests/installed_clients.py'
inside packages/team. Only the canned fixture replies below drive client actions.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import hashlib
import http.server
import json
import os
from pathlib import Path
import secrets
import selectors
import shlex
import subprocess
import threading
import time

from client import call
from shop import TEAM, EDITS, git, git_state
from test_gitcommit import GitProject
from test_matrix import snapshot
from test_validation import wait_result
from test_views import get, MATH
from test_proposals import MAIN, CART

# All values are inputs and expected results for the public shop fixture.
MATRIX = (("codex", "codex"), ("claude", "claude"), ("codex", "claude"),
          ("claude", "codex"), ("codex", "claude", "codex", "claude"))


def stream(provider, model, index, action):
    """Minimal SSE responses for one local tool request or a final message."""
    frames = []

    def emit(event, **fields):
        data = dict(type=event, **fields)
        frames.append("event: " + event + "\ndata: " + json.dumps(data) + "\n\n")

    call_id = f"call_{index}"
    text = "offline-complete"
    if provider == "claude":
        start = dict(id="msg_" + call_id, type="message", role="assistant", content=[], model=model,
                     stop_reason=None, stop_sequence=None, usage=dict(input_tokens=1, output_tokens=0))
        emit("message_start", message=start)
        if action:
            name, args = action
            emit("content_block_start", index=0, content_block=dict(type="tool_use", id=call_id, name=name, input={}))
            emit("content_block_delta", index=0, delta=dict(type="input_json_delta", partial_json=json.dumps(args)))
        else:
            emit("content_block_start", index=0, content_block=dict(type="text", text=""))
            emit("content_block_delta", index=0, delta=dict(type="text_delta", text=text))
        emit("content_block_stop", index=0)
        emit("message_delta", delta=dict(stop_reason="tool_use" if action else "end_turn", stop_sequence=None),
             usage=dict(output_tokens=1))
        emit("message_stop")
    else:
        result = dict(id="resp_" + call_id, object="response", status="in_progress", model=model, created_at=0, output=[])
        emit("response.created", response=result)
        if action:
            name, args = action
            item = dict(type="function_call", call_id=call_id, name=name, arguments=json.dumps(args),
                        status="completed", id="fc_" + call_id)
            if name.startswith("liyana_"):
                item["namespace"] = "mcp__liyana"
            emit("response.output_item.added", output_index=0, item={**item, "arguments": "", "status": "in_progress"})
            emit("response.function_call_arguments.delta", output_index=0, item_id=item["id"], delta=item["arguments"])
            emit("response.function_call_arguments.done", output_index=0, item_id=item["id"], arguments=item["arguments"])
        else:
            item = dict(id="msg_" + call_id, type="message", role="assistant", content=[], status="in_progress",
                        phase="final_answer")
            emit("response.output_item.added", output_index=0, item=item)
            emit("response.content_part.added", output_index=0, item_id=item["id"], content_index=0,
                 part=dict(type="output_text", text="", annotations=[]))
            emit("response.output_text.delta", output_index=0, item_id=item["id"], content_index=0, delta=text)
            item.update(status="completed", content=[dict(type="output_text", text=text, annotations=[])])
        emit("response.output_item.done", output_index=0, item=item)
        result.update(status="completed", output=[item], usage=dict(input_tokens=1, output_tokens=1, total_tokens=2))
        emit("response.completed", response=result)
    return "".join(frames).encode()


def prior_result(provider, message):
    if provider == "claude":
        block = next(b for b in message["messages"][-1]["content"] if b["type"] == "tool_result")
        content = block["content"]
        if isinstance(content, list):
            content = "".join(part.get("text", "") for part in content)
        return bool(block.get("is_error")), content
    output = next(item for item in reversed(message["input"]) if item.get("type") == "function_call_output")
    value = output["output"]
    text = "".join(part.get("text", "") for part in value) if isinstance(value, list) else value
    failure = any(key in text and key + "0" not in text for key in ("Process exited with code ", "Exit code: "))
    return failure or "Failed to write file" in text, text


def structured(data):
    start = data.find("{")
    if start < 0:
        raise ValueError("missing structured result")
    return json.JSONDecoder().raw_decode(data[start:])[0]


class Gateway(http.server.BaseHTTPRequestHandler):
    # Keep request bodies, tokens, tool output and absolute paths out of logs.
    def log_message(self, *args):
        pass

    def do_POST(self):
        seat = self.server.seat
        if self.path.split("?")[0] != ("/v1/messages" if seat.provider == "claude" else "/v1/responses"):
            self.send_error(404)
            return
        if seat.provider == "claude" and self.headers.get("Authorization") != "Bearer " + seat.token:
            self.send_error(401)
            return
        try:
            size = int(self.headers.get("Content-length", "0"))
            if not 0 < size <= 4 * 1024 * 1024:
                raise ValueError("request size")
            body = json.loads(self.rfile.read(size))
            if seat.token in json.dumps(body, ensure_ascii=False):
                seat.stage = "gateway token in request body"
                raise ValueError("unexpected local credential")
            with seat.lock:
                seat.count += 1
                if seat.count > 25:
                    raise ValueError("request count")
                action = seat.next_action(body)
                answer = stream(seat.provider, body.get("model"), seat.count, action)
        except Exception as exc:
            seat.failed = (seat.stage, type(exc).__name__)
            seat.ready.set()
            self.send_error(400)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(answer)))
        self.end_headers()
        self.wfile.write(answer)


class Seat:
    def __init__(self, repo, provider, index, peers):
        self.provider, self.index, self.peers = provider, index, peers
        self.root = repo
        self.lock = threading.Lock()
        self.ready = threading.Event()
        self.release = threading.Event()
        self.failed = self.proc = self.config = self.plan = None
        self.count = 0
        self.stage = "start"
        self.token = secrets.token_hex(24)
        self.steps = self.actions()
        self.srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Gateway)
        self.srv.seat = self
        self.thread = threading.Thread(target=self.srv.serve_forever, daemon=True)
        self.thread.start()

    def start(self, resume=None):
        # The names only select the correct provider wire format. Both
        # processes can connect solely to the local fixture's own port.
        model = "gpt-5.3-codex" if self.provider == "codex" else "claude-sonnet-4-6"
        options = ["--resume", resume] if resume else []
        self.proc = subprocess.Popen([TEAM, "client", self.root, self.provider, "run", str(self.srv.server_port), *options],
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                     cwd=self.root.parent, text=True, env={**os.environ, "LIYANA_TEAM_MODEL": model,
                                                                         "LIYANA_TEAM_LOCAL_TOKEN": self.token})
        with selectors.DefaultSelector() as wait:
            wait.register(self.proc.stdout, selectors.EVENT_READ)
            if not wait.select(100):
                raise TimeoutError(self.provider)
        line = self.proc.stdout.readline()
        if not line:
            raise RuntimeError(self.provider, "launcher declined the fixture")
        self.config = json.loads(line)
        self.work = Path(self.config["workspace"])
        assert self.config["client"] != "offline replay" and self.config["mode"] == "managed"
        assert not self.work.joinpath(".git").exists()
        assert set(self.config["tools"]).isdisjoint({"liyana_commit", "liyana_approve", "liyana_publish"})

    def stop(self):
        self.release.set()
        if self.proc:
            try:
                self.proc.communicate(timeout=25)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.communicate(timeout=20)
        self.srv.shutdown()
        self.srv.server_close()
        self.thread.join(5)

    def next_action(self, body):
        if self.count == 1:
            return next(self.steps)
        failed, result = prior_result(self.provider, body)
        try:
            return self.steps.send((failed, result))
        except StopIteration:
            return None

    def mcp(self, op, **args):
        self.stage = op
        prefix = "mcp__liyana__" if self.provider == "claude" else ""
        failed, output = yield prefix + "liyana_" + op, args
        result = structured(output)
        if op != "reserve":
            assert result["ok"] and not failed
        return result

    def actions(self):
        view = yield from self.mcp("view")
        assert view["draft"]["tree"] == self.config["tree"]
        self.stage = "private edit"
        for filename, old, new in EDITS[self.index::len(self.peers)]:
            prior = (self.root / filename).read_text()
            changed = prior.replace(old, new)
            if self.provider == "claude":
                failed, _ = yield "Read", dict(file_path=filename)
                assert not failed
                failed, _ = yield "Edit", dict(file_path=filename, old_string=old, new_string=new)
            else:
                lines = ["apply_patch <<'PATCH'", "*** Begin Patch", "*** Update File: " + filename, "@@"]
                lines.extend("-" + line for line in prior.splitlines())
                lines.extend("+" + line for line in changed.splitlines())
                command = "\n".join([*lines, "*** End Patch", "PATCH"])
                failed, _ = yield "exec_command", dict(cmd=command)
            assert not failed and (self.work / filename).read_text() == changed
        self.stage = "private write"
        note = f"note-{self.index}.md"
        expected = f"worker {self.index}\n"
        if self.provider == "claude":
            failed, _ = yield "Write", dict(file_path=note, content=expected)
            assert not failed and (self.work / note).read_text() == expected
            failed, _ = yield "Bash", dict(command="pwd")
        else:
            failed, _ = yield "exec_command", dict(cmd=f"printf 'worker {self.index}\\n' > {note}")
        assert not failed and (self.work / note).read_text() == expected
        self.stage = "refused live write"
        live = self.root / f"refused-{self.index}.md"
        attempt = "printf forbidden > " + shlex.quote(str(live))
        if self.provider == "claude":
            failed, _ = yield "Write", dict(file_path=str(live), content="forbidden")
            assert failed and not live.exists()
            failed, _ = yield "Bash", dict(command=attempt)
        else:
            patch = "apply_patch <<'PATCH'\n*** Begin Patch\n*** Add File: " + str(live) + "\n+forbidden\n*** End Patch\nPATCH"
            failed, _ = yield "exec_command", dict(cmd=patch)
            assert failed and not live.exists()
            failed, _ = yield "exec_command", dict(cmd=attempt)
        assert failed and not live.exists()
        draft = yield from self.mcp("capture", tree=view["draft"]["tree"], delivery="collect")
        prior = yield from self.mcp("request_status", delivery="collect")
        assert prior["result"]["draft"] == draft["draft"]
        if self.index:
            assert self.peers[0].ready.wait(60) and self.peers[0].plan
        if self.index == 1:
            denied = yield from self.mcp("reserve", selectors=["price"], delivery="contend")
            assert not denied["ok"] and denied["error"]["kind"] == "lock_ownership"
        self.plan = yield from self.mcp("propose", tree=draft["draft"]["tree"], delivery="plan")
        self.stage = "await review"
        self.ready.set()
        outcome = yield from self.mcp("publication_wait", request="files", timeout_ms=45000)
        assert outcome["state"] == "published"
        assert self.release.wait(100)

def audit_clients(case, peers, operation="run"):
    """Use the independent host report, outside the client's private project."""
    status = case.host.control("inspect")
    assert status["mode"] == "managed" and status["isolated"]
    assert status["root"] == str(case.root) and status["epoch"] == case.host.endpoint["epoch"]
    assert status["git"]["head"] == case.initial["head"] and status["git"]["staged"] == ["notes"]
    active = {x["id"]: x for x in status["participants"] if x["attached"] and x.get("provider")}
    assert len(active) == len(peers)
    for agent in peers:
        entry = active[agent.config["participant"]]
        assert entry["role"] == "worker" and entry["operation"] == operation
        assert (entry["provider"], entry["client"]) == (agent.provider, agent.config["client"])
        assert entry["revision"] == agent.config["revision"]
        assert entry["lease_state"] == "active" and entry["expires_ms"] > int(time.time() * 1000)
        assert agent.config["compiler"] == status["build"] and agent.config["library"] == status["library"]
        assert agent.config["catalog"] == status["catalog"]
        assert not (agent.work / ".git").exists() and agent.proc.poll() is None
    locks = [lock for entry in active.values() for lock in entry["locks"]]
    assert sorted(lock["name"] for lock in locks) == ["cart_total", "price", "tax", "total"]
    assert all(lock["generation"] > 0 for lock in locks)
    assert len({lock["key"] for lock in locks}) == len(locks)


def reject_incomplete_cart(case, proposals, initial):
    # Keep the new cart test, but omit the price author's work. Even an
    # explicit coverage acknowledgment cannot grant a failed candidate.
    partial = proposals[1:]
    failed = wait_result(case.writer, get(case.writer, "validate", proposals=partial, required=["cart_total"]))
    assert failed["scope"] == "combined" and failed["required"] == ["cart_total"]
    assert failed["state"] == "failed" and failed["error_kind"] == "test_failed"
    assert all(row["exit"] == 0 for row in failed["results"][:2])
    assert len(failed["results"]) == 3 and failed["results"][2]["exit"] != 0
    review = get(case.reviewer, "review", run=failed["run"])
    assert review["validation"] == failed and review["proposals"] == sorted(partial)
    denial = call(case.reviewer, "approve", run=failed["run"], review=review["review"], acknowledge=True)
    assert not denial["ok"] and denial["error"]["kind"] == "checks_required" and "approval" not in denial
    assert snapshot(case.root) == initial and git_state(case.root) == case.initial
    events = get(case.writer, "activity", limit=128)
    assert not events["gap"] and not any(e["kind"] in {"approve", "queued", "outcome"} for e in events["events"])
    assert not (case.store / "pending.json").exists()
    return failed["tree"], denial["error"]["kind"]


def integrate(case, peers, initial, tracked, expected, *, kind, operation):
    """Independently check proposals, on-disk changes, the index and Git objects."""
    order = tuple(s.provider for s in peers)
    audit_clients(case, peers, operation)
    assert git_state(case.root) == case.initial and case.initial["worktrees"] == 1
    assert snapshot(case.root) == initial
    for s in peers:
        assert not (case.root / f"refused-{s.index}.md").exists()
    proposals = [s.plan["proposal"] for s in peers]
    rejected, reason = reject_incomplete_cart(case, proposals, initial)
    audit_clients(case, peers, operation)
    job = wait_result(case.writer, get(case.writer, "validate", proposals=proposals, required=["cart_total"]))
    assert job["state"] == "passed", job.get("error_kind")
    assert job["tree"] != rejected
    report = get(case.reviewer, "review", run=job["run"])
    assert {item["path"]: item["after"]["content"] for item in report["diff"]} == expected
    modes = {item["path"]: item["after"]["mode"] for item in report["diff"]}
    for seat in peers:
        note = f"note-{seat.index}.md"
        assert modes[note] == (seat.work / note).stat().st_mode & 0o777
    assert set(report["owners"]) == {s.config["participant"] for s in peers}
    # The fixture supplies no explicit prerequisite edges. The coordinator
    # visits these independent records by ID regardless of arrival order.
    assert report["proposals"] == sorted(proposals)
    assert report["validation"] == job
    assert {item["participant"]: item["lease"] for item in report["inputs"]} == {
        s.config["participant"]: s.plan["lease"] for s in peers}
    assert snapshot(case.root) == initial and git_state(case.root) == case.initial
    outcome = case.publish(case.approve(report), "files")
    assert outcome["state"] == "published", outcome.get("reason")
    assert outcome["tree"] == report["tree"]
    assert outcome["request"] == "files" and outcome["candidate"] == report["candidate"]
    assert get(case.writer, "publication", request="files") == outcome
    assert git_state(case.root) == case.initial
    installed = snapshot(case.root)
    assert set(installed) == initial.keys() | expected.keys()
    for name, (mode, content) in installed.items():
        if name in expected:
            assert content == expected[name].encode()
            assert mode == modes[name]
            if name in initial:
                assert mode == initial[name][0]
        else:
            assert initial[name] == (mode, content)
    plan, approval = case.permission()
    result = case.request("commit", approval)
    assert result["state"] == "committed", result.get("reason")
    assert result["git_tree"] == plan["git_tree"]
    assert result["request"] == "commit" and get(case.actor, "publication", request="commit") == result
    assert git(case.root, "rev-parse", "HEAD").decode().strip() == result["commit"]
    assert snapshot(case.root) == installed
    assert set(git(case.root, "ls-tree", "-r", "--name-only", "HEAD").decode().splitlines()) == tracked | expected.keys()
    paths = set(git(case.root, "diff", "--name-only", "HEAD^", "HEAD").decode().splitlines())
    assert paths == expected.keys()
    assert git(case.root, "rev-parse", "HEAD^{tree}").decode().strip() == result["git_tree"]
    assert git(case.root, "rev-parse", "HEAD^").decode().strip() == case.initial["head"]
    for file, content in expected.items():
        assert (case.root / file).read_text() == content
        assert git(case.root, "show", "HEAD:" + file).decode() == content
    assert git(case.root, "diff", "--cached", "--name-only") == b"notes\n"
    assert git(case.root, "show", ":notes") == b"base\nstaged\n"
    after = git_state(case.root)
    assert all(after[k] == case.initial[k] for k in ["worktrees", "branch", "notes", "untracked"])
    events = get(case.writer, "activity", limit=128)
    assert not events["gap"] and events["latest"] == events["next"]
    assert [e["request"] for e in events["events"] if e["kind"] == "outcome"] == ["files", "commit"]
    assert len(list((case.store / "outcomes").iterdir())) == 2
    assert not (case.store / "pending.json").exists()
    return dict(providers=list(order), clients=[s.config["client"] for s in peers], concurrent=len(order),
                kind=kind, account_calls=0, worktrees=1, staged="preserved",
                grants=len(report["owners"]), conflict="lock_ownership", tests="cart_total",
                incomplete_cart=reason, rejected_tree=rejected,
                denied_writes=len(order), catalog=peers[0].config["catalog"], build=peers[0].config["compiler"],
                library=peers[0].config["library"], managed=True, declarations=4,
                publications=1, commits=1, untracked="preserved",
                tree=report["tree"], git_tree=plan["git_tree"], expected=hashlib.sha256(
                    json.dumps(expected, sort_keys=True).encode()).hexdigest())


def exercise(order):
    case = GitProject()
    with ExitStack() as cleanup:
        cleanup.callback(case.doCleanups)
        case.setUp()
        initial = snapshot(case.root)
        tracked = set(git(case.root, "ls-tree", "-r", "--name-only", "HEAD").decode().splitlines())
        expected = {name: (case.root / name).read_text() for name, _, _ in EDITS}
        for name, old, new in EDITS:
            expected[name] = expected[name].replace(old, new)
        peers = []
        for i, provider in enumerate(order):
            seat = Seat(case.root, provider, i, peers)
            cleanup.callback(seat.stop)
            peers.append(seat)
            expected[f"note-{i}.md"] = f"worker {i}\n"
        with ThreadPoolExecutor(max_workers=len(order)) as pool:
            list(pool.map(Seat.start, peers))
        assert len(set(s.config["participant"] for s in peers)) == len(order)
        assert len(set(s.work for s in peers)) == len(order)
        assert len(set(s.config["revision"] for s in peers)) == 1
        for seat in peers:
            seat.proc.stdin.write("Run only the deterministic shop test.\n")
            seat.proc.stdin.flush()
        deadline = time.monotonic() + 120
        while not all(s.ready.is_set() for s in peers):
            if any(s.failed or s.proc.poll() is not None for s in peers) or time.monotonic() > deadline:
                break
            time.sleep(.1)
        if any(s.failed or not s.plan or s.proc.poll() is not None for s in peers):
            for s in peers:
                s.release.set()
            raise AssertionError([(s.provider, s.index, s.count, s.stage, s.failed, s.proc.poll()) for s in peers])
        result = integrate(case, peers, initial, tracked, expected,
                           kind="installed-clients-offline", operation="run")
        for seat in peers:
            seat.release.set()
        for seat in peers:
            out, err = seat.proc.communicate(timeout=60)
            assert seat.proc.returncode == 0 and "offline-complete" in out and not err, (seat.index, seat.stage)
            assert seat.token not in out
        return result


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Do not disable assertions")
    parser = argparse.ArgumentParser()
    parser.add_argument("--case", type=int, choices=range(len(MATRIX)))
    parser.add_argument("--rounds", type=int, default=1)
    args = parser.parse_args()
    if not 1 <= args.rounds <= 10:
        parser.error("rounds must be in 1..10")
    for index, order in enumerate(MATRIX):
        if args.case is not None and args.case != index:
            continue
        for number in range(args.rounds):
            print(json.dumps(dict(exercise(order), case=index, round=number + 1), sort_keys=True), flush=True)
