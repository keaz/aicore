#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/aic-repro.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

# A copy, because another `cargo` command can replace `target/debug/aic` now.
AIC=("$(python3 "$ROOT_DIR/scripts/ci/example_programs.py" "$TMP_DIR/aic")")
# A copy counts as an installed compiler, which uses the `std` in the home folder.
export AIC_STD_ROOT="${AIC_STD_ROOT:-$ROOT_DIR/std}"

MANIFEST_A="$TMP_DIR/repro-a.json"
MANIFEST_B="$TMP_DIR/repro-b.json"

echo "repro-check: generating manifest A"
"${AIC[@]}" release manifest --root "$ROOT_DIR" --output "$MANIFEST_A" --source-date-epoch 1700000000 >/dev/null
echo "repro-check: generating manifest B"
"${AIC[@]}" release manifest --root "$ROOT_DIR" --output "$MANIFEST_B" --source-date-epoch 1700000000 >/dev/null

echo "repro-check: comparing manifests"
if ! diff -u "$MANIFEST_A" "$MANIFEST_B" >/dev/null; then
  echo "reproducibility check failed: manifests differ across identical runs" >&2
  diff -u "$MANIFEST_A" "$MANIFEST_B" >&2 || true
  exit 1
fi

echo "repro-check: verifying manifest"
"${AIC[@]}" release verify-manifest --root "$ROOT_DIR" --manifest "$MANIFEST_A" >/dev/null

echo "reproducibility check: ok"
