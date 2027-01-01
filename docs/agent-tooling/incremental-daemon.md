# Incremental Daemon Protocol (AG-T4)

*For AI agents that write Liyana programs.*

`liyana daemon` exposes a line-delimited JSON-RPC 2.0 interface over stdio for long-lived check/build and collaboration-session workflows.

Goals:

- Reuse parse/check/build work across requests.
- Invalidate cache entries deterministically using content hashes.
- Keep warm and cold outputs equivalent.

## Start daemon

```bash
liyana daemon
```

Each request is a single JSON line. Each response is a single JSON line.

## Supported methods

- `parse`
- `check`
- `build`
- `session.create`
- `session.list`
- `session.lock.acquire`
- `session.lock.acquire_many`
- `session.lock.renew`
- `session.lock.release`
- `session.close`
- `session.conflicts`
- `session.merge`
- `session.plan`
- `session.apply`
- `session.recover`
- `session.activity`
- `session.handover`
- `stats`
- `shutdown`

## `check` request

```json
{"jsonrpc":"2.0","id":1,"method":"check","params":{"input":"examples/agent/incremental_demo/app/src/main.liy","offline":false}}
```

`input` is a file or a directory with `liyana.toml`. A directory is checked as `liyana check <directory>` does: its main file and each other file under `src`.

`check` response includes:

- `protocol_version`: protocol envelope version (`1.0`)
- `phase`: fixed value `check`
- `ok`: `true` when `diagnostics[]` has no errors
- `cache_hit`: whether frontend output came from daemon cache; for a directory, whether all of it did
- `fingerprint`: content key for the project, dependencies and standard library. An empty key means this result cannot be reused.
- `has_errors`: compatibility mirror of `!ok`
- `diagnostics`: frontend diagnostics
- `duration_ms`: wall time for the request

## `parse` request

```json
{"jsonrpc":"2.0","id":0,"method":"parse","params":{"input":"examples/agent/incremental_demo/app/src/main.liy"}}
```

`parse` response includes:

- `protocol_version`: protocol envelope version (`1.0`)
- `phase`: fixed value `parse`
- `input`: canonical machine path (absolute, symlink-resolved existing prefix, `/` separators)
- `ok`: `true` when parser diagnostics contain no errors
- `ast_items`: parsed top-level item count (`0` when no AST is produced)
- `diagnostics`: parser diagnostics

## `build` request

```json
{"jsonrpc":"2.0","id":2,"method":"build","params":{"input":"examples/agent/incremental_demo/app/src/main.liy","artifact":"exe","output":"target/incremental-demo","debug_info":false,"offline":false}}
```

`build` response includes:

- `protocol_version`: protocol envelope version (`1.0`)
- `phase`: fixed value `build`
- `ok`: `true` when the build succeeds. Both new builds and cache hits include warnings.
- `cache_hit`: whether artifact build was reused
- `frontend_cache_hit`: whether frontend output was reused
- `has_errors`: compatibility mirror of `!ok`
- `input` / `output`: canonical machine paths (absolute, symlink-resolved existing prefix, `/` separators)
- `output_sha256`: artifact digest for parity verification
- `diagnostics`: build/codegen diagnostics (if any)
- `duration_ms`: wall time for the request

## `stats` request

```json
{"jsonrpc":"2.0","id":3,"method":"stats","params":{}}
```

Returns request counters and cache hit/miss counters.

## Session versions

Pass `"protocol":"1.2"` in `params` for [structured recovery and index status](sessions.md). The CLI and the daemon dispatch to the same command. A malformed parameter is a transport error. Expected domain failures in 1.2 return a result with `ok: false`. For example, after creating a session, substitute its ID below.

```json
{"jsonrpc":"2.0","id":8,"method":"session.lock.acquire","params":{"project":".","protocol":"1.2","strict":true,"session_id":"sess-0001","target":["function","demo.session.handle_result"]}}
```

## `session.create` request

Use a disposable copy. The following messages illustrate a fresh registry. Substitute the returned IDs in both the lock request and a copy of the plan before sending the requests. See the [executable walkthrough](protocol-v1.md#collaboration-session-workflow-ag-t8).

```json
{"jsonrpc":"2.0","id":9,"method":"session.create","params":{"project":"examples/e7/session_protocol","label":"alpha","now_ms":100}}
{"jsonrpc":"2.0","id":10,"method":"session.create","params":{"project":"examples/e7/session_protocol","label":"beta","now_ms":101}}
```

Creates a deterministic session id rooted at the supplied project path.

## `session.lock.acquire` request

```json
{"jsonrpc":"2.0","id":11,"method":"session.lock.acquire","params":{"project":"examples/e7/session_protocol","session_id":"sess-0002","target":["function","handle_result"],"operation_id":"op-valid-modify","lease_ms":30000,"now_ms":1000}}
```

Contention is modeled as a normal `result` payload with `ok: false`, `denied_by`, and an optional current `lock`, rather than a JSON-RPC transport error.

## `session.conflicts` request

```json
{"jsonrpc":"2.0","id":12,"method":"session.conflicts","params":{"project":"examples/e7/session_protocol","plan":"examples/e7/session_protocol/plans/valid_plan.json","now_ms":1001}}
```

Use the same clock for acquisition, preflight and merge. Omit `now_ms` to use real time. For exploratory work set `"overlap_only":true` on `session.conflicts`. This explicitly selects the 1.2 response and skips ownership checks. A successful exploration grants no permission to write.

Returns deterministic `operations[]` plus structured `conflicts[]` for unknown sessions, unresolved symbols, overlapping edits, and lock ownership problems.

## `session.merge` request

```json
{"jsonrpc":"2.0","id":13,"method":"session.merge","params":{"project":"examples/e7/session_protocol","plan":"examples/e7/session_protocol/plans/valid_plan.json","offline":false,"now_ms":1000}}
```

Returns `valid`, `merged_files[]` and any frontend `diagnostics[]` after
checking the documents and the combined program in memory.

## Review, publish and resume

Use [the 1.2 workflow](sessions.md) for ordered plans and guarded publication.
The project, plan and request below belong to the same checkout. Use your
own paths, operation IDs and request ID. Save the returned `receipt` object
as `receipt.json` only after reviewing a valid plan.

```jsonl
{"jsonrpc":"2.0","id":14,"method":"session.plan","params":{"plan":"plan.json","groups":true}}
{"jsonrpc":"2.0","id":15,"method":"session.apply","params":{"plan":"plan.json","receipt":"receipt.json","request_id":"checkout-1"}}
{"jsonrpc":"2.0","id":16,"method":"session.handover","params":{"request_id":"checkout-1"}}
{"jsonrpc":"2.0","id":17,"method":"session.activity","params":{"after":0,"limit":50}}
```

After losing a response, check handover and retry the original publication
with its original request ID. See the [executable client](../../examples/e7/session_team/workflow.py)
for a CLI review followed by a daemon write and CLI retry.

## `shutdown` request

```json
{"jsonrpc":"2.0","id":4,"method":"shutdown","params":{}}
```

Returns final `stats` and exits cleanly.

## Invalidation rules

Cache fingerprints include:

- canonical input path
- project root checksum (`liyana.toml` and package sources) and the workspace manifest when present
- the lockfile and each resolved dependency, including the copy used for offline work
- the compiler's standard library version, the ordered lookup roots and the sources in them. A partial `LIYANA_STD_ROOT` can use files from the next root.
- `offline` mode
- dependency-context diagnostics + lockfile usage markers
- build parameters (`artifact`, `debug_info`, `output`) for build cache entries

Session state includes:

- deterministic session registry under `.liyana-sessions/state.json`
- stable declaration keys based on the file, module, kind, owner and name. Spans locate source text and may move
- grant handles, generations and lease expiry timestamps (`expires_ms`) for renewal and reclaim
- the completed request ledger and bounded activity history. See [registry upgrades](../cli-contract.md#liyana-session-output-modes)
- lock metadata under `.liyana-sessions/.state.lock` (`pid`, `host`, `created_ms`, `process_hint`)
- stale lock self-healing for crashed owners (dead PID on same host), while preserving live owners

A different file at the same path and length still changes the key. A missing module
can select a fallback. Restoring it can change the selection again. The daemon
checks the bytes because timestamps and watcher events can miss an edit. If it
cannot validate a library, it runs the frontend and skips both caches. The loader
still decides which files may declare a module of `std`.

An explicitly named file can be outside the package checksum. For example, a
program under `target` can still be checked. The daemon skips both caches for
such an entry or a link in the package tree. Changing a link can change the
source paths in a diagnostic even if the contents stay the same.

A repeated check can reuse the entire diagnostic list, including unused-variable
warnings. The daemon keeps the most recent answer for each of up to four inputs, at most
four frontend programs and 32 artifact records. A hit requires a fresh match of
the complete fingerprint and moves the answer to the front. A new answer for
the same input replaces the old one. Each changed input forces a fresh resolution and a full
semantic check of the affected program. Only the syntax of files whose text
still matches can survive a change. A cache miss after other work is normal.

Use a build's `ok` and `output_sha256` before running its output. A failed build
may leave the previous executable on disk and returns a null digest.

## Example fixture

- `examples/agent/incremental_demo/`
- Request script (parse/check/build): `examples/agent/incremental_demo/requests/parse_check_build_shutdown.jsonl`
- Request script: `examples/agent/incremental_demo/requests/check_build_shutdown.jsonl`
- Error taxonomy script: `examples/agent/incremental_demo/requests/error_taxonomy.jsonl`
- Stale-lock recovery script: `examples/agent/incremental_demo/requests/session_lock_recovery.jsonl`

Run:

```bash
liyana daemon < examples/agent/incremental_demo/requests/parse_check_build_shutdown.jsonl
```

For stale-lock recovery workflows, first seed a stale `.liyana-sessions/.state.lock`, then run:

```bash
liyana daemon < examples/agent/incremental_demo/requests/session_lock_recovery.jsonl
```

## Failure handling

- Every JSON-RPC error response includes `error.data` with this stable shape:

```json
{
  "kind": "invalid_param",
  "retryable": false,
  "param": "input",
  "details": {
    "method": "check"
  }
}
```

- Stable `error.data.kind` values:
  - `parse_error`: request payload was not valid JSON.
  - `invalid_request`: required JSON-RPC envelope fields were missing.
  - `method_not_found`: unknown method name.
  - `invalid_param`: request envelope was valid, but parameters were missing/invalid.
  - `file_not_found`: referenced source/plan/file path could not be resolved.
  - `frontend_failed`: frontend/build pipeline failed for a valid request.
  - `session_lock_conflict`: session lock/session ownership prerequisites were not met.
  - `internal`: fallback for unknown/unclassified daemon failures.

- `retryable` indicates whether immediate remediation/retry is expected to be useful.
- `param` is present when a specific parameter is invalid.
- `details` is optional method-scoped context for deterministic agent remediation.

- Invalid JSON payloads return parse errors (`code = -32700`, `kind = "parse_error"`).
- Missing/invalid parameters return request errors (`code = -32602`, `kind = "invalid_param"`).
- Unknown methods return method errors (`code = -32601`, `kind = "method_not_found"`).
- Session state-lock timeouts include the latest observed lock metadata (`pid`, `host`, `age/alive` status, or malformed metadata summary) plus explicit remediation guidance.
- Session/lock/merge business conflicts stay in the `result` payload with `ok: false`; they do not use JSON-RPC `error`.
