#!/usr/bin/env python3
"""Compare this version with the last release, as `docs/compatibility-migration-policy.md`
promises.

    removals   what left `std` gave a warning in the last release, and has a help now
    examples   the examples of the last release still work with this compiler
    packages   so do the packages of that time (this needs the network)

The last release is the newest tag `v1.2.3` that is not newer than the version in
`Cargo.toml` and not this commit. A shallow clone gets the tags with

    git fetch --depth=1 origin 'refs/tags/v*:refs/tags/v*'

Before the first release there is nothing to compare, and each command says so.
`scripts/release/expected-breaks.txt` lists what a change breaks on purpose.
"""

from __future__ import annotations

import argparse
import ast
import json
import re
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
from collections import Counter
from pathlib import Path
from typing import NamedTuple

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/ci"))

import example_programs as programs  # noqa: E402
import liyana_names  # noqa: E402
import packages as package_gate  # noqa: E402

BASELINE = "docs/std-api-baseline.json"
POLICY = "src/std_policy.rs"
CHANGES = "CHANGELOG.md"
# One file for each change since the last release.
OPEN_CHANGES = "changes"
EXPECTED = "scripts/release/expected-breaks.txt"
PACKAGES = "scripts/ci/packages.txt"
# How a package is called in `EXPECTED`.
PACKAGE = "package:"
TAG = re.compile(r"v(\d+)\.(\d+)\.(\d+)")
CODE = re.compile(r"\b(E\d{4})\b")
ENTRY = re.compile(r"(\S+)\s+((?:E\d{4},)*E\d{4})\s+#\s*(\S.*)")
TIME_LIMIT = 300  # seconds for one command

Version = tuple[int, int, int]


class Release(NamedTuple):
    tag: str
    version: Version


class Name(NamedTuple):
    """A part of `std` that a program can use."""

    module: str
    kind: str
    name: str

    def __str__(self) -> str:
        return f"the {self.kind} `{self.module}.{self.name}`"


def git(root: Path, *arguments: str) -> str:
    command = ["git", "-C", str(root), *arguments]
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout


def version_here(root: Path) -> Version:
    manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    major, minor, patch = manifest["package"]["version"].split("-")[0].split(".")
    return int(major), int(minor), int(patch)


def last_release(root: Path) -> Release | None:
    """The release before this one."""
    here = version_here(root)
    this_commit = set(git(root, "tag", "--points-at", "HEAD").split())
    releases = []
    for tag in git(root, "tag", "--list", "v*").split():
        match = TAG.fullmatch(tag)
        if match and tag not in this_commit:
            major, minor, patch = map(int, match.groups())
            if (major, minor, patch) <= here:
                releases.append(Release(tag, (major, minor, patch)))
    return max(releases, key=lambda release: release.version, default=None)


def public_names(baseline: str, with_unstable: bool = False) -> set[Name]:
    """The names in a file such as `docs/std-api-baseline.json` that a program can use."""
    names = set()
    for symbol in json.loads(baseline)["symbols"]:
        # An `impl` has no name. What it gives to a program goes away with its type or trait.
        if symbol.get("visibility") or symbol["kind"] == "impl":
            continue
        if symbol.get("unstable") and not with_unstable:
            continue
        name = re.match(r"\w+(?:::\w+)?", symbol["signature"])
        # The names of the runtime functions are not for programs.
        if name and name[0].startswith("aic_"):
            continue
        if name is None:
            sys.exit(f"last_release.py: no name in `{symbol['signature']}`")
        kind = "method" if "::" in name[0] else {"fn": "function"}.get(symbol["kind"], symbol["kind"])
        names.add(Name(symbol["module"], kind, name[0]))
    return names


def table(policy: str, name: str) -> str:
    """The text of a table in `src/std_policy.rs`."""
    match = re.search(rf"pub static {name}: .*?= &\[\n(.*?)^\];", policy, re.DOTALL | re.MULTILINE)
    if match is None:
        sys.exit(f"last_release.py: {POLICY} has no table {name}")
    return match[1]


def deprecated(policy: str) -> set[tuple[str, str]]:
    rows = re.findall(r'module: "([^"]+)",\s*symbol: "([^"]+)"', table(policy, "DEPRECATED_APIS"))
    return set(rows)


def helps(policy: str) -> tuple[set[str], set[tuple[str, str]]]:
    """The modules and the names whose use gets a help that says what to write now."""
    modules = re.findall(r'^    \(\s*"([^"]+)"', table(policy, "REMOVED_MODULES"), re.MULTILINE)
    names = set()
    rows = re.findall(r'\(\s*"([^"]+)",\s*&\[(.*?)\]', table(policy, "REMOVED_ITEMS"), re.DOTALL)
    for module, list_of_names in rows:
        names.update((module, name) for name in re.findall(r'"([^"]+)"', list_of_names))
    return set(modules), names


def removal_problems(root: Path, release: Release) -> list[str]:
    def before(file: str) -> str:
        return git(root, "show", f"{release.tag}:{file}")

    def now(file: str) -> str:
        return (root / file).read_text(encoding="utf-8")

    # A name can also become unstable or another kind: `liyana std-compat` looks at that.
    present = {
        (it.module, it.name) for it in public_names(now(BASELINE), with_unstable=True)
    }
    gone = [it for it in public_names(before(BASELINE)) if (it.module, it.name) not in present]
    warned = deprecated(before(POLICY))
    modules, items = helps(now(POLICY))
    new_changes = now(CHANGES).split(f"\n## {release.tag[1:]} ")[0]
    for file in sorted((root / OPEN_CHANGES).glob("*.md")):
        if file.name != "README.md":
            new_changes += file.read_text(encoding="utf-8")
    here = version_here(root)

    problems = []
    for it in sorted(gone):
        if release.version[0] >= 1:
            problems.append(f"{it} is gone. Since 1.0 a function stays in `std`, with a warning")
            continue
        if release.version != here and release.version[:2] == here[:2]:
            problems.append(f"{it} is gone. A patch version takes nothing away")
        if it.kind == "function" and (it.module, it.name) not in warned:
            problems.append(f"{it} is gone, and {release.tag} gave no warning: "
                            "keep it for one more version, in `DEPRECATED_APIS`")
        # The help of a type is the one that counts for its methods.
        if it.kind != "method" and it.module not in modules and (it.module, it.name) not in items:
            problems.append(f"{it} is gone: say in `REMOVED_ITEMS` what to write now")
        owner = it.name.split("::")[0]
        if not any(f"`{name}`" in new_changes for name in (owner, it.name, it.module,
                                                          f"{it.module}.{owner}")):
            problems.append(f"{it} is gone: a file in {OPEN_CHANGES}/ needs a line with its name")
    return problems


def check_removals(root: Path) -> int:
    release = last_release(root)
    if release is None:
        print("last_release.py removals: there is no earlier release, so nothing was compared")
        return 0
    problems = removal_problems(root, release)
    for problem in problems:
        print(f"last_release.py removals: {problem}", file=sys.stderr)
    if not problems:
        print(f"last_release.py removals: ok, compared with {release.tag}")
    return 1 if problems else 0


def expected_breaks(root: Path) -> dict[str, frozenset[str]]:
    entries = {}
    for number, line in enumerate((root / EXPECTED).read_text(encoding="utf-8").splitlines(), 1):
        if not line.strip() or line.startswith("#"):
            continue
        match = ENTRY.fullmatch(line.strip())
        if match is None or match[1] in entries:
            sys.exit(f"{EXPECTED}:{number}: write each name once, as "
                     f"`path E1234[,E5678] # the line in {OPEN_CHANGES}/`")
        entries[match[1]] = frozenset(match[2].split(","))
    return entries


def not_finishing(script: Path) -> set[str]:
    """The programs that the release did not build, from its `example_programs.py`."""
    for node in ast.parse(script.read_text(encoding="utf-8")).body:
        if isinstance(node, ast.Assign) and ast.unparse(node.targets[0]) == "NOT_FINISHING":
            return set(ast.literal_eval(node.value))
    sys.exit(f"last_release.py: {script} has no table NOT_FINISHING")


class Outcome(NamedTuple):
    example: str
    step: str
    # `None`: it works.
    codes: frozenset[str] | None = None
    output: str = ""


def try_example(aic: str, example: str, builds: bool) -> Outcome:
    def run(step: str, *arguments: str, scratch: Path) -> Outcome | None:
        try:
            result = programs.run_aic(aic, *arguments, scratch=scratch, timeout=TIME_LIMIT)
        except subprocess.TimeoutExpired:
            return Outcome(example, step, frozenset(), f"no end after {TIME_LIMIT} seconds")
        output = (result.stdout + result.stderr).decode(errors="replace")
        if result.returncode == 0:
            return None
        return Outcome(example, step, frozenset(CODE.findall(output)), output)

    with programs.example(example) as (target, scratch):
        failed = run("check", "check", example, scratch=scratch)
        if failed is None and builds:
            program = str(liyana_names.main_of(Path(target))) if Path(target).is_dir() else target
            output = str(scratch / "program")
            failed = run("build", "build", program, "-o", output, scratch=scratch)
    return failed or Outcome(example, "build" if builds else "check")


def example_problems(
    outcomes: list[Outcome], expected: dict[str, frozenset[str]], release: Release
) -> list[str]:
    problems = []
    if release.version[0] >= 1 and expected:
        problems.append(f"{EXPECTED} must be empty: since 1.0 nothing breaks an older program")
    known = {outcome.example: outcome for outcome in outcomes}
    for example, codes in expected.items():
        outcome = known.get(example)
        if outcome is None:
            problems.append(f"{example}: {release.tag} has nothing with this name that worked; "
                            f"remove it from {EXPECTED}")
        elif outcome.codes is None:
            problems.append(f"{example}: it works; remove it from {EXPECTED}")
        elif outcome.codes != codes:
            found = ",".join(sorted(outcome.codes)) or "no code"
            problems.append(f"{example}: {EXPECTED} expects {','.join(sorted(codes))}, "
                            f"and `liyana {outcome.step}` reports {found}\n{outcome.output.rstrip()}")
    for outcome in outcomes:
        if outcome.codes is not None and outcome.example not in expected:
            problems.append(
                f"{outcome.example}: it worked in {release.tag}, and `liyana {outcome.step}` fails now. "
                f"Correct the compiler, or put it with its line of {OPEN_CHANGES}/ into "
                f"{EXPECTED}\n{outcome.output.rstrip()}"
            )
    return problems


def check_examples(root: Path, options: argparse.Namespace) -> int:
    release = last_release(root)
    if release is None:
        print("last_release.py examples: there is no earlier release, so nothing was built")
        return 0
    started = time.monotonic()
    aic = programs.compiler(options)
    expected = {name: codes for name, codes in expected_breaks(root).items()
                if not name.startswith(PACKAGE)}
    with tempfile.TemporaryDirectory(prefix="liyana-last-release.") as folder:
        archive = Path(folder) / "release.tar"
        git(root, "archive", "--output", str(archive), release.tag, "examples", "scripts/ci")
        tree = (Path(folder) / "tree").resolve()
        with tarfile.open(archive) as files:
            files.extractall(tree, filter="data")
        # The helpers read the examples and the lists of the release.
        programs.ROOT = tree
        programs.CHECK_FAILURES = tree / "scripts/ci/example-check-failures.txt"
        failing = programs.read_check_failures()
        builds = set(programs.find_programs())
        builds -= not_finishing(tree / "scripts/ci/example_programs.py")
        files = [it.relative_to(tree).as_posix() for it in liyana_names.sources(tree / "examples")]
        worked = [it for it in files if it not in failing]
        outcomes = list(programs.map_parallel(
            lambda it: try_example(aic, it, it in builds), worked, options.jobs))
    counts = Counter(f"{it.step} {'ok' if it.codes is None else 'failed'}" for it in outcomes)
    problems = example_problems(outcomes, expected, release)
    return programs.report(f"examples of {release.tag}", counts, started, problems)


def check_packages(root: Path, options: argparse.Namespace) -> int:
    release = last_release(root)
    if release is None:
        print("last_release.py packages: there is no earlier release, so nothing was built")
        return 0
    started = time.monotonic()
    time_of_release = int(git(root, "log", "-1", "--format=%ct", release.tag))
    expected = {name: codes for name, codes in expected_breaks(root).items()
                if name.startswith(PACKAGE)}
    outcomes = []
    with package_gate.environment(options.aic) as (aic, env, scratch):
        listed = scratch / "packages.txt"
        listed.write_text(git(root, "show", f"{release.tag}:{PACKAGES}"), encoding="utf-8")
        # Always check the published sources as they were, without applying any migration.
        for number, (name, address, settings, _) in enumerate(package_gate.read_list(listed)):
            folder = scratch / str(number)
            folder.mkdir()
            try:
                version = package_gate.newest_version(address, env, time_of_release)
                package_gate.check(aic, address, version, folder, env | settings)
                outcomes.append(Outcome(PACKAGE + name, version))
            except (package_gate.Broken, liyana_names.Unclear) as error:
                codes = frozenset(CODE.findall(str(error)))
                outcomes.append(Outcome(PACKAGE + name, "test", codes, str(error)))
    counts = Counter("ok" if it.codes is None else "failed" for it in outcomes)
    problems = example_problems(outcomes, expected, release)
    return programs.report(f"packages of {release.tag}", counts, started, problems)


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("removals")
    programs.add_common_options(commands.add_parser("examples"))
    commands.add_parser("packages").add_argument(
        "--liyana", "--aic", dest="aic", help="use this compiler instead of building one")
    options = parser.parse_args()
    if options.command == "removals":
        return check_removals(ROOT)
    if options.command == "packages":
        return check_packages(ROOT, options)
    return check_examples(ROOT, options)


if __name__ == "__main__":
    sys.exit(main())
