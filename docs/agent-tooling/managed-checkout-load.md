# Managed checkout tests and load measurements

This report covers the offline coordinator workflow for
[#832](https://github.com/keaz/aicore/issues/832). The workers make
scripted changes. The timings exclude model calls and human review.

## Reproduce a schedule

Use a local Git checkout on a [qualified volume](managed-checkout.md#modes-and-status)
with a supported OS boundary. On Linux install Bubblewrap and use a
local ext4 or XFS directory for `TMPDIR`. A disabled namespace or
unverified profile must not be used to qualify managed mode.

```sh
make agent-pairs-check AGENT_PAIR=edit-by-another
make team-managed-check
```

The second command requires isolation. It pins a copy of the compiler,
runs the Liyana tests and offline integration suite, and compares the
five eight-worker rounds. The GitHub Actions job saves only schedule,
stage, counts, output digest and the local command to repeat a failure.
The report omits source, process arguments, personal paths, participant
IDs and credentials. From the repository root, one way to repeat round
three or compare two independent runs is

```sh
export LIYANA="$PWD/target/tmp/team-managed-check/liyana"
export LIYANA_STD_ROOT="$PWD/std"
export TEAM="$PWD/target/tmp/team-managed-check/liyana-team"
export TEAM_REQUIRE_ISOLATION=1
python3 -B packages/team/tests/test_matrix.py Matrix.test_round_3
TEAM_MATRIX_REPORT="$PWD/target/round-a" python3 -B packages/team/tests/test_matrix.py
TEAM_MATRIX_REPORT="$PWD/target/round-b" python3 -B packages/team/tests/test_matrix.py
python3 -B packages/team/tests/verify_matrix.py target/round-a target/round-b
```

`make team-check` also runs on a host without verified worker isolation.
It lists skipped isolation tests. CI requires the managed suite on macOS
and Linux hosts with Bubblewrap user namespaces. A Linux runner refusing
the namespace probe emits a warning, runs cooperative tests and supplies
no managed qualification. No job uses a model account.

Eight supervised replays of the Codex and Claude adapter contracts race
through real MCP pipes. Barriers decide when to start. Any one worker can
win `price`. Seven must be refused. `tax` is independent. A worker keeps a
private file move but cannot reserve the overlapping path pair. Four
tasks then change price, tax, their caller and its test. Both client
assignments run. The test checks the exact combined diff, reviewer,
owners, required tests and approved Git tree. It checks file bytes and
modes, retained reads and builds, restored checkpoint consistency, one
worktree, the original staged content and one additional commit. A saved
delivery or queued request can be read again after a lost reply.

The event comparison excludes nondeterministic winner identities, order
and clocks. Each round requires exactly 42 events, including four
captures, four proposals, two completed checks and three durable outcomes
for publication, checkpoint and commit. Separate cases cover outside
saves, pause, drain, slow review, cancelled work, missing heartbeats and
renewal at exact clock boundaries. The crash suite compiles a test-only
copy that stops at durable transitions. It covers admission to the queue,
preparation, registry completion, installation, rollback, Git preparation,
locking, ref and index updates, the saved receipt and journal removal.
There is no failure injection command in the production executable.

## Equal work at different worker counts

The reference sample used macOS 27.3.1 on APFS, Apple M4 Max, 14 logical
CPUs, 36 GiB RAM, ARM64 and the optimized debug build of Liyana from
`318c9cf7`. The compiler executable had SHA-256
`9397c8e587b54db2a83e934be7c3e205a07147d1c73ec2c6680ef29f9ec72b3c`.
Other CI and client tests ran concurrently. These figures describe that
workload and host. They do not predict wall time for real coding tasks.

```sh
cargo build --locked --bin liyana
make -C packages/team load LOAD_ARGS="--rounds 5"
make -C packages/team load LOAD_ARGS="--rounds 5 --check-budget"
```

Each of five rounds alternates ascending and descending widths. There
are five batches at each width, 20 batches in all. A batch updates the
same eight declarations in the same file. One worker handles all eight
in the baseline. At eight workers, each prepares one declaration. The
coordinator combines the proposals, checks and builds the candidate,
runs `cart_total`, checks the review and publishes once. Timing starts
before draft preparation and ends at publication. The same source bytes
must result in every case. The script also compares the Git index, HEAD,
branch, staged and personal files against their starting state.

| Workers | Changes/min | Prepare p50, ms | Validate and review p50, ms | Queue p50 / p95 / p99, ms | Publish p50 / p95 / p99, ms |
|---:|---:|---:|---:|---:|---:|
| 1 | 50.55 | 1,248 | 6,545 | 158 / 160 / 160 | 1,630 / 1,764 / 1,764 |
| 2 | 44.23 | 2,320 | 6,283 | 184 / 233 / 233 | 1,694 / 1,878 / 1,878 |
| 4 | 34.88 | 5,289 | 6,219 | 158 / 168 / 168 | 1,815 / 1,871 / 1,871 |
| 8 | 23.93 | 10,796 | 7,146 | 157 / 162 / 162 | 1,770 / 2,370 / 2,370 |

All 160 changes completed. No publication needed a retry or encountered a
stale review. For these small edits, preparing and checking more private
drafts cost more than the concurrency saved. The queue includes the
default 150 ms delay. Throughput uses total changes over total elapsed
time. Percentiles use nearest rank. With five observations per width,
both p95 and p99 are the observed maximum. This sample cannot estimate
rare delays reliably.

| Workers | Peak RSS, MiB | Peak scratch, MiB | RSS after 2 s, MiB | Scratch after 2 s | Records after 2 s, KiB |
|---:|---:|---:|---:|---:|---:|
| 1 | 301.98 | 2.63 | 67.42 | 0 | 32.7 |
| 2 | 300.81 | 2.63 | 67.44 | 0 | 37.0 |
| 4 | 299.39 | 2.64 | 67.52 | 0 | 46.7 |
| 8 | 303.55 | 2.66 | 67.53 | 0 | 66.3 |

The sampler summed coordinator and descendant RSS over 1,535 observations
at roughly 150 ms plus collection time. Shared pages may be counted more
than once. Short peaks may be missed. Scratch counts the logical file
sizes of private directories beside the checkout. Records include the
coordinator's retained ledger and candidate data under Git. Cooldown
values are medians after discarding the measured drafts, leaving their
sessions and waiting two seconds with the coordinator still running.
The bare `/usr/bin/true` median was 4 ms over five trials. Admission,
isolation, running that command and cleanup together took a median
1,125 ms. This measures the whole launch path.

## Review thresholds

The opt-in comparison flags sustained throughput below 33, 29, 23 or 15
changes per minute at the respective widths. These floors are about
two thirds of the observed rates. Review queue p99 over 500 ms, publish
p99 over 5 seconds, median isolated startup over 2.5 seconds, sampled
peak RSS over 512 MiB or scratch over 4 MiB. Review median retained RSS
over 100 MiB, coordinator records over 128 KiB or any retained scratch.
Re-measure before applying those limits to another host. Operational
errors, incorrect bytes, retries or stale reviews fail this workload even
when the timing thresholds are disabled. A slower run cannot waive a
correctness check.

## Recheck with the validation watcher

The [recorded batches](../../packages/team/tests/reports/load.jsonl)
use companion `2cde5581`, compiler sources `d4653e25` and the same Mac.
The five rounds produced one output digest across all 160 changes.
There were no retries, stale reviews or retained scratch bytes.
All budgets above passed. Concurrent CI activity varied between runs,
so the timing difference cannot be attributed to the watcher alone.

| Workers | Changes/min | Queue p99, ms | Publish p99, ms | Peak RSS, MiB | RSS after 2 s, MiB | Peak scratch, MiB |
|---:|---:|---:|---:|---:|---:|---:|
| 1 | 57.98 | 159 | 1,450 | 298.58 | 67.97 | 2.63 |
| 2 | 51.09 | 181 | 1,483 | 297.28 | 67.97 | 2.63 |
| 4 | 40.31 | 161 | 1,905 | 302.92 | 68.09 | 2.64 |
| 8 | 28.93 | 158 | 1,643 | 300.97 | 68.22 | 2.66 |

The sampler took 1,340 observations. With five batches per width,
the observed p99 is the largest observation at that width. The
median isolated launch took 804 ms against 2 ms for a bare command.
Run `python3 -B packages/team/tests/test_load.py` to verify all
widths, inputs and outputs and recompute the saved summary.
