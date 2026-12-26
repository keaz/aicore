#!/usr/bin/env python3
"""Builds the packages of `packages.txt` with this compiler.

    packages.py                      the list next to this script
    packages.py --list FILE          another list
    packages.py --aic PATH           a compiler that is built already

A change of the language can break a package that lives in another repository.
So this script gets the newest version of each package and runs what its author
runs: `aic check` and `aic test`, and `aic build` for its examples. It goes on
after a broken package, and its last line names all of them.

It does not run the `ci.sh` of a package. That script also checks the format, and
after a change of `aic fmt` no package can pass with the old and the new compiler.
What the tests of a package need is in its line of the list.

It needs the network for the addresses of the list, so `make ci` does not run
it. `.github/workflows/packages.yml` does.
"""

from __future__ import annotations

import argparse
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

LIST = Path(__file__).with_name("packages.txt")
SETTING = re.compile(r"(AIC_[A-Z0-9_]+)=(\S*)")
VERSION = re.compile(r"refs/tags/(v?(\d+)\.(\d+)\.(\d+))$")
TIME_LIMIT = 600  # seconds for one command


class Package(NamedTuple):
    name: str
    address: str
    settings: dict[str, str]


class Broken(Exception):
    """A package does not work. The text says what failed."""


def read_list(file: Path) -> list[Package]:
    packages = []
    for line in file.read_text(encoding="utf-8").splitlines():
        words = line.split("#")[0].split()
        if not words:
            continue
        settings = [SETTING.fullmatch(word) for word in words[2:]]
        if len(words) < 2 or None in settings or any(word.startswith("-") for word in words):
            raise SystemExit(f"{file}: `{line}` is not `name address AIC_NAME=value ..`")
        settings = dict(setting.groups() for setting in settings)
        packages.append(Package(words[0], words[1], settings))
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
        with tempfile.TemporaryDirectory(prefix="aic-package-tags.") as folder:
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
    projects = [file.parent for file in sorted(folder.rglob("aic.toml"))]
    programs = [
        file
        for file in sorted(folder.rglob("*.aic"))
        # macOS writes files such as `._main.aic` on a drive with exFAT.
        if not file.name.startswith(".")
        and not any(project in file.parents for project in projects)
        and examples.MAIN.search(file.read_text(encoding="utf-8"))
    ]
    return projects + programs


def check(aic: str, address: str, version: str, folder: Path, env: dict[str, str]) -> None:
    package = folder / "package"
    clone = ["git", "clone", "--quiet", "--depth=1", "--branch", version]
    run("git clone", [*clone, "--", address, str(package)], env)
    for project in [package, *examples_of(package)]:
        shown = project.relative_to(package)
        if (project / "aic.toml").is_file() and not (project / "aic.lock").exists():
            run(f"aic lock {shown}", [aic, "lock", str(project)], env)
        run(f"aic check {shown}", [aic, "check", str(project)], env)
        if project == package:
            run("aic test", [aic, "test", str(project)], env)
        else:
            program = project / "src/main.aic" if project.is_dir() else project
            build = [aic, "build", str(program), "-o", str(folder / "example")]
            run(f"aic build {shown}", build, env)


@contextmanager
def environment(aic: str | None) -> Iterator[tuple[str, dict[str, str], Path]]:
    """The compiler, the variables for all commands, and a folder for the packages."""
    with tempfile.TemporaryDirectory(prefix="aic-packages.") as scratch:
        env = dict(
            os.environ,
            AIC_HOME=str(Path(scratch) / "home"),
            GIT_ALLOW_PROTOCOL="https:ssh:file",
            GIT_TERMINAL_PROMPT="0",
        )
        yield aic or examples.copy_compiler(Path(scratch) / "aic"), env, Path(scratch)


def main() -> int:
    parser = argparse.ArgumentParser(description="Builds packages with this compiler.")
    parser.add_argument("--list", type=Path, default=LIST, help="the packages")
    parser.add_argument("--aic", help="the compiler; without it, the script builds one")
    arguments = parser.parse_args()
    packages = read_list(arguments.list)
    if not packages:
        print(f"packages: the list {arguments.list.name} is empty, so nothing was built")
        return 0

    with environment(arguments.aic) as (aic, env, scratch):
        broken = []
        for number, (name, address, settings) in enumerate(packages):
            folder = scratch / str(number)
            folder.mkdir()
            version = "no version"
            try:
                version = newest_version(address, env)
                check(aic, address, version, folder, env | settings)
                print(f"ok      {name} {version}", flush=True)
            except Broken as error:
                broken.append(name)
                print(f"BROKEN  {name} {version}: {error}", flush=True)
    if broken:
        print(f"packages: {len(broken)} of {len(packages)} are broken: {', '.join(broken)}")
        return 1
    print(f"packages: all {len(packages)} work")
    return 0


if __name__ == "__main__":
    sys.exit(main())
