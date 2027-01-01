# Verification Quality Runbooks (QV-T6)

*For contributors to the compiler.*

This documentation set is for agents that need to write verifier-friendly Liyana code and operate all verification gates in CI.

## Gate Map (QV-T1..QV-T6 + AGX3-T3)

| Gate | Outcome | Runbook |
|---|---|---|
| QV-T1 contracts | prove/reject static obligations and keep residual runtime assertions | `contracts-proof-obligations.md` |
| QV-T2 effect protocols | detect illegal resource state transitions | `effect-protocols.md` |
| QV-T3 fuzzing | detect parser/typechecker crashes with deterministic triage | `fuzz-differential-runbook.md` |
| QV-T4 differential checks | detect parse->IR->format drift | `fuzz-differential-runbook.md` |
| QV-T5 performance gates | enforce latency/throughput budgets and regression thresholds | `perf-sla-playbook.md` |
| MEM-T14 memory gates | detect leaks, uses of released memory, wrong borrows and data races, in examples and in random programs | `memory-gates.md`, `memory-gate-record.md` |
| AGX3-T3 concurrency stress/replay | detect deterministic concurrency regressions and emit replay artifacts | `concurrency-stress-replay.md` |

## CI + Nightly Mapping (Issue #105 / #63)

| Scope | Workflow/job | Command | Artifacts |
|---|---|---|---|
| QV-T1..QV-T5 PR/push gate | `.github/workflows/ci.yml` / `tests-linux-full` (`E8 verification gates`) | `make test-e8` | `target/e8/perf-report.json` (uploaded as `e8-perf-report-linux`) and `target/e8/rest-runtime-soak-report*.json` (uploaded as `e8-rest-runtime-soak-linux`) |
| AGX3-T3 concurrency stress artifact capture | `.github/workflows/ci.yml` / `tests-linux-full` (`Upload E8 concurrency stress artifacts`) | `cargo test --locked --test e8_concurrency_stress_tests` (via `make test-e8`) | `target/e8/concurrency-stress-report.json`, `target/e8/concurrency-stress-schedule.json`, `target/e8/concurrency-stress-replay.txt` (uploaded as `e8-concurrency-stress-linux`) |
| QV-T5 cross-host perf trend | `.github/workflows/ci.yml` / `execution-matrix` (`Run host perf gate suite`) | `cargo test --locked --test e8_perf_tests` | `target/e8/perf-report.json`, `target/e8/perf-report-*.json`, `target/e8/perf-trend-*.json` (uploaded as `e8-perf-${os}`) |
| QV-T5 cross-host REST runtime soak | `.github/workflows/ci.yml` / `execution-matrix` (`Run host REST runtime perf/soak gate suite`) | `make test-e8-rest-runtime-soak` | `target/e8/rest-runtime-soak-report.json`, `target/e8/rest-runtime-soak-report-*.json` (uploaded in `e8-perf-${os}` artifact bundle) |
| MEM-T14 memory gates | `.github/workflows/ci.yml` / `memory-linux` | `make examples-leak-check examples-asan-check examples-tsan-check memory-fuzz memory-soak memory-speed memory-counts cached-builds ownership-check agent-tasks-check agent-pairs-check` | `target/e8/memory-speed.json` (uploaded as `memory-speed-linux`), `target/e8/memory-counts.json` (uploaded as `memory-counts-linux`), `target/e8/ownership.json` (uploaded as `ownership-linux`) |
| MEM-T14 nightly memory fuzz | `.github/workflows/nightly-fuzz.yml` / `memory-fuzz` | `make memory-fuzz-nightly` | `target/e8/memory-fuzz` (uploaded as `memory-fuzz-${os}-${part}`) |
| MEM-T14 nightly memory gates on Linux and macOS | `.github/workflows/nightly-fuzz.yml` / `sanitizers` | the three example gates, `make test-tsan`, `make cached-builds-all`, `make memory-soak-nightly` and `make memory-speed` | `target/e8/memory-speed.json` (uploaded as `memory-speed-${os}`) |
| SPEED-T2 [speed of whole programs](program-speed.md) | `.github/workflows/nightly-speed.yml` / `program-speed` | `make program-speed` | `target/e8/program-speed.json` (uploaded as `program-speed-${os}`) |
| SPEED-T24 [comparison with Rust](rust-comparison.md), no gate | not in CI; `make memory-speed` runs its tests | `python3 scripts/ci/rust-comparison.py run --set SET --profile PROFILE` | `target/e8/rust-comparison/SET-PROFILE.json` |
| QV-T3 nightly fuzz stress | `.github/workflows/nightly-fuzz.yml` / `fuzz-nightly` | `make test-e8-nightly-fuzz` | `target/e8/nightly-fuzz-report.json`, `target/e8/fuzz-crashers` (uploaded as `nightly-fuzz-report`) |

## Release-Blocking Policy

- `release.yml` runs a `release-preflight` job that executes `make ci`.
- `make ci` runs `check`, and `check` includes `make test-e8`.
- Result: any QV or AGX3 concurrency stress gate failure (contracts/effect protocols/fuzz/differential/perf/concurrency-stress) fails CI and blocks the release workflow.
- Nightly fuzz stress runs independently in `nightly-fuzz.yml`, with artifacts retained for triage.

## Fast Command Set

```bash
make test-e8
make test-e8-concurrency-stress
make test-e8-nightly-fuzz
make memory-fuzz
make memory-soak
make memory-speed
make memory-counts
make cached-builds
make ownership-check
make cost-summary
make program-speed
make agent-tasks-check
make agent-pairs-check
cargo test --locked --test e8_conformance_tests
cargo test --locked --test e8_fuzz_tests
cargo test --locked --test e8_differential_tests
cargo test --locked --test e8_concurrency_stress_tests
cargo test --locked --test e8_perf_tests
```

## Verifier-Friendly Examples

- `examples/verify/range_proofs.liy` (mixed discharged and residual obligations)
- `examples/verify/qv_contract_proof_fail.liy` (expected `E4002`)
- `examples/verify/qv_contract_proof_fixed.liy` (proof-friendly fix)
- `examples/verify/file_protocol.liy` (valid state transitions)
- `examples/verify/file_protocol_invalid.liy` (expected `E1277`)
- `examples/verify/fs_protocol_ok.liy` (valid filesystem handle lifecycle)
- `examples/verify/fs_protocol_invalid.liy` (expected `E1277`)
- `examples/verify/net_proc_protocol_ok.liy` (valid net/proc handle lifecycle)
- `examples/verify/net_proc_protocol_invalid.liy` (expected `E1277`)
- `examples/verify/capability_protocol_ok.liy` (who needs `capabilities`)
- `examples/verify/capability_missing_invalid.liy` (expected `E2009`)
- `examples/e8/concurrency-stress-plan.json` (deterministic seed/schedule source for concurrency replay)

## Incident Reproduction

Use `incident-reproduction.md` to reproduce a verifier incident from failure signal to fix validation.
