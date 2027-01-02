"""Drive both CLI argument sets and the actual MCP server without model calls."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import selectors
import subprocess
import tempfile
import time
import unittest

from shop import TEAM, git_state
from test_publication import Project
from test_validation import wait_result
from test_views import MATH, get

REPLAY = Path(__file__).with_name("provider_replay.py").resolve()


class Editor:
    def __init__(self, root, provider, resume=None):
        self.root = root
        self.command = [TEAM, "client", str(root), provider, "replay", str(REPLAY)]
        if resume:
            self.command.extend(["--resume", resume])
        self.proc = subprocess.Popen(self.command, cwd=root.parent, text=True, bufsize=1,
                                     env={**os.environ, "TEAM_EXTERNAL": "excluded"},
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.work = None

    def ready(self):
        with selectors.DefaultSelector() as pending:
            pending.register(self.proc.stdout, selectors.EVENT_READ)
            if not pending.select(90):
                raise TimeoutError("launcher")
        row = self.proc.stdout.readline()
        if not row:
            raise RuntimeError(self.proc.stderr.read())
        self.config = json.loads(row)
        self.work = Path(self.config["workspace"])
        self.who = self.config["participant"]
        return self

    def write(self, **args):
        self.proc.stdin.write(json.dumps(args) + "\n")
        self.proc.stdin.flush()

    def waiting(self):
        until = time.monotonic() + 85
        while time.monotonic() < until:
            f = self.work / ".waiting"
            if f.exists():
                try:
                    return json.loads(f.read_text())
                except json.JSONDecodeError:
                    pass
            if self.proc.poll() is not None:
                raise AssertionError(self.finish())
            time.sleep(.08)
        raise TimeoutError("editor proposal")

    def release(self):
        if self.work is not None:
            (self.work / ".finish").touch()

    def finish(self):
        out, err = self.proc.communicate(timeout=115)
        assert self.proc.returncode == 0, (err, out[:250])
        assert not err, err
        return json.loads(out)

    def stop(self):
        if self.proc.poll() is None:
            self.release()
            try:
                self.proc.communicate(timeout=20)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.communicate(timeout=10)
        for stream in [self.proc.stdin, self.proc.stdout, self.proc.stderr]:
            stream.close()


class LocalOptions(unittest.TestCase):
    def test_local_requires_codex_and_no_gateway_or_extra_arguments(self):
        for args in (["claude", "local"], ["codex", "local", "4242"],
                     ["codex", "local", "--resume", "invalid"], ["codex", "local", "--config", "x" * 48]):
            result = subprocess.run([TEAM, "client", ".", *args], input=b"", capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 2)
            self.assertIn(b"codex local", result.stderr)
            self.assertEqual(result.stdout, b"")

    def test_local_rejects_file_descriptors_before_admission(self):
        for name in ("stdin", "stdout", "stderr"):
            with self.subTest(stream=name), tempfile.TemporaryFile() as stream:
                streams = dict(stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                streams[name] = stream
                result = subprocess.run([TEAM, "client", ".", "codex", "local"], **streams, timeout=10)
                self.assertEqual(result.returncode, 1)
                self.assertFalse(result.stdout)
                stream.seek(0)
                self.assertEqual((result.stderr or stream.read()).strip(), b"operator_pipes_required")


class Clients(Project):
    def editor(self, provider, resume=None):
        instance = Editor(self.root, provider, resume)
        self.addCleanup(instance.stop)
        return instance.ready()

    def test_claude_receives_only_the_literal_prompt(self):
        editor = self.editor("claude")
        text = "  Keep $HOME, 'quotes', $(echo word), \\\\ and 日本語 as written.  \n"
        editor.write(file="literal.md", content=text, leave_unsent=True)
        self.assertEqual(editor.finish()["id"], editor.who)
        self.assertEqual((editor.work / "literal.md").read_text(), text)
        self.assertFalse((self.root / "literal.md").exists())
        self.assertEqual(git_state(self.root), self.initial)

    def test_two_of_each_same_checkout_and_independent_authority(self):
        with ThreadPoolExecutor(max_workers=4) as executor:
            participants = list(executor.map(self.editor, ["codex", "claude", "codex", "claude"]))
        self.assertEqual(len(set(editor.who for editor in participants)), 4)
        self.assertEqual(len(set(editor.work for editor in participants)), 4)
        self.assertEqual(len(set(editor.config["revision"] for editor in participants)), 1)
        self.assertEqual(len(set(editor.config["catalog"] for editor in participants)), 1)
        self.assertFalse(self.host.control("client.prepare", provider="codex", resume=participants[0].who)["ok"])
        for i, editor in enumerate(participants):
            self.assertEqual(editor.config["client"], "offline replay")
            self.assertEqual(editor.config["root"], str(self.root))
            self.assertEqual(editor.config["mode"], "managed")
            self.assertEqual(editor.config["role"], "worker")
            self.assertNotIn("grant", editor.config)
            self.assertNotIn("liyana_git_approve", editor.config["tools"])
            self.assertFalse((editor.work / ".git").exists())
            self.assertEqual((editor.work / MATH).read_text(), self.original)
        local, other, repeat, rival = participants
        protected = [self.root / MATH, self.root / ".git/index", self.store / "endpoint.json",
                     self.store / "pending.json", self.store / "approval.json", self.root / ".liyana-sessions/state.json"]
        for i, editor in enumerate([local, other]):
            denied = [*protected, participants[1 - i].work / MATH]
            editor.write(file=MATH, content=[self.price, self.tax][i],
                         extra={f"note{i}.md": str(i)},
                         protected=list(map(str, denied)), canary=str(self.root / MATH), operator=self.host.endpoint["control"],
                         propose=True, hold=True, lost_reply=True,
                         publication="publish" if i == 0 else "missing", timeout_ms=40000 if i == 0 else 150)
        first, second = local.waiting(), other.waiting()
        self.assertEqual(first["selectors"], ["function shop.math.price"])
        self.assertEqual(second["selectors"], ["function shop.math.tax"])
        for i, report in enumerate([first, second]):
            self.assertEqual(report["id"], participants[i].who)
            self.assertEqual(report["paths"], [f"note{i}.md"])
        for editor, value in [(repeat, self.tax), (rival, self.price)]:
            editor.write(file=MATH, content=value, propose=True)
            self.assertEqual(editor.finish()["error"], "lock_ownership")
            self.assertEqual((editor.work / MATH).read_text(), value)
        self.assertEqual((self.root / MATH).read_text(), self.original)
        self.assertEqual(git_state(self.root), self.initial)
        self.assertFalse((self.store / "pending.json").exists())
        self.assertFalse((self.store / "approval.json").exists())
        job = get(self.writer, "validate", proposals=[first["proposal"], second["proposal"]], required=["cart_total"])
        result = wait_result(self.writer, job)
        self.assertEqual(result["state"], "passed", result)
        review = get(self.reviewer, "review", run=job["run"])
        self.assertEqual(set(review["owners"]), {local.who, other.who})
        self.assertEqual(self.publish(self.approve(review))["state"], "published")
        self.assertEqual((self.root / MATH).read_text(), self.price.replace("    units\n", "    2 * units - 2\n"))
        for i, editor in enumerate([local, other]):
            self.assertEqual((self.root / f"note{i}.md").read_text(), str(i))
            editor.release()
            report = editor.finish()
            self.assertEqual(report["id"], editor.who)
            self.assertEqual(report["outcome"], "published" if i == 0 else "not_submitted")
        self.assertEqual(git_state(self.root), self.initial)

    def test_unsent_resume_stale_capture_and_settings(self):
        first = self.editor("codex")
        first.write(file=MATH, content=self.price, leave_unsent=True)
        first.finish()
        self.assertEqual((first.work / MATH).read_text(), self.price)
        self.assertFalse(self.host.control("client.prepare", provider="claude", resume=first.who)["ok"])
        next_editor = self.editor("codex", first.who)
        self.assertEqual(next_editor.work, first.work)
        next_editor.write(propose=True, validate=True, lost_reply=True)
        report = next_editor.finish()
        self.assertEqual(report["check"], "passed")
        last = self.editor("codex", first.who)
        last.write(file=MATH, content=self.tax, delivery="change", prior="save", mcp_edit=True)
        stale = last.finish()
        self.assertEqual(stale["prior"], "completed")
        self.assertEqual(stale["error"], "stale_draft")
        self.assertEqual((last.work / MATH).read_text(), self.tax)
        self.assertEqual((self.root / MATH).read_text(), self.original)
        extra = last.work / ".mcp.json"
        extra.write_text("{}")
        with self.assertRaisesRegex(RuntimeError, "unexpected_client_settings"):
            self.editor("codex", last.who)
        self.assertEqual(extra.read_text(), "{}")
        self.assertEqual(git_state(self.root), self.initial)

    def test_capture_is_atomic_and_declines_unsupported_config(self):
        client = self.editor("claude")
        client.write(file=MATH, content=self.tax, extra={"CLAUDE.md": "change policy"})
        denied = client.finish()
        self.assertEqual(denied["error"], "unsafe_path")
        again = self.editor("claude", client.who)
        self.assertEqual(again.config["tree"], client.config["tree"])
        (again.work / "CLAUDE.md").unlink()
        again.write(prior="save", delivery="corrected", propose=True, validate=True)
        self.assertEqual(again.finish()["check"], "passed")
        self.assertEqual((self.root / MATH).read_text(), self.original)
        self.assertEqual(git_state(self.root), self.initial)


if __name__ == "__main__":
    unittest.main()
