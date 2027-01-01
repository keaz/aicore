"""Check the session protocol with a pair of builds across the .liy migration."""
import argparse
import json
import os
from pathlib import Path
import sys
import tempfile

sys.dont_write_bytecode = True
from workflow import copy_example, prepare, run, sources


def check(root, before, after):
    os.environ["LIYANA"] = str(before.resolve(strict=True))
    copy_example(root)
    # Recreate the original package in this temporary directory.
    for path in sources(root):
        (root / path).rename((root / path).with_suffix(".aic"))
    manifest = root / "liyana.toml"
    manifest.write_text(manifest.read_text().replace("main.liy", "main.aic"))
    manifest.rename(root / "aic.toml")
    for patch in (root / "patches").glob("*.json"):
        patch.write_text(patch.read_text().replace(".liy", ".aic"))
    former = root / ".aic-sessions"
    former.mkdir()
    owners, old, _ = prepare(root)
    (root / "old.json").write_text(json.dumps(old["receipt"]))
    patch_file = "patches/price.json"
    legacy = json.loads((root / patch_file).read_text())
    legacy["receipt"] = run(root, "patch", "--preview", patch_file, "--protocol", "1.1")["receipt"]
    (root / "legacy.json").write_text(json.dumps(legacy))

    # Stop the old clients before moving the sources and live registry.
    os.environ["LIYANA"] = str(after.resolve(strict=True))
    current = root / ".liyana-sessions"
    registry = (former / "state.json").read_bytes()
    files = sources(root)
    manifest = (root / "aic.toml").read_bytes()
    dry = run(root, "migrate", ".", "--dry-run")
    if (not dry["dry_run"] or dry["conflicts"] or current.exists()
            or (former / "state.json").read_bytes() != registry
            or (root / "aic.toml").read_bytes() != manifest or sources(root) != files):
        raise RuntimeError("the migration preview failed or changed the project")
    moved = run(root, "migrate", ".")
    original = sources(root)
    expected = {Path(name).with_suffix(".liy").as_posix(): data for name, data in files.items()}
    if (moved["dry_run"] or moved["conflicts"] or moved["moves"] != dry["moves"]
            or former.exists() or (current / "state.json").read_bytes() != registry
            or (root / "aic.toml").exists() or not (root / "liyana.toml").is_file()
            or original != expected):
        raise RuntimeError("migration did not preserve the sources and active registry")
    context = run(root, "context", "--project", ".", "--for", "function", "price", "--protocol", "1.1")
    if (context["target"]["module"] != "shop.math" or context["target"]["name"] != "price"
            or context["revision"] == old["context_revision"]):
        raise RuntimeError("context did not see the migrated source")
    denied = run(root, "session", "lock", "acquire", owners["tax"], "--for", "price",
                 "--now-ms", "60", code=1)
    if denied["denied_by"] != owners["price"] or denied["target"]["file"] != "src/math.liy":
        raise RuntimeError("ownership changed during the source rename")
    legacy = run(root, "patch", "--apply", "legacy.json", "--protocol", "1.1", code=1)
    apply = ["session", "apply", "plan.json", "--request-id", "renamed", "--now-ms", "75"]
    stale = run(root, *apply, "--receipt", "old.json", code=1)
    if legacy["ok"] or stale["ok"] or sources(root) != original:
        raise RuntimeError("a receipt for the former path published edits")

    for patch in (root / "patches").glob("*.json"):
        patch.write_text(patch.read_text().replace(".aic", ".liy"))
    stale = run(root, *apply, "--receipt", "old.json", code=1)
    if (stale["ok"] or stale["error"]["kind"] != "operations_changed"
            or stale["error"]["recovery"] != "preview_again" or sources(root) != original):
        raise RuntimeError("updating patch paths reused a stale review")
    fresh = run(root, "session", "plan", "plan.json", "--groups", "--now-ms", "70")
    if fresh["revision"] == old["revision"] or not fresh["impact"]["complete"]:
        raise RuntimeError("migration did not refresh the affected inputs")
    (root / "fresh.json").write_text(json.dumps(fresh["receipt"]))
    result = run(root, *apply, "--receipt", "fresh.json")
    tests = run(root, "test", ".")
    if (result["published"] != sorted(original) or tests["passed"] != 1
            or set(sources(root)) != set(original)):
        raise RuntimeError("migrated plan did not publish just the reviewed sources")
    print(json.dumps({"migrated": True, "live_owner": denied["denied_by"], "stale": stale["error"]["kind"],
                      "published": result["published"], "passed": tests["passed"]}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path, help="compiler accepting the original .aic paths")
    parser.add_argument("after", type=Path, help="compiler accepting .liy and the existing registry")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        check(Path(temp), args.before, args.after)
