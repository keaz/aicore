#!/usr/bin/env python3
"""Prove the statements of docs/selfhost/README.md about the self-host compiler.

The commands and the expected results come from the table of that page. Without
an option, the lines with "CI" run. `--all` runs the others too, which takes
minutes. `--core-examples` counts the core examples that both compilers accept.
"""

import argparse
import re
import shlex
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PAGE = ROOT / "docs/selfhost/README.md"
HEADING = "## What It Can And Cannot Do"
COLUMNS = ["Statement", "Command", "Output has", "Exit code", "Checked"]


def fail(message: str) -> None:
    sys.exit(f"check_statements.py: {message}")


def cells(line: str) -> list[str]:
    return [cell.strip() for cell in line.strip().strip("|").split("|")]


def statements(text: str) -> list[dict[str, str]]:
    if HEADING not in text:
        fail(f"no heading `{HEADING}`")
    section = text.split(HEADING, 1)[1].split("\n## ", 1)[0]
    lines = [line for line in section.splitlines() if line.startswith("|")]
    if len(lines) < 3 or cells(lines[0]) != COLUMNS:
        fail(f"the table needs the columns {COLUMNS}")
    rows = []
    for line in lines[2:]:
        values = cells(line)
        if len(values) != len(COLUMNS):
            fail(f"not {len(COLUMNS)} cells: {line}")
        row = dict(zip(COLUMNS, values))
        if not re.fullmatch(r"`[^`]+`", row["Command"]):
            fail(f"no command: {line}")
        if not re.fullmatch(r"\d+", row["Exit code"]):
            fail(f"no exit code: {line}")
        if row["Checked"] not in ("CI", "By hand"):
            fail(f"`Checked` is `CI` or `By hand`: {line}")
        rows.append(row)
    return rows


def problem_of(row: dict[str, str], programs: dict[str, str], timeout: int) -> str | None:
    command = shlex.split(row["Command"].strip("`"))
    command[0] = programs.get(command[0], command[0])
    if command[1:2] == ["scripts/selfhost/check_statements.py"]:
        command += ["--compiler", programs["aic_selfhost"], "--aic", programs["aic"]]
    try:
        result = subprocess.run(
            command, cwd=ROOT, capture_output=True, text=True, errors="replace", timeout=timeout
        )
    except subprocess.TimeoutExpired:
        return f"no result after {timeout} seconds"
    output = result.stdout + result.stderr
    if result.returncode != int(row["Exit code"]):
        return f"exit code {result.returncode}, not {row['Exit code']}:\n{output[-2000:]}"
    expected = row["Output has"].strip("`")
    if expected not in output:
        return f"`{expected}` is not in the output:\n{output[-2000:]}"
    return None


def count_core_examples(programs: dict[str, str]) -> None:
    def accepted(program: str, files: list[Path], output: Path | None = None) -> list[Path]:
        def check(path: Path) -> bool:
            command = [programs[program], "check", str(path)]
            if output:
                command = [programs[program], "build", str(path), "-o", str(output / path.stem)]
            return subprocess.run(command, cwd=ROOT, capture_output=True).returncode == 0

        with ThreadPoolExecutor(4) as pool:
            return [path for path, ok in zip(files, pool.map(check, files)) if ok]

    files = sorted((ROOT / "examples/core").glob("*.aic"))
    by_rust = accepted("aic", files)
    by_selfhost = accepted("aic_selfhost", by_rust)
    with tempfile.TemporaryDirectory() as folder:
        built = accepted("aic_selfhost", by_selfhost, Path(folder))
    print(f"{len(files)} core examples")
    print(f"accepted by aic: {len(by_rust)}")
    print(f"accepted by aic_selfhost: {len(by_selfhost)}")
    print(f"built by aic_selfhost: {len(built)}")
    fewer = 5 * len(by_selfhost) < len(by_rust)
    print(f"less than one fifth: {'yes' if fewer else 'no'}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--compiler", default="target/aic_selfhost_candidate", help="aic_selfhost")
    parser.add_argument("--aic", default="target/debug/aic")
    parser.add_argument("--timeout", type=int, default=300, help="seconds for each CI line")
    parser.add_argument("--all", action="store_true", help="also the lines `By hand`")
    parser.add_argument("--core-examples", action="store_true")
    parser.add_argument("--list", action="store_true", help="print the commands and run nothing")
    args = parser.parse_args()

    rows = statements(PAGE.read_text(encoding="utf-8"))
    if args.list:
        for row in rows:
            print(f"{row['Checked']}: {row['Command'].strip('`')}")
        return

    programs = {}
    for name, path in (("aic_selfhost", args.compiler), ("aic", args.aic)):
        programs[name] = str((ROOT / path).resolve())
        if not Path(programs[name]).is_file():
            fail(f"there is no `{name}` at {path}; {PAGE.relative_to(ROOT)} says how to build it")
    if args.core_examples:
        count_core_examples(programs)
        return

    chosen = [row for row in rows if args.all or row["Checked"] == "CI"]
    if not chosen:
        fail("no line to check")
    failed = 0
    for row in chosen:
        by_hand = row["Checked"] == "By hand"
        problem = problem_of(row, programs, 7200 if by_hand else args.timeout)
        print(f"{'FAILED' if problem else 'ok'}: {row['Statement']}")
        if problem:
            failed += 1
            print(f"  {row['Command'].strip('`')}\n  {problem}")
    if failed:
        fail(f"{failed} of {len(chosen)} statements are not true")
    print(f"{len(chosen)} statements are true")


if __name__ == "__main__":
    main()
