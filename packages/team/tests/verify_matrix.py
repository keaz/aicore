"""Offline CI must run every assigned schedule. Only save normalized evidence."""
import json
from pathlib import Path
import sys


def verify(directory):
    reference = None
    for index in range(5):
        row = json.loads((directory / f"test_round_{index + 1}.json").read_text())
        expected = [("codex", "claude")[(index + i) % 2] for i in range(8)]
        if row["result"] != "passed" or row["providers"] != expected:
            raise SystemExit("Missing schedule. Replay with " + row["replay"])
        comparison = {k: v for k, v in row.items() if k not in ("providers", "replay")}
        if reference is not None and comparison != reference:
            raise SystemExit("Schedule outcomes differ. Replay with " + row["replay"])
        reference = comparison
    return reference


if __name__ == "__main__":
    baseline = verify(Path(sys.argv[1]))
    if len(sys.argv) == 3 and verify(Path(sys.argv[2])) != baseline:
        raise SystemExit("Outcomes changed between runs")
    print(json.dumps(baseline, sort_keys=True))
