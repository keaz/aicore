# Coordinated changes in a checkout

Start with the [disposable example](protocol-v1.md#collaboration-session-workflow-ag-t8).
CLI and daemon use the nearest package manifest, the same project-relative patch
paths and the same registry. See [root selection and migration](../cli-contract.md#liyana-session-output-modes).
Keep one canonical checkout for a shared plan. Other worktrees have independent state.

## Try the complete workflow

Build the compiler and use it in a disposable project. Python 3 runs the client.
The command below assumes a debug build from this checkout.

```bash
cargo build --locked
LIYANA="$PWD/target/debug/liyana" python3 examples/e7/session_team/workflow.py --publish
```

Three authors reserve their targets in parallel. The client checks the
suggested order and test coverage, renews a lease, discards the stale review
and saves a fresh one. It creates a checkpoint, sends one daemon apply and
deliberately loses the reply. A new CLI process confirms completion through
handover before repeating the request after expiry. The example checks the
bytes of all three files and the single publication event, runs the cart test,
and restores the original bytes in a separate directory. With no `--publish`
flag the client stops after preparing the plan. Use `--evidence` for the
plan and responses, which can contain local paths.

The [verification guide](session-verification.md) covers failure cases,
parallel writers and the source name transition.

## Choose a response version

Pass `--protocol 1.2` to `session` or `"protocol":"1.2"` in JSON-RPC parameters.
The [1.2 schema](schemas/session-response-1.2.schema.json) is also listed under
`schemas.session.newer_versions` in `liyana contract --json`. Existing requests
use the [1.0 schema](schemas/session-response.schema.json). New operations
and options such as `--strict` and `--overlap-only` select 1.2 when no version
is given. Older RPC clients still receive the legacy unknown-session error.
When the CLI previously had only stderr for a failed command, `--json` now
returns a 1.2 error and exits nonzero.

In 1.2, acquisition, conflicts and merge include `index.complete` and
`index.skipped_files`. Each warning includes a project-relative file, diagnostic
codes, counts and a summary. Permissive acquisition can resolve a visible name
even if an unreadable or unfinished file hides another declaration. Require
`--strict` (RPC `strict: true`) to refuse this situation. A partial index
returns `error.kind = symbol_index_partial` and `error.details.index`. Fix the
reported files and repeat the request. The daemon rebuilds the index on each
request. Release remains possible during edits.

## Respond to a failed check

Inspect `error` or each `conflicts[].cause`. The latter is attached to the
session IDs, operation IDs, patch locations and affected symbol. Expected
rejections return a domain result and CLI status 1. Malformed RPC parameters
still use JSON-RPC errors.

| Cause | Decision |
| --- | --- |
| `project_unavailable` | Check the requested project path and access to it. |
| `divergent_registry` | Stop writers and [reconcile both registries](../cli-contract.md#liyana-session-output-modes) before granting any more leases. |
| `unsupported_registry` | Preserve the registry and check the reader version against the recorded version. |
| `unknown_session` | Create a session and update the plan with the returned ID. |
| `ambiguous_symbol` | Choose a qualified module and owner from `details.candidates`. |
| `unknown_symbol` | Refresh the index and check the name. |
| `lock_missing`, `lock_expired` | Reacquire, then check again. |
| `lock_ownership` | Contact the owner or wait for release or expiry. Check `details.owner` and `details.expires_ms`. |
| `symbol_overlap` | Have the authors agree on a single edit. |
| `patch_receipt` | Read `details.reason` and `details.paths`. For `preview_again`, reconcile changed inputs and review a fresh preview. |
| `patch_conflict` | Inspect `details.operation_index`, `details.kind` and the patch before editing it. |

Recovery suggestions do not change the request or authorize a retry with revised content.

## Renew, release and close

A 1.2 acquisition returns `lock.handle`, `lock.generation` and `lock.expires_ms`.
Store these with the session ID. The project clock is in milliseconds. Use
`--now-ms` or RPC `now_ms` only for coordinated tests. At equality the lease has
expired. A successful renewal keeps the handle, advances the generation and sets
expiry to the request time plus the duration. A zero or overflowing duration fails.
A repeated 1.2 acquisition observes an existing grant without extending it.

```bash
liyana session lock renew "$owner" --handle "$handle" --generation "$generation" --lease-ms 30000 --json
# Read the generation returned by renew before releasing.
liyana session lock release "$owner" --handle "$handle" --generation "$new_generation" --json
liyana session close "$owner" --json
```

For RPC, send `session.lock.renew` and `session.lock.release` with `session_id`,
`handle`, `generation` and, for renewal, `lease_ms`. These operations need no
source lookup, including after a rename or deletion. A stale generation, lost
handle or foreign owner cannot change a grant. Read `session.list` with 1.2
and consult the current owner before proceeding. `session.close` takes
`session_id`, releases only its grants, and reports the original close time on
repeat. A closed ID cannot validate new work.

The upgrade through registry version 3 assigns handles to migrated grants in key order. See the
[legacy migration procedure](../cli-contract.md#liyana-session-output-modes).
A legacy acquisition supports selector-based release of the current legacy
grant and reacquisition to extend it. This cannot protect delayed legacy
requests from the same session. Acquiring under 1.2 or renewing by handle
requires generation checks for subsequent changes. Use handle operations
throughout a coordinated workflow.

## Reserve a signature and its callers together

In the example project, `main` calls `handle_result`. Request both names in a
single registry transaction. Use one quoted argument per selector.

```bash
liyana session lock acquire-many "$owner" --for "fn handle_result" --for main --lease-ms 30000 --json
```

The matching method is `session.lock.acquire_many`. Supply the ID returned by
`session.create` and the same project path.

```json
{"session_id":"sess-0001","targets":["fn handle_result","main"],"lease_ms":30000}
```

Check `ok` and store the handles in `locks`. Reordering names and giving two
aliases for one symbol produce the same distinct set. The request always
requires a complete index. An empty set is an error. Any blocker leaves every
prior grant unchanged. Examine all `blockers` for ambiguity, unavailable names
and owners. To detect movement since a previous response, pass its `revision`
as `--if-revision` or RPC `if_revision`. This selection revision covers package
source and package metadata, including paths and missing manifest or lockfile.
It confers no right to publish. Checks apply within one checkout and package.

## Identify and order edits

An operation key is the pair `(session_id, operation_id)`. Surrounding whitespace
is trimmed. Choose a new ID for a revised operation. The fingerprint is SHA-256
over a JSON tuple of the typed patch document (including an optional patch
receipt), the sorted, distinct list of resolved prerequisite keys and the optional
originating context revision. Operation
order within the document, target and body text matter. Object member order,
formatting outside strings and the name of the patch file do not.

In one plan, identical deliveries collapse to their first position. Changed
content under the same key causes `operation_reuse` with both zero-based
indices, files and fingerprints. Checking a plan consumes no IDs. Successful
publication reserves every key for the lifetime of the registry, including
after the session closes. Use the original request to retry a publication.

Set `protocol_version` in the [plan](schemas/session-plan-1.2.schema.json) to
`1.2` to use `depends_on`. Select `--protocol 1.2` in the client to see
fingerprints and qualified prerequisites in the output. Use the actual IDs
from session creation in these examples.

* [Helper before its caller](../../examples/e7/session_protocol/plans/dependencies.json)
  lists the caller first. The caller depends on the helper, so the helper
  runs first. When several edits are ready, the earliest submitted wins.
  Without edges the order is exactly the submitted order.
* [Cycle](../../examples/e7/session_protocol/plans/cycle.json) also makes the
  helper depend on the caller. Inspect `conflicts[].cause.details.chain`.
  A short string reference must identify exactly one key across all sessions.
  Otherwise supply both IDs. Missing and self references also reject the plan.

Use an explicit direct or transitive dependency for successive edits to the
same symbol by one session. Different sessions cannot edit the same symbol.
An edge gives no ownership and each document still has to pass its individual
checks before the combined frontend check.

## Review a combined plan

After creating the example sessions and leasing `handle_result` to the caller,
write their IDs into the [dependency example](../../examples/e7/session_protocol/plans/dependencies.json),
including its qualified reference. Work in a disposable copy.

```bash
liyana context --project . --for function handle_result --protocol 1.1 --json
liyana session plan plans/dependencies.json --json > review.json
jq -e '.valid and (.receipt != null)' review.json
jq '.edits, .receipt.inputs, .receipt.outputs' review.json
jq -e '.receipt' review.json > receipt.json
```

RPC `session.plan` takes `project`, `plan` and optional `offline`. The plan may
include the `context_revision` from the first command's `revision`. Use a
package-root context on the original program. A context for another checkout
or older sources must be refreshed before proceeding.

The review reports the ordered edits, their operation keys and the resulting
file set. Byte ranges refer to the intermediate text at each edit. Inspect
`valid`, `conflicts` and `diagnostics` before saving a receipt. An incomplete
index, a bad graph, stale context, missing ownership or failed validation
prevents approval. Neither preview nor merge publishes source.

The plan `revision` is a SHA-256 fingerprint of the typed combined receipt.
The receipt covers the canonical root, compiler version and executable digest,
protocol, offline flag, ordered operations and prerequisites, participating
lease handles, generations and expiries, review edits and final output digests.
It also covers the original context plus project source discovery, manifest,
lockfile, applicable workspace metadata, intermediate and final module reads,
and the dependency manifests the patch checker reports. A null input digest
requires absence, including every new file. External inputs use canonical
paths. Reviews are checkout-specific. Do not publish receipts containing
private paths. The receipt does not snapshot environment variables, future
resolution of external services, or arbitrary files outside compiler reads.

## Publish and recover

Review the combined preview first. Save only its `receipt` field. Supply a
unique request ID and persist the original plan, patch documents and receipt
until the outcome is known.

```bash
liyana session apply plans/dependencies.json --receipt receipt.json --request-id change-1 --json
# After a lost response, repeat the identical request, even after daemon restart.
liyana session apply plans/dependencies.json --receipt receipt.json --request-id change-1 --json
```

RPC `session.apply` uses `plan`, `request_id`, `receipt` (object or path),
`project` and optional `offline`. Keep the preview's offline setting. The
compiler reconstructs the plan on disk, checks all owners and generations,
validates the combined result, and compares the entire receipt before writing.
A completed request returns its recorded result even if later edits have
changed those files. A second ID cannot republish any completed operation.
The completion ledger is retained for the lifetime of the local registry.
The upgrade through registry format 4 preserves version 3 handles.
The current version, 5, retains completed requests and adds activity records.

For `plan_rejected`, inspect `error.details.conflicts[].cause`. For
`stale_revision`, inspect the reported paths. Refresh context, resolve the
conflict with the owner and reacquire as needed. Re-run `session plan`, review
the new edits, and submit a fresh request. Never substitute an updated
receipt for a previously approved revision. After `request_reuse` or
`operation_published`, check the prior publication before planning new work.

### What coordinates with publication

* Local session writers, checkpoint create and checkpoint restore take the
  same project lock. In a manifest-free project, a checkpoint of `src/`
  still uses its own snapshot directory but takes the parent session guard.
  A registry mutation then takes the state lock. Readers
  of plans take a shared project lock. A timeout is a reason to retry.
* Private stages hold both originals and approved outputs. A pending journal
  precedes file installation. The registry replacement commits the request.
  Before that point recovery restores originals, including missing files.
  After it, recovery verifies all approved output hashes.
* On interruption, retry the identical apply or run `liyana session recover --json`
  (RPC `session.recover`). Outcomes are `clean`, `rolled_back` and `committed`.
  Other cooperating writers refuse to proceed with a pending journal. If
  recovery reports divergence, stop writers, back up the checkout and
  `.liyana-sessions/pending-apply`, and compare the paths and before/after
  hashes in `transaction.json` with the originals in `old-N` (zero-based).
  Preserve independent edits separately. Restore a matching version for each
  affected path, then run recovery again. Do not discard the pending journal.
* Use a local filesystem supporting exclusive and shared file locks, hard
  links and atomic rename within the checkout. File data is synced, as are
  containing directories on Unix. Power-loss durability also depends on the
  filesystem. This protocol coordinates processes. An external reader may
  see intermediate files. Editors, Git operations, standalone patches,
  separate worktrees and other nonparticipating writers are outside it.

Standalone patch 1.0 retains its original overwrite behavior. Patch 1.1 checks
its own receipt for staleness. Neither checks session ownership. For shared
changes, use the combined preview and guarded apply. A receipt detects drift
in a trusted checkout. It does not authenticate a reviewer.

## Inspect callers and choose tests

Run `liyana session plan PLAN --impact --json` or send `impact: true` to
`session.plan`. The [shop example](../../examples/e7/session_team) has two
public functions in one file, a shared caller in another and a separate
cart test. Its [signature edit](../../examples/e7/session_team/patches/signature.json)
changes both the parameter list and a precondition, and updates the caller
in the same checked document.

Each `impact.findings` entry attributes a semantic difference to one operation
and a project-relative file. The report distinguishes public interfaces,
contracts, effects, signatures and implementation-only changes. It compares
each document with the preceding text. Call links come from the original
and final compiled programs, including tests outside the main module.
`direct` indicates an immediate resolved call or an edited test. Longer
call chains and test-name matches are labelled `inferred`. See `reason`,
`distance`, `in_base` and `in_candidate` before choosing tests. Nothing runs them.

Check `impact.complete` and `unknowns`. Missing test links mean coverage is
unknown. A failed document may still yield attempted interface changes and
callers from the base. These are incomplete findings. Dynamic calls, skipped
files and truncated traversal can also leave the answer incomplete. Set
`--limit N` or RPC `limit` to change the default of 256 callers traversed per
selector on each side. External consumers are outside the package analysis.

Use the report only with the matching plan revision. The receipt includes
analysis inputs and apply recomputes them. A new dependency, operation or
lease requires another review even if the same tests are still recommended.

## Prepare work in parallel

```bash
python3 examples/e7/session_team/workflow.py
liyana session plan PLAN --groups --json
liyana session plan PLAN --groups --if-revision "$reviewed_revision" --json
```

The [example client](../../examples/e7/session_team/workflow.py) creates three
sessions in a temporary project. It reserves declarations concurrently,
prepares price and tax independently, and puts the cart and its test in the
next group. It renews a lease and verifies that an old revision no longer
returns ready work. Set `LIYANA` to an executable path to select your compiler.

For RPC use `session.plan` with `groups: true` and optional `if_revision`.
This includes impact analysis. In `suggestions`, examine the blockers and
unknowns first. `groups` lists ready operations followed by later stages.
Each task names the session and operation, affected selectors and prerequisites.
Without `--json`, the CLI prints each group with its session/operation pairs
and any reasons to block or coordinate the work.
A signature change can add a preparation dependency on a changed callee.
`coordination` explains that relationship and calls out shared callers even
when two implementations can be prepared independently.

An invalid graph, unresolved caller analysis, stale revision, contested
ownership or overlapping edits prevent a ready recommendation. A missing
test link is a coverage warning. Refresh suggestions after any edit or grant
transition. Suggestions cannot acquire leases, choose agents, reorder the
submitted publication plan or approve a write. The client makes the assignment
and the reviewed plan still goes through one guarded publication.

## Resume work

Use `session.activity` for an incremental view and `session.handover` to
reconcile it with the ledger and current files. Both are read-only. For
example, after a lost response, keep the original review and request ID.

```bash
liyana session activity --after 0 --limit 50 --json > activity.json
cursor=$(jq -r '.next_cursor' activity.json)
liyana session handover plans/dependencies.json --receipt receipt.json --request-id change-1 --json
liyana session activity --after "$cursor" --json
# If the proposal is gone, the local ledger can still answer the request.
liyana session handover --request-id change-1 --json
```

* RPC activity parameters are `after` and `limit`. Save `next_cursor` only
  after handling the page. The cursor is exclusive and local to this
  registry. Continue while `has_more`. Sequence numbers order changes even
  if clocks disagree. Registry version 5 retains the last 128 events. If
  `gap` is true, read handover and the current leases before resuming. Older
  registry formats have no recorded transitions before upgrade.
* Create, acquire, renew, release, reclaim and close events identify the
  resulting registry revision. A batch shares one revision. An apply event
  names the approved plan revision. Its operation and request references are
  digests that can be joined to handover. Events omit labels, patch bodies,
  free-form identifiers and machine paths. The registry itself still contains
  session labels and local identifiers. Keep secrets out of these fields.
* RPC handover accepts optional `plan`, `receipt` and `request_id`. Compare
  `reviewed_revision`, `current_revision` and `review_status`. An unreviewed
  operation is proposed. A matching saved review is validated. Closed sessions
  leave abandoned tasks. The `completed` ledger survives event expiry.
  `outputs_match` checks whether the published bytes still exist. Publication
  is historical even after a later edit or checkpoint restore.
* For an unfinished task, read `remaining`, `tasks[].depends_on`, blockers and
  active owners with their expiries. Agree on release with the owner, create
  your own session, acquire the set, update all IDs and dependency references,
  and obtain a new combined review. Handover grants no authority. A delayed
  apply cannot use a prior generation. If a request already completed, inspect
  its recorded outcome before proposing another change.

The activity log records committed local transitions, including publication
in the same registry replacement as its request ID. Reads, previews, refusals
and retries do not append events. A log cannot prove who operated the machine
or what an external editor did. It is neither a distributed log nor a signed
audit trail.
