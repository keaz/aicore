#!/bin/bash
# One full run of the nightly memory tests in the current checkout, as the jobs
# `memory-fuzz` and `sanitizers` of `.github/workflows/nightly-fuzz.yml` do it.
# Usage: scripts/ci/nightly-local.sh COMMIT FIRST_SEED COUNT
# Each step runs also when another one fails. The last line is GREEN or RED.
set -u
commit=$1 first=$2 count=$3
logs=$PWD/target/nightly-logs; mkdir -p "$logs"
echo "RUN $(uname -s) $(uname -m) commit $(git rev-parse --short HEAD) (asked: $commit) seeds $first+$count start $(date '+%F %T')"
[ "$(git rev-parse HEAD)" = "$(git rev-parse "$commit^{commit}")" ] || { echo "RED wrong commit"; exit 1; }
[ -z "$(git status --porcelain)" ] || { echo "RED changed files"; exit 1; }
# Without OpenSSL, `aic` builds programs without TLS, and the TLS tests check nothing.
pkg-config --exists openssl || { echo "RED pkg-config finds no openssl"; exit 1; }
failed=
step() {
  local name=$1; shift
  local from=$SECONDS code
  "$@" >"$logs/$name.log" 2>&1; code=$?
  echo "STEP $name exit=$code seconds=$((SECONDS - from))"
  if [ $code -ne 0 ]; then failed="$failed $name"; tail -40 "$logs/$name.log" | cut -c1-300; fi
}
step build make build
step leak make examples-leak-check
step asan make examples-asan-check
step tsan make examples-tsan-check
step thread-tests make test-tsan
step soak make memory-soak-nightly
step speed make memory-speed
[ "$(uname -s)" = Linux ] && step parser-fuzz make test-e8-nightly-fuzz
step fuzz make memory-fuzz-nightly MEMORY_FUZZ_FIRST_SEED="$first" MEMORY_FUZZ_COUNT="$count"
grep -hE '^(memory-fuzz|soak|memory-speed)|cases|KiB' "$logs"/{fuzz,soak}.log | tail -8 | cut -c1-200
echo "END $(date '+%F %T')"
if [ -z "$failed" ]; then echo GREEN; else echo "RED$failed"; exit 1; fi
