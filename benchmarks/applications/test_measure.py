"""Offline checks of the controls, expected outputs and measurement protocol."""
import csv
import tempfile
import unittest
from pathlib import Path

import measure as m


class Workloads(unittest.TestCase):
    def test_alternation(self):
        self.assertEqual([m.ordered(i) for i in range(1, 13)], ["ab", "ba"] * 6)

    def test_label_checksums_include_last_partial_page(self):
        self.assertEqual(m.label_sum("short", 500000), 5388890)
        self.assertEqual(m.label_sum("mixed", 500000), 14856142)
        self.assertEqual(m.label_sum("short", 500000, True), 5388349)
        self.assertEqual(m.label_sum("mixed", 500000, True), 14853924)

    def test_json_fixture_and_batch_sizes(self):
        self.assertEqual(m.wire(1), '[{"id":0,"name":"name 0","price":1.5,"tags":["a","bb","ccc"]}]')
        self.assertEqual(len(m.wire(200)), 12781)
        for case in m.cases(m.JSON):
            if case.name.startswith("roundtrip-"):
                n, iterations = case.b.args[-2:]
                self.assertEqual(n * iterations, 60000)
                if n == 200:
                    self.assertEqual(case.a, m.Job("original-json"))

    def test_unchanged_vectors_and_generated_variants(self):
        for name in m.VECTORS:
            original = (m.CONTROL / (name + ".liy")).read_text()
            self.assertEqual(m.vector_source(name, "push"), original)
            for method in m.METHODS:
                source = m.vector_source(name, method)
                self.assertIn(f'items = fill(items, 4000000, false, "{method}");', source)
                self.assertEqual(source.split("    let kept =")[1], original.split("    let kept =")[1])
                self.assertEqual("vec.reserve([], 4000000)" in source, name.startswith("pre"))
                verify = m.vector_source(name, method, verify=True)
                self.assertEqual("kept[i] != i" in verify, name.endswith("two"))

    def test_detect_control_drift(self):
        for text in ("missing", "x x"):
            with self.assertRaises(ValueError):
                m.replace_one(text, "x", "new")

    def test_edit_oracle(self):
        self.assertEqual(m.edited(0, "sequence"), 0)
        self.assertEqual(m.edited(1, "sequence"), 246)
        self.assertEqual(m.edited(4000000, "sequence"), 4000122)
        self.assertEqual(m.edited(515, "scattered"), -188631)

    def test_sample_validation(self):
        case = next(m.cases(m.LABELS))
        valid = m.parse_output(case, b"5388890\n11\n1\n")
        self.assertEqual(valid, {"checksum": 5388890, "build_ms": 11, "read_ms": 1})
        for output in (b"", b"0\n11\n1", b"5388890\n11", b"5388890\n-1\n1", b"5388890\n1\n1\n2"):
            with self.assertRaises(ValueError):
                m.parse_output(case, output)

    def test_distinct_measurement_cases(self):
        for study in m.STUDIES:
            cases = list(m.cases(study))
            self.assertEqual(len(cases), len({c.name for c in cases}))
            for case in cases:
                self.assertNotEqual(case.a, case.b)

    def test_reject_wrong_pair_order(self):
        # Exercise the same reader with temporary data, independent of a published run.
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp)
            study = m.JSON
            m.save(dest / "run.json", {
                "pairs": 12, "flags": list(m.OPT), "count_flags": list(m.COUNT),
                "harness_sha256": m.digest(Path(m.__file__)),
                "sources": {
                    study: m.digest(m.HERE / study / "workload.liy.in"),
                    "original-json": m.digest(m.ROOT / "benchmarks/speed/json.liy"),
                },
            })
            n = len(list(m.cases(study)))
            with (dest / "pairs.csv").open("w", newline="") as f:
                out = csv.writer(f)
                out.writerow(m.FIELDS)
                out.writerows([["encode-parse", 1, 1, "b"]] * (n * 24))
            (dest / "counts.csv").write_text("case\n" + "encode-parse\n" * (n * 2))
            with self.assertRaisesRegex(ValueError, "pair order"):
                m.audit(study, dest)


if __name__ == "__main__":
    unittest.main()
