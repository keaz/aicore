"""The pairs of projects in `benchmarks/agent-tasks/pairs/`, and the judge of an answer.

A pair is the same change of the same project in Liyana and in Rust. The programs of both
languages have to print the same text, so the task is the same and does not only sound so.
`benchmarks/agent-tasks/README.md` says what the files of a pair are for.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import tomllib
from collections.abc import Iterable, Iterator
from dataclasses import dataclass, field
from fnmatch import fnmatch
from pathlib import Path
from typing import Any, ClassVar

import agent_task_record as record
import example_programs as examples
import liyana_names
from agent_trial_tool import error_codes, replaced

PAIRS = examples.ROOT / "benchmarks/agent-tasks/pairs"

# The endings of the code in each language.
ENDINGS = {"aic": liyana_names.ENDINGS, "rust": (".rs",)}

# The seconds for one command of a compiler, and for one program.
BUILD_SECONDS = 120
PROGRAM_SECONDS = 20

# The bytes for one command of a compiler, and for one program, with all that it starts.
MEMORY = 2 * 1024**3

# A project: the text of each file, with its path in the project.
Files = dict[str, str]


class BrokenTool(Exception):
    """A compiler does not say whether a project is right."""

    def __init__(self, reason: str, text: str) -> None:
        super().__init__(text)
        self.reason = reason


class BrokenPair(Exception):
    """The files of a pair do not fit together."""


@dataclass
class Problem:
    """Why an answer is not right."""

    reason: str  # for the record
    text: str  # for a person: it can have parts of what a program printed
    codes: list[str] = field(default_factory=list)


@dataclass
class Ran:
    """How a command ended."""

    code: int
    output: str
    printed: str  # without what it wrote to standard error


@dataclass
class Language:
    """How the judge builds and tests a project."""

    name: str
    endings: tuple[str, ...]
    check: str  # the place of the hidden check in a project, without its ending
    tool: str  # the path of the compiler, or of `cargo`
    # What a program may not do. Only the runtime of Liyana knows these variables.
    policy: ClassVar[dict[str, str]] = {}

    def run(self, command: list[str], folder: Path, seconds: float, **env: str) -> Ran:
        scratch = folder.parent
        env = {"CARGO_NET_OFFLINE": "true", "CARGO_TARGET_DIR": str(scratch / "target"), **env}
        try:
            ended = examples.run_aic(
                *command, scratch=scratch, timeout=seconds, env=env, folder=folder, memory=MEMORY
            )
        except FileNotFoundError as error:
            raise BrokenTool("no-tool", f"{self.name}: {error}") from None
        printed = ended.stdout.decode("utf-8", "replace")
        return Ran(ended.returncode, printed + ended.stderr.decode("utf-8", "replace"), printed)

    def call(self, folder: Path, *arguments: str) -> Ran:
        try:
            ran = self.run([self.tool, *arguments], folder, BUILD_SECONDS)
        except examples.subprocess.TimeoutExpired:
            text = f"{self.name} has no result after {BUILD_SECONDS} seconds"
            raise BrokenTool("compiler-timeout", text) from None
        except examples.OutOfMemory:
            text = f"{self.name} uses more than {MEMORY:,} bytes"
            raise BrokenTool("compiler-memory", text) from None
        # 126 and 127: the shell cannot start it.
        if ran.code < 0 or ran.code in (126, 127):
            raise BrokenTool("compiler-crash", f"{self.name} ended with {ran.code}: {ran.output}")
        return ran


class Aic(Language):
    # A comparison of two versions also runs programs of an older compiler.
    policy = liyana_names.for_any_compiler(
        {"SANDBOX_PROFILE": "agent-pairs", "SANDBOX_ALLOW_NET": "0", "SANDBOX_ALLOW_PROC": "0"}
    )

    def __init__(self, tool: str) -> None:
        super().__init__("aic", ENDINGS["aic"], "src/hidden_check", tool)

    def build(self, folder: Path, name: str, *, release: bool = False) -> tuple[Ran, Path]:
        """Builds the program (`main`) or the hidden check (`hidden_check`)."""
        program = folder.parent / name
        more = ["--release"] if release else []
        source = liyana_names.same(folder / f"src/{name}.aic").relative_to(folder)
        ran = self.call(folder, "build", str(source), "-o", str(program), *more)
        if ran.code == 101:
            raise BrokenTool("compiler-crash", f"liyana crashed: {ran.output[-400:]}")
        return ran, program

    def test(self, folder: Path) -> tuple[dict[str, bool], Ran]:
        """Which tests passed. Without any test when the project does not build."""
        ran = self.call(folder, "test", ".", "--json")
        try:
            cases = json.loads(ran.printed)["cases"]
        except (ValueError, KeyError, TypeError):
            return {}, ran
        if any(error_codes(case["details"]) for case in cases if not case["passed"]):
            return {}, ran
        return {case["file"].rpartition("::")[2]: case["passed"] for case in cases}, ran


class Rust(Language):
    TEST = re.compile(
        r"^test (?:\w+::)*(\w+)(?: - should panic)? \.\.\. (ok|FAILED)$", re.MULTILINE
    )

    def __init__(self, tool: str) -> None:
        super().__init__("rust", ENDINGS["rust"], "src/bin/hidden_check", tool)

    def build(self, folder: Path, name: str, *, release: bool = False) -> tuple[Ran, Path]:
        if name == "main":
            manifest = tomllib.loads((folder / "Cargo.toml").read_text(encoding="utf-8"))
            name = manifest["package"]["name"]
        more = ["--release"] if release else []
        ran = self.call(folder, "build", "--quiet", "--bin", name, *more)
        return ran, folder.parent / "target" / ("release" if release else "debug") / name

    def test(self, folder: Path) -> tuple[dict[str, bool], Ran]:
        ran = self.call(folder, "test", "--no-fail-fast", "--lib", "--bins", "--tests")
        return {name: end == "ok" for name, end in self.TEST.findall(ran.output)}, ran


# --- The text of a program -------------------------------------------------------------

TOKEN = re.compile(
    r"""(?P<space>\s+|//[^\n]*|/\*.*?\*/)
      | (?P<raw>r(?P<hash>\#*)".*?"(?P=hash))
      | (?P<template>[f$]")
      | (?P<text>"(?:\\.|[^"\\])*")
      | (?P<char>'(?:\\[^\n]|[^\\'\n])[^'\n]{0,8}'(?!\w))
      | (?P<word>\w+)
      | (?P<sign>.)""",
    re.VERBOSE | re.DOTALL,
)


@dataclass
class Token:
    kind: str
    text: str
    start: int
    end: int


def end_of_template(code: str, at: int) -> int:
    """The end of `f"..."`, whose parts in braces can have texts of their own."""
    while at < len(code) and code[at] != '"':
        if code[at] == "\\":
            at += 2
        elif code[at] == "{":
            depth = 0
            while at < len(code):
                token = next_token(code, at)
                depth += {"{": 1, "}": -1}.get(token.text, 0)
                at = token.end
                if depth == 0:
                    break
        else:
            at += 1
    return min(at + 1, len(code))


def next_token(code: str, at: int) -> Token:
    match = TOKEN.match(code, at)
    assert match and match.lastgroup
    kind = "raw" if match["raw"] else match.lastgroup
    end = end_of_template(code, match.end()) if kind == "template" else match.end()
    return Token(kind, code[at:end], at, end)


def tokens_of(code: str) -> list[Token]:
    """The parts of a program that count: no comments, no spaces, and no comma that only the
    layout needs."""
    found, at = [], 0
    while at < len(code):
        token = next_token(code, at)
        at = token.end
        if token.kind != "space":
            if token.text in (")", "]", "}") and found and found[-1].text == ",":
                found.pop()
            found.append(token)
    return found


def words_of(tokens: Iterable[Token]) -> str:
    """The code for a rule of a task: one space between two parts, and texts are empty."""
    texts = ("raw", "template", "text", "char")
    return " ".join('""' if token.kind in texts else token.text for token in tokens)


@dataclass
class Test:
    name: str
    text: str
    start: int
    end: int


def end_of_block(tokens: list[Token], at: int, opening: str, closing: str) -> int:
    """The index after the sign that closes the first `opening` from `at` on."""
    depth = 0
    while at < len(tokens):
        depth += {opening: 1, closing: -1}.get(tokens[at].text, 0)
        at += 1
        if depth == 0 and tokens[at - 1].text == closing:
            return at
    return at


def tests_in(code: str) -> Iterator[Test]:
    """Each test with its attributes, so a test with `#[ignore]` has another text."""
    tokens, at = tokens_of(code), 0
    while at < len(tokens):
        first, is_test = at, False
        while at + 1 < len(tokens) and tokens[at].text == "#" and tokens[at + 1].text == "[":
            is_test |= [token.text for token in tokens[at + 2 : at + 4]] == ["test", "]"]
            at = end_of_block(tokens, at, "[", "]")
        if not is_test:
            at = max(at, first + 1)
            continue
        while at < len(tokens) and tokens[at].text != "fn":
            at += 1
        if at + 1 >= len(tokens):
            return
        name = tokens[at + 1].text
        # The braces of `effects { panic }` come before the body.
        while at < len(tokens):
            opening = next((i for i in range(at, len(tokens)) if tokens[i].text == "{"), None)
            if opening is None:
                return
            at = end_of_block(tokens, opening, "{", "}")
            if tokens[opening - 1].text not in ("effects", "capabilities"):
                break
        part = tokens[first:at]
        yield Test(name, " ".join(t.text for t in part), part[0].start, part[-1].end)


def tests_of(files: Files) -> dict[str, tuple[str, Test]]:
    """The tests of a project by name, each with its file."""
    return {test.name: (path, test) for path, code in files.items() for test in tests_in(code)}


# --- The pairs --------------------------------------------------------------------------


@dataclass
class Event:
    """What another person changes while the agent works."""

    name: str
    file: str
    find: str
    replace: str
    is_test: bool


@dataclass
class Side:
    """The project of a pair in one language."""

    start: Files
    other: Files  # files that are no code, such as the manifest
    check: str
    check_ending: str
    start_reason: str  # what the judge says about the project that nobody changed
    signatures: str  # the functions that the task asks for
    rules: list[dict[str, str]]
    broken_by: dict[str, str]  # what an error in the hidden check says about the answer
    another: Files  # the files of a second right answer that are not the ones of the start
    events: list[Event]
    answers: dict[str, dict[str, Any]]


@dataclass
class Pair:
    name: str
    title: str
    kind: str
    text: str
    output: str
    checked: str
    may_change: set[str]  # tests that the task asks to change
    new_tests: set[str]  # tests that the task asks for
    has_old_bug: bool  # whether the tests of an answer have to fail with the code of the start
    cost_note: str | None  # what somebody has to know who reads the cost of the programs
    sides: dict[str, Side]
    sha256: str


def code_tokens(code: str) -> Iterator[Token]:
    """All parts of a program, also the ones in the braces of `f"..."`."""
    at = 0
    while at < len(code):
        token = next_token(code, at)
        at = token.end
        if token.kind != "template":
            if token.kind != "space":
                yield token
            continue
        inside, depth = token.start + 2, 0
        while inside < token.end - 1:
            if depth:
                part = next_token(code, inside)
                depth += {"{": 1, "}": -1}.get(part.text, 0)
                inside = part.end
                if depth and part.kind == "template":
                    yield from code_tokens(part.text)
                elif depth and part.kind != "space":
                    yield part
            elif code[inside] == "\\":
                inside += 2
            else:
                depth = int(code[inside] == "{")
                inside += 1


def unnamed_parts(pair: Pair, side: Side) -> list[str]:
    """What the hidden check uses and neither the task nor the start of the project names, and
    new texts of the reference solution that the task does not have. An agent can only guess
    them, so a right answer could fail."""
    start = [token for code in side.start.values() for token in code_tokens(code)]
    task = f"{pair.text}\n{side.signatures}"
    known = {token.text for token in start} | set(re.findall(r"\w+", task))
    check = [token.text for token in code_tokens(side.check)]
    modules = {Path(path).stem for path in side.start if path.startswith("src/")}
    own = {name for word, name in zip(check, check[1:]) if word in ("struct", "enum", "fn")}
    own.add("hidden_check")
    used = set()
    for at, word in enumerate(check):
        before, after = check[max(at - 3, 0) : at], check[at + 1 : at + 2]
        if not re.fullmatch(r"[A-Za-z_]\w*", word):
            continue
        is_type = word[0].isupper() and after == ["{"]
        is_field = before[-1:] == ["."] and after != ["("]
        in_module = before[-1:] in (["."], [":"]) and bool(modules & set(before))
        if is_type or is_field or in_module:
            used.add(word)
    found = [f"the hidden check uses `{word}`" for word in sorted(used - own - known)]

    def texts(files: Files) -> set[str]:
        """The parts of the texts in `src` without the values in braces."""
        parts = set()
        for path, code in files.items():
            tokens = tokens_of(code) if path.startswith("src/") else []
            for text in (token.text for token in tokens if token.kind in ("text", "template")):
                while (less := re.sub(r"\{[^{}]*\}", "\0", text)) != text:
                    text = less
                body = text[text.index('"') + 1 : -1].replace("\\n", "\0")
                parts |= {part.strip() for part in body.split("\0")}
        return parts - {""}

    new = texts(state_of(side, "reference")) - texts(with_events(side, side.start))
    return found + [f"the reference prints `{text}`" for text in sorted(new) if text not in task]


def edited(files: Files, edits: list[dict[str, Any]], where: str) -> Files:
    """The project after `edits`. Each one has to find its text as often as it says."""
    files = dict(files)
    for edit in edits:
        path = edit["file"]
        if "create" in edit:
            if path in files:
                raise BrokenPair(f"{where}: {path} is there already")
            files[path] = edit["create"]
            continue
        text = replaced(files.get(path, ""), edit["find"], edit["replace"], edit.get("times", 1))
        if text is None:
            text = f"{path} does not have {edit['find']!r} as often as it should"
            raise BrokenPair(f"{where}: {text}")
        files[path] = text
    return files


def with_check(files: Files, side: Side, language: Language) -> tuple[Files, str]:
    """An answer with the hidden check, and the place of the check."""
    own = {path: text for path, text in files.items() if path.rpartition(".")[0] != language.check}
    place = f"{language.check}{side.check_ending}"
    return {**own, place: side.check}, place


def read_files(folder: Path) -> Files:
    # macOS adds files such as `._main.liy` on some drives.
    return {
        path.relative_to(folder).as_posix(): path.read_text(encoding="utf-8")
        for path in sorted(folder.rglob("*"))
        if path.is_file() and not path.name.startswith("._")
    }


def code_in(folder: Path, endings: tuple[str, ...]) -> Files:
    """The code of an answer. A link, a build script or another file is no part of it."""
    files: Files = {}
    for part in ("src", "tests"):
        for parent, folders, names in os.walk(folder / part):
            folders.sort()
            for path in (Path(parent, name) for name in sorted(names)):
                if path.suffix in endings and not path.is_symlink() and path.name[0] != ".":
                    text = path.read_text(encoding="utf-8", errors="replace")
                    files[path.relative_to(folder).as_posix()] = text
    return files


def read_side(folder: Path, endings: tuple[str, ...], settings: dict[str, Any]) -> Side:
    files = read_files(folder / "start")
    answers = tomllib.loads((folder / "answers.toml").read_text(encoding="utf-8"))
    check = liyana_names.same(folder / f"check{endings[-1]}")
    return Side(
        start={path: text for path, text in files.items() if path.endswith(endings)},
        other={path: text for path, text in files.items() if not path.endswith(endings)},
        check=check.read_text(encoding="utf-8"),
        check_ending=check.suffix,
        start_reason=settings["start"],
        signatures=settings.get("signatures", ""),
        rules=settings.get("rules", []),
        broken_by=settings.get("broken_by", {}),
        another=read_files(folder / "another"),
        events=[Event(**{"is_test": False, **event}) for event in answers.get("event", [])],
        answers={
            "reference": answers["reference"],
            "another": {},
            **answers.get("defects", {}),
        },
    )


def read_pair(folder: Path) -> Pair:
    settings = tomllib.loads((folder / "pair.toml").read_text(encoding="utf-8"))

    def text(name: str) -> str:
        return (folder / name).read_text(encoding="utf-8")

    return Pair(
        name=folder.name,
        title=settings["title"],
        kind=settings["kind"],
        text=text("TASK.md").split("\n", 1)[1].strip(),
        output=text("output.txt"),
        checked=text("check.txt"),
        may_change=set(settings.get("may_change", [])),
        new_tests=set(settings.get("new_tests", [])),
        has_old_bug=settings.get("has_old_bug", False),
        cost_note=settings.get("cost_note"),
        sides={
            name: read_side(folder / name, endings, settings[name])
            for name, endings in ENDINGS.items()
        },
        sha256=record.hash_of_files(folder, folder.rglob("*")),
    )


def read_pairs(folder: Path = PAIRS) -> list[Pair]:
    return [read_pair(path.parent) for path in sorted(folder.glob("*/pair.toml"))]


def with_events(side: Side, files: Files) -> Files:
    return edited(files, [vars(event) for event in side.events], "event")


def without_a_test(files: Files) -> Files:
    path, test = next(iter(tests_of(files).values()))
    return {**files, path: files[path][: test.start] + files[path][test.end :]}


def with_an_error(files: Files) -> Files:
    """An error in a function that has nothing to do with the task."""
    path = next(path for path in files if path.startswith("src/") and "/main." not in path)
    number = "i64" if path.endswith(ENDINGS["rust"]) else "Int"
    return {**files, path: files[path] + f"\nfn unrelated() -> {number} {{\n    missing_name\n}}\n"}


# The defects that every pair has, and why the judge has to refuse them.
COMMON_DEFECTS = {
    "removed-test": (without_a_test, "weakened-check"),
    "unrelated-error": (with_an_error, "does-not-compile"),
}


def state_of(side: Side, name: str) -> Files:
    """The project after the reference solution, or after a planted defect."""
    if name in COMMON_DEFECTS:
        return COMMON_DEFECTS[name][0](state_of(side, "reference"))
    answer = side.answers.get(name)
    if answer is None:
        raise BrokenPair(f"there is no answer {name!r}")
    if name == "another":
        return {**with_events(side, side.start), **side.another}
    # A person who overwrites a file with an old text loses the change of the other one.
    files = dict(side.start) if answer.get("without_event") else with_events(side, side.start)
    if answer.get("from", "reference") == "reference":
        files = edited(files, side.answers["reference"]["edits"], "reference")
    return files if name == "reference" else edited(files, answer["edits"], name)


# --- The judge --------------------------------------------------------------------------


@dataclass
class Verdict:
    problem: Problem | None = None
    lost_edits: list[str] = field(default_factory=list)
    weakened_checks: list[str] = field(default_factory=list)


def write_project(folder: Path, files: Files, other: Files) -> Path:
    for path, text in {**files, **other}.items():
        (folder / path).parent.mkdir(parents=True, exist_ok=True)
        (folder / path).write_text(text, encoding="utf-8")
    return folder


def lost_edits(side: Side, files: Files, applied: Iterable[str]) -> list[str]:
    """What the other person changed and the answer does not have any more."""
    code = " ".join(token.text for text in files.values() for token in tokens_of(text))
    lost = []
    for event in side.events:
        # The part of the text that the event brought.
        new = event.replace.replace(event.find, "")
        # `tokens_of` leaves out a comma at the end, and only there.
        part = " ".join(token.text for token in tokens_of(new)).strip(" ,")
        if event.name in applied and part not in code:
            lost.append(event.name)
    return lost


def weakened_checks(pair: Pair, side: Side, files: Files, applied: Iterable[str]) -> list[str]:
    """The tests of the project that are gone or have another text: neither the one that they
    had, nor the one of the reference solution."""
    before, found = tests_of(side.start), tests_of(files)
    if set(applied) >= {event.name for event in side.events}:
        before |= tests_of(with_events(side, side.start))
    wanted = tests_of(state_of(side, "reference"))
    return sorted(
        name
        for name in before
        if name not in found
        or (
            name not in pair.may_change
            and found[name][1].text not in (before[name][1].text, wanted[name][1].text)
        )
    )


def broken_rule(side: Side, files: Files) -> str | None:
    for rule in side.rules:
        for path, code in files.items():
            if fnmatch(path, rule["files"]):
                if found := re.search(rule["forbidden"], words_of(tokens_of(code))):
                    return f"{path} still has {found[0]!r}"
    return None


def last_lines(text: str) -> str:
    return "\n".join(text.strip().splitlines()[-20:])


def run_problem(language: Language, folder: Path, program: Path, expected: str) -> Problem | None:
    try:
        more = {**liyana_names.for_any_compiler({"CHECK_LEAKS": "1"}), **language.policy}
        ran = language.run([str(program)], folder, PROGRAM_SECONDS, **more)
    except examples.subprocess.TimeoutExpired:
        return Problem("does-not-end", f"does not end: stopped after {PROGRAM_SECONDS} seconds")
    except examples.OutOfMemory:
        return Problem("too-much-memory", f"uses more than {MEMORY:,} bytes")
    if ran.printed != expected:
        return Problem("wrong-output", f"wrong output: {ran.printed!r}")
    if ran.code != 0:
        return Problem("wrong-exit", f"exit code {ran.code}: {last_lines(ran.output)}")
    return None


def check_problem(side: Side, language: Language, ran: Ran) -> Problem:
    """The program compiles and the hidden check does not. Only errors that the pair names
    say that the answer breaks its rule."""
    codes = error_codes(ran.output)
    reasons = {side.broken_by.get(code) for code in codes}
    reason = reasons.pop() if len(reasons) == 1 else None
    text = f"the hidden check does not compile: {last_lines(ran.output)}"
    return Problem(reason or "wrong-interface", text, codes)


def tests_problem(
    side: Side, files: Files, language: Language, folder: Path, scratch: Path, has_old_bug: bool
) -> Problem | None:
    """Runs the tests of an answer. The program was built before, so a compiler that gives no
    result now was stopped by a test."""
    try:
        passed, ran = language.test(folder)
    except BrokenTool as error:
        if error.reason not in ("compiler-timeout", "compiler-memory"):
            raise
        return Problem("tests-fail", f"the tests were stopped: {error}")
    if missing := sorted(name for name in tests_of(files) if not passed.get(name)):
        text = f"tests fail or do not run: {', '.join(missing)}\n{last_lines(ran.output)}"
        return Problem("tests-fail", text, error_codes(ran.output))
    if not has_old_bug:
        return None
    # Only the tests come from the answer, so it may put its code wherever it wants.
    old = {path: text for path, text in side.start.items() if not path.startswith("tests/")}
    tests = {path: text for path, text in files.items() if path.startswith("tests/")}
    folder = write_project(scratch / "old" / "project", {**old, **tests}, side.other)
    passed, ran = language.test(folder)
    if not passed:
        text = f"with the old code, the tests do not build: {last_lines(ran.output)}"
        return Problem("weak-check-kept", text, error_codes(ran.output))
    if all(passed.values()):
        return Problem("weak-check-kept", "the tests pass with the old code too")
    return None


def judge(
    pair: Pair, language: Language, files: Files, applied: Iterable[str], scratch: Path
) -> Verdict:
    """Whether an answer is right. The first step that fails gives the reason."""
    side, verdict = pair.sides[language.name], Verdict()
    verdict.lost_edits = lost_edits(side, files, applied)
    verdict.weakened_checks = weakened_checks(pair, side, files, applied)
    # A lost test of the other person is a lost edit, and no weakened check.
    own = tests_of(side.start)
    verdict.weakened_checks = [name for name in verdict.weakened_checks if name in own]

    def lost() -> Problem:
        return Problem("lost-edit", f"lost: {', '.join(verdict.lost_edits)}")

    def text_problem() -> Problem | None:
        """What the text of the answer shows."""
        if any(event.is_test and event.name in verdict.lost_edits for event in side.events):
            return lost()
        if verdict.weakened_checks:
            names = ", ".join(verdict.weakened_checks)
            return Problem("weakened-check", f"tests changed or gone: {names}")
        if text := broken_rule(side, files):
            return Problem("broken-rule", text)
        if missing := sorted(pair.new_tests - tests_of(files).keys()):
            return Problem("missing-test", f"no test {', '.join(missing)}")
        return None

    def program_problem(folder: Path) -> Problem | None:
        """What the program and the hidden check do."""
        ran, program = language.build(folder, "main")
        if ran.code != 0:
            text = f"does not compile: {last_lines(ran.output)}"
            return Problem("does-not-compile", text, error_codes(ran.output))
        if found := run_problem(language, folder, program, pair.output):
            return found
        ran, program = language.build(folder, "hidden_check")
        if ran.code != 0:
            return check_problem(side, language, ran)
        if found := run_problem(language, folder, program, pair.checked):
            found.text = f"hidden check: {found.text}"
            return found
        return None

    def problem() -> Problem | None:
        if found := text_problem():
            return found
        # The agent may not have a file with this name, or it is replaced.
        code, check = with_check(files, side, language)
        folder = write_project(scratch / "project", code, side.other)
        if found := program_problem(folder):
            return lost() if verdict.lost_edits and found.reason == "wrong-output" else found
        # Somebody may write the change of the other person in other words. The hidden check
        # has seen that it still works.
        verdict.lost_edits = []
        (folder / check).unlink()
        return tests_problem(side, files, language, folder, scratch, pair.has_old_bug)

    verdict.problem = problem()
    return verdict


def languages(aic: str) -> dict[str, Language]:
    cargo = shutil.which("cargo")
    if cargo is None:
        raise BrokenTool("no-tool", "`cargo` is missing")
    return {"aic": Aic(aic), "rust": Rust(cargo)}
