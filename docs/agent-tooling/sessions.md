# Coordinated changes in a checkout

Start with the [disposable example](protocol-v1.md#collaboration-session-workflow-ag-t8).
CLI and daemon use the nearest package manifest, the same project-relative patch
paths and the same registry. See [root selection and migration](../cli-contract.md#aic-session-output-modes).
Keep one canonical checkout for a shared plan. Other worktrees have independent state.

## Choose a response version

Pass `--protocol 1.2` to `session` or `"protocol":"1.2"` in JSON-RPC parameters.
The [1.2 schema](schemas/session-response-1.2.schema.json) is also listed under
`schemas.session.newer_versions` in `aic contract --json`. Existing requests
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
| `unknown_session` | Create a session and update the plan with the returned ID. |
| `ambiguous_symbol` | Choose a qualified module and owner from `details.candidates`. |
| `unknown_symbol` | Refresh the index and check the name. |
| `lock_missing`, `lock_expired` | Reacquire, then check again. |
| `lock_ownership` | Contact the owner or wait for release or expiry. Check `details.owner` and `details.expires_ms`. |
| `symbol_overlap` | Have the authors agree on a single edit. |
| `patch_receipt` | Read `details.reason` and `details.paths`. For `preview_again`, reconcile changed inputs and review a fresh preview. |
| `patch_conflict` | Inspect `details.operation_index`, `details.kind` and the patch before editing it. |

Recovery suggestions do not change the request or authorize a retry with revised content.
