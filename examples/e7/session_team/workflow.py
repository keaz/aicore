"""Prepare a three-author change in an isolated copy. Set AIC to the compiler."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def run(root, *args, code=0):
    command = [os.environ.get("AIC", "aic"), *args, "--json"]
    result = subprocess.run(command, cwd=root, text=True, capture_output=True, timeout=90)
    if result.returncode != code:
        raise RuntimeError(f"{command} exited {result.returncode}\n{result.stdout}{result.stderr}")
    return json.loads(result.stdout)


def prepare(root):
    assignments = {"price": ["price"], "tax": ["tax"], "cart": ["total", "cart_total"]}
    owners = {
        task: run(root, "session", "create", "--label", task, "--now-ms", "10")["session"]["id"]
        for task in assignments
    }

    def reserve(task):
        selectors = [word for name in assignments[task] for word in ("--for", name)]
        return run(root, "session", "lock", "acquire-many", owners[task], *selectors,
                   "--lease-ms", "60000", "--now-ms", "20")["locks"]

    with ThreadPoolExecutor(max_workers=3) as workers:
        grants = dict(zip(assignments, workers.map(reserve, assignments)))

    def operation(task, needs):
        return {"operation_id": task, "session_id": owners[task],
                "patch": f"patches/{task}.json", "depends_on": needs}

    plan = {"protocol_version": "1.2", "operations": [
        operation("cart", ["price", "tax"]), operation("price", []), operation("tax", [])
    ]}
    (root / "plan.json").write_text(json.dumps(plan))
    args = ["session", "plan", "plan.json", "--groups", "--now-ms", "50"]
    result = run(root, *args)
    stages = result["suggestions"]["groups"]
    # The client chooses the participants. It does not turn a suggestion
    # into an approval or launch an editor.
    by_owner = {owner: task for task, owner in owners.items()}
    schedule = [[by_owner[row["key"]["session_id"]] for row in stage["tasks"]]
                for stage in stages]
    if schedule != [["price", "tax"], ["cart"]]:
        raise RuntimeError(result["suggestions"])
    grant = grants["price"][0]
    run(root, "session", "lock", "renew", owners["price"], "--handle", grant["handle"],
        "--generation", str(grant["generation"]), "--now-ms", "40")
    stale = run(root, *args, "--if-revision", result["revision"], code=1)
    if stale["error"]["kind"] != "stale_revision" or stale["suggestions"]["groups"]:
        raise RuntimeError("old recommendations survived a changed generation")
    fresh = run(root, *args)
    return owners, fresh, schedule


def copy_example(root):
    here = Path(__file__).resolve().parent
    shutil.copyfile(here / "aic.toml", root / "aic.toml")
    for sub in ("src", "tests", "patches"):
        shutil.copytree(here / sub, root / sub)


def main():
    compiler = shutil.which(os.environ.get("AIC", "aic"))
    if not compiler:
        raise SystemExit("Set AIC to the compiler executable.")
    os.environ["AIC"] = str(Path(compiler).resolve())
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        copy_example(root)
        owners, fresh, schedule = prepare(root)
        print(json.dumps({"assignments": owners, "prepare": schedule,
                          "revision": fresh["revision"], "valid": fresh["valid"]}))


if __name__ == "__main__":
    main()
