"""Verify the redacted installed-client records with Liyana. No clients run here."""
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest

from shop import TEAM


class OfflineReports(unittest.TestCase):
    def setUp(self):
        self.reports = Path(__file__).with_name("reports")
        self.groups = self.reports / "groups.jsonl"
        self.restarts = self.reports / "restarts.jsonl"

    def verify(self, groups, restarts, ok):
        proc = subprocess.run([TEAM, "verify-offline", groups, restarts], timeout=45, text=True, capture_output=True)
        self.assertEqual(proc.returncode, 0 if ok else 1)
        self.assertEqual(proc.stderr, "")
        self.assertNotIn("private-marker", proc.stdout)
        row = json.loads(proc.stdout)
        self.assertEqual(row["ok"], ok)
        return row

    def test_installed_records_are_offline_only(self):
        report = self.verify(self.groups, self.restarts, True)
        self.assertEqual(report["scope"], "installed-clients-offline")
        self.assertEqual(report["groups"], 15)
        self.assertEqual(report["group_launches"], 36)
        self.assertEqual(report["restart_launches"], 4)
        self.assertNotEqual(report["pair"], report["four"])

    def test_incomplete_mixed_and_duplicate_results_are_rejected(self):
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "check.jsonl"
            for restart in (False, True):
                source = self.restarts if restart else self.groups
                rows = [json.loads(line) for line in source.read_text().splitlines()]
                def rejected(records):
                    path.write_text("".join(json.dumps(r) + "\n" for r in records))
                    report = self.verify(self.groups if restart else path, path if restart else self.restarts, False)
                    self.assertEqual(report["error"]["recovery"], "repeat_offline_checks")
                rejected(rows[:-1])
                rejected(rows + rows[:1])
                rejected([rows[1], *rows[1:]])
                problems = [dict(private="private-marker"), dict(account_calls=1), dict(build="0" * 64),
                            dict(library="0" * 64), dict(catalog="0" * 64), dict(worktrees=2)]
                if restart:
                    problems += [dict(provider="other"), dict(live_formatter="passed"), dict(unchanged_index=False),
                                 dict(host_restart=False), dict(deliveries_recovered=0), dict(denied_targets=0)]
                else:
                    problems += [dict(kind="live"), dict(case=9), dict(round=0), dict(concurrent=1), dict(grants=1),
                                 dict(expected="0" * 64), dict(commits=2), dict(publications=0), dict(managed=False),
                                 dict(tree="0" * 64), dict(git_tree="0" * 40), dict(clients=["older version"] * 2)]
                for patch in problems:
                    with self.subTest(field=next(iter(patch)), restart=restart):
                        rejected([{**rows[0], **patch}, *rows[1:]])


if __name__ == "__main__":
    unittest.main()
