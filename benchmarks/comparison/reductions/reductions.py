#!/usr/bin/env python3
"""Generate and compare checked Liyana reductions, with no compiler change."""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import os
import platform
import re
import resource
import statistics
import subprocess
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
TYPES = [f"{sign}{width}" for width in (8, 16, 32, 64) for sign in ("i", "u")]
MODES = ["scalar", "block", "suffix", "rust"]


def name(ty: str) -> str:
    return ("Int" if ty[0] == "i" else "UInt") + ty[1:]


def kernel(ty: str, mode: str) -> str:
    """Only this exact loop is eligible. No source rewriting or generic effect inference."""
    if mode not in MODES[:3] or ty not in TYPES:
        raise ValueError((ty, mode))
    start = f"""
pub fn {mode}_{ty}(v: Ref[Vec[{name(ty)}]], initial: {name(ty)}) -> {name(ty)} {{
    let mut value = initial;
    let n = (*v).len;
"""
    if mode == "scalar":
        return start + f"""    for j in 0..n {{
        value = checked_{ty}(value, (*v)[j], j);
    }};
    value
}}
"""
    # The OR is below a power of two precisely when all its inputs are.
    # Signed elements are biased into [0, 2*k) using defined modular addition.
    width = int(ty[1:])
    k = 1 << (width - 6)
    quarter = 1 << (width - 2)
    if ty.startswith("i"):
        operand = f"x.wrapping_add({k}{ty})"
        guard = (f"mask >= 0{ty} && mask < {2*k}{ty} && "
                 f"value >= -{quarter}{ty} && value < {quarter}{ty}")
    else:
        operand = "x"
        guard = f"mask < {2*k}{ty} && value < {2*quarter}{ty}"
    fail = "break;" if mode == "suffix" else f"""for j in base..end {{
                value = checked_{ty}(value, (*v)[j], j);
            }};"""
    return start + f"""    let mut base = 0;
    while n - base >= 16 {{
        let end = base + 16;
        let mut mask = 0{ty};
        let mut part = 0{ty};
        for j in base..end {{
            let x = (*v)[j];
            mask |= {operand};
            part = part.wrapping_add(x);
        }};
        if {guard} {{
            value = value.wrapping_add(part);
        }} else {{
            {fail}
        }};
        base = end;
    }};
    for j in base..n {{
        value = checked_{ty}(value, (*v)[j], j);
    }};
    value
}}
"""


def source(mode: str, trace: bool = False) -> str:
    # Keep the checked addition at the same file, line and column for each backend.
    declaration = 'extern "C" fn checked_step(index: Int) -> () effects { };' if trace else ""
    hook = "    unsafe { checked_step(_index) };" if trace else ""
    program = f"import std.vec;\n{declaration}\n"
    for ty in TYPES:
        program += f"""
fn checked_{ty}(value: {name(ty)}, x: {name(ty)}, _index: Int) -> {name(ty)} {{
{hook}
    value + x
}}
"""
    return program + "".join(kernel(ty, mode) for ty in TYPES)


def command(*args, **kwargs):
    return subprocess.run(args, check=True, timeout=300, text=True, **kwargs)


def architecture(cpu: str, system: str) -> tuple[str, str]:
    if system == "Darwin":
        return f"{cpu}-macos", f"{cpu}-apple-darwin"
    return f"{cpu}-linux", f"{cpu}-unknown-linux-gnu"


def build(aic: Path, out: Path, cpu: str, mode: str, trace=False, system=None) -> tuple:
    target, rust_target = architecture(cpu, system or platform.system())
    stem = ("trace-" if trace else "") + mode
    obj = out / f"{stem}.o"
    if mode == "rust":
        args = ["rustc", "--edition=2021", "-C", "opt-level=3", "-C", "overflow-checks=yes",
                "-C", "panic=abort", "--crate-type=lib", "--emit=obj", "--target", rust_target,
                HERE / "checked.rs", "-o", obj]
    else:
        program = source(mode, trace)
        path = out / "reduce.aic"
        path.write_text(program)
        (out / f"{stem}.aic").write_text(program)
        args = [aic, "build", "--release", "-O3", "--artifact", "obj", "--target", target,
                path, "-o", obj]
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    start = time.perf_counter_ns()
    result = subprocess.run(args, timeout=180, stdout=subprocess.PIPE, text=True)
    if result.returncode:
        raise RuntimeError(result.stdout or str(args))
    elapsed = time.perf_counter_ns() - start
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    used = after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime
    return round(used * 1e9), elapsed


def link(out: Path, trace: bool) -> None:
    command("clang", "-std=c11", "-O3", "-c", HERE / "clock.c", "-o", out / "clock.o")
    args = ["rustc", "--edition=2021", "-C", "overflow-checks=yes", "-C", "opt-level=3",
            "-C", "panic=abort", HERE / "driver.rs"]
    for mode in MODES + ["clock"]:
        prefix = "trace-" if trace and mode in MODES[:3] else ""
        args.extend(["-C", f"link-arg={out / (prefix + mode + '.o')}"])
    command(*args, "-o", out / ("trace" if trace else "timing"))


def cases(ty: str):
    signed = ty.startswith("i")
    width = int(ty[1:])
    high = (1 << (width - signed)) - 1
    low = -high - 1 if signed else 0
    yield "empty-low", low, []
    yield "empty-high", high, []
    yield "high", high, [0] * 17
    yield "low", low, [0] * 17
    yield "tail-overflow", 0, [0] * 16 + [high, 1]
    if signed:
        yield "cancel", 0, [high, 1, -1]
        yield "negative-cancel", 0, [low, -1, 1]
    for lane in range(16):
        yield f"tail-{lane}", 0, [1] * (16 + lane)
        for limit, inc in ([(high, 1), (low, -1)] if signed else [(high, 1)]):
            # First a safe block, then overflow at each lane of a later block.
            values = [0] * 64
            at = 32 + lane
            values[at - 1:at + 2] = [limit, inc, -inc if signed else 0]
            yield f"overflow-{inc}-{lane}", 0, values


def verify(out: Path) -> None:
    records = []
    for index, ty in enumerate(TYPES):
        high = (1 << (int(ty[1:]) - ty.startswith("i"))) - 1
        low = -high - 1 if ty.startswith("i") else 0
        for label, initial, values in cases(ty):
            total = initial
            fault = None
            for at, value in enumerate(values):
                total += value
                if not low <= total <= high:
                    fault = at
                    break
            record = dict(type=ty, case=label, initial=initial, values=values,
                          answer=None if fault is not None else total, first_overflow=fault)
            for binary in ("timing", "trace"):
                for mode in MODES:
                    if mode == "rust" and (fault is not None or binary == "trace"):
                        continue
                    result = subprocess.run([out / binary, "case", ty, mode, str(initial),
                                             *map(str, values)], text=True, capture_output=True, timeout=10)
                    lines = result.stderr.splitlines()
                    steps = [int(s[5:]) for s in lines if s.startswith("step ")]
                    assert steps == sorted(set(steps))
                    if binary == "timing":
                        assert not steps
                    if fault is None:
                        assert result.returncode == 0 and result.stdout == f"{total}\n"
                        assert len(lines) == len(steps)
                    else:
                        # Each checked update lives at a fixed source location in all three programs.
                        message = (f"Liyana panic at reduce.aic:{6 + 5*index}:5: "
                                   f"integer_overflow{{op:add,type:{name(ty)}}}: {name(ty)} addition overflows")
                        assert result.returncode == 1 and not result.stdout and lines[-1] == message, result
                        assert len(lines) == len(steps) + 1
                        if binary == "trace":
                            assert steps[-1] == fault, (ty, label, mode, steps, fault)
                            record[mode] = steps
            records.append(record)
    (out / "cases.json").write_text(json.dumps(records, indent=2) + "\n")


def check_edges(aic: Path, out: Path) -> None:
    source_file = HERE / "boundaries.aic"
    exe = out / "boundaries"
    command(aic, "build", "--release", "-O3", source_file, "-o", exe)
    assert command(exe, capture_output=True).stdout == "42\n"
    results = {}
    for mode, line, text in (
        ("bounds", "", "boundaries.aic:44:20: index_out_of_bounds{op:index}"),
        ("effects", "0\n1\n", "boundaries.aic:52:13: integer_overflow{op:add,type:Int8}"),
    ):
        result = subprocess.run([exe, mode], capture_output=True, text=True, timeout=10)
        assert result.returncode != 0 and result.stdout == line and text in result.stderr, result
        results[mode] = result.stderr
    (out / "boundaries.json").write_text(json.dumps(results, indent=2) + "\n")


def inspect(out: Path, mode: str, tools: Path, system=None) -> dict:
    obj = out / f"{mode}.o"
    def read(tool, *args):
        return command(tools / f"llvm-{tool}", *args, obj, capture_output=True).stdout

    sections = read("size", "-A")
    (out / f"{mode}.size").write_text(sections)
    size = sum(map(int, re.findall(r"^(?:__text|\.text(?:\.\S+)?)\s+(\d+)", sections, re.M)))
    assert size > 0
    assembly = read("objdump", "-d", "--no-show-raw-insn")
    (out / f"{mode}.asm").write_text(assembly)
    elf = (system or platform.system()) == "Linux"
    symbols = read("nm", "-n", *(["-S"] if elf else []))
    (out / f"{mode}.symbols").write_text(symbols)
    addresses = {label.lstrip("_"): int(addr, 16) for addr, label in
                 re.findall(r"^([0-9a-f]+) [Tt] (\S+)", symbols, re.M)}
    spans = {label: int(span, 16) for span, label in
             re.findall(r"^[0-9a-f]+ ([0-9a-f]+) [Tt] (\S+)", symbols, re.M)}
    instructions = [(int(addr, 16), text) for addr, text in
                    re.findall(r"^\s*([0-9a-f]+):\s+(.+)$", assembly, re.M)]
    metrics = {"text_bytes": size}
    for ty in TYPES:
        label = f"{mode}_{ty}" if mode == "rust" else f"aic_{mode}_{ty}"
        if elf:
            # An ELF object can put each function in a separate section at offset zero.
            span = spans[label]
            body = assembly.split(f"<{label}>:", 1)[1].split("\n\n", 1)[0]
            lines = re.findall(r"^\s*[0-9a-f]+:\s+(.+)$", body, re.M)
        else:
            start = addresses[label]
            end = min(addr for addr in [*addresses.values(), size] if addr > start)
            span = end - start
            lines = [line for addr, line in instructions if start <= addr < end]
        assert lines
        metrics[ty] = {
            "entry_span": span,
            "instructions": len(lines),
            "vector_add": [line for line in lines if re.search(r"\b(?:addv?\.|addv?\s+v\d+\.|addv\s+|v?padd[bdwq]\b)", line)],
            "branches": [line for line in lines if re.search(r"^(?:b\.(?:vs|vc|hs|lo)|jo|jno|jb|jae)\b", line)],
        }
    return metrics


def summarize(out: Path) -> None:
    with (out / "counts.csv").open() as file:
        counts = list(csv.DictReader(file))
    with (out / "samples.csv").open() as file:
        raw = list(csv.DictReader(file))
    assert len(counts) == 8 * 11 * 4 * 3 and len(raw) == 8 * 11 * 4 * 4 * 12
    groups = {}
    for row in raw:
        key = "-".join(row[k] for k in ("type", "length", "pattern"))
        record = groups.setdefault(key, {"answer": row["answer"], "checked_steps": {}, "runs": {}})
        assert row["answer"] == record["answer"]
        trials = record["runs"].setdefault(row["mode"], [])
        assert int(row["round"]) == len(trials)
        trials.append(int(row["cpu_ns"]) / int(row["calls"]))
    for row in counts:
        record = groups["-".join(row[k] for k in ("type", "length", "pattern"))]
        assert row["answer"] == record["answer"]
        record["checked_steps"][row["mode"]] = int(row["checked_steps"])

    def spread(xs):
        return {"min": min(xs), "median": statistics.median(xs), "max": max(xs)}

    assert len(groups) == 352
    for record in groups.values():
        runs = record.pop("runs")
        assert set(runs) == set(MODES) and all(len(xs) == 12 for xs in runs.values())
        assert set(record["checked_steps"]) == set(MODES[:3])
        for mode, trials in runs.items():
            ratios = [x / y for x, y in zip(trials[1:], runs["scalar"][1:], strict=True)]
            record[mode] = {"cpu_ns": spread(trials[1:]), "over_scalar": spread(ratios)}
    (out / "summary.json").write_text(json.dumps(groups, indent=2) + "\n")


def prepare(aic: Path, out: Path, tools: Path, native: str) -> None:
    for cpu in ("aarch64", "x86_64"):
        target = out / cpu
        target.mkdir(exist_ok=True)
        metrics = {}
        for mode in MODES:
            build(aic, target, cpu, mode)
            metrics[mode] = inspect(target, mode, tools)
        (target / "code.json").write_text(json.dumps(metrics, indent=2) + "\n")
    target = out / native
    link(target, False)
    for mode in MODES[:3]:
        build(aic, target, native, mode, trace=True)
    link(target, True)
    check_edges(aic, target)
    verify(target)
    with (out / "counts.csv").open("w") as counts:
        command(target / "trace", "counts", stdout=counts)


def timing(aic: Path, out: Path, native: str) -> None:
    trials = out / "compiler"
    trials.mkdir(exist_ok=True)
    with (out / "compiler.csv").open("w") as file:
        writer = csv.writer(file)
        writer.writerow(["round", "mode", "cpu_ns", "wall_ns"])
        for trial in range(12):
            order = trial % len(MODES)
            for mode in MODES[order:] + MODES[:order]:
                writer.writerow([trial, mode, *build(aic, trials, native, mode)])
    with (out / "samples.csv").open("w") as samples:
        command(out / native / "timing", "timing", stdout=samples)
    summarize(out)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("aic", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--llvm-bin", type=Path, required=True,
                        help="directory with llvm-objdump, llvm-nm and llvm-size")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--prepare", action="store_true")
    group.add_argument("--timing", action="store_true")
    args = parser.parse_args()
    if platform.system() not in ("Darwin", "Linux"):
        parser.error("the native driver supports macOS and Linux")
    if not __debug__:
        parser.error("run Python without -O to enable differential checks")
    out = args.output.resolve()
    out.mkdir(exist_ok=True, parents=True)
    os.environ.setdefault("LIYANA_STD_ROOT", str(ROOT / "std"))
    aic = args.aic.resolve()
    native = {"arm64": "aarch64", "aarch64": "aarch64", "x86_64": "x86_64"}[platform.machine()]
    tools = args.llvm_bin.resolve()
    meta = {
        "sha256": {
            path.name: hashlib.sha256(path.read_bytes()).hexdigest()
            for path in [aic, Path(__file__), HERE / "checked.rs", HERE / "driver.rs",
                         HERE / "clock.c", HERE / "boundaries.aic"]
        },
        "native": native,
        "host": platform.platform(),
        "clang": command("clang", "--version", capture_output=True).stdout.splitlines()[0],
        "rust": command("rustc", "--version", capture_output=True).stdout.strip(),
        "llvm": command(tools / "llvm-objdump", "--version", capture_output=True).stdout.splitlines()[0],
    }
    if args.timing:
        if json.loads((out / "build.json").read_text()) != meta:
            parser.error("prepare the same compiler and host before timing")
    else:
        prepare(aic, out, tools, native)
        (out / "build.json").write_text(json.dumps(meta, indent=2) + "\n")
        print("Both targets inspected. Native differential and trace checks passed.", flush=True)
    if not args.prepare:
        timing(aic, out, native)
        print("Checked compilation and execution samples written to", out)


if __name__ == "__main__":
    main()
