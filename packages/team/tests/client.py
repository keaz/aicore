"""Disposable local clients for the Unix protocol. No model or account access."""
import json
import os
from pathlib import Path
import selectors
import socket
import subprocess

from shop import TEAM


def send(socket_path, request, timeout=45):
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(timeout)
        connection.connect(str(socket_path))
        connection.sendall(json.dumps(request).encode() + b"\n")
        with connection.makefile("rb") as reader:
            line = reader.readline(1048578)
            if not line.endswith(b"\n"):
                raise RuntimeError("coordinator disconnected without a reply")
            return json.loads(line)


def call(member, op, **args):
    return send(member["address"], {"grant": member["grant"], "request": dict(op=op, **args)})


class Coordinator:
    def __init__(self, root, *, managed=False, env=None):
        self.root = Path(root)
        self.proc = subprocess.Popen(
            [TEAM, "serve", self.root, *([] if managed else ["--cooperative"])],
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            cwd=self.root if self.root.is_dir() else self.root.parent,
            env={**os.environ, **(env or {})}, text=True)
        self.endpoint = None

    def ready(self, timeout=90):
        with selectors.DefaultSelector() as outputs:
            outputs.register(self.proc.stdout, selectors.EVENT_READ)
            if not outputs.select(timeout):
                self.proc.kill()
                self.proc.wait()
                raise TimeoutError("no coordinator startup response")
        line = self.proc.stdout.readline()
        if not line:
            self.proc.wait(timeout=5)
            return False
        self.endpoint = json.loads(line)
        return True

    def control(self, op, **args):
        return send(self.endpoint["control"], dict(op=op, **args))

    def join(self, role="worker", **args):
        member = self.control("enroll", role=role, **args)
        if not member.get("ok"):
            raise RuntimeError(member)
        return member

    def stop(self):
        if self.proc.poll() is None and self.endpoint:
            try:
                self.control("stop")
                self.proc.wait(timeout=20)
            except (OSError, subprocess.TimeoutExpired, RuntimeError):
                pass
        if self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait()
        self.proc.stdout.close()
        self.proc.stderr.close()

    def __enter__(self):
        if not self.ready():
            error = self.proc.stderr.read()
            self.stop()
            raise RuntimeError(error)
        return self

    def __exit__(self, *_):
        self.stop()
