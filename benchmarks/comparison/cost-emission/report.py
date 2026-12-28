"""Print endpoint timing, nested phases and simultaneous buffer sizes from trial.py."""
import argparse
import json
from pathlib import Path
from statistics import median

MODES = ("reader", "trial")
PHASES = ("emit", "debug_attach", "write_code", "debug_write",
          "parse", "source_map", "trace", "summaries")


def paired(rows, name):
    by_mode = {m: {} for m in MODES}
    for row in rows:
        if row["input"] == name:
            mode, i = row["mode"], row["pair"]
            if i in by_mode[mode]:
                raise ValueError("duplicated measurement")
            by_mode[mode][i] = row
    if not by_mode["reader"] or by_mode["reader"].keys() != by_mode["trial"].keys():
        raise ValueError("incomplete measurement pairs")
    return [[by_mode[m][i] for i in sorted(by_mode[m])] for m in MODES]


def describe(values):
    return f"{median(values):.3f} ({min(values):.3f} to {max(values):.3f})"


def retained(count):
    # finish() still owns the generator, including its instruction buffers.
    # The original reader starts only after that generator has been dropped.
    output = count["text"]
    finish = output + count["lines"] + count["metadata"]
    if "read_module" in count:
        read = output + count["read_module"] + count["read_mapping"]
    else:
        finish += count["emitted_module"] + count["emitted_mapping"]
        read = output + count["emitted_module"]
    return finish, read


def show(data):
    if data["differences"]:
        raise ValueError("a comparison fell back to the LLVM reader")
    print(data.get("revision", "unversioned input"))
    dual = [r for r in data["verification"] if r["mode"] == "compare"]
    if not dual or any(not r["parity"] or set(r["parity"]) != {"same"} for r in dual):
        raise ValueError("incomplete parity check")
    print(len(dual), "reports,", sum(len(r["parity"]) for r in dual), "module comparisons")
    if not data["pairs"]:
        print("No timing series")
    for name in sorted({r["input"] for r in data["pairs"]}):
        endpoints = paired(data["pairs"], name)
        phases = paired(data["phases"], name)
        print(f"\n{name}, {len(endpoints[0])} endpoint and {len(phases[0])} phase pairs")
        counts = {r["mode"]: r for r in data["verification"]
                  if r["input"] == name and r["profile"] == "program"}
        for mode, rows, parts in zip(MODES, endpoints, phases):
            if any(r["sha256"] != counts["reader"]["sha256"] for r in rows + parts):
                raise ValueError("unmatched reports")
            if any(r["time"] or r["bytes"] or r["facts"] for r in rows):
                raise ValueError("endpoint timings must be uninstrumented")
            print(mode)
            for key in ("cpu_ms", "wall_ms", "rss_mib"):
                print(" ", key, describe([r[key] for r in rows]))
            for key in PHASES:
                print(" ", key, "ms", describe([r["time"][key] / 1e6 for r in parts]))
            finish, read = retained(counts[mode]["bytes"])
            print("  bytes at finish", finish, "at reader", read)
        print("facts", counts["trial"]["facts"])
        for key in ("cpu_ms", "wall_ms", "rss_mib"):
            deltas = [(y[key] / x[key] - 1) * 100 for x, y in zip(*endpoints)]
            print(key, "paired percent", describe(deltas), "lower", sum(d < 0 for d in deltas))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("measurement", type=Path)
    show(json.loads(parser.parse_args().measurement.read_text()))
