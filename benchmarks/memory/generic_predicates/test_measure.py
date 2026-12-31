"""Checks for the generic predicate comparison. Run with python3 test_measure.py."""

import copy
import unittest

import measure


def counts():
    return {
        "allocate": {"count": 0},
        "bookkeeping": {"count": 0},
        "reallocate": {"count": 0},
        "free": {"count": 0},
        "retain": {"local": 0, "owner": 0, "atomic": 0},
        "release": {"local": 0, "owner": 0, "atomic": 0},
        "check_unique": {"count": 0, "unique": 0},
    }


def report():
    return {
        "complete": True,
        "overflowed": [],
        "build": {"count_every_copy": False},
        "counts": counts(),
        "counts_while_unwinding": counts(),
    }


class Comparison(unittest.TestCase):
    def setUp(self):
        self.base = {
            "source": "mixed",
            "report_sha256": "same",
            "text_bytes": 40_000,
            "llvm": {"body_calls": {"aic_fn_test__at_SPacket": ["aic_mem_release"]}},
            "counts": {mode: measure.counts_of(report()) for mode in measure.MODES},
        }
        self.trial = copy.deepcopy(self.base)

    def compare(self):
        return measure.compare({"mixed": self.base, "candidate": self.trial})["candidate"]

    def test_generated_variants_keep_the_visible_owner_and_opaque_control(self):
        alone = measure.source("alone")
        mixed = measure.source("mixed")
        split = measure.source("split")
        self.assertEqual(mixed, (measure.HERE / "predicate.liy").read_text())
        for name in measure.GENERICS:
            self.assertIn(f"fn {name}_packet(", alone)
            self.assertNotIn(f"{name}_packet(", mixed)
            self.assertEqual(split.count(f"fn {name}_text[T]("), int(name in measure.SPLIT))
        for source in (alone, mixed, split):
            self.assertIn("if !closed(rx)", source)
            self.assertIn("test_opaque(xs, keep_text)", source)
            self.assertIn("let owned = [fresh];", source)
            self.assertIn("panic.catch", source)
            self.assertIn("concurrent.try_spawn", source)
        with self.assertRaises(ValueError):
            measure.source("missing")

    def test_guard_has_to_be_present_on_the_right_binary(self):
        measure.check_guard(b"release")
        measure.check_guard(b"__asan_init", "asan")
        with self.assertRaises(RuntimeError):
            measure.check_guard(b"__tsan_init")
        with self.assertRaises(RuntimeError):
            measure.check_guard(b"release", "leaks")

    def test_unwinding_counts_are_disjoint(self):
        data = report()
        data["counts"]["allocate"]["count"] = 2
        data["counts"]["bookkeeping"]["count"] = 1
        with self.assertRaisesRegex(RuntimeError, "unbalanced"):
            measure.counts_of(data)
        data["counts_while_unwinding"]["free"]["count"] = 1
        data["counts_while_unwinding"]["release"]["local"] = 1
        self.assertEqual(measure.counts_of(data)["local_releases"], 1)

    def test_incomplete_or_unoptimized_counts_are_rejected(self):
        for key, value in (("overflowed", ["retain"]), ("complete", False),
                           ("build", {"count_every_copy": True})):
            with self.assertRaises(RuntimeError):
                measure.counts_of(report() | {key: value})

    def test_size_budget_uses_the_smaller_bound(self):
        for size, bound in ((40_000, 400), (1_000_000, 2048)):
            self.base["text_bytes"] = size
            self.trial["text_bytes"] = size + bound
            self.assertTrue(self.compare()["within_budget"])
            self.trial["text_bytes"] += 1
            self.assertFalse(self.compare()["within_budget"])

    def test_ownership_and_source_guards(self):
        for key in ("source", "report_sha256"):
            self.trial = copy.deepcopy(self.base)
            self.trial[key] = "changed"
            with self.assertRaises(RuntimeError):
                self.compare()
        for mode, key in (("at", "local_retains"), ("thread", "owner_releases"),
                          ("opaque", "checks"), ("panic", "blocks")):
            self.trial = copy.deepcopy(self.base)
            self.trial["counts"][mode][key] += 1
            with self.assertRaises(RuntimeError):
                self.compare()

    def test_packet_release_cannot_disappear(self):
        self.trial["llvm"]["body_calls"]["aic_fn_test__at_SPacket"].clear()
        with self.assertRaisesRegex(RuntimeError, "changed aic_fn_test__at_SPacket"):
            self.compare()

    def test_even_a_fallback_ir_change_is_visible(self):
        before = self.base | {"llvm": {"input_sha256": {"main.ll": "same"}}}
        measure.compare_fallback(before, before)
        with self.assertRaisesRegex(RuntimeError, "fallback llvm"):
            measure.compare_fallback(before, before | {"llvm": {}})


if __name__ == "__main__":
    unittest.main()
