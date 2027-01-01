#!/usr/bin/env python3
"""The state before AICore got the name Liyana (#768), and whether all sources are still there.

    write    count the sources, manifests and tests of a commit, and keep the command line
             contract of a compiler: tests/upgrade/baseline.json
    compare  look for each source of that commit in this checkout, with the ending `.aic`
             or `.liy`

`compare` fails when a source is gone or has both endings. So a tool that finds fewer
inputs after the rename cannot pass unseen. It needs the commit of the baseline, which a
shallow clone does not have.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BASELINE = "tests/upgrade/baseline.json"
sys.path.insert(0, str(ROOT / "scripts/ci"))

from liyana_names import ENDINGS  # noqa: E402

NEW, OLD = ENDINGS
# The folders that have another name too. The files in them kept their places.
FOLDERS = (
    ("compiler/aicc/tools/aicc/", "compiler/liyanac/tools/liyanac/"),
    ("compiler/aicc/", "compiler/liyanac/"),
)
MANIFESTS = ("aic.toml", "aic.workspace.toml", "aic.lock", "aic.registry.json")
RUST_TEST = re.compile(r"^\s*#\[test\]", re.MULTILINE)
MAIN = re.compile(r"^\s*(pub\s+)?(async\s+)?fn\s+main\b", re.MULTILINE)


def git(root: Path, *arguments: str) -> str:
    command = ["git", "-C", str(root), *arguments]
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout


def files_of(root: Path, commit: str) -> list[str]:
    return git(root, "ls-tree", "-r", "-z", "--name-only", commit).split("\0")[:-1]


def count_matches(root: Path, commit: str, pattern: re.Pattern[str], paths: list[str]) -> int:
    """How often `pattern` is in the files of `paths`."""
    texts = (git(root, "show", f"{commit}:{path}") for path in paths)
    return sum(len(pattern.findall(text)) for text in texts)


def counts(root: Path, commit: str) -> dict[str, object]:
    files = files_of(root, commit)
    sources = [path for path in files if path.endswith(OLD)]
    names = Counter(path.rsplit("/", 1)[-1] for path in files)
    examples = [path for path in sources if path.startswith("examples/")]
    programs = [
        path for path in examples if MAIN.search(git(root, "show", f"{commit}:{path}"))
    ]
    rust = [path for path in files if path.endswith(".rs")]
    return {
        "sources": dict(sorted(Counter(path.split("/", 1)[0] for path in sources).items())),
        "manifests": {name: names[name] for name in MANIFESTS},
        "example_programs": len(programs),
        "rust_tests": {
            folder: count_matches(
                root, commit, RUST_TEST, [path for path in rust if path.startswith(f"{folder}/")]
            )
            for folder in ("src", "tests")
        },
    }


def contract_of(program: str) -> dict[str, object]:
    """The part of `contract --json` that a caller relies on, without the texts for people."""
    command = [program, "contract", "--json"]
    output = subprocess.run(command, check=True, capture_output=True, text=True).stdout
    contract = json.loads(output)
    protocol = contract["protocol"]
    return {
        "version": contract["version"],
        "protocol": {"name": protocol["name"], "supported_versions": protocol["supported_versions"]},
        "exit_codes": sorted(contract["exit_codes"]),
        "commands": {
            command["name"]: {
                "output_modes": command["output_modes"],
                "stable_flags": command["stable_flags"],
            }
            for command in contract["commands"]
        },
    }


def present_name(path: str) -> str:
    """Where the source is now, with the new ending."""
    for old, new in FOLDERS:
        if path.startswith(old):
            path = new + path[len(old):]
            break
    return path[: -len(OLD)] + NEW


def write(root: Path, commit: str, program: str) -> int:
    full = git(root, "rev-parse", f"{commit}^{{commit}}").strip()
    baseline = {"commit": full, **counts(root, full), "cli_contract": contract_of(program)}
    file = root / BASELINE
    file.parent.mkdir(parents=True, exist_ok=True)
    file.write_text(json.dumps(baseline, indent=2) + "\n", encoding="utf-8")
    print(f"wrote {BASELINE} for {full[:8]}")
    return 0


def compare(root: Path) -> int:
    commit = json.loads((root / BASELINE).read_text(encoding="utf-8"))["commit"]
    states = Counter[str]()
    problems = []
    for path in files_of(root, commit):
        if not path.endswith(OLD):
            continue
        is_old = (root / path).is_file()
        is_new = (root / present_name(path)).is_file()
        if is_old and is_new:
            problems.append(f"{path}: `{NEW}` is there too")
        elif not is_old and not is_new:
            problems.append(f"{path}: gone")
        states["old" if is_old else "new" if is_new else "gone"] += 1
    for problem in problems:
        print(f"rename-baseline: {problem}", file=sys.stderr)
    found = f"{states['old']} `{OLD}`, {states['new']} `{NEW}`, {states['gone']} gone"
    print(f"{states.total()} sources of {commit[:8]}: {found}")
    return 1 if problems else 0


def main(arguments: list[str] | None = None, root: Path = ROOT) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    commands = parser.add_subparsers(dest="command", required=True)
    writer = commands.add_parser("write", help="write the baseline of a commit")
    writer.add_argument("--commit", required=True)
    writer.add_argument("--program", required=True, help="a compiler that was built from the commit")
    commands.add_parser("compare", help="look for each source of the baseline")
    options = parser.parse_args(arguments)
    if options.command == "write":
        return write(root, options.commit, options.program)
    return compare(root)


if __name__ == "__main__":
    sys.exit(main())
