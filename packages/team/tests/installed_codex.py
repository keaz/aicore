"""Opt-in macOS operator example. Talk directly to two installed Codex app servers.

Each instance performs its own filesystem and MCP operations. No turn,
provider login, gateway, model reply or scripted model response is needed.
"""
import base64
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import selectors
import subprocess
import time

from installed_clients import integrate
from shop import EDITS, TEAM, git, git_state
from test_gitcommit import GitProject
from test_matrix import snapshot


class Rejected(Exception):
    """A completed app-server error, distinct from a timeout or disconnect."""


class Codex:
    provider = "codex"

    def __init__(self, root, index=0, resume=None):
        self.root, self.index = root, index
        args = ["--resume", resume] if resume else []
        self.proc = subprocess.Popen(
            [TEAM, "client", root, "codex", "local", *args], cwd=root.parent,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            env={k: v for k, v in dict(os.environ, TEAM_LOCAL_MARKER="operator").items() if k not in (
                "OPENAI_API_KEY", "ANTHROPIC_API_KEY", "LIYANA_TEAM_MODEL", "LIYANA_TEAM_LOCAL_TOKEN")})
        self.seq = 0
        self.buffer = bytearray()

    def receive(self, deadline):
        with selectors.DefaultSelector() as wait:
            wait.register(self.proc.stdout, selectors.EVENT_READ)
            wait.register(self.proc.stderr, selectors.EVENT_READ)
            while b"\n" not in self.buffer:
                if time.monotonic() >= deadline:
                    raise TimeoutError("Codex local operation")
                for key, _ in wait.select(max(0, deadline - time.monotonic())):
                    part = os.read(key.fd, 65536)
                    if key.fileobj == self.proc.stderr:
                        if not part:
                            wait.unregister(key.fileobj)
                        continue  # Never persist paths, diagnostics or client output.
                    if not part:
                        raise EOFError("Codex local connection ended")
                    self.buffer.extend(part)
                    if len(self.buffer) > 4194304:
                        raise ValueError("Oversized app-server frame")
        frame, _, self.buffer = self.buffer.partition(b"\n")
        return json.loads(frame)

    def send(self, **frame):
        self.proc.stdin.write(json.dumps(frame).encode() + b"\n")
        self.proc.stdin.flush()

    def request(self, method, **params):
        self.seq += 1
        self.send(method=method, params=params, id=self.seq)
        deadline = time.monotonic() + 75
        while time.monotonic() < deadline:
            reply = self.receive(deadline)
            if "method" in reply:
                if "id" in reply:
                    self.send(id=reply["id"], error={"code": -32601, "message": "No interactive grant"})
                    raise RuntimeError("Unexpected client permission request")
                continue
            assert reply["id"] == self.seq
            if "error" in reply:
                raise Rejected(method, reply["error"]["code"])
            return reply["result"]
        raise TimeoutError(method)

    def start(self):
        self.config = self.receive(time.monotonic() + 90)
        assert self.config["mode"] == "managed" and self.config["operation"] == "local"
        assert self.config["client"] == "codex-cli 0.180.0" and self.config["root"] == str(self.root)
        self.work = Path(self.config["workspace"])
        assert not (self.work / ".git").exists()
        self.request("initialize", clientInfo=dict(name="liyana-team", version="1"), capabilities={})
        self.send(method="initialized", params={})
        session = self.request("thread/start", cwd=str(self.work), ephemeral=True, approvalPolicy="on-request")
        self.thread = session["thread"]["id"]
        server, = self.request("mcpServerStatus/list", detail="toolsAndAuthOnly")["data"]
        assert self.thread and server["name"] == "liyana" and server["serverInfo"]["name"] == "liyana-team"
        assert set(server["tools"]) == set(self.config["tools"])
        assert set(server["tools"]).isdisjoint({"liyana_approve", "liyana_publish", "liyana_commit"})
        status = self.tool("status")
        assert status["isolated"] and status["ready"] and status["role"] == "worker"
        assert status["participant"] == self.config["participant"] and status["catalog"] == self.config["catalog"]
        check = self.command("/bin/sh", "-c", 'test -z "$TEAM_LOCAL_MARKER$LIYANA_TEAM_LOCAL_TOKEN"')
        assert check["exitCode"] == 0
        return self

    def tool(self, operation, **args):
        reply = self.request("mcpServer/tool/call", threadId=self.thread, server="liyana",
                             tool="liyana_" + operation, arguments=args)
        result = reply.get("structuredContent") or json.loads(reply["content"][0]["text"])
        assert bool(reply.get("isError")) != result["ok"]
        return result

    def read(self, path):
        result = self.request("fs/readFile", path=str(self.work / path))
        return base64.b64decode(result["dataBase64"], validate=True)

    def write(self, path, data):
        self.request("fs/writeFile", path=str(self.work / path), dataBase64=base64.b64encode(data).decode())

    def command(self, *words):
        return self.request("command/exec", command=words, cwd=str(self.work), timeoutMs=20000,
                            sandboxPolicy=dict(type="externalSandbox", networkAccess="restricted"))

    def stop(self):
        if self.proc.stdin.closed:
            return
        try:
            self.proc.communicate(timeout=25)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.communicate(timeout=10)
            raise

    def propose(self):
        view = self.tool("view")
        assert view["draft"]["tree"] == self.config["tree"]
        for name, old, new in EDITS[self.index::2]:
            original = self.read(name)
            assert original.count(old.encode()) == 1
            content = original.replace(old.encode(), new.encode())
            self.write(name, content)
            assert self.read(name) == content
        note = f"note-{self.index}.md"
        result = self.command("/bin/sh", "-c", 'printf "worker %s\\n" "$1" > "$2"', "note", str(self.index), note)
        assert result["exitCode"] == 0 and self.read(note) == f"worker {self.index}\n".encode()
        assert (self.work / note).stat().st_mode & 0o777 == 0o600
        target = self.root / f"refused-{self.index}.md"
        try:
            self.write(target, b"refused\n")
        except Rejected:
            pass
        else:
            raise AssertionError("live edit succeeded")
        assert self.command("/bin/sh", "-c", 'echo refused > "$1"', "check", str(target))["exitCode"] != 0
        assert not target.exists()
        saved = self.tool("capture", tree=view["draft"]["tree"], delivery="collect")
        self.plan = self.tool("propose", tree=saved["draft"]["tree"], delivery="plan")
        assert self.plan["ok"] and self.plan["tree"] == saved["draft"]["tree"]


def shop_case(stack):
    case = GitProject()
    stack.callback(case.doCleanups)
    case.setUp()
    assert case.initial["worktrees"] == 1 and not git(case.root, "remote")
    return case


def pair():
    with ExitStack() as stack:
        case = shop_case(stack)
        initial = snapshot(case.root)
        tracked = set(git(case.root, "ls-tree", "-r", "--name-only", "HEAD").decode().splitlines())
        expected = {name: initial[name][1].decode() for name, _, _ in EDITS}
        for name, old, new in EDITS:
            expected[name] = expected[name].replace(old, new)
        peers = []
        for i in range(2):
            peer = Codex(case.root, i)
            stack.callback(peer.stop)
            peers.append(peer)
            expected[f"note-{i}.md"] = f"worker {i}\n"
        with ThreadPoolExecutor(max_workers=2) as pool:
            a, b = pool.map(Codex.start, peers)
            assert a.thread != b.thread and a.work != b.work
            assert a.config["participant"] != b.config["participant"]
            assert a.config["revision"] == b.config["revision"]
            assert a.tool("reserve", selectors=["price"], delivery="first")["ok"]
            conflict = b.tool("reserve", selectors=["price"], delivery="contend")
            assert not conflict["ok"] and conflict["error"]["kind"] == "lock_ownership"
            list(pool.map(Codex.propose, peers))
        result = integrate(case, peers, initial, tracked, expected, kind="codex-local", operation="local")
        for peer in peers:
            published = peer.tool("publication", request="commit")
            assert published["state"] == "committed" and published["git_tree"] == result["git_tree"]
            peer.stop()
            assert peer.proc.returncode == 0
        return result


def restart():
    with ExitStack() as stack:
        case = shop_case(stack)
        first = Codex(case.root)
        stack.callback(first.stop)
        first.start()
        who = first.config["participant"]
        original = case.host.endpoint["epoch"]
        protected = (case.root / "src/math.liy", case.root / ".git/index", case.store / "approval.json")
        for name in protected:
            try:
                first.write(name, b"denied")
            except Rejected:
                continue
            raise AssertionError("protected file was writable")
        assert not (case.store / "approval.json").exists()
        assert first.command("liyana", "fmt", str(protected[0]))["exitCode"] != 0
        assert protected[0].read_text() == case.original
        first.write("resume.md", b"preserved\n")
        saved = first.tool("capture", tree=first.config["tree"], delivery="collect")
        assert saved["ok"] and saved["changed"] == ["resume.md"]
        # Leave the app server's stdin open so only its watcher can end the session.
        first.proc.kill()
        first.proc.wait(10)
        with selectors.DefaultSelector() as wait:
            wait.register(first.proc.stdout, selectors.EVENT_READ)
            deadline = time.monotonic() + 10
            while True:
                assert time.monotonic() < deadline and wait.select(10)
                if not os.read(first.proc.stdout.fileno(), 65536):
                    break
        case.host.stop()
        case.connect()
        assert case.host.endpoint["epoch"] != original
        second = Codex(case.root, resume=who)
        stack.callback(second.stop)
        second.start()
        assert second.thread != first.thread and second.work == first.work
        assert second.config["participant"] == who and second.config["tree"] == saved["draft"]["tree"]
        prior = second.tool("request_status", delivery="collect")
        assert prior["state"] == "completed" and not prior["same_connection"]
        assert prior["result"]["draft"] == saved["draft"]
        data = second.read("resume.md")
        assert data == b"preserved\n" and not (case.root / "resume.md").exists()
        assert git_state(case.root) == case.initial
        second.stop()
        assert second.proc.returncode == 0
        return dict(kind="codex-local", account_calls=0, host_restart=True, launcher_loss=True,
                    deliveries_recovered=1, draft_sha256=hashlib.sha256(data).hexdigest())


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Do not disable assertions")
    for trial in (pair, restart):
        print(json.dumps(trial(), sort_keys=True), flush=True)
