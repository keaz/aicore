"""Measure equal work at four widths. Timing never substitutes for correctness."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import statistics
import subprocess
import threading
import time

from shop import git_state, TEAM
from test_publication import Project
from test_validation import wait_result
from test_views import MATH, get, save
from test_proposals import propose
from test_reconcile import adopt


def descendant_rss(leader):
    # No command line, environment, usernames or other process data is retained.
    listing = subprocess.check_output(["ps", "-axo", "pid=,ppid=,rss="], timeout=5, text=True)
    rows = [tuple(map(int, row.split())) for row in listing.splitlines()]
    included = {leader}
    while True:
        more = {child for child, parent, _ in rows if parent in included} - included
        if not more:
            return sum(size for pid, _, size in rows if pid in included) * 1024
        included |= more


def total_bytes(base):
    if not base.exists():
        return 0
    total = 0
    for parent, _, files in os.walk(base):
        for file in files:
            try:
                total += os.lstat(Path(parent, file)).st_size
            except FileNotFoundError:
                pass
    return total


class Sample:
    def __init__(self, project):
        self.project = project
        self.closing = threading.Event()
        self.values = []
        self.error = None
        self.thread = threading.Thread(target=self.scan, daemon=True)

    def inspect(self):
        case = self.project
        return dict(rss=descendant_rss(case.host.proc.pid),
                    scratch=sum(total_bytes(d) for d in case.parent.glob(".team-*")),
                    records=total_bytes(case.store))

    def scan(self):
        try:
            while not self.closing.is_set():
                self.values.append(self.inspect())
                self.closing.wait(.15)
        except Exception as error:
            self.error = error

    def close(self):
        self.closing.set()
        self.thread.join(8)
        assert not self.thread.is_alive() and self.error is None, self.error


def declaration(number, rate):
    return f"\npub fn cost_{number}(n: Int) -> Int {{\n    n * {rate}\n}}\n"


def measure(width, round_number):
    with ExitStack() as cleanup:
        case = Project()
        cleanup.callback(case.doCleanups)
        case.setUp()
        parent = case.original + "".join(declaration(n, 10 + n) for n in range(8))
        expected = case.original + "".join(declaration(n, 20 + n) for n in range(8))
        (case.root / MATH).write_text(parent)
        adopt(case.host, case.a)
        workers = [case.a] + [case.host.join(transport="daemon" if i % 2 else "cli") for i in range(1, width)]
        gate = threading.Barrier(width)

        def prepare(index):
            worker = workers[index]
            staged = parent
            for n in range(index, 8, width):
                staged = staged.replace(declaration(n, 10 + n), declaration(n, 20 + n))
            gate.wait(30)
            view = get(worker, "view")
            prepared = save(worker, view, MATH, staged)
            plan = propose(worker, prepared)
            assert len(plan["selectors"]) == 8 // width
            return prepared, plan

        sampler = Sample(case)
        initial = sampler.inspect()
        sampler.thread.start()
        cleanup.callback(sampler.close)
        start = time.monotonic_ns()
        with ThreadPoolExecutor(max_workers=width) as pool:
            plans = list(pool.map(prepare, range(width)))
        prepared = time.monotonic_ns()
        keys = [plan["proposal"] for _, plan in plans]
        job = wait_result(case.writer, get(case.writer, "validate", proposals=keys, required=["cart_total"]))
        assert job["state"] == "passed", job.get("error_kind")
        review = get(case.reviewer, "review", run=job["run"])
        assert set(review["owners"]) == {worker["grant"]["id"] for worker in workers}
        assert len(review["diff"]) == 1 and review["diff"][0]["after"]["content"] == expected
        approval = case.approve(review)
        submitted = time.monotonic_ns()
        outcome = case.publish(approval)
        end = time.monotonic_ns()
        assert outcome["state"] == "published", outcome.get("reason")
        assert outcome["tree"] == review["tree"] and git_state(case.root) == case.initial
        assert (case.root / MATH).read_text() == expected
        assert outcome["completed_ms"] >= outcome["started_ms"] >= outcome["created_ms"]
        events = get(case.a, "activity")["events"]
        outcomes = [e for e in events if e["kind"] == "outcome"]
        retries = sum(e["kind"] == "queued" for e in events) - 1
        stale = sum(e.get("reason") in {"stale_review", "stale_generation", "stale_plan"} for e in outcomes)
        assert len(outcomes) == 1 and retries == 0 and stale == 0
        for member, (view, _) in zip(workers, plans):
            get(member, "discard", id=view["id"], tree=view["draft"]["tree"])
            get(member, "leave")
        sampler.close()
        time.sleep(2)
        cooldown = sampler.inspect()
        seconds = (end - start) / 1e9
        return dict(workers=width, round=round_number, changes=8, seconds=round(seconds, 3),
                    prepare_ms=(prepared - start) // 1000000, review_ms=(submitted - prepared) // 1000000,
                    queue_ms=outcome["started_ms"] - outcome["created_ms"],
                    publish_ms=outcome["completed_ms"] - outcome["started_ms"],
                    changes_per_minute=round(8 * 60 / seconds, 2), retries=retries, stale_reviews=stale,
                    inputs=hashlib.sha256(parent.encode()).hexdigest(), output=hashlib.sha256(expected.encode()).hexdigest(),
                    samples=len(sampler.values), initial=initial, cooldown=cooldown,
                    peak={field: max(s[field] for s in sampler.values) for field in initial})


def isolation(samples):
    """Same no-op in both modes. Includes sandbox startup, admission and teardown."""
    with ExitStack() as cleanup:
        case = Project()
        cleanup.callback(case.doCleanups)
        case.setUp()
        timings = {"unconfined_ms": [], "admission_and_isolation_ms": []}
        for _ in range(samples):
            for key, args in zip(timings, [[], [TEAM, "run", case.root, "--"]]):
                start = time.monotonic_ns()
                subprocess.run([*args, "/usr/bin/true"], cwd=case.root, check=True, timeout=90)
                timings[key].append((time.monotonic_ns() - start) // 1000000)
        return timings


def summary(rows):
    result = {}
    for width in [1, 2, 4, 8]:
        subset = [row for row in rows if row["workers"] == width]
        if not subset:
            raise ValueError("missing width")
        def percentiles(key):
            values = sorted(row[key] for row in subset)
            return [values[math.ceil(len(values) * p) - 1] for p in (.50, .95, .99)]
        result[str(width)] = dict(n=len(subset), changes_per_minute=round(60 * sum(r["changes"] for r in subset)
                                                  / sum(r["seconds"] for r in subset), 2),
                                  queue_ms=percentiles("queue_ms"), publish_ms=percentiles("publish_ms"),
                                  peak={k: max(r["peak"][k] for r in subset) for k in subset[0]["peak"]},
                                  cooldown={k: statistics.median(r["cooldown"][k] for r in subset)
                                            for k in subset[0]["cooldown"]},
                                  retries=sum(r["retries"] for r in subset),
                                  stale_reviews=sum(r["stale_reviews"] for r in subset))
    return result


def regressions(report):
    # Review thresholds for a comparable M4 Max run. A different host
    # needs a measured baseline of its own. Correctness never uses them.
    problems = []
    for width, floor in [("1", 33), ("2", 29), ("4", 23), ("8", 15)]:
        row = report["summary"][width]
        checks = {
            "sample count": row["n"] >= 5,
            "throughput": row["changes_per_minute"] >= floor,
            "queue p99": row["queue_ms"][2] <= 500,
            "publication p99": row["publish_ms"][2] <= 5000,
            "peak RSS": row["peak"]["rss"] <= 512 * 1024**2,
            "peak scratch": row["peak"]["scratch"] <= 4 * 1024**2,
            "retained scratch": row["cooldown"]["scratch"] == 0,
            "retained records": row["cooldown"]["records"] <= 128 * 1024,
            "retained RSS": row["cooldown"]["rss"] <= 100 * 1024**2,
            "retries": row["retries"] == 0,
            "stale reviews": row["stale_reviews"] == 0,
        }
        problems.extend(f"{width} workers, {key}" for key, ok in checks.items() if not ok)
    if statistics.median(report["isolation"]["admission_and_isolation_ms"]) > 2500:
        problems.append("admission and isolation")
    return problems


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--one", type=int, choices=[1, 2, 4, 8])
    parser.add_argument("--check-budget", action="store_true")
    args = parser.parse_args()
    if args.check_budget and (args.one or args.rounds < 5):
        parser.error("Budget checks require all four widths and at least five rounds")
    if not __debug__ or not 1 <= args.rounds <= 30:
        parser.error("Run with assertions and 1 to 30 rounds")
    samples = []
    for round_number in range(args.rounds):
        widths = [1, 2, 4, 8] if round_number % 2 == 0 else [8, 4, 2, 1]
        for width in widths:
            if args.one and width != args.one:
                continue
            try:
                sample = measure(width, round_number + 1)
            except Exception:
                print(json.dumps(dict(failed=True, replay=f"python3 -B tests/load.py --one {width} --rounds 1")), flush=True)
                raise
            samples.append(sample)
            print(json.dumps(sample, sort_keys=True), flush=True)
    if not args.one:
        assert len({s["output"] for s in samples}) == len({s["inputs"] for s in samples}) == 1
        report = dict(platform=[platform.system(), platform.release(), platform.machine()],
                      compiler=hashlib.sha256(Path(os.environ["LIYANA"]).read_bytes()).hexdigest(),
                      summary=summary(samples), isolation=isolation(args.rounds))
        print(json.dumps(report, sort_keys=True))
        if args.check_budget and (problems := regressions(report)):
            raise SystemExit("Review load measurements for " + ", ".join(problems))
