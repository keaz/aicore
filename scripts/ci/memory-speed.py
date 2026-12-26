#!/usr/bin/env python3
"""Speed gate of the memory management: the programs of the steps 3.2, 3.8 and
3.9 must not get more than 20% slower.

    memory-speed.py                  compare with the baseline of this machine
    memory-speed.py --record         write the baseline of this processor (macOS)
    memory-speed.py --accept REPORT...  write the baseline of Linux from reports of GitHub

`benchmarks/memory/speed/` has the programs. They show each copy and each count
that a program did not make before. `benchmarks/memory/speed.json` has what each
one prints, the baselines, and the targets of the steps in cycles. `--record`
writes no baseline that misses a target. `speed_gate.py` says how the gate
measures, and what its results mean.
"""

from __future__ import annotations

import sys

import example_programs as examples
from speed_gate import SpeedGate

GATE = SpeedGate(
    name="memory-speed",
    about="Speed gate of the memory management.",
    programs=examples.ROOT / "benchmarks/memory/speed",
    baselines=examples.ROOT / "benchmarks/memory/speed.json",
    results=examples.ROOT / "target/e8/memory-speed.json",
)

if __name__ == "__main__":
    sys.exit(GATE.main())
