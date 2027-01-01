#!/usr/bin/env python3
"""Runs two programs on the same input, and says what is different and what each one needs (#662).

`scripts/port/equal.py` starts some of these processes. Each one reads tasks and writes results,
one line of JSON for each. It is a process of its own and imports almost nothing, because on Linux
a program that a process starts has at least the peak memory of that process.
"""

import json
import os
import signal
import sys
import time

PART = 1 << 16
# So much of a long line is shown around the first different byte.
WINDOW = 160


def peak_of(usage):
    """The peak memory in bytes. Linux counts it in KiB, and macOS in bytes."""
    return usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024)


def least_peak():
    """The peak that Linux reports for a program that needs almost nothing: the one of this process.

    The peak of this process in `getrusage` is no answer, because it has the peak of its own parent.
    """
    if sys.platform != "linux":
        return 0
    child = os.posix_spawnp("true", ["true"], os.environ)
    return peak_of(os.wait4(child, 0)[2])


def run(side, given, seconds, output, error):
    """The exit code (or `timeout`), the time and the peak memory of one program."""
    command = [*side["command"], given]
    # The present name, and the one that an older compiler reads.
    variables = {**os.environ, "LIYANA_STD_ROOT": side["std"], "AIC_STD_ROOT": side["std"]}
    for file in (output, error):
        os.ftruncate(file, 0)
        os.lseek(file, 0, os.SEEK_SET)
    os.chdir(side["folder"])
    actions = [
        (os.POSIX_SPAWN_OPEN, 0, os.devnull, os.O_RDONLY, 0),
        (os.POSIX_SPAWN_DUP2, output, 1),
        (os.POSIX_SPAWN_DUP2, error, 2),
    ]
    start = time.monotonic()
    # A group of its own, so that the limit also ends what the program started.
    child = os.posix_spawn(command[0], command, variables, file_actions=actions, setpgroup=0)
    is_late = False

    def stop(*_):
        nonlocal is_late
        is_late = True
        try:
            os.killpg(child, signal.SIGKILL)
        except ProcessLookupError:
            pass  # It ended at this moment.

    signal.signal(signal.SIGALRM, stop)
    signal.setitimer(signal.ITIMER_REAL, seconds)
    _, status, usage = os.wait4(child, 0)
    signal.setitimer(signal.ITIMER_REAL, 0)
    code = "timeout" if is_late else os.waitstatus_to_exitcode(status)
    return {"exit": code, "seconds": time.monotonic() - start, "peak": peak_of(usage)}


def are_equal(first, second):
    if os.fstat(first).st_size != os.fstat(second).st_size:
        return False
    at = 0
    while part := os.pread(first, PART, at):
        if part != os.pread(second, PART, at):
            return False
        at += len(part)
    return True


def first_difference(first, second):
    """The number of the first different line, and the line of each side."""
    with open(first, "rb", closefd=False) as one, open(second, "rb", closefd=False) as other:
        one.seek(0)
        other.seek(0)
        number = 0
        while True:
            number += 1
            lines = one.readline(), other.readline()
            if lines[0] != lines[1]:
                return {"line": number, "reference": shown(*lines), "candidate": shown(*lines[::-1])}


def shown(line, other):
    """A line as text. Of a long one, only the part around the first byte that differs."""
    if not line:
        return "(the output ends before this line)"
    pairs = enumerate(zip(line, other))
    at = next((n for n, (a, b) in pairs if a != b), min(len(line), len(other)))
    start = max(0, at - WINDOW // 2) if len(line) > WINDOW else 0
    text = repr(line[start : start + WINDOW].decode("utf-8", "backslashreplace"))
    before = f"(from byte {start + 1}) " if start else ""
    return before + text + (" ..." if start + WINDOW < len(line) else "")


def compare(task, files):
    """The results of both programs for all inputs of one entry, and the first difference."""
    names = ["reference", "candidate"]
    result = {name: {"exit": [], "seconds": 0.0, "peak": 0} for name in names}
    result["difference"] = None
    # Each side is the first one in half of the runs. The second one finds the files in memory.
    order = names[::-1] if task["candidate_first"] else names
    for given in task["inputs"]:
        for name in order:
            one = run(task[name], given, task["timeout"], *files[name])
            side = result[name]
            side["exit"].append(one["exit"])
            side["seconds"] += one["seconds"]
            side["peak"] = max(side["peak"], one["peak"])
        if result["difference"] is None:
            result["difference"] = difference(result, files, given)
    return result


def ending(code, error):
    """How a program ended, and the first line of its errors."""
    if code >= 0:
        text = f"exit code {code}"
    else:
        try:
            text = f"signal {-code} ({signal.Signals(-code).name})"
        except ValueError:  # Real-time signals have no name.
            text = f"signal {-code}"
    with open(error, "rb", closefd=False) as file:
        file.seek(0)
        line = file.readline(WINDOW).strip().decode("utf-8", "backslashreplace")
    return f"{text}, no errors" if not line else f"{text}, its errors start with {line!r}"


def difference(result, files, given):
    found = first_result(result, files, given)
    codes = [result[name]["exit"][-1] for name in ("reference", "candidate")]
    if found is not None and codes[0] != codes[1] and "timeout" not in codes:
        # A program that stopped early says why at another place than the first difference.
        found["end"] = {name: ending(code, files[name][1]) for name, code in zip(files, codes)}
    return found


def first_result(result, files, given):
    codes = [result[name]["exit"][-1] for name in ("reference", "candidate")]
    if "timeout" in codes:
        # Nobody knows what the program would have written.
        return {"input": given, "what": "timeout", "reference": codes[0], "candidate": codes[1]}
    for at, what in enumerate(("standard output", "standard error")):
        first, second = files["reference"][at], files["candidate"][at]
        if not are_equal(first, second):
            return {"input": given, "what": what, **first_difference(first, second)}
    if codes[0] != codes[1]:
        return {"input": given, "what": "exit code", "reference": codes[0], "candidate": codes[1]}
    return None


def main():
    folder = sys.argv[1]
    os.makedirs(folder, exist_ok=True)
    files = {}
    for name in ("reference", "candidate"):
        paths = [os.path.join(folder, f"{name}-{part}") for part in ("output", "error")]
        files[name] = [os.open(path, os.O_RDWR | os.O_CREAT, 0o600) for path in paths]
    tasks, results = sys.stdin, sys.stdout
    print(json.dumps({"least_peak": least_peak()}), file=results, flush=True)
    for line in tasks:
        task = json.loads(line)
        result = compare(task, files)
        print(json.dumps({"number": task["number"], **result}), file=results, flush=True)


if __name__ == "__main__":
    main()
