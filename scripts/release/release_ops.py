#!/usr/bin/env python3
"""Check the sources of a release, and write down what is in them.

    manifest         write the list of the source files with their checksums
    verify-manifest  compare the source files with such a list
    sbom             write the list of the Rust packages in the compiler
    policy           check the documents, the workflows and the support table
    security-audit   check the threat model, the Rust code and the workflows

`docs/maintainer/release-security-ops.md` describes the checks. `release_files.py` makes the
files that a user downloads.
"""

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MANIFEST_VERSION = 1
SBOM_FORMAT = "aicore-sbom-v1"

SUPPORT_PAGE = "docs/release/lts-policy.md"
SUPPORT_TABLE = "docs/release/compatibility-matrix.json"
SUPPORT_TABLE_VERSION = 2
# A promise that is not in this list, such as a number of days, needs a decision first.
BRANCH_FIELDS = {"name", "channel", "supported_versions", "targets"}
REQUIRED_DOCS = [
    "LICENSE-MIT",
    "LICENSE-APACHE",
    "COPYRIGHT.md",
    "SECURITY.md",
    "CHANGELOG.md",
    "docs/spec.md",
    "docs/compatibility-migration-policy.md",
    "docs/security-ops/migration.md",
    "docs/security-threat-model.md",
    "docs/maintainer/release-security-ops.md",
    "docs/release/matrix.md",
    SUPPORT_PAGE,
    SUPPORT_TABLE,
]
RELEASE_WORKFLOW = ".github/workflows/release.yml"
SECURITY_WORKFLOW = ".github/workflows/security.yml"
REQUIRED_WORKFLOWS = [".github/workflows/ci.yml", RELEASE_WORKFLOW, SECURITY_WORKFLOW]
POLICY_GATE = "release_ops.py policy"

THREAT_MODEL = "docs/security-threat-model.md"
THREAT_MODEL_SECTIONS = [
    "## Scope",
    "## Assets",
    "## Trust Boundaries",
    "## Threat Scenarios",
    "## Mitigations",
    "## Residual Risk",
]
# `rustc` rejects `unsafe` code in a crate with this line.
NO_UNSAFE = {
    "src/lib.rs": "#![deny(unsafe_code)]",
    "src/main.rs": "#![forbid(unsafe_code)]",
}
# How many places of a file of the library allow it. Each has a comment that says why it is safe.
UNSAFE_PLACES = {"src/codegen/mod.rs": 2, "src/program_guard.rs": 1}
ALLOWS_UNSAFE = re.compile(r"^\s*#!?\[(?:allow|expect|warn)\(.*\bunsafe_code\b", re.MULTILINE)
FLOATING_ACTION = re.compile(r"^\s*(?:-\s*)?uses:\s*(\S+@(?:main|master))\b", re.MULTILINE)


def fail(message: str) -> None:
    sys.exit(f"release_ops.py: {message}")


def read(root: Path, name: str) -> str | None:
    path = root / name
    return path.read_text(encoding="utf-8") if path.is_file() else None


def write_json(path: Path, value: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def digest_of(fields: list[str]) -> str:
    return hashlib.sha256(b"".join(field.encode() + b"\0" for field in fields)).hexdigest()


def source_files(root: Path) -> list[str]:
    """The files that git knows. Files of a build or of an editor are no sources."""
    result = subprocess.run(["git", "ls-files", "-z"], cwd=root, capture_output=True, check=False)
    if result.returncode != 0:
        fail(f"{root} is no git checkout: {result.stderr.decode(errors='replace').strip()}")
    names = result.stdout.decode().split("\0")
    return sorted(name for name in names if name and (root / name).is_file())


def manifest(root: Path, epoch: int) -> dict:
    files = []
    for name in source_files(root):
        data = (root / name).read_bytes()
        files.append({"path": name, "sha256": hashlib.sha256(data).hexdigest(), "bytes": len(data)})
    return {
        "version": MANIFEST_VERSION,
        "source_date_epoch": epoch,
        "root": ".",
        "file_count": len(files),
        "total_bytes": sum(file["bytes"] for file in files),
        "digest": digest_of([str(value) for file in files for value in file.values()]),
        "files": files,
    }


def manifest_problems(root: Path, expected: dict) -> list[str]:
    if expected.get("version") != MANIFEST_VERSION:
        return [f"the manifest has version {expected.get('version')}, not {MANIFEST_VERSION}"]
    actual = manifest(root, expected["source_date_epoch"])
    old = {file["path"]: file for file in expected["files"]}
    new = {file["path"]: file for file in actual["files"]}
    problems = [f"missing file: {name}" for name in old if name not in new]
    problems += [f"unexpected file: {name}" for name in new if name not in old]
    problems += [f"changed file: {name}" for name in old if name in new and old[name] != new[name]]
    if not problems and actual != expected:
        problems.append("the totals of the manifest do not belong to its files")
    return problems


def sbom(root: Path, epoch: int) -> dict:
    def package(entry: dict, source: str | None = None) -> dict:
        return {
            "name": entry["name"],
            "version": entry["version"],
            "source": source or entry.get("source"),
            "checksum": entry.get("checksum"),
        }

    compiler = package(tomllib.loads(read(root, "Cargo.toml"))["package"], "path")
    locked = tomllib.loads(read(root, "Cargo.lock"))["package"]
    packages = [package(entry) for entry in locked]
    packages.sort(key=lambda entry: [value or "" for value in entry.values()])
    fields = [compiler["name"], compiler["version"]]
    fields += [value or "" for entry in packages for value in entry.values()]
    return {
        "format": SBOM_FORMAT,
        "source_date_epoch": epoch,
        "root_package": compiler,
        "dependencies": packages,
        "digest": digest_of(fields),
    }


def support_table_problems(table: str, page: str) -> list[str]:
    try:
        content = json.loads(table)
    except json.JSONDecodeError as error:
        return [f"{SUPPORT_TABLE} is no JSON: {error}"]
    problems = []
    if content.get("schema_version") != SUPPORT_TABLE_VERSION:
        problems.append(f"{SUPPORT_TABLE} must have schema_version {SUPPORT_TABLE_VERSION}")
    branches = content.get("branches")
    if not branches:
        problems.append(f"{SUPPORT_TABLE} names no branch")
    for branch in branches or []:
        name = branch.get("name")
        problems += [
            f"branch `{name}` has the unknown promise `{field}`"
            for field in sorted(branch.keys() - BRANCH_FIELDS)
        ]
        problems += [
            f"branch `{name}` has no `{field}`"
            for field in sorted(BRANCH_FIELDS)
            if not branch.get(field)
        ]
        problems += [
            f"{SUPPORT_PAGE} does not name `{word}`, which is in {SUPPORT_TABLE}"
            for word in [name, *(branch.get("targets") or [])]
            if word and f"`{word}`" not in page
        ]
    return problems


def policy_problems(root: Path) -> list[str]:
    problems = [
        f"missing file: {name}"
        for name in REQUIRED_DOCS + REQUIRED_WORKFLOWS
        if not (root / name).is_file()
    ]
    table, page = read(root, SUPPORT_TABLE), read(root, SUPPORT_PAGE)
    if table is not None and page is not None:
        problems += support_table_problems(table, page)
    for name in REQUIRED_WORKFLOWS:
        if POLICY_GATE not in (read(root, name) or POLICY_GATE):
            problems.append(f"{name} does not run `{POLICY_GATE}`")
    if "cron:" not in (read(root, SECURITY_WORKFLOW) or "cron:"):
        problems.append(f"{SECURITY_WORKFLOW} has no schedule")
    return problems


def security_problems(root: Path) -> list[str]:
    model = read(root, THREAT_MODEL) or ""
    problems = [
        f"{THREAT_MODEL} has no section `{section}`"
        for section in THREAT_MODEL_SECTIONS
        if section not in model
    ]
    problems += [
        f"{name} does not have the line `{line}`"
        for name, line in NO_UNSAFE.items()
        if line not in (read(root, name) or "").splitlines()
    ]
    for path in sorted((root / "src").rglob("*.rs")):
        name = path.relative_to(root).as_posix()
        places = len(ALLOWS_UNSAFE.findall(path.read_text(encoding="utf-8")))
        if places > UNSAFE_PLACES.get(name, 0):
            problems.append(f"{name} allows `unsafe` code in a place that `UNSAFE_PLACES` does not count")
    for path in sorted((root / ".github/workflows").glob("*.yml")):
        problems += [
            f"{path.name} uses `{action}`, which changes without notice"
            for action in FLOATING_ACTION.findall(path.read_text(encoding="utf-8"))
        ]
    release = read(root, RELEASE_WORKFLOW) or ""
    problems += [
        f"{RELEASE_WORKFLOW} has no `{word}`"
        for word in ["--locked", "permissions:", "concurrency:"]
        if word not in release
    ]
    return problems


def report(check: str, problems: list[str]) -> int:
    for problem in problems:
        print(f"{check}: {problem}", file=sys.stderr)
    if not problems:
        print(f"{check}: ok")
    return 1 if problems else 0


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ["manifest", "sbom"]:
        command = commands.add_parser(name)
        command.add_argument("--output", type=Path, required=True)
        command.add_argument(
            "--source-date-epoch", type=int, default=int(os.environ.get("SOURCE_DATE_EPOCH", "0"))
        )
    commands.add_parser("verify-manifest").add_argument("--manifest", type=Path, required=True)
    commands.add_parser("policy")
    commands.add_parser("security-audit")
    for command in commands.choices.values():
        command.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args()

    if args.command == "policy":
        return report("release policy", policy_problems(args.root))
    if args.command == "security-audit":
        return report("security audit", security_problems(args.root))
    if args.command == "verify-manifest":
        expected = json.loads(args.manifest.read_text(encoding="utf-8"))
        return report("source manifest", manifest_problems(args.root, expected))
    content = {"manifest": manifest, "sbom": sbom}[args.command](args.root, args.source_date_epoch)
    write_json(args.output, content)
    print(f"{args.command}: {args.output} (digest={content['digest']})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
