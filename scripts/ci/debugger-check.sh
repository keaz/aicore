#!/usr/bin/env bash
# Runs the tests of `liyana build --debug-info` that need lldb or gdb.
#
# Without a debugger that can start a program they do not run, and the last line of the
# output says so. LIYANA_REQUIRE_DEBUGGER=1 makes this an error, for the workflow.
set -euo pipefail
cd "$(dirname "$0")/../.."

not_run() {
  echo "NOT RUN: debugger tests ($1)"
  if [[ "${LIYANA_REQUIRE_DEBUGGER:-}" == 1 ]]; then
    exit 1
  fi
  exit 0
}

# Prints what a debugger prints, for one minute at most: it can wait for an answer.
ask() {
  "$@" </dev/null >"$dir/out" 2>&1 &
  local pid=$!
  for _ in $(seq 600); do
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.1
  done
  kill -9 "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  cat "$dir/out"
}

dir="$(mktemp -d /tmp/liyana-debugger.XXXXXX)"
trap 'rm -rf "$dir"' EXIT
echo 'int main(void) { return 7; }' > "$dir/main.c"
"${LIYANA_CLANG:-clang}" -g "$dir/main.c" -o "$dir/program"

# A system can forbid that a debugger starts a program, such as a container without
# ptrace, or macOS without the developer mode.
if [[ "$(uname)" == Linux ]] && gdb --version >/dev/null 2>&1; then
  found="$(ask gdb -nx -q -batch -ex run "$dir/program")"
  [[ "$found" == *"exited with code 07"* ]] || not_run "gdb cannot start a program"
elif lldb --version >/dev/null 2>&1; then
  found="$(ask lldb --no-lldbinit --batch -o run "$dir/program")"
  [[ "$found" == *"exited with status = 7"* ]] || not_run "lldb cannot start a program"
else
  not_run "no lldb and no gdb"
fi

"${CARGO:-cargo}" test --locked --test debugger_tests -- --ignored
