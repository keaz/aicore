# Service Baseline Benchmark Suite

Versioned benchmark policy and per-target trend baselines for `QV-T5`.

Files:

- `budget.v1.json`: threshold policy used by CI perf gates.
- `baselines.v1.json`: target-specific regression baselines.
- `dataset-fingerprint.txt`: lock for the benchmark dataset contents.
- `async-net-gate.v1.json`: async event-loop vs thread-per-connection ratio gate.
- `rest-runtime-soak-gate.v1.json`: parse/json/async churn gate policy for CI.

Dataset:

- `examples/e8/large_project_bench/`

Usage:

```bash
cargo test --locked --test e8_perf_tests
python3 scripts/ci/rest-runtime-soak-gate.py
```

Reports:

- `target/e8/perf-report.json`
- `target/e8/perf-report-<target>.json`
- `target/e8/perf-trend-<target>.json`
- `target/e8/rest-runtime-soak-report.json`
- `target/e8/rest-runtime-soak-report-<target>.json`

## Blocking TCP and TLS

Use `idle_streams.aic` from the same revision for both builds. The server
starts one task per connection. Each waits up to 120 seconds for a byte and
sends the byte back. The driver uses loopback, generates a one-day test
certificate with OpenSSL, verifies it and checks each response. Use a quiet
machine with enough thread and [descriptor capacity](../../docs/io-concurrency-runtime.md#threads-that-wait-for-a-socket).
Run the following from the repository root with Python 3.9 or later.

```sh
server=benchmarks/service_baseline/idle_streams.aic
driver=benchmarks/service_baseline/idle_streams.py
LIYANA_BUILD_CACHE=off /path/to/old/aic build --release "$server" -o /tmp/echo-before
LIYANA_BUILD_CACHE=off /path/to/new/aic build --release "$server" -o /tmp/echo-after
python3 "$driver" /tmp/echo-before /tmp/echo-after --requests 0 --rounds 2
python3 "$driver" /tmp/echo-before /tmp/echo-after --seconds 0 --requests 12000 --rounds 20
```

The first command for the driver measures server CPU time across all threads
during eight quiet seconds with 1,000 connected clients. It excludes setup and
teardown and checks every connection before and after the quiet period.
`core_percent` is the percentage of one core. The idle target is under 1%.

The second measures round trips on one connection with one request in flight
after 500 warmups. Each JSON line gives one round. The order of the builds
alternates. Compare the median of the round medians for each protocol, and
check the ratios within pairs for scheduling noise. The latency limit is a
3% increase. On a Linux VM, prefix the second Python command with
`taskset -c 1` to keep both client and server on the same vCPU across rounds.
Record CPU placement with the results. These are manual measurements separate
from the async gate.
