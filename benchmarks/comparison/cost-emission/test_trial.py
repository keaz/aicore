"""Exercise the experiment's actual reader and recorder, without rebuilding the compiler."""
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

from overlay import prepare
from report import paired, retained, show

ROOT = Path(os.environ.get("LIYANA_REPO", Path(__file__).resolve().parents[3])).resolve()


class CostEmissionTests(unittest.TestCase):
    def test_emit_and_fallback(self):
        with tempfile.TemporaryDirectory(prefix="aic-cost-reader-") as directory:
            tmp = Path(directory)
            source = tmp / "compiler"
            prepare(ROOT, source)
            src = source / "src"
            # These two constants are the reader's only dependencies on codegen.
            constants = []
            for part, name in [("checked_proofs", "PROVED_CALL"), ("generator_memory", "PUT_OFF_LABEL")]:
                code = (src / "codegen" / (part + ".rs")).read_text()
                declarations = re.findall(rf"^pub\(crate\) const {name}: .*?;$", code, re.MULTILINE)
                self.assertEqual(len(declarations), 1, name)
                constants.extend(declarations)
            harness = src / "reader_tests.rs"
            harness.write_text("mod codegen {\n" + "\n".join(constants) +
                               '\n}\n#[path = "cost/llvm.rs"] mod llvm;\n')
            test = tmp / "reader-tests"
            subprocess.run(["rustc", "--edition=2021", "--test", "-A", "dead_code",
                            harness, "-o", test], check=True)
            cases = subprocess.check_output([test, "--list"], text=True)
            self.assertIn("disagreement_uses_the_reader", cases)
            self.assertIn("proofs_forward_edges", cases)
            subprocess.run([test], check=True)

    def test_count_only_the_buffers_that_coexist(self):
        shared = {"text": 100, "lines": 200, "metadata": 30}
        reader = dict(shared, read_module=20, read_mapping=10)
        trial = dict(shared, emitted_module=20, emitted_mapping=10)
        self.assertEqual(retained(reader), (330, 130))
        self.assertEqual(retained(trial), (360, 120))

    def test_missing_pairs_and_fallback_are_never_timed(self):
        row = {"input": "orders", "mode": "reader", "pair": 1}
        trial = dict(row, mode="trial")
        self.assertEqual(paired([trial, row], "orders"), [[row], [trial]])
        with self.assertRaisesRegex(ValueError, "incomplete"):
            paired([row], "orders")
        with self.assertRaisesRegex(ValueError, "duplicated"):
            paired([row, trial, trial], "orders")
        with self.assertRaisesRegex(ValueError, "fell back"):
            show({"differences": ["orders"]})

    def test_changed_reader_is_rejected_without_editing_it(self):
        with tempfile.TemporaryDirectory(prefix="aic-cost-drift-") as directory:
            tmp = Path(directory)
            source = tmp / "source"
            prepare(ROOT, source)
            path = source / "src/cost/llvm.rs"
            before = path.read_bytes()
            # A second application has no matching unmodified reader hooks.
            with self.assertRaisesRegex(ValueError, "in cost/llvm"):
                prepare(source, tmp / "again")
            self.assertEqual(path.read_bytes(), before)


if __name__ == "__main__":
    unittest.main()
