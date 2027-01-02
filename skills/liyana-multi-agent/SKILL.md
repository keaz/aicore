---
name: liyana-multi-agent
description: Coordinate Codex or Claude Code workers sharing one Liyana checkout through liyana-team and its MCP tools. Use for concurrent edits, reservations, private drafts, review, publication or reconnecting after a lost response. Apply this to coding sessions in a shared working tree.
---

# Share a Liyana checkout through MCP

One coordinator owns the live checkout, Git metadata and publication queue. Each worker edits its
own private draft. A skill, a lease or a visible MCP server alone cannot prevent direct writes.

## Before editing

1. Confirm the operator assigned this connection to the intended project, package and role.
   Discover `tools/list` for this connection. Use the advertised names and schemas, allowing for
   the client's server prefix.
2. Call `liyana_status` with `{}`. Require `mode` equal to `managed`, `ready` and `isolated` both
   true, the expected participant, role, package and trusted catalog. A worker must have no
   approval, publication-write or commit tools. If anything is missing or inconsistent, stop and
   report it. Never fall back to writing the shared files.
3. For an operator, reviewer, integrator or Git role, read
   [setup and review](references/coordination.md) before acting. As a worker, agree on the
   assignment, required tests and publication request ID. Do not take another role's ticket.

Inspect `isError`, `structuredContent.ok`, `error.kind` and the operation's state. An accepted
request can still be queued. For every tool whose schema requires `delivery`, generate a unique
stable ID using 1–96 ASCII letters, digits, underscores or hyphens. Record it before sending. Use
a fresh ID for each new mutation. Keep grants, credentials, ticket contents and private paths out
of reports.

## Worker loop

1. **Open.** Call `liyana_view` and `liyana_tasks`. Record participant, package, base `revision`,
   view `id` and `draft.tree`. Use `liyana_read` with relative `paths` and the current `tree`. Use
   `liyana_context` for a selector, or `liyana_search` for text.
2. **Reserve before changing anything.** For an assignment call `liyana_task_start` with your
   `task` and the current `schedule` digest. Wait for prerequisites. Otherwise call
   `liyana_reserve` with all affected `selectors` or `paths`. Different declarations in one file
   may have separate owners. Reserve whole paths for imports, new declarations, manifests and
   documentation, and both ends of moves. A path conflicts with declarations inside it. On
   `lock_ownership` wait, choose disjoint work or ask for reassignment.
3. **Use one edit channel per version.**
   - For direct MCP use `liyana_edit` with the full file `content`, `path` and prior `tree`. Use
     `liyana_move` or `liyana_remove` for deliberate path changes. Carry the returned `draft.tree`
     into the next call.
   - Only a supervised client with `liyana_capture` may use native tools in its verified private
     workspace. Save there, then capture with the **pre-edit** tree. Inspect `changed` and the new
     `draft.tree`. Capture covers up to 64 changed paths and 900,000 encoded bytes. Hidden files,
     binary assets and build directories stay outside the text draft. A local save alone does not
     update the proposal. Never edit live source, Git files or coordination state.
4. **Check.** If needed, call `liyana_format` with the current tree and path. Poll `liyana_result`
   with its `run` until `formatted`, then reopen the view. Use `liyana_validate` with `tree` for a
   private check. Inspect the named tests and results. A private run cannot authorize publication.
5. **Propose.** Call `liyana_propose` with the current `tree`. For assigned work use its current
   `inputs` as `depends_on` proposal IDs. Check the entire diff, scope, ownership and
   dependencies. Use `files` only after explicit whole-file review. Later saves need a new
   proposal. Link a replacement with `previous`. Use `liyana_task_submit` with `task`, `schedule`
   and `proposal` for scheduled work.
6. **Hand off.** Send the proposal ID, dependencies, tests, remaining uncertainty and agreed
   request ID to the integrator. Stay connected through validation and review. Use `liyana_review`
   on the combined run and `liyana_review_request` if a decision is needed. Observe
   `liyana_publication` with the agreed `request`, or `liyana_publication_wait` where available.
   `queued` and `not_submitted` are incomplete. Verify `published` and the reviewed tree before
   reporting publication. A commit is separate.

See [two workers changing one file](references/shop.md) for concrete MCP arguments.

## Stop and recover

| Observation | Next safe action |
| --- | --- |
| A reply is missing | Call `liyana_request_status` with the original `delivery`. If `completed`, inspect the stored `result`, including any failure. For `started` or `unknown` reconcile before retry. Only replay identical arguments with that delivery on the original connection. For a queued operation also query `liyana_publication` by `request`. |
| Lease expired or ownership changed | Check `liyana_heartbeat`. The adapter pulses while connected. A heartbeat cannot reclaim an expired lease. Reopen the draft, obtain current reservations, validate and review afresh. |
| Stale tree or outside save | Preserve both versions. On `stale_draft` compare `liyana_read` with the private file. After an MCP edit, format or reconciliation the native copy can be older. Continue on the current draft or reconcile explicitly. Stop writes on `outside_edit` and involve the operator. After reconciliation use `liyana_refresh` to preview and `liyana_refresh_accept` only for reviewed disjoint edits. With an existing proposal follow [recovery](references/coordination.md#recover-a-change). |
| Disconnect or interrupted run | Resume the same participant, role and package through the operator with a new ticket. Use `liyana_handover` for history gaps and `liyana_request_status` for earlier deliveries. Check `same_connection`. Never replay an old delivery on a new connection. Recheck reservations, draft and evidence. |

Bound waits. If progress stops, report the last confirmed state, relevant IDs and blocker. Do not
discard a draft, bypass a failed test, self-approve, or issue Git commands in the shared checkout.
