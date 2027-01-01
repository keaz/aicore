"""Applies patches to a copy of a project, and says what each one does to the costs.

usage: python3 check_costs_of_patch.py <liyana> <project> <patch.json>...

The project itself does not change. After each patch the copy has to compile and its tests
have to pass. Then two comparisons with the project as it is look for what a green build does
not show: `liyana diff --semantic` for a promise such as `#[no_alloc]` that is gone, and
`liyana diff --ownership` for a function that costs more. The script reads only the fields of
the answers, never their texts.

The exit code is 1 when the last patch leaves something of this.
"""

import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


def run(command, expected=(0,)):
    result = subprocess.run(command, capture_output=True, text=True)
    if result.returncode not in expected:
        sys.exit(f"{' '.join(command[1:3])}: {result.stdout}{result.stderr}")
    return result.stdout


def save_report(liyana, project, file):
    file.write_text(run([liyana, "check", str(project), "--report-ownership=full", "--json"]))
    return json.loads(file.read_text())


def lost_promises(liyana, project, copy):
    """The attributes about costs that a function had and does not have any more."""
    files = [it for it in project.glob("src/**/*") if it.suffix in (".liy", ".aic")]
    for file in sorted(files):
        new = copy / file.relative_to(project)
        changes = json.loads(run([liyana, "diff", "--semantic", str(file), str(new)]))["changes"]
        for change in changes:
            if change["kind"] == "cost_contracts_changed":
                yield from ((change["function"], name) for name in change["detail"]["removed"])


def causes(comparison):
    """Each function that got worse by itself, with its most important change."""
    for function in comparison["functions"]:
        if function["verdict"] == "worse" and function["begins_in"] in (None, function["key"]):
            yield function["key"], function["changes"][0]


def show_places(liyana, copy, key):
    """The most important places of the function, for the one who repairs it."""
    command = [liyana, "context", "--project", str(copy), "--for", "function", key.split("::")[-1]]
    ownership = json.loads(run([*command, "--ownership", "--json"]))["ownership"]
    for instance in ownership["instances"]["entries"]:
        sites = instance["sites"]
        for site in sites["entries"]:
            work = sorted({*site["operations"], *site.get("reaches", []), *site.get("unknown", [])})
            loop = "in a loop" if site["in_loop"] else "once"
            work = ", ".join(work) or "nothing"
            print(f"  line {site['span']['line']}, {loop}: {site['key']}: {work}")
        if not sites["complete"]:
            print(f"  {sites['total'] - sites['returned']} more places")
    for promise in ownership["promises"]:
        print(f"  {promise['attribute']}: {promise['status']}")


def main():
    if len(sys.argv) < 4:
        sys.exit(__doc__.strip())
    liyana, project, patches = sys.argv[1], Path(sys.argv[2]), sys.argv[3:]
    with tempfile.TemporaryDirectory() as folder:
        copy = Path(folder) / "project"
        shutil.copytree(project, copy, ignore=shutil.ignore_patterns(".liyana*", ".aic*", "target"))
        before, after = Path(folder) / "before.json", Path(folder) / "after.json"
        first = save_report(liyana, copy, before)
        is_worse = False
        for patch in patches:
            print(f"{Path(patch).name}:")
            run([liyana, "patch", "--apply", patch, "--project", str(copy), "--json"])
            run([liyana, "test", str(copy)])
            last = save_report(liyana, copy, after)
            files = ["--before", str(before), "--after", str(after)]
            comparison = json.loads(run([liyana, "diff", "--ownership", *files, "--json"]))
            lost = list(lost_promises(liyana, project, copy))
            for function, name in lost:
                print(f"  {function} has no #[{name}] any more")
            for key, change in causes(comparison):
                print(f"  {key} is worse: {change['kind']}")
                if change["kind"] == "share_added":
                    share = change["new"]
                    later = share["later_use"]
                    read_later = f", read again in line {later['line']}" if later else ""
                    print(f"  second owner in line {share['at']['line']}{read_later}")
                    print(f"  hint: {share['hints'][0]}")
                show_places(liyana, copy, key)
            is_worse = bool(lost) or comparison["summary"]["worse"] > 0
            if not is_worse:
                same = "as in the project" if last == first else "other ones, and none is worse"
                print(f"  the costs are {same}")
        sys.exit(1 if is_worse else 0)


main()
