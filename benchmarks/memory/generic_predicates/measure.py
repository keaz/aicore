#!/usr/bin/env python3
"""Compare a read-only generic predicate with and without an observable owner.

    python3 measure.py path/to/aic results --runs 11

Use a fresh results directory and the compiler's matching LIYANA_STD_ROOT. The mixed
program is predicate.liy. The other two programs differ only in which operations
share a generic definition. Every call continues to infer its own type arguments.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import random
import re
import shutil
import statistics
import subprocess
import time
from pathlib import Path


HERE = Path(__file__).resolve().parent
VERSIONS = ("alone", "mixed", "split")
ORDINARY = ("at", "items", "alias", "moved", "value", "last", "transfer", "opaque", "direct")
MODES = (*ORDINARY, "sender", "thread", "panic")
GENERICS = ("test_at", "test_items", "test_alias", "test_moved", "test_value", "test_opaque")
SPLIT = ("test_at", "test_items", "test_moved")
FALLBACK = ("unknown", "foreign", "later", "observed")
MAX_EXTRA_BYTES = 2048
MAX_EXTRA_PERCENT = 1
GUARDS = {
    "leaks": ("LIYANA_CHECK_LEAKS", b"memory_leak_detected"),
    "asan": ("LIYANA_ASAN", b"__asan_init"),
    "tsan": ("LIYANA_TSAN", b"__tsan_init"),
}


def source(version: str) -> str:
    """Use a separate definition only for one ownership behavior at a time."""
    text = (HERE / "predicate.liy").read_text(encoding="utf-8")
    if version == "mixed":
        return text
    if version not in VERSIONS:
        raise ValueError(version)

    # Alone keeps the sender test live by giving Packet its own concrete functions.
    # Split leaves visible owners on their original path and duplicates only the
    # affected read-only definitions for ordinary data. Keep opaque calls shared.
    alone = version == "alone"
    start = text.index("fn with_sender(" if alone else "fn ordinary(")
    end = text.index("fn ordinary(" if alone else "fn main(")
    calls = text[start:end]
    helpers = []
    for name in GENERICS if alone else SPLIT:
        head = text.index(f"fn {name}[T](")
        body = text[head:text.index("\n}", head) + 2]
        label = name + ("_packet" if alone else "_text")
        if alone:
            body = body.replace(f"{name}[T]", label)
            body = re.sub(r"\bT\b", "Packet", body)
        else:
            body = body.replace(f"{name}[T]", f"{label}[T]")
        helpers.append(body)
        calls = calls.replace(name + "(", label + "(")
    definitions = "\n\n".join(helpers) + "\n\n"
    return (text[:start] + calls + text[end:]).replace("fn test_at[T]", definitions + "fn test_at[T]", 1)


def require(ok: bool, message: str) -> None:
    if not ok:
        raise RuntimeError(message)


def checked(cmd, env: dict, **kwargs) -> bytes:
    done = subprocess.run(cmd, env=env, capture_output=True, timeout=300, **kwargs)
    if done.returncode:
        raise RuntimeError(f"{cmd} exited {done.returncode}\n{done.stdout!r}\n{done.stderr!r}")
    return done.stdout


def write_json(file: Path, value) -> None:
    file.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def text_size(exe: Path, env: dict) -> int:
    if platform.system() == "Darwin":
        output = checked(["size", "-m", exe], env)
        match = re.search(rb"Section __text:\s*(\d+)", output)
    else:
        output = checked(["size", "-A", exe], env)
        match = re.search(rb"(?m)^\.text\s+(\d+)", output)
    require(match is not None, f"no native text section in {exe}")
    return int(match[1])


def capture(folder: Path) -> Path:
    # Save the compiler's actual LLVM input and the flags of its compilation.
    # Only the uninstrumented program has this wrapper, used at build time only.
    tool = folder / "capture"
    tool.write_text("""#!/usr/bin/env python3
import json, os, shutil, sys
from pathlib import Path
for arg in sys.argv[1:]:
    if arg.endswith(".ll") and Path(arg).is_file():
        target = Path(os.environ["STUDY_IR"]) / Path(arg).name
        shutil.copyfile(arg, target)
        target.with_suffix(".flags").write_text(json.dumps(sys.argv[1:]))
os.execv(os.environ["STUDY_CLANG"], [os.environ["STUDY_CLANG"], *sys.argv[1:]])
""", encoding="utf-8")
    tool.chmod(0o755)
    return tool


def inspect_llvm(folder: Path, version: str, env: dict) -> dict:
    """Record bodies before inlining and calls in optimized, pre-link LLVM."""
    emitted = []
    bodies = {}
    optimized = []
    opts = set()
    for file in sorted(folder.glob("*.ll")):
        text = file.read_text(encoding="utf-8")
        pattern = r"(?ms)^define [^\n]*@(aic_fn_\w+)\([^\n]*\n(.*?)^}"
        prefix = tuple("aic_fn_" + name + "_" for name in FALLBACK) if version == "fallback" else "aic_fn_test__"
        for symbol, body in re.findall(pattern, text):
            if symbol.startswith(prefix):
                emitted.append(symbol)
                # Numeric suffixes on generated helpers can move between builds.
                calls = re.findall(r"\b(?:call|invoke)\b[^@\n]*@(aic_(?:rt|mem)_\w+)\(", body)
                bodies[symbol] = [re.sub(r"_\d+$", "", call) for call in calls]
        flags = json.loads(file.with_suffix(".flags").read_text())
        settings = [x for x in flags if re.fullmatch(r"-O[123sz]|-flto(?:=\w+)?|-fexceptions", x)]
        opts.update(settings)
        ir = checked([env["STUDY_CLANG"], "-S", "-emit-llvm", *settings, file, "-o", "-"], env)
        file.with_suffix(".optimized").write_bytes(ir)
        optimized.extend(re.findall(rb"\b(?:call|invoke)\b[^@\n]*@(aic_rt_\w+)\(", ir))
    expected = []
    for name in FALLBACK if version == "fallback" else GENERICS:
        text = name + ("_text" if version == "split" and name in SPLIT else "")
        expected.append("aic_fn_" + text.replace("_", "__") + "_SString")
        if version != "alone":
            expected.append("aic_fn_" + name.replace("_", "__") + "_SPacket")
    require(sorted(emitted) == sorted(expected), f"{version}: emitted {emitted}, expected {expected}")
    return {
        "definitions": sorted(emitted),
        "body_calls": bodies,
        "flags": sorted(opts),
        "input_sha256": {file.name: digest(file) for file in sorted(folder.glob("*.ll"))},
        "static_retain_calls": sum(b"retain" in call for call in optimized),
        "static_release_calls": sum(b"release" in call for call in optimized),
    }


def inspect_report(report: dict, version: str) -> dict:
    require(report["ok"] and not report["diagnostics"], f"{version}: unexpected diagnostic")
    functions = {}
    for f in report["programs"][0]["functions"]:
        name = f["key"].split("::")[-1]
        if name.startswith("test_") or name.partition("[")[0] in FALLBACK:
            functions[name] = {k: f[k] for k in ("parameters", "possible", "unknown", "share_count")}
    if version == "fallback":
        require(not report["complete"], "foreign call reported as fully known")
        for kind in ("String", "Packet"):
            for name in FALLBACK:
                require(f"{name}[{kind}]" in functions, f"no report for {name}[{kind}]")
            require("extern" in functions[f"foreign[{kind}]"]["unknown"], "missing foreign call")
        return functions
    for name in GENERICS:
        text = name + ("_text" if version == "split" and name in SPLIT else "")
        require(text + "[String]" in functions, f"{version}: no String report for {text}")
        if version != "alone":
            require(name + "[Packet]" in functions, f"{version}: no Packet report for {name}")
    for kind in ("String", "Packet") if version != "alone" else ("String",):
        opaque = functions[f"test_opaque[{kind}]"]
        require("retain" in opaque["possible"], f"{version}: opaque {kind} argument lost its share")
    return functions


def expected(mode: str, long: bool = False) -> bytes:
    if mode == "fallback":
        return b"7\n7\n42\n"
    if mode == "sender":
        return b"1\n"
    return b"1000009\n" if long else b"1009\n"


def verify_run(binary: Path, mode: str, env: dict, source_file: Path) -> None:
    cmd = [binary] if mode == "fallback" else [binary, mode]
    done = subprocess.run(cmd, env=env, capture_output=True, timeout=120)
    errors = b""
    if mode == "panic":
        # Both callbacks fail at this line, once for Packet and once for String.
        lines = source_file.read_text().splitlines()
        line = lines.index("    small[s.len()] == 0") + 1
        errors = (f"Liyana panic at predicate.liy:{line}:5: "
                  "index_out_of_bounds{op:index}: index is out of bounds\n").encode() * 2
    require((done.returncode, done.stdout, done.stderr) == (0, expected(mode), errors),
            f"{binary} {mode}: {done.returncode} {done.stdout!r} {done.stderr!r}")


def counts_of(report: dict) -> dict:
    require(report["complete"] and not report["overflowed"], "incomplete memory count")
    require(not report["build"]["count_every_copy"], "copy elision was disabled")
    # Unwinding has its own disjoint counters. Include every block released there.
    count = report["counts"]
    unwind = report["counts_while_unwinding"]

    def total(key, field):
        return count[key][field] + unwind[key][field]

    blocks = total("allocate", "count") - total("bookkeeping", "count")
    require(blocks + total("reallocate", "count") == total("free", "count"), "unbalanced blocks")
    return {
        "local_retains": total("retain", "local"),
        "local_releases": total("release", "local"),
        "owner_retains": total("retain", "owner"),
        "owner_releases": total("release", "owner"),
        "atomic_retains": total("retain", "atomic"),
        "atomic_releases": total("release", "atomic"),
        "checks": total("check_unique", "count"),
        "unique": total("check_unique", "unique"),
        "unwind_releases": unwind["release"]["local"],
        "blocks": blocks,
    }


def check_guard(image: bytes, guard: str | None = None) -> None:
    # Look for the diagnostic or initialization symbol in the actual binary.
    found = [name for name, (_, marker) in GUARDS.items() if marker in image]
    require(found == ([guard] if guard else []), f"expected guard {guard}, found {found}")


def program(compiler: Path, folder: Path, version: str, env: dict, guards: list[str]) -> dict:
    folder.mkdir()
    if version == "fallback":
        path = folder / "fallback.liy"
        shutil.copyfile(HERE / path.name, path)
        modes = ("fallback",)
    else:
        path = folder / "predicate.liy"
        path.write_text(source("mixed" if version == "candidate" else version), encoding="utf-8")
        modes = MODES
    env = dict(env, LIYANA_BUILD_CACHE=str(folder / "cache"))
    report = checked([compiler, "check", path, "--report-ownership=full", "--json"], env)
    (folder / "ownership.json").write_bytes(report)
    summary = {"source": digest(path), "compiler": digest(compiler)}
    summary["reports"] = inspect_report(json.loads(report), version)
    summary["report_sha256"] = hashlib.sha256(report).hexdigest()

    def build(name, options, **settings):
        exe = folder / name
        checked([compiler, "build", path, *options, "-o", exe], env | settings)
        return exe

    ir = folder / "ir"
    ir.mkdir()
    release = build("release", ["--release"], STUDY_IR=str(ir), LIYANA_CLANG=str(capture(folder)))
    check_guard(release.read_bytes())
    summary["llvm"] = inspect_llvm(ir, version, env)
    summary["text_bytes"] = text_size(release, env)
    summary["executable_bytes"] = release.stat().st_size
    summary["executable"] = digest(release)
    counted = build("counted", ["-O", "2", "--count-memory"])
    summary["counts"] = {}
    for mode in modes:
        verify_run(release, mode, env, path)
        output = folder / f"{mode}.json"
        verify_run(counted, mode, env | {"LIYANA_COUNT_MEMORY_OUTPUT": str(output)}, path)
        summary["counts"][mode] = counts_of(json.loads(output.read_bytes()))
    for guard in guards:
        flag, _ = GUARDS[guard]
        binary = build(guard, ["-O", "1"], **{flag: "1"})
        check_guard(binary.read_bytes(), guard)
        for mode in modes:
            verify_run(binary, mode, env, path)
        print(version, guard, len(modes), "passed", flush=True)
    summary["guards"] = guards
    write_json(folder / "summary.json", summary)
    return summary


def timed(exe: Path, mode: str, env: dict) -> dict:
    start = time.perf_counter_ns()
    with subprocess.Popen([exe, mode, "long"], env=env,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
        # Each generated program prints at most one integer and no error output.
        _, status, use = os.wait4(proc.pid, 0)
        elapsed = time.perf_counter_ns() - start
        proc.returncode = os.waitstatus_to_exitcode(status)
        stdout, stderr = proc.communicate()
    require(proc.returncode == 0 and stdout == expected(mode, True) and not stderr,
            f"timed {exe} {mode}: {proc.returncode} {stdout!r} {stderr!r}")
    return {"cpu_ms": (use.ru_utime + use.ru_stime) * 1000, "wall_ms": elapsed / 1e6}


def compare(summaries: dict) -> dict:
    baseline = summaries["mixed"]
    budget = min(MAX_EXTRA_BYTES, baseline["text_bytes"] * MAX_EXTRA_PERCENT // 100)
    results = {}
    for version, found in summaries.items():
        if version == "mixed":
            continue
        if version in ("split", "candidate"):
            delta = found["text_bytes"] - baseline["text_bytes"]
            results[version] = {"growth": delta, "budget": budget, "within_budget": delta <= budget}
        if version == "candidate":
            require(found["source"] == baseline["source"], "candidate source mismatch")
            require(found["report_sha256"] == baseline["report_sha256"],
                    "candidate changed conservative reports")
        if version != "alone":
            for symbol, calls in baseline["llvm"]["body_calls"].items():
                if symbol.endswith("_SPacket"):
                    require(found["llvm"]["body_calls"][symbol] == calls, f"{version}: changed {symbol}")
        for mode in ("alias", "value", "direct", "opaque", "sender"):
            require(found["counts"][mode] == baseline["counts"][mode], f"{version}: changed {mode}")
        for mode in MODES:
            ref = baseline["counts"][mode]
            now = found["counts"][mode]
            for key in ("owner_retains", "owner_releases", "atomic_retains", "atomic_releases", "blocks"):
                require(now[key] == ref[key], f"{version}: {mode} changed {key}")
            require(now["local_retains"] - ref["local_retains"] == now["local_releases"] - ref["local_releases"],
                    f"{version}: {mode} unpaired retain/release change")
    return results


def compare_fallback(control: dict, trial: dict) -> None:
    for key in ("source", "report_sha256", "counts", "llvm"):
        require(control[key] == trial[key], f"candidate changed fallback {key}")


def main():
    options = argparse.ArgumentParser(description=__doc__)
    options.add_argument("compiler", type=Path)
    options.add_argument("results", type=Path)
    options.add_argument("--candidate", type=Path, help="also run the unchanged mixed source on this compiler")
    options.add_argument("--runs", type=int, default=11)
    options.add_argument("--guards", nargs="*", choices=tuple(GUARDS), default=["leaks"])
    args = options.parse_args()
    require(args.runs >= 3, "use at least three rounds")
    out = args.results.resolve()
    out.mkdir(parents=True)
    compiler = args.compiler.resolve()
    compilers = {name: compiler for name in VERSIONS}
    if args.candidate:
        compilers["candidate"] = args.candidate.resolve()
    clang = shutil.which(os.environ.get("LIYANA_CLANG", "clang"))
    require(clang is not None, "clang not found")
    env = dict(os.environ, STUDY_CLANG=clang)
    env.setdefault("LIYANA_STD_ROOT", str(HERE.parents[2] / "std"))
    for key in ("LIYANA_COUNT_MEMORY_OUTPUT", "LIYANA_CHECK_LEAKS", "LIYANA_ASAN", "LIYANA_TSAN", "LIYANA_CHECK_PROOFS"):
        env.pop(key, None)
    summaries = {}
    for version, binary in compilers.items():
        print("building", version, flush=True)
        summaries[version] = program(binary, out / version, version, env, args.guards)
    write_json(out / "budget.json", compare(summaries))
    print("checking fallback cases", flush=True)
    control = program(compiler, out / "fallback", "fallback", env, args.guards)
    if args.candidate:
        trial = program(compilers["candidate"], out / "fallback_trial", "fallback", env, args.guards)
        compare_fallback(control, trial)
    print("timing", args.runs, "paired rounds", flush=True)
    with (out / "times.jsonl").open("w", encoding="utf-8") as times:
        for rep in range(args.runs + 1):
            order = list(ORDINARY)
            random.Random(741 + rep).shuffle(order)
            for mode in order:
                for version in list(compilers)[::1 if rep % 2 else -1]:
                    sample = timed(out / version / "release", mode, env)
                    print(json.dumps(dict(sample, version=version, mode=mode, round=rep)),
                          file=times, flush=True)
            print("warm-up" if not rep else f"round {rep}", flush=True)
    samples = [json.loads(x) for x in (out / "times.jsonl").read_text().splitlines()]
    for mode in ORDINARY:
        for version in compilers:
            times = [s["cpu_ms"] for s in samples if s["round"] and s["mode"] == mode
                     and s["version"] == version]
            q1, median, q3 = statistics.quantiles(times, n=4, method="inclusive")
            counts = summaries[version]["counts"][mode]
            print(f"{mode:8} {version:10} {counts['local_retains']:5} retains, "
                  f"{counts['checks']:5} checks, CPU ms {median:.3f} [{q1:.3f}, {q3:.3f}]")


if __name__ == "__main__":
    main()
