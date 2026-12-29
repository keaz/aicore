#!/usr/bin/env python3
"""Cached builds gate: a build from the cache gives the same program, byte for byte, as a
build without it.

    cached-builds.py                 40 programs, for `make ci`
    cached-builds.py --all           every example that builds
    cached-builds.py --option=--release
                                     builds with this option of `aic build`
    cached-builds.py <program>..     only these files

Each program is built in parts, as a large program is, so the gate also checks this
division: the program in parts must do the same as the one that `aic run` makes.

A full run also changes one file of the new compiler, and builds it again with the cache.

`tests/build_cache_tests.rs` has the other half: what a build uses again after a change,
and what happens to a broken cache.
"""

from __future__ import annotations

import argparse
import json
import shutil
import subprocess
import sys
import time
from pathlib import Path

import example_programs as examples

# Each part of the language that makes code of its own kind.
SELECTED = [
    "examples/contracts_abs_fail.aic",
    "examples/contracts_abs_ok.aic",
    "examples/core/associated_types.aic",
    "examples/core/async_trait_methods.aic",
    "examples/core/await_in_expressions.aic",
    "examples/core/box_tree.aic",
    "examples/core/catch_many_panics.aic",
    "examples/core/closure_capture_by_value.aic",
    "examples/core/closure_fn_values.aic",
    "examples/core/const_evaluation.aic",
    "examples/core/contracts_with_references.aic",
    "examples/core/core_traits.aic",
    "examples/core/derive.aic",
    "examples/core/drop_on_panic.aic",
    "examples/core/dyn_trait_objects.aic",
    "examples/core/equal_method_names/src/main.aic",
    "examples/core/equal_type_names/src/main.aic",
    "examples/core/extern_effects.aic",
    "examples/core/generic_impls.aic",
    "examples/core/generic_iterators.aic",
    "examples/core/generic_names_with_underscores.aic",
    "examples/core/integer_overflow_trap.aic",
    "examples/core/map_string_workload.aic",
    "examples/core/pub_crate_boundary/app/src/main.aic",
    "examples/core/references.aic",
    "examples/core/repeated_contract_clause_violation.aic",
    "examples/core/string_ergonomics.aic",
    "examples/core/tail_call_optimization.aic",
    "examples/core/trait_sort.aic",
    "examples/core/update_element.aic",
    "examples/data/json_derive.aic",
    "examples/e2/multi_file_app/src/main.aic",
    "examples/e5/panic_line_map.aic",
    "examples/io/channels_close_themselves.aic",
    "examples/io/drop_trait_cleanup.aic",
    "examples/io/ffi_string_view_demo/src/main.aic",
    "examples/io/ffi_string_view_return_demo/src/main.aic",
    "examples/ops/stack_trace/src/main.aic",
    "examples/verify/method_contract_violation.aic",
    "examples/verify/quantifier_violation.aic",
]

COMPILER = "compiler/aicc"
# A change in one of its files, and what the program does then.
CHANGED_FILE = "tools/aicc/src/main.aic"
CHANGE = ("EXIT_USAGE_ERROR: Int = 2;", "EXIT_USAGE_ERROR: Int = 3;")
CHANGED_EXIT = 3
# The work on the compiler needs a build in this time after a change.
REBUILD_SECONDS = 30

IN_PARTS = {"AIC_BUILD_PARTS": "8"}


def build(
    aic: str, target: str, scratch: Path, env: dict[str, str], options: list[str]
) -> tuple[bytes, dict[str, int]]:
    """The program, and what the build says about its objects."""
    output, telemetry = scratch / "program", scratch / "telemetry.jsonl"
    telemetry.unlink(missing_ok=True)
    env = {**env, "AIC_TELEMETRY_PATH": str(telemetry)}
    command = ["build", target, "-o", str(output), *options]
    result = examples.run_aic(aic, *command, scratch=scratch, env=env)
    if result.returncode != 0:
        text = (result.stdout + result.stderr).decode("utf-8", "replace")
        raise RuntimeError(f"does not build: {text.strip()[-300:]}")
    events = [json.loads(line) for line in telemetry.read_text().splitlines()]
    made = [event["attrs"] for event in events if "objects" in event.get("attrs", {})]
    return output.read_bytes(), made[-1]


def run(scratch: Path) -> tuple[int, bytes, bytes]:
    result = examples.run_aic(str(scratch / "program"), scratch=scratch)
    return result.returncode, result.stdout, result.stderr


def differs_from_whole(
    aic: str, target: str, scratch: Path, options: list[str]
) -> str | None:
    """Compares the program in parts, which is there now, with the one in one part."""
    in_parts = run(scratch)
    whole = {"AIC_BUILD_PARTS": "1", "AIC_BUILD_CACHE": str(scratch / "cache")}
    build(aic, target, scratch, whole, options)
    expected = run(scratch)
    # Some programs print a time or a number of their process.
    if in_parts == expected or expected != run(scratch):
        return None
    return f"the program in parts ends with {in_parts}, the whole one with {expected}"


def check(aic: str, program: str, options: list[str]) -> tuple[str, str, str]:
    """Returns the program, its status and what is wrong."""
    with examples.example(program) as (target, scratch):
        try:
            cache = {**IN_PARTS, "AIC_BUILD_CACHE": str(scratch / "cache")}
            no_cache = {**IN_PARTS, "AIC_BUILD_CACHE": "off"}
            clean, about = build(aic, target, scratch, no_cache, options)
            # The C runtime is an object too.
            if about["objects"] < 3:
                return program, "failed", "the program has only one part"
            if about["objects_from_cache"] != 0:
                return program, "failed", "a build without the cache used it"
            if build(aic, target, scratch, cache, options)[0] != clean:
                return program, "failed", "another program when the build fills the cache"
            cached, about = build(aic, target, scratch, cache, options)
            if about["objects_from_cache"] != about["objects"]:
                return program, "failed", f"not all objects came from the cache: {about}"
            if cached != clean:
                return program, "failed", "another program when the objects are in the cache"
            if (wrong := differs_from_whole(aic, target, scratch, options)) is not None:
                return program, "failed", wrong
        except subprocess.TimeoutExpired:
            return program, "failed", f"no result after {examples.TIMEOUT_SECONDS} s"
        except RuntimeError as error:
            return program, "failed", str(error)
    return program, "same", ""


def check_change(aic: str, name: str, options: list[str]) -> tuple[str, str, str]:
    """`check` for the new compiler: a build after a change is short, and is right."""
    with examples.scratch_folder("aic-change.") as scratch:
        workspace = scratch / "workspace"
        shutil.copytree(examples.ROOT / name, workspace, ignore=shutil.ignore_patterns("target"))
        target, file = str(workspace / "tools/aicc"), workspace / CHANGED_FILE
        cache = {**IN_PARTS, "AIC_BUILD_CACHE": str(scratch / "cache")}
        try:
            build(aic, target, scratch, cache, options)
            before = file.read_text(encoding="utf-8")
            if before.count(CHANGE[0]) != 1:
                return name, "failed", f"{CHANGED_FILE} does not have `{CHANGE[0]}` once"
            file.write_text(before.replace(*CHANGE), encoding="utf-8")
            started = time.monotonic()
            changed, about = build(aic, target, scratch, cache, options)
            seconds = time.monotonic() - started
            if not 0 < about["objects_from_cache"] < about["objects"]:
                return name, "failed", f"the change of one file made these objects: {about}"
            if seconds >= REBUILD_SECONDS:
                return name, "failed", f"a build after a change of one file needs {seconds:.0f} s"
            if (code := run(scratch)[0]) != CHANGED_EXIT:
                return name, "failed", f"the changed program ends with {code}"
            no_cache = {**IN_PARTS, "AIC_BUILD_CACHE": "off"}
            if build(aic, target, scratch, no_cache, options)[0] != changed:
                return name, "failed", "another program when a changed file is built with the cache"
        except subprocess.TimeoutExpired:
            return name, "failed", f"no result after {examples.TIMEOUT_SECONDS} s"
        except RuntimeError as error:
            return name, "failed", str(error)
    return name, "same", ""


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("programs", nargs="*", help="check only these files")
    parser.add_argument("--all", action="store_true", help="every example that builds")
    parser.add_argument(
        "--option", action="append", default=[], help="another option for `aic build`"
    )
    examples.add_common_options(parser)
    options = parser.parse_args()

    failures = examples.missing_files("cached builds", SELECTED)
    selected = options.programs or [name for name in SELECTED if (examples.ROOT / name).is_file()]
    if options.all:
        left_out = examples.read_check_failures() | set(examples.NOT_FINISHING)
        left_out |= set(examples.SKIPPED)
        selected = [name for name in examples.find_programs() if name not in left_out]

    if not options.programs:
        selected = [COMPILER, *selected]

    aic = examples.compiler(options)
    started = time.monotonic()
    counts: dict[str, int] = {}
    results = examples.map_parallel(
        lambda name: (check_change if name == COMPILER else check)(aic, name, options.option),
        selected,
        options.jobs,
    )
    for name, status, problem in results:
        counts[status] = counts.get(status, 0) + 1
        if problem:
            failures.append(f"{name}: {problem}")
    return examples.report("cached-builds", counts, started, failures)


if __name__ == "__main__":
    sys.exit(main())
