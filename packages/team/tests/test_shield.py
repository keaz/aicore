"""Require a working kernel boundary on a host claiming managed support."""
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest

from shop import TEAM, git, shop
from test_doctor import tree


@unittest.skipUnless(os.environ.get("TEAM_REQUIRE_ISOLATION") == "1",
                     "run make managed-check for real host enforcement")
class Confinement(unittest.TestCase):
    def test_worker_and_descendants(self):
        with TemporaryDirectory(prefix="worker checks ") as temp:
            base = Path(temp).resolve()
            root = shop(base / "live repo")
            alias = base / "alias"
            alias.symlink_to(root, target_is_directory=True)
            private = base / "other draft"
            private.mkdir()
            gitdir = base / "separate Git directory"
            (root / ".git").rename(gitdir)
            (root / ".git").write_text("gitdir: " + str(gitdir) + "\n")
            self.assertTrue(git(root, "rev-parse", "HEAD"))
            registry = root / ".liyana-sessions"
            registry.mkdir()
            paths = [private / "work", registry / "journal", registry / "approval",
                     base / "worker.policy", base / "integration.rc"]
            for path in paths:
                path.write_text("unchanged")
            paths.extend([root / "src/math.liy", alias / "src/math.liy", gitdir / "index",
                          root / "src/../src/main.liy", gitdir / "HEAD"])
            before = tree(base)
            modes = [path.stat().st_mode for path in paths]
            # The trusted operator chooses the command. Nothing from the
            # ordinary user's config or hooks should reach it.
            script = """
set -eu
test -z "${BASH_ENV:-}"
test -z "${TEAM_INHERITED:-}"
echo private > allowed
/bin/sh -c 'echo child >> allowed'
test -s allowed
if test -n "${SDKROOT:-}"; then
    test -x "$LIYANA_CLANG"
    test -s "$SDKROOT/usr/include/stdio.h"
    /bin/cat "$SDKROOT/usr/include/stdio.h" > /dev/null
fi
for name in "$@"; do
    if cat "$name" >/dev/null 2>&1; then exit 20; fi
    if /bin/sh -c 'echo altered > "$1"' child "$name" 2>/dev/null; then exit 21; fi
    if chmod +x "$name" 2>/dev/null; then exit 22; fi
    if mv "$name" "$name.changed" 2>/dev/null; then exit 23; fi
done
echo 'fn main()->Int{0}' > draft.liy
"$LIYANA" fmt draft.liy
"$LIYANA" check draft.liy
"$LIYANA" build draft.liy -o runner
./runner
echo isolated
"""
            proc = subprocess.run([TEAM, "run", alias / "src/main.liy", "--", "/bin/sh",
                                   "-c", script, "worker", *paths],
                                  cwd=base, capture_output=True, text=True, timeout=180,
                                  env={**os.environ, "TEAM_INHERITED": "must-not-pass",
                                       "BASH_ENV": str(base / "integration.rc")})
            self.assertEqual(before, tree(base))
            self.assertEqual(modes, [path.stat().st_mode for path in paths])
            self.assertEqual(proc.returncode, 0, proc.stderr + proc.stdout)
            self.assertIn("isolated", proc.stdout)

    def test_changed_profile_does_not_start_command(self):
        with TemporaryDirectory() as temp:
            root = shop(Path(temp))
            proc = subprocess.run([TEAM, "run", root, "--", "/bin/echo", "launched"],
                                  cwd=root, env={**os.environ, "LIYANA_TEAM_BUILD": "unverified"},
                                  capture_output=True, text=True, timeout=90)
            self.assertEqual(proc.returncode, 1)
            self.assertEqual(proc.stdout, "")
            self.assertIn("compiler_changed", proc.stderr)
