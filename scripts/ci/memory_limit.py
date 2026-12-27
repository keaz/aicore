"""A limit of memory for a program and everything that it starts, equal on macOS and Linux.

macOS does not enforce `ulimit -v`, and on Linux it counts addresses instead of memory, so this
asks `ps` several times a second. A program can be above the limit for a moment.
"""

from __future__ import annotations

import os
import signal
import subprocess
import threading

LOOK_SECONDS = 0.25


def family_of(program: int) -> dict[int, int]:
    """The processes of a program, with the bytes that each one has in memory. A process counts
    when its parent does, or when it is in the group of `program`."""
    listed = subprocess.run(
        ["ps", "-axo", "pid=,ppid=,pgid=,rss="], capture_output=True, text=True
    ).stdout
    parents, sizes, found = {}, {}, set()
    for line in listed.splitlines():
        pid, parent, group, size = map(int, line.split())
        parents[pid], sizes[pid] = parent, size * 1024
        if program in (pid, group):
            found.add(pid)
    is_new = True
    while is_new:
        more = {pid for pid, parent in parents.items() if parent in found} - found
        found |= more
        is_new = bool(more)
    return {pid: sizes[pid] for pid in found}


class MemoryLimit:
    """Stops a program that uses more than `most` bytes, as long as the `with` block runs."""

    def __init__(self, program: int, most: int) -> None:
        self.program, self.most = program, most
        self.is_exceeded = False
        self.has_ended = threading.Event()
        self.thread = threading.Thread(target=self.watch, daemon=True)

    def watch(self) -> None:
        while not self.has_ended.wait(LOOK_SECONDS):
            family = family_of(self.program)
            if sum(family.values()) > self.most and not self.has_ended.is_set():
                self.is_exceeded = True
                for pid in family:
                    try:
                        os.kill(pid, signal.SIGKILL)
                    except (ProcessLookupError, PermissionError):
                        pass

    def __enter__(self) -> MemoryLimit:
        self.thread.start()
        return self

    def __exit__(self, *_: object) -> None:
        self.has_ended.set()
        self.thread.join()
