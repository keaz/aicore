"""Compare the LLVM reader with the experimental recorder. See README.md."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile
import time

from overlay import build

HERE = Path(__file__).resolve().parent
SMALL = "benchmarks/speed/orders.aic"
LARGE = "compiler/liyanac/tools/liyanac"
CORE = (
    "generic_impls", "closure_fn_values", "closure_capture_by_value",
    "async_ping", "async_trait_methods", "dyn_trait_objects",
    "drop_single_owner", "drop_on_panic", "extern_effects",
    "cost_promises", "cost_promises_invalid",
)


def invoke(tool, repo, input_file, profile, mode, *, counts=False, phases=False):
    """Run one cold process. No work counters or timers in the endpoint samples."""
    env = dict(os.environ, LIYANA_COST_PROBE=mode, LIYANA_STD_ROOT=str(repo / "std"))
    for key, enabled in [("LIYANA_COST_COUNTS", counts), ("LIYANA_COST_PHASES", phases)]:
        if enabled:
            env[key] = "1"
        else:
            env.pop(key, None)
    env.pop("LIYANA_CHECK_PROOFS", None)
    args = [tool, "check", input_file, "--report-ownership=full", "--profile", profile, "--json"]
    with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as errors:
        start = time.perf_counter_ns()
        child = subprocess.Popen(args, stdout=output, stderr=errors, cwd=repo, env=env)
        _, status, usage = os.wait4(child.pid, 0)
        stop = time.perf_counter_ns()
        child.returncode = os.waitstatus_to_exitcode(status)
        output.seek(0)
        data = output.read()
        errors.seek(0)
        stderr = errors.read()
    name = Path(input_file).name
    by_kind = {"time": {}, "bytes": {}, "facts": {}}
    err = []
    parity = []
    for line in stderr.splitlines(keepends=True):
        if line.startswith(b"PROBE parity "):
            parity.append(line.split()[-1].decode())
        elif line.startswith(b"PROBE "):
            _, kind, key, n = line.decode().split()
            group = by_kind[kind]
            group[key] = group.get(key, 0) + int(n)
        else:
            err.append(line)
    if not data:
        raise ValueError((name, child.returncode, stderr[-1200:]))
    report = json.loads(data)
    failures = {d["code"] for d in report["diagnostics"] if d["severity"] == "error"}
    expected = {
        "promise.aic": {"E1382"},
        "cost_promises_invalid.aic": {"E1383", "E1384"},
        "panic.aic": {"E1390"},
    }
    if failures != expected.get(name, set()) or child.returncode != int(bool(failures)):
        raise ValueError((name, failures, child.returncode, report["diagnostics"][:2]))
    if report["profile"] != profile or report["form"] != "full" or report["ok"] == bool(failures):
        raise ValueError((name, "wrong report"))
    if name == "foreign.aic":
        reasons = {f["key"]: set(f["unknown"]) for p in report["programs"] for f in p["functions"]}
        if report["complete"] or reasons != {"main": {"extern"}, "defer": {"function_value"}}:
            raise ValueError(("lost opaque call reasons", reasons))
    stats = {
        "cpu_ms": (usage.ru_stime + usage.ru_utime) * 1000,
        "wall_ms": (stop - start) / 1e6,
        "rss_mib": usage.ru_maxrss / (1048576 if sys.platform == "darwin" else 1024),
        "mode": mode, "input": name, "profile": profile, "parity": parity,
        "sha256": hashlib.sha256(data).hexdigest(), "complete": report["complete"],
        "exit": child.returncode, "diagnostics": sorted(failures), **by_kind,
    }
    return (data, b"".join(err), child.returncode), stats


def compare(tool, repo, reference, input_file, profile, result):
    name = Path(input_file).name
    def one(mode, **flags):
        output, sample = invoke(tool, repo, input_file, profile, mode, **flags)
        result["verification"].append(sample)
        return output, sample

    original, _ = one("reader", counts=True)
    if reference:
        pristine, _ = invoke(reference, repo, input_file, profile, "off")
        if pristine != original:
            raise ValueError((name, "the overlay changed the original reader"))
    checked, dual = one("compare", counts=True)
    if checked != original or not dual["parity"]:
        raise ValueError((name, "no verified module or fallback changed the answer"))
    if any(it != "same" for it in dual["parity"]):
        result["differences"].append((name, profile))
        return None
    facts = dual["facts"]
    if not facts["functions"] or not facts["blocks"]:
        raise ValueError((name, "no recorded functions"))
    if name == "drop_single_owner.aic" and not facts["deferred"]:
        raise ValueError("deferred cleanup was not exercised")
    if name == "dyn_trait_objects.aic" and not facts["indirect"]:
        raise ValueError("dynamic call was not exercised")
    if name == "proofs.aic" and not (dual["complete"] and facts["mapped"] and facts["edges"]
                                     and facts["proofs"] and len(dual["parity"]) >= 2):
        raise ValueError(("expected both lowerings and an actual proved call", dual))
    recorded, measurement = one("trial", counts=True)
    if measurement["facts"] != facts:
        raise ValueError((name, "the timed path did not collect the same facts"))
    if recorded != original:
        raise ValueError((name, "changed report, diagnostics or exit status"))
    if name in ("promise.aic", "proofs.aic"):
        fallback, mismatch = one("mismatch")
        if fallback != original or mismatch["parity"] != ["fallback"] * len(dual["parity"]):
            raise ValueError("injected disagreement did not select the original reader")
    return original


def measure(tool, repo, path, profile, expected, rounds, result):
    # A warmup pair precedes both series. The standalone phase series never
    # contributes to the end-to-end, uninstrumented samples.
    for series in ["pairs", "phases"]:
        for i in range(rounds + 1):
            order = ("reader", "trial") if i % 2 else ("trial", "reader")
            for mode in order:
                seen, row = invoke(tool, repo, path, profile, mode, phases=series == "phases")
                if seen != expected:
                    raise ValueError((path, profile, mode, "nonrepeatable output"))
                if i:
                    row["pair"] = i
                    result[series].append(row)


def summarize(samples):
    for path in sorted({row["input"] for row in samples}):
        for mode in ["reader", "trial"]:
            rows = [r for r in samples if r["mode"] == mode and r["input"] == path]
            print(path, mode, len(rows), end="")
            for key in ["cpu_ms", "wall_ms", "rss_mib"]:
                a = [r[key] for r in rows]
                print(f"  {key} {statistics.median(a):.3f} ({min(a):.3f}–{max(a):.3f})", end="")
            print(flush=True)


def run(args, tool):
    repo = args.repo.resolve()
    result = {"verification": [], "differences": [], "pairs": [], "phases": []}
    if (repo / ".git").exists():
        result["revision"] = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip()
    programs = [f"examples/core/{name}.aic" for name in CORE]
    programs.extend(HERE / name for name in ("foreign.aic", "promise.aic", "panic.aic", "proofs.aic"))
    programs.append(SMALL)
    if args.large:
        programs.append(LARGE)
    expected = {}
    for path in programs:
        for profile in ["program", "library"]:
            data = compare(tool, repo, args.reference, path, profile, result)
            if profile == "program" and path in (SMALL, LARGE):
                expected[path] = data
        print(Path(path).name, "checked both profiles", flush=True)
        args.output.write_text(json.dumps(result, indent=2) + "\n")
    if result["differences"]:
        raise SystemExit(f"Reader retained on disagreement: {result['differences']}")
    if args.runs > 0:
        for path, original in expected.items():
            measure(tool, repo, path, "program", original, args.runs, result)
            args.output.write_text(json.dumps(result, indent=2) + "\n")
        summarize(result["pairs"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, default=HERE.parents[2])
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--reference", type=Path, help="unmodified aic for the same source tree")
    parser.add_argument("--trial", type=Path, help="reuse a previously built experiment")
    parser.add_argument("--runs", type=int, default=5, help="pairs after warmup, 0 for verification only")
    parser.add_argument("--large", action="store_true")
    args = parser.parse_args()
    if not hasattr(os, "wait4"):
        parser.error("this benchmark needs macOS or Linux")
    if args.runs < 0:
        parser.error("--runs cannot be negative")
    if args.reference:
        args.reference = args.reference.resolve()
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="aic-cost-emission-") as temp:
        folder = Path(temp)
        os.environ["LIYANA_HOME"] = str(folder / "home")
        tool = args.trial.resolve() if args.trial else build(args.repo.resolve(), folder / "compiler", folder / "target")
        run(args, tool)


if __name__ == "__main__":
    main()
