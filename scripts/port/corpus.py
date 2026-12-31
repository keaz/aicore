#!/usr/bin/env python3
"""The corpus of the port: all inputs of the comparison of two compilers (#661).

    corpus.py update              run all tests, and write the corpus (`make port-corpus`)
    corpus.py update --test NAME  the same for the tests of one file, or `lib`, or `none`
    corpus.py check               is each source that the tests compiled in the corpus?
    corpus.py extract FOLDER      write each entry as files, for a compiler

`tests/port/corpus.json` has one line for each entry, and `tests/port/corpus/` has the texts
that are not files of this repository, also one line for each entry. So git merges two
branches that both add entries. `docs/selfhost/port-plan.md` describes the form.

The tests write what they compile with `tests/support/corpus.rs`, when `AIC_RECORD_CORPUS`
names a folder.
"""

from __future__ import annotations

import argparse
import base64
import functools
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import sys
from collections.abc import Iterable, Iterator
from pathlib import Path
from typing import Any, NamedTuple

ROOT = Path(__file__).resolve().parents[2]
CORPUS = Path("tests/port")
INDEX = "corpus.json"
TEXTS = "corpus"
RECORDS = Path("target/port-corpus")
VARIABLE = "AIC_RECORD_CORPUS"
VERSION = 1
# The value of `--test` when only files of the repository came or went.
NO_TEST = "none"
# The names of a project file, the present one first.
MANIFEST = ("liyana.toml", "aic.toml")
WORKSPACE = ("liyana.workspace.toml", "aic.workspace.toml")
LOCKFILE = ("liyana.lock", "aic.lock")
# The endings of a source, the present one first.
ENDINGS = (".liy", ".aic")
SOURCES = (
    *(f"*{ending}" for ending in ENDINGS),
    *(f":(glob)**/{name}" for name in (*MANIFEST, *WORKSPACE, *LOCKFILE)),
)
# A shorter text can be equal to a file of the repository by chance.
SHORTEST_COPY = 64
# These run the tests that `cargo test` ignores, because they need another program.
SCRIPTS = ("scripts/ci/solver-check.sh", "scripts/ci/debugger-check.sh")

# A file of an entry is its text, or the file of the repository that has the same text.
Files = dict[str, "bytes | str"]
Command = dict[str, Any]


class Unusable(Exception):
    """A message for a person. The tool ends with it."""


class Origin(NamedTuple):
    file: str
    test: str


class Entry:
    def __init__(self, kind: str, files: Files | None = None, package: str | None = None):
        self.kind = kind
        self.files = files
        self.package = package
        self.used: dict[Origin, dict[str, Command]] = {}

    def add(self, origin: Origin, commands: Iterable[Command]) -> None:
        known = self.used.setdefault(origin, {})
        known.update((line(command), command) for command in commands)


def line(value: Any) -> str:
    return json.dumps(value, ensure_ascii=False, sort_keys=True)


# ---- The repository ----


class Repository:
    """The files of the repository that are inputs of the compiler."""

    def __init__(self, root: Path):
        self.root = root
        command = ["git", "-C", str(root), "ls-files", "-z", "--", *SOURCES]
        listed = subprocess.run(command, check=True, capture_output=True).stdout
        names = (os.fsdecode(name) for name in listed.split(b"\0") if name)
        self.files = {name for name in names if (root / name).is_file()}
        self.folders = {
            str(folder) for name in self.files for folder in Path(name).parents if str(folder) != "."
        }
        self.by_text: dict[bytes, list[str]] = {}
        # The last change of a file, and the file.
        self.newest = (0.0, "")
        same, moved = self.same_as_head()
        for name in sorted(self.files):
            path = root / name
            changed = path.stat().st_mtime
            if name in same:
                changed = min(changed, moved)
            self.newest = max(self.newest, (changed, name))
            digest = hashlib.sha256(path.read_bytes()).digest()
            self.by_text.setdefault(digest, []).append(name)

    def same_as_head(self) -> tuple[set[str], float]:
        """The files with the text of `HEAD`, and the time when `HEAD` moved to it.

        A command can write a file again with the same text, as `liyana lock` does. That is no
        change, but the file gets a new time.
        """
        git = ["git", "-C", str(self.root)]
        difference = [*git, "diff", "--name-only", "--no-renames", "-z", "HEAD", "--", *SOURCES]
        moves = [*git, "log", "-g", "-1", "--format=%gd", "--date=unix", "HEAD", "--"]
        changed, moved = (subprocess.run(it, capture_output=True) for it in (difference, moves))
        time = re.fullmatch(rb"HEAD@\{(\d+)\}\n", moved.stdout)
        if changed.returncode or not time:
            return set(), 0.0  # No commit, or no list of the moves: only the times count.
        return self.files - set(map(os.fsdecode, changed.stdout.split(b"\0"))), float(time[1])

    def package_of(self, name: str) -> str | None:
        for folder in Path(name).parents:
            if any(str(folder / manifest) in self.files for manifest in MANIFEST):
                return folder.as_posix()
        return None

    def kind_of(self, name: str) -> str:
        if name in self.files:
            return "file"
        is_workspace = any(str(Path(name) / workspace) in self.files for workspace in WORKSPACE)
        return "workspace" if is_workspace else "package"

    def same_as(self, name: str, text: bytes) -> str | None:
        """The file with this text. When there are more, the one with the most similar name."""
        if len(text) < SHORTEST_COPY:
            return None
        found = self.by_text.get(hashlib.sha256(text).digest(), [])

        def equal_parts(other: str) -> int:
            pairs = zip(reversed(Path(name).parts), reversed(Path(other).parts))
            return next((n for n, (a, b) in enumerate(pairs) if a != b), len(Path(name).parts))

        return min(found, key=lambda other: (-equal_parts(other), other), default=None)


# ---- The records of the tests ----


class Record:
    """What one test gave to the compiler at one time, see `tests/support/corpus.rs`."""

    def __init__(self, path: Path):
        self.path = path
        self.fields: dict[str, list[bytes]] = {}
        data = path.read_bytes()
        at = 0
        while at < len(data):
            end = data.index(b"\n", at)
            name, length = data[at:end].split(b" ")
            start, at = end + 1, end + 1 + int(length) + 1
            self.fields.setdefault(name.decode(), []).append(data[start : at - 1])

    def all(self, name: str) -> list[bytes]:
        return self.fields.get(name, [])

    def one(self, name: str) -> str:
        return os.fsdecode(self.fields[name][0]) if name in self.fields else ""

    def is_older_than(self, repository: Repository) -> bool:
        """The tests or a source changed after this run, so it says nothing about them."""
        try:
            program = os.stat(self.one("program")).st_mtime
        except OSError:
            return True
        return self.path.stat().st_mtime < max(program, repository.newest[0])


# The name that the crate `tempfile` gives to a folder. A lockfile can have it without its path.
TEMPORARY_NAME = re.compile(rb"\.tmp[A-Za-z0-9]{6}(?![A-Za-z0-9])")
# A commit has the time in its checksum, and the checksum of its package can have a path. The
# packages of git are not in the entry, so nothing can compare these values.
COMMIT = re.compile(rb"\b[0-9a-f]{40}\b")
CHECKSUM_OF_GIT = re.compile(rb'("git": \{[^}]*\},\s*"checksum": "sha256:)[0-9a-f]{64}')

# An argument that a test takes from the answer before: a cursor of `liyana context` or the
# identifier of a replay. The compiler makes both from a path.
COMMIT_OF_ANSWER = re.compile(r"\b[0-9a-f]{40}\b")
FROM_AN_ANSWER = re.compile(r"\b[0-9a-f]{16}\b")


# The folder for temporary files on Linux. A source can have this path as a text of its own, and
# nothing tells it from the folder of a test there. So it is replaced on each system. In an address
# it can come after a code such as `%20`.
SHARED_TEMPORARY = re.compile(rb"(?:(?<![a-z0-9])|(?<=%[0-9A-Fa-f]{2}))/tmp(?![\w.-])")


def targets_of(system: str, machine: str) -> dict[str, str]:
    """The names for the target of this computer, and for Linux on the other processor."""
    processors = ["aarch64", "x86_64"]
    this = "aarch64" if machine in ("arm64", "aarch64") else "x86_64"
    processors.remove(this)
    of_system = {"Darwin": "macos", "Windows": "windows"}.get(system, "linux")
    return {f"{this}-{of_system}": "{host}", f"{processors[0]}-linux": "{other}"}


TARGETS = targets_of(platform.system(), platform.machine())


class Places:
    """Replaces the paths of this computer in the texts and the commands of a record."""

    def __init__(self, record: Record):
        self.root = record.one("root")
        temporary = {path for raw in record.all("temporary") for path in forms(os.fsdecode(raw))}
        entry = longest_first(forms(self.root, temporary)) if self.root else []
        # `/tmp/ab` is not the start of `/tmp/abc`.
        self.entry = [re.compile(re.escape(path) + rb"(?![\w-]|\.\w)") for path in entry]
        repository = forms(record.one("repository"))
        self.repository = {os.fsencode(path) for path in repository}
        temporary.discard("/tmp")
        # The longest path counts: the repository can be in a temporary folder, and tests have a
        # temporary folder in the repository. The first folder in a temporary one has a name that
        # changes with each run.
        folders = [*map(re.escape, longest_first(repository | temporary)), SHARED_TEMPORARY.pattern]
        name = rb"(?:/+([^/\s\"'`\\;:,(){}<>]+))?"
        self.pattern = re.compile(b"(" + b"|".join(folders) + b")" + name)
        self.names: dict[bytes, bytes] = {}

    def without_run(self, name: str, text: bytes) -> bytes:
        """The text of the file `name` without the values that are other ones in each run."""
        text = self.without(text)
        if not name.endswith((".toml", ".lock")):
            return text
        text = CHECKSUM_OF_GIT.sub(lambda match: match[1] + b"0" * 64, text)
        text = COMMIT.sub(b"0" * 40, text)
        return TEMPORARY_NAME.sub(b".temporary", text)

    def without(self, text: bytes) -> bytes:
        for path in self.entry:
            text = path.sub(b"/entry", text)
        return self.pattern.sub(self._shown, text)

    def is_below_repository(self, path: str) -> bool:
        return self.without(os.fsencode(path)).startswith(b"/repository/")

    def _shown(self, match: re.Match[bytes]) -> bytes:
        folder, name = match.groups()
        if folder in self.repository:
            return b"/repository" + match[0][len(folder) :]
        if name is None:
            return b"/temporary"
        number = str(len(self.names) + 1).encode()
        return b"/temporary/" + self.names.setdefault(name, number)


def longest_first(paths: Iterable[str]) -> list[bytes]:
    return [os.fsencode(path) for path in sorted(paths, key=lambda path: (-len(path), path))]


def forms(path: str, folders: Iterable[str] = ()) -> set[str]:
    """The path as written and without links, also below a folder that has two names."""
    path = path.rstrip("/")
    found = {path, os.path.realpath(path)}
    for folder in folders:
        real = os.path.realpath(folder)
        for form in list(found):
            if form.startswith(real + "/"):
                found.add(folder + form[len(real) :])
    return {form for form in found if len(form) > 1}


def command_of(record: Record, places: Places, only_file: str | None) -> Command:
    """The command with `{entry}` for the folder of the entry, or `{file}` for its one file."""

    def shown(value: bytes, folder: str = "") -> str:
        text = os.fsdecode(value)
        if only_file and os.path.realpath(os.path.join(folder, text)) == only_file:
            return "{file}"
        text = os.fsdecode(places.without(value))
        text = os.fsdecode(TEMPORARY_NAME.sub(b".temporary", os.fsencode(text)))
        text = COMMIT_OF_ANSWER.sub("0" * 40, text)
        text = FROM_AN_ANSWER.sub("0" * 16, text)
        text = re.sub(r"/entry\b", "{entry}", text)
        return re.sub(r"/repository\b/?", "", text) or "."

    if call := record.one("call"):
        command = {"call": call}
        of = shown(record.all("of")[0])
        # A text for a file of the repository, such as a new module of `std`, belongs there.
        has_text_only = not record.one("root") and not record.one("tracked")
        is_new_file = has_text_only and places.is_below_repository(record.one("of"))
        if is_new_file or (record.one("root") and not only_file):
            command["of"] = of
        return command
    folder = record.one("in")
    run = [shown(value, folder) for value in record.all("argument")]
    for at, option in enumerate(run[:-1]):
        if option == "--target":
            run[at + 1] = TARGETS.get(run[at + 1], run[at + 1])
    command = {"run": run}
    root = record.one("root")
    if root and (folder == root or folder.startswith(root + "/")):
        if not only_file:
            command["in"] = os.path.relpath(folder, root)
    return command


def source_of(record: Record, repository: Repository) -> tuple[str, Entry, Command]:
    """The entry that the record belongs to."""
    if path := record.one("tracked"):
        only = os.path.realpath(repository.root / path)
        command = command_of(record, Places(record), only if os.path.isfile(only) else None)
        return path, tracked(path, repository), command
    places = Places(record)
    names = [os.fsdecode(name) for name in record.all("name")]
    texts = record.all("text")
    root = record.one("root")
    if not names or (len(names) == 1 and not names[0].endswith(".toml")):
        name, text = names[0] if names else record.one("of"), places.without(texts[0])
        command = command_of(record, places, os.path.join(root, names[0]) if names else "/")
        if same := repository.same_as(name, texts[0]) or repository.same_as(name, text):
            command.pop("of", None)
            return same, tracked(same, repository), command
        files: Files = {"main.aic": text}
        return identifier(files), Entry("file", files), command
    files = {}
    for name, text in sorted(zip(names, texts)):
        shown = places.without_run(name, text)
        same = repository.same_as(name, text) or repository.same_as(name, shown)
        files[name] = same or shown
    kind = "workspace" if any(Path(name).name in WORKSPACE for name in files) else "package"
    return identifier(files), Entry(kind, files), command_of(record, places, None)


def tracked(path: str, repository: Repository) -> Entry:
    return Entry(repository.kind_of(path), package=repository.package_of(path))


def identifier(files: Files) -> str:
    digest = hashlib.sha256()
    for name, text in sorted(files.items()):
        kind, value = ("text", text) if isinstance(text, bytes) else ("same", text.encode())
        digest.update(f"{kind} {len(value)} {name}\n".encode())
        digest.update(value)
    return digest.hexdigest()[:20]


def origin_of(record: Record, root: Path) -> Origin:
    """A unit test has the name of its module, and the module is in a file of `src/`."""
    file, test = record.one("file"), record.one("test")
    if file or "::" not in test:
        return Origin(file, test)
    parts = test.split("::")
    for length in range(len(parts) - 1, 0, -1):
        module = "/".join(parts[:length])
        for name in (f"src/{module}.rs", f"src/{module}/mod.rs"):
            if (root / name).is_file():
                return Origin(name, test)
    return Origin("src/lib.rs", test)


# ---- The files of the corpus ----


class Corpus:
    def __init__(self, folder: Path):
        self.folder = folder
        self.entries: dict[str, Entry] = {}

    @classmethod
    def read(cls, folder: Path) -> Corpus:
        """After a merge, a file can have two lines for one entry. They count together."""
        corpus = cls(folder)
        index = folder / INDEX
        if not index.is_file():
            return corpus
        texts: dict[str, Files] = {}
        for file in sorted((folder / TEXTS).glob("*.jsonl")):
            for number, text in enumerate(file.read_text(encoding="utf-8").split("\n"), 1):
                if text:
                    try:
                        value = json.loads(text)
                        texts[value["id"]] = {n: of_json(it) for n, it in value["files"].items()}
                    except (ValueError, KeyError, TypeError) as error:
                        raise Unusable(f"{file}:{number}: this is no entry: {error}") from error
        try:
            pairs = json.loads(index.read_text(encoding="utf-8"), object_pairs_hook=list)
        except ValueError as error:
            raise Unusable(f"{index}: {error}") from error
        for name, value in pairs:
            if name == "version":
                if value != VERSION:
                    raise Unusable(f"{index}: this tool reads version {VERSION}, not {value}")
                continue
            value = plain(value)
            entry = corpus.entries.get(name)
            if entry is None:
                entry = Entry(value["kind"], texts.get(name), value.get("package"))
                corpus.entries[name] = entry
            for test_file, tests in value.get("used", {}).items():
                for test, commands in tests.items():
                    entry.add(Origin(test_file, test), commands)
        for name in texts.keys() - corpus.entries.keys():
            raise Unusable(f"{folder / TEXTS} has the text of {name}, but {index} has no entry")
        return corpus

    def write(self) -> None:
        lines = []
        groups: dict[str, list[str]] = {}
        for name, entry in sorted(self.entries.items()):
            value: dict[str, Any] = {"kind": entry.kind}
            if entry.package:
                value["package"] = entry.package
            used: dict[str, dict[str, list[Command]]] = {}
            for origin, commands in sorted(entry.used.items()):
                tests = used.setdefault(origin.file, {})
                tests[origin.test] = [commands[key] for key in sorted(commands)]
            if used:
                value["used"] = used
            lines.append(f"{line(name)}: {line(value)},\n")
            if entry.files is not None:
                files = {name: to_json(text) for name, text in sorted(entry.files.items())}
                group = min(entry.used).file.removeprefix("tests/").removesuffix(".rs")
                texts = groups.setdefault(group.replace("/", "-"), [])
                texts.append(line({"id": name, "files": files}) + "\n")
        folder = self.folder / TEXTS
        folder.mkdir(parents=True, exist_ok=True)
        for file in folder.glob("*.jsonl"):
            if file.stem not in groups:
                file.unlink()
        for group, texts in groups.items():
            write(folder / f"{group}.jsonl", "".join(texts))
        # The last line is always the same, so each other line ends with a comma.
        write(self.folder / INDEX, "{\n" + "".join(lines) + f'"version": {VERSION}\n}}\n')


def plain(pairs: Any) -> Any:
    """`object_pairs_hook=list` for the index makes lists of pairs from all objects."""
    if isinstance(pairs, list):
        if pairs and all(isinstance(it, tuple) for it in pairs):
            return {name: plain(value) for name, value in pairs}
        return [plain(it) for it in pairs]
    return pairs


def write(path: Path, text: str) -> None:
    path.write_text(text, encoding="utf-8", newline="\n")


def to_json(text: bytes | str) -> Any:
    if isinstance(text, str):
        return {"same_as": text}
    try:
        return text.decode()
    except UnicodeDecodeError:
        return {"base64": base64.b64encode(text).decode()}


def of_json(value: Any) -> bytes | str:
    if isinstance(value, str):
        return value.encode()
    return value["same_as"] if "same_as" in value else base64.b64decode(value["base64"])


# ---- check ----


def new_and_old_files(corpus: Corpus, repository: Repository) -> Iterator[str]:
    """The files of the repository that came or went. An update needs no test for them."""
    for name in sorted(repository.files):
        if name.endswith(ENDINGS) and name not in corpus.entries:
            yield f"{name}: this file has no entry"
    for name, entry in corpus.entries.items():
        is_there = name in repository.files or name in repository.folders
        if entry.files is None and not is_there:
            yield f"{name}: the corpus has no text for this entry, and there is no such file"


def problems_of_texts(corpus: Corpus, repository: Repository) -> Iterator[str]:
    for name, entry in corpus.entries.items():
        if entry.files is not None:
            if identifier(entry.files) != name:
                yield f"{name}: the text of this entry does not belong to its identifier"
            for file, text in entry.files.items():
                if isinstance(text, str) and text not in repository.files:
                    yield f"{name}: `{file}` is the text of {text}, and this file is not there"


def paths_of_this_computer() -> list[str]:
    return sorted({str(ROOT), os.path.realpath(ROOT), str(Path.home())})


PRIVATE_KEY = re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----")


def private_parts(corpus: Corpus) -> Iterator[str]:
    """What must not be in the corpus: a path of this computer, or a key that a test made.

    Both would be other ones in the next run.
    """
    for file in [corpus.folder / INDEX, *sorted((corpus.folder / TEXTS).glob("*.jsonl"))]:
        for number, text in enumerate(file.read_text(encoding="utf-8").split("\n"), 1):
            for path in paths_of_this_computer():
                if path in text:
                    yield f"{file}:{number}: this line has the path {path}"
            if name := TEMPORARY_NAME.search(text.encode()):
                yield f"{file}:{number}: this line has a temporary folder, {name[0].decode()}"
            if PRIVATE_KEY.search(text):
                yield f"{file}:{number}: this line has a private key"


def read_records(folder: Path) -> list[Record]:
    return [Record(path) for path in sorted((folder / "records").glob("*.record"))]


def check(corpus: Corpus, repository: Repository, folder: Path) -> int:
    texts = list(problems_of_texts(corpus, repository))
    problems = [*new_and_old_files(corpus, repository), *texts]
    missing: dict[str, set[str]] = {}
    ran: set[Origin] = set()
    old: list[Origin] = []
    seen = 0
    for record in read_records(folder):
        origin = origin_of(record, repository.root)
        if record.is_older_than(repository):
            old.append(origin)
            continue
        ran.add(origin)
        seen += 1
        name, _, _ = source_of(record, repository)
        if name not in corpus.entries:
            missing.setdefault(origin.file, set()).add(origin.test or "a thread without a name")
    for file, tests in sorted(missing.items()):
        problems.append(f"{file}: these tests compile a source that is not in the corpus:")
        problems += [f"    {test}" for test in sorted(tests)]
    if problems:
        targets = {"lib" if it.startswith("src/") else Path(it).stem for it in missing}
        command = "make port-corpus"
        if not texts and len(targets) <= 1:
            command += f" TEST={targets.pop() if targets else NO_TEST}"
        print("\n".join(problems), file=sys.stderr)
        print(
            f"\nport-corpus-check: the corpus of the port is old. Run\n\n    {command}\n\n"
            "and commit `tests/port/`. `docs/selfhost/port-plan.md` says what the corpus is.",
            file=sys.stderr,
        )
        return 1
    if lost := sorted(it for it in set(old) - ran if is_there(it, repository.root)):
        tests = "\n".join(f"    {it.file}: {it.test}" for it in lost)
        print(
            f"port-corpus-check: old records: {len(old)}. Each one is older than its test program, "
            f"or than {repository.newest[1]}. So nothing is known about these tests, which did not "
            f"run again:\n{tests}\n\nRun them again, or remove {folder} and run all tests that "
            "you want to check.",
            file=sys.stderr,
        )
        return 1
    if not seen:
        print(
            f"port-corpus-check: there is nothing in {folder}. Run tests with `make test-unit` "
            f"or another target first: they write what they compile when {VARIABLE} is set.",
            file=sys.stderr,
        )
        return 1
    shutil.rmtree(folder / "records")
    print(
        f"port-corpus-check: ok ({seen} inputs of tests, {len(corpus.entries)} entries, "
        f"old records: {len(old)})"
    )
    return 0


# ---- update ----


class Ran(NamedTuple):
    """The files with tests that ran, and the tests in them that did not run."""

    files: set[str]
    tests: set[Origin]


def run_tests(test: str | None, folder: Path) -> Ran:
    shutil.rmtree(folder / "records", ignore_errors=True)
    if test == NO_TEST:
        return Ran(set(), set())
    cargo = os.environ.get("CARGO", "cargo")
    targets = ["--tests"] if test is None else ["--lib"] if test == "lib" else ["--test", test]
    environment = os.environ | {VARIABLE: str(folder)}
    built = subprocess.run(
        [cargo, "test", "--locked", "--no-run", "--message-format=json", *targets],
        cwd=ROOT,
        stdout=subprocess.PIPE,
    )
    if built.returncode:
        raise Unusable("the tests do not compile")
    commands = [[cargo, "test", "--locked", "--no-fail-fast", *targets]]
    for script in SCRIPTS:
        words = (ROOT / script).read_text(encoding="utf-8").split()
        if test is None or test in words:
            commands.append([script])
    for command in commands:
        if subprocess.run(command, cwd=ROOT, env=environment).returncode:
            raise Unusable("a test failed, so the corpus stays as it was")
    files, tests = set(), set()
    for text in built.stdout.splitlines():
        message = json.loads(text)
        if message.get("reason") != "compiler-artifact" or not message.get("executable"):
            continue
        file = os.path.relpath(message["target"]["src_path"], ROOT)
        if not message["profile"]["test"]:
            continue
        file = "" if file == "src/lib.rs" else file
        files.add(file)
        tests |= {Origin(file, name) for name in tests_of(message["executable"])}
    return Ran(files, tests)


def tests_of(program: str) -> set[str]:
    """The tests of the program that `cargo test` runs on this system."""

    def listed(*options: str) -> set[str]:
        command = [program, "--list", "--format=terse", *options]
        output = subprocess.run(command, check=True, capture_output=True, text=True).stdout
        return {it.removesuffix(": test") for it in output.splitlines() if it.endswith(": test")}

    return listed() - listed("--ignored")


@functools.cache
def names_of(file: Path) -> set[str]:
    """The functions of a file and of its modules in the folder with the same name.

    The name of a test that a macro makes is a line of its own in a list.
    """
    names: set[str] = set()
    for part in [file, *sorted(file.with_suffix("").glob("**/*.rs"))]:
        text = part.read_text(encoding="utf-8")
        for function, item in re.findall(r"\bfn ((?:r#)?\w+)|^[ \t]*((?:r#)?\w+)$", text, re.MULTILINE):
            names.add(function or item)
    return names


def is_there(origin: Origin, root: Path) -> bool:
    """The test is still in its file. A test for another system does not run on this one."""
    file = root / origin.file
    if not origin.test or not file.is_file():
        return False
    return origin.test.split("::")[-1] in names_of(file)


def update(old: Corpus, repository: Repository, folder: Path, ran: Ran) -> Corpus:
    """The entries of the tests that ran are new, and all others stay."""
    new = Corpus(old.folder)
    for name in repository.files:
        if name.endswith(ENDINGS):
            new.entries[name] = tracked(name, repository)
    recorded: set[Origin] = set()
    unknown: set[str] = set()
    for record in read_records(folder):
        origin = origin_of(record, repository.root)
        if not is_there(origin, repository.root):
            unknown.add(f"{origin.file or 'src/'}: {origin.test or 'a thread without a name'}")
            continue
        name, entry, command = source_of(record, repository)
        new.entries.setdefault(name, entry).add(origin, [command])
        recorded.add(origin)
    if unknown:
        raise Unusable(
            "these threads compile a source, and nobody knows for which test. Start them with "
            "`support::corpus::in_new_thread`:\n    " + "\n    ".join(sorted(unknown))
        )
    for name, entry in old.entries.items():
        for origin, commands in entry.used.items():
            listed = Origin("", origin.test) if origin.file.startswith("src/") else origin
            if origin in recorded or listed in ran.tests or not is_there(origin, repository.root):
                continue
            if entry.files is None and not (repository.root / name).exists():
                continue
            kept = new.entries.setdefault(name, Entry(entry.kind, entry.files, entry.package))
            kept.add(origin, commands.values())
    return new


def summary(corpus: Corpus) -> str:
    entries = corpus.entries.values()
    files = [it for it in entries if it.files is None and it.kind == "file"]
    kinds = {kind: sum(it.kind == kind for it in entries) for kind in ("file", "package", "workspace")}
    paths = [corpus.folder / INDEX, *(corpus.folder / TEXTS).glob("*.jsonl")]
    size = sum(path.stat().st_size for path in paths)
    of_tests = sum(bool(it.used) for it in entries)
    return (
        f"{len(entries)} entries: {len(files)} files of the repository, and {of_tests} sources "
        f"that tests compile ({sum(it.files is not None for it in entries)} of them only in "
        f"tests). {kinds['file']} files, {kinds['package']} packages, "
        f"{kinds['workspace']} workspaces. {size / 1e6:.1f} MB in {len(paths)} files."
    )


# ---- extract ----


def extract(corpus: Corpus, repository: Repository, folder: Path) -> None:
    """Each entry that is not a file of the repository, in a folder with its identifier."""
    for name, entry in corpus.entries.items():
        for file, text in (entry.files or {}).items():
            path = folder / name / file
            path.parent.mkdir(parents=True, exist_ok=True)
            is_copy = isinstance(text, str)
            path.write_bytes((repository.root / text).read_bytes() if is_copy else text)


def main(arguments: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--corpus", type=Path, default=ROOT / CORPUS)
    parser.add_argument("--records", type=Path, default=ROOT / RECORDS)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("check")
    updating = commands.add_parser("update")
    updating.add_argument("--test", help="a file in tests/ without its ending, `lib` or `none`")
    updating.add_argument(
        "--from-records", action="store_true", help="run no test, use the records that are there"
    )
    commands.add_parser("extract").add_argument("folder", type=Path)
    options = parser.parse_args(arguments)
    try:
        repository = Repository(ROOT)
        corpus = Corpus.read(options.corpus)
        folder = options.records.absolute()
        if options.command == "check":
            return check(corpus, repository, folder)
        if options.command == "extract":
            extract(corpus, repository, options.folder)
            return 0
        ran = Ran(set(), set())
        if not options.from_records:
            ran = run_tests(options.test or None, folder)
        corpus = update(corpus, repository, folder, ran)
        corpus.write()
        if private := list(private_parts(corpus)):
            raise Unusable("\n".join(private))
        print(f"port-corpus: {summary(corpus)}")
        return 0
    except Unusable as error:
        print(f"corpus.py: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
