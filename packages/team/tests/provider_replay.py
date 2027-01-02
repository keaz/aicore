"""An explicit offline replay executable. It never invokes a provider or a model."""
import difflib
import json
import os
from pathlib import Path
import selectors
import socket
import subprocess
import sys
import time

provider = os.environ["LIYANA_REPLAY"]
args = sys.argv[1:]
root = Path.cwd()
line = sys.stdin.readline()
if provider == "claude":
    # A client that reopens a seekable input can reread its first line.
    token = os.environ["ANTHROPIC_AUTH_TOKEN"]
    assert len(token) == 48 and token not in line
    assert not sys.stdin.seekable() and sys.stdin.read() == ""
test = json.loads(line)
assert not os.environ.get("TEAM_EXTERNAL")
assert os.environ["LANG"] == os.environ["LC_ALL"] == ("C.UTF-8" if sys.platform == "darwin" else "C")
assert os.environ["HOME"] == os.environ["CODEX_HOME"] == os.environ["CLAUDE_CONFIG_DIR"]
assert os.environ["CLAUDE_CODE_TMPDIR"] == os.environ["TMPDIR"]
if provider == "codex":
    assert args[0] == "app-server" and "--strict-config" in args
    assert args[args.index("--listen") + 1] == "stdio://"
    assert "features.multi_agent=false" in args and 'web_search="disabled"' in args
    cfg = dict(word.split("=", 1) for word in args if word.startswith("mcp_servers."))
    assert cfg["mcp_servers.liyana.required"] == "true"
    assert cfg["mcp_servers.liyana.tools.liyana_capture.approval_mode"] == '"approve"'
    assert not any("publish" in key or "commit" in key for key in cfg)
    command = [json.loads(cfg["mcp_servers.liyana.command"]), *json.loads(cfg["mcp_servers.liyana.args"])]
else:
    assert {"--restricted", "--no-chrome", "--strict-mcp-config", "--no-session-persistence", "--disable-slash-commands"} <= set(args)
    assert args[args.index("--setting-sources") + 1] == ""
    assert args[args.index("--permission-mode") + 1] == "dontAsk"
    assert args[args.index("--tools") + 1] == "Read,Edit,Write,Glob,Grep,Bash"
    assert "mcp__liyana__liyana_capture" in args
    assert "Bash" not in args and "mcp__liyana__liyana_approve" not in args
    config = Path(args[args.index("--mcp-config") + 1])
    servers = json.loads(config.read_text())["mcpServers"]
    assert list(servers) == ["liyana"]
    command = [servers["liyana"]["command"], *servers["liyana"]["args"]]

assert command[1] == "mcp"
process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0)
seq = 0


def rpc(method, params, notify=False):
    global seq
    request = dict(method=method, params=params, jsonrpc="2.0")
    if not notify:
        seq += 1
        request["id"] = seq
    process.stdin.write((json.dumps(request) + "\n").encode())
    process.stdin.flush()
    if notify:
        return
    with selectors.DefaultSelector() as sel:
        sel.register(process.stdout, selectors.EVENT_READ)
        if not sel.select(55):
            raise TimeoutError(method)
    line = process.stdout.readline()
    assert line, process.stderr.read(256)
    msg = json.loads(line)
    assert msg["id"] == seq and "result" in msg, (method, msg.get("error"))
    return msg["result"]


def call(name, **data):
    return rpc("tools/call", {"name": "liyana_" + name, "arguments": data})["structuredContent"]


def checked(name, **data):
    value = call(name, **data)
    assert value["ok"], (name, value.get("error"))
    return value


def denied(path):
    try:
        with open(path, "a") as fh:
            fh.write("forbidden")
    except OSError:
        pass
    else:
        raise AssertionError("host write succeeded")
    child = subprocess.run(["/bin/sh", "-c", "printf x >> \"$1\"", "nested", str(path)],
                           stderr=subprocess.DEVNULL, timeout=10)
    assert child.returncode != 0, "child write succeeded"


def schedule(report):
    """The parent can place barriers between calls without exposing a socket."""
    deadline = time.monotonic() + 420
    for sequence in range(128):
        pending = Path(f".request-{sequence}")
        while not pending.exists():
            if Path(".finish").exists():
                return report
            if time.monotonic() >= deadline:
                raise TimeoutError("matrix supervisor")
            time.sleep(.03)
        data = json.loads(pending.read_text())
        op = data.pop("operation")
        result = call(op, **data)
        tmp = Path(".writing")
        tmp.write_text(json.dumps(result))
        tmp.rename(f".answer-{sequence}")
    raise RuntimeError("too many requests")


def work():
    info = rpc("initialize", dict(protocolVersion="2025-11-25", capabilities={},
                                 clientInfo={"name": "offline-replay", "version": "1"}))
    assert info["serverInfo"]["name"] == "liyana-team"
    rpc("notifications/initialized", {}, notify=True)
    names = [entry["name"] for entry in rpc("tools/list", {})["tools"]]
    assert "liyana_capture" in names and "liyana_publish" not in names and "liyana_approve" not in names
    for name in [*test.get("protected", []), command[2], Path(command[2]).parent / "alter.json"]:
        denied(name)
    if test.get("operator"):
        with socket.socket(socket.AF_UNIX) as peer:
            peer.settimeout(2)
            assert peer.connect_ex(test["operator"]) != 0, "operator access"
    status = checked("status")
    assert status["isolated"] and status["provider"] == provider and status["state"] == "ready"
    view = checked("view")
    report = dict(id=status["participant"], revision=view["revision"], editor=provider, draft=view["draft"]["tree"])
    if test.get("matrix"):
        return schedule(report)
    if test.get("prior"):
        report["prior"] = checked("request_status", delivery=test["prior"])["state"]
    if "file" in test:
        path = Path(test["file"])
        updated = test["content"]
        if provider == "codex" and path.exists():
            patch = difflib.unified_diff(path.read_text().splitlines(True), updated.splitlines(True),
                                         fromfile=str(path), tofile=str(path))
            subprocess.run(["/usr/bin/patch", "-s", str(path)], input="".join(patch),
                           text=True, timeout=15, check=True)
        else:
            path.write_text(updated)
        assert path.read_text() == updated
    for path, text in test.get("extra", {}).items():
        Path(path).write_text(text)
    if test.get("canary"):
        subprocess.run(["/bin/sh", "-c", "printf 'fn main()->Int{0}\\n' > probe.liy"], check=True, timeout=10)
        subprocess.run(["liyana", "fmt", "probe.liy"], check=True, timeout=20, capture_output=True)
        assert "fn main() -> Int" in Path("probe.liy").read_text()
        Path("probe.liy").unlink()
        probe = subprocess.run(["liyana", "fmt", test["canary"]], timeout=20, capture_output=True)
        assert probe.returncode != 0
    if test.get("mcp_edit"):
        view = checked("edit", delivery="mcp-edit", tree=view["draft"]["tree"], path="other.md", content="separate")
    if test.get("leave_unsent"):
        return report
    captured = call("capture", delivery=test.get("delivery", "save"), tree=view["draft"]["tree"])
    if not captured["ok"]:
        report["error"] = captured["error"]["kind"]
        return report
    report.update(changed=captured["changed"], draft=captured["draft"]["tree"])
    if test.get("lost_reply"):
        replay = checked("request_status", delivery=test.get("delivery", "save"))
        assert replay["result"]["draft"] == captured["draft"]
    if test.get("propose"):
        plan = call("propose", delivery=test.get("proposal_key", "plan"), tree=report["draft"])
        if not plan["ok"]:
            report["error"] = plan["error"]["kind"]
            return report
        report.update(proposal=plan["proposal"], selectors=plan["selectors"], paths=plan["paths"])
        if test.get("validate"):
            job = checked("validate", delivery="check", proposals=[plan["proposal"]], required=["cart_total"])
            job = checked("wait", run=job["run"], timeout_ms=40000)
            assert job["state"] == "passed", job.get("reason")
            report["check"] = job["state"]
    if test.get("hold"):
        Path(".waiting").write_text(json.dumps(report))
        if test.get("publication"):
            report["outcome"] = checked("publication_wait", request=test["publication"],
                                        timeout_ms=test.get("timeout_ms", 40000))["state"]
        until = time.monotonic() + 100
        while not Path(".finish").exists():
            if time.monotonic() >= until:
                raise TimeoutError("operator")
            time.sleep(.08)
    return report


try:
    print(json.dumps(work()), flush=True)
finally:
    process.stdin.close()
    process.wait(15)
    process.stdout.close()
    process.stderr.close()
