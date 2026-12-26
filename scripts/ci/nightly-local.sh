#!/bin/bash
# One full run of the nightly memory tests in the current checkout, as the jobs
# `memory-fuzz` and `sanitizers` of `.github/workflows/nightly-fuzz.yml` do it.
# Usage: scripts/ci/nightly-local.sh COMMIT FIRST_SEED COUNT
# Each step runs also when another one fails. The last line is GREEN or RED, or
# "GREEN but no full run" with fewer programs than one system needs.
# docs/verification-quality/memory-gates.md says what a full run is.
set -u
commit=$1 first=$2 count=$3
logs=$PWD/target/nightly-logs; mkdir -p "$logs"
echo "RUN $(uname -s) $(uname -m) commit $(git rev-parse --short HEAD) (asked: $commit) seeds $first+$count start $(date '+%F %T')"
[ "$(git rev-parse HEAD)" = "$(git rev-parse "$commit^{commit}")" ] || { echo "RED wrong commit"; exit 1; }
[ -z "$(git status --porcelain)" ] || { echo "RED changed files"; exit 1; }
# Without OpenSSL, programs with TLS do not build, and the TLS tests are left out.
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
step program-speed make program-speed
[ "$(uname -s)" = Linux ] && step parser-fuzz make test-e8-nightly-fuzz
step proofs make proofs-check-nightly PROOF_FUZZ_FIRST_SEED="$first"
step fuzz make memory-fuzz-nightly MEMORY_FUZZ_FIRST_SEED="$first" MEMORY_FUZZ_COUNT="$count"
grep -hE '^(memory-(fuzz|soak|speed)|program-speed|proof-fuzz): |times the instructions|KiB|from the first' "$logs"/{fuzz,soak,speed,program-speed,proofs}.log | cut -c1-200
echo "END $(date '+%F %T')"
if [ -n "$failed" ]; then echo "RED$failed"; exit 1; fi
if [ "$count" -lt 50000 ]; then echo "GREEN but no full run: $count of 50000 programs"; exit 0; fi
echo GREEN
