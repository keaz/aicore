#!/usr/bin/env python3
"""Measure nested numeric vectors on 64-bit macOS and Linux, with and without a reservation."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import statistics
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
GRID = ROOT / "benchmarks/comparison"
ORIGINAL = {"aic": GRID / "programs/grid.liy", "rs": GRID / "rust/src/bin/grid.rs"}
FLAT = HERE.parent / "speed/push.liy"
# Just before and after an 8 KiB or 16 KiB boundary, with and without a 16-byte header.
WIDTHS = (1022, 1023, 1024, 1025, 2041, 2046, 2047, 2048, 2049)
VARIANTS = ("grown", "reserved", "template")
CASES = [(language, variant) for variant in VARIANTS for language in ORIGINAL]
FEATURES = (
    "rows outer_capacity outer_usable cells slots row_usable header "
    "rss_before used_before reserved_before rss_after used_after reserved_after"
).split()


def replace_once(text: str, old: str, new: str) -> str:
    if text.count(old) != 1:
        raise ValueError(f"update the control for changed grid source at {old!r}")
    return text.replace(old, new)


def reserve(source: str, language: str) -> str:
    # Rust's matrix already collects an exact-size iterator.
    if language == "aic":
        edits = (
            ("rows: Vec[Vec[Float]] = []", "size"),
            ("row: Vec[Float] = [];\n        for j in 0..size", "size"),
            ("out: Vec[Vec[Float]] = []", "a.len"),
            ("row: Vec[Float] = [];\n        for j in 0..b", "b[0].len"),
            ("table: Vec[Vec[Int]] = []", "a.len + 1"),
            ("row: Vec[Int] = []", "b.len + 1"),
        )
        for old, size in edits:
            source = replace_once(source, old, old.replace("[]", f"vec.new_vec_with_capacity({size})"))
    else:
        edits = (
            ("out = Vec::new()", "a.len()"),
            ("row = Vec::new();\n        for j in 0..b", "b[0].len()"),
            ("table: Vec<Vec<i64>> = Vec::new()", "a.len() + 1"),
            ("row = Vec::new();\n        for j in 0..=", "b.len() + 1"),
        )
        for old, size in edits:
            source = replace_once(source, old, old.replace("Vec::new()", f"Vec::with_capacity({size})"))
    return source


def with_template(source: str, language: str) -> str:
    """Build one zero row. Its first mutation gives each new row independent storage."""
    before, tail = source.split("fn distance(")
    if language == "aic":
        start, end = '    for i in 0..=a.len {', '    for i in 1..=a.len {'
        replacement = '''    let mut first: Vec[Int] = vec.new_vec_with_capacity(b.len + 1);
    let mut empty: Vec[Int] = vec.new_vec_with_capacity(b.len + 1);
    for j in 0..=b.len {
        first = vec.push(first, j);
        empty = vec.push(empty, 0);
    };
    table = vec.push(table, first);
    for i in 1..=a.len {
        let mut row = empty;
        row[0] = i;
        table = vec.push(table, row);
    };
'''
    else:
        start, end = '    for i in 0..=a.len() {', '    for i in 1..=a.len() {'
        replacement = '''    let mut first = Vec::with_capacity(b.len() + 1);
    let mut empty = Vec::with_capacity(b.len() + 1);
    for j in 0..=b.len() {
        first.push(j as i64);
        empty.push(0i64);
    }
    table.push(first);
    for i in 1..=a.len() {
        let mut row = empty.clone();
        row[0] = i as i64;
        table.push(row);
    }
'''
    if tail.count(start) != 1 or tail.count(end) != 1:
        raise ValueError("distance initialization has changed")
    return before + "fn distance(" + tail[:tail.index(start)] + replacement + tail[tail.index(end):]


def phases(source: str, language: str) -> str:
    body, _ = source.split("fn main()")
    if language == "aic":
        body = "import std.env;\n" + body
        body = replace_once(body, "b: Vec[UInt8]) -> Int", "b: Vec[UInt8]) -> Vec[Vec[Int]]")
        body = replace_once(body, "table[a.len][b.len]", "table")
    else:
        body = replace_once(body, "b: &[u8]) -> i64", "b: &[u8]) -> Vec<Vec<i64>>")
        body = replace_once(body, "table[a.len()][b.len()]", "table")
    return body + (HERE / f"phases.{language}.in").read_text()


def build(aic: Path, out: Path) -> None:
    def compile_file(*args: str | Path) -> None:
        subprocess.run(args, check=True, timeout=300)

    clang = ["clang", "-std=c11", "-O2"]
    aicore = [aic, "build", "--release", "-O3"]
    rust = ["rustc", "--edition=2021", "-C", "opt-level=3", "-C", "overflow-checks=no"]
    codegen = ROOT / "src/codegen"
    files = re.findall(r'include_str!\("(runtime/[^"]+\.c)"\)', (codegen / "runtime.rs").read_text())
    if not files:
        raise ValueError("cannot find the runtime fragments")
    (out / "runtime.c").write_bytes(b"".join((codegen / file).read_bytes() for file in files))
    compile_file(*clang, HERE / "measure.c", "-o", out / "measure")
    compile_file(*clang, "-c", HERE / "observe.c", "-o", out / "observe.o")
    compile_file(*clang, "-DGRID_AIC", "-DAIC_RT_SMALL_BLOCKS=1", "-fexceptions", "-I", out,
                 "-c", HERE / "observe.c", "-o", out / "runtime.o")
    for language, variant in CASES:
        source = ORIGINAL[language]
        if variant != "grown":
            source = out / f"{variant}.{language}"
            code = reserve(ORIGINAL[language].read_text(), language)
            source.write_text(with_template(code, language) if variant == "template" else code)
        phase = out / f"phases_{variant}.{language}"
        phase.write_text(phases(source.read_text(), language))
        for name, program in (("grid", source), ("phases", phase)):
            path = out / f"{language}-{variant}-{name}"
            compile_file(*(aicore if language == "aic" else rust), program, "-o", path)
            if language == "aic":
                compile_file(*aicore, "--count-memory", program, "-o", path.with_suffix(".counts"))
        path = out / f"{language}-{variant}-phases"
        probe = path.with_suffix(".probe")
        if language == "aic":
            obj = path.with_suffix(".o")
            compile_file(*aicore, "--artifact", "obj", phase, "-o", obj)
            compile_file("clang", obj, out / "runtime.o", "-lm", "-lpthread", "-o", probe)
        else:
            compile_file(*rust, "--cfg", "probe", phase, "-C", f"link-arg={out / 'observe.o'}", "-o", probe)
    compile_file(*aicore, FLAT, "-o", out / "flat")
    compile_file(*aicore, "--count-memory", FLAT, "-o", out / "flat.counts")
    for flags in (["--check-leaks", "--count-every-copy"], ["--release", "--check-leaks"]):
        compile_file(aic, "run", *flags, "--propagate-exit-code", HERE / "shared_rows.liy")


def answers() -> dict[str, str]:
    # Independent rolling-row reference. Every width is a prefix of the same second text.
    left = "the quick brown fox " * 100
    right = ("a lazy dog jumps " * 121)[:max(WIDTHS) - 1]
    last = list(range(len(right) + 1))
    for i, x in enumerate(left, 1):
        row = [i]
        for j, y in enumerate(right):
            row.append(min(last[j] + (x != y), last[j + 1] + 1, row[-1] + 1))
        last = row
    assert last[2040] == 1760
    return {"grid": "2025000.0 1760", "matrix": "810000.0", "product": "2025000.0",
            **{str(width): str(last[width - 1]) for width in WIDTHS}, "flat": "17999970"}


def execute(command: list, expected: str, **env: str) -> str:
    result = subprocess.run(command, capture_output=True, text=True, timeout=120,
                            env={**os.environ, **env})
    if result.returncode or result.stdout.strip() != expected:
        raise RuntimeError(f"{command}: status {result.returncode}, expected {expected!r}, "
                           f"got {result.stdout!r}\n{result.stderr}")
    return result.stderr


def check_tables(out: Path) -> None:
    for a, b in (("", ""), ("abc", ""), ("", "xyz"), ("kitten", "sitting"), ("abba", "baab")):
        table = [[j for j in range(len(b) + 1)]]
        for i, x in enumerate(a, 1):
            row = [i]
            for j, y in enumerate(b, 1):
                row.append(min(row[-1] + 1, table[-1][j] + 1, table[-1][j - 1] + (x != y)))
            table.append(row)
        expected = "\n".join(str(value) for row in table for value in row)
        for language, variant in CASES:
            execute([out / f"{language}-{variant}-phases", "small", a, b], expected)


def workload(out: Path, name: str, language: str, variant: str) -> tuple[Path, list]:
    if name == "flat":
        return out / "flat", []
    if name == "grid":
        return out / f"{language}-{variant}-grid", []
    return out / f"{language}-{variant}-phases", [name]


def inspect(out: Path, expected: dict[str, str]) -> None:
    check_tables(out)
    records = {}
    for name, answer in expected.items():
        for language, variant in CASES:
            path, args = workload(out, name, language, variant)
            key = f"{name}-{language}-{variant}"
            record = records[key] = {}
            if language == "aic":
                counts = out / f"{key}.json"
                execute([path.with_suffix(".counts"), *args], answer, LIYANA_COUNT_MEMORY_OUTPUT=str(counts))
                report = json.loads(counts.read_text())
                assert report["complete"] and not report["overflowed"]
                record["counts"] = report["counts"]
                record["vector_growth"] = report["vector_growth"]
                growth = report["vector_growth"]
                assert growth["shared_copy"]["count"] == 0
                if variant != "grown":
                    assert growth["transfer"]["count"] == 0
                if variant == "template" and name not in ("matrix", "product"):
                    width = 2041 if name == "grid" else int(name)
                    assert report["counts"]["detach"]["count"] == 2000
                    assert report["counts"]["copy"]["bytes"] >= 2000 * width * 8
            if name == "flat":
                break
            if name == "grid":
                continue
            result = execute([path.with_suffix(".probe"), *args], answer)
            groups = record["drops"] = []
            for line in result.splitlines():
                group = dict(zip(FEATURES, (None if n == "-1" else int(n) for n in line.split()), strict=True))
                rows, width = (300, 300) if name in ("matrix", "product") else (2001, int(name))
                assert group["rows"] == rows and group["cells"] == rows * width
                assert group["slots"] >= group["cells"] and group["outer_capacity"] >= rows
                if variant != "grown":
                    assert group["slots"] == rows * width and group["outer_capacity"] == rows
                group["logical"] = rows * 24 + group["cells"] * 8
                group["capacity"] = group["outer_capacity"] * 24 + group["slots"] * 8
                group["requested"] = group["capacity"] + (rows + 1) * group["header"]
                group["usable"] = group["outer_usable"] + group["row_usable"]
                assert group["usable"] >= group["requested"]
                groups.append(group)
            assert len(groups) == {"matrix": 2, "product": 3}.get(name, 1), (key, groups)
    (out / "storage.json").write_text(json.dumps(records, indent=2) + "\n")


def spread(values: list[float]) -> dict:
    return {"min": min(values), "median": statistics.median(values), "max": max(values)}


def timing(out: Path, expected: dict[str, str], rounds: int) -> None:
    raw = []
    summary = {}
    for name, answer in expected.items():
        pairs = CASES if name != "flat" else [("aic", variant) for variant in VARIANTS[:2]]
        for index in range(rounds + 1):
            # Across 12 rounds each of the six programs occupies each position twice.
            start = index % len(pairs)
            for language, variant in pairs[start:] + pairs[:start]:
                path, args = workload(out, name, language, variant)
                result = execute([out / "measure", path, *args], answer)
                user, system, rss = map(int, result.split())
                if user + system <= 0:
                    raise RuntimeError(f"no CPU data for {name}")
                raw.append(dict(name=name, round=index, language=language, variant=variant,
                                answer=answer, user_us=user, system_us=system, cpu_us=user + system,
                                peak_rss=rss or None, load=os.getloadavg()[0]))
        metrics = summary[name] = {}
        cpu = {}
        for language, variant in pairs:
            values = [item for item in raw if item["name"] == name and item["round"] > 0
                      and item["language"] == language and item["variant"] == variant]
            cpu[language, variant] = [item["cpu_us"] for item in values]
            rss = [item["peak_rss"] for item in values if item["peak_rss"] is not None]
            metrics[f"{language}-{variant}"] = {
                "cpu_us": spread(cpu[language, variant]),
                "peak_rss": spread(rss) if len(rss) == rounds else None,
            }

        def ratio(first: tuple[str, str], second: tuple[str, str]) -> dict:
            return spread([x / y for x, y in zip(cpu[first], cpu[second], strict=True)])

        metrics["aic_reserved_over_grown"] = ratio(("aic", "reserved"), ("aic", "grown"))
        if name != "flat":
            metrics["aic_template_over_grown"] = ratio(("aic", "template"), ("aic", "grown"))
            metrics["aic_template_over_reserved"] = ratio(("aic", "template"), ("aic", "reserved"))
            for variant in VARIANTS:
                metrics[f"{variant}_aic_over_rs"] = ratio(("aic", variant), ("rs", variant))
        print(name, {key: round(value["median"], 3) for key, value in metrics.items()
                     if key.startswith("aic_")}, flush=True)
        (out / "samples.json").write_text(json.dumps(raw, indent=2) + "\n")
        (out / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("aic", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--rounds", type=int, default=11)
    choice = parser.add_mutually_exclusive_group()
    choice.add_argument("--prepare", action="store_true", help="build, check and record counters only")
    choice.add_argument("--timing", action="store_true", help="use a prepared directory on this host")
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("need at least one measured round")
    if not __debug__:
        parser.error("run Python without -O so storage assertions are enabled")
    out = args.output.resolve()
    out.mkdir(exist_ok=True, parents=True)
    os.environ.setdefault("LIYANA_STD_ROOT", str(ROOT / "std"))
    aic = args.aic.resolve()
    inputs = [Path(__file__).resolve(), *ORIGINAL.values(), FLAT, HERE / "measure.c", HERE / "observe.c",
              HERE / "phases.liy.in", HERE / "phases.rs.in", HERE / "shared_rows.liy"]
    metadata = {
        "platform": platform.platform(),
        "machine": platform.machine(),
        "clang": subprocess.check_output(["clang", "--version"], text=True).splitlines()[0],
        "rustc": subprocess.check_output(["rustc", "--version"], text=True).strip(),
        "profile": "aic build --release -O3, rustc --edition=2021 -C opt-level=3 -C overflow-checks=no",
        "aic_sha256": hashlib.sha256(aic.read_bytes()).hexdigest(),
        "source_sha256": {str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest()
                          for p in inputs},
    }
    expected = answers()
    manifest = out / "build.json"
    if args.timing:
        if json.loads(manifest.read_text()) != metadata:
            parser.error("prepared directory does not match the host, tools or programs")
    else:
        build(aic, out)
        inspect(out, expected)
        manifest.write_text(json.dumps(metadata, indent=2) + "\n")
    if not args.prepare:
        timing(out, expected, args.rounds)


if __name__ == "__main__":
    main()
