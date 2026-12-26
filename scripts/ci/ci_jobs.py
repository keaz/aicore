#!/usr/bin/env python3
"""What the jobs of a run on GitHub did, and a new start for jobs that got no machine.

`summary` is the last job of `ci.yml`, "CI Status Summary", which a pull request needs. It
passes only when each job that it waits for passed, and says of the others whether they
failed or never started.

`repeat` belongs to `repeat-lost-jobs.yml`. GitHub gives up a job that waits too long for a
free machine, which happens with macOS. The job ends as cancelled and without a step, and
the run as failed. When nothing else failed in a run, `repeat` starts these jobs again.

Both read the data with `gh`, which needs a token in `GH_TOKEN`.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from datetime import datetime, timedelta, timezone
from pathlib import Path
from urllib.parse import urlencode

# How often one run may start, with its first time. Each time a job can wait for about
# 20 minutes before GitHub gives it up.
MOST_ATTEMPTS = 5
# `repeat` looks at the runs of this time.
RECENT = timedelta(hours=24)
WORKFLOWS = ["ci.yml", "nightly-fuzz.yml", "nightly-speed.yml", "packages.yml", "release.yml"]
SUMMARY = "CI Status Summary"


def api(path: str, *options: str) -> dict:
    command = ["gh", "api", f"repos/{os.environ['GITHUB_REPOSITORY']}/actions/{path}", *options]
    done = subprocess.run(command, capture_output=True, text=True)
    if done.returncode != 0:
        raise RuntimeError(f"`gh api {path}`: {done.stderr.strip() or done.returncode}")
    return json.loads(done.stdout or "{}")


def jobs_of(run: int | str, attempt: int | str) -> list[dict]:
    return api(f"runs/{run}/attempts/{attempt}/jobs?per_page=100")["jobs"]


def never_started(job: dict) -> bool:
    return job["conclusion"] == "cancelled" and not job["steps"]


def names(jobs: list[dict]) -> str:
    return ", ".join(job["name"] for job in jobs)


def in_groups(jobs: list[dict], run: str, attempt: int) -> list[tuple[str, str]]:
    """The jobs that did not pass: a title and a text for each kind."""
    again = f"`gh run rerun {run} --failed` starts them again."
    if attempt < MOST_ATTEMPTS:
        again = "The workflow `Repeat Lost Jobs` starts them again when nothing else failed."
    kinds = [
        ("Failed", lambda job: job["conclusion"] in ("failure", "timed_out"), ""),
        (
            "Not tested, because the job never started",
            never_started,
            f" GitHub had no free machine, or somebody stopped the run. No test failed here. {again}",
        ),
        (
            "Stopped before the end",
            lambda job: job["conclusion"] == "cancelled" and job["steps"],
            "",
        ),
    ]
    jobs = [job for job in jobs if job["name"] != SUMMARY]
    found = [(title, [job for job in jobs if belongs(job)], text) for title, belongs, text in kinds]
    return [(title, f"{names(group)}.{text}") for title, group, text in found if group]


def summary() -> int:
    # Only these results decide. The rest explains them.
    results = {name: need["result"] for name, need in json.loads(os.environ["NEEDS"]).items()}
    for name, result in results.items():
        print(f"{name}: {result}")
    passed = bool(results) and all(result == "success" for result in results.values())
    run, attempt = os.environ["GITHUB_RUN_ID"], int(os.environ["GITHUB_RUN_ATTEMPT"])
    try:
        groups = in_groups(jobs_of(run, attempt), run, attempt)
    except (RuntimeError, KeyError, ValueError) as error:
        print(f"no list of the jobs: {error}")
        bad = [f"{name} ({result})" for name, result in results.items() if result != "success"]
        groups = [("Not passed", ", ".join(bad))] if bad else []
    skipped = [name for name, result in results.items() if result == "skipped"]
    if skipped:
        groups.append(("Not tested, because an earlier job did not pass", ", ".join(skipped)))
    if passed:
        # A job that this check does not wait for, such as one for Windows.
        groups = [
            ("Not a part of this check", text)
            for title, text in groups
            if title in ("Failed", "Stopped before the end")
        ]
    level = "warning" if passed else "error"
    for title, text in groups:
        print(f"::{level} title={title}::{text}")
    lines = ["All jobs passed." if passed else "**Not green.**", ""]
    lines += [f"- **{title}:** {text}" for title, text in groups]
    if page := os.environ.get("GITHUB_STEP_SUMMARY"):
        with Path(page).open("a", encoding="utf-8") as file:
            file.write("\n".join(lines) + "\n")
    return 0 if passed else 1


def reason_to_leave(run: dict) -> str | None:
    """Why `repeat` does not start the jobs of a failed run again."""
    workflow = Path(run["path"].split("@")[0]).name
    if workflow == "release.yml" and run["event"] == "push":
        return "it publishes a release, so a maintainer decides"
    jobs = jobs_of(run["id"], run["run_attempt"])
    lost = [job for job in jobs if never_started(job)]
    if not lost:
        return "each job started"
    others = [
        job
        for job in jobs
        if job["conclusion"] not in ("success", "skipped")
        and not never_started(job)
        and job["name"] != SUMMARY
    ]
    if others:
        return f"another job did not pass: {names(others)}"
    if run["run_attempt"] >= MOST_ATTEMPTS:
        return f"it started {run['run_attempt']} times: {names(lost)}"
    # A new start of an older run takes the place of a newer one that waits or runs.
    # Two forks can have a branch with the same name.
    query = urlencode({"branch": run["head_branch"], "per_page": 50})
    fork = (run["head_repository"] or {}).get("id")
    newer = [
        other["id"]
        for other in api(f"workflows/{workflow}/runs?{query}")["workflow_runs"]
        if (other["head_repository"] or {}).get("id") == fork and other["id"] > run["id"]
    ]
    return f"run {max(newer)} is newer" if newer else None


def repeat() -> int:
    since = (datetime.now(timezone.utc) - RECENT).strftime("%Y-%m-%dT%H:%M:%SZ")
    query = urlencode({"status": "failure", "created": f">={since}", "per_page": 100})
    failed = 0
    for run in api(f"runs?{query}")["workflow_runs"]:
        if Path(run["path"].split("@")[0]).name not in WORKFLOWS:
            continue
        title = f"{run['name']}, run {run['id']} of {run['head_branch']}, attempt {run['run_attempt']}"
        try:
            if reason := reason_to_leave(run):
                print(f"{title}: left as it is, {reason}")
                continue
            api(f"runs/{run['id']}/rerun-failed-jobs", "--method", "POST")
            print(f"::notice title=Started again::{title}")
        except RuntimeError as error:
            failed = 1
            print(f"::error::{title}: {error}")
    return failed


if __name__ == "__main__":
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("command", choices=["summary", "repeat"])
    sys.exit(summary() if parser.parse_args().command == "summary" else repeat())
