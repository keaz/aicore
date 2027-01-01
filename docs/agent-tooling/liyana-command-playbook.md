# Agent-First `liyana` Command Playbook

*For AI agents that write Liyana programs.*

Purpose: choose the right `liyana` command at the right stage of an autonomous workflow.

Implementation source: `src/main.rs` (command surface), `docs/cli-contract.md` (stability contract).

## Command selection flow

1. Need parse/type/effect feedback: use `liyana check --json`.
2. Need fast hallucination-prevention checks before drafting a call/type: use `liyana validate-call`, `liyana validate-type`, or `liyana suggest --partial`.
3. Need deterministic edits from diagnostics: use `liyana diag apply-fixes --dry-run --json`.
4. Need focused transitive context around a symbol: use `liyana context --for function <name> --depth <n> --limit <n> --protocol 1.1 --json`. Before you change a function, look at `sections.callers`: `complete` is `false` when callers are missing, and `--cursor <next_cursor>` gives the next ones. Need to know what a call of the function costs, or why a promise such as `#[no_alloc]` does not hold: add `--ownership`.
5. Need a spec-first implementation preview: use `liyana synthesize --from spec <name> --project . --json`.
6. Need deterministic harness fixtures from contracts/types/effects: use `liyana testgen --strategy <strategy> --for <selector> --project . --json`.
7. Need a reversible workspace snapshot before or after edits: use `liyana checkpoint create --project . --json`, then `liyana checkpoint diff`/`restore`.
8. For collaboration run `python3 examples/e7/session_protocol/walkthrough.py` from the repository root. [Follow the two returned session IDs](protocol-v1.md#collaboration-session-workflow-ag-t8) through locking, preflight, in-memory validation and release. Use one integrator for a shared Git index. Use independent worktrees for unrelated writes.
9. Need structured symbol-aware edits: use `liyana patch --preview <patch.json> --json` and author documents against `docs/agent-tooling/patch-authoring.md`. When others work in the same project, use `--protocol 1.1` and give the `receipt` of the preview to the apply.
10. Need IR/source normalization: use `liyana fmt` and `liyana ir --emit json`.
11. Need executable artifact: use `liyana build` (or `liyana run` for compile+execute).
12. Need semantic compatibility gate: use `liyana diff --semantic --fail-on-breaking`. Need to know what a whole change does to tests, contracts and callers: use `liyana review --base <commit> --json` (see [the guide](commands/liyana-review.md)). Need to know whether the new test of a bug fix finds the defect: add `--bug-fix` (see [the guide](commands/liyana-review.md#a-bug-fix)). Need to know whether a refactoring changed what a function returns: use `liyana diff --behavior <old> <new> --json` (see [the guide](commands/liyana-diff.md#compare-the-results-of-functions)). Need to know whether a change makes a function copy or allocate more: save two reports, and use `liyana diff --ownership` (see [the guide](commands/liyana-diff.md#compare-two-ownership-reports)). A patch to a function where speed matters needs both, see [the steps](../agent-recipes/memory-ownership.md#check-the-costs-of-a-patch).
13. Need interactive editor integration: use `liyana lsp`.

## Decision matrix for autonomous loops

| Loop stage | Primary command | Success signal | Failure handling path |
|---|---|---|---|
| Parse/type/effect validation | `liyana check <entry> --json` | Exit `0`, diagnostics array has no errors | Use `liyana explain <code>` and `diagnostics[*].reasoning` when present, then apply targeted edits |
| Dead code after a change | `liyana check <folder> --warn-unused --json` | No `E6004` and no `E6005` for the files of the change | Remove the import with `liyana diag apply-fixes <folder> --warn-unused`, and the function, constant or type by hand. Then check again: what only the removed code used has a warning now |
| Hallucination preflight | `liyana validate-call <target> --arg <type> ... --project .`, `liyana validate-type <type_expr> --project .`, `liyana suggest --partial <text> --project . --limit <n>` | `ok: true` with resolved callable/type or ranked candidates | Adjust call/type text from `diagnostics[]`/`suggestions[]`, then retry before entering a full compile loop |
| Context-window minimization | `liyana context --for function <name> --depth <n> --limit <n> --json` | Target signature + ranked `dependencies[]`/`callers[]` | Narrow selector or reduce depth; resolve ambiguity errors |
| Spec-first skeleton synthesis | `liyana synthesize --from spec <name> --project . --emit-dir . --json`, then `liyana test .` | Function + attribute-test fixture artifacts. With `form: imports-project` the tests call the function of the project | Read `notes[]`: with `form: self-contained` the tests check only a copy of the function. Write the function, then run the command again. Fix malformed spec clauses or missing/ambiguous signature types using the reported spec-file span/remediation hints, then re-run |
| Harness fixture generation | `liyana testgen --strategy <strategy> --for <selector> --project . --json` | Tests that call the real target and assert its contracts. The strategy `property` calls it with random accepted arguments. For the kind `module-tests`, add the functions to the file in `path_hint`; other kinds are files of their own | Read `notes[]`: when a test fails now, change the function and not the test. Fix errors of `liyana check` first. For an error about visibility use `pub(crate)` or leave out `--emit-dir` |
| Checkpoint safety rail | `liyana checkpoint create --project . --json` then `liyana checkpoint diff <id> [--to <id>] --project . --json` | Stable checkpoint id plus deterministic file/hash/semantic diff summary | Use `liyana checkpoint restore <id> --project . --json` to revert checkpointed files; corruption returns non-zero with no partial restore |
| Multi-agent coordination gate | `liyana session conflicts <plan.json> --project . --json` then `liyana session merge <plan.json> --project . --json` | Conflict-free plan plus merge validation with no frontend errors | Acquire/reclaim the required symbol locks, use state-lock timeout metadata (`pid`/`host`/`alive`) when recovery is needed, fix `conflicts[]`/`diagnostics[]`, and re-run |
| Safe autofix planning | `liyana diag apply-fixes <entry> --dry-run --json` | `ok: true` with deterministic edit plan (`applied_count` edits; `skipped[]` lists what stays unfixed) | Resolve conflicts manually; fix each `skipped[]` entry by hand (`ok: false` with `applied_count: 0` means nothing could be fixed automatically), re-run dry-run |
| Structured patch planning | `liyana patch --preview <patch.json> --json` | `ok: true`, non-empty `applied_edits[]`/`previews[]` | Resolve reported `conflicts[]`, re-run preview; keep request shape aligned with `docs/agent-tooling/patch-authoring.md` |
| Canonical source shape | `liyana fmt <entry> --check` | Exit `0` | Run `liyana fmt <entry>`, re-check |
| Semantic compatibility gate | `liyana diff --semantic <old> <new> --fail-on-breaking` | Exit `0`, `summary.breaking == 0` | Inspect `changes[]`, adjust API/contracts/effects |
| Same results after a refactoring | `liyana diff --behavior <old> <new> --json` | No entry with `different`; only `equal` is a proof | Take the arguments in `example` as a test, repair the code and compare again. Test each function with `no_difference` or `not_compared` |
| Safe to hand over a change | `liyana review --base <commit> --json` | `verdict` is `pass` | `incomplete`: read `unknown` first. `findings`: repair each one with `proved`, and decide about those with `review` ([steps](commands/liyana-review.md#steps-for-an-agent)) |
| Build artifact production | `liyana build <entry> ...` | Exit `0`, artifact emitted | Re-run `liyana check --json`; fix frontend/backend diagnostics |
| Runtime confirmation | `liyana run <entry> ...` | Exit `0` | Use sandbox/profile flags + `liyana check --json` for root cause |
| Memory cost of a change | `liyana run --count-memory --count-memory-output <file> <entry>` before and after | `complete: true` in both reports, and the same `build` options | Compare `counts`: a `detach` or a `copy` that is new needs a look with `liyana check --report-shares`, and `vector_growth` says [why a vector got another buffer](../reference/memory-counts.md#why-a-vector-got-another-buffer). The counts are exact, so one run is enough |
| Editor-assisted refactor loop | `liyana lsp` | JSON-RPC initialize + diagnostics stream | Fall back to one-shot `check/fmt` commands |

## Machine-output expectations

These are the command outputs automation should parse directly:

| Command | Machine-oriented output contract |
|---|---|
| `liyana check --json` | JSON diagnostics array (`code`, `severity`, `message`, `spans`, `help`, `suggested_fixes`, optional `reasoning`, and `tried_call` with the arguments that show the error for `E4026` to `E4029`) |
| `liyana check --sarif` | SARIF 2.1.0 JSON document |
| `liyana check --report-shares --json` | Check result JSON with `shares[]`: where a value gets a second owner, what keeps it, and its later use |
| `liyana check --show-panics --json` | Check result JSON with `panics[]`: which functions without effects stop, for which arguments, and which functions did not run |
| `liyana check --report-ownership --json` | What each function can cost (`possible`) and what the compiler does not know (`unknown`); add `--function <name>` for the places and the calls, see [The Ownership Report](ownership-report.md) |
| `liyana check --show-checks --json` | The places that can stop the program, with the condition that the compiler does not prove (`missing`) and what it knows (`known`), see [the reference](../reference/contracts.md#the-places-that-can-stop-a-program) |
| `liyana check --trust --json` | What a review has to look at by hand: C functions with their uses, `unsafe` code, accepted places with their reasons, checks without a proof, and packages that are not strict, see [the reference](../reference/contracts.md#what-a-program-believes-without-a-proof) |
| `liyana check --show-holes` | Typed-hole JSON (`holes[]` with line/inferred/context) |
| `liyana validate-call` | Fast-path callable conformance JSON (`resolved`, `suggestions`, `diagnostics`) |
| `liyana validate-type` | Fast-path type conformance JSON (`canonical`, `named_types`, `modules`: where the type can be written, `diagnostics`) |
| `liyana suggest --partial` | Ranked symbol candidate JSON (`candidate_count`, `candidates[]`) |
| `liyana diag apply-fixes --json` | Autofix plan/apply JSON (`ok`, `applied_edits`, `conflicts`, `applied_count`, `skipped_count`, `skipped`) |
| `liyana context --json` | Context window JSON (`signature`, `target`, `dependencies`, `callers`, `contracts`, `related_tests`; with `--protocol 1.1` also `sections`, `revision`, `skipped_files`; with `--ownership` also `ownership`) |
| `liyana synthesize --json` | Spec-first artifact JSON (`spec_file`, `artifacts[]`, `notes[]`, which names each part of a clause without a test); failures report original spec-file spans and remediation hints on stderr |
| `liyana run --count-memory` | A file with `counts`, `counts_while_unwinding` and `vector_growth` of the run ([schema](schemas/memory-counts.schema.json), [meaning](../reference/memory-counts.md)). The output of the program stays as it is |
| `liyana testgen --json` | Harness-generation JSON (`strategy`, `seed`, `target`, `artifacts[]`, `notes[]`) |
| `liyana checkpoint --json` | Checkpoint JSON (`checkpoint`, `checkpoints[]`, `summary`, `files[]`, `restored_paths[]`) |
| `liyana session --json` | Session JSON (`session`, `sessions[]`, `locks[]`, `operations[]`, `conflicts[]`, `diagnostics[]`) |
| `liyana patch --json` | Structured patch JSON (`ok`, `applied_edits`, `previews`, `conflicts`; with `--protocol 1.1` also `receipt`) |
| `liyana ast --json` | AST+IR response including type/effect/import metadata |
| `liyana ir --emit json` | Canonical IR JSON |
| `liyana impact` | Impact report JSON (`direct_callers`, `transitive_callers`, `affected_tests`, ...); check `callers_complete` before you call a change safe |
| `liyana suggest-effects` | Effect/capability suggestion JSON |
| `liyana suggest-contracts --json` | Contract suggestion JSON |
| `liyana metrics` / `liyana coverage` / `liyana bench` | Structured report JSON with optional threshold gating |
| `liyana diff --semantic` | Semantic change JSON (`changes[]`, `summary.breaking`, `summary.non_breaking`) |
| `liyana diff --behavior <old> <new> --json` | Which functions return something else (`functions[]` with `result`, `example`, `contract_changes`, `proof` or `reason`, and `summary`); `ok: false` when a version has errors |
| `liyana review --base <commit> --json` | What a change does to contracts, tests, callers and authority (`verdict`, `checks[]`, and `findings[]`, `unknown[]` and `notes[]` with a `reason`) |
| `liyana diff --ownership --before <report> --after <report> --json` | What each function costs now and did not before (`functions[]` with `verdict`, `begins_in` and `changes[]`, `summary.worse`); exit `2` and `ok: false` when the reports do not fit |
| `liyana contract --json` | CLI compatibility contract JSON |
| `liyana lsp` / `liyana daemon` | JSON-RPC 2.0 over stdio |

Daemon schema mapping:

- `parse` `result` -> `docs/agent-tooling/schemas/parse-response.schema.json`
- `check` `result` -> `docs/agent-tooling/schemas/check-response.schema.json`
- `build` `result` -> `docs/agent-tooling/schemas/build-response.schema.json`
- CLI `liyana check --json` / `liyana diag --json` -> `docs/diagnostics.schema.json`

Reasoning metadata notes:

- `diagnostics[*].reasoning` is optional; absence means the diagnostic has no published reasoning strategy pack yet.
- When present, `reasoning.schema_version` is currently `1.0` and `hypotheses[]` are ordered by descending confidence.

## Contract-stable command families

### Bootstrap and environment

| Command | Use when | Key output mode |
|---|---|---|
| `liyana init [path]` | Creating a fresh project scaffold | Text status |
| `liyana check [input] --json` | Core compile-time validation loop | Diagnostics JSON |
| `liyana diag [input] --json` | Diagnostics stream without full check wrapper | Diagnostics JSON |
| `liyana diag apply-fixes [input] --dry-run --json` | Planning safe automated edits | Planned edit JSON |
| `liyana explain <code> [--json]` | Translating error codes into fix intent | Text/JSON explanation |
| `liyana fmt [file or folder] [--check]` | Deterministic formatting gate; keeps comments, typed holes, and literal spellings; lines of at most 100 characters; a folder means each `.liy` file below it ([guide](commands/liyana-fmt.md)) | Exit code + file rewrite/check |
| `liyana ir [input] --emit json|text` | Inspecting canonical frontend IR | IR JSON/text |
| `liyana impact <function> [input]` | Blast-radius estimation for refactors | JSON impact report |
| `liyana suggest-effects <input>` | Inferring missing effects/capabilities | JSON suggestions |
| `liyana suggest-contracts <input> [--json]` | Contract proposal generation | Text/JSON suggestions, only for functions of the package that get one. A `requires` with confidence `0.45` comes from a function that returns `Err` or `None`: add it only when callers must never pass such arguments |
| `liyana validate-call <target> --arg <type> ... [--project <path>] [--offline]` | Fast-path callable existence and argument compatibility check | JSON validation report |
| `liyana validate-type <type_expr> [--project <path>] [--offline]` | Fast-path type-expression parsing and symbol visibility check | JSON validation report |
| `liyana suggest --partial <text> [--project <path>] [--limit <n>]` | Ranked symbol suggestion for partial/hallucinated names | JSON candidate report |
| `liyana context --for ... [--depth N] [--limit N] [--cursor C] [--protocol V] [--ownership] [--json]` | Focused transitive symbol context window | Text/JSON context report |
| `liyana query [--kind ... --name ... --module ... --strict-index --ownership]` | Semantic symbol retrieval by kind/name/module/effects/contracts/generics with partial-index visibility (`files_scanned/indexed/skipped`, `skipped_files[]`) | Text/JSON query envelope |
| `liyana symbols [--format text|json] [--strict-index]` | Full workspace symbol export with contract-aware records and partial-index warnings | Text/JSON symbols envelope |
| `liyana scaffold struct|enum|fn|match|test ...` | Generate compile-clean boilerplate templates for the selected target | Text/JSON scaffold payload |
| `liyana synthesize --from spec <name> [--emit-dir <dir>] [--json]` | Spec-first function, and tests that check the function of the project against the spec | Text/JSON artifact bundle |
| `liyana testgen --strategy <strategy> --for <selector> [--emit-dir <dir>] [--json]` | Deterministic harness fixture generation from contracts/types/effects | Text/JSON artifact bundle |
| `liyana checkpoint create/list/restore/diff ...` | Deterministic workspace snapshot, diff, and rollback protocol | Text/JSON checkpoint responses |
| `liyana session create/list/lock/close/conflicts/merge ...` | Manage leases, check ownership and validate a merged program in memory | Text or JSON responses |
| `liyana session plan/apply/recover/activity/handover ...` | [Review and publish changes together](sessions.md), reconcile an interruption or inspect remaining work | Session 1.2 responses |
| `liyana patch --preview|--apply <patch.json>` | Structured edits by symbol intent: add, replace and remove items, change signatures and bodies; request schema lives in `docs/agent-tooling/patch-authoring.md` | Text/JSON patch response |
| `liyana metrics <input> [--check]` | Complexity/perf guardrails in CI | JSON metrics/check status |
| `liyana ir-migrate <ir.json>` | Upgrading legacy IR snapshots | Migrated IR JSON |
| `liyana migrate [path] [--dry-run] [--keep-names] [--json]` | Moving a project to the present names, source and IR migration | Migration summary/JSON; exit code 1 for a conflict |
| `liyana lock [path]` | Deterministic dependency lock materialization | Lockfile generation status |
| `liyana pkg publish/search/install ...` | Package registry lifecycle | Text/JSON results |
| `liyana build [input] ...` | Producing executable/object/library artifacts | Artifact + optional manifest/hash checks |
| `liyana doc [input] --output <dir>` | API doc generation | Generated docs path |
| `liyana std-compat --check` | Std API compatibility gate | Text/JSON compatibility report |
| `liyana diff --semantic <old> <new>` | Semantic API delta between versions | Deterministic JSON report |
| `liyana diff --behavior <old> <new>` | Changed functions that return something else, with the shortest arguments | Text, or a JSON report with `--json` |
| `liyana review --base <commit>` | The verdict about a change, with its findings and their ids | Text, or a JSON report with `--json` |
| `liyana diff --ownership --before <report> --after <report>` | New copies, allocations and second owners between two saved reports | Text, or a JSON report with `--json` |
| `liyana lsp` | Language-server mode for editors/agents | JSON-RPC over stdio |
| `liyana debug dap [--adapter <path>]` | Debug adapter bridge | DAP process bridge |
| `liyana daemon` | Incremental check/build JSON-RPC server | JSON-RPC over stdio with stable `error.data.kind` taxonomy |
| `liyana test [path] [--timeout <SECONDS>] [--jobs <N>] [--release] [-O <LEVEL>] [--json]` | Fixture + attribute/property test harness; a test that runs longer than 60 seconds, or the given limit, is stopped and fails | Text/JSON harness report |
| `liyana contract --json` | CLI protocol negotiation/compatibility | Contract JSON |
| `liyana run [input] [--propagate-exit-code] [--release] [-O <LEVEL>] ...` | Compile and execute with sandbox/runtime options | Program output + exit status; `1` for each program that fails, or its own exit code with `--propagate-exit-code` |

## Fast-path budget

- `liyana validate-call`, `liyana validate-type`, and `liyana suggest --partial` are budgeted to stay on parser/resolver/typechecker and symbol-index paths.
- Treat any future codegen, execution, artifact writes, or session/daemon mutation in these commands as a regression.
- Keep `liyana suggest --partial` candidate ranking deterministic and bounded by `--limit` (default `8`).

## Additional implemented commands (outside stable list)

| Command | Use when | Notes |
|---|---|---|
| `liyana setup [--std-root <path>]` | Installing std toolchain files | Required in clean environments before std imports work reliably |
| `liyana ast <input> --json` | Returning AST + IR + resolved metadata bundle | Requires `--json`. A line is indented for at most 100 levels |
| `liyana coverage [path] [--check --min <pct>]` | Finding functions that no test calls, and thresholds | JSON report (`files[].functions[].covered`), optional file write |
| `liyana bench [--budget ...]` | Perf gate execution with trend report | JSON payload + optional compare baseline |
| `liyana repl [--json]` | Interactive expression/function effect probing | Session protocol useful for tooling |
| `liyana grammar --ebnf|--json` | Grammar artifact export | Contract/EBNF output |

## High-value automation patterns

### Pattern: fast fix loop

```bash
liyana check src/main.liy --json
liyana diag apply-fixes src/main.liy --dry-run --json
liyana fmt src/main.liy --check
liyana check src/main.liy --json
```

### Pattern: refactor safety gate

```bash
liyana check src/main.liy --json
liyana diff --semantic before/main.liy after/main.liy --fail-on-breaking
liyana diff --behavior before/main.liy after/main.liy --fail-on-difference
liyana review --base main
liyana test . --json
```

### Pattern: editor+batch hybrid

```bash
# long-lived process
liyana lsp

# CI/batch fallback
liyana check src/main.liy --json
liyana fmt src/main.liy --check
```

## Deep dives

- [`liyana init`](commands/liyana-init.md)
- [`liyana lsp`](commands/liyana-lsp.md)
- [`liyana diff --semantic`](commands/liyana-diff.md)
- [`liyana diff --ownership`](commands/liyana-diff.md#compare-two-ownership-reports)
- [`liyana diff --behavior`](commands/liyana-diff.md#compare-the-results-of-functions)
- [`liyana review`](commands/liyana-review.md)
- [`liyana fmt`](commands/liyana-fmt.md)
- [`liyana check --report-ownership`](ownership-report.md)
