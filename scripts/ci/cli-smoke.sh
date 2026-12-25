#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/aic-smoke.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

# All steps use a copy of the compiler. A `cargo run` for each step would put a
# new file in the place of `target/debug/aic` each time, and a gate that starts
# the compiler in that moment, as in `make -j ci`, does not find it.
AIC=("$(python3 "$ROOT_DIR/scripts/ci/example_programs.py" "$TMP_DIR/aic")")
# A copy counts as an installed compiler, which uses the `std` in the home folder.
export AIC_STD_ROOT="${AIC_STD_ROOT:-$ROOT_DIR/std}"

if [[ "$(uname -s)" == "Linux" ]]; then
  SANDBOX_PROFILE="ci"
else
  SANDBOX_PROFILE="none"
fi

PROJECT_DIR="$TMP_DIR/demo"
MAIN_FILE="$PROJECT_DIR/src/main.aic"
APP_BIN="$PROJECT_DIR/app"
OBJ_ARTIFACT="$PROJECT_DIR/app.o"
LIB_ARTIFACT="$PROJECT_DIR/libapp.a"
DBG_BIN="$PROJECT_DIR/app-debug"
DOC_DIR="$PROJECT_DIR/docs/api"
REPRO_MANIFEST="$TMP_DIR/repro-manifest.json"
SBOM_JSON="$TMP_DIR/sbom.json"
PROVENANCE_JSON="$TMP_DIR/provenance.json"

"${AIC[@]}" init "$PROJECT_DIR" >/dev/null

# init output must already be canonical.
"${AIC[@]}" fmt --check "$MAIN_FILE"
"${AIC[@]}" check "$MAIN_FILE" >/dev/null
"${AIC[@]}" ir "$MAIN_FILE" --emit json >/dev/null
if "${AIC[@]}" check "$MAIN_FILE" --json --sarif >/dev/null 2>&1; then
  echo "expected usage error for --json + --sarif conflict" >&2
  exit 1
fi
"${AIC[@]}" build "$MAIN_FILE" -o "$APP_BIN" >/dev/null
"${AIC[@]}" build "$MAIN_FILE" --artifact obj -o "$OBJ_ARTIFACT" >/dev/null
"${AIC[@]}" build "$MAIN_FILE" --artifact lib -o "$LIB_ARTIFACT" >/dev/null
"${AIC[@]}" build "$MAIN_FILE" --debug-info -o "$DBG_BIN" >/dev/null
"${AIC[@]}" lock "$PROJECT_DIR" >/dev/null
"${AIC[@]}" check "$PROJECT_DIR" --offline >/dev/null
"${AIC[@]}" doc "$MAIN_FILE" -o "$DOC_DIR" >/dev/null
"${AIC[@]}" std-compat --check >/dev/null
"${AIC[@]}" release manifest --root "$ROOT_DIR" --output "$REPRO_MANIFEST" --source-date-epoch 1700000000 >/dev/null
"${AIC[@]}" release verify-manifest --root "$ROOT_DIR" --manifest "$REPRO_MANIFEST" >/dev/null
"${AIC[@]}" release sbom --root "$ROOT_DIR" --output "$SBOM_JSON" --source-date-epoch 1700000000 >/dev/null
AIC_SIGNING_KEY="cli-smoke-signing-key" "${AIC[@]}" release provenance --artifact "$APP_BIN" --sbom "$SBOM_JSON" --manifest "$REPRO_MANIFEST" --output "$PROVENANCE_JSON" --key-env AIC_SIGNING_KEY --key-id cli-smoke >/dev/null
AIC_SIGNING_KEY="cli-smoke-signing-key" "${AIC[@]}" release verify-provenance --provenance "$PROVENANCE_JSON" --key-env AIC_SIGNING_KEY >/dev/null
"${AIC[@]}" release policy --check >/dev/null
"${AIC[@]}" release security-audit --json >/dev/null
"${AIC[@]}" explain E2001 >/dev/null
"${AIC[@]}" contract --json >/dev/null
"${AIC[@]}" test examples/e7/harness --json >/dev/null
if "${AIC[@]}" check "examples/e7/diag_errors.aic" --sarif >"$TMP_DIR/diag.sarif"; then
  echo "expected diagnostics failure for diag_errors.aic" >&2
  exit 1
fi
python3 -m json.tool "$TMP_DIR/diag.sarif" >/dev/null

# The commands that agents run on a package whose files have `module` lines.
expect_json() {
  local condition="$1"
  shift
  if ! "${AIC[@]}" "$@" | python3 -c 'import json, sys
report = json.load(sys.stdin)
sys.exit(not eval(sys.argv[1]))' "$condition"; then
    echo "unexpected 'aic $*' output, expected: $condition" >&2
    exit 1
  fi
}
AGENT_PROJECT="examples/e7/agent_commands"
expect_json 'report["direct_callers"] == ["agent_commands.main.points", "agent_commands.users.child", "tests/users_test.aic::eighteen_is_adult"] and report["callers_complete"]' \
  impact adult "$AGENT_PROJECT"
expect_json 'report["ok"] and report["modules"] == ["agent_commands.main", "agent_commands.users"]' \
  validate-type 'Option[User]' --project "$AGENT_PROJECT"
# Nothing for `points`: an `if` that only selects a result is no condition of the argument.
expect_json '[entry["function"] for entry in report["suggestions"]] == ["adult", "child", "main", "older"]' \
  suggest-contracts "$AGENT_PROJECT" --json
expect_json '[f["name"] for file in report["files"] for f in file["functions"] if f["covered"]] == ["adult", "older"]' \
  coverage "$AGENT_PROJECT" --check --min 40

[[ -f "$OBJ_ARTIFACT" ]]
[[ -f "$LIB_ARTIFACT" ]]
[[ -f "$DBG_BIN" ]]
[[ -f "$PROJECT_DIR/aic.lock" ]]
[[ -f "$DOC_DIR/index.md" ]]
[[ -f "$DOC_DIR/api.json" ]]

"$APP_BIN" >"$TMP_DIR/direct.out"
DIRECT_RESULT="$(tr -d '\r' <"$TMP_DIR/direct.out" | tail -n 1)"
if [[ "$DIRECT_RESULT" != "10" ]]; then
  echo "unexpected direct binary output: '$DIRECT_RESULT'" >&2
  exit 1
fi

"${AIC[@]}" run "$MAIN_FILE" >"$TMP_DIR/run.out"
RUN_RESULT="$(tr -d '\r' <"$TMP_DIR/run.out" | tail -n 1)"
if [[ "$RUN_RESULT" != "10" ]]; then
  echo "unexpected 'aic run' output: '$RUN_RESULT'" >&2
  exit 1
fi

"${AIC[@]}" run "$MAIN_FILE" --sandbox "$SANDBOX_PROFILE" >"$TMP_DIR/run-sandbox.out"
SANDBOX_RESULT="$(tr -d '\r' <"$TMP_DIR/run-sandbox.out" | tail -n 1)"
if [[ "$SANDBOX_RESULT" != "10" ]]; then
  echo "unexpected 'aic run --sandbox $SANDBOX_PROFILE' output: '$SANDBOX_RESULT'" >&2
  exit 1
fi
