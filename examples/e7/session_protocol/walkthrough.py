"""Run from the repository root. Exercise two pairs of agents in one disposable project."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def collaborate(project, compiler):
    def session(*args, exit_code=0):
        command = [compiler, "session", *args, "--project", ".", "--json"]
        result = subprocess.run(command, cwd=project, capture_output=True, text=True, timeout=30)
        if result.returncode != exit_code:
            raise RuntimeError(f"{command} exited {result.returncode}\n{result.stdout}{result.stderr}")
        return json.loads(result.stdout)

    main = project / "src/main.liy"
    original = main.read_bytes()
    existing = session("list")["sessions"]
    author, caller = [
        session("create", "--label", label)["session"]["id"]
        for label in ("introduce helper", "change caller")
    ]
    plan = json.loads((project / "plans/valid_plan.json").read_text())
    for entry, owner in zip(plan["operations"], (author, caller)):
        entry["session_id"] = owner
    (project / "review.json").write_text(json.dumps(plan))
    target = ["--for", "function", "handle_result"]
    grant = session("lock", "acquire", caller, *target)
    if not grant["ok"]:
        raise RuntimeError(grant)
    try:
        denial = session("lock", "acquire", author, *target, exit_code=1)
        preflight = session("conflicts", "review.json")
        merged = session("merge", "review.json")
        if denial.get("denied_by") != caller or not preflight["ok"] or not merged["valid"]:
            raise RuntimeError([denial, preflight, merged])
        if main.read_bytes() != original:
            raise RuntimeError("validation changed the source")
    finally:
        released = session("lock", "release", caller, *target)
        if not released["ok"]:
            raise RuntimeError(released)
    print(json.dumps({
        "existing": len(existing),
        "sessions": [author, caller],
        "denied_by": denial["denied_by"],
        "preflight": preflight["ok"],
        "valid": merged["valid"],
        "unchanged": main.read_bytes() == original,
        "released": released["ok"],
    }))


if __name__ == "__main__":
    compiler = shutil.which(os.environ.get("LIYANA", "liyana"))
    if not compiler:
        raise SystemExit("Set LIYANA to the path of the compiler or install it on PATH.")
    fixture = Path(__file__).resolve().parent
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp)
        shutil.copyfile(fixture / "liyana.toml", project / "liyana.toml")
        for folder in ("src", "patches", "plans"):
            shutil.copytree(fixture / folder, project / folder)
        for _ in range(2):
            collaborate(project, str(Path(compiler).resolve()))
