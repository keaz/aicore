"""Prints all callers of a function, with the pages of `liyana context`.

usage: python3 all_callers.py <liyana> <project> <function> <depth> <limit>

Each answer has at most <limit> callers, so it fits into a small context window. The
cursor of an answer gives the next one. When the project changes between two pages, the
script starts again, because the pages would not fit together.
"""

import json
import subprocess
import sys

ATTEMPTS = 3


def context(liyana, project, function, depth, limit, cursor):
    command = [liyana, "context", "--project", project, "--for", "function", function]
    command += ["--depth", depth, "--limit", limit, "--protocol", "1.1", "--json"]
    if cursor:
        command += ["--cursor", cursor]
    result = subprocess.run(command, capture_output=True, text=True)
    if cursor and result.returncode == 1 and "is out of date" in result.stderr:
        return None
    if result.returncode != 0:
        sys.exit(result.stderr.strip())
    return json.loads(result.stdout)


def all_callers(*query):
    """The callers, the last page, and the files with errors. None when the project changed."""
    callers, skipped, cursor = [], [], None
    while True:
        answer = context(*query, cursor)
        if answer is None:
            return None
        callers += answer["callers"]
        skipped += answer.get("skipped_files", [])
        page = answer["sections"]["callers"]
        if page["complete"]:
            return callers, page, skipped
        cursor = page["next_cursor"]


def main():
    if len(sys.argv) != 6:
        sys.exit(__doc__.strip())
    for _ in range(ATTEMPTS):
        found = all_callers(*sys.argv[1:])
        if found:
            break
    else:
        sys.exit("the project changes all the time")
    callers, page, skipped = found
    assert len(callers) == page["total"]
    for caller in callers:
        print(caller["distance"], ".".join(filter(None, [caller.get("module"), caller["name"]])))
    if page["beyond_depth"]:
        print("a greater depth gives more callers")
    for file in skipped:
        print("callers in this file are missing:", file["file"], file["summary"])


main()
