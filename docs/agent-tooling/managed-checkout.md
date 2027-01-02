# Sharing a Liyana checkout

[Issue 812](https://github.com/keaz/aicore/issues/812) tracks qualification.
Use a single integrator or separate worktrees until the combination of
client, host and filesystem has passed the managed tests. Session 1.2
[already coordinates cooperating participants](session-verification.md).
An ordinary editor can save over their work. A lease is a promise among
clients using the protocol.

Start with [the executable setup and recovery tutorial](managed-checkout-setup.md).
It exercises clean and dirty checkouts with offline adapters. Use
`liyana-team inspect PROJECT` for the running host's operator report.
See the [qualification record](managed-checkout-qualification.md) for
tested versions, platform limits and the live release checks.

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

The catalog includes the compiler and standard library fingerprints.
Use a local standard library with ordinary files and directories. Admission
hashes the sorted names and bytes of its `.liy` and `.aic` sources. An
observed change at enrollment, during a check, at review or before
publication invalidates that operation. On `stdlib_changed`, restore the
previous build or [upgrade the profile](managed-checkout-setup.md#upgrade-recover-or-remove).
Keep the host's OS tools, linker, headers and build settings stable as
well. The companion does not freeze the entire host toolchain.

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
private directory, limits the run to two minutes and discards the scratch
files afterwards. It does not grant access to the checkout. MCP clients
cannot choose a host command. The admission check probes the selected
volume with a Liyana executable and a shell child. Each must be able to
write a private file and fail to read or change the protected sibling.
The preflight and launch use the same profile. Re-run the check on
changes to the client, compiler, sandbox or storage.

On macOS the launcher requires the system sandbox profile interpreter
at `/usr/bin/sandbox-exec`. Apple marks that interface deprecated.
The launcher resolves Clang and the macOS SDK with `xcrun` before
each launch. Both must belong to the selected Xcode installation in
`/Applications` (including a versioned name such as `Xcode_26.6.app`)
or to `/Library/Developer/CommandLineTools`. The selected developer
directory is read-only. The admission probe reads the SDK's `stdio.h`
inside the profile. If the paths disagree or cannot be resolved,
check `xcrun --find clang` and `xcrun --sdk macosx --show-sdk-path`
in the operator's environment before retrying admission.

On Linux install the distribution's Bubblewrap package at `/usr/bin/bwrap`
and use a host that permits its unprivileged user namespaces. A missing
launcher, blocked nested sandbox or failed probe prevents enrollment.
Never relax the host policy to make a check pass.

Both launchers discard the inherited environment, mark extra file
descriptors close-on-exec and give the process private home and temporary
directories. They expose system tools and the selected compiler,
companion and standard library for reading. macOS also permits metadata
queries and the system services required for process startup.
Bubblewrap mounts selected read-only paths in a private namespace. Its
mount parents are read-only, too. Otherwise a save could seem to succeed
at the wrong path and disappear when the sandbox exits. Do not place a
private checkout under a system tool path. The default profile grants
no general network access or inherited client integrations. Use it only
for commands that can work with those restrictions.

`make -C packages/team check` runs the portable checks.
`managed-check` also requires real enforcement. It compares the entire
throwaway checkout, an independent Git directory, another worker's files,
registry, policy and modes before and after child processes attempt
changes. It formats, checks, builds and runs a program in the draft.

## Interpret status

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
| `draining` | Intake and renewals have stopped. Inspect results and let running checks finish before stopping or resuming. |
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

## Start a coordinator

In an operator terminal point `LIYANA` at the compiler. Start the
companion on a file or directory in the project.

```sh
target/debug/liyana-team serve examples/e7/session_team
```

Use a second terminal for the controls.

```sh
team=target/debug/liyana-team
project=examples/e7/session_team
echo '{"op":"status"}' | "$team" ctl "$project"
echo '{"op":"pause"}' | "$team" ctl "$project"
echo '{"op":"resume"}' | "$team" ctl "$project"
echo '{"op":"stop"}' | "$team" ctl "$project"
```

The default requires managed admission. For protocol development an
operator can explicitly choose `serve PROJECT --cooperative`. Keep
operator access private. The OS account that owns the checkout has
administrative authority. Never forward an enrollment reply to anyone
other than its assigned client.

The operator's `enroll` request specifies a `role` of `worker`, `reviewer`,
`integrator` or `git`. It may supply a display `label`, a checkout-relative
`package`, and a `transport` of `cli` or `daemon`. The default package
is the one used at startup. The separate participant socket accepts one
UTF-8 JSON line of at most 1 MiB containing a `grant` and a `request`.
It verifies the OS peer and the server-issued grant. A display label
has no authority. A worker can request `status`, `reserve` with a list
of `selectors`, and `leave`. An incomplete frame expires after 1.5 seconds.

The coordinator first locks the canonical Git directory for the whole
checkout. Then it dispatches requests in order. A compiler operation
enters the package writer guard and then its registry lock. Never call
back into the compiler while holding its writer guard. Git integration
belongs in the same checkout queue after the compiler releases its locks.
Only the coordinator writes its private `liyana-team` directory under
the Git directory. The operator and client sockets live in a private
temporary directory. A second startup reports `checkout_busy` and exits 3.

After a restart the old grants cannot authenticate, even when an
operator resumes the same participant ID with `resume` in a new
enrollment. Startup closes previous sessions and releases their leases.
It refuses unresolved registry transactions. Reconcile those with
`session handover` and a separately reviewed `session recover` before
restarting. Never copy grant values into an issue or log.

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

## Open and refresh a draft

Run the disposable example with `python3 -B packages/team/tests/test_views.py`.
It opens two worker connections on one checkout, changes different
functions in the same file, reconnects and checks the Git state.
The other example in that file reads across a three-file publication.

Send `{"op":"view"}` on a worker connection. The response identifies the
private view, its base revision, current draft tree, hashes, modes and
combined materialized byte count. The current package is the scope.
The coordinator takes the compiler's shared writer lock, rejects a pending
publication, checks the branch, HEAD and staged entries, then verifies the
file set, hashes and modes a second time. A busy lock returns `retry_read`.
It keeps two independent copies in a random, owner-only scratch directory.
No Git checkout, branch or index is created. Baselines stay private.
A query uses a third temporary copy under confinement.

Use `read` with a `paths` array, `search` with a literal `query`, or
`context` with a compiler `selector`. Pass `tree` to require a known
draft version. For `edit`, send the current tree, package-relative `path`
and full `content`. For `move`, name the destination in `to`. For
`remove`, send only the path and tree. Saves affect just this draft.
A stale save must reread. Reconnect with operator approval to recover
the draft. Send `discard` with the exact view `id` and current `tree`
to remove it. Disconnect alone preserves it.

Use `refresh` to compare the pinned base with the checkout. Inspect
`diff`, including both sides and modes, and `overlap`. To cancel, do
nothing. To carry disjoint edits forward, send `refresh.accept` with the
returned `revision` and `tree`. The coordinator builds a new pair,
checks the revision again and changes its reference before removing
the previous copy. An overlap or a changed draft stops the operation.

The text view includes tracked files and non-ignored untracked files with
the extensions `.liy`, `.aic`, `.json`, `.toml`, `.txt` and `.md`, plus
README, LICENSE, Makefile and Liyana or legacy lockfiles. Hidden paths,
target and node_modules are outside it. Review which visible text files
contain private data before admitting clients. Linked files, ambiguous
case, unsupported names and oversized inputs fail closed. Limits per copy
are 512 files, 1 MiB per file and 16 MiB total. Read up to 64 paths and
512 KiB of encoded contents at once. Exact diffs are limited to 384 KiB.
The request and reply limit is 1 MiB each.

## Keep an assignment active

A worker sends `{"op":"reserve","selectors":["price","tax"]}`. The
compiler checks the full batch against its strict index before changing
any owner. A refusal reports all blockers. The reply includes the
generation, expiry and an opaque `lease` for this set of grants.

Send `{"op":"heartbeat"}` at the returned `pulse_ms` interval.
The default lease lasts 120 seconds. The coordinator checks every
half second between operations and on requests. It renews during the
last third, using each current handle and generation. Compare `lease`
with the prior response. A change requires a fresh review. To pause a
worker, send `release` with its current `lease`. The operator's `pause`
and `drain` release all managed reservations. `leave` closes the session.
None of these actions deletes a saved draft.

After half a term without a pulse or three terms without work, renewal
stops and the coordinator attempts to release the exact grants. A clock
jump, sleep through expiry, failed renewal or restart also invalidates
the reservation. The compiler enforces expiry even if the supervisor is
busy. A heartbeat can report the new owner. It never reacquires. Inspect
the preserved draft, explicitly reserve again and repeat review.
The operator may set `LIYANA_TEAM_LEASE_MS` from 10000 to 600000 before
starting the coordinator. No participant can set the time or lease length.

Run `python3 -B packages/team/tests/test_leases.py` to reproduce a missed
heartbeat, renewal, delayed release and reassignment with local processes.

## Review an editor save

Call `propose` with the hash in `draft.tree` from a saved view. The
companion indexes both versions with `liyana symbols --strict-index` in
isolated copies. It pairs declarations by qualified name, kind and
containing block, using the compiler's byte spans. It builds typed
operations for bodies, methods, signatures, declarations and imports.
A disposable rehearsal must reproduce every byte. An unresolved caller,
a duplicate declaration, a skipped file or a different result prevents
submission. Fix callers alongside the declaration when the compiler
reports `compiler_semantics`.

A successful proposal includes `selectors`, `paths`, `files`, a typed
`patch`, a complete `diff`, and immutable operation and proposal IDs.
A retry of identical content under the same grants returns the same
record. Later saves do not update that record. Read it with `proposal`
and its proposal ID. The proposal author may inspect only their own
records through that operation.

Imports and new declarations take an exclusive path reservation as
they have no existing declaration to lease. Metadata and documentation
always need path coverage. A source creation, deletion, move, mode
change or a save outside a declaration may need explicit whole-file
review. Inspect both sides and repeat `propose` with the affected source
paths in `files`. File review records the exact bytes and absences.
It requires a separate reviewer and the combined validation before
publication. A failed symbol conversion never triggers this choice.

Use `reserve` with `paths` to cover names before editing. Include both
ends of a move. A path and a declaration inside it conflict in either
order. Names differing only by case or by the legacy source extension
share a reservation. Each package has its own assignments. Separate
nested packages, project policy, ignored names, hidden files and binary
data are outside ordinary changes. Use the operator's own workflow to
change policy. Never treat a successfully prepared proposal as permission
to write to the checkout.

Run `python3 -B packages/team/tests/test_proposals.py` to exercise
independent changes in the same file, including a real Session 1.2
plan and apply control in both orders. Run
`python3 -B packages/team/tests/test_paths.py` for the mixed source,
test, guide, manifest and lockfile preview. The publication tests take
that combination through approval and installation. They refresh a
dependency-free lock in a separate directory and compare all five
files byte for byte. For a dependency change, include a current lock
and all inputs needed for offline validation. A missing lock blocks
the run. A stale one cannot authorize publication. Nested packages
require separate coordination and cannot be edited in one batch.

## Validate the exact revision

On a managed connection use `validate` with a draft `tree` or with an
array of `proposals`. Send `required` with test names such as
`["cart_total"]`. The runner executes the full test suite and requires
each named test to have run. `result` and `cancel` take the returned
`run`. A completed cancellation reports the previous outcome. Up to
eight jobs have independent homes, temporary files, compiler caches,
reports and output binaries. The default deadline is 90 seconds, with
`timeout_ms` bounded between 100 and 300000. Each command has a separate
process group. Cancellation and timeout stop that group before cleanup.
Each group has a watcher that checks the coordinator every 50 ms. If
the coordinator exits abruptly, the watcher stops its own group. If
the watcher exits first, the coordinator stops the remaining processes
and reports `supervision_lost`. After a restart, inspect `result` for
`interrupted` with `previous_epoch`. Reopen the retained draft and
validate it again. A replacement coordinator never signals an old PID.

For a combined run the coordinator rechecks the owners, dependencies,
base revision and grant generations. It writes an exact Session 1.2 plan
for the typed edits, checks the compiler's receipt against the rehearsal
and adds reviewed file changes with matching preimages. It runs
`liyana check`, `liyana build` and `liyana test` on these bytes with
network access disabled. Packages declaring dependencies need a lockfile
and offline inputs. A dependency-free package can omit its lockfile.
A draft run has a separate scope and cannot authorize publication.
Missing tests, a failed command or a changed input invalidates evidence.
The shared result records the tree, compiler digest, options, required
tests and outcomes. It omits raw compiler streams and environment values.

Use `format` with a source `path` and draft `tree`. Only an unchanged
draft can receive the formatter's edits. Inspect its diff and submit a
fresh proposal. A separate generated file in a draft validation is
shown for review and invalidates the run. To keep it, save it into the
draft and validate the resulting change.

Run `python3 -B packages/team/tests/test_validation.py` to reproduce
parallel cart totals, a failing combined test and its correction, a
missing required test, formatter contention, cancellation, expiry and
loss of either the host or the validation watcher.

## Hand the checkout to an editor

When the first managed worker joins a package the coordinator keeps
a private comparison copy under Git metadata. It compares the branch,
HEAD, staged entries, raw index, package file set, modes and exact
contents every three seconds between operations. It also checks before
reservations, proposals and integration decisions. It needs no editor
plugin or file notification. The index limit is 16 MiB. The comparison
copy has the same limits as a view.

For a planned change, send `{"op":"editor.begin"}` through `liyana-team
ctl`. If it reports busy, let validation finish and release reservations
or explicitly drain work first. Wait for the paused state. Make the
edit, then send `{"op":"editor.preview"}`. Unexpected changes also pause
intake and retire active reservations. Inspect the operator-only diff
and Git flag. Participants can still read their drafts. A plain resume
cannot accept an outside edit.

Send `editor.accept` with the exact `observed` token and a `choice`.
Use `preserve` to stay paused with the private drafts and outside
version intact. Use `incorporate` to adopt the observed baseline or
`withdraw` with a proposal ID to retire that proposal and adopt the
baseline. All workers must explicitly refresh, reserve and review
again. A second outside edit requires another preview. None of these
commands writes to the live source or the Git index.

An arbitrary host process can still save between filesystem checks.
Do not rely on detection to protect a racing editor. Pause first.
Stop on a pending journal or an ambiguous installation. Keep both
versions and the journal for inspection. Run
`python3 -B packages/team/tests/test_drift.py` to check a timestamp-
preserving edit, a planned handoff, an added file and independent
branch, commit and index changes.

## Connect one local MCP client

Start one coordinator for the checkout. For each client run the
following from a trusted terminal. Use a different private directory
and enrollment for each process. Keep the private directory outside
the project and any sandbox visible to the worker.

```sh
umask 077
ticket_dir=$(mktemp -d)
ticket_dir=$(cd "$ticket_dir" && pwd -P)
printf '%s\n' '{"op":"enroll","role":"worker","label":"cart","transport":"daemon"}' |
    liyana-team ctl "$project" > "$ticket_dir/worker.json"
liyana-team mcp "$ticket_dir/worker.json"
```

Configure the last line as a stdio command using absolute paths. The
adapter is a trusted bridge. Never put the ticket contents in prompts,
tool arguments or logs. It checks a private directory and a mode 0600
file, then verifies the role, identity and catalog against the host.
Use `cli` for the alternate Session transport. The adapter negotiates
MCP `2025-11-25` or `2025-06-18`, advertises tools only and keeps stderr
separate. Input lines are limited to 1 MiB and replies to 3 MiB.

The initial status check can queue behind a publication or checkpoint.
After the local socket connects, the adapter allows up to 45 seconds
for that reply, the same as for a tool request. A failed handshake
submits no change. The one-shot CLI prints `connection_refused` and a
reason such as `stale_catalog` on stderr. The adapter never resends a
mutation automatically.

Start with `liyana_status`, then `liyana_view`. Inspect the schemas in
`tools/list` for this role and mode. Use a fresh stable `delivery` for
each mutation. After a lost reply, ask `liyana_request_status` with
that ID before retrying. Replaying the same arguments returns the saved
outcome. A different request with that ID is refused. If the host
reports an unresolved delivery, reconcile first. Domain errors carry
a kind and a recovery action. Invalid protocol frames use JSON-RPC
errors. Cancelling a pending `liyana_wait` requests cancellation of the
participant's own validation. Closing stdin detaches the participant.
For a reconnect use operator enrollment with `resume` set to the old
participant ID, the same role and package, and a new ticket.

Run `python3 -B packages/team/tests/test_mcp.py` for the offline
protocol and interruption fixtures. With the optional Python MCP SDK
and jsonschema installed, run `python3 -B packages/team/tests/sdk_smoke.py`
to check the tool schemas over five simultaneous connections. Two workers,
one reviewer, an integrator and a Git operator take a pair of edits
through combined testing, approval, publication and a separately reviewed
local commit. Both tests run without a model account.

## Assign a group and inspect the combined effect

The operator sends `schedule` with the ID of a `participant` in the
package, the current `revision` from `tasks`, an array of `tasks` and
the `required` test names. Each task has a short `task` ID, one worker
`owner`, canonical `selectors` such as `function shop.math.price` or
relative `paths`, and optional `depends_on` task IDs. Use one assignment
per worker in a group of up to 16. Include `previous` with the last
schedule digest to replace the group. Send an empty array to withdraw
it. Review the whole reservation set before reassigning a worker.
A changed assignment releases its set and preserves the private view.

Each worker calls `tasks`, then `task.start` with its `task` and
`schedule` digest. Only successful reservation starts work. Include
the task's `inputs` as `depends_on` when proposing. Send `task.submit`
with the task, schedule and proposal ID. Finished means prepared for
review. Every assignment in the active group must be finished before
combined validation. A worker may check its private draft earlier.

Ask for `impact` with the combined `run` ID. Inspect the compiler's
preparation groups, changed signatures, effects, contracts, inferred
callers and unknowns. The host checks whether the plan still matches
the assignments and ownership. These suggestions never assign work
or approve a change. Required test names from the schedule are added
to every combined run. Run `python3 -B packages/team/tests/test_tasks.py`
to see four individually passing drafts fail together, then pass after
the fourth author corrects the test expectation.

## Refresh a prepared change

Use `reconcile` with your immutable `proposal` and original draft
`tree`. Compare `outside` (old base to observed checkout) with `diff`
(observed checkout to your proposed result). The preview never writes
the checkout or replaces your draft. If a declaration you own changed,
a file moved, its imports changed or a destination appeared, inspect
the reported paths and resolve the conflict explicitly.

To accept the preview, send `reconcile.accept` with those same arguments
and the returned `token`. The coordinator rereads the base and grant
generation, replays the typed operations on a fresh private copy and
reserves the new proposal. Its `previous` ID links to the original.
Update obsolete prerequisites with a new proposal, resubmit assignments
and run combined validation again. Approval never follows the old ID.

The fourth distinct observed base parks the proposal. An operator can
send `proposal.resume` or `proposal.withdraw` with the original proposal
ID. Withdrawal leaves the worker's draft intact. Run
`python3 -B packages/team/tests/test_reconcile.py` for both orders of
edits in one file and for the conflict, retry and parking cases.

## Review and publish

Ask for `review` with the combined `run`. Inspect `diff`, `inputs`,
`validation`, `impact`, `suggestions`, `tasks` and `risk`. A reviewer
calls `approve` with the displayed `review` digest and run ID. With
uncertain coverage, require an additional named test or have the
reviewer set `acknowledge` after considering the gaps. A failed test
always blocks approval. The default decision expires after five minutes.
Keep the reviewer and responsible workers connected through publication.

An integrator sends `publish` with the separate `approval` ID and a
stable `request`. Poll `publication` with this request. Queue position
starts at one. The shared queue defaults to 16 entries and a 45 second
deadline. An integrator can send `publication.cancel` before installation
starts. Afterwards, always consult the recorded outcome. A completed
request retains its identity through coordinator restarts. A second
request cannot publish a stale revision.

If the decision has already expired, `publish` returns `approval_expired`
without adding a queue entry. If it expires while waiting, `publication`
reports `rejected` with the same reason. Look up the original request
before deciding what to do next. Review the current inputs again and
use a fresh decision and request ID for a new attempt.

For the one-shot CLI, pipe one JSON object to `liyana-team tool`
with the absolute ticket path. Use the same names and arguments as
MCP. For example, to check progress send
`{"name":"liyana_publication","arguments":{"request":"cart-01"}}`.
The ticket is borrowed for one call. For mutations include both the
transport's `delivery` ID and the operation's `request` ID if it has
one. An MCP adapter supplies heartbeats for long-running workers.

The coordinator rechecks all inputs including the latest test evidence
and the digest of each plan file. It uses `session apply` for typed
operations and checks `session handover` before and after. Path changes
are staged privately and installed under the package writer guard.
An occupied destination stops installation. The coordinator keeps the
transaction journal and previous contents until it verifies the entire
candidate. A pending transaction blocks later writers. No Git commit
occurs during publication.

Integrators can also queue `checkpoint` with a stable request ID. An
operator uses `checkpoint.restore` with that ID through `ctl` to verify
the compiler snapshot in a new private directory. Inspect and remove
that directory when finished. A compiler checkpoint covers the files
in its own manifest. Preserve unrelated files and the Git index separately.

Run `python3 -B packages/team/tests/test_publication.py` for the barrier
race, lost reply, two isolated restores, contention, expiry, changed
receipt, file moves and fresh review of a competing proposal.

## Approve a separate local Git commit

A successful publication changes files only. A participant with the
`git` or `reviewer` role sends `git.review` with the `publication`
request ID and a single-line `subject`. Review the exact proposed
`diff`, paths, Git tree, current branch and HEAD. Compare the staged,
unstaged and untracked paths in `status`. Only a reviewer can send
`git.approve` with the same arguments and that `review` digest. Only
a `git` participant can then send `commit` with the returned `approval`
and a fresh `request`. Poll `publication` with the latter ID. An
application approval cannot be used as a Git approval.

The coordinator constructs the patch from approved preimages and
postimages. It checks that the patch applies independently to HEAD and
the user's staged content. Temporary Git index files stay private to
the integration step. Workers never get an index. The live index lock
protects installation after hooks, signing and the branch check. Git
commits respect configured commit signing and hooks. A hook that changes
the reviewed message or tree requires a new decision. A post-commit
hook failure is reported with the committed outcome.

If hunks overlap, an input changes, HEAD is detached, a lock is busy,
or a merge or rebase is active, leave the state in place and hand off
to a human. Detaching HEAD after approval invalidates that decision
even when it still points at the same commit. Use `editor.preview` to
check for `detached_head` if a periodic check paused the checkout
before Git review. Confirm the intended branch with the operator.
Sparse, split and linked-worktree indexes are outside this integration
path. For a manual commit, pause the checkout, inspect both staged and
unstaged changes, and reconcile the new HEAD before resuming. On an
ambiguous result inspect the request and history before doing anything
to the index. There is no agent tool for pushing or switching branches.

Run `python3 -B packages/team/tests/test_gitcommit.py` for the same-file
partial stage, race and replay, tracked file moves, refusal and failed
signing and hook checks. All Git fixtures are local and disposable.

## Restart, inspect and hand over

Poll `activity` with the last `next` cursor as `after`. A page returns
at most 128 events. Default retention is 256 events per package. The
operator can set `LIYANA_TEAM_HISTORY` from 8 to 1024. A true `gap`
means older events have expired. Use `handover` for current assignments,
required tests, ownership expiry, queue position and open drafts, then
query `publication` by request ID for any missing completion. Durable
outcomes survive event retention. Keep request IDs opaque and free of
personal information. Events omit source, commands, prompts, ticket
secrets, display labels and host paths. A worker uses `review.request`
to put a combined run on the activity stream for a reviewer.

A replacement needs operator enrollment with the prior participant ID
as `resume`. That replaces the connection proof. A new participant can
see that work is open but cannot inspect another worker's draft. Reserve
again and submit a fresh review. Do not share tickets.

Restart `serve` for the same project and compiler after an interruption.
An unfinished managed transaction starts in `recovering`. New workers
and publications remain blocked. As operator, send `recovery.preview`
through `ctl`. Inspect the request, step, affected paths, registry
status and observed state. Send `recovery.accept` with the exact
`request`, `observed` and displayed `choice` only after inspection.

- `recover_registry` asks Session 1.2 to resolve its own journal. Read
  the new preview and make a separate decision about file installation.
- `finish_files` verifies the compiler's recorded outcome and completes
  missing reviewed files. `abort_files` requires the original revision.
  For a file-only transaction with `can_rollback`, the operator may
  choose `rollback` to restore the recorded preimages.
- `finish_commit` verifies the branch, commit, tree and index, then
  completes the index replacement if needed. `abort_commit` requires
  the original HEAD and index. Recovery never runs a second commit.
- `inspect_divergence` requires manual resolution. Keep the transaction
  directory and both versions. Copy the newer work to a private location,
  compare it with the recorded preimage and approved result and resolve
  each path with its owner. Never delete an unknown index lock or roll
  back over a later save. Preview again after a deliberate repair.

A standalone compiler journal without a managed transaction still
blocks startup. Inspect it with the compiler and use an explicitly
authorized `liyana session recover` before reopening the coordinator.

Run `python3 -B packages/team/tests/test_handover.py` and
`python3 -B packages/team/tests/test_recovery.py` for an expired cursor,
connection retirement and process interruption. The latter compiles
a disposable instrumented copy. Production has no fault selector.

## Let a remote worker join

Remote participation is optional. A normal `serve` creates two private Unix
sockets and no network listener. The active checkout, clock, toolchain, index,
reviewer and publication queue stay on the host. Do not mount the project,
registry, scratch space or Git directory on the client.

1. Check out the project on the host, confirm managed admission and start the
   coordinator there. Use a package whose entire selected view may be read
   by that participant. A tracked configuration file can contain sensitive
   data. Inspect that scope first.
2. In an operator terminal create a separate private directory outside the
   checkout. Save the result of `{"op":"remote.enroll","role":"worker"}` from
   `liyana-team ctl PROJECT` in a new mode 0600 file there, with a 0700 parent.
   Keep it on the host. Use a separate file and transport identity for each
   person. Never send the grant to the peer.
3. Have the administrator restrict that identity to the absolute command
   `/path/to/liyana-team relay /private/dir/worker.json` with no shell,
   forwarding, environment overrides, startup scripts or terminal. For
   OpenSSH use a dedicated identity with [restrict and a forced command](https://man.openbsd.org/sshd.8#AUTHORIZED_KEYS_FILE_FORMAT).
   Verify host identity and the effective server policy first. A general
   login with checkout access is outside this boundary. The relay refuses
   an extra client command or terminal. It never parses the remote command.
4. Run the client with `ssh -T restricted-alias` as its MCP stdio transport.
   Use protocol `2025-11-25` or `2025-06-18`. The host checks the ticket,
   current epoch, catalog and worker role on connection. Hold one channel
   per ticket. Call `liyana_heartbeat` every quarter of the lease term
   during active work. The relay never renews on behalf of a silent peer.
   No remote tool can approve, publish, restore, stage or commit.
5. Reconnect to the same relay after a disconnect. Inspect a lost operation
   via `liyana_request_status` and a queued or completed publication via
   `liyana_publication` with its request ID. Only retry identical input.
   On loss of ownership reserve and validate again. On host replacement
   the operator must issue a fresh enrollment with `resume` set to the
   previous participant ID. The old generation stays invalid.
6. Revoke with `{"op":"remote.revoke","participant":"ID","epoch":"EPOCH"}`
   through the **operator** socket. Remove the restricted identity and its
   ticket. The checkout retains unsent drafts for explicit handover or
   discard. Revocation also releases the host-side session. Review any
   in-flight publication using its durable ID.

Only protocol traffic passes over this channel. This includes requested
package text and diffs, file names, hashes, test summaries, assignment and
ownership metadata, activity and publication outcomes. It excludes host
tickets, Git objects and private peer drafts. Initialization times out
after 30 seconds. A silent peer loses renewal after half a lease term, and
an entirely idle connected worker stops renewing after three terms. A
partition cannot establish another owner or publish offline.

Run `python3 -B packages/team/tests/ssh_trial.py host` in a disposable
environment with the built binaries. The fixture prints the fixed relay
command and base revision, then waits for a remote tax proposal. On the
second host run `python3 -B packages/team/tests/ssh_trial.py client ssh -T restricted-alias`
against that command. The test harness can also use a trusted VM runner to
invoke the printed command directly over SSH. This tests transport and
protocol behavior. Production SSH account restrictions need separate
administrative verification. Compare both revision IDs, one worktree,
unchanged index and the source digest. Run `tests/test_relay.py` through
the package test target for the local two-endpoint fault cases.

## Codex and Claude Code in one project

These are opt-in command-line adapters. The supported test surface is a
launcher-owned process in a fresh private directory. An existing terminal,
the Codex desktop app, a Claude extension or an IDE with another writable
project root is outside that boundary. Use a separate checkout for those
writers. No global MCP entry, hook, browser, login or trust setting is
needed. Keep the original checkout out of other agents' writable roots.

Start the managed coordinator as described above. From an operator shell
with trusted binaries on `PATH` and `LIYANA` set, run the following offline
checks. Supply the same project directory in both commands.

```sh
target/debug/liyana-team client "$project" codex probe
target/debug/liyana-team client "$project" claude probe
```

`probe` runs the installed version command and the client's own MCP
discovery protocol in the restricted environment. It sends no prompt.
The current pins are `codex-cli 0.180.0` and `2.1.358 (Claude Code)`.
Any other version requires a fresh qualification. A successful first line
is a local JSON status report. Check `mode`, `root`, `participant`, `role`,
`workspace`, `revision`, `tree`, `origin`, `tools` and the compiler and
catalog fingerprints. A probe detaches on exit. Keep those paths private.

| Check | Codex CLI | Claude Code CLI |
|---|---|---|
| Configuration | Strict, ephemeral [app server](https://developers.openai.com/codex/app-server) with required stdio MCP, web search and subagents disabled | [Restricted print mode](https://code.claude.com/docs/en/cli-reference), explicit stdio MCP only, empty setting sources, Chrome, slash commands and session persistence disabled |
| Discovery | `mcpServerStatus/list` | `mcp_status` |
| Decisions | Named [worker tool approvals](https://developers.openai.com/codex/config-reference/). The driver declines command or file elevation requests | [Noninteractive permissions](https://code.claude.com/docs/en/permissions) allow the named worker tools, Read, Edit, Write, Glob, Grep and a limited set of Bash commands. Other prompts fail |
| Isolation | The outer verified OS profile covers the app server, its external sandbox turn and children | The outer profile covers the CLI, native file tools, Bash and children even without a hook |

Both launchers start with private home and temporary directories, a
read-only worker ticket, and access to the worker socket. A write probe
must succeed inside private state and fail outside. Discovery must find
only the expected server and complete worker tool list. An integrator,
reviewer or Git ticket must never be given to a client. A refused launch
has no fallback to normal CLI permissions.

In a client shell, `liyana` runs the compiler from the admission check.
The launcher places a private, read-only command ahead of the system
tools. It never adds the operator's shell settings or other executables
from the build directory. On macOS the client uses `C.UTF-8` so that
the shell preserves non-ASCII compiler and library paths on startup
and reconnect. Choose scratch paths without a colon, which
the shell treats as a search path separator.

### Direct access from a local Codex agent

MCP does not need a model account. An existing agent can use the worker
tools over [stdio](#connect-one-local-mcp-client). To also exercise the installed
Codex CLI's file tools on macOS, run this example after building the
companion. It uses a disposable project and the pinned Codex version.

```sh
make -C packages/team codex-local-check
```

The [example controller](../../packages/team/tests/installed_codex.py)
starts two Codex app servers. It calls the native file, command and MCP
operations directly. No model turn is started. Each process has a private
workspace, a temporary home, its own worker ticket and no gateway.
The exercise checks the contested declaration, rejects an incomplete
cart, reviews the exact combined diff and verifies the approved Git tree.
It also interrupts a launcher and resumes the saved draft.

To connect an operator-controlled agent to an existing managed project,
start `liyana-team client PROJECT codex local` as a child process. Connect
all three standard streams to separate pipes. Files, terminals and
sockets are refused. Read the single status line on stdout first. Drain
stderr separately without publishing its contents. Use the status
`workspace` as the working directory and keep the participant ID for
an explicit `--resume PARTICIPANT` after disconnect.

The remaining lines use the pinned Codex app-server protocol. Send
`initialize` and `initialized`, start an ephemeral thread with
`thread/start` and check `mcpServerStatus/list` against the status line.
Use `mcpServer/tool/call` with that thread, the server name `liyana`,
the worker tool name and its arguments. Use `fs/readFile` and
`fs/writeFile` in the private workspace and `command/exec` under the
external sandbox with restricted networking. The verified outer profile
covers all three. Refuse unexpected permission requests. Closing the
input pipe ends the session. The supervisor also stops the process
group on launcher loss or after 15 minutes. Resume with a new thread.

Only a trusted local controller should hold these pipes. They carry the
app-server protocol, including file and command requests. Never expose
them to another worker, forward them over a network, pass account
credentials or start model turns on this connection. A controller with
independent write access to the checkout is still an outside writer.
Use the [optional gateway](#optional-gateway-and-offline-checks) for a
separately authorized provider turn.

### Ordinary edits and review

Choose a short, unique publication request ID with the integrator before
starting. For example, a worker assigned `shop.math.price` can use this
sequence inside its managed project.

1. Call `liyana_status` and `liyana_view`. Check any assignments in
   `liyana_tasks`. Save `draft.tree`. Use `liyana_task_start` for assigned
   work or reserve the declaration. Wait on `lock_ownership`. Work on a
   disjoint task or ask the operator to reassign it.
2. Apply a patch or use Edit and Write in the current private directory.
   Call `liyana_capture` with that tree and a new `delivery`. Check
   `changed` and the returned tree. Capture covers the
   [bounded text projection](#modes-and-status), including deletions and
   executable bits. Hidden files, binary assets and build directories are
   outside the projection. Unsupported changes stay in the private
   directory. A capture is limited to 64 changed paths and 900,000
   encoded bytes. Split larger changes. Never assume a background save
   has reached the coordinator.
3. Call `liyana_propose` on the returned tree. Check the complete diff,
   ownership and prerequisite IDs. For assigned work submit the proposal
   to its task. The integrator validates the full list with the required
   tests. Use `liyana_review` to inspect the candidate and
   `liyana_review_request` to ask for a decision. A separate reviewer
   approves the exact run.
4. Stay connected during review. `liyana_publication_wait` takes the
   agreed `request` and an optional `timeout_ms`. It waits up to 30 seconds
   by default. `not_submitted` and `queued` are incomplete. Stop waiting
   or check again. Cancellation only stops the wait. It cannot cancel a
   publication. Inspect the final tree and result. Commit approval is a
   separate decision. Leaving closes the connection and releases claims.

Use `liyana_request_status` with the original delivery after a lost reply.
Read the stored result before attempting another change. If the lease
generation changed, reserve again and obtain fresh validation and review.
On `stale_draft` compare both versions. A direct MCP edit or a reconcile
can make the native directory older than the coordinator draft. Capture
refuses to replace the newer draft. Retain both, inspect `liyana_read` and
continue on the coordinator draft via MCP or explicitly reconcile.

Append `--resume PARTICIPANT` to the same provider's launch to reuse its
saved directory after a disconnect. A new connection rotates the ticket.
`editor_busy` means another instance still owns that directory. For
`unexpected_client_settings` inspect and move aside any local `.codex`,
`.claude`, `.git` or `.mcp.json` in the private project before retrying.
For `coordinator_unavailable`, `adapter_unverified`, `unqualified_version`
or `client_boundary_unverified` stop, compare tool versions, run `doctor`
and repair the managed host. A fresh enrollment never authorizes a stale
review.

### Optional gateway and offline checks

`client PROJECT codex|claude run PORT` is experimental on macOS. It takes
one line of prompt text on stdin and requires `LIYANA_TEAM_MODEL`. Run it
only with explicit permission for model use and for the project content
that the provider will receive. An operator must first supply a dedicated
loopback gateway, restrict it to the intended provider, model and
request budget, and shut it down after the run. There is no general
network access or inherited login. Anyone able to run code within that
client can contact its gateway. Never expose an unrestricted proxy.

The gateway listens on `127.0.0.1` at the given port between 1024 and
65535 and accepts Responses at `/v1/responses` for Codex or Messages at
`/v1/messages` for Claude Code. Claude also needs a single-use, 48-digit
lowercase hexadecimal `LIYANA_TEAM_LOCAL_TOKEN` matching its gateway.
This value is local to the run. The launcher passes it to the client in
the environment and sends only the prompt through a fresh pipe. The
gateway must check the authorization header and refuse a request that
includes this value in the body. Keep provider credentials outside the
client environment. The launcher removes transient settings and the
ticket when the process exits. It preserves the private project for
recovery. No user account configuration is rewritten.

For reproducible testing with no paid calls use

```sh
python3 -B packages/team/tests/test_clients.py
python3 -B packages/team/tests/installed_clients.py --rounds 3
python3 -B packages/team/tests/installed_restart.py
```

The first test uses a supervised Python replay in place of each client.
The other two require the pinned installed macOS CLIs. They bind temporary
loopback ports and return scripted responses from a disposable shop
fixture, without any upstream request. The restart test exercises shell
and formatter permissions before and after a new coordinator takes over.
It checks the saved capture by delivery ID and retains the original
private files. These tests cannot establish live model support.
See the [independent-agent results](managed-checkout-qualification.md#local-agent-and-claude-code-trials)
and [#834](https://github.com/keaz/aicore/issues/834) for the live evidence.

## Repeatable contention and load checks

Use [the offline schedules and measurement report](managed-checkout-load.md)
for the required host checks, crash cases, commands, timings and resource
budgets. Pausing or draining rejects unstarted queue entries with a durable
reason. An outside save can pause the host before a request reaches the
front. Inspect its saved outcome and obtain fresh review after reconciling.
A pending installation still requires explicit recovery.
