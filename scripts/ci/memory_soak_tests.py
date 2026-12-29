#!/usr/bin/env python3
"""Tests of the decision of `memory-soak.py`: a leak fails, a single step does not.
`make memory-soak` runs them before the soak test.
"""

from __future__ import annotations

import importlib.util
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("memory-soak.py")
SPEC = importlib.util.spec_from_file_location("memory_soak", SCRIPT)
soak = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(soak)

LIMIT = 5.0
# The values of a run that failed on a busy Mac without a leak.
STEP = [1952, 2064, 2064, 2080, 2064, 2064, 2064, 2064, 2064, 2064]


class Decision(unittest.TestCase):
    def sizes(self, values: list[int]) -> list[int]:
        self.left = iter(values)
        return soak.measured(lambda: next(self.left), LIMIT)

    def test_memory_that_stays_needs_one_round(self) -> None:
        sizes = self.sizes([2048] * 9 + [2064])
        self.assertEqual(len(sizes), soak.TENTHS)
        self.assertLessEqual(soak.growth_of(sizes), LIMIT)

    def test_a_single_step_does_not_come_again(self) -> None:
        self.assertGreater(soak.growth_of(STEP), LIMIT)
        sizes = self.sizes(STEP + [2064] * 10)
        self.assertEqual(len(sizes), 2 * soak.TENTHS)
        self.assertLessEqual(soak.growth_of(sizes), LIMIT)

    def test_a_leak_fails_in_both_rounds(self) -> None:
        # Just above the limit: the second round must not compare with a larger value.
        leak = [100_000 + 570 * tenth for tenth in range(20)]
        sizes = self.sizes(leak)
        self.assertEqual(sizes, leak)
        self.assertGreater(soak.growth_of(sizes), LIMIT)

    def test_a_second_step_fails(self) -> None:
        sizes = self.sizes(STEP + [2064] * 5 + [2176] * 5)
        self.assertGreater(soak.growth_of(sizes), LIMIT)


if __name__ == "__main__":
    unittest.main()
