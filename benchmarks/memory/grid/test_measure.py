"""Check how measure.py constructs the controls and verifies the answers."""
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import measure


class GridTest(unittest.TestCase):
    def test_only_initial_capacities_change(self):
        for language, path in measure.ORIGINAL.items():
            source = path.read_text()
            reserved = measure.reserve(source, language)
            before = source.splitlines()
            after = reserved.splitlines()
            changed = [(a, b) for a, b in zip(before, after, strict=True) if a != b]
            self.assertEqual(len(changed), 6 if language == "aic" else 4)
            for a, b in changed:
                self.assertEqual(a.split(" = ")[0], b.split(" = ")[0])
                self.assertTrue(a.endswith(" = [];") or a.endswith(" = Vec::new();"))
                self.assertIn("with_capacity(", b)
            self.assertEqual(source.split("fn main()")[1], reserved.split("fn main()")[1])

    def test_template_keeps_the_matrix_and_recurrence(self):
        for language, path in measure.ORIGINAL.items():
            reserved = measure.reserve(path.read_text(), language)
            template = measure.with_template(reserved, language)
            self.assertEqual(template.split("fn distance(")[0], reserved.split("fn distance(")[0])
            recurrence = "for i in 1..=a.len"
            self.assertEqual(template.rsplit(recurrence, 1)[1], reserved.rsplit(recurrence, 1)[1])
            self.assertIn("row[0] = i", template)
            with self.assertRaises(ValueError):
                measure.with_template(template, language)

    def test_rejects_missing_or_ambiguous_edits(self):
        for language, path in measure.ORIGINAL.items():
            with self.assertRaises(ValueError):
                measure.reserve("", language)
            with self.assertRaises(ValueError):
                measure.reserve(path.read_text() * 2, language)

    def test_mismatched_answer_or_status_fails(self):
        for program, answer in (([sys.executable, "-c", "print(0)"], "1760"),
                                ([sys.executable, "-c", "raise SystemExit(1)"], "")):
            with self.assertRaises(RuntimeError):
                measure.execute(program, answer)

    def test_ratios_use_paired_rounds_without_warmup(self):
        # Grown values 1, 2 and 100 paired with 3, 2 and 400.
        # The median of within-round ratios is 3. The ratio of medians would be 1.5.
        observations = iter(((999, 999), (1, 3), (2, 2), (100, 400)))
        measured = []
        for i, (grown, reserved) in enumerate(observations):
            pair = [reserved, grown] if i % 2 else [grown, reserved]
            measured.extend(f"{n} 0 0" for n in pair)
        with (tempfile.TemporaryDirectory() as temp, patch.object(measure, "execute", side_effect=measured),
              patch("builtins.print")):
            out = Path(temp)
            measure.timing(out, {"flat": "17999970"}, 3)
            metrics = json.loads((out / "summary.json").read_text())["flat"]
            self.assertEqual(metrics["aic_reserved_over_grown"], {"min": 1, "median": 3, "max": 4})
            self.assertEqual(metrics["aic-grown"]["cpu_us"]["max"], 100)
            self.assertIsNone(metrics["aic-reserved"]["peak_rss"])


if __name__ == "__main__":
    unittest.main()
