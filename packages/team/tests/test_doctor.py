"""Probe real binaries and verify the selected checkout stays byte-identical."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest

from shop import TEAM, shop, workflow


def tree(root):
    return {str(path.relative_to(root)): (
        os.readlink(path) if path.is_symlink() else
        hashlib.sha256(path.read_bytes()).hexdigest() if path.is_file() else None)
        for path in root.rglob("*")}


class Doctor(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory(prefix="admission ")
        self.addCleanup(tmp.cleanup)
        self.parent = Path(tmp.name).resolve()
        self.root = shop(self.parent / "my shop")
        self.compiler = Path(os.environ["LIYANA"]).resolve()
        self.environment = {key: value for key, value in os.environ.items()
                            if not key.startswith("LIYANA_TEAM_")}
        self.environment["LIYANA"] = str(self.compiler)

    def inspect(self, reason="", path=".", mode="--cooperative", **options):
        before = tree(self.root)
        result = subprocess.run([TEAM, "doctor", str(path), "--json", *([mode] if mode else [])],
                                cwd=self.root, env={**self.environment, **options},
                                timeout=90, capture_output=True, text=True)
        self.assertEqual(before, tree(self.root))
        self.assertEqual(result.returncode, int(bool(reason)), result.stdout + result.stderr)
        self.assertEqual(result.stderr, "")
        data = json.loads(result.stdout)
        self.assertEqual(data["check"]["reason"], reason, data)
        self.assertEqual(data["check"]["ready"], not reason)
        self.assertEqual(bool(data["remediation"]), bool(reason))
        return data

    def test_cli_and_daemon_match_from_nested_path_and_alias(self):
        view = self.inspect(path="src/main.liy")
        self.assertEqual(view["compiler"], str(self.compiler))
        self.assertEqual(view["build"], hashlib.sha256(self.compiler.read_bytes()).hexdigest())
        self.assertEqual(view["project"]["package_dir"], str(self.root))
        alias = self.parent / "other path"
        alias.symlink_to(self.root, target_is_directory=True)
        self.assertEqual(view, self.inspect(path=alias / "src"))
        self.assertFalse(any(p.name.startswith(".team-probe-") for p in self.parent.iterdir()))
        self.assertEqual(view, self.inspect(LIYANA_TEAM_BUILD=view["build"],
                                            LIYANA_TEAM_CATALOG=view["catalog"]))

    def test_legacy_names_and_registry(self):
        (self.root / "src/main.liy").rename(self.root / "src/main.aic")
        manifest = self.root / "liyana.toml"
        manifest.write_text(manifest.read_text().replace("main.liy", "main.aic"))
        manifest.rename(self.root / "aic.toml")
        old = self.root / ".aic-sessions"
        old.mkdir()
        state = old / "state.json"
        state.write_text('{"schema_version":5,"sessions":[],"locks":[]}')
        data = self.inspect(path="src/main.aic")
        self.assertEqual(data["project"]["registry"], str(old))
        (self.root / ".liyana-sessions").mkdir()
        self.inspect("divergent_registries")
        (self.root / ".liyana-sessions").rmdir()
        state.write_text('{"schema_version":123}')
        self.inspect("registry_format")
        (old / "pending-apply").mkdir()
        data = self.inspect("pending_publication")
        self.assertEqual(data["check"]["state"], "recovering")

    def test_mismatched_binaries_and_catalog(self):
        self.inspect("stale_catalog", LIYANA_TEAM_CATALOG="old")
        self.inspect("compiler_changed", LIYANA_TEAM_BUILD="old")
        self.inspect("daemon_mismatch", LIYANA_TEAM_DAEMON="/bin/false")
        self.inspect("stdlib_missing", LIYANA_STD_ROOT=str(self.parent / "absent"))
        self.inspect("compiler_unavailable", LIYANA=str(self.parent / "absent"))

    def test_same_display_version_lacks_second_command_group(self):
        old = self.parent / "aic"
        catalog = json.loads(subprocess.check_output(
            [self.compiler, "contract", "--json", "--accept-version", "1.2"]))
        for row in catalog["commands"]:
            if row["name"] == "session":
                row["stable_flags"] = [v for v in row["stable_flags"]
                                       if not v.startswith("subcommands:close")]
        self.assertTrue(any(c["name"] == "session" for c in catalog["commands"]))
        (self.parent / "legacy.json").write_text(json.dumps(catalog))
        old.write_text('#!/bin/sh\nif [ "$1" = contract ]; then cat "$CATALOG"; '
                       'else exec "$REAL" "$@"; fi\n')
        old.chmod(0o700)
        opts = dict(LIYANA=str(old), REAL=str(self.compiler),
                    CATALOG=str(self.parent / "legacy.json"),
                    LIYANA_STD_ROOT=self.environment.get("LIYANA_STD_ROOT", str(self.compiler.parents[2] / "std")))
        self.assertEqual(subprocess.check_output([old, "--version"], env={**self.environment, **opts}),
                         subprocess.check_output([self.compiler, "--version"]))
        self.inspect("session_contract", **opts)
        old.write_text('#!/bin/sh\nif [ "$1" = daemon ]; then exit 0; fi\nexec "$REAL" "$@"\n')
        self.inspect("daemon_protocol", **opts)

    def test_unsafe_layout_and_unverified_status(self):
        self.inspect("scratch_location", LIYANA_TEAM_SCRATCH=str(self.root / "src"))
        self.inspect("git_override", GIT_INDEX_FILE=str(self.root / ".git/index"))
        (self.root / ".liyana-sessions").symlink_to(self.parent, target_is_directory=True)
        self.inspect("unsafe_registry")
        (self.root / ".liyana-sessions").unlink()
        # The launch profile is mandatory in the platform suite. Inherited
        # sandboxes can prevent a second confinement layer in the offline suite.
        if os.environ.get("TEAM_REQUIRE_ISOLATION") == "1":
            self.assertTrue(self.inspect(mode="")["check"]["isolated"])
        result = subprocess.run([TEAM, "doctor", "--cooperative"], env=self.environment,
                                cwd=self.root, capture_output=True, timeout=90, text=True)
        self.assertEqual(result.returncode, 0)
        self.assertIn("cooperative (ready)", result.stdout)
        self.assertIn(str(self.root), result.stdout)

    def test_current_compiler_legacy_migration(self):
        subprocess.run(["python3", "-B", str(Path(workflow.__file__).with_name("migration.py")),
                        self.compiler, self.compiler], check=True, timeout=180, capture_output=True)


if __name__ == "__main__":
    unittest.main()
