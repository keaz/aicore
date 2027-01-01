"""Disposable shop with real partially staged, untracked and committed content."""
import hashlib
import os
from pathlib import Path
import subprocess
import sys

REPO = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(REPO / "examples/e7/session_team"))
import workflow

os.environ.setdefault("LIYANA", str(REPO / "target/debug/liyana"))
TEAM = os.environ.get("TEAM", str(REPO / "target/debug/liyana-team"))

# The same four changes exercise replay and the installed clients.
EDITS = (
    ("src/math.liy", "2 * units", "3 * units - 2"),
    ("src/math.liy", "    units\n", "    2 * units - 2\n"),
    ("src/main.liy", "+ tax(units)", "+ tax(units) + units - 2"),
    ("tests/cart_test.liy", "total(2), 6", "total(2) + total(3), 18"),
)


def git(root, *args):
    return subprocess.check_output(
        ["git", "-C", str(root), "-c", "core.hooksPath=/dev/null", *args],
        timeout=20, env={**os.environ, "GIT_CONFIG_GLOBAL": os.devnull,
                         "GIT_CONFIG_NOSYSTEM": "1", "GIT_OPTIONAL_LOCKS": "0"})


def shop(root, *, dirty=True):
    root.mkdir(parents=True, exist_ok=True)
    workflow.copy_example(root)
    git(root, "init", "-q")
    (root / ".gitignore").write_text(".liyana*/\n.aic*/\nplan.json\nreceipt.json\n")
    (root / "notes").write_text("base\n")
    git(root, "add", ".")
    git(root, "-c", "user.name=Shop", "-c", "user.email=shop@example.invalid",
        "commit", "-qm", "shop")
    if not dirty:
        return root
    (root / "notes").write_text("base\nstaged\n")
    git(root, "add", "notes")
    (root / "notes").write_text("base\nstaged\nunsaved in index\n")
    (root / "personal").write_bytes(b"private\x00work")
    return root


def git_state(root):
    return dict(head=git(root, "rev-parse", "HEAD").decode().strip(),
                branch=git(root, "symbolic-ref", "HEAD").decode().strip(),
                staged=git(root, "ls-files", "--stage", "-z").hex(),
                index=hashlib.sha256((root / ".git/index").read_bytes()).hexdigest(),
                notes=(root / "notes").read_bytes().hex(),
                untracked=(root / "personal").read_bytes().hex(),
                worktrees=git(root, "worktree", "list", "--porcelain").count(b"worktree "))


def state(root):
    return dict(git=git_state(root), sources={k: v.hex() for k, v in workflow.sources(root).items()},
                publications=[event["sequence"]
                              for event in workflow.run(root, "session", "activity")["events"]
                              if event["kind"] == "apply"])
