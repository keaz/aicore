"""Prepare a three-author change in an isolated copy. Set LIYANA to the compiler."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from threading import Barrier
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def run(root, *args, code=0):
    command = [os.environ.get("LIYANA", "liyana"), *args, "--json"]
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

    start = Barrier(len(assignments), timeout=30)

    def reserve(task):
        selectors = [word for name in assignments[task] for word in ("--for", name)]
        start.wait()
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


def sources(root):
    return {file.relative_to(root).as_posix(): file.read_bytes()
            for folder in ("src", "tests") for file in (root / folder).rglob("*")
            if file.is_file()}


def publish(root, original, review):
    if sources(root) != original or not review["valid"] or not review["impact"]["complete"]:
        raise RuntimeError("review changed the source or has gaps")
    tested = {item["key"]["operation_id"] for item in review["impact"]["findings"]
              if any(test["selector"] == "shop.cart_test.cart_total" for test in item["tests"])}
    if not tested.issuperset({"price", "tax"}):
        raise RuntimeError("missing cart coverage")
    expected = original.copy()
    expected["src/math.liy"] = original["src/math.liy"].replace(
        b"2 * units", b"3 * units").replace(b"    units\n", b"    2 * units\n")
    expected["src/main.liy"] = original["src/main.liy"].replace(
        b"+ tax(units)", b"+ tax(units) - units")
    expected["tests/cart_test.liy"] = original["tests/cart_test.liy"].replace(
        b"total(2), 6", b"total(2), 8")

    # Review the combined outputs and keep this exact input for retries.
    receipt = review["receipt"]
    (root / "receipt.json").write_text(json.dumps(receipt))
    request_id = "checkout-1"
    inputs = ["plan.json", "--receipt", "receipt.json", "--request-id", request_id]
    ready = run(root, "session", "handover", *inputs, "--now-ms", "60")
    if ready["review_status"] != "validated" or ready["current_revision"] != review["revision"]:
        raise RuntimeError("review is out of date")
    checkpoint = run(root, "checkpoint", "create")["checkpoint"]["id"]
    message = {"jsonrpc": "2.0", "id": 1, "method": "session.apply",
               "params": {"plan": "plan.json", "receipt": receipt,
                          "request_id": request_id, "now_ms": 65}}
    # Discard the daemon's reply. A new client must reconcile before trying again.
    subprocess.run([os.environ["LIYANA"], "daemon"], cwd=root, text=True, timeout=90,
                   input=json.dumps(message) + "\n", stdout=subprocess.DEVNULL, check=True)
    resumed = run(root, "session", "handover", *inputs, "--now-ms", "70000")
    activity = ["session", "activity", "--after", str(ready["latest"])]
    once = run(root, *activity)
    if (resumed["request_status"] != "published" or resumed["remaining"]
            or not resumed["completed"][0]["outputs_match"] or sources(root) != expected
            or [event["kind"] for event in once["events"]] != ["apply"]):
        raise RuntimeError("the daemon did not publish the reviewed files exactly once")
    replay = run(root, "session", "apply", *inputs, "--now-ms", "70000")
    if (replay["applied_ms"] != 65 or sources(root) != expected or run(root, *activity) != once
            or [op["operation_id"] for op in replay["completed_operations"]] != ["price", "tax", "cart"]):
        raise RuntimeError("retry changed the recorded outcome")

    tests = run(root, "test", ".")
    if tests["passed"] != 1 or tests["failed"] or "cart_total" not in tests["cases"][0]["file"]:
        raise RuntimeError(tests)
    with tempfile.TemporaryDirectory() as temp:
        isolated = Path(temp)
        snapshot = Path(".liyana-checkpoints") / checkpoint
        shutil.copytree(root / snapshot, isolated / snapshot)
        run(isolated, "checkpoint", "restore", checkpoint)
        if sources(isolated) != original or sources(root) != expected:
            raise RuntimeError("checkpoint did not restore the isolated copy")
    return {"before": ready, "after": resumed, "replay": replay, "activity": once,
            "passed": tests["passed"], "restored": True}


def copy_example(root):
    here = Path(__file__).resolve().parent
    shutil.copyfile(here / "liyana.toml", root / "liyana.toml")
    for sub in ("src", "tests", "patches"):
        shutil.copytree(here / sub, root / sub)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--publish", action="store_true",
                        help="publish and test the reviewed plan in the temporary project")
    parser.add_argument("--evidence", action="store_true",
                        help="include the plan and full session responses for schema validation")
    args = parser.parse_args()
    compiler = shutil.which(os.environ.get("LIYANA", "liyana"))
    if not compiler:
        raise SystemExit("Set LIYANA to the compiler executable.")
    os.environ["LIYANA"] = str(Path(compiler).resolve())
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        copy_example(root)
        original = sources(root)
        owners, fresh, schedule = prepare(root)
        result = {"assignments": owners, "prepare": schedule,
                  "revision": fresh["revision"], "valid": fresh["valid"]}
        if args.evidence:
            result.update(plan=json.loads((root / "plan.json").read_text()), review=fresh)
        if args.publish:
            evidence = publish(root, original, fresh)
            result.update(published=evidence["replay"]["published"],
                          passed=evidence["passed"], restored=evidence["restored"])
            if args.evidence:
                result.update(evidence)
        print(json.dumps(result))


if __name__ == "__main__":
    main()
