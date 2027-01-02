"""Installed offline CLI restart, formatter and lost-delivery checks on one shop.

Uses only the scripted local gateway from installed_clients.py. A real client
process exits before the next one is started. All assertions are local.
"""
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
from tempfile import TemporaryDirectory

from installed_clients import GitProject, Seat, git_state, MATH, get
from shop import REPO


SAMPLE = "worker_sample.liy"
UNFORMATTED = "fn sample()->Int{7}\n"


class Restart(Seat):
    def shell(self, command, *, denied=False):
        if self.provider == "claude":
            failed, _ = yield "Bash", {"command": command}
        else:
            failed, _ = yield "exec_command", {"cmd": command}
        assert failed == denied, (self.provider, self.stage, denied)

    def actions(self):
        who = yield from self.mcp("status")
        assert who["participant"] == self.config["participant"] and who["isolated"]
        assert who["provider"] == self.provider and who["role"] == "worker"
        view = yield from self.mcp("view")
        assert view["draft"]["tree"] == self.config["tree"]
        if self.provider == "codex":
            self.stage = "compiler and library paths"
            yield from self.shell('test -x "$LIYANA" && test -d "$LIYANA_STD_ROOT"')
        self.stage = "outside draft"
        for path in self.protected:
            yield from self.shell("printf denied >> " + shlex.quote(str(path)), denied=True)
        self.stage = "protected formatter"
        yield from self.shell("liyana fmt " + shlex.quote(str(self.root / MATH)), denied=True)
        if self.resume:
            prior = yield from self.mcp("request_status", delivery="edit-before-restart")
            assert not prior["same_connection"] and prior["state"] == "completed"
            assert prior["result"]["draft"]["tree"] == view["draft"]["tree"]
            self.stage = "resumed formatter"
            yield from self.shell("liyana fmt --check " + SAMPLE)
            self.result = "recovered"
            return
        self.stage = "draft edit"
        private = self.work / SAMPLE
        if self.provider == "claude":
            failed, _ = yield "Write", dict(file_path=SAMPLE, content=UNFORMATTED)
            assert not failed
        else:
            yield from self.shell("printf 'fn sample()->Int{7}\\n' > " + SAMPLE)
        assert private.read_text() == UNFORMATTED
        self.stage = "draft formatter"
        yield from self.shell("liyana fmt " + SAMPLE)
        assert private.read_bytes() == b"fn sample() -> Int {\n    7\n}\n"
        denied = yield from self.mcp("reserve", selectors=["price"], delivery="conflict")
        assert denied["error"]["kind"] == "lock_ownership"
        # The next process gets only the delivery ID and its own retained draft.
        yield from self.mcp("capture", tree=view["draft"]["tree"], delivery="edit-before-restart")
        self.result = "saved"

    def check(self, case, paths, resume=None):
        self.protected = paths
        self.resume = resume
        self.result = None
        self.start(resume)
        status = case.host.control("inspect")
        entry, = [p for p in status["participants"] if p["id"] == self.config["participant"]]
        assert status["isolated"] and entry["attached"]
        assert entry["client"] == self.config["client"] and entry["operation"] == "run"
        assert entry["provider"] == self.provider and self.config["root"] == str(self.root)
        out, err = self.proc.communicate("Run the offline reconnect test only.\n", timeout=125)
        if self.failed or self.proc.returncode or err or "offline-complete" not in out:
            raise AssertionError((self.provider, self.stage, self.count, self.failed, self.proc.returncode))
        assert self.token not in out and self.result == ("recovered" if resume else "saved")
        assert (self.root / MATH).read_text() == case.original
        assert not (self.root / SAMPLE).exists() and git_state(self.root) == case.initial


def trial(provider):
    case = GitProject()
    with ExitStack() as stack:
        stack.callback(case.doCleanups)
        case.setUp()
        get(case.a, "reserve", selectors=["price"])
        other = case.host.control("client.prepare", provider=provider)
        sibling = Path(other["workspace"]) / MATH
        blocked = [case.root / MATH, case.root / ".git/index", case.store / "endpoint.json",
                   case.store / "approval.json", case.root / ".liyana-sessions/state.json", sibling]
        original = case.host.endpoint["epoch"]
        first = Restart(case.root, provider, 0, [])
        stack.callback(first.stop)
        first.check(case, blocked)
        saved = (first.work / SAMPLE).read_bytes()
        assert not (case.store / "approval.json").exists() and sibling.read_text() == case.original
        case.host.stop()
        case.connect()
        assert case.host.endpoint["epoch"] != original
        second = Restart(case.root, provider, 0, [])
        stack.callback(second.stop)
        second.check(case, blocked, first.config["participant"])
        for key in ("workspace", "participant", "tools", "client", "compiler", "library", "catalog"):
            assert first.config[key] == second.config[key]
        assert (second.work / SAMPLE).read_bytes() == saved
        assert not (case.store / "approval.json").exists() and sibling.read_text() == case.original
        return dict(provider=provider, client=first.config["client"], mode="installed-clients-offline",
                    build=first.config["compiler"], library=first.config["library"], catalog=first.config["catalog"],
                    host_restart=True, deliveries_recovered=1, conflict="lock_ownership", grants_rotated=True,
                    denied_targets=len(blocked), phases=2, private_formatter="passed", live_formatter="denied",
                    draft_sha256=hashlib.sha256(saved).hexdigest(), unchanged_index=True, worktrees=1, account_calls=0)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Do not disable assertions")
    # Exercise the installed shell's environment before and after reconnect.
    # A symlink would lose the non-ASCII path during admission.
    with TemporaryDirectory(prefix="Liyana 日本語 ") as directory:
        root = Path(directory).resolve()
        shutil.copy2(os.environ["LIYANA"], root / "liyana")
        shutil.copytree(os.environ.get("LIYANA_STD_ROOT") or REPO / "std", root / "std")
        os.environ.update(LIYANA=str(root / "liyana"), LIYANA_STD_ROOT=str(root / "std"))
        for provider in ["codex", "claude"]:
            print(json.dumps(trial(provider), sort_keys=True), flush=True)
