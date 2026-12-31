#!/bin/bash
# One full run of the nightly memory tests in the current checkout, as the jobs
# `memory-fuzz` and `sanitizers` of `.github/workflows/nightly-fuzz.yml` do it.
# Usage: scripts/ci/nightly-local.sh COMMIT FIRST_SEED COUNT
# Each step runs also when another one fails. The last line is one of these:
#   GREEN                                    a full run with a measured memory speed
#   GREEN without a measured memory speed    a full run on a machine that needs none
#   GREEN but no full run                    fewer programs than one system needs
#   RED                                      a step failed, or Linux on x86-64 has no speed
# docs/verification-quality/memory-gates.md says what a full run is.
set -u
[ $# -eq 3 ] || { echo "RED usage: $0 COMMIT FIRST_SEED COUNT"; exit 1; }
commit=$1 first=$2 count=$3
case $count in '' | *[!0-9]*) echo "RED the count '$count' is no number"; exit 1 ;; esac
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
# Linux on x86-64 has a baseline, so there a run without a result is no evidence.
needs_speed=0
[ "$(uname -s) $(uname -m)" = "Linux x86_64" ] && needs_speed=1
# The report of an older run must not pass for one of this run.
rm -f target/e8/memory-speed.json
LIYANA_REQUIRE_SPEED_VERDICT=$needs_speed step speed make memory-speed
# The last line decides, and not only the exit code: the report must be from this commit.
speed=$(python3 - "$(git rev-parse HEAD)" 2>&1 <<'PYTHON'
import json, sys
try:
    report = json.load(open("target/e8/memory-speed.json", encoding="utf-8"))
    status, reason, revision = report["status"], report["reason"], report["revision"]
    if revision["commit"] != sys.argv[1] or revision["changed_files"]:
        print("the report is from another commit or has changed files")
    else:
        print(f"{status} at {sys.argv[1][:8]}: " + reason.replace("\n", "; "))
except FileNotFoundError:
    print("no report")
except (OSError, ValueError, KeyError, TypeError) as error:
    print(f"the report is broken: {error!r}")
PYTHON
)
echo "memory-speed: $speed"
case $speed in
  "passed at "*) is_measured=1 ;;
  "skipped at "* | "unmeasured at "*) is_measured=0 ;;
  # Without a report from this run nothing is known, on each machine.
  *) is_measured=0 needs_speed=1 ;;
esac
if [ $((needs_speed && !is_measured)) = 1 ]; then
  case " $failed " in *" speed "*) ;; *) failed="$failed speed" ;; esac
fi
# It belongs to nightly-speed.yml, and a slower program is no error of the memory.
before=$failed
step program-speed make program-speed
[ "$failed" = "$before" ] || echo "NOTE program-speed failed. It is no part of a full run of the memory gates."
failed=$before
[ "$(uname -s)" = Linux ] && step parser-fuzz make test-e8-nightly-fuzz
step fuzz make memory-fuzz-nightly MEMORY_FUZZ_FIRST_SEED="$first" MEMORY_FUZZ_COUNT="$count"
grep -hE '^(memory-(fuzz|soak|speed)|program-speed): |times the instructions|KiB|from the first' "$logs"/{fuzz,soak,speed,program-speed}.log | cut -c1-200
echo "END $(date '+%F %T')"
if [ -n "$failed" ]; then echo "RED$failed"; exit 1; fi
if [ "$count" -lt 50000 ]; then echo "GREEN but no full run: $count of 50000 programs"; exit 0; fi
if [ $is_measured = 0 ]; then echo "GREEN without a measured memory speed: ${speed/ at ????????/}"; exit 0; fi
echo GREEN
