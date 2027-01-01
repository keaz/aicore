"""Independent standard-library stdio fixture. Keep all grants off argv."""
import json
import os
from pathlib import Path
import selectors
import subprocess

from shop import TEAM


def ticket_file(parent, member):
    file = Path(parent) / ("ticket-" + os.urandom(8).hex())
    with os.fdopen(os.open(file, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w") as out:
        json.dump(member, out)
    return file


def initialize(version="2025-11-25"):
    return dict(protocolVersion=version, capabilities={}, clientInfo={"name": "shop", "version": "1"})


class Pipe:
    def __init__(self, parent, member, *, ready=True, version="2025-11-25", command=None):
        self.ticket = ticket_file(parent, member) if command is None else None
        self.member = member
        self.proc = subprocess.Popen(command or [TEAM, "mcp", self.ticket], cwd=parent,
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                     bufsize=0)
        self.seq = 0
        if ready:
            try:
                self.init(version)
            except BaseException:
                self.stop()
                raise

    def init(self, version="2025-11-25"):
        answer = self.exchange("initialize", initialize(version))
        self.version = answer["result"]["protocolVersion"]
        self.notify("notifications/initialized", {})

    def notify(self, method, params):
        self.write(dict(jsonrpc="2.0", method=method, params=params))

    def raw(self, data):
        view = memoryview(data)
        while view:
            view = view[self.proc.stdin.write(view):]
        self.proc.stdin.flush()

    def write(self, msg):
        self.raw(json.dumps(msg, ensure_ascii=False, separators=(",", ":")).encode() + b"\n")

    def start(self, method, params):
        self.seq += 1
        self.write(dict(jsonrpc="2.0", method=method, params=params, id=self.seq))
        return self.seq

    def receive(self, timeout=55):
        with selectors.DefaultSelector() as stream:
            stream.register(self.proc.stdout, selectors.EVENT_READ)
            if not stream.select(timeout):
                raise TimeoutError("MCP reply")
        reply = self.proc.stdout.readline(3145729)
        if not reply.endswith(b"\n"):
            raise RuntimeError("MCP transport closed")
        value = json.loads(reply)
        assert value["jsonrpc"] == "2.0"
        return value

    def exchange(self, method, params):
        key = self.start(method, params)
        response = self.receive()
        assert response["id"] == key
        return response

    def invoke(self, op, **args):
        return self.exchange("tools/call", dict(name="liyana_" + op, arguments=args))

    def call(self, op, **args):
        response = self.invoke(op, **args)
        if "result" not in response:
            raise AssertionError(response)
        output = response["result"]
        content = output["structuredContent"]
        assert json.loads(output["content"][0]["text"]) == content
        assert output["isError"] != content["ok"]
        return content

    def stop(self):
        if not self.proc.stdin.closed:
            self.proc.stdin.close()
        try:
            self.proc.wait(10)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        self.proc.stdout.close()
        if not self.proc.stderr.closed:
            self.log = self.proc.stderr.read()
            self.proc.stderr.close()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.stop()
