"""What the gates share that run every example program: the list of programs,
the build of the compiler, and a way to run a program that never outlives the
gate.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from collections.abc import Callable, Iterable, Iterator
from contextlib import contextmanager
from pathlib import Path
from typing import TypeVar

import liyana_names
from memory_limit import MemoryLimit

ROOT = Path(__file__).resolve().parents[2]
TIMEOUT_SECONDS = 60
# So long, `scratch_folder` waits for programs that still write in the folder.
REMOVE_SECONDS = 15

# Examples that do not pass `liyana check`, on purpose.
CHECK_FAILURES = ROOT / "scripts/ci/example-check-failures.txt"

# Programs that panic in `main`, on purpose. They clean up like all others.
PANICKING = {
    "examples/contracts_abs_fail.liy",
    "examples/core/integer_division_by_zero.liy",
    "examples/core/integer_overflow_trap.liy",
    "examples/core/repeated_contract_clause_violation.liy",
    "examples/e4/contracts_all_returns.liy",
    "examples/e4/non_empty_string_ctor.liy",
    "examples/e5/panic_line_map.liy",
    "examples/ops/stack_trace/src/main.liy",
    "examples/verify/contract_not_a_number.liy",
    "examples/verify/extern_contract_violation.liy",
    "examples/verify/method_contract_violation.liy",
    "examples/verify/quantifier_violation.liy",
    "examples/verify/tried_calls_invalid.liy",
}

# Other programs that do not run to their end.
NOT_FINISHING = {
    "examples/pkg/ffi_zlib.liy": "needs zlib on the linker command line",
}

# Programs that would only run into the timeout.
SKIPPED = {
    "examples/io/signal_shutdown.liy": "waits for a signal",
}

MAIN = re.compile(r"^\s*(pub\s+)?(async\s+)?fn\s+main\b", re.MULTILINE)

T = TypeVar("T")
R = TypeVar("R")

# The compiled runtime, for all programs that this gate builds.
cache_folder = tempfile.TemporaryDirectory(prefix="liyana-build-cache.")
# All programs of a gate link one object of the C runtime. Most programs are built once, so
# their objects do not have to stay long.
BUILD_CACHE = liyana_names.for_any_compiler({"BUILD_CACHE": cache_folder.name, "BUILD_CACHE_MB": "100"})

# The compiler that this gate runs, see `compiler`.
compiler_copy = tempfile.TemporaryDirectory(prefix="liyana-compiler.")

# The gates run copies of the compiler. A copy counts as an installed compiler,
# which would use the `std` in the home folder of the user, or write it there.
liyana_names.set_default("STD_ROOT", str(ROOT / "std"))

# The process groups that run now.
running: set[int] = set()
running_lock = threading.Lock()
is_stopping = False


def find_programs() -> list[str]:
    return [
        file.relative_to(ROOT).as_posix()
        for file in liyana_names.sources(ROOT / "examples")
        if MAIN.search(file.read_text(encoding="utf-8"))
    ]


# `liyana check` finds these errors when it runs functions, which a build does not do. E4003
# is a note.
NOT_IN_A_BUILD = {"E4003", "E4026", "E4027", "E4028"}


def read_check_failures() -> set[str]:
    """The examples that do not build. The others that fail `liyana check` still run."""
    lines = CHECK_FAILURES.read_text(encoding="utf-8").splitlines()
    entries = [line.split() for line in lines if line.strip() and not line.startswith("#")]
    return {entry[0] for entry in entries if set(entry[1].split(",")) - NOT_IN_A_BUILD}


def missing_files(gate: str, *lists: Iterable[str]) -> list[str]:
    """A failure for each listed program that does not exist any more."""
    gone = [name for listed in lists for name in listed if not (ROOT / name).is_file()]
    return [f"{name}: listed in the {gate} gate, but the file is gone" for name in gone]


def build_compiler() -> str:
    command = ["cargo", "build", "--locked", "--bin", "liyana", "--message-format=json"]
    result = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, text=True)
    if result.returncode != 0:
        raise SystemExit("cargo build failed")
    for line in result.stdout.splitlines():
        message = json.loads(line)
        if message.get("reason") == "compiler-artifact" and message.get("executable"):
            return message["executable"]
    raise SystemExit("cargo did not report the path of `liyana`")


def copy_compiler(target: Path) -> str:
    """Builds the compiler and copies it to `target`."""
    built = build_compiler()
    target.parent.mkdir(parents=True, exist_ok=True)
    # macOS stops a program when its file is written again, so an old copy at
    # `target` gets replaced.
    new = target.with_name(f"{target.name}.{os.getpid()}")
    for _ in range(50):
        try:
            shutil.copy2(built, new)
            return str(new.replace(target))
        except FileNotFoundError:
            # Another `cargo` command replaces the file now.
            time.sleep(0.1)
    raise SystemExit(f"{built} is gone")


def add_common_options(parser: argparse.ArgumentParser) -> None:
    parser.add_argument(
        "--liyana", "--aic", dest="aic", help="use this compiler instead of building one"
    )
    # Several gates can run at the same time, as in `make -j ci`.
    jobs = liyana_names.setting("GATE_JOBS") or min(8, os.cpu_count() or 2)
    parser.add_argument("--jobs", type=int, default=jobs)


def compiler(options: argparse.Namespace) -> str:
    """The path of the compiler for this gate. It is a copy when the gate builds
    the compiler: every `cargo` command that runs at the same time, as in
    `make -j ci`, puts a new file in the place of `target/debug/liyana`, and a
    program that starts in that moment fails with exit code 126.
    """
    if options.aic:
        return str(Path(options.aic).resolve())
    return copy_compiler(Path(compiler_copy.name) / "liyana")


def prepare_native_package(program: str, scratch: Path) -> Path | None:
    """Copies a package with C sources and compiles them next to the copy."""
    package = (ROOT / program).parent.parent
    sources = sorted((package / "native").glob("*.c"))
    if not liyana_names.file_of(package, liyana_names.MANIFEST) or not sources:
        return None
    copy = scratch / package.name
    shutil.copytree(package, copy)
    for source in sources:
        native = copy / "native" / source.name
        subprocess.run(
            ["clang", "-O0", "-c", str(native), "-o", str(native.with_suffix(".o"))],
            check=True,
        )
    return copy


@contextmanager
def scratch_folder(prefix: str) -> Iterator[Path]:
    """A folder for the temporary files of `run_aic`, which goes away at the end.

    After a time limit, other programs can still change it: a compiler that ends in this
    moment, and the shell that removes the folders of a stopped `liyana`. So this tries again
    for a while, and a folder that stays never hides the result of the run.
    """
    folder = Path(tempfile.mkdtemp(prefix=prefix))
    try:
        yield folder
    finally:
        end = time.monotonic() + REMOVE_SECONDS
        shutil.rmtree(folder, ignore_errors=True)
        while folder.exists() and time.monotonic() < end:
            time.sleep(0.1)
            shutil.rmtree(folder, ignore_errors=True)
        if folder.exists():
            print(f"warning: {folder} is still in use, so it stays", file=sys.stderr)


@contextmanager
def example(program: str) -> Iterator[tuple[str, Path]]:
    """The argument of `liyana run` for `program`, and a directory for its runs."""
    with scratch_folder("liyana-example.") as scratch:
        yield str(prepare_native_package(program, scratch) or program), scratch


class OutOfMemory(Exception):
    """A program used more memory than it may."""


def run_aic(
    aic: str,
    *arguments: str,
    scratch: Path,
    timeout: float = TIMEOUT_SECONDS,
    env: dict[str, str] | None = None,
    folder: Path | None = None,
    memory: int | None = None,
) -> subprocess.CompletedProcess[bytes]:
    """Runs `liyana` in `folder`, or in the repository, with its temporary files in
    `scratch`. Raises `subprocess.TimeoutExpired` when it needs longer than
    `timeout` seconds, and `OutOfMemory` when it uses more than `memory` bytes.

    `liyana` and all programs that it starts are one process group, and the whole
    group ends with the time limit or with the gate. If something kills the gate
    itself, the limit on processor time still ends a program that never stops.
    """
    limit = f'ulimit -t {int(timeout) * 2}; exec "$@"'
    process = subprocess.Popen(
        ["/bin/sh", "-c", limit, "sh", aic, *arguments],
        # `last_release.py` changes `ROOT`, so it cannot be the default value above.
        cwd=folder or ROOT,
        env=dict(
            os.environ,
            TMPDIR=str(scratch),
            **{**BUILD_CACHE, **(env or {})},
        ),
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        start_new_session=True,
    )
    with running_lock:
        running.add(process.pid)
    try:
        if is_stopping:
            raise SystemExit(1)
        if memory is None:
            stdout, stderr = process.communicate(timeout=timeout)
        else:
            with MemoryLimit(process.pid, memory) as limited:
                stdout, stderr = process.communicate(timeout=timeout)
            if limited.is_exceeded:
                raise OutOfMemory
    except BaseException:
        stop_group(process.pid)
        process.communicate()
        raise
    finally:
        with running_lock:
            running.discard(process.pid)
    return subprocess.CompletedProcess(process.args, process.returncode, stdout, stderr)


def stop_group(group: int) -> None:
    try:
        os.killpg(group, signal.SIGKILL)
    except (ProcessLookupError, PermissionError):
        pass


def map_parallel(work: Callable[[T], R], items: Iterable[T], jobs: int) -> Iterator[R]:
    """Yields the results in order. Stops all running programs when the gate
    stops, also when a signal ends it."""
    global is_stopping
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    pool = concurrent.futures.ThreadPoolExecutor(max_workers=jobs)
    try:
        yield from pool.map(work, items)
    except BaseException:
        is_stopping = True
        pool.shutdown(wait=False, cancel_futures=True)
        with running_lock:
            for group in running:
                stop_group(group)
        raise
    finally:
        pool.shutdown()


def report(
    gate: str, counts: dict[str, int], started: float, failures: list[str], hint: str = ""
) -> int:
    """Prints the summary and returns the exit code of the gate."""
    total = sum(counts.values())
    summary = ", ".join(f"{count} {status}" for status, count in sorted(counts.items()))
    print(f"{gate}: {total} programs in {time.monotonic() - started:.0f} s: {summary}")
    for failure in failures:
        print(f"{gate}: FAILED {failure}", file=sys.stderr)
    if failures and hint:
        print(f"{gate}: {hint}", file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    # For shell scripts: copies the compiler to the path and prints the path.
    print(copy_compiler(Path(sys.argv[1])))
