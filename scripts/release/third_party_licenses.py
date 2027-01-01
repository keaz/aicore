#!/usr/bin/env python3
"""Write the licenses of the Rust packages that are linked into `liyana`.

    third_party_licenses.py --target macos-arm64

The packages come from `cargo metadata`, and the texts from the sources that
`cargo` already has (`cargo fetch --locked`), so this needs no network. The same `Cargo.lock` and target
give the same text. A package without a text, or with a license that is not in
`ACCEPTED`, is an error. `release_files.py pack` puts the text into the archive.
"""

import argparse
import json
import platform
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TRIPLES = {
    "linux-x64": "x86_64-unknown-linux-gnu",
    "linux-arm64": "aarch64-unknown-linux-gnu",
    "macos-x64": "x86_64-apple-darwin",
    "macos-arm64": "aarch64-apple-darwin",
    "windows-x64": "x86_64-pc-windows-msvc",
    "windows-arm64": "aarch64-pc-windows-msvc",
}
# The accepted licenses, and words of each text. When a package offers a choice,
# the first one of this list is taken. All of them allow `MIT OR Apache-2.0` for
# Liyana, and ask only for their text.
ACCEPTED = {
    "MIT": "Permission is hereby granted, free of charge",
    "Apache-2.0": "TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION",
    "ISC": "Permission to use, copy, modify, and",
    "BSD-2-Clause": "Redistribution and use in source and binary forms",
    "BSD-3-Clause": "Redistribution and use in source and binary forms",
    "Zlib": "This software is provided 'as-is'",
    "Unicode-3.0": "UNICODE LICENSE V3",
}
LICENSE_FILE = re.compile(r"(un)?licen[cs]e|copying", re.IGNORECASE)
NOTICE_FILE = re.compile(r"notice|copyright", re.IGNORECASE)


def fail(message: str) -> None:
    sys.exit(f"third_party_licenses.py: {message}")


def this_target() -> str:
    system = {"Darwin": "macos"}.get(platform.system(), platform.system().lower())
    arm = platform.machine().lower() in ("arm64", "aarch64")
    return f"{system}-{'arm64' if arm else 'x64'}"


def linked_packages(manifest: Path, target: str) -> list[dict]:
    """The packages in the program, without those that only build or test it."""
    command = ["cargo", "metadata", "--locked", "--offline", "--format-version", "1"]
    command += ["--manifest-path", str(manifest), "--filter-platform", TRIPLES[target]]
    result = subprocess.run(command, capture_output=True, text=True, encoding="utf-8")
    if result.returncode != 0:
        fail(f"`cargo metadata` failed. Run `cargo fetch --locked` first:\n{result.stderr}")
    metadata = json.loads(result.stdout)
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    root = metadata["resolve"]["root"]
    found, waiting = set(), [root]
    while waiting:
        identity = waiting.pop()
        if identity in found:
            continue
        found.add(identity)
        for dependency in nodes[identity]["deps"]:
            package = packages[dependency["pkg"]]
            # A procedural macro runs in the Rust compiler.
            macro = any("proc-macro" in part["kind"] for part in package["targets"])
            if not macro and any(kind["kind"] is None for kind in dependency["dep_kinds"]):
                waiting.append(dependency["pkg"])
    found.remove(root)
    return sorted((packages[i] for i in found), key=lambda p: (p["name"], p["version"]))


def chosen(expression: str) -> list[str] | None:
    """The licenses to follow, or None when an accepted choice does not exist."""
    text = expression.replace("/", " OR ")
    tokens = re.findall(r"[()]|[^\s()]+(?:\s+WITH\s+[^\s()]+)?", text)

    def one() -> list[str] | None:
        token = tokens.pop(0) if tokens else ""
        if token != "(":
            return [token] if token in ACCEPTED else None
        result = any_of()
        if not tokens or tokens.pop(0) != ")":
            fail(f"cannot read the license `{expression}`")
        return result

    def all_of() -> list[str] | None:
        parts = [one()]
        while tokens and tokens[0] == "AND":
            tokens.pop(0)
            parts.append(one())
        if None in parts:
            return None
        return [name for name in ACCEPTED if any(name in part for part in parts)]

    def any_of() -> list[str] | None:
        choices = [all_of()]
        while tokens and tokens[0] == "OR":
            tokens.pop(0)
            choices.append(all_of())
        order = list(ACCEPTED)
        accepted = [choice for choice in choices if choice is not None]
        return min(accepted, key=lambda c: [order.index(name) for name in c], default=None)

    result = any_of()
    if tokens:
        fail(f"cannot read the license `{expression}`")
    return result


def texts(package: dict, licenses: list[str]) -> list[str]:
    name = f"{package['name']} {package['version']}"
    folder = Path(package["manifest_path"]).parent
    files = [path for path in sorted(folder.iterdir()) if path.is_file()]
    contents = {
        path.name: path.read_text(encoding="utf-8-sig").replace("\r\n", "\n").strip("\n")
        for path in files
        if LICENSE_FILE.match(path.name) or NOTICE_FILE.match(path.name)
    }
    result = []
    for license_name in licenses:
        words = ACCEPTED[license_name]
        found = [
            text
            for file, text in contents.items()
            if LICENSE_FILE.match(file) and words in " ".join(text.split())
        ]
        if not found:
            fail(f"{name} has no file with the text of its license {license_name}")
        result += found
    result += [text for file, text in contents.items() if NOTICE_FILE.match(file)]
    return list(dict.fromkeys(result))


def licenses_text(target: str, manifest: Path = ROOT / "Cargo.toml") -> str:
    line = "=" * 80
    summary, parts = [], []
    for package in linked_packages(manifest, target):
        name = f"{package['name']} {package['version']}"
        if not package["license"]:
            fail(f"{name} does not name its license in `Cargo.toml`")
        licenses = chosen(package["license"])
        if licenses is None:
            fail(
                f"{name} has the license `{package['license']}`, "
                f"and only these are accepted: {', '.join(ACCEPTED)}"
            )
        used = " AND ".join(licenses)
        summary.append(f"- {name}: {used}")
        parts.append(f"{line}\n{name}\nLicense: {package['license']}\n")
        if used != package["license"]:
            parts.append(f"Used here: {used}\n")
        if package["repository"]:
            parts.append(f"Source: {package['repository']}\n")
        parts.append(f"{line}\n\n" + "\n\n".join(texts(package, licenses)) + "\n\n")
    return (
        "Licenses of other software in `liyana`\n\n"
        f"The compiler `liyana` for {target} contains these Rust packages. Their licenses ask for\n"
        "the texts below. They do not cover the programs that you build with `liyana`.\n\n"
        + "\n".join(summary)
        + "\n\n"
        + "".join(parts)
    ).rstrip("\n") + "\n"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--target", choices=TRIPLES, default=this_target())
    parser.add_argument("--manifest-path", type=Path, default=ROOT / "Cargo.toml")
    args = parser.parse_args()
    text = licenses_text(args.target, args.manifest_path)
    # The same bytes on each system.
    sys.stdout.buffer.write(text.encode())


if __name__ == "__main__":
    main()
