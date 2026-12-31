# Verification, Fuzzing, and Performance Gates (E8)

*For the maintainer of AICore.*

This document defines the E8 quality gates and where they are implemented.

## E8-T1: Conformance suite expansion

- Catalog: `examples/e8/conformance_pack/catalog.json`
- Fixture groups:
  - `syntax/`
  - `typing/`
  - `diagnostics/`
  - `codegen/`
- Runner: `src/conformance.rs`
- Test: `tests/e8_conformance_tests.rs`

Run locally:

```bash
cargo test --locked --test e8_conformance_tests
```

## E8-T2: Lexer/parser/typechecker fuzzing

- Seed corpus:
  - `tests/fuzz/corpus/lexer/`
  - `tests/fuzz/corpus/parser/`
  - `tests/fuzz/corpus/typecheck/`
- Regression replay corpus:
  - `tests/fuzz/regressions/lexer/`
  - `tests/fuzz/regressions/parser/`
  - `tests/fuzz/regressions/typecheck/`
- Fuzz engine: `src/fuzzing.rs`
- Tests: `tests/e8_fuzz_tests.rs`
- Nightly workflow: `.github/workflows/nightly-fuzz.yml`
- Crash triage:
  - automatic dedup by panic signature
  - deterministic crash input minimization
  - reproducer artifact emission under `target/e8/fuzz-crashers/`
- Release gate: unresolved triage entries fail fuzz gates (`release_gate_ok`)

Run locally:

```bash
cargo test --locked --test e8_fuzz_tests
cargo test --locked --test e8_fuzz_tests -- --ignored
```

## E8-T3: Differential roundtrip validation

- Differential runner: `src/differential.rs`
- Reference seed: `examples/e8/roundtrip_random_seed.aic`
- Differential corpus path: `tests/differential/`
- Test: `tests/e8_differential_tests.rs`
- Randomized differential suite: deterministic seeded generator (`run_randomized_roundtrip`)
- Mismatch triage: first divergent line + minimized reproducer snippet in case details

The runner compares semantic snapshots before and after `parse -> IR -> format -> parse -> IR` and reports the first divergence line.

Run locally:

```bash
cargo test --locked --test e8_differential_tests
```

## E8-T4: Execution matrix across targets

- Matrix definition: `examples/e8/execution-matrix.json`
- Matrix runner: `src/execution_matrix.rs`
- Matrix program: `examples/e8/matrix_program.aic`
- Test: `tests/e8_matrix_tests.rs`
- CI matrix job: `execution-matrix` in `.github/workflows/ci.yml`

Run locally:

```bash
cargo test --locked --test e8_matrix_tests
```

Platform delta policy:

- Linux + macOS: execute debug/release suites.
- Windows: build-only matrix target; execution is intentionally skipped and documented in matrix metadata.

## E8-T5: Performance budget enforcement

- Benchmark suite: `benchmarks/service_baseline/`
- Budget policy (versioned): `benchmarks/service_baseline/budget.v1.json`
- Target baselines (versioned): `benchmarks/service_baseline/baselines.v1.json`
- Dataset fingerprint lock: `benchmarks/service_baseline/dataset-fingerprint.txt`
- Benchmark/perf gate engine: `src/perf_gate.rs`
- Test: `tests/e8_perf_tests.rs`
- CI artifacts:
  - `target/e8/perf-report.json`
  - `target/e8/perf-report-<target>.json`
  - `target/e8/perf-trend-<target>.json`

The perf gate loads host-target baseline data (`linux`/`macos`/`windows`) and fails when:

- absolute budget limits are exceeded
- regression limits (`baseline * (1 + tolerance%)`) are exceeded

CLI entrypoint:

- `liyana bench --budget benchmarks/service_baseline/budget.v1.json --output bench.json`
- optional compare mode: `liyana bench --compare <baseline.json> --output bench.json`
- compare accepts a direct `PerfBaseline`, a previous `PerfReport`/`bench` output, or a target baseline manifest (`baselines.v1.json`)
- exit code is `1` when `report.violations` is non-empty

Run locally:

```bash
liyana bench --budget benchmarks/service_baseline/budget.v1.json --output target/e8/bench.json
liyana bench --budget benchmarks/service_baseline/budget.v1.json --compare benchmarks/service_baseline/baselines.v1.json --output target/e8/bench-compare.json
cargo test --locked --test e8_perf_tests
```

## AGX3-T3: Deterministic concurrency stress/replay gate

- Stress plan (machine-readable): `examples/e8/concurrency-stress-plan.json`
- Gate test: `tests/e8_concurrency_stress_tests.rs`
- CI artifact upload: `.github/workflows/ci.yml` (`Upload E8 concurrency stress artifacts`)
- Artifacts:
  - `target/e8/concurrency-stress-report.json`
  - `target/e8/concurrency-stress-schedule.json`
  - `target/e8/concurrency-stress-replay.txt`

Coverage focus:

- channels/generic channel lifecycle: `examples/io/generic_channel_types.aic`
- mutex + task coordination: `examples/io/worker_pool.aic`
- task race/select semantics: `examples/io/structured_concurrency.aic`
- Selecting across 16 receivers checks each stream in order in `examples/io/select_many_receivers.aic`.
- many threads that wait for one channel and one lock: `examples/io/many_senders_and_receivers.aic`

Runtime budget and flaky policy:

- runtime budget is enforced by `max_runtime_seconds` in the stress plan.
- CI policy is no retries; failures must be replayed with a single deterministic token.

Replay example:

```bash
cat target/e8/concurrency-stress-replay.txt
LIYANA_CONC_STRESS_REPLAY='<seed>:<round>:<case_id>' cargo test --locked --test e8_concurrency_stress_tests -- --exact concurrency_stress_suite_is_replayable_and_within_budget --nocapture --test-threads=1
```

## Unified command

Run all E8 gates with:

```bash
make test-e8
```

## Agent Runbooks

For agent-grade gate playbooks and verifier-friendly authoring guidance, use:

- `docs/verification-quality/README.md`
- `docs/verification-quality/contracts-proof-obligations.md`
- `docs/verification-quality/effect-protocols.md`
- `docs/verification-quality/fuzz-differential-runbook.md`
- `docs/verification-quality/perf-sla-playbook.md`
- `docs/verification-quality/incident-reproduction.md`
