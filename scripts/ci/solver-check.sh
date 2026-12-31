#!/usr/bin/env bash
# Runs the tests of `liyana check --solver` that need the program `z3`.
#
# Without the tested version of `z3` they do not run, and the last line of the
# output says so. LIYANA_REQUIRE_Z3=1 makes this an error, for the workflow.
set -euo pipefail
cd "$(dirname "$0")/../.."

version="$(sed -n 's/^const VERSION: &str = "\(.*\)";$/\1/p' src/contracts/solver/z3.rs)"
if [[ -z "$version" ]]; then
  echo "solver-check: no VERSION in src/contracts/solver/z3.rs" >&2
  exit 1
fi

found="$(z3 --version 2>/dev/null || true)"
if [[ "$found" != "Z3 version $version "* ]]; then
  echo "NOT RUN: solver tests (z3 $version not found)"
  if [[ "${LIYANA_REQUIRE_Z3:-}" == 1 ]]; then
    exit 1
  fi
  exit 0
fi

"${CARGO:-cargo}" test --locked \
  --test contract_solver_tests --test contract_proof_tests \
  --test contract_data_proof_tests --test contract_loop_proof_tests \
  --test contract_condition_proof_tests --test newtype_tests \
  --test testgen_tests --test behavior_diff_tests \
  --test review_tests --test solver_operations_tests -- --ignored
