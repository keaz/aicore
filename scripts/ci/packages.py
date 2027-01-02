#!/usr/bin/env python3
"""Builds the packages of `packages.txt` with this compiler.

    packages.py                      the list next to this script
    packages.py --list FILE          another list
    packages.py --liyana PATH        a compiler that is built already
    packages.py --update             write the list of the proved places

A change of the language can break a package that lives in another repository.
So this script gets the newest version of each package and runs what its author
runs: `liyana check` and `liyana test`, and `liyana build` for its examples. It goes on
after a broken package, and its last line names all of them.

For a tag with a documented migration, test the compiler's suggested fix and the
pinned upstream revision. Their sources must agree. No newer tag gets this treatment.

It also builds the tests and the examples with the checks that the compiler proves, which
finds a wrong proof. And it compares the proved places of the package with
`benchmarks/checks/packages.json`: a package that loses a proof is broken.

It does not run the `ci.sh` of a package. That script also checks the format, and
after a change of `liyana fmt` no package can pass with the old and the new compiler.
What the tests of a package need is in its line of the list.

It needs the network for the addresses of the list, so `make ci` does not run
it. `.github/workflows/packages.yml` does.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
from collections.abc import Iterator
from contextlib import contextmanager
from pathlib import Path
from typing import NamedTuple

import example_programs as examples
import liyana_names
from proved_places import Functions, compared, read_programs, report_of, written

LIST = Path(__file__).with_name("packages.txt")
SETTING = re.compile(r"((?:LIYANA|AIC)_[A-Z0-9_]+)=(\S*)")
MIGRATION = re.compile(r"migrate=(v?\d+\.\d+\.\d+):([0-9a-f]{40}):(E\d{4}):([0-9a-f]{40})")
VERSION = re.compile(r"refs/tags/(v?(\d+)\.(\d+)\.(\d+))$")
PROVED = examples.ROOT / "benchmarks/checks/packages.json"
TIME_LIMIT = 600  # seconds for one command


class Migration(NamedTuple):
    tag: str
    commit: str
    error: str
    upstream: str


class Package(NamedTuple):
    name: str
    address: str
    settings: dict[str, str]
    migration: Migration | None


class Broken(Exception):
    """A package does not work. The text says what failed."""


def read_list(file: Path) -> list[Package]:
    packages = []
    for line in file.read_text(encoding="utf-8").splitlines():
        words = line.split("#")[0].split()
        if not words:
            continue
        migration = None
        if match := MIGRATION.fullmatch(words[-1]):
            migration = Migration(*match.groups())
            words.pop()
        settings = [SETTING.fullmatch(word) for word in words[2:]]
        if len(words) < 2 or None in settings or any(word.startswith("-") for word in words):
            raise SystemExit(
                f"{file}: `{line}` is not `name address LIYANA_NAME=value ..`"
                " with an optional migrate=tag:commit:error:upstream"
            )
        settings = dict(setting.groups() for setting in settings)
        packages.append(Package(words[0], words[1], settings, migration))
    return packages


def run(name: str, command: list[str], env: dict[str, str]) -> str:
    try:
        result = subprocess.run(
            command,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            errors="replace",
            timeout=TIME_LIMIT,
        )
    except subprocess.TimeoutExpired:
        raise Broken(f"{name}: no end after {TIME_LIMIT} seconds") from None
    if result.returncode != 0:
        lines = result.stdout.strip().splitlines()[-40:]
        raise Broken("\n".join([f"{name}: exit code {result.returncode}", *lines]))
    return result.stdout


def newest_version(address: str, env: dict[str, str], before: int | None = None) -> str:
    """The newest version, or the newest one that was there at the time `before`."""
    if before is None:
        tags = run("git ls-remote", ["git", "ls-remote", "--tags", "--refs", "--", address], env)
    else:
        with tempfile.TemporaryDirectory(prefix="liyana-package-tags.") as folder:
            clone = ["git", "clone", "--quiet", "--bare", "--filter=blob:none"]
            run("git clone", [*clone, "--", address, folder], env)
            shown = "--format=%(creatordate:unix) %(refname)"
            all_tags = run("git tags", ["git", "-C", folder, "for-each-ref", shown, "refs/tags"], env)
        tags = "\n".join(it for it in all_tags.splitlines() if int(it.split()[0]) <= before)
    versions = [match.groups() for match in map(VERSION.search, tags.splitlines()) if match]
    if not versions:
        raise Broken("it has no tag such as `v0.1.0`")
    return max(versions, key=lambda version: tuple(map(int, version[1:])))[0]


def examples_of(package: Path) -> list[Path]:
    """The projects and the single programs in the folder `examples`."""
    folder = package / "examples"
    projects = sorted(
        {file.parent for name in liyana_names.MANIFEST for file in folder.rglob(name)}
    )
    programs = [
        file
        for file in liyana_names.sources(folder, can_be_empty=True)
        if not any(project in file.parents for project in projects)
        and examples.MAIN.search(file.read_text(encoding="utf-8"))
    ]
    return projects + programs


def check_tree(aic: str, package: Path, env: dict[str, str]) -> None:
    for project in [package, *examples_of(package)]:
        shown = project.relative_to(package)
        manifest = liyana_names.file_of(project, liyana_names.MANIFEST)
        if manifest and not liyana_names.file_of(project, liyana_names.LOCKFILE):
            run(f"liyana lock {shown}", [aic, "lock", str(project)], env)
        run(f"liyana check {shown}", [aic, "check", str(project)], env)
        if project == package:
            run("liyana test", [aic, "test", str(project)], env)
            checked = env | {"LIYANA_CHECK_PROOFS": "1"}
            run("liyana test with LIYANA_CHECK_PROOFS=1", [aic, "test", str(project)], checked)
        else:
            program = liyana_names.main_of(project) if project.is_dir() else project
            build = [aic, "build", str(program), "-o", str(package.parent / "example")]
            run(f"liyana build {shown}", build, env)


def migrate(aic: str, package: Path, pin: Migration, env: dict[str, str]) -> Path:
    """Apply a single known fix in the scratch checkout and verify it against upstream."""
    git = ["git", "-C", str(package)]
    if run("git rev-parse", [*git, "rev-parse", "HEAD"], env).strip() != pin.commit:
        raise Broken(f"tag moved: {pin.tag} must still be {pin.commit}")
    command = [aic, "diag", "apply-fixes", "--json", str(package)]
    try:
        report = json.loads(run("liyana diag apply-fixes", command, env))
        errors = [d["code"] for d in report["diagnostics"] if d["severity"] == "error"]
        complete = (
            report["ok"] and report["applied_count"] == 1
            and report["skipped_count"] == 0 and not report["conflicts"]
        )
    except (ValueError, KeyError, TypeError) as error:
        raise Broken("invalid report from liyana diag apply-fixes") from error
    if errors != [pin.error] or not complete:
        raise Broken(f"expected only {pin.error} and one fix, got {errors}")

    upstream = package.parent / "upstream"
    run("git fetch", [*git, "fetch", "--depth=1", "--no-tags", "origin", pin.upstream], env)
    run("git worktree", [*git, "worktree", "add", "--detach", str(upstream), pin.upstream], env)

    def sources(root: Path) -> dict[Path, bytes]:
        return {
            p.relative_to(root).with_suffix(""): p.read_bytes()
            for p in liyana_names.sources(root / "src")
        }

    if sources(package) != sources(upstream):
        raise Broken(f"different sources after migration and at {pin.upstream}")
    return upstream


def check(
    aic: str, address: str, version: str, folder: Path, env: dict[str, str],
    migration: Migration | None = None,
) -> Migration | None:
    """Check the newest tag and return the migration actually used, if any."""
    package = folder / "package"
    clone = ["git", "clone", "--quiet", "--depth=1", "--branch", version]
    run("git clone", [*clone, "--", address, str(package)], env)
    if migration and migration.tag != version:
        migration = None
    if migration:
        upstream = migrate(aic, package, migration, env)
        check_tree(aic, upstream, env)
    check_tree(aic, package, env)
    return migration


@contextmanager
def environment(aic: str | None) -> Iterator[tuple[str, dict[str, str], Path]]:
    """The compiler, the variables for all commands, and a folder for the packages."""
    with tempfile.TemporaryDirectory(prefix="liyana-packages.") as scratch:
        env = dict(
            os.environ,
            LIYANA_HOME=str(Path(scratch) / "home"),
            GIT_ALLOW_PROTOCOL="https:ssh:file",
            GIT_TERMINAL_PROMPT="0",
        )
        yield aic or examples.copy_compiler(Path(scratch) / "liyana"), env, Path(scratch)


def proved_places(aic: str, package: Path, env: dict[str, str]) -> Functions:
    command = [aic, "check", str(package), "--show-checks=all", "--json"]
    functions = report_of(run("liyana check --show-checks", command, env), 0)
    if isinstance(functions, str):
        raise Broken(functions)
    return functions


def main() -> int:
    parser = argparse.ArgumentParser(description="Builds packages with this compiler.")
    parser.add_argument("--list", type=Path, default=LIST, help="the packages")
    parser.add_argument(
        "--liyana", "--aic", dest="aic", help="the compiler; without it, the script builds one"
    )
    parser.add_argument("--update", action="store_true", help=f"write {PROVED.name}")
    arguments = parser.parse_args()
    packages = read_list(arguments.list)
    if not packages:
        print(f"packages: the list {arguments.list.name} is empty, so nothing was built")
        return 0

    with environment(arguments.aic) as (aic, env, scratch):
        broken = []
        migrated = []
        before, now = read_programs(PROVED), {}
        for number, (name, address, settings, pin) in enumerate(packages):
            folder = scratch / str(number)
            folder.mkdir()
            version = "no version"
            try:
                version = newest_version(address, env)
                package_env = env | settings
                migration = check(aic, address, version, folder, package_env, pin)
                proofs = proved_places(aic, folder / "package", package_env)
                if migration:
                    if proofs != proved_places(aic, folder / "upstream", package_env):
                        raise Broken("different proofs after migration and upstream")
                    version += f" after migration ({migration.error}) and {migration.upstream}"
                    migrated.append(name)
                now[name] = proofs
                lost, notes = compared(name, before.get(name, {}), proofs)
                for text in notes:
                    print(f"note    {text}")
                if lost and not arguments.update:
                    reason = "lost proofs, `make packages-update` accepts it"
                    raise Broken("\n".join([reason, *lost]))
                print(f"ok      {name} {version}", flush=True)
            except (Broken, liyana_names.Unclear) as error:
                broken.append(name)
                print(f"BROKEN  {name} {version}: {error}", flush=True)
    if arguments.update:
        PROVED.write_text(written(before | now), encoding="utf-8")
    if broken:
        print(f"packages: {len(broken)} of {len(packages)} are broken: {', '.join(broken)}")
        return 1
    details = f" (after migration: {', '.join(migrated)})" if migrated else ""
    print(f"packages: all {len(packages)} work{details}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
