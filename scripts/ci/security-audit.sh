#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/aic-security.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

# A copy, because another `cargo` command can replace `target/debug/aic` now.
AIC=("$(python3 "$ROOT_DIR/scripts/ci/example_programs.py" "$TMP_DIR/aic")")
# A copy counts as an installed compiler, which uses the `std` in the home folder.
export AIC_STD_ROOT="${AIC_STD_ROOT:-$ROOT_DIR/std}"

REPORT="$TMP_DIR/security-audit.json"
"${AIC[@]}" release security-audit --root "$ROOT_DIR" --json >"$REPORT"
python3 -m json.tool "$REPORT" >/dev/null

if ! python3 - <<'PY' "$REPORT"; then
import json, sys
path = sys.argv[1]
with open(path, 'r', encoding='utf-8') as fh:
    data = json.load(fh)
if not data.get('ok'):
    print('security audit failed:')
    for issue in data.get('issues', []):
        print(f'  - {issue}')
    raise SystemExit(1)
print('security audit: ok')
PY
  exit 1
fi
