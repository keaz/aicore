# Verify coordinated session changes

Use a local filesystem and the tools required by the repository's test suite.
The tests copy source into temporary projects and start independent processes.
The [client guide](sessions.md) explains the commands and recovery decisions.

## Run the checks

From the repository root, run the following commands. The workflow test is
also part of `make test-std-and-cli` and `make ci`.

```bash
cargo build --locked
"$PWD/target/debug/liyana" test compiler/liyanac/libs/diagnostics
LIYANA="$PWD/target/debug/liyana" python3 examples/e7/session_protocol/walkthrough.py
LIYANA="$PWD/target/debug/liyana" python3 examples/e7/session_team/workflow.py --publish
cargo test --locked --lib
cargo test --locked --test session_workflow_tests --test protocol_rename_tests --test upgrade_tests
cargo test --locked --test agent_protocol_tests --test agent_recipe_tests --test e7_cli_tests
cargo test --locked --test patch_command_tests
make ci
```

The two-author walkthrough uses the IDs returned on each run, including
when earlier sessions exist. The shop client uses synchronization barriers
and controlled clocks. It checks all output bytes, one recorded publication,
a test against the integrated program and an isolated checkpoint restore.
The Rust harness requests `--evidence` and validates the plan and the review,
handover, retry and activity results against the published JSON schemas.
Run each example in its own process. The test runner creates its own working
directory and compiler copy.

## What one run covers

| Issues | Cases and assertions |
| --- | --- |
| #788, #789 | CLI-first and daemon-first acquisition through a common package, source and alias. Eight contenders start together before an earlier edit and again after the edit. Each round has one owner. Legacy span-key upgrades reject ambiguous ownership. |
| #790, #791 | Both owner assignments, renamed files and IDs, reversed documents, absent, foreign and expired leases, and a reclaimed lease. Preflight and merge agree on ownership and preserve source. |
| #792 | Two rounds of six simultaneous creators plus an existing checkpoint. Each new snapshot restores in isolation and its 52 files compare unchanged. Inject failures before publication and verify private cleanup. |
| #793, #794 | Check hypothetical calls, actual edits and dry runs against diagnostic schemas. Compare repair guidance in the Liyana parser for applicable, uncertain and conflicting edits. Execute the documented two-session workflow twice in the same disposable project. |
| #795, #796 | Refuse partial indexes in strict mode, preserve structured causes and recover on the same daemon. Validate original session JSON and distinguish malformed RPC from domain refusal. |
| #797, #798 | Race renewals and check close, stale release and reclaim. Run three opposing-order intersecting batches and three disjoint batches. Validate the prior registry after rejected and failed writes. |
| #799, #800 | Check duplicate deliveries, changed preconditions, session-scoped IDs, dependency ordering, diamonds, cycles, missing and ambiguous references. Correct a rejected graph and validate again. |
| #801, #802 | Compare combined receipts and exact edits. Change imports, required absences, grants and options. Race two publishers with a checkpoint three times. Race publication with renewal, close and restore twice. Confirm standalone patch 1.0 and guarded patch 1.1 behavior separately. |
| #802, #805 | Inject stage, install, registry and rollback failures in the unit-test binary. Stop a child process after each of two installations and again after the registry commit. Verify the old or approved revision, preserved evidence on divergence and exactly one event after retry. |
| #803, #804, #805 | Inspect callers, contracts and recommended tests. Require fresh groups after a lease or revision change. Reconcile handover with committed requests, closures, activity retention gaps and later edits. |
| #806 | Exercise the shop from parallel preparation through a lost daemon response, CLI retry after expiry, fixture execution and isolated restore. |

## Source name transition

Use the command and file names shipped with each checkout. Wire version
numbers, schema identifiers and the registry's opaque declaration keys
survive a naming change. A lease or a comparison of pending file creations
treats `.aic` and `.liy` as the same source suffix. A receipt binds literal
paths and its compiler build. Moving a source or changing compilers requires
a new review.

The workflow suite runs the [source migration](https://github.com/keaz/aicore/issues/775)
with the same compiler on both sides. It also checks for a live registry or
pending transaction hidden by the new directory. To compare separate builds,
supply two compiler paths. Both must support session 1.2. The second must
support `liyana migrate`, `.liy`, `liyana.toml` and the original registry. Use each build's
matching standard library.

```bash
python3 examples/e7/session_team/migration.py "$BEFORE_COMPILER" "$AFTER_COMPILER"
```

The client runs `liyana migrate . --dry-run` and `liyana migrate .` in a
temporary copy with the original `.aic-sessions` directory. It compares the
moves, source bytes and registry, queries context and checks that a second
owner is denied. It rejects both a stale standalone receipt and a stale plan,
updates all patch paths and obtains a fresh review. It publishes only
the three migrated files and runs the cart test. This is a comparison of
compiler builds. It neither installs a migration nor changes a real project.

## Limits and evidence

The guarantee applies to cooperating processes in one checkout. It does
not cover arbitrary editors, direct file readers, standalone patch writers,
other worktrees, the Git index, network filesystems or distributed ownership.
Keep one integrator per shared index. Use a new combined review in the
destination checkout after integrating independent branches.

Record the operating system, architecture, compiler revisions, repeat counts,
test results and example outcomes with [the integration issue](https://github.com/keaz/aicore/issues/806).
Link individual acceptance evidence from [the epic](https://github.com/keaz/aicore/issues/787).
Avoid attaching raw responses that include private project or dependency paths.
