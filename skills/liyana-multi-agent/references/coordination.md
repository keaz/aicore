# Operator and review handoff

Keep each decision on its assigned connection. Loading this skill grants no role. Do not take over
a missing role without the operator's authorization.

## Prepare one managed host

For the operator only, use a trusted Liyana toolchain and its matching `std`. Run the build and
disposable tutorial from the Liyana source repository.

```sh
cargo build --locked --bin liyana
export LIYANA="$PWD/target/debug/liyana"
export LIYANA_STD_ROOT="$PWD/std"
export TEAM="$PWD/target/debug/liyana-team"
make -C packages/team all
TEAM_REQUIRE_ISOLATION=1 python3 -B packages/team/tests/test_setup.py --tutorial
```

For a real project set `project` to its absolute package path. Inspect existing staged, unstaged
and untracked work. Run `"$TEAM" doctor "$project" --json` and preview
`"$TEAM" setup "$project" --json`. Check the root, toolchain, catalog, storage and confinement.
Keep local scratch outside the checkout. Review the proposed profile before an authorized
`setup "$project" --apply`. Start a single `"$TEAM" serve "$project"` and confirm readiness with
`"$TEAM" inspect "$project" --json` in a second terminal. A refused host needs repair or an
explicit different workflow.

- For direct MCP, the operator uses `liyana-team ctl` to enroll one participant per connection.
  Store each ticket in its own private directory outside the project, readable only by its owner
  (file mode `0600`). Start `liyana-team mcp` with the absolute ticket file path as the private
  stdio bridge. Never send ticket contents to the model. The bridge does not confine other tools
  in an ordinary editor.
- For supervised native clients use the managed launcher. On the qualified Mac, Codex CLI 0.180.0
  supports `liyana-team client PROJECT codex local` through a trusted controller with separate
  stdin, stdout and stderr pipes. This route needs no model account. Claude Code 2.1.358 was
  exercised in restricted print mode. Check startup and MCP discovery without prompting a model
  using `"$TEAM" client "$project" codex probe` and `"$TEAM" client "$project" claude probe`.
  Provider turns require separate authorization, a restricted local gateway and a budget. Never
  copy login credentials into a draft.
- Supervised clients have private homes and restricted settings. Provide the relevant instructions
  through the trusted controller. Do not depend on user-installed shortcuts, install extra plugins
  or add project-local client configuration inside a draft.
- Use one authoritative host even for remote work. Unmanaged writers, writable network shares and
  ordinary desktop sessions remain outside this protection. Pause for outside edits. Use separate
  worktrees or a single writer if isolation is unavailable.

See the
[operator instructions](https://github.com/keaz/aicore/blob/main/docs/agent-tooling/managed-checkout-setup.md)
and
[tested combinations](https://github.com/keaz/aicore/blob/main/docs/agent-tooling/managed-checkout-qualification.md).

## Combine work and publish

Every mutating call below needs its own `delivery`. Store the operation IDs and inputs before
sending. Check failures even when the transport succeeds.

1. **Operator.** Assign disjoint targets and named tests. In the shop example, `price` and `tax`
   can start together. A changed `total` can depend on both, with `cart_total` depending on
   `total`. The operator schedules task IDs. Workers use the resolved proposal IDs when proposing.
2. **Integrator.** Check `liyana_tasks` for all required submissions. Call `liyana_validate` with
   the complete `proposals` array and `required` test names. Poll `liyana_result` or use a bounded
   `liyana_wait` with `run`. Cancellation of a pending validation wait can cancel the run. Require
   `passed`, the intended candidate and evidence for each required test. A missing test, failure
   or stale input blocks approval.
3. **Reviewer.** Call `liyana_impact` and `liyana_review` with that `run`. Compare the exact
   contents, modes, revision, owners, dependency order, callers, risks and results. Require extra
   tests when needed. Only after an independent decision, call `liyana_approve` with `run` and the
   displayed `review` digest. Never set `acknowledge` automatically. An approval ID is scoped to
   one reviewed candidate.
4. **Integrator.** With authority to publish, call `liyana_publish` with that `approval` and a
   unique agreed `request`. Query `liyana_publication` with the same request until a terminal
   result or a bounded timeout. Check `published` and the exact approved tree. Reconcile an
   expired decision by request ID before a fresh review and a new request. Publishing changes
   files only.
5. **Optional Git decision.** When a commit is requested, the reviewer or Git operator calls
   `liyana_git_review` with the publication request as `publication` and the intended `subject`.
   Inspect branch, HEAD, staged work, diff and `git_tree`. A reviewer uses `liyana_git_approve`
   with the same fields and `review` digest. Only the Git operator may issue `liyana_commit` with
   that separate approval and a new request. Check `liyana_publication` for `committed`, commit ID
   and the approved Git tree. Stop on ambiguous hunks or a changed base. Push remains a separate,
   explicitly authorized operator action.

## Recover a change

For a supervised client reconnect, use the same provider and `--resume PARTICIPANT` with the
previous participant ID. A new ticket replaces the old one. Stop on `editor_busy`. Never take the
directory from another live client.

For an outside edit, the operator previews the observed changes with `editor.preview` and makes an
explicit `editor.accept` decision. Preserve outside work and private drafts. Never delete
coordination files or force a retry to clear a lock.

For an unsubmitted draft, inspect `liyana_refresh`. Use its `revision` and `tree` with
`liyana_refresh_accept` only after verifying no overlap. For a prepared proposal use
`liyana_reconcile` with its `proposal` ID and original draft `tree`. Compare `outside` with
`diff`. To accept a disjoint result, send `liyana_reconcile_accept` with the original proposal,
original tree and returned `token`. Record the new ID, update dependents and repeat submission,
combined validation and review. Escalate conflicts or uncertain journal entries to the operator
with the preserved IDs.

At handoff report the package, participant, base revision, draft tree, task and proposal IDs,
validation run, named test outcomes, publication status and remaining decisions. Omit ticket
contents and sensitive data.
