#!/usr/bin/env python3
"""Run `aic check` on every example file and compare with the expectations.

Every `*.aic` file under `examples/` must pass `aic check`, unless
`scripts/ci/example-check-failures.txt` lists it. A listed file must fail
`aic check` and report exactly the listed diagnostic codes. The gate also fails
when the list names a file that no longer exists, names a file twice, or has
no reason for an entry, so the list cannot go stale unnoticed.

The gate works with a copy of the compiler: every `cargo` command that runs at
the same time, as in `make -j ci`, puts a new file in the place of
`target/debug/aic`, and a program that starts in that moment is not found.

With `--pass` and `--fail`, the gate also compares its results with the lists of
`examples.sh`, so nothing is checked twice. A project directory in these lists
is one more thing to check.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parents[2]
EXPECTATIONS = ROOT / "scripts" / "ci" / "example-check-failures.txt"
CODE_RE = re.compile(r"\b(E\d{4})\b")
ENTRY_RE = re.compile(r"^(\S+)\s+((?:E\d{4},)*E\d{4})\s+#\s*(\S.*)$")


def load_expectations() -> tuple[dict[str, frozenset[str]], list[str]]:
    expected: dict[str, frozenset[str]] = {}
    errors: list[str] = []
    for number, raw in enumerate(EXPECTATIONS.read_text().splitlines(), start=1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        match = ENTRY_RE.match(line)
        if not match:
            errors.append(
                f"{EXPECTATIONS.name}:{number}: expected '<path> <E1234[,E5678]> # <reason>', got: {raw}"
            )
            continue
        path, codes, _reason = match.groups()
        if path in expected:
            errors.append(f"{EXPECTATIONS.name}:{number}: {path} is listed twice")
            continue
        if not (ROOT / path).is_file():
            errors.append(f"{EXPECTATIONS.name}:{number}: {path} does not exist")
            continue
        expected[path] = frozenset(codes.split(","))
    return expected, errors


def check(aic: str, path: str) -> tuple[str, bool, frozenset[str], str]:
    result = subprocess.run(
        [aic, "check", path],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    output = result.stdout + result.stderr
    return path, result.returncode == 0, frozenset(CODE_RE.findall(output)), output


def parse_arguments() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("aic", help="path of the compiler")
    jobs = os.environ.get("AIC_GATE_JOBS") or min(8, os.cpu_count() or 1)
    parser.add_argument("--jobs", type=int, default=jobs)
    parser.add_argument("--pass", dest="passing", nargs="*", default=[], metavar="PATH")
    parser.add_argument("--fail", dest="failing", nargs="*", default=[], metavar="PATH")
    return parser.parse_args()


def main() -> int:
    options = parse_arguments()
    expected, errors = load_expectations()
    # `.aic-cache/` holds generated test harness sources (gitignored); they
    # are build output, not examples.
    files = sorted(
        str(path.relative_to(ROOT))
        for path in (ROOT / "examples").rglob("*.aic")
        if ".aic-cache" not in path.relative_to(ROOT).parts
    )
    listed = [(path, True) for path in options.passing]
    listed += [(path, False) for path in options.failing]
    projects = sorted({path for path, _ in listed}.difference(files))
    with (
        tempfile.TemporaryDirectory(prefix="aic-compiler.") as folder,
        concurrent.futures.ThreadPoolExecutor(max_workers=max(1, options.jobs)) as pool,
    ):
        aic = shutil.copy2(options.aic, folder)
        # Not the `std` of an installed compiler, see example_programs.py.
        os.environ.setdefault("AIC_STD_ROOT", str(ROOT / "std"))
        results = list(pool.map(lambda path: check(aic, path), files + projects))

    outcomes = {path: (passed, output) for path, passed, _, output in results}
    for path, passes in listed:
        passed, output = outcomes[path]
        if not (ROOT / path).exists():
            errors.append(f"{path}: examples.sh lists it, but it does not exist")
        elif passed != passes:
            errors.append(
                f"{path}: aic check {'passed' if passed else 'failed'}, "
                f"examples.sh expects the opposite\n{output.rstrip()}"
            )

    for path, passed, codes, output in results:
        if path in projects:
            continue
        want = expected.get(path)
        if want is None:
            if not passed:
                errors.append(
                    f"{path}: aic check failed ({', '.join(sorted(codes)) or 'no code'}); "
                    f"fix the example or list it in {EXPECTATIONS.name}\n{output.rstrip()}"
                )
        elif passed:
            errors.append(
                f"{path}: aic check passed, but {EXPECTATIONS.name} expects "
                f"{','.join(sorted(want))}; remove the entry"
            )
        elif codes != want:
            errors.append(
                f"{path}: aic check reported {','.join(sorted(codes)) or 'no code'}, "
                f"{EXPECTATIONS.name} expects {','.join(sorted(want))}\n{output.rstrip()}"
            )

    if errors:
        for error in errors:
            print(f"examples-check-all: {error}", file=sys.stderr)
        return 1
    failing = sum(1 for path in files if path in expected)
    print(
        f"examples-check-all: ok ({len(files)} files, {len(files) - failing} pass, "
        f"{failing} fail as expected; {len(projects)} projects of examples.sh)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
