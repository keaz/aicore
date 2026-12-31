"""Read the optional compiler log and run the deterministic size series.

python3 scripts/ci/compiler_work.py --liyana target/release/liyana --json work.json
"""

from __future__ import annotations

import argparse
import collections
import json
import runpy
import subprocess
import tempfile
from pathlib import Path

PHASES = (
    "load", "parse", "ir", "resolve", "typecheck", "checker", "effects", "verify",
    "ownership", "lowering", "contracts", "call_plan", "proved_steps", "templates", "llvm",
    "prepare", "objects", "object_key", "compile", "link", "debug", "sign",
)


def summarize(events: list[dict]) -> dict:
    """Self times are thread totals. The wall time of a build comes from the runner."""
    if not events:
        raise ValueError("compiler did not record any work")
    by_id = {}
    for event in events:
        if event["version"] != 1:
            raise ValueError("unknown compiler work version")
        key = event["process"], event["id"]
        if key in by_id:
            raise ValueError(f"duplicate compiler event {key}")
        by_id[key] = event
    phases = dict.fromkeys(PHASES)
    counts = collections.Counter()
    nested = collections.Counter()
    for key, event in by_id.items():
        name = event["phase"]
        parent = event["parent"]
        if parent is not None:
            owner = (event["process"], parent)
            if owner not in by_id or parent >= event["id"]:
                raise ValueError(f"invalid parent of {name}")
            if not event["parallel"]:
                nested[owner] += event["elapsed_ns"]
        if phases.get(name) is None:
            phases[name] = {"calls": 0, "self_ns": 0, "self_cpu_ns": 0}
        totals = phases[name]
        totals["calls"] += 1
        for field in ("self_ns", "self_cpu_ns"):
            amount = event[field]
            if amount is None and field == "self_cpu_ns":
                totals[field] = None
            elif type(amount) is not int or amount < 0:
                raise ValueError(f"invalid {name}.{field}")
            elif totals[field] is not None:
                totals[field] += amount
        for counter, value in event["work"].items():
            if type(value) is not int or value < 0:
                raise ValueError(f"invalid work count {counter}")
            counts[counter] += value
    for key, event in by_id.items():
        if event["elapsed_ns"] != event["self_ns"] + nested[key]:
            raise ValueError(f"inconsistent nested times in {event['phase']}")
    return {"version": 1, "phases": phases, "counts": dict(counts)}


def read(path: Path) -> dict:
    return summarize([json.loads(line) for line in path.read_text().splitlines()])


def verify_counts(counts: dict, expected: dict) -> None:
    """The limit applies only to measured work. Never pass a missing counter."""
    for name, limit in expected.items():
        if name not in counts or counts[name] > limit:
            raise ValueError(f"{name}: expected at most {limit}, saw {counts.get(name)}")


def write_fixture(root: Path, size: int, edit: str, seed: bool) -> tuple[Path, int]:
    files = root / "src" / "parts"
    files.mkdir(parents=True, exist_ok=True)
    (root / "liyana.toml").write_text('[package]\nname = "series"\nmain = "src/main.liy"\n')
    imports, calls = [], []
    for index in range(size + int(seed)):
        name = f"m{index}"
        imports.append(f"import parts.{name};")
        changed = index == 0 and edit == "interface"
        param, arg = ("x: Int", "3") if changed else ("", "")
        value = "x" if changed else "2" if edit == "body" and index == 0 else "1"
        if index == size:
            value = "0"
        (files / f"{name}.liy").write_text(
            f"module parts.{name};\npub fn f{index}({param}) -> Int {{ {value} }}\n"
        )
        calls.append(f"{name}.f{index}({arg})")
    entry = root / "src/main.liy"
    entry.write_text("module series.main;\n" + "\n".join(imports) +
                     "\nfn main() -> Int { " + " + ".join(calls) + " }\n")
    return entry, size + {"body": 1, "interface": 2}.get(edit, 0)


def series(aic: str, sizes: list[int], seed: bool = False) -> list[dict]:
    build = runpy.run_path(str(Path(__file__).with_name("edit-builds.py")))["build"]
    rows = []
    for size in sizes:
        if not 1 <= size <= 128:
            raise ValueError("select between 1 and 128 modules")
        with tempfile.TemporaryDirectory(prefix="liyana-work-") as directory:
            root = Path(directory)
            program = root / "program"
            cache = str(root / "cache")
            for edit in ("clean", "unchanged", "body", "interface"):
                entry, expected = write_fixture(root, size, edit, seed and edit == "body")
                trial = build(aic, entry, program, [], cache, compiler_work=True)
                run = subprocess.run([program], capture_output=True, timeout=20)
                if (run.returncode, run.stdout, run.stderr) != (expected, b"", b""):
                    raise ValueError(f"{size} modules, {edit}: {run}")
                counts = trial["compiler_work"]["counts"]
                verify_counts(counts, {"files_parsed": size + 1, "checker_passes": 1,
                                       "bodies_checked": size + 1})
                if edit == "unchanged" and trial["new"] != 0:
                    raise ValueError("the unchanged fixture rebuilt an object")
                rows.append({"size": size, "edit": edit, "exit": run.returncode, **trial})
    return rows


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--liyana", "--aic", dest="aic", type=Path,
                        default=Path("target/release/liyana"))
    parser.add_argument("--sizes", type=int, nargs="+", default=[4, 8, 16])
    parser.add_argument("--seed-extra-parse", action="store_true",
                        help="add an extra module to a body edit to exercise the failure path")
    parser.add_argument("--json", type=Path)
    options = parser.parse_args()
    try:
        report = series(str(options.aic.resolve()), options.sizes, options.seed_extra_parse)
    except (ValueError, FileNotFoundError, KeyError) as exc:
        raise SystemExit(f"compiler-work: {exc}") from exc
    if options.json:
        options.json.write_text(json.dumps(report, indent=2) + "\n")
    for row in report:
        print(row["size"], row["edit"], row["compiler_work"]["counts"])


if __name__ == "__main__":
    main()
