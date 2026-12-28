"""Independent range checks for the experiment in reductions.py."""
import unittest

import reductions as r


class ReductionsTest(unittest.TestCase):
    def test_every_byte_of_the_biased_mask(self):
        # All values in -4..3 map to a non-negative value below eight.
        # Higher bits survive bitwise OR, including the sign bit.
        for x in range(-128, 128):
            for y in range(-128, 128):
                mask = ((x + 4) % 256) | ((y + 4) % 256)
                self.assertEqual(mask < 8, -4 <= x < 4 and -4 <= y < 4)
                self.assertEqual(((x % 256) | (y % 256)) < 8, 0 <= x < 8 and 0 <= y < 8)

    def test_envelope_includes_every_prefix(self):
        for ty in r.TYPES:
            width = int(ty[1:])
            signed = ty.startswith("i")
            unit = 1 << (width - 6)
            total = 1 << width
            if signed:
                lo, hi = -total // 2, total // 2 - 1
                start, stop = -total // 4, total // 4 - 1
                least, most = -unit, unit - 1
            else:
                lo, hi = 0, total - 1
                start, stop = 0, total // 2 - 1
                least, most = 0, unit * 2 - 1
            for n in range(17):
                self.assertGreaterEqual(start + n * least, lo)
                self.assertLessEqual(stop + n * most, hi)

    def test_rejects_other_kernels(self):
        for ty in ["Float", "i128", "u128", "mut", "alias", "exit"]:
            with self.assertRaises(ValueError):
                r.kernel(ty, "block")
        with self.assertRaises(ValueError):
            r.kernel("i32", "unchecked")

    def test_same_panic_location_and_separate_tracing(self):
        for mode in r.MODES[:3]:
            for trace in (False, True):
                program = r.source(mode, trace)
                additions = [i for i, line in enumerate(program.splitlines(), 1)
                             if line == "    value + x"]
                self.assertEqual(additions, list(range(6, 42, 5)))
                self.assertEqual("checked_step(" in program, trace)
                self.assertEqual("wrapping_add" in program, mode != "scalar")


if __name__ == "__main__":
    unittest.main()
