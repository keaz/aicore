#!/usr/bin/env python3
"""Check the doc comments of the std modules.

Checks:
- module-level docs (`///`) before `module ...;`
- docs for `struct`, `enum`, `trait`
- docs for enum variants
- docs for `fn` and `intrinsic fn` declarations (including impl methods)
- no placeholder text, which says nothing about the item

std_doc_placeholders.json has the number of lines with placeholder text for each module that
is not finished. The number must be exact, so it can only get smaller: `--update` writes the
new numbers, and refuses a larger one. A module that is not in the file must have none.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from dataclasses import dataclass
from pathlib import Path


MODULE_RE = re.compile(r"^(\s*)module\s+([A-Za-z0-9_.]+)\s*;")
TYPE_RE = re.compile(
    r"^(\s*)(struct|enum|trait)\s+([A-Za-z_][A-Za-z0-9_]*)(?:\[[^\]]*\])?\b"
)
FN_RE = re.compile(
    r"^(\s*)(?:intrinsic\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)(?:\[[^\]]*\])?\s*\("
)
ENUM_START_RE = re.compile(
    r"^(\s*)enum\s+([A-Za-z_][A-Za-z0-9_]*)(?:\[[^\]]*\])?\s*\{"
)
ENUM_VARIANT_RE = re.compile(
    r"^(\s*)([A-Za-z_][A-Za-z0-9_]*)(?:\([^)]*\))?,?\s*$"
)


# The texts that an old version of this script wrote for a declaration without a comment.
PLACEHOLDER_RE = re.compile(
    r"^\s*///\s*(?:"
    r"The `\S+` module provides standard-library `[^`]*` APIs\."
    r"|`\S+` is an? `(?:struct|enum|trait)` in `\S+`\."
    r"|// Use `\S+` through `\S+` APIs\."
    r"|`\S+` enum variant\."
    r"|`\S+` in `\S+`\."
    r"|.*with module-specific arguments\."
    r"|See the function signature for required effects and capabilities\."
    r"|Returns module-defined error variants when the operation fails\."
    r")\s*$"
)

COUNTS_FILE = Path(__file__).with_name("std_doc_placeholders.json")


@dataclass
class Missing:
    kind: str
    name: str
    line: int


@dataclass
class Coverage:
    module: int = 0
    type_decl: int = 0
    enum_variant: int = 0
    function: int = 0
    module_missing: int = 0
    type_missing: int = 0
    enum_variant_missing: int = 0
    function_missing: int = 0

    def missing_total(self) -> int:
        return (
            self.module_missing
            + self.type_missing
            + self.enum_variant_missing
            + self.function_missing
        )


def has_doc_comment_before(lines: list[str], index: int) -> bool:
    # An attribute such as `#[derive(..)]` can be between the doc comment and the item.
    i = index - 1
    while i >= 0 and (lines[i].strip() == "" or lines[i].lstrip().startswith("#[")):
        i -= 1
    return i >= 0 and lines[i].lstrip().startswith("///")


def analyze(path: Path) -> tuple[Coverage, list[Missing], list[int]]:
    """Returns the coverage, the missing comments, and the lines with placeholder text."""
    lines = path.read_text(encoding="utf-8").splitlines()
    coverage = Coverage()
    missing: list[Missing] = []
    placeholders = [
        number for number, line in enumerate(lines, 1) if PLACEHOLDER_RE.match(line)
    ]
    in_enum = False

    for idx, line in enumerate(lines):
        module_match = MODULE_RE.match(line)
        if module_match:
            coverage.module += 1
            if not has_doc_comment_before(lines, idx):
                coverage.module_missing += 1
                missing.append(Missing("module", module_match.group(2), idx + 1))
            continue

        if ENUM_START_RE.match(line):
            in_enum = True

        type_match = TYPE_RE.match(line)
        if type_match:
            coverage.type_decl += 1
            if not has_doc_comment_before(lines, idx):
                coverage.type_missing += 1
                missing.append(
                    Missing(type_match.group(2), type_match.group(3), idx + 1)
                )

        fn_match = FN_RE.match(line)
        if fn_match:
            coverage.function += 1
            if not has_doc_comment_before(lines, idx):
                coverage.function_missing += 1
                missing.append(Missing("fn", fn_match.group(2), idx + 1))

        if in_enum:
            stripped = line.strip()
            if stripped == "" or stripped.startswith("///"):
                continue
            if stripped.startswith("}"):
                in_enum = False
                continue
            variant_match = ENUM_VARIANT_RE.match(line)
            if variant_match:
                variant = variant_match.group(2)
                # Skip obvious non-variant lines (defensive).
                if variant in {"match", "if", "while", "for"}:
                    continue
                coverage.enum_variant += 1
                if not has_doc_comment_before(lines, idx):
                    coverage.enum_variant_missing += 1
                    missing.append(Missing("variant", variant, idx + 1))

    return coverage, missing, placeholders


def placeholder_problems(
    found: dict[Path, list[int]], recorded: dict[str, int]
) -> list[str]:
    problems = []
    for path, lines in found.items():
        limit = recorded.get(path.stem)
        if limit is None:
            problems += [
                f"{path}:{line}: placeholder text: say what the item does, with its edge cases"
                for line in lines
            ]
        elif len(lines) > limit:
            problems.append(
                f"{path}: {len(lines)} lines with placeholder text, and {limit} are allowed: "
                "write a real comment for a new item"
            )
        elif len(lines) < limit:
            problems.append(
                f"{path}: {len(lines)} lines with placeholder text, and {limit} are recorded: "
                "run scripts/ci/std_doc_coverage.py --update"
            )
    modules = {path.stem for path in found}
    problems += [
        f"{name}: has a recorded number of placeholders, but there is no such module"
        for name in sorted(set(recorded) - modules)
    ]
    return problems


def updated_counts(
    found: dict[Path, list[int]], recorded: dict[str, int]
) -> dict[str, int] | None:
    """The new numbers, or None when one of them is larger than before."""
    counts = {path.stem: len(lines) for path, lines in found.items() if lines}
    if any(count > recorded.get(name, 0) for name, count in counts.items()):
        return None
    return dict(sorted(counts.items()))


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--std-dir",
        default="std",
        help="Path to std module directory (default: std)",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="Fail for a missing comment, and for more placeholder text than recorded",
    )
    parser.add_argument(
        "--update",
        action="store_true",
        help="Write the numbers of placeholder lines, when none of them is larger",
    )
    parser.add_argument(
        "--counts",
        type=Path,
        default=COUNTS_FILE,
        help="File with the number of placeholder lines of each unfinished module",
    )
    args = parser.parse_args()

    std_dir = Path(args.std_dir)
    files = sorted(std_dir.glob("*.aic"))
    if not files:
        print(f"std-doc-coverage: no .aic files under {std_dir}", file=sys.stderr)
        return 2

    total = Coverage()
    all_missing: list[tuple[Path, Missing]] = []
    placeholders: dict[Path, list[int]] = {}

    for path in files:
        coverage, missing, placeholders[path] = analyze(path)
        total.module += coverage.module
        total.type_decl += coverage.type_decl
        total.enum_variant += coverage.enum_variant
        total.function += coverage.function
        total.module_missing += coverage.module_missing
        total.type_missing += coverage.type_missing
        total.enum_variant_missing += coverage.enum_variant_missing
        total.function_missing += coverage.function_missing
        for item in missing:
            all_missing.append((path, item))

    recorded = json.loads(args.counts.read_text(encoding="utf-8"))
    if args.update:
        counts = updated_counts(placeholders, recorded)
        if counts is not None:
            args.counts.write_text(json.dumps(counts, indent=2) + "\n", encoding="utf-8")
            recorded = counts

    problems = placeholder_problems(placeholders, recorded)
    for problem in problems:
        print(f"std-doc-coverage: {problem}", file=sys.stderr)

    missing_total = total.missing_total()
    if missing_total == 0:
        print(
            "std-doc-coverage: no missing docs (module={}, type={}, variant={}, fn={}); "
            "placeholder lines={} in {} modules".format(
                total.module,
                total.type_decl,
                total.enum_variant,
                total.function,
                sum(len(lines) for lines in placeholders.values()),
                sum(1 for lines in placeholders.values() if lines),
            )
        )
        return 1 if problems and (args.check or args.update) else 0

    print(
        "std-doc-coverage: missing docs={} (module={}, type={}, variant={}, fn={})".format(
            missing_total,
            total.module_missing,
            total.type_missing,
            total.enum_variant_missing,
            total.function_missing,
        ),
        file=sys.stderr,
    )
    for path, item in all_missing[:200]:
        print(
            f"{path}:{item.line}: missing {item.kind} doc for `{item.name}`",
            file=sys.stderr,
        )
    if len(all_missing) > 200:
        print(
            f"... and {len(all_missing) - 200} more missing doc entries",
            file=sys.stderr,
        )
    return 1 if args.check or args.update else 0


if __name__ == "__main__":
    raise SystemExit(main())
