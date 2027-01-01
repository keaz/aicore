"""Run the queue examples and reproduce each failure without changing the originals.

From the repository root, run python3 examples/agent/check_queue_contracts.py
with liyana on PATH.
"""

import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory


EXAMPLES = Path(__file__).resolve().parents[1]


def run_example(name, expected):
    path = EXAMPLES / name
    result = subprocess.run(["liyana", "run", path], check=True, text=True, stdout=subprocess.PIPE)
    if result.stdout.splitlines() != expected.split():
        raise SystemExit(f"{name} printed {result.stdout!r}, expected {expected}")
    print(f"{path.name}: {expected}")
    return path.read_text()


def check_error(path, source, code):
    path.write_text(source)
    result = subprocess.run(["liyana", "check", path, "--json"], text=True, capture_output=True)
    if result.returncode != 1:
        raise SystemExit(f"Expected {code} in {path.name}: {result.stdout}{result.stderr}")
    errors = [d for d in json.loads(result.stdout) if d["severity"] == "error"]
    if [d["code"] for d in errors] != [code]:
        raise SystemExit(f"Expected {code} in {path.name}, got {errors}")
    print(f"{code}: {errors[0]['message']}")
    return errors[0]


def main():
    # Without a manifest, context searches the whole directory of the entry file.
    # Each version must resolve its own batch_size without finding the other one.
    for worker in ("core/batch_size.liy", "verify/batch_size_progress.liy"):
        context = json.loads(subprocess.check_output([
            "liyana", "context", "--project", EXAMPLES / worker,
            "--for", "function", "batch_size", "--ownership", "--json",
        ]))
        has_progress = "result > 0" in context["contracts"]["ensures"]
        if has_progress != (worker == "verify/batch_size_progress.liy"):
            raise SystemExit(f"Wrong contract for {worker}: {context['contracts']}")
        if {"attribute": "no_alloc", "status": "kept"} not in context["ownership"]["promises"]:
            raise SystemExit(f"Expected no_alloc on {worker}")

    original = run_example("core/batch_size.liy", "16 40 0")
    progress = run_example("verify/batch_size_progress.liy", "16 40 0 8 3")
    queue = run_example("verify/queue.liy", "24")
    with TemporaryDirectory() as folder:
        path = Path(folder) / "worker.liy"
        missing = original.replace("Interactive, Background", "Interactive, Background, Maintenance")
        check_error(path, missing, "E1249")
        check_error(path, original.replace("available: 40", "available: -1", 1), "E4006")

        stalled = progress.replace("Maintenance => 8", "Maintenance => 0")
        failure = check_error(path, stalled, "E4027")
        call = failure["tried_call"]
        inputs = {arg["name"]: arg["value"] for arg in call["arguments"]}
        if inputs != {"mode": "Mode::Maintenance", "available": "1"} or call["result"] != "0":
            raise SystemExit(f"Unexpected counterexample: {call}")

        path = Path(folder) / "queue.liy"
        cases = [
            ("requires", "q.take(16)", "q.take(41)"),
            ("ensures", "self.pending -= count", "self.pending -= 15"),
            ("invariant", "q.take(16)", "q.pending = 65"),
        ]
        for kind, before, after in cases:
            path.write_text(queue.replace(before, after))
            result = subprocess.run(["liyana", "run", path], text=True, capture_output=True)
            if result.returncode == 0 or f"contract_violation{{kind:{kind}," not in result.stderr:
                raise SystemExit(f"Expected a {kind} failure: {result.stdout}{result.stderr}")
            print(f"{after} triggered {kind}")


if __name__ == "__main__":
    main()
