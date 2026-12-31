#!/usr/bin/env python3
"""Make the files of a release from the programs that the release workflow built.

    open     write the changes since the last release, from the files in changes/
    collect  move them into CHANGELOG.md, as the section of a new version
    changes  write the section of a version in CHANGELOG.md, when it is ready for a release
    pack     write one archive with `liyana`, its old name `aic` and the licenses
    sums     write SHA256SUMS for all files of a release
    notes    write the text of a release: the changes, and how a user checks a download

The files depend only on the input: the same program, `Cargo.lock` and Rust
toolchain give the same archive.
`docs/release/verify-download.md` is the page for the user, and
`scripts/release/check_download.sh` does what that page says.
"""

import argparse
import gzip
import hashlib
import io
import re
import subprocess
import sys
import tarfile
import zipfile
from pathlib import Path

sys.dont_write_bytecode = True
from third_party_licenses import licenses_text  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
SUMS = "SHA256SUMS"
ATTESTATIONS = "attestations.jsonl"
# The licenses belong to each copy of the compiler.
TEXTS = ["LICENSE-MIT", "LICENSE-APACHE", "COPYRIGHT.md"]
# 2020-01-01, because a zip file cannot have a date before 1980.
EPOCH = 1577836800
VERSION = re.compile(r"v[0-9A-Za-z][0-9A-Za-z.+-]*")
TARGET = re.compile(r"(linux|macos|windows)-(x64|arm64)")
# A link of the repository, in a text of Markdown.
LINK = re.compile(r"\]\((?!https?://|#)")
CHANGE_NAME = re.compile(r"[a-z0-9]+(-[a-z0-9]+)*\.md")


def fail(message: str) -> None:
    sys.exit(f"release_files.py: {message}")


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as file:
        while block := file.read(1 << 20):
            digest.update(block)
    return digest.hexdigest()


def rust_library_licenses() -> bytes:
    """The licenses of the Rust standard library, which is a part of `liyana` too."""
    command = ["rustc", "--print", "sysroot"]
    sysroot = subprocess.run(command, cwd=ROOT, capture_output=True, text=True, check=True)
    path = Path(sysroot.stdout.strip()) / "share/doc/rust/COPYRIGHT-library.html"
    if not path.is_file():
        fail(f"the Rust toolchain has no {path}; a toolchain of `rustup` has it")
    return path.read_bytes()


def pack(program: Path, version: str, target: str, output: Path) -> Path:
    if not VERSION.fullmatch(version):
        fail(f"`{version}` is no version such as `v0.1.0`")
    if not TARGET.fullmatch(target):
        fail(f"`{target}` is no target such as `linux-x64`")
    windows = target.startswith("windows")
    # `aic` is the old name of the command. It starts the `liyana` next to it.
    programs = [program.with_name(f"{it}.exe" if windows else it) for it in ("liyana", "aic")]
    if program != programs[0]:
        fail(f"the program must have the name `{programs[0].name}`, not `{program.name}`")
    for file in programs:
        if not file.is_file():
            fail(f"there is no program at {file}")
    folder = f"aicore-{version}-{target}"
    entries = [(file.name, file.read_bytes(), 0o755) for file in programs]
    entries += [(name, (ROOT / name).read_bytes(), 0o644) for name in TEXTS]
    entries.append(("THIRD-PARTY-LICENSES.txt", licenses_text(target).encode(), 0o644))
    entries.append(("RUST-LIBRARY-LICENSES.html", rust_library_licenses(), 0o644))

    output.mkdir(parents=True, exist_ok=True)
    if windows:
        archive = output / f"{folder}.zip"
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as file:
            for name, data, _ in entries:
                info = zipfile.ZipInfo(f"{folder}/{name}", (2020, 1, 1, 0, 0, 0))
                info.compress_type = zipfile.ZIP_DEFLATED
                file.writestr(info, data)
        return archive

    archive = output / f"{folder}.tar.gz"
    with archive.open("wb") as raw:
        with gzip.GzipFile("", "wb", fileobj=raw, mtime=EPOCH) as packed:
            with tarfile.open(fileobj=packed, mode="w", format=tarfile.USTAR_FORMAT) as file:
                for name, data, mode in entries:
                    info = tarfile.TarInfo(f"{folder}/{name}")
                    info.size, info.mode, info.mtime = len(data), mode, EPOCH
                    file.addfile(info, io.BytesIO(data))
    return archive


def release_files(folder: Path) -> list[Path]:
    """The files that the list of checksums covers."""
    files = sorted(path for path in folder.iterdir() if path.is_file())
    return [path for path in files if path.name not in (SUMS, ATTESTATIONS)]


def sums(folder: Path) -> Path:
    files = release_files(folder)
    if not files:
        fail(f"there are no files in {folder}")
    for path in files:
        if re.search(r"\s", path.name):
            fail(f"the name `{path.name}` has a space")
    # `\n` also on Windows, because `shasum` reads a `\r` as a part of the name.
    text = "".join(f"{sha256(path)}  {path.name}\n" for path in files)
    (folder / SUMS).write_bytes(text.encode())
    return folder / SUMS


def change_files() -> list[Path]:
    """One file for each change since the last release."""
    files = sorted((ROOT / "changes").glob("*"), key=lambda path: path.name)
    return [path for path in files if path.name != "README.md"]


def open_changes() -> str:
    """The text of these files, as CHANGELOG.md has it. `changes/README.md` has their form."""
    news, breaks = [], []
    for path in change_files():
        name = f"changes/{path.name}"
        if not CHANGE_NAME.fullmatch(path.name):
            fail(f"{name}: a name has small letters, digits and `-`, and ends with `.md`")
        lines = path.read_text(encoding="utf-8").splitlines()
        if not any(line.strip() for line in lines):
            fail(f"{name} is empty")
        for number, line in enumerate(lines, 1):
            # The links in CHANGELOG.md start at the root of the repository.
            moved = line.replace("](../", "](")
            if re.fullmatch(r"- \S.*", line):
                news.append(moved)
            elif re.fullmatch(r"\| \S.* \| \S.* \|", line):
                breaks.append(moved)
            elif line.strip():
                fail(f"{name}:{number}: write `- what is new` or `| what breaks | what to do |`, "
                     "each in one line")
    parts = []
    if news:
        parts.append("### What is new\n\n" + "\n".join(news))
    if breaks:
        parts.append("### Changes that break older programs\n\n| Change | What to do |\n|---|---|\n"
                     + "\n".join(breaks))
    return "\n\n".join(parts)


def collect(version: str, date: str) -> None:
    if not VERSION.fullmatch(version) or version.startswith("vtest-"):
        fail(f"`{version}` is no version such as `v0.1.0`")
    if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", date):
        fail(f"`{date}` is no date such as `2027-01-15`")
    text = open_changes()
    if not text:
        fail("there are no files in changes/")
    log = ROOT / "CHANGELOG.md"
    head, first, rest = log.read_text(encoding="utf-8").partition("\n## ")
    if f"{first}{rest}".count(f"\n## {version[1:]} "):
        fail(f"CHANGELOG.md has a section for {version[1:]} already")
    section = f"\n## {version[1:]} ({date})\n\n{text}\n"
    log.write_text(f"{head}{section}{first}{rest}", encoding="utf-8")
    for path in change_files():
        path.unlink()


def changes(version: str, repository: str) -> str:
    """The section of `version` in CHANGELOG.md. A test version takes the open changes, or
    the newest section when there are none."""
    if not VERSION.fullmatch(version):
        fail(f"`{version}` is no version such as `v0.1.0`")
    sections = re.split(r"^## ", (ROOT / "CHANGELOG.md").read_text(encoding="utf-8"), flags=re.M)
    if version.startswith("vtest-"):
        waiting = open_changes()
        section = f"next\n{waiting}" if waiting else sections[1]
    else:
        if waiting := change_files():
            fail(f"changes/{waiting[0].name} is not in CHANGELOG.md yet: "
                 "`release_files.py collect` moves all files of changes/ there")
        section = next((it for it in sections if it.startswith(f"{version[1:]} ")), None)
        if section is None:
            fail(f"CHANGELOG.md has no section `## {version[1:]} (date)`")
        if not re.match(r"\S+ \(\d{4}-\d{2}-\d{2}\)\n", section):
            fail(f"CHANGELOG.md has no date for {version[1:]}: `## {section.splitlines()[0]}`")
        manifest = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
        if f'\nversion = "{version[1:]}"\n' not in manifest:
            fail(f"Cargo.toml has another version than {version[1:]}")
    # A link in the file starts at the root of the repository.
    base = f"https://github.com/{repository}/blob/{version}/"
    text = section.split("\n", 1)[1].strip()
    return LINK.sub(f"]({base}", text)


def notes(folder: Path, version: str, repository: str) -> str:
    lines = [
        changes(version, repository),
        "",
        "## Check your download",
        "",
        f"Each file is built by the workflow `release.yml` of this repository from the tag `{version}`."
        " You can check that with public information:"
        f" [the commands](https://github.com/{repository}/blob/{version}/docs/release/verify-download.md).",
        "",
        "| File | SHA-256 |",
        "|---|---|",
    ]
    lines += [f"| `{path.name}` | `{sha256(path)}` |" for path in release_files(folder)]
    return "\n".join(lines) + "\n"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("open")
    command = commands.add_parser("collect")
    command.add_argument("--version", required=True)
    command.add_argument("--date", required=True)
    command = commands.add_parser("changes")
    command.add_argument("--version", required=True)
    command.add_argument("--repository", required=True)
    command = commands.add_parser("pack")
    command.add_argument("--program", type=Path, required=True)
    command.add_argument("--version", required=True)
    command.add_argument("--target", required=True)
    command.add_argument("--output", type=Path, required=True)
    command = commands.add_parser("sums")
    command.add_argument("folder", type=Path)
    command = commands.add_parser("notes")
    command.add_argument("folder", type=Path)
    command.add_argument("--version", required=True)
    command.add_argument("--repository", required=True)
    args = parser.parse_args()
    if args.command == "pack":
        print(pack(args.program, args.version, args.target, args.output))
    elif args.command == "open":
        print(open_changes())
    elif args.command == "collect":
        collect(args.version, args.date)
    elif args.command == "changes":
        print(changes(args.version, args.repository))
    elif args.command == "sums":
        print(sums(args.folder))
    else:
        sys.stdout.write(notes(args.folder, args.version, args.repository))


if __name__ == "__main__":
    main()
