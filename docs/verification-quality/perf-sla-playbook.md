# Performance SLA Playbook

*For contributors to the compiler.*

This runbook covers QV-T5 performance gates.

## Sources of Truth

- budgets: `benchmarks/service_baseline/budget.v1.json`
- per-target baselines: `benchmarks/service_baseline/baselines.v1.json`
- dataset fingerprint lock: `benchmarks/service_baseline/dataset-fingerprint.txt`
- REST runtime soak policy: `benchmarks/service_baseline/rest-runtime-soak-gate.v1.json`
- gate engine: `src/perf_gate.rs`
- tests: `tests/e8_perf_tests.rs`
- soak harness: `scripts/ci/rest-runtime-soak-gate.py`

## Gate Semantics

The gate fails when either condition is true:

- absolute budget threshold exceeded
- regression threshold exceeded relative to target baseline and tolerance
- `liyana bench` exits non-zero when `report.violations` is non-empty
- `liyana bench --compare <baseline.json>` includes per-metric regression status in `trend`
- `rest-runtime-soak-gate.py` command run fails for parse/json/async churn scenarios
- `rest-runtime-soak-gate.py` median runtime exceeds either `max_ms` or
  `baseline_ms * (1 + regression_tolerance_pct/100)` for the host target

Artifacts:

- `target/e8/perf-report.json`
- `target/e8/perf-report-<target>.json`
- `target/e8/perf-trend-<target>.json`
- `bench.json` (or `--output <path>`) from `liyana bench`
- `target/e8/rest-runtime-soak-report.json`
- `target/e8/rest-runtime-soak-report-<target>.json`

## REST Runtime Soak Determinism Policy

The REST runtime soak gate uses deterministic command selection and deterministic scoring:

- fixed scenario list: parse pipeline benchmark, JSON hardening path, async net lifecycle churn, async net multi-worker load
- each scenario names its test target (`test`) and the test binary arguments (`args`). The gate builds the test binaries once (`cargo test --locked --no-run --test <target>`) and times the binary alone, so cargo startup and freshness checks are not part of a sample (they were about 90% of the parse pipeline sample)
- scenarios run in interleaved rounds: one warmup round, then `measure_runs` (7) measured rounds; a burst of runner load hits every scenario instead of all samples of one
- `observed_ms` is the median of the measured samples
- host-target thresholds from policy (`thresholds.<target>.baseline_ms` and `thresholds.<target>.max_ms`)
- regression limit: `max(baseline_ms * (1 + regression_tolerance_pct/100), baseline_ms + regression_floor_ms) * speed_factor`
- `regression_floor_ms` (25 ms) keeps scheduler jitter from failing scenarios of a few milliseconds
- host calibration: every round also times a fixed pure-Python integer loop (`calibration.iterations`). `speed_factor` is the median calibration time divided by `calibration.thresholds.<target>.baseline_ms`, clamped to `[1.0, calibration.max_speed_factor]` (2.0). A slow shared runner widens the regression limit by the same factor; a fast host never tightens it; `max_ms` is an absolute cap that never scales
- the report records the calibration samples, the host speed factor and the applied factor next to each scenario's samples
- Linux and macOS baselines come from the CI run `43745071167` (`e8-perf-<os>` artifacts), each with the calibration baseline of the same run. Windows does not run this gate in CI: its baselines are the Linux baselines scaled by the earlier Windows/Linux ratio per scenario, and must be recalibrated on a Windows host before Windows is gated

Failure output is actionable by design:

- scenario id
- observed median, baseline, delta percent, absolute budget max, regression limit
- exact repro command per failing scenario

## Run Commands

```bash
liyana bench --budget benchmarks/service_baseline/budget.v1.json --output target/e8/bench.json
liyana bench --budget benchmarks/service_baseline/budget.v1.json --compare benchmarks/service_baseline/baselines.v1.json --output target/e8/bench-compare.json
cargo test --locked --test e8_perf_tests
make test-e8-rest-runtime-soak
python3 scripts/ci/rest-runtime-soak-gate.py
make test-e8
```

## Regression Triage

1. Verify dataset fingerprint matches the checked-in reference.
2. Re-run on same host target to confirm determinism.
3. Inspect dominant violating metrics in `perf-report-<target>.json`.
4. Determine if change is expected (feature cost) or regression.
5. For expected cost, update baselines with explicit review sign-off.
6. For regressions, add focused benchmark regression test and fix before baseline updates.
7. For REST runtime soak regressions, inspect `rest-runtime-soak-report-<target>.json` and rerun the listed repro command for failing scenarios.
8. Baseline refresh workflow:
   - run `python3 scripts/ci/rest-runtime-soak-gate.py --update-baseline` on the target host (for CI targets, take the medians from the `e8-perf-<os>` artifact's `rest-runtime-soak-report-<target>.json`)
   - this updates the scenario `baseline_ms` values and `calibration.thresholds.<target>.baseline_ms` together; keep them from the same run
   - review changed `baseline_ms` values in `rest-runtime-soak-gate.v1.json`
   - keep or tighten `max_ms`; do not raise both baseline and max without explicit performance sign-off
