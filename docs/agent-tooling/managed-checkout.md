# Sharing a Liyana checkout

[Issue 812](https://github.com/keaz/aicore/issues/812) tracks qualification.
Use a single integrator or separate worktrees until the combination of
client, host and filesystem has passed the managed tests. Session 1.2
[already coordinates cooperating participants](session-verification.md).
An ordinary editor can save over their work. A lease is a promise among
clients using the protocol.

## Run the boundary example

From a source checkout with a C compiler, Git and Python 3, run

```sh
cargo build --locked --bin liyana
make -C packages/team check
target/debug/liyana-team status cooperative
python3 -B packages/team/tests/test_baseline.py
```

The last command prints two JSON records from throwaway Git repositories.
Each has one checkout, a staged change with a further unstaged change and a
binary untracked file. The fixture records the actual source and staged
bytes, index digest, branch, HEAD, worktree count and publication sequences.
It contains no user project files.

Three owners prepare price, tax, their caller and the cart test.
In the control, the daemon publishes once, the reply is discarded, a retry
finds the same result, the test passes and an isolated restore recovers
the old source. In the second run an outside writer changes price from
`2 * units` to `4 * units`. The old receipt returns `stale_revision`,
the outside edit stays, and no publication appears. Neither run moves
HEAD or changes the user's staged, unstaged or untracked work.

**Managed acceptance test.** Repeat the second run with a process enrolled
as a worker. Its write to the live path must fail before any byte changes,
including via a child or a path alias. The same save in its draft must
succeed. A successful live write followed by a stale result fails this test.
A separate unmanaged editor can still force a pause.

## Modes and status

Run the admission check before sharing a checkout. For example, from
the repository root run

```sh
export LIYANA="$PWD/target/debug/liyana"
target/debug/liyana-team doctor examples/e7/session_team/src/main.liy --cooperative --json
```

Leave out `--json` for a local report. Omit `--cooperative` to require
managed protection. Only a successful check in the requested mode exits
zero. Reports contain the operator's local paths. Do not forward the raw
report to another participant.

The check resolves symlinks, the worktree's Git directory, the nearest
`liyana.toml` or `aic.toml`, both registry spellings and their pending
transactions. It refuses to choose between two registries or to upgrade
an old one. Stop writers, save a backup and review `liyana migrate .
--dry-run` before choosing a migration. Inspect pending publication with
the original compiler. Recovery needs a separate operator decision.

Use a trusted executable for `LIYANA` and its matching `LIYANA_STD_ROOT`.
The daemon defaults to the same executable. A separate
`LIYANA_TEAM_DAEMON` must have identical bytes. The check reads every
session subcommand group in the negotiated contract, runs a source
check and a real CLI session request, and exchanges seven daemon requests
in a separate temporary directory. It checks the compiler digest again
afterwards. A client can pin `LIYANA_TEAM_BUILD` and
`LIYANA_TEAM_CATALOG` to the values from a verified run. Clear a stale
pin only after inspecting the new toolchain and reconnecting.

The default scratch parent is the parent of the Git checkout. Set
`LIYANA_TEAM_SCRATCH` to select another writable local directory outside
the project on the same volume. A private probe checks shared and
exclusive locks, hard links, sync and atomic replacement, then removes
its own files. Linux reports the ext filesystem family as `ext`.
The check neither changes global configuration nor runs project commands
or session recovery against the selected checkout.

## Verify process confinement

```sh
make -C packages/team managed-check
target/debug/liyana-team doctor examples/e7/session_team
target/debug/liyana-team run examples/e7/session_team -- /bin/sh -c 'echo draft > note && cat note'
```

The last command is a local operator diagnostic. It starts in an empty
private directory, limits the run to 30 seconds and discards the scratch
files afterwards. It does not grant access to the checkout. MCP clients
cannot choose a host command. The admission check probes the selected
volume with a Liyana executable and a shell child. Each must be able to
write a private file and fail to read or change the protected sibling.
The preflight and launch use the same profile. Re-run the check on
changes to the client, compiler, sandbox or storage.

On macOS the launcher requires the system sandbox profile interpreter
at `/usr/bin/sandbox-exec`. Apple marks that interface deprecated. On
Linux install the distribution's Bubblewrap package at `/usr/bin/bwrap`
and use a host that permits its unprivileged user namespaces. A missing
launcher, blocked nested sandbox or failed probe prevents enrollment.
Never relax the host policy to make a check pass.

Both launchers discard the inherited environment, mark extra file
descriptors close-on-exec and give the process private home and temporary
directories. They expose system tools and the selected compiler,
companion and standard library for reading. macOS also permits metadata
queries and the system services required for process startup.
Bubblewrap mounts selected read-only
paths in a private namespace. Do not place a
private checkout under a system tool path. The default profile grants
no general network access or inherited client integrations. Use it only
for commands that can work with those restrictions.

`make -C packages/team check` runs the portable checks.
`managed-check` also requires real enforcement. It compares the entire
throwaway checkout, an independent Git directory, another worker's files,
registry, policy and modes before and after child processes attempt
changes. It formats, checks, builds and runs a program in the draft.

The companion reports `protocol` equal to `liyana-team/1`, `mode`,
`state`, `isolated`, `ready` and a machine-readable `reason`.
`status managed` without a supervisor is degraded and exits 1.
`status cooperative` explicitly selects the cooperative contract and
never claims isolation. A usage error exits 2.

| State | Meaning |
| --- | --- |
| `ready` | The requested mode can accept work. For managed use require both `mode=managed` and `isolated=true`. |
| `degraded` | A check failed or is inconclusive. Stop admission and publication. |
| `paused` | The operator or detected drift has suspended writes. Keep pending work. |
| `recovering` | Reconcile the journal and previous grants before taking new work. |

A worker cannot set isolation, role, project, authority or time in a tool
request. Neither a prompt, an editor hook nor an MCP configuration proves
isolation. A failed managed startup never switches modes implicitly.

## Who may do what

A person chooses one host and one canonical Git checkout. Resolve symlink
aliases before identifying the Git directory and nearest package. Nested
packages may have separate session registries but share one publication
order and one index. The coordinator owns the live paths, registry,
journal, review records and Git metadata. Each enrolled worker sees a
pinned view and a private writable draft, including its own scratch space.
A formatter or test is also a worker, with a disposable copy of the exact
candidate. No worker needs a Git worktree, branch or index.

| Transition | Who initiates it | What must authorize it |
| --- | --- | --- |
| Read | Worker or reviewer | Its bound view or a complete published revision |
| Prepare and reserve | Worker | Its own draft, current connection and complete grants |
| Validate | Coordinator on request | An allowed check on the pinned combined candidate |
| Approve | Independent reviewer | Exact proposed bytes, owners, inputs, grants, dependency order and passing checks |
| Publish | Integrator through coordinator | A fresh approval and a unique request with the same inputs |
| Restore | Operator through coordinator | Paused work, inspected checkpoint and explicit restore decision |
| Stage | Git integrator | Reviewed paths and staged baseline under an explicit Git grant |
| Commit | Git integrator | A second decision on the exact tree, parent and message |
| Push | Operator outside the companion | Separate explicit authorization for the chosen remote and ref |

An unmanaged editor or ordinary Git client retains whatever permissions
the host grants it. Pause the coordinator before using one. A cooperative
client can still use the CLI and daemon but must not write in a managed
checkout. Keep the modes separate even when both use Session 1.2.

## Observable invariants

1. Exactly one active checkout owner can publish. Requests from an old
   connection cannot change the new owner's state.
2. A managed read returns bytes for one revision or a retry. It cannot
   combine a caller from one revision with a callee from another.
3. A rejected or cancelled request leaves live bytes, the original draft,
   index, unrelated files and HEAD intact. Preserve an outside edit even
   when it invalidates approval.
4. Each successful request has one durable completion and one publication
   event. Reconcile its identifier after a lost reply. A different body
   requires a different review and request.
5. File publication alone makes zero index, branch or commit changes.
   One separately approved commit contains only the reviewed changes.

## Host and recovery limits

Target local APFS on macOS and local ext4 or XFS on Linux. Require live
probes of locking, atomic rename, links and process confinement on the
selected filesystem before use. Unsupported and shared mounts cannot
claim managed readiness. These are admission requirements, not a list of
qualified client builds. A remote participant must submit to the same
host. Do not share a writable network mount between hosts.

Unmanaged readers may observe intermediate files. A privileged host
administrator, unobserved racing writers, storage loss and an incorrect
but type-correct edit are outside the guarantee. A process or power loss
requires journal inspection. Keep independent backups. When recovery
cannot distinguish old from new bytes, stop and let a person reconcile.

Start on a disposable repository, inspect both Git states and test
confinement before attaching real clients. To roll back, pause intake,
drain or cancel queued work, retain drafts and inspect both the
coordinator journal and Session 1.2 handover. Resolve pending publication
before restoring a checkpoint. Stop managed clients, detach the companion,
confirm HEAD, the index and the working files and explicitly choose
cooperative mode with one writer. Never remove a registry to clear a lock.
