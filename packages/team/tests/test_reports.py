"""Verify the redacted installed-client records with Liyana. No clients run here."""
import hashlib
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest

from shop import TEAM, EDITS, git, shop


def digest(content):
    return hashlib.sha256(content).hexdigest()


def expected_shop(base, providers, omit_price):
    """Reconstruct edits and macOS file modes without consulting a candidate or a receipt."""
    files = base.copy()
    modes = dict.fromkeys(files, 0o644)
    for index, (name, old, new) in enumerate(EDITS):
        if omit_price and index % len(providers) == 0:
            continue
        assert files[name].count(old.encode()) == 1
        files[name] = files[name].replace(old.encode(), new.encode())
    for index, provider in enumerate(providers):
        if omit_price and index == 0:
            continue
        name = f"note-{index}.md"
        files[name] = f"worker {index}\n".encode()
        modes[name] = 0o600 if provider == "codex" else 0o644
    hashes = {name: digest(content) for name, content in files.items()}
    encoded = "\n".join(json.dumps(values, sort_keys=True, separators=(",", ":")) for values in (hashes, modes))
    return files, digest(encoded.encode())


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
        self.assertEqual(report["restart_draft"], hashlib.sha256(b"fn sample() -> Int {\n    7\n}\n").hexdigest())
        self.assertNotEqual(report["pair"], report["four"])
        self.assertEqual(set(report["rejected_trees"]), set("01234"))
        for key, rejected in report["rejected_trees"].items():
            self.assertNotEqual(rejected, report["managed_trees"][key])

    def test_control_files_modes_and_git_objects_match_all_rounds(self):
        groups = [json.loads(line) for line in self.groups.read_text().splitlines()]
        for number in range(5):
            records = [row for row in groups if row["case"] == number]
            self.assertEqual(len(records), 3)
            with TemporaryDirectory() as tmp:
                root = shop(Path(tmp) / "control", dirty=False)
                base = {str(p.relative_to(root)): p.read_bytes() for p in root.rglob("*")
                        if ".git" not in p.parts and p.suffix in (".liy", ".json", ".toml") and p.is_file()}
                providers = records[0]["providers"]
                _, refused = expected_shop(base, providers, True)
                accepted, tree = expected_shop(base, providers, False)
                changed = [name for name in accepted if base.get(name) != accepted[name]]
                self.assertEqual(len(changed), 3 + len(providers))
                for name in changed:
                    (root / name).write_bytes(accepted[name])
                git(root, "add", "--", *changed)
                expected = git(root, "write-tree").decode().strip()
                for row in records:
                    self.assertEqual(row["tree"], tree)
                    self.assertEqual(row["rejected_tree"], refused)
                    self.assertEqual(row["git_tree"], expected)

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
                    rejected([{k: v for k, v in row.items() if k != "incomplete_cart"} for row in rows])
                    rejected([{**row, "rejected_tree": row["tree"]} for row in rows])
                    problems += [dict(kind="live"), dict(case=9), dict(round=0), dict(concurrent=1), dict(grants=1),
                                 dict(incomplete_cart="approved"), dict(rejected_tree="1" * 64),
                                 dict(expected="0" * 64), dict(commits=2), dict(publications=0), dict(managed=False),
                                 dict(tree="0" * 64), dict(git_tree="0" * 40), dict(clients=["older version"] * 2)]
                for patch in problems:
                    with self.subTest(field=next(iter(patch)), restart=restart):
                        rejected([{**rows[0], **patch}, *rows[1:]])


if __name__ == "__main__":
    unittest.main()
