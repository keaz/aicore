#!/usr/bin/env bash
set -euo pipefail

MODE="${1:-check}"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

ARTIFACT_DIR="$(mktemp -d "${TMPDIR:-/tmp}/liyana-examples.XXXXXX")"
# Every check runs this copy of the compiler: another `cargo` command, as in
# `make -j ci`, can put a new file in the place of `target/debug/liyana`, and a
# program that starts in that moment is not found.
LIYANA=("$ARTIFACT_DIR/liyana")
# A copy counts as an installed compiler, which uses the `std` in the home folder.
export LIYANA_STD_ROOT="${LIYANA_STD_ROOT:-${AIC_STD_ROOT:-$ROOT_DIR/std}}"
# How many checks run at the same time, as in example_programs.py.
MAX_JOBS="$(getconf _NPROCESSORS_ONLN)"
MAX_JOBS="${LIYANA_GATE_JOBS:-$(( MAX_JOBS < 8 ? MAX_JOBS : 8 ))}"
if (( MAX_JOBS < 1 )); then
  MAX_JOBS=1
fi
job_count=0
finished_jobs=0

stop() {
  local job
  for job in $(jobs -pr); do
    kill -KILL -- "-$job" "$job" 2>/dev/null || true
  done
  rm -rf "$ARTIFACT_DIR"
}
trap stop EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
# Per-run scratch files live under ARTIFACT_DIR so concurrent runs from other
# checkouts or worktrees never read each other's output.
EXAMPLE_OUT="$ARTIFACT_DIR/example.out"
EXAMPLE_ERR="$ARTIFACT_DIR/example.err"
INCLUDE_PROTOCOL_EXAMPLES="${LIYANA_INCLUDE_PROTOCOL_EXAMPLES:-0}"

# What `example_results.py` reads from `example-results.txt`: a line with the kind, the path and
# the text for each check. A new example needs a line there, and nothing in this script.
RESULTS="$ARTIFACT_DIR/results"

build_compiler() {
  local target_dir
  cargo build --quiet --locked --bin liyana
  target_dir="$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
  cp "$target_dir/debug/liyana" "$ARTIFACT_DIR/liyana"
}

# Starts a check, a function of this script with its arguments, next to the
# others that run. Each one has its own scratch files, and is its own process
# group, so `stop` also ends the programs that it started.
in_parallel() {
  while (( $(jobs -pr | wc -l) >= MAX_JOBS )); do
    sleep 0.05
  done
  job_count=$((job_count + 1))
  local dir="$ARTIFACT_DIR/jobs/$job_count"
  mkdir -p "$dir/tmp"
  # On macOS the end of another check can interrupt this: "Interrupted system call".
  local try
  for try in 1 2 3 4 5; do
    if echo "$*" >"$dir/command"; then break; fi
    [ "$try" -lt 5 ]
  done
  {
    set -m
    (
      export TMPDIR="$dir/tmp"
      EXAMPLE_OUT="$dir/example.out"
      EXAMPLE_ERR="$dir/example.err"
      "$@"
      rm -rf "$dir/tmp"
      touch "$dir/passed"
    ) </dev/null >"$dir/log" 2>&1 &
    set +m
  } 2>/dev/null # On macOS, Bash sometimes says "child setpgid" here.
}

# Waits for the checks that `in_parallel` started, and prints what they printed.
finish_jobs() {
  local failed=0
  local dir
  wait
  while (( finished_jobs < job_count )); do
    finished_jobs=$((finished_jobs + 1))
    dir="$ARTIFACT_DIR/jobs/$finished_jobs"
    cat "$dir/log" >&2
    if [[ ! -f "$dir/passed" ]]; then
      echo "failed: $(<"$dir/command")" >&2
      failed=$((failed + 1))
    fi
  done
  if (( failed > 0 )); then
    echo "$failed example checks failed" >&2
    exit 1
  fi
}

# Starts a check for each line of `example-results.txt` with this kind.
each_result() {
  local wanted="$1"
  local check="$2"
  local kind path text
  while IFS=$'\t' read -r kind path text; do
    if [[ "$kind" == "$wanted" ]]; then
      in_parallel "$check" "$path" ${text:+"$text"}
    fi
  done <"$RESULTS"
}

check_format() {
  "${LIYANA[@]}" fmt "$1" --check
}

check_fmt_roundtrip() {
  local file="$1"
  local copy="$ARTIFACT_DIR/fmt-roundtrip/${file//\//__}"
  mkdir -p "$ARTIFACT_DIR/fmt-roundtrip"
  cp "$file" "$copy"
  if ! "${LIYANA[@]}" fmt "$copy" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "liyana fmt failed for: $file" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  if ! "${LIYANA[@]}" fmt "$copy" --check >/dev/null 2>"$EXAMPLE_ERR"; then
    echo "liyana fmt is not idempotent for: $file" >&2
    exit 1
  fi
  python3 - "$file" "$copy" <<'PY'
import pathlib, sys

def comments(path):
    out = []
    for line in pathlib.Path(path).read_text().splitlines():
        in_string = False
        idx = 0
        while idx < len(line):
            ch = line[idx]
            if ch == "\\" and in_string:
                idx += 2
                continue
            if ch == '"':
                in_string = not in_string
            elif not in_string and line.startswith("//", idx):
                out.append(line[idx:].rstrip())
                break
            idx += 1
    return sorted(out)

before, after = comments(sys.argv[1]), comments(sys.argv[2])
if before != after:
    raise SystemExit(f"liyana fmt changed comments in {sys.argv[1]}: {len(before)} -> {len(after)}")
if "<?>" in pathlib.Path(sys.argv[2]).read_text():
    raise SystemExit(f"liyana fmt printed an internal type marker for {sys.argv[1]}")
PY
}

check_run_fail() {
  local file="$1"
  local marker="$2"
  if "${LIYANA[@]}" run "$file" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "expected run failure but passed: $file" >&2
    exit 1
  fi
  if ! grep -q "$marker" "$EXAMPLE_ERR" && ! grep -q "$marker" "$EXAMPLE_OUT"; then
    echo "expected contract failure marker not found for: $file" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
}

check_run_success() {
  local file="$1"
  # An example that reads must not wait for the person who started this script.
  if ! "${LIYANA[@]}" run "$file" </dev/null >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "expected run success but failed: $file" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
}

expect_run_value() {
  in_parallel check_run_value "$@"
}

check_run_value() {
  local file="$1"
  local expected="$2"
  # Keeps standard error out of the log: `catch_many_panics.liy` writes 10,000 lines.
  check_run_success "$file"
  local got
  got="$(tr -d '\r' <"$EXAMPLE_OUT" | tail -n 1)"
  if [[ "$got" != "$expected" ]]; then
    echo "unexpected output for $file: expected '$expected' got '$got'" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
}

# `liyana review` for a change from `<folder>/base` to `<folder>/candidate` prints
# `<folder>/review.txt`. The other arguments are options of `liyana review`. The names of the
# commits and the ids are left out, because they depend on the time and on the texts of the
# report.
expect_review() {
  in_parallel check_review "$@"
}

check_review() {
  local name="$1"
  shift
  local example="$PWD/$name"
  local folder="$TMPDIR/review"
  local code=0
  cp -R "$example/base" "$folder"
  # The checks can run in a hook of git, which names the repository of the compiler.
  unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX
  export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
  (
    cd "$folder"
    git init --quiet
    git add --all
    git -c user.name=example -c user.email=example@example.invalid \
      commit --quiet --message "Version 0.1.0"
    cp -R "$example/candidate/." .
    "${LIYANA[@]}" review --base HEAD "$@"
  ) >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR" || code=$?
  if [[ "$code" != 1 ]]; then
    echo "expected exit code 1, got $code: liyana review $name $*" >&2
    cat "$EXAMPLE_OUT" "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  if ! tr -d '\r' <"$EXAMPLE_OUT" | grep -v -E '^ +(base|candidate|id): ' | diff "$example/review.txt" - >&2; then
    echo "unexpected review of $name" >&2
    exit 1
  fi
}

# Makes the repository of `examples/pkg/git_dependency`, as its README.md says, and runs
# `liyana lock` and then `liyana` with the arguments. The last line of the output is `expected`.
check_git_dependency() {
  local expected="$1"
  shift
  local folder="$TMPDIR/git_dependency"
  cp -R examples/pkg/git_dependency "$folder"
  # The checks can run in a hook of git, which names the repository of the compiler.
  unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX
  export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 LIYANA_HOME="$TMPDIR/home"
  (
    cd "$folder/greeting"
    git init --quiet
    git add --all
    git -c user.name=example -c user.email=example@example.invalid \
      commit --quiet --message "Version 0.1.0"
    git tag v0.1.0
  )
  cd "$folder/app"
  "${LIYANA[@]}" lock >"$EXAMPLE_OUT"
  local got
  got="$("${LIYANA[@]}" "$@" | tail -n 1)"
  if [[ "$got" != "$expected" ]]; then
    echo "unexpected output of \`liyana $*\` in git_dependency: expected '$expected' got '$got'" >&2
    exit 1
  fi
}

# `liyana check --report-shares` prints what the file next to the example has.
expect_share_report() {
  in_parallel check_share_report "$@"
}

check_share_report() {
  local file="$1"
  local expected="${file%.*}.report.txt"
  if ! "${LIYANA[@]}" check --report-shares "$file" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "expected check success but failed: $file" >&2
    cat "$EXAMPLE_OUT" "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  # The report has absolute paths.
  if ! tr -d '\r' <"$EXAMPLE_OUT" | sed 's|^[^ ].*/examples/|examples/|' | diff "$expected" - >&2; then
    echo "unexpected share report for $file" >&2
    exit 1
  fi
}

# `liyana check --report-ownership` prints what the file next to the example has.
expect_ownership_report() {
  in_parallel check_ownership_report "$@"
}

check_ownership_report() {
  local file="$1"
  local expected="${file%.*}.report.txt"
  if ! "${LIYANA[@]}" check --report-ownership "$file" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "expected check success but failed: $file" >&2
    cat "$EXAMPLE_OUT" "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  if ! tr -d '\r' <"$EXAMPLE_OUT" | diff "$expected" - >&2; then
    echo "unexpected ownership report for $file" >&2
    exit 1
  fi
}

# `liyana diff --ownership` for the reports of `<name>_v1.liy` and `<name>_v2.liy` prints
# `<name>.txt`.
expect_ownership_diff() {
  in_parallel check_ownership_diff "$@"
}

check_ownership_diff() {
  local name="$1"
  local version
  for version in v1 v2; do
    if ! "${LIYANA[@]}" check --report-ownership=full --json "${name}_$version.liy" >"$EXAMPLE_OUT.$version" 2>"$EXAMPLE_ERR"; then
      echo "expected check success but failed: ${name}_$version.liy" >&2
      cat "$EXAMPLE_OUT.$version" "$EXAMPLE_ERR" >&2 || true
      exit 1
    fi
  done
  if ! "${LIYANA[@]}" diff --ownership --before "$EXAMPLE_OUT.v1" --after "$EXAMPLE_OUT.v2" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "expected two reports that fit: $name" >&2
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  if ! tr -d '\r' <"$EXAMPLE_OUT" | diff "$name.txt" - >&2; then
    echo "unexpected comparison of the reports for $name" >&2
    exit 1
  fi
}

# `liyana diff --behavior` for `<name>_v1.liy` and `<name>_v2.liy` prints `<name>.txt`. With
# `--fail-on-difference` it fails.
#
# The line about `z3` is left out, because not each computer has it. So the example has no
# function that `z3` proves.
expect_behavior_diff() {
  in_parallel check_behavior_diff "$@"
}

check_behavior_diff() {
  local name="$1"
  local code=0
  "${LIYANA[@]}" diff --behavior "${name}_v1.liy" "${name}_v2.liy" --fail-on-difference >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR" || code=$?
  if [[ "$code" != 1 ]]; then
    echo "expected exit code 1, got $code: liyana diff --behavior $name" >&2
    cat "$EXAMPLE_OUT" "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  if ! tr -d '\r' <"$EXAMPLE_OUT" | grep -v '^solver: ' | diff "$name.txt" - >&2; then
    echo "unexpected comparison of the results for $name" >&2
    exit 1
  fi
}

# `check_costs_of_patch.py` refuses the patch `later_read.json` of a project, and with
# `repair.json` after it, it prints `costs.txt`.
expect_costs_of_patches() {
  in_parallel check_costs_of_patches "$@"
}

check_costs_of_patches() {
  local project="$1"
  local script="examples/agent/check_costs_of_patch.py"
  local slower="$project/patches/later_read.json"
  local code=0
  python3 "$script" "${LIYANA[0]}" "$project" "$slower" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR" || code=$?
  if [[ $code -ne 1 ]] || ! grep -q "is worse" "$EXAMPLE_OUT"; then
    echo "expected a patch that costs more: $slower" >&2
    cat "$EXAMPLE_OUT" "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  if ! python3 "$script" "${LIYANA[0]}" "$project" "$slower" "$project/patches/repair.json" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "expected the costs before the patches: $project" >&2
    cat "$EXAMPLE_OUT" "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  if ! tr -d '\r' <"$EXAMPLE_OUT" | diff "$project/costs.txt" - >&2; then
    echo "unexpected costs of the patches for $project" >&2
    exit 1
  fi
}

# Runs `liyana <command> [path]` inside a directory of an example project, so its
# entry path is relative to that directory. No path means the default entry.
expect_output_in_dir() {
  in_parallel check_output_in_dir "$@"
}

check_output_in_dir() {
  local dir="$1"
  local expected="$2"
  shift 2
  local out
  if ! out="$(cd "$dir" && "${LIYANA[@]}" "$@" 2>"$EXAMPLE_ERR")"; then
    echo "expected success but failed in $dir: liyana $*" >&2
    printf '%s\n' "$out" >&2
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  if [[ "$out" != "$expected" ]]; then
    echo "unexpected output in $dir: liyana $*" >&2
    printf 'expected: %s\nactual: %s\n' "$expected" "$out" >&2
    exit 1
  fi
}

# Every relative way to name the entry file finds the project root (#521).
expect_relative_entry_paths() {
  local command="$1"
  local expected="$2"
  local project="examples/core/relative_entry_paths"
  expect_output_in_dir "$project" "$expected" "$command"
  expect_output_in_dir "$project" "$expected" "$command" src/main.liy
  expect_output_in_dir "$project" "$expected" "$command" ./src/main.liy
  expect_output_in_dir "$project" "$expected" "$command" .
  expect_output_in_dir "$project/src" "$expected" "$command" main.liy
  expect_output_in_dir "$project/lib" "$expected" "$command" ../src/main.liy
}

check_run_exit_code() {
  local file="$1"
  local expected="$2"
  local binary="$TMPDIR/$(basename "${file%.*}").exit_check"
  "${LIYANA[@]}" build "$file" -o "$binary" >"$EXAMPLE_OUT"
  set +e
  "$binary" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"
  local got=$?
  set -e
  if [[ "$got" != "$expected" ]]; then
    echo "unexpected exit code for $file: expected '$expected' got '$got'" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
}

# The exit code of the program, also when it says that something is wrong.
expect_program_exit_code() {
  local expected="$1"
  local got=0
  shift
  "${LIYANA[@]}" run --propagate-exit-code "$@" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR" || got=$?
  if [[ "$got" != "$expected" ]] || grep -q "is from \`aic\`" "$EXAMPLE_ERR"; then
    echo "unexpected exit code for $*: expected '$expected' got '$got'" >&2
    cat "$EXAMPLE_OUT" "$EXAMPLE_ERR" >&2
    exit 1
  fi
}

expect_build_artifact() {
  in_parallel check_build_artifact "$@"
}

check_build_artifact() {
  local file="$1"
  local artifact="$2"
  local out="$3"
  "${LIYANA[@]}" build "$file" --artifact "$artifact" -o "$out" >/dev/null
  if [[ ! -f "$out" ]]; then
    echo "expected artifact missing: $out" >&2
    exit 1
  fi
}

# A program with `--debug-info` that panics. Its trace has the lines in `want`.
expect_trace() {
  in_parallel check_trace "$@"
}

check_trace() {
  local file="$1"
  local want="$2"
  local program out code=0
  program="$ARTIFACT_DIR/trace_$(basename "$(dirname "$(dirname "$file")")")"
  "${LIYANA[@]}" build "$file" --debug-info -o "$program" >/dev/null
  # The program panics, so it ends with 1.
  LIYANA_BACKTRACE=1 "$program" >/dev/null 2>"$EXAMPLE_ERR" || code=$?
  out="$(sed -n 's/^ *at //p' "$EXAMPLE_ERR" | tr '\n' ' ')"
  if (( code != 1 )); then
    echo "$file ended with $code and not with 1" >&2
    exit 1
  fi
  if [[ "$out" != "$want " ]]; then
    echo "unexpected trace of $file: $out" >&2
    exit 1
  fi
}

# A C program `<path>.c` that calls the library `<path>.liy`.
expect_c_program() {
  in_parallel check_c_program "$@"
}

check_c_program() {
  local path="$1"
  local want="$2"
  local name out
  name="$(basename "$path")"
  "${LIYANA[@]}" build "$path.liy" --artifact lib -o "$ARTIFACT_DIR/lib$name.a" >/dev/null
  clang "$path.c" "$ARTIFACT_DIR/lib$name.a" -pthread -lm -o "$ARTIFACT_DIR/$name"
  out="$("$ARTIFACT_DIR/$name" | tr '\n' ' ')"
  if [[ "$out" != "$want " ]]; then
    echo "unexpected output of $path.c: $out" >&2
    exit 1
  fi
}

expect_file_exists() {
  local path="$1"
  if [[ ! -f "$path" ]]; then
    echo "expected file missing: $path" >&2
    exit 1
  fi
}

wasm_target_unavailable() {
  local err_file="$1"
  local stderr_lower
  stderr_lower="$(tr '[:upper:]' '[:lower:]' <"$err_file")"
  if [[ "$stderr_lower" == *"failed to locate a working clang toolchain"* ]] || [[ "$stderr_lower" == *"set aic_clang to a valid clang binary"* ]] || [[ "$stderr_lower" == *"clang toolchain"* ]]; then
    return 0
  fi
  if [[ "$stderr_lower" != *"wasm32-unknown-unknown"* ]]; then
    return 1
  fi
  if [[ "$stderr_lower" == *"no available targets"* ]] || [[ "$stderr_lower" == *"unknown target"* ]] || [[ "$stderr_lower" == *"unable to create target"* ]] || [[ "$stderr_lower" == *"is not a valid target"* ]] || [[ "$stderr_lower" == *"unsupported option"* ]]; then
    return 0
  fi
  return 1
}

expect_wasm_magic() {
  local path="$1"
  python3 - "$path" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
b = p.read_bytes()
if len(b) < 4 or b[:4] != b"\x00asm":
    raise SystemExit(f"missing wasm magic bytes: {p}")
PY
}

expect_wasm_contains() {
  local path="$1"
  local symbol="$2"
  python3 - "$path" "$symbol" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
needle = sys.argv[2].encode("utf-8")
if needle not in p.read_bytes():
    raise SystemExit(f"expected symbol '{sys.argv[2]}' in {p}")
PY
}

validate_wasm_manifest() {
  local manifest="$1"
  local expected_output="$2"
  python3 - "$manifest" "$expected_output" <<'PY'
import json, pathlib, sys
manifest = pathlib.Path(sys.argv[1])
data = json.loads(manifest.read_text())
if data.get("target") != "wasm32":
    raise SystemExit(f"manifest target mismatch: {data.get('target')!r}")
if data.get("artifact_kind") != "exe":
    raise SystemExit(f"manifest artifact kind mismatch: {data.get('artifact_kind')!r}")
# The paths start at the folder of the manifest.
actual = (manifest.parent / data.get("output_path", "")).resolve()
expected = pathlib.Path(sys.argv[2]).resolve()
if actual != expected:
    raise SystemExit(f"manifest output path mismatch: {actual!s} != {expected!s}")
PY
}

run_wasm_with_node() {
  local wasm="$1"
  local harness="$ARTIFACT_DIR/wasm-node-runner.js"
  cat >"$harness" <<'JS'
const fs = require("fs");

async function main() {
  const bytes = fs.readFileSync(process.argv[2]);
  let printed = 0;
  const env = new Proxy(
    {
      aic_rt_print_str: () => { printed += 1; },
      aic_rt_print_int: () => { printed += 1; },
      aic_rt_env_set_args: () => {},
    },
    {
      get(target, prop) {
        if (!(prop in target)) {
          target[prop] = () => 0;
        }
        return target[prop];
      },
    },
  );
  const { instance } = await WebAssembly.instantiate(bytes, { env });
  const fn = instance.exports.aic_main || instance.exports.main;
  if (typeof fn !== "function") {
    throw new Error("missing exported entry function (aic_main/main)");
  }
  const result = fn();
  if (result !== 0 && result !== 0n) {
    throw new Error(`unexpected wasm return value: ${result}`);
  }
  if (printed === 0) {
    throw new Error("expected print import to be invoked");
  }
}

main().catch((err) => {
  console.error(err && err.stack ? err.stack : String(err));
  process.exit(1);
});
JS
  node "$harness" "$wasm" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"
}

run_pure_wasm_with_wasmtime() {
  local source="$ARTIFACT_DIR/wasm_pure_probe.liy"
  local wasm="$ARTIFACT_DIR/wasm_pure_probe.wasm"
  cat >"$source" <<'LIYANA'
fn main() -> Int {
    0
}
LIYANA
  if ! "${LIYANA[@]}" build "$source" --target wasm32 -o "$wasm" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    return 1
  fi
  wasmtime --invoke aic_main "$wasm" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"
}

validate_wasm_example() {
  local file="examples/interop/wasm_hello_world.liy"
  local wasm="$ARTIFACT_DIR/wasm_hello_world.wasm"
  local manifest="$ARTIFACT_DIR/wasm_hello_world.build.json"
  if ! "${LIYANA[@]}" build "$file" --target wasm32 -o "$wasm" --manifest "$manifest" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    if wasm_target_unavailable "$EXAMPLE_ERR"; then
      echo "note: skipping wasm example validation (toolchain lacks wasm32 prerequisites)" >&2
      return 0
    fi
    echo "wasm example build failed: $file" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi

  expect_file_exists "$wasm"
  expect_file_exists "$manifest"
  expect_wasm_magic "$wasm"
  expect_wasm_contains "$wasm" "aic_rt_print_str"
  validate_wasm_manifest "$manifest" "$wasm"

  if command -v node >/dev/null 2>&1; then
    if run_wasm_with_node "$wasm"; then
      return 0
    fi
    echo "node wasm runtime validation failed for $file" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi

  if command -v wasmtime >/dev/null 2>&1; then
    if run_pure_wasm_with_wasmtime; then
      return 0
    fi
    echo "wasmtime wasm runtime validation failed" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi

  echo "note: wasm runtime engine unavailable; validated artifact bytes and imports only" >&2
}


expect_verify_intrinsics_pass() {
  in_parallel check_verify_intrinsics_pass "$@"
}

check_verify_intrinsics_pass() {
  local target="$1"
  if ! "${LIYANA[@]}" verify-intrinsics "$target" --json >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "expected verify-intrinsics success but failed: $target" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  python3 -m json.tool "$EXAMPLE_OUT" >/dev/null
  if ! grep -q '"ok": true' "$EXAMPLE_OUT"; then
    echo "verify-intrinsics success report missing ok=true: $target" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    exit 1
  fi
}

expect_verify_intrinsics_fail() {
  in_parallel check_verify_intrinsics_fail "$@"
}

check_verify_intrinsics_fail() {
  local target="$1"
  local marker="$2"
  if "${LIYANA[@]}" verify-intrinsics "$target" --json >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "expected verify-intrinsics failure but passed: $target" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  python3 -m json.tool "$EXAMPLE_OUT" >/dev/null
  if ! grep -q "$marker" "$EXAMPLE_OUT"; then
    echo "verify-intrinsics failure marker not found for $target: $marker" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
}

python3 scripts/ci/example_results.py >"$RESULTS"
build_compiler
case "$MODE" in
  check)
    # Every example file passes `liyana check` or is listed, with its codes, in
    # scripts/ci/example-check-failures.txt. It also checks the projects in
    # example-results.txt, and compares both lists.
    python3 scripts/ci/examples-check-all.py "${LIYANA[0]}" --jobs "$MAX_JOBS"
    expect_relative_entry_paths check "check: ok"
    expect_share_report "examples/core/ownership_shares.liy"
    expect_share_report "examples/core/hidden_copies.liy"
    expect_ownership_report "examples/core/ownership_report.liy"
    expect_ownership_diff "examples/e7/ownership_diff"
    expect_ownership_diff "examples/e7/ownership_diff_closures"
    expect_behavior_diff "examples/e7/behavior_diff"
    expect_review "examples/e7/review"
    expect_review "examples/e7/bug_fix" --bug-fix
    each_result formatted check_format
    each_result fmt check_fmt_roundtrip
    expect_verify_intrinsics_pass "std"
    expect_verify_intrinsics_pass "examples/verify/intrinsics/valid_bindings.liy"
    expect_verify_intrinsics_fail "examples/verify/intrinsics/invalid_bindings.liy" "signature_mismatch"
    expect_verify_intrinsics_fail "examples/verify/intrinsics/invalid_bindings.liy" "missing_lowering"
    in_parallel validate_wasm_example
    in_parallel check_git_dependency "check: ok" check --offline .
    finish_jobs
    ;;
  run)
    # The first build starts with an empty cache, as on a new computer.
    export LIYANA_BUILD_CACHE="$ARTIFACT_DIR/build-cache"
    in_parallel check_git_dependency "Hello, Ada!" run --offline .
    each_result prints check_run_value
    each_result exits check_run_exit_code
    each_result runs check_run_success
    expect_program_exit_code 0 "examples/io/exit_codes.liy" -- key "a key"
    expect_program_exit_code 1 "examples/io/exit_codes.liy" -- key "a lock"
    expect_program_exit_code 2 "examples/io/exit_codes.liy" --release
    optimized_out="$("${LIYANA[@]}" run "examples/core/opt_levels_demo.liy" -O1 | tr -d '\r' | tail -n 1)"
    if [[ "$optimized_out" != "42" ]]; then
      echo "unexpected output for examples/core/opt_levels_demo.liy with -O1: got '$optimized_out'" >&2
      exit 1
    fi
    expect_relative_entry_paths run "42"
    expect_build_artifact "examples/core/fstring_without_imports.liy" "obj" "$ARTIFACT_DIR/fstring_without_imports.o"
    if command -v clang >/dev/null 2>&1; then
      clang -O0 -c "examples/io/ffi_string_view_demo/native/ffi_string_view.c" -o "examples/io/ffi_string_view_demo/native/ffi_string_view.o"
      expect_run_value "examples/io/ffi_string_view_demo" "8"
    fi
    if command -v clang >/dev/null 2>&1; then
      clang -O0 -c "examples/io/ffi_string_view_return_demo/native/ffi_string_return.c" -o "examples/io/ffi_string_view_return_demo/native/ffi_string_return.o"
      expect_run_value "examples/io/ffi_string_view_return_demo" "8"
    fi
    if [[ "$INCLUDE_PROTOCOL_EXAMPLES" == "1" ]]; then
      expect_run_value "examples/crypto/pg_scram_auth.liy" "42"
      expect_run_value "examples/io/postgres_tls_scram_reference.liy" "42"
    fi
    # The commands from here on change example folders, or read what another
    # one wrote, so they run one after another.
    finish_jobs
    "${LIYANA[@]}" lock "examples/e6/pkg_app" >/dev/null
    "${LIYANA[@]}" check "examples/e6/pkg_app" --offline >/dev/null
    if "${LIYANA[@]}" check "examples/e7/diag_errors.liy" --sarif >"$ARTIFACT_DIR/diag_errors.sarif"; then
      echo "expected sarif check failure but passed: examples/e7/diag_errors.liy" >&2
      exit 1
    fi
    python3 -m json.tool "$ARTIFACT_DIR/diag_errors.sarif" >/dev/null
    "${LIYANA[@]}" explain "E2001" >/dev/null
    if "${LIYANA[@]}" explain "E9999" >"$EXAMPLE_OUT"; then
      echo "expected explain unknown-code failure but passed" >&2
      exit 1
    fi
    "${LIYANA[@]}" contract --json >"$EXAMPLE_OUT"
    python3 -m json.tool "$EXAMPLE_OUT" >/dev/null
    "${LIYANA[@]}" context --project "examples/e7/context_query" --for function process_user --depth 2 --limit 3 --json >"$ARTIFACT_DIR/context_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/context_report.json" >/dev/null
    grep -q '"phase": "context"' "$ARTIFACT_DIR/context_report.json"
    # All callers of a function, one on each page.
    python3 examples/agent/all_callers.py "${LIYANA[0]}" "examples/e7/context_query" process_user 2 1 >"$ARTIFACT_DIR/all_callers.txt"
    diff - "$ARTIFACT_DIR/all_callers.txt" <<'EOF'
1 demo.context.app.orchestrate
1 demo.context.tests.test_process_user_ok
2 demo.context.app.main
EOF
    # A patch that makes a program slower and keeps its result, and then its repair.
    expect_costs_of_patches "examples/e7/ownership_patch"
    "${LIYANA[@]}" query --project "examples/e7/symbol_query" --kind function --name 'validate*' --module demo.search --effects io --has-contract --generic-over T --limit 10 --json >"$ARTIFACT_DIR/query_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/query_report.json" >/dev/null
    "${LIYANA[@]}" symbols --project "examples/e7/symbol_query" --json >"$ARTIFACT_DIR/symbols_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/symbols_report.json" >/dev/null
    "${LIYANA[@]}" suggest-contracts "examples/e7/suggest_contracts_demo.liy" --json >"$ARTIFACT_DIR/suggested_contracts.json"
    python3 - "$ARTIFACT_DIR/suggested_contracts.json" <<'PY'
import json
import sys

with open(sys.argv[1], encoding="utf-8") as report:
    suggestions = json.load(report)["suggestions"]
clauses = {
    entry["function"]: [clause["expr"] for clause in entry["suggested_requires"]]
    for entry in suggestions
}
found = {name: exprs for name, exprs in clauses.items() if exprs}
expected = {"bounded_index": ["idx < limit", "idx >= 0"], "guard": ["depth <= 200"]}
if found != expected:
    sys.exit(f"unexpected `requires` suggestions: {found}")
PY
    "${LIYANA[@]}" test "examples/e7/harness" --json >"$ARTIFACT_DIR/harness_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/harness_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/harness_report.json"
    "${LIYANA[@]}" test "examples/verify/generated_tests" --json >"$ARTIFACT_DIR/generated_tests_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/generated_tests_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/generated_tests_report.json"
    grep -q '"total": 25' "$ARTIFACT_DIR/generated_tests_report.json"
    "${LIYANA[@]}" test "examples/e7/scaffold_examples" --json >"$ARTIFACT_DIR/scaffold_examples_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/scaffold_examples_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/scaffold_examples_report.json"
    grep -q '"total": 1' "$ARTIFACT_DIR/scaffold_examples_report.json"
    patch_project="$ARTIFACT_DIR/patch_protocol_project"
    cp -R "examples/e7/patch_protocol" "$patch_project"
    "${LIYANA[@]}" patch --preview "$patch_project/patches/valid_patch.json" --project "$patch_project" --json >"$ARTIFACT_DIR/patch_preview.json"
    python3 -m json.tool "$ARTIFACT_DIR/patch_preview.json" >/dev/null
    grep -q '"ok": true' "$ARTIFACT_DIR/patch_preview.json"
    "${LIYANA[@]}" patch --apply "$patch_project/patches/valid_patch.json" --project "$patch_project" --json >"$ARTIFACT_DIR/patch_apply.json"
    python3 -m json.tool "$ARTIFACT_DIR/patch_apply.json" >/dev/null
    grep -q '"ok": true' "$ARTIFACT_DIR/patch_apply.json"
    "${LIYANA[@]}" check "$patch_project" >/dev/null
    # An edit after the preview stops the apply, and a new preview allows it.
    receipt_project="$ARTIFACT_DIR/patch_protocol_receipt_project"
    cp -R "examples/e7/patch_protocol" "$receipt_project"
    preview_with_receipt() {
      "${LIYANA[@]}" patch --preview "$receipt_project/patches/new_file_patch.json" --project "$receipt_project" --protocol 1.1 --json >"$ARTIFACT_DIR/patch_receipt.json"
      python3 - "$ARTIFACT_DIR/patch_receipt.json" "$receipt_project/patches/new_file_patch.json" "$ARTIFACT_DIR/patch_guarded.json" <<'PY'
import json
import sys

preview, patch, guarded = sys.argv[1:]
document = json.load(open(patch, encoding="utf-8"))
document["receipt"] = json.load(open(preview, encoding="utf-8"))["receipt"]
json.dump(document, open(guarded, "w", encoding="utf-8"))
PY
    }
    preview_with_receipt
    printf '\n// A newer line.\n' >>"$receipt_project/src/main.liy"
    cp -R "$receipt_project" "$receipt_project.newer"
    if "${LIYANA[@]}" patch --apply "$ARTIFACT_DIR/patch_guarded.json" --project "$receipt_project" --protocol 1.1 --json >"$ARTIFACT_DIR/patch_stale.json"; then
      echo "expected an old preview to stop the apply" >&2
      exit 1
    fi
    grep -q '"reason": "files_changed"' "$ARTIFACT_DIR/patch_stale.json"
    diff -r "$receipt_project.newer" "$receipt_project"
    preview_with_receipt
    "${LIYANA[@]}" patch --apply "$ARTIFACT_DIR/patch_guarded.json" --project "$receipt_project" --protocol 1.1 --json >/dev/null
    grep -q 'A newer line' "$receipt_project/src/main.liy"
    test "$("${LIYANA[@]}" run "$receipt_project")" = "$(printf '100\n-7\n2')"
    # A `pub fn` in a new file, its import, and the arm that calls it.
    new_file_project="$ARTIFACT_DIR/patch_protocol_new_file_project"
    cp -R "examples/e7/patch_protocol" "$new_file_project"
    if "${LIYANA[@]}" patch --apply "$new_file_project/patches/failing_new_file_patch.json" --project "$new_file_project" --json >"$ARTIFACT_DIR/patch_failing_new_file.json"; then
      echo "expected failing new file patch to fail but passed" >&2
      exit 1
    fi
    grep -q '"operation_index": 1' "$ARTIFACT_DIR/patch_failing_new_file.json"
    diff -r "examples/e7/patch_protocol" "$new_file_project"
    "${LIYANA[@]}" patch --apply "$new_file_project/patches/new_file_patch.json" --project "$new_file_project" --json >"$ARTIFACT_DIR/patch_new_file.json"
    "${LIYANA[@]}" check "$new_file_project" >/dev/null
    test "$("${LIYANA[@]}" run "$new_file_project")" = "$(printf '100\n-7\n2')"
    # New signatures of functions that call each other, with all callers and a test.
    signature_project="$ARTIFACT_DIR/patch_signatures_project"
    cp -R "examples/e7/patch_signatures" "$signature_project"
    for refused in used_item:STEP forgotten_test:parity_test.liy; do
      if "${LIYANA[@]}" patch --apply "$signature_project/patches/${refused%%:*}_patch.json" --project "$signature_project" --json >"$ARTIFACT_DIR/patch_refused.json"; then
        echo "expected the patch ${refused%%:*} to fail but passed" >&2
        exit 1
      fi
      grep -q "\"message\": .*${refused#*:}" "$ARTIFACT_DIR/patch_refused.json"
    done
    "${LIYANA[@]}" patch --preview "$signature_project/patches/contract_patch.json" --project "$signature_project" --json >/dev/null
    diff -r "examples/e7/patch_signatures" "$signature_project"
    "${LIYANA[@]}" patch --apply "$signature_project/patches/add_parameter_patch.json" --project "$signature_project" --json >/dev/null
    "${LIYANA[@]}" check "$signature_project" >/dev/null
    # The files have the layout of `liyana fmt` before the patch and after it.
    "${LIYANA[@]}" fmt --check "$signature_project"
    test "$("${LIYANA[@]}" run "$signature_project")" = "$(printf '1\n0')"
    "${LIYANA[@]}" test "$signature_project" --json >"$ARTIFACT_DIR/patch_signatures_test_report.json"
    grep -q '"passed": 1' "$ARTIFACT_DIR/patch_signatures_test_report.json"
    invalid_patch_project="$ARTIFACT_DIR/patch_protocol_invalid_project"
    cp -R "examples/e7/patch_protocol" "$invalid_patch_project"
    if "${LIYANA[@]}" patch --apply "$invalid_patch_project/patches/invalid_semantic_patch.json" --project "$invalid_patch_project" --json >"$ARTIFACT_DIR/patch_invalid.json"; then
      echo "expected invalid semantic patch failure but passed" >&2
      exit 1
    fi
    python3 -m json.tool "$ARTIFACT_DIR/patch_invalid.json" >/dev/null
    grep -q '"kind": "validate_semantics"' "$ARTIFACT_DIR/patch_invalid.json"
    # The function breaks its own contract, which `liyana check` finds when it runs it.
    if "${LIYANA[@]}" patch --apply "$invalid_patch_project/patches/failing_contract_patch.json" --project "$invalid_patch_project" --json >"$ARTIFACT_DIR/patch_contract.json"; then
      echo "expected a patch with a broken contract to fail but passed" >&2
      exit 1
    fi
    grep -q 'E4027' "$ARTIFACT_DIR/patch_contract.json"
    diff -r "examples/e7/patch_protocol" "$invalid_patch_project"
    overlap_patch_project="$ARTIFACT_DIR/patch_protocol_overlap_project"
    cp -R "examples/e7/patch_protocol" "$overlap_patch_project"
    if "${LIYANA[@]}" patch --preview "$overlap_patch_project/patches/overlap_patch.json" --project "$overlap_patch_project" --json >"$ARTIFACT_DIR/patch_overlap.json"; then
      echo "expected overlap patch preview failure but passed" >&2
      exit 1
    fi
    python3 -m json.tool "$ARTIFACT_DIR/patch_overlap.json" >/dev/null
    grep -q '"kind": "overlap"' "$ARTIFACT_DIR/patch_overlap.json"
    # The tests for a spec call the function of the project.
    spec_project="$ARTIFACT_DIR/spec_first_project"
    cp -R "examples/e7/spec_first" "$spec_project"
    "${LIYANA[@]}" synthesize --from spec price_after --project "$spec_project" --emit-dir . --json >"$ARTIFACT_DIR/synthesize_report.json"
    grep -q '"form": "imports-project"' "$ARTIFACT_DIR/synthesize_report.json"
    "${LIYANA[@]}" synthesize --from spec price_from --project "$spec_project" --emit-dir . --json >"$ARTIFACT_DIR/synthesize_pair_report.json"
    grep -q 'fn test_price_from_requires_least_le_price' "$ARTIFACT_DIR/synthesize_pair_report.json"
    "${LIYANA[@]}" test "$spec_project" --json >"$ARTIFACT_DIR/spec_first_test_report.json"
    grep -q '"passed": 5' "$ARTIFACT_DIR/spec_first_test_report.json"
    grep -q '"failed": 0' "$ARTIFACT_DIR/spec_first_test_report.json"
    # The commands of a project leave its spec files out, and a patch can create one.
    "${LIYANA[@]}" coverage "$spec_project" >/dev/null
    "${LIYANA[@]}" query --kind function --strict-index --project "$spec_project" --json >/dev/null
    "${LIYANA[@]}" patch --apply "$spec_project/patches/new_spec_patch.json" --project "$spec_project" --json >/dev/null
    "${LIYANA[@]}" synthesize --from spec older --project "$spec_project" --json >/dev/null

    # The warnings are about the module that `main.liy` imports.
    "${LIYANA[@]}" check "examples/e7/unused_items" --warn-unused >"$ARTIFACT_DIR/unused_items.txt"
    [[ "$(grep -c '^warning' "$ARTIFACT_DIR/unused_items.txt")" == 5 ]]
    grep -q "constant 'unused_items.prices.REDUCED_PERCENT' is not used in reachable code" "$ARTIFACT_DIR/unused_items.txt"

    "${LIYANA[@]}" test "examples/e7/test_framework" --json >"$ARTIFACT_DIR/test_framework_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/test_framework_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/test_framework_report.json"
    grep -q '"total": 2' "$ARTIFACT_DIR/test_framework_report.json"
    "${LIYANA[@]}" test "examples/e7/test_framework" --filter "addition" --json >"$ARTIFACT_DIR/test_framework_filtered_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/test_framework_filtered_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/test_framework_filtered_report.json"
    grep -q '"total": 1' "$ARTIFACT_DIR/test_framework_filtered_report.json"
    "${LIYANA[@]}" test "examples/e7/property_framework" --seed 123 --json >"$ARTIFACT_DIR/property_framework_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/property_framework_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/property_framework_report.json"
    grep -q '"total": 2' "$ARTIFACT_DIR/property_framework_report.json"
    "${LIYANA[@]}" test "examples/e7/property_framework" --filter "reverse" --seed 123 --json >"$ARTIFACT_DIR/property_framework_filtered_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/property_framework_filtered_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/property_framework_filtered_report.json"
    grep -q '"total": 1' "$ARTIFACT_DIR/property_framework_filtered_report.json"
    "${LIYANA[@]}" test "examples/test" --filter "mock_reader_and_writer" --seed 123 --json >"$ARTIFACT_DIR/mock_reader_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/mock_reader_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/mock_reader_report.json"
    grep -q '"total": 1' "$ARTIFACT_DIR/mock_reader_report.json"
    "${LIYANA[@]}" test "examples/test" --filter "rand_and_time_determinism" --seed 123 --json >"$ARTIFACT_DIR/mock_rand_time_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/mock_rand_time_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/mock_rand_time_report.json"
    grep -q '"total": 1' "$ARTIFACT_DIR/mock_rand_time_report.json"
    "${LIYANA[@]}" test "examples/test" --filter "std_testing" --json >"$ARTIFACT_DIR/std_testing_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/std_testing_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/std_testing_report.json"
    grep -q '"total": 2' "$ARTIFACT_DIR/std_testing_report.json"
    "${LIYANA[@]}" test "examples/test" --filter "derived_generators" --seed 123 --json >"$ARTIFACT_DIR/derived_generators_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/derived_generators_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/derived_generators_report.json"
    grep -q '"total": 3' "$ARTIFACT_DIR/derived_generators_report.json"
    "${LIYANA[@]}" test "examples/test" --filter "edge_values" --seed 123 --json >"$ARTIFACT_DIR/edge_values_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/edge_values_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/edge_values_report.json"
    grep -q '"total": 4' "$ARTIFACT_DIR/edge_values_report.json"
    "${LIYANA[@]}" test "examples/test" --filter "condition_values" --seed 123 --json >"$ARTIFACT_DIR/condition_values_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/condition_values_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/condition_values_report.json"
    grep -q '"total": 3' "$ARTIFACT_DIR/condition_values_report.json"
    "${LIYANA[@]}" test "examples/test" --filter "one_process_for_each_test" --jobs 2 --json >"$ARTIFACT_DIR/one_process_report.json"
    grep -q '"failed": 0' "$ARTIFACT_DIR/one_process_report.json"
    grep -q '"total": 5' "$ARTIFACT_DIR/one_process_report.json"
    "${LIYANA[@]}" test "examples/test" --filter "program_with_tests" --json >"$ARTIFACT_DIR/program_with_tests_report.json"
    grep -q '"failed": 0' "$ARTIFACT_DIR/program_with_tests_report.json"
    grep -q '"total": 3' "$ARTIFACT_DIR/program_with_tests_report.json"
    "${LIYANA[@]}" test "examples/test" --filter "edge_values" --release --json >"$ARTIFACT_DIR/optimized_tests_report.json"
    grep -q '"failed": 0' "$ARTIFACT_DIR/optimized_tests_report.json"
    grep -q '"opt_level": "O2"' "$ARTIFACT_DIR/optimized_tests_report.json"
    "${LIYANA[@]}" test "examples/verify/says_nothing.liy" --json >"$ARTIFACT_DIR/says_nothing_report.json"
    grep -q '"passed": 3' "$ARTIFACT_DIR/says_nothing_report.json"
    test "$(grep -c '"code": "E40\(18\|19\|20\)"' "$ARTIFACT_DIR/says_nothing_report.json")" -eq 4
    "${LIYANA[@]}" test "examples/test/allocation_limit.liy" --json >"$ARTIFACT_DIR/allocation_limit_report.json"
    grep -q '"passed": 3' "$ARTIFACT_DIR/allocation_limit_report.json"
    if "${LIYANA[@]}" test "examples/test/allocation_limit_exceeded.liy" --json >"$ARTIFACT_DIR/allocation_limit_exceeded_report.json"; then
      echo "expected allocation_limit_exceeded example to fail but passed" >&2
      exit 1
    fi
    grep -q 'E1388.*requested 224 bytes of memory, and its limit is 80' "$ARTIFACT_DIR/allocation_limit_exceeded_report.json"
    if "${LIYANA[@]}" test "examples/test" --filter "endless_loop" --timeout 2 --json >"$ARTIFACT_DIR/endless_loop_report.json"; then
      echo "expected endless_loop example to fail but passed" >&2
      exit 1
    fi
    grep -q 'the test did not end within 2s and was stopped' "$ARTIFACT_DIR/endless_loop_report.json"
    if "${LIYANA[@]}" test "examples/test" --filter "replay_failure" --seed 777 --json >"$ARTIFACT_DIR/replay_failure_report.json"; then
      echo "expected replay_failure example to fail but passed" >&2
      exit 1
    fi
    python3 -m json.tool "$ARTIFACT_DIR/replay_failure_report.json" >/dev/null
    grep -q '"replay"' "$ARTIFACT_DIR/replay_failure_report.json"
    REPLAY_ID="$(python3 -c 'import json,sys; data=json.load(open(sys.argv[1])); print(data.get("replay",{}).get("replay_id",""))' "$ARTIFACT_DIR/replay_failure_report.json")"
    if [[ -z "$REPLAY_ID" ]]; then
      echo "missing replay id in replay_failure report" >&2
      exit 1
    fi
    if "${LIYANA[@]}" test "examples/test" --filter "replay_failure" --replay "$REPLAY_ID" --json >"$ARTIFACT_DIR/replay_failure_replay_report.json"; then
      echo "expected replay run to reproduce failure but it passed" >&2
      exit 1
    fi
    python3 -m json.tool "$ARTIFACT_DIR/replay_failure_replay_report.json" >/dev/null
    if "${LIYANA[@]}" test "examples/test" --filter "isolation_violation" --json >"$ARTIFACT_DIR/mock_isolation_report.json"; then
      echo "expected mock isolation violation example to fail but passed" >&2
      exit 1
    fi
    python3 -m json.tool "$ARTIFACT_DIR/mock_isolation_report.json" >/dev/null
    grep -q 'sandbox_policy_violation' "$ARTIFACT_DIR/mock_isolation_report.json"
    python3 - "$ARTIFACT_DIR/mock_isolation_report.json" <<'PY'
import json
import sys

with open(sys.argv[1], "r", encoding="utf-8") as handle:
    report = json.load(handle)

details = "\n".join(case.get("details", "") for case in report.get("cases", []))
if '"domain":"net"' not in details:
    raise SystemExit("missing net sandbox domain marker")
if '"domain":"proc"' not in details:
    raise SystemExit("missing proc sandbox domain marker")
PY
    DOC_DIR="$ARTIFACT_DIR/doc_sample"
    "${LIYANA[@]}" doc "examples/e6/doc_sample.liy" -o "$DOC_DIR" >/dev/null
    expect_file_exists "$DOC_DIR/index.md"
    expect_file_exists "$DOC_DIR/api.json"
    MIGRATION_DIR="$ARTIFACT_DIR/migration_v1_to_v2"
    cp -R "examples/ops/migration_v1_to_v2" "$MIGRATION_DIR"
    "${LIYANA[@]}" migrate "$MIGRATION_DIR" --dry-run --json >"$ARTIFACT_DIR/migration_dry_run.json"
    python3 -m json.tool "$ARTIFACT_DIR/migration_dry_run.json" >/dev/null
    "${LIYANA[@]}" migrate "$MIGRATION_DIR" --report "$ARTIFACT_DIR/migration_report.json" >/dev/null
    python3 -m json.tool "$ARTIFACT_DIR/migration_report.json" >/dev/null
    "${LIYANA[@]}" check "$MIGRATION_DIR/src/main.liy" >/dev/null
    expect_build_artifact "examples/e5/object_link_main.liy" "obj" "$ARTIFACT_DIR/object_link_main.o"
    expect_build_artifact "examples/e5/object_link_main.liy" "lib" "$ARTIFACT_DIR/libobject_link_main.a"
    expect_c_program "examples/e5/library_from_c" "price 42 total 126"
    expect_trace "examples/ops/stack_trace/src/main.liy" \
      "src/shop/stock.liy:16:5 src/main.liy:11:17 src/main.liy:21:17"
    validate_wasm_example
    each_result stops check_run_fail
    finish_jobs
    ;;
  *)
    echo "usage: $0 [check|run]" >&2
    exit 2
    ;;
esac
