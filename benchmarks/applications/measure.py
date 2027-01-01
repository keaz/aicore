#!/usr/bin/env python3
"""Opt-in application measurements. Requires Python 3 and the matching release liyana."""
from __future__ import annotations

import argparse
import ast
import csv
import hashlib
import json
import os
import platform
import statistics
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
LABELS = "packed_labels"
JSON = "typed_roundtrip"
FILL = "reserved_fill"
STUDIES = (LABELS, JSON, FILL)
VECTORS = ("preone", "pretwo", "one", "two")
METHODS = ("block", "eight")
OPT = ("--release",)
COUNT = ("-O", "2", "--count-memory")
CONTROL = ROOT / "benchmarks/comparison/programs"
# The checked-in runs are from this version of the file. It differs in names only: `aic`, `.aic`.
FORMER_HARNESS = "9244248b873f58cbb6b437d98e191b15667e6a0ac2dc5931fd97295153e16e75"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def save(path, value):
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def environment():
    # Keep sanitizer, proof, allocator and count settings out of measurements.
    env = {k: v for k, v in os.environ.items() if not k.startswith(("LIYANA_", "AIC_"))}
    return dict(env, LIYANA_STD_ROOT=str(ROOT / "std"))


def replace_one(source, original, replacement):
    require(source.count(original) == 1, f"Recheck fixture around {original!r}")
    return source.replace(original, replacement)


def vector_source(case, method, verify=False):
    """Keep the original reservation, snapshot, edit and observation verbatim."""
    require(case in VECTORS and method in ("push", *METHODS), (case, method))
    source = (CONTROL / f"{case}.liy").read_text()
    if method != "push":
        app = (HERE / FILL / "workload.liy.in").read_text()
        functions = app[app.index("fn element("):app.index("fn matches(")]
        source = replace_one(source, "fn main()", functions + "fn main()")
        loop = "    for i in 0..4000000 {\n        items = vec.push(items, i);\n    };"
        source = replace_one(source, loop, f'    items = fill(items, 4000000, false, "{method}");')
    if verify:
        before = """    if items.len != 4000000 { return 1; };
    for i in 0..items.len { if items[i] != i { return 2; }; };
"""
        source = replace_one(source, "    let kept =", before + "    let kept =")
        after = """    if items.len != 4000000 || items[0] != 123 { return 3; };
    for i in 1..items.len { if items[i] != i { return 4; }; };
"""
        if case.endswith("two"):
            after += """    if kept.len != items.len { return 5; };
    for i in 0..kept.len { if kept[i] != i { return 6; }; };
"""
        else:
            after += "    if kept != 0 { return 7; };\n"
        source = replace_one(source, "    println_int(", after + "    println_int(")
    return source


class Builds:
    def __init__(self, liyana, folder):
        self.compiler = liyana.resolve(strict=True)
        self.folder = folder.resolve()
        self.folder.mkdir(parents=True, exist_ok=False)
        self.env = dict(environment(), LIYANA_BUILD_CACHE=str(self.folder / "cache"))
        self.inputs = {}

    def add(self, name, source, instrument=True):
        if isinstance(source, str):
            path = self.folder / (name + ".liy")
            path.write_text(source, encoding="utf-8")
        else:
            path = source
        if name in STUDIES:
            for action in (("fmt", "--check"), ("check",)):
                subprocess.run([self.compiler, *action, path], check=True, cwd=ROOT, env=self.env)
        self.inputs[name] = digest(path)
        for suffix, flags in (("", OPT), ("-count", COUNT)):
            if suffix and not instrument:
                continue
            subprocess.run(
                [self.compiler, "build", *flags, path, "-o", self.folder / (name + suffix)],
                check=True, env=self.env, stdout=subprocess.DEVNULL, cwd=ROOT,
            )
        print("Built", name, flush=True)

    def build(self, study):
        self.add(study, (HERE / study / "workload.liy.in").read_text(encoding="utf-8"))
        if study == JSON:
            self.add("original-json", ROOT / "benchmarks/speed/json.liy")
        if study == FILL:
            for case in VECTORS:
                self.add(case, CONTROL / f"{case}.liy")
                for method in METHODS:
                    self.add(case + "-" + method, vector_source(case, method))
                for method in ("push", *METHODS):
                    self.add(f"verify-{case}-{method}", vector_source(case, method, True), False)

    def check(self, program, *args, expected=None, status=0):
        p = subprocess.run(
            [self.folder / program, *map(str, args)], env=self.env, capture_output=True,
            cwd=self.folder, text=True, timeout=120,
        )
        require(p.returncode == status and not p.stderr, (program, args, p.returncode, p.stderr[:500]))
        if expected is not None:
            require(p.stdout == str(expected) + "\n", (program, args, p.stdout[:100], expected))
        return p.stdout


def wire(n):
    records = [
        dict(id=i, name=f"name {i}", price=1.5, tags=["a", "bb", "ccc"])
        for i in range(n)
    ]
    return json.dumps(records, separators=(",", ":"), sort_keys=True)


def label_sum(kind, n, random=False):
    source = (HERE / LABELS / "workload.liy.in").read_text()
    table = source.split("fn paths()", 1)[1].split("{", 1)[1].split("}", 1)[0]
    paths = ast.literal_eval(table.strip())
    # The labels have the names of the measured run: four of these files ended in `.aic` then.
    files = [ROOT / p.replace(".aic", ".liy") for p in paths]
    require(len(paths) == 16 and all(p.is_file() for p in files), "source locations")
    state, total = 31, 0
    for i in range(n):
        if random:
            state = state * 48271 % 2147483647
            i = state % n
        label = f"item-{i}" if kind == "short" else f"{paths[i % 16]}:{1 + i // 16 % 40}"
        total += len(label.encode())
    return total


def edited(n, pattern):
    if not n:
        return 0

    def element(i):
        return i if pattern == "sequence" else (i * 48271 + 13) % 1000003 - 500001

    return element(0) + 123 + (element(n - 1) if n > 1 else 123)


def verify(app, study):
    """Costly, independent verification, deliberately outside the measured processes."""
    if study == LABELS:
        for kind in ("short", "mixed"):
            for n in (0, 1, 511, 512, 513, 500000):
                expected = label_sum(kind, n)
                app.check(LABELS, "packed", kind, "verify", n, expected=expected)
        require(label_sum("short", 500000) == 5388890, "short labels")
        app.check(LABELS, "packed", "mixed", "store", "-1", status=2)
        app.check(LABELS, "packed", "short", "unknown", status=2)
    elif study == JSON:
        app.check("original-json", expected=60000)
        for n in (20, 200, 2000):
            rounds = 60000 // n
            for mode in ("control", "marker", "reuse"):
                app.check(JSON, "verify", mode, n, rounds)
                app.check(JSON, "wire", mode, n, expected=wire(n))
                app.check(JSON, "roundtrip", mode, n, rounds, expected=60000)
        app.check(JSON, "roundtrip", "invalid", status=2)
        app.check(JSON, "decode", "marker", 0, status=2)
    else:
        require(study == FILL, study)
        sizes = {0, 1, 2, 4000000}
        for limit in (4, 8, 16, 512, 1024, 65536):
            sizes.update([limit - 1, limit, limit + 1])
        for case in VECTORS:
            app.check(case, expected=4000122)
            for method in ("push", *METHODS):
                app.check(f"verify-{case}-{method}", expected=4000122)
                for pattern in ("sequence", "scattered"):
                    for n in sorted(sizes):
                        app.check(FILL, method, case, n, pattern, "verify", expected=edited(n, pattern))
        app.check(FILL, "block", "one", -1, status=2)
        app.check(FILL, "bad", status=2)
        for n in (0, 1, 513, 4000000):
            capacity = int(app.check(FILL, "push", "preone", n, "sequence", "reserve"))
            require(capacity >= n, ("insufficient capacity", n, capacity))
    print("Verified", study, flush=True)


@dataclass(frozen=True)
class Job:
    program: str
    args: tuple = ()

    def command(self, folder, count=False):
        name = self.program + ("-count" if count else "")
        return [str(folder / name), *map(str, self.args)]


@dataclass(frozen=True)
class Pair:
    name: str
    a: Job
    b: Job
    expected: int
    phases: tuple = ()


def cases(study):
    if study == LABELS:
        for kind in ("short", "mixed"):
            for action in ("store", "scan", "random"):
                args = (kind, action, 500000)
                yield Pair(
                    f"{kind}-{action}",
                    Job(LABELS, ("ordinary", *args)), Job(LABELS, ("packed", *args)),
                    label_sum(kind, 500000, action == "random"), ("build_ms", "read_ms"),
                )
    elif study == JSON:
        # The encoding and parsing legs have the same byte count. Comparing
        # those times locates work, not a speedup between two implementations.
        yield Pair("encode-parse", Job(JSON, ("encode",)), Job(JSON, ("parse",)), len(wire(200)) * 300)
        for mode in ("marker", "reuse"):
            yield Pair("decode-" + mode, Job(JSON, ("decode", "control")), Job(JSON, ("decode", mode)), 60000)
            for n in (20, 200, 2000):
                args = (n, 60000 // n)
                a = Job("original-json") if n == 200 else Job(JSON, ("roundtrip", "control", *args))
                yield Pair(f"roundtrip-{n}-{mode}", a, Job(JSON, ("roundtrip", mode, *args)), 60000)
        yield Pair("harness", Job("original-json"), Job(JSON, ("roundtrip", "control")), 60000)
    elif study == FILL:
        for case in VECTORS:
            for method in METHODS:
                yield Pair(f"{case}-{method}", Job(case), Job(case + "-" + method), 4000122)
        for method in METHODS:
            fill_args = ("preone", 4000000, "sequence", "fill")
            yield Pair(f"fill-{method}", Job(FILL, ("push", *fill_args)), Job(FILL, (method, *fill_args)), 7999999)
            for case in ("preone", "pretwo"):
                args = (case, 4000000, "sequence", "phases")
                yield Pair(
                    f"phases-{case}-{method}", Job(FILL, ("push", *args)), Job(FILL, (method, *args)),
                    16 * 4000122, ("reserve_ms", "fill_ms", "write_ms"),
                )
            for n in (65535, 65536, 65537, 4000000):
                args = ("preone", n, "scattered", "edit")
                yield Pair(
                    f"scattered-{n}-{method}", Job(FILL, ("push", *args)),
                    Job(FILL, (method, *args)), edited(n, "scattered"),
                )
    else:
        raise ValueError(study)


METRICS = ("user_us", "kernel_us", "elapsed_us", "peak_bytes")
PHASES = ("build_ms", "read_ms", "reserve_ms", "fill_ms", "write_ms")
FIELDS = ("case", "pair", "position", "side", "checksum", *METRICS, *PHASES)


def parse_output(case, output):
    numbers = [int(x) for x in output.splitlines()]
    require(len(numbers) == 1 + len(case.phases), (case.name, output))
    require(numbers[0] == case.expected, (case.name, numbers[0], case.expected))
    require(all(v >= 0 for v in numbers[1:]), (case.name, numbers))
    return dict(zip(("checksum", *case.phases), numbers, strict=True))


def sample(folder, env, case, job):
    """One native child. wait4 attributes CPU and high water to this child alone."""
    cmd = job.command(folder)
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as errors:
        actions = [(os.POSIX_SPAWN_DUP2, f.fileno(), fd) for f, fd in ((out, 1), (errors, 2))]
        start = time.perf_counter_ns()
        pid = os.posix_spawn(cmd[0], cmd, env, file_actions=actions)
        _, status, usage = os.wait4(pid, 0)
        wall = (time.perf_counter_ns() - start) / 1000
        errors.seek(0)
        out.seek(0)
        err = errors.read()
        require(status == 0 and not err, (cmd, status, err[:500]))
        row = parse_output(case, out.read())
    rss = usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024)
    require(rss > 0, "missing peak RSS")
    row.update(user_us=round(usage.ru_utime * 1e6), kernel_us=round(usage.ru_stime * 1e6),
               elapsed_us=round(wall), peak_bytes=rss)
    return row


def memory(folder, env, case, job):
    dest = folder / "memory.json"
    dest.unlink(missing_ok=True)
    p = subprocess.run(
        job.command(folder, count=True), env=dict(env, LIYANA_COUNT_MEMORY_OUTPUT=str(dest)),
        capture_output=True, timeout=180, check=True,
    )
    require(not p.stderr, p.stderr[:500])
    parse_output(case, p.stdout)
    info = json.loads(dest.read_bytes())
    require(info["kind"] == "aicore_memory_counts" and info["complete"] and not info["overflowed"]
            and not info["incomplete_reasons"] and info["build"]["opt_level"] == "O2", case.name)
    c = info["counts"]
    return dict(
        allocations=c["allocate"]["count"], bytes_allocated=c["allocate"]["bytes"],
        reallocations=c["reallocate"]["count"], bytes_reallocated=c["reallocate"]["bytes"],
        copies=c["copy"]["count"], bytes_copied=c["copy"]["bytes"],
        detaches=c["detach"]["count"], uniqueness_checks=c["check_unique"]["count"],
    )


def ordered(pair):
    return "ab" if pair % 2 else "ba"


def inventory(app):
    result = {}
    for kind in ("short", "mixed"):
        output = app.check(LABELS, "packed", kind, "inventory", 500000)
        keys = ("payload", "strings", "string_capacity", "pages", "page_capacity", "ends", "end_capacity")
        result[kind] = dict(zip(keys, map(int, output.splitlines()), strict=True))
    return result


def measure(app, study, pairs):
    require(pairs >= 12 and pairs % 2 == 0, "use an even number of at least 12 pairs")
    folder = app.folder / "results" / study
    folder.mkdir(parents=True, exist_ok=False)
    inputs = list(cases(study))
    env = environment()
    initial = os.getloadavg()
    with (folder / "pairs.csv").open("w", newline="") as f:
        out = csv.DictWriter(f, fieldnames=FIELDS, lineterminator="\n")
        out.writeheader()
        for case in inputs:
            for job in (case.a, case.b):
                sample(app.folder, env, case, job)
            for pair in range(1, pairs + 1):
                for position, side in enumerate(ordered(pair), 1):
                    row = sample(app.folder, env, case, getattr(case, side))
                    out.writerow(dict(row, case=case.name, pair=pair, position=position, side=side))
            f.flush()
            print(study, case.name, pairs, "pairs", flush=True)
    final = os.getloadavg()
    counts = []
    for case in inputs:
        for side in "ab":
            job = getattr(case, side)
            values = memory(app.folder, env, case, job)
            counts.append(dict(case=case.name, side=side, program=job.program,
                               arguments=" ".join(map(str, job.args)), **values))
    with (folder / "counts.csv").open("w", newline="") as f:
        out = csv.DictWriter(f, fieldnames=counts[0].keys(), lineterminator="\n")
        out.writeheader()
        out.writerows(counts)
    programs = {job.program for case in inputs for job in (case.a, case.b)}
    save(folder / "run.json", dict(
        base=subprocess.check_output(["git", "rev-parse", "HEAD"], text=True, cwd=ROOT).strip(),
        storage=inventory(app) if study == LABELS else {},
        liyana_sha256=digest(app.compiler), host=platform.system(), machine=platform.machine(),
        release=platform.release(), python=platform.python_version(), pairs=pairs,
        flags=list(OPT), count_flags=list(COUNT), load_before=initial, load_after=final,
        sources={name: app.inputs[name] for name in sorted(programs)},
        harness_sha256=digest(Path(__file__)),
    ))
    return folder


def read_csv(folder, name):
    with (folder / name).open(newline="") as f:
        return list(csv.DictReader(f))


def audit(study, folder):
    """Recompute medians and reject incomplete, unordered or stale evidence."""
    info = json.loads((folder / "run.json").read_bytes())
    pairs = info["pairs"]
    require(pairs >= 12 and pairs % 2 == 0, "incomplete alternating pairs")
    require(info["flags"] == list(OPT) and info["count_flags"] == list(COUNT), "build flags")
    require(info["harness_sha256"] in (digest(Path(__file__)), FORMER_HARNESS),
            "measurement code changed")
    require(info["sources"][study] == digest(HERE / study / "workload.liy.in"), study)
    if study == LABELS:
        for kind in ("short", "mixed"):
            storage = info["storage"][kind]
            require(storage["payload"] == label_sum(kind, 500000), "byte totals")
            require(storage["strings"] == storage["ends"] == 500000 and storage["pages"] == 977,
                    "retained labels")
            for name in ("string", "page", "end"):
                require(storage[name + "_capacity"] >= storage[name + "s"], name)
    if study == JSON:
        require(info["sources"]["original-json"] == digest(ROOT / "benchmarks/speed/json.liy"),
                "JSON fixture changed")
    if study == FILL:
        for name in VECTORS:
            require(info["sources"][name] == digest(CONTROL / f"{name}.liy"), name)
            for method in METHODS:
                generated = vector_source(name, method).encode()
                require(info["sources"][f"{name}-{method}"] == hashlib.sha256(generated).hexdigest(),
                        (name, method))
    raw = read_csv(folder, "pairs.csv")
    counted = read_csv(folder, "counts.csv")
    plan = list(cases(study))
    require(len(raw) == len(plan) * 2 * pairs and len(counted) == len(plan) * 2, "row count")
    rows = iter(raw)
    counters = iter(counted)
    summaries = {}
    for case in plan:
        samples = {"a": [], "b": []}
        for pair in range(1, pairs + 1):
            for pos, side in enumerate(ordered(pair), 1):
                row = next(rows)
                require((row["case"], int(row["pair"]), int(row["position"]), row["side"])
                        == (case.name, pair, pos, side), "pair order")
                require(int(row["checksum"]) == case.expected, case.name)
                require({k for k in PHASES if row[k]} == set(case.phases), "phase columns")
                values = {k: int(row[k]) for k in (*METRICS, *case.phases)}
                require(min(values.values()) >= 0 and values["peak_bytes"] > 0
                        and values["elapsed_us"] > 0, case.name)
                values["cpu_us"] = values["user_us"] + values["kernel_us"]
                samples[side].append(values)
        sides = []
        for side, points in samples.items():
            counts = next(counters)
            job = getattr(case, side)
            require(counts.pop("case") == case.name and counts.pop("side") == side
                    and counts.pop("program") == job.program
                    and counts.pop("arguments") == " ".join(map(str, job.args)), "count run")
            costs = {k: int(v) for k, v in counts.items()}
            require(min(costs.values()) >= 0, costs)
            if study == FILL:
                if job.program == FILL:
                    shared = job.args[1].endswith("two")
                    expected = 16 if shared and job.args[-1] == "phases" else int(shared)
                else:
                    expected = int(job.program.split("-")[0].endswith("two"))
                require(costs["detaches"] == expected, (case.name, side, "detach count", costs))
            if study == JSON and job.args[:2] in (("decode", "reuse"), ("roundtrip", "reuse")):
                require(costs["detaches"] == 0, (case.name, "shared output vector"))
            med = {k: statistics.median(p[k] for p in points) for k in points[0]}
            times = [p["cpu_us"] for p in points]
            sides.append(dict(med, **costs, low=min(times), high=max(times)))
        summaries[case.name] = sides
    return summaries


def table(study, folder):
    rows = audit(study, folder)
    info = json.loads((folder / "run.json").read_bytes())
    lines = [
        "# Paired measurements", "",
        f"Each row summarizes {info['pairs']} release samples. The first side in each pair alternates. "
        "Times are in milliseconds. CPU is the median of user plus kernel time for each process. "
        "The range shows the fastest and slowest CPU times. RSS is the median peak in MiB. "
        "Allocations and copy-on-write detaches come from separate counted runs.", "",
        "[Samples](pairs.csv) · [Programs, arguments and counts](counts.csv) · [Build details](run.json)", "",
        "| Case | Side | User | Kernel | CPU | Range | Elapsed | RSS | Allocations | Detaches |",
        "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for name, sides in rows.items():
        for side, m in zip("AB", sides):
            lines.append(
                f"| {name} | {side} | {m['user_us']/1000:.3f} | {m['kernel_us']/1000:.3f} | "
                f"{m['cpu_us']/1000:.3f} | {m['low']/1000:.3f}–{m['high']/1000:.3f} | "
                f"{m['elapsed_us']/1000:.3f} | {m['peak_bytes']/2**20:.3f} | "
                f"{m['allocations']:,} | {m['detaches']:,} |"
            )
    phases = [case for case in cases(study) if case.phases]
    if phases:
        titles = ("Build", "Read") if study == LABELS else ("Reserve", "Fill", "First write")
        cycles = 1 if study == LABELS else 16
        lines.extend([
            "", "## Time within a process", "",
            f"Each measurement sums {cycles} pass{'es' if cycles > 1 else ''} on a millisecond clock. "
            "The table shows the median divided by the pass count. A zero is below the clock’s resolution.", "",
            "| Case | Side | " + " | ".join(titles) + " |",
            "| --- | --- |" + " ---: |" * len(titles),
        ])
        for case in phases:
            for side, m in zip("AB", rows[case.name]):
                values = " | ".join(f"{m[k] / cycles:.3f}" for k in case.phases)
                lines.append(f"| {case.name} | {side} | {values} |")
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--liyana", "--aic", type=Path, help="release compiler built from this checkout")
    parser.add_argument("--out", type=Path, help="new directory for binaries, logs and results")
    parser.add_argument("--only", choices=STUDIES)
    parser.add_argument("--pairs", type=int, default=12)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--test-only", action="store_true", help="compile and verify without timing")
    mode.add_argument("--audit", action="store_true", help="verify the published tables offline")
    args = parser.parse_args()
    studies = (args.only,) if args.only else STUDIES
    if args.audit:
        for study in studies:
            folder = HERE / study
            expected = table(study, folder)
            require((folder / "RESULTS.md").read_text() == expected, f"{study} table is stale")
            print("Verified results for", study)
        return
    if not args.liyana or not args.out:
        parser.error("--liyana and --out are required to build the workloads")
    if args.pairs < 12 or args.pairs % 2:
        parser.error("use an even number of at least 12 pairs")
    if sys.platform not in ("darwin", "linux"):
        parser.error("process peak RSS is implemented for macOS and Linux")
    app = Builds(args.liyana, args.out)
    for study in studies:
        app.build(study)
        verify(app, study)
    if not args.test_only:
        for study in studies:
            folder = measure(app, study, args.pairs)
            (folder / "RESULTS.md").write_text(table(study, folder), encoding="utf-8")
            print("Results in", folder, flush=True)


if __name__ == "__main__":
    main()
