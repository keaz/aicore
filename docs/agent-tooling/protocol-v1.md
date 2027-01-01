# Agent Compiler Protocol v1.0

*For AI agents that write Liyana programs.*

This document defines machine-facing contracts for parse/ast/check/build/fix/testgen/session/patch workflows, context-window and semantic symbol query workflows, and fast API-conformance workflows and their compatibility guarantees.

## Version negotiation

Query contract metadata and negotiate protocol versions:

```bash
liyana contract --json --accept-version 1.2,1.0
```

Negotiation rules:

- server advertises `protocol.supported_versions`
- compatible selection requires matching major version
- server version must be less than or equal to requested version
- no compatible match => `protocol.compatible=false` and exit status `1`
- no requested version => version `1.0`

Ask for a version with `--protocol <version>`. Existing requests keep their version `1.0` default. New session commands and options select 1.2 by default. `schemas.<phase>.newer_versions` in the contract has the schemas of the later versions.

| Version | What it adds |
| --- | --- |
| `1.0` | Original commands and session operations |
| `1.1` | `liyana patch`: the preview gives a `receipt`, and the apply needs it ([guide](patch-authoring.md#apply-only-what-you-previewed))<br>`liyana context`: the answer says how much of each section it has, and gives cursors for the rest ([reference](../cli-contract.md#pages-of-liyana-context)) |
| `1.2` | `liyana context` and `liyana query`, only with the flag `--ownership`: what a call costs, and whether the promises of the function hold ([reference](../cli-contract.md#costs-in-liyana-context-and-liyana-query))<br>[Session plans](sessions.md) with guarded publication, lease generations, impact, groups and handover |

## Published schemas

- Parse response: `docs/agent-tooling/schemas/parse-response.schema.json`
- AST response: `docs/agent-tooling/schemas/ast-response.schema.json`
- Check response: `docs/agent-tooling/schemas/check-response.schema.json` (also `liyana check --report-shares --json`, with `shares`, and `liyana check --show-panics --json`, with `panics`)
- Ownership report: `docs/agent-tooling/schemas/ownership-report.schema.json`, see [The Ownership Report](ownership-report.md)
- Places that can stop a program: `docs/agent-tooling/schemas/checks-report.schema.json`, see [the reference](../reference/contracts.md#the-places-that-can-stop-a-program)
- What a program believes without a proof: `docs/agent-tooling/schemas/trust-report.schema.json`, see [the reference](../reference/contracts.md#what-a-program-believes-without-a-proof)
- Comparison of two ownership reports: `docs/agent-tooling/schemas/ownership-diff.schema.json`, see [the guide](commands/liyana-diff.md#compare-two-ownership-reports)
- Comparison of the results of two versions: `docs/agent-tooling/schemas/behavior-diff.schema.json`, see [the guide](commands/liyana-diff.md#compare-the-results-of-functions)
- Review of a change: `docs/agent-tooling/schemas/review.schema.json`, see [the guide](commands/liyana-review.md)
- Build response: `docs/agent-tooling/schemas/build-response.schema.json`
- Fix response: `docs/agent-tooling/schemas/fix-response.schema.json`
- Testgen response: `docs/agent-tooling/schemas/testgen-response.schema.json`
- Session [1.0 response](schemas/session-response.schema.json), [1.2 response](schemas/session-response-1.2.schema.json) and [plan](schemas/session-plan-1.2.schema.json)
- Patch response: `docs/agent-tooling/schemas/patch-response.schema.json`, version 1.1: `docs/agent-tooling/schemas/patch-response-1.1.schema.json`
- Validate-call response: `docs/agent-tooling/schemas/validate-call-response.schema.json`
- Validate-type response: `docs/agent-tooling/schemas/validate-type-response.schema.json`
- Suggest response: `docs/agent-tooling/schemas/suggest-response.schema.json`
- Context response: `docs/agent-tooling/schemas/context-response.schema.json`, version 1.1: `docs/agent-tooling/schemas/context-response-1.1.schema.json`, version 1.2: `docs/agent-tooling/schemas/context-response-1.2.schema.json`
- Query response: `docs/agent-tooling/schemas/query-response.schema.json`, version 1.2: `docs/agent-tooling/schemas/query-response-1.2.schema.json`
- Symbols response: `docs/agent-tooling/schemas/symbols-response.schema.json`
- Shared raw diagnostics array: `docs/diagnostics.schema.json`
- Patch request schema: `docs/agent-tooling/schemas/patch-request.schema.json`, version 1.1: `docs/agent-tooling/schemas/patch-request-1.1.schema.json`

## Canonical schema-to-surface mapping

- `docs/diagnostics.schema.json`
  - `liyana check --json`
  - `liyana diag --json`
- `docs/agent-tooling/schemas/parse-response.schema.json`
  - daemon JSON-RPC `parse` method `result`
- `docs/agent-tooling/schemas/check-response.schema.json`
  - daemon JSON-RPC `check` method `result`
- `docs/agent-tooling/schemas/build-response.schema.json`
  - daemon JSON-RPC `build` method `result`
- `docs/agent-tooling/schemas/ownership-report.schema.json`
  - `liyana check --report-ownership --json`
- `docs/agent-tooling/schemas/checks-report.schema.json`
  - `liyana check --show-checks --json`
- `docs/agent-tooling/schemas/trust-report.schema.json`
  - `liyana check --trust --json`
- `docs/agent-tooling/schemas/ownership-diff.schema.json`
  - `liyana diff --ownership --json`
- `docs/agent-tooling/schemas/behavior-diff.schema.json`
  - `liyana diff --behavior --json`
- `docs/agent-tooling/schemas/review.schema.json`
  - `liyana review --json`
- `docs/agent-tooling/schemas/ast-response.schema.json`
  - `liyana ast --json`
- `docs/agent-tooling/schemas/fix-response.schema.json`
  - `liyana diag apply-fixes --json`
- `docs/agent-tooling/schemas/testgen-response.schema.json`
  - `liyana testgen --json`
- `docs/agent-tooling/schemas/session-response.schema.json`
- `docs/agent-tooling/schemas/session-response-1.2.schema.json`
- `docs/agent-tooling/schemas/session-plan-1.2.schema.json`
  - `liyana session ... --json`
- `docs/agent-tooling/schemas/patch-response.schema.json`
  - `liyana patch --json`
- `docs/agent-tooling/schemas/patch-response-1.1.schema.json`
  - `liyana patch --protocol 1.1 --json`
- `docs/agent-tooling/schemas/validate-call-response.schema.json`
  - `liyana validate-call`
- `docs/agent-tooling/schemas/validate-type-response.schema.json`
  - `liyana validate-type`
- `docs/agent-tooling/schemas/suggest-response.schema.json`
  - `liyana suggest --json`
- `docs/agent-tooling/schemas/context-response.schema.json`
  - `liyana context --json`
- `docs/agent-tooling/schemas/context-response-1.1.schema.json`
  - `liyana context --protocol 1.1 --json`
  - `liyana context --cursor <next_cursor> --json`
- `docs/agent-tooling/schemas/context-response-1.2.schema.json`
  - `liyana context --ownership --json`
- `docs/agent-tooling/schemas/query-response.schema.json`
  - `liyana query --json`
- `docs/agent-tooling/schemas/query-response-1.2.schema.json`
  - `liyana query --ownership --json`
- `docs/agent-tooling/schemas/symbols-response.schema.json`
  - `liyana symbols --json`

Positive fixtures:

- `examples/agent/protocol_parse.json`
- `examples/agent/protocol_ast.md`
- `examples/agent/protocol_check.json`
- `examples/agent/protocol_ownership.json`
- `examples/agent/protocol_checks.json`
- `examples/agent/protocol_trust.json`
- `examples/agent/protocol_ownership_diff.json`
- `examples/agent/protocol_behavior_diff.json`
- `examples/agent/protocol_review.json`
- `examples/agent/protocol_build.json`
- `examples/agent/protocol_fix.json`
- `examples/agent/protocol_testgen.json`
- `examples/agent/protocol_session.json`
- `examples/agent/protocol_patch.json`
- `examples/agent/protocol_patch_receipt.json`
- `examples/agent/protocol_validate_call.json`
- `examples/agent/protocol_validate_type.json`
- `examples/agent/protocol_suggest.json`
- `examples/agent/protocol_context.json`
- `examples/agent/protocol_context_pages.json`
- `examples/agent/protocol_context_next_page.json`
- `examples/agent/protocol_context_ownership.json`
- `examples/agent/protocol_query.json`
- `examples/agent/protocol_query_partial.json`
- `examples/agent/protocol_query_ownership.json`
- `examples/agent/protocol_symbols.json`
- `examples/agent/protocol_symbols_partial.json`
- `examples/agent/protocol_path_normalization.md`

Negative/error fixtures:

- `examples/agent/protocol_parse_error.json`
- `examples/agent/protocol_build_error.json`
- `examples/agent/protocol_fix_conflict.json`
- `examples/agent/protocol_patch_stale.json`

## Diagnostic reasoning metadata

- Any protocol surface that embeds `diagnostics[]` may include optional `diagnostics[*].reasoning`.
- Absence is the explicit fallback: no strategy pack is available yet for that diagnostic code/message variant.
- When present, `reasoning.schema_version` versions the nested reasoning object independently from the outer protocol version.
- `liyana check --json` and `liyana diag --json` must emit reasoning for the currently supported high-frequency families: `E1033`, `E1100`, `E1214`, `E1218`, `E1250`, `E2001`, `E2102`.
- Within `reasoning`, `hypotheses[]` are sorted deterministically by descending `confidence`, then stable identity fields.
- For multi-file programs, `diagnostics[*].spans[*].file` must identify the originating source file for that span (not the entry file fallback) whenever the span comes from real source.

## Diagnostic span positions

- `spans[*].start` and `spans[*].end` are byte offsets into the file; `end` is exclusive.
- `spans[*].start_line`, `start_column`, `end_line` and `end_column` are optional 1-based positions for the same offsets. Columns count Unicode scalar values (not bytes or UTF-16 units); `end_column` is exclusive. They are emitted whenever the span's file is readable and omitted otherwise, so consumers must fall back to byte offsets when they are absent.
- Human-readable output prints `file:line:column` when positions are known, otherwise `file:start-end`.
- Each diagnostic is emitted once: `liyana check` and `liyana diag` drop exact duplicates while keeping the original order.

## Path normalization guarantees

Machine-facing filesystem path fields use one canonical policy:

- absolute path form
- existing-prefix canonicalization (symlink-resolved for existing files/directories; missing leaves resolved against canonical existing ancestors)
- separator normalization to `/`

Covered protocol fields include:

- daemon `parse/check/build` `input` and `build.output`
- all `diagnostics[*].spans[*].file` fields emitted by parser/frontend/build surfaces
- `query` / `symbols` `project_root`, `symbols[*].location.file`, and `skipped_files[*].file` (also in `context` 1.1)
- patch protocol `files_changed[*]`, `applied_edits[*].file`, `previews[*].file`, `conflicts[*].file`, `conflicts[*].paths[*]`, `receipt.project_root`, and the keys of `receipt.files`

Session lock symbol `file` and lock-key path segments remain project-relative by design, but still normalize separators to `/`.

## Symbol index partial-result metadata

- `query` and `symbols` JSON responses include:
  - `files_scanned`
  - `files_indexed`
  - `files_skipped`
  - `skipped_files[]` (`file`, `error_count`, `code_count`, `codes[]`, `summary`)
- Parse/read failures are never silently dropped from machine-facing responses.
- A [spec file](../cli-contract.md#spec-files) is no part of a program, so it is in none of these fields.
- `--strict-index` is supported for both commands; when any file is skipped, responses set `ok=false` with a stable `error.code = "symbol_index_partial"`.

## Autofix contract (AG-T2)

Reference command:

```bash
liyana diag apply-fixes examples/agent/fixable_imports.liy --dry-run --json
```

Behavior:

- `explain` illustrates a code with a catalog example. A diagnostic's `reasoning.next_actions` recommends previewing a repair only for a certain, applicable edit on that input. A hypothetical `validate-call` has no call site to rewrite. Check `applied_count` and conflicts in a dry run before writing.
- only diagnostic codes on the safe list are auto-applied (`SAFE_FIX_CODES` in `src/diag_fixes.rs`, for example `E1024`, `E1033`, `E1034`, `E1041`, `E1062`)
- edits are ordered deterministically by file/start/end/message
- overlapping edits become `conflicts[]` and are never applied in write mode
- dry-run computes deterministic plans without filesystem writes

## LSP workflow examples (AG-T3)

LSP request/response samples are documented in:

- `examples/agent/lsp_workflow.json`

Covered methods:

- completion (`textDocument/completion`)
- goto-definition (`textDocument/definition`)
- rename (`textDocument/rename`): the edits, or the error `-32803` with the reason when a use of the name is not clear
- code action (`textDocument/codeAction`)
- semantic tokens (`textDocument/semanticTokens/full`)

Includes unknown-method error response examples for client fallback handling.

## Incremental daemon workflow (AG-T4)

See `docs/agent-tooling/incremental-daemon.md` for:

- daemon methods (`parse`, `check`, `build`, `stats`, `shutdown`)
- session methods (`session.create`, `session.list`, `session.lock.acquire`, `session.lock.release`, `session.conflicts`, `session.merge`) and [1.2 methods for lifecycle, planning, publication and handover](incremental-daemon.md#supported-methods)
- stable daemon JSON-RPC error taxonomy via `error.data.kind`
- cache invalidation rules based on content hashes
- warm/cold parity verification via `output_sha256`
- troubleshooting common daemon failures

## Collaboration session workflow (AG-T8)

From the repository root, put the compiler on PATH or set `LIYANA` to its absolute path. Run this command with Python 3.

```bash
python3 examples/e7/session_protocol/walkthrough.py
```

The [walkthrough](../../examples/e7/session_protocol/walkthrough.py) copies the project to a temporary directory, runs there with `--project .`, and repeats with existing sessions. It creates a helper author and a caller editor, takes both IDs from `session create --json`, and writes them into a local copy of the plan. The plan argument is relative to the working directory. The patch entries, including `patches/valid_modify.json`, are relative to the project root.

The caller editor leases `function handle_result`. The author attempts the same lease and checks exit 1 and `denied_by`. Both `session conflicts` and `session merge` must succeed. Merge validates the documents and the combined program in memory. The script compares the source bytes and explicitly releases the lease. Each line reports the two returned IDs and the result.

Use [combined review and guarded apply](sessions.md#publish-and-recover) to publish a team plan. Serialize integration in a shared checkout. Sessions do not isolate the Git index. Use separate worktrees for independent writers and review again after integration. For a standalone write use [patch protocol 1.1](patch-authoring.md#apply-only-what-you-previewed). Preview the document, review it, attach the exact receipt and apply with `--protocol 1.1`. On `files_changed` or `preview_again`, read the changed files, reconcile with their owners, and preview and review again. A standalone receipt conveys no lease ownership.

## Structured patch workflow (AG-T7)

Reference commands:

```bash
liyana patch --preview examples/e7/patch_protocol/patches/valid_patch.json --project examples/e7/patch_protocol --json
liyana patch --apply examples/e7/patch_protocol/patches/valid_patch.json --project examples/e7/patch_protocol --json
```

Behavior:

- patch documents follow `docs/agent-tooling/schemas/patch-request.schema.json`
- supported operation kinds are `create_file`, `add_import`, `add_function`, `add_item`, `add_doc_comment`, `replace_function_body`, `replace_signature`, `replace_item`, `remove_item`, `add_match_arm`, `modify_match_arm`, and `add_field`
- `preview` computes deterministic `applied_edits[]` and `previews[]` without filesystem writes
- `apply` stages temporary outputs and uses atomic rename commit per touched file
- apply precondition/prepare failures (`precondition`, `write_prepare`) abort before commit, and commit failures (`commit`) trigger rollback
- overlapping semantic targets are rejected as `conflicts[].kind = "overlap"` before any write
- with `--protocol 1.1`, an apply needs the receipt of a preview and writes nothing when the project changed after it (`conflicts[].kind = "receipt"`, with `reason`, `paths[]` and `recovery`)
- candidate states with an error of syntax, or with an error that `liyana check` finds, are rejected with stable `conflicts[]` entries that include `operation_index`, `message`, and optional `file`

## API conformance fast-path workflow

Reference commands:

```bash
liyana validate-call math.add --arg Int --arg Int --project examples/e7/api_conformance
liyana validate-type 'Result[User, AppError]' --project examples/e7/api_conformance
liyana suggest --partial add --project examples/e7/api_conformance --limit 5
```

Behavior:

- `validate-call` checks callable existence, arity, and argument compatibility via parser/resolver/typechecker fast paths only
- `validate-type` checks type-expression syntax plus resolver-visible named types without codegen; `modules[]` lists the modules of the package that can write the type
- `suggest --partial` ranks workspace symbol candidates deterministically by match bucket, edit distance, name-length delta, kind priority, module, name, file, and span
- performance budget is front-end only: no codegen, execution, artifact writes, or session/daemon mutation
- default candidate cap is `8`; callers may lower or raise it with `--limit`

## Context-window workflow

Reference command:

```bash
liyana context --project examples/e7/context_query --for function process_user --depth 2 --limit 3 --json
```

Behavior:

- `context` emits a deterministic focused context envelope with `target`, top-level `signature`, ranked `dependencies[]`, `callers[]`, `contracts`, and `related_tests[]`
- `--depth` expands transitive call and caller closure predictably; larger values may reveal additional indirect dependencies/callers
- `--limit` truncates ranked `dependencies[]`, `callers[]`, and `related_tests[]` after deterministic ordering
- with `--protocol 1.1`, `sections` has `returned`, `total` and `complete` for each list, and `--cursor <next_cursor>` gives the next page of one list ([reference](../cli-contract.md#pages-of-liyana-context)). Version 1.0 does not say that entries are missing
- with `--ownership`, `ownership` has the costs of the target: possible operations, the most important places with their hints, the state of promises such as `#[no_alloc]`, and the command for the rest ([reference](../cli-contract.md#costs-in-liyana-context-and-liyana-query))
- invalid or ambiguous targets return stable non-zero diagnostics instead of partial JSON output

## Semantic query workflow

Reference commands:

```bash
liyana query --project examples/e7/symbol_query --kind function --name 'validate*' --module demo.search --effects io --has-contract --generic-over T --limit 10 --json
liyana symbols --project examples/e7/symbol_query --json
```

Behavior:

- `query` applies deterministic filtering over the workspace symbol index by `kind`, `name`, `module`, `effects`, contract presence, and generic parameter name
- symbol records always include `name`, `kind`, `module`, `signature`, `effects`, `contracts`, and `location`
- unsupported filter combinations return a stable `ok=false` envelope with `error.code=unsupported_filter_combination` and exit status `2`
- `--limit` is guarded for deterministic pagination and rejects values above `500`

## End-to-end loops (AG-T5)

Executable cookbook workflows:

- `docs/agent-recipes/feature-loop.md`
- `docs/agent-recipes/bugfix-loop.md`
- `docs/agent-recipes/refactor-loop.md`
- `docs/agent-recipes/diagnostics-loop.md`
- `docs/agent-recipes/memory-ownership.md`

These recipes are validated as docs-as-tests.

## Compatibility guarantees

- schema IDs are versioned (`*-1.0.schema.json`)
- backward compatibility is guaranteed within major version `1`
- adding optional fields is minor-compatible
- removing required fields or changing required field semantics/types is major-breaking
- diagnostics remain stable through code IDs and deterministic ordering
