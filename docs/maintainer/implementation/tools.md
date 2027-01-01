# Implementation Notes: Commands And Tools

*For the maintainer of Liyana.*

CLI, diagnostics, editor support and the commands for agents. The [index](../ai-agent-implementation.md) has the other parts.

## Epic #62 proof-of-completion checklist (open)

Use this checklist to gate closure of epic `#62`. Keep epic status as In Progress until all items are complete with evidence.

- [ ] Protocol contract docs are current: `docs/agent-tooling/protocol-v1.md`
- [ ] Protocol schemas are current: `docs/agent-tooling/schemas/parse-response.schema.json`, `docs/agent-tooling/schemas/ast-response.schema.json`, `docs/agent-tooling/schemas/check-response.schema.json`, `docs/agent-tooling/schemas/build-response.schema.json`, `docs/agent-tooling/schemas/fix-response.schema.json`, `docs/agent-tooling/schemas/testgen-response.schema.json`, `docs/agent-tooling/schemas/session-response.schema.json`, `docs/agent-tooling/schemas/patch-response.schema.json`, `docs/agent-tooling/schemas/patch-request.schema.json`, `docs/agent-tooling/schemas/validate-call-response.schema.json`, `docs/agent-tooling/schemas/validate-type-response.schema.json`, `docs/agent-tooling/schemas/suggest-response.schema.json`, `docs/agent-tooling/schemas/context-response.schema.json`, `docs/agent-tooling/schemas/query-response.schema.json`, `docs/agent-tooling/schemas/symbols-response.schema.json`
- [ ] Incremental daemon docs are current: `docs/agent-tooling/incremental-daemon.md`
- [ ] LSP example reflects the implemented workflow: `examples/agent/lsp_workflow.json`
- [ ] Agent recipe docs are current and aligned: `docs/agent-recipes/`
- [ ] Test gate passes: `make test-e7`
- [ ] Relevant test files pass: `tests/agent_protocol_tests.rs`, `tests/agent_recipe_tests.rs`, `tests/lsp_smoke_tests.rs`, `tests/e7_cli_tests.rs`
- [ ] Epic closure evidence is posted: commit hash, `make test-e7` result, and touched docs/examples/tests

## E7 Summary (CLI + Diagnostics + IDE Tooling)

### CLI contract and deterministic exits (E7-T1)

- Command/flag/exit contract metadata: `src/cli_contract.rs`
- CLI contract command: `liyana contract --json [--accept-version <v1,v2,...>]`
- Scaffold usage guide with exact command/output pairs: `docs/agent-tooling/scaffold-guide.md`
- Patch authoring guide: `docs/agent-tooling/patch-authoring.md`
- Agent protocol schemas:
  - `docs/agent-tooling/schemas/parse-response.schema.json`
  - `docs/agent-tooling/schemas/ast-response.schema.json`
- `docs/agent-tooling/schemas/check-response.schema.json`
- `docs/agent-tooling/schemas/ownership-report.schema.json`
- `docs/agent-tooling/schemas/checks-report.schema.json`
- `docs/agent-tooling/schemas/trust-report.schema.json`
- `docs/agent-tooling/schemas/ownership-diff.schema.json`
- `docs/agent-tooling/schemas/behavior-diff.schema.json`
- `docs/agent-tooling/schemas/review.schema.json`
- `docs/agent-tooling/schemas/build-response.schema.json`
- `docs/agent-tooling/schemas/fix-response.schema.json`
- `docs/agent-tooling/schemas/testgen-response.schema.json`
- `docs/agent-tooling/schemas/session-response.schema.json`
- `docs/agent-tooling/schemas/patch-response.schema.json`, `docs/agent-tooling/schemas/patch-response-1.1.schema.json`
- `docs/agent-tooling/schemas/patch-request.schema.json`, `docs/agent-tooling/schemas/patch-request-1.1.schema.json`
- `docs/agent-tooling/schemas/validate-call-response.schema.json`
- `docs/agent-tooling/schemas/validate-type-response.schema.json`
- `docs/agent-tooling/schemas/suggest-response.schema.json`
- `docs/agent-tooling/schemas/context-response.schema.json`, `docs/agent-tooling/schemas/context-response-1.1.schema.json`, `docs/agent-tooling/schemas/context-response-1.2.schema.json`
- `docs/agent-tooling/schemas/query-response.schema.json`, `docs/agent-tooling/schemas/query-response-1.2.schema.json`
- `docs/agent-tooling/schemas/symbols-response.schema.json`
- Protocol guide:
  - `docs/agent-tooling/protocol-v1.md`
- Protocol fixtures:
  - `examples/agent/protocol_parse.json`
  - `examples/agent/protocol_ast.md`
- `examples/agent/protocol_check.json`
- `examples/agent/protocol_ownership.json`
- `examples/agent/protocol_checks.json`
- `examples/agent/protocol_trust.json`
- `examples/agent/protocol_behavior_diff.json`
- `examples/agent/protocol_review.json`
- `examples/agent/protocol_build.json`
- `examples/agent/protocol_fix.json`
- `examples/agent/protocol_testgen.json`
- `examples/agent/protocol_session.json`
- `examples/agent/protocol_patch.json`, `protocol_patch_receipt.json`, `protocol_patch_stale.json`
- `examples/agent/protocol_validate_call.json`
- `examples/agent/protocol_query.json`
- `examples/agent/protocol_query_ownership.json`
- `examples/agent/protocol_symbols.json`
- `examples/agent/protocol_validate_type.json`
- `examples/agent/protocol_suggest.json`
- Autofix engine:
  - planner/applicator in `src/diag_fixes.rs`
  - command: `liyana diag apply-fixes <path> [--dry-run] [--json] [--offline]`
  - numbers of two types (#545, `src/typecheck/number_types.rs`): `help_with_operands` takes the last `E1230`, `E1231` or `E1232` and adds `(a as Int)` for the operand whose type converts exactly (`NumericKind::converts_exactly_to`), unless the result would then not fit its place, the left operand of a shift would get more bits, or another fix edits a part of the operand. `note_wrong_argument` collects the arguments that are a variable with the wrong integer type; `fix_types_of_locals` runs at the end of the function and gives the `let` the type of the parameter when all uses of the variable are such arguments and `literal_has_type` can check the value again with that type.
  - response counts (DIAG-T2, #465): `collect_safe_fix_plan` tracks which diagnostic each candidate edit came from, so `FixPlan::skipped` lists the errors and warnings left unfixed (`no-fix`, `unsafe-fix`, `guess`, `conflict`). `apply_safe_fixes` reports `applied_count`/`skipped_count`/`skipped` and sets `ok: false` on a conflict or when the input has errors and no edit applies.
  - missing-import fixes: `Checker::import_fix`/`with_missing_import_fix` attach `import <module>;` to `E1300`, `E1301`, `E1304`, `E1313` and `E2102` (unambiguous cases only).
  - non-exhaustive match fixes: `Checker::missing_match_arms_fix` builds the arm edit from `match_usefulness::render_pattern` (witnesses with open range bounds at the domain ends). The match span is queued in `pending_match_arm_fixes`; at the end of `check_function` a function without `panic` records `match_arm_panic_sites`, and `add_match_arm_effect_fixes` (after `check_transitive_effects`) walks the call graph's callers, adds one `panic` effect-declaration fix per function to the match diagnostic, and rewrites every other `effects { .. }` fix on the same clause to that edit, so `diag_fixes` deduplicates them. `effect_declaration_fix` inserts before `capabilities`/`requires`/`ensures`, or right after the return type.
  - `unreachable(msg)` builtin: `typecheck::UNREACHABLE_BUILTIN`, signature `(String) -> !` with `effects { panic }` and no import; codegen lowers it like `panic` (`generator_core::gen_call`).
  - names (#552): `src/typecheck/unknown_names.rs` reports each unknown name. It asks `src/std_names.rs` first, which reads the functions of the built-in `std` (`functions_of`) and has the tables of other languages (`NAMES`, `BY_TYPE`, `TYPES`, `MODULES`, `METHODS`). A test checks that each target exists and is not deprecated, so a renamed function of `std` needs its row changed. The tables have names of languages and their standard libraries only, never of another library or a product. `closest_name` in `src/suggest.rs` (edit distance, limit 1/2/3 by name length, ties broken by name) comes last. A fix is `Confidence::Certain` only when the table says that the function does the same and a trial of the call (`errors_of`) has no error; a similar name is always `Confidence::Guess`.
  - a `let` whose initializer has the bare type `<?>` after an earlier error no longer adds `E1204`; the original error is the only report.
- Parse recovery for mistakes carried over from other languages (`src/parser.rs`): `name!(..)` macro calls (`E1322`, `src/parser/macros.rs`: the function or f-string with the same meaning), `Option<Int>` type arguments (`E1323`, `>>`/`>>>` split through `Parser::pending_angle_closes`), `impl Trait for Type` (`E1324`, parsed as `impl Trait[Type]`), `var`/`elif`/`x++` (`E1325`, tokens rewritten so parsing continues), `for (x in xs)` (`E1326`), `P -> body` match arms (`E1044`) and `fn f(): Int` (`E1006`). Each carries a fix that `liyana diag apply-fixes` applies; `tests/golden/diagnostics/*.liy` pins message, position and fix and checks that the fixed source parses.
  - other forms (#552, `src/parser/foreign_forms.rs`): `parse` runs the parser, looks at the first syntax error with the functions in `FORMS`, writes the tokens of Liyana in place of the form and parses again, up to `MOST_FORMS` times. A form is a function `fn(&View, usize, &str) -> Option<Found>` with the place and the code of the error. `Found::new` gives the parts for the parser and a certain fix, `guess_if` and `without_fix` weaken it. Correct files take no extra time: nothing runs without an error. `'text'` and backticks are read in `src/lexer/foreign_text.rs`; `a ** b`, `x?.name` and `0 < a < 3` parse in another way and get their help in `src/typecheck/foreign_operators.rs`.
  - `tests/other_languages_tests.rs` has a row for each name and form: the text in the program after `apply-fixes`, which then has to pass the check, or the text of the help. Add a row with each new form.
- A file with lexer, parser or package errors is not type checked: `driver::run_frontend` reports only the loading diagnostics, so cascades of a syntax error (`E1202` for a body cut short, `E1208` for `format` in `format!`) never appear. Missing-`;` errors (`E1033`, `E1062`) point at the end of the statement, where the `;` belongs.
- Effect suggestion engine:
  - analyzer in `src/suggest_effects.rs`
  - command: `liyana suggest-effects <path> [--offline]`
- Contract suggestion engine:
  - `src/suggest_contracts.rs` builds the clauses and compiles the program with them; `src/suggest_contracts/refusals.rs` finds the conditions for `requires`
  - `refusals::needed` walks only over code that runs in each call and stops where the function can return a result. Keep this rule: a clause must never refuse an argument that had a result before. `a_function_with_a_suggested_precondition_accepts_each_good_argument` in `tests/suggest_contracts_cli_tests.rs` adds each clause and runs the program
- Exit code mapping:
  - `0`: success
  - `1`: diagnostic/runtime failure
  - `2`: command-line usage error
  - `3`: internal/tooling failure
- Contract doc: `docs/cli-contract.md`

### SARIF export (E7-T2)

- SARIF emitter: `diagnostics_to_sarif(diags, tool_name, tool_version)` in `src/sarif.rs`
- CLI support:
  - `liyana check --sarif`
  - `liyana diag --sarif`
- SARIF docs:
  - `docs/sarif.md`

### Explain command (E7-T3)

- Explanation engine: `src/diagnostic_explain.rs`, built per code from the catalog (DIAG-T4, #467).
  `src/diagnostic_catalog.rs` embeds `docs/errors/catalog.md` with `include_str!` and parses it once
  (`catalog_row`); `tests/diagnostic_catalog_tests.rs` uses the same parser.
- Each entry: `title` (subsystem from the code range plus how the code is produced), `summary` (the
  row's description: the cause), `mode`, `wrong_example`/`right_example` (the trigger and fix
  programs of runnable rows), `produced_by` (the trigger prose of other rows), `remediation` (fix
  strategy) and `spec_refs`. The fix strategy for runnable rows is the token diff from the wrong to the right
  example (`diff_hunks`, at most three edits, else "rewrite the code the way the right example
  does"), a pointer to `liyana diag apply-fixes` when `diag_fixes::applies_fixes_for(code)`, and the
  command that confirms the fix; other rows use the catalog's fix cell.
- Commands:
  - `liyana explain E####`
  - `liyana explain E#### --json`
- Coverage guarantee:
  - `registry_explain_coverage()` and `every_registered_code_has_a_unique_entry` (no two non-reserved
    codes share a cause) in `src/diagnostic_explain.rs`; `explain_entries_match_the_catalog_rows` in
    `tests/diagnostic_catalog_tests.rs` checks every entry against its row.
- Editing a catalog row changes `liyana explain` after a rebuild; no other file holds per-code text.

### Diagnostic catalog contract

`docs/errors/catalog.md` has exactly one row per code in `REGISTERED_DIAGNOSTIC_CODES`:

```text
| `E1234` | Mode | Description | Trigger | Fix |
```

- Runnable modes hold single-file programs (one line, `|` written as `\|`):
  - `check`: `liyana check` reports the code for the trigger. This includes `E6006`, which `unused_analysis::unused_variables` adds after the front end in `liyana check`, `liyana diag`, the daemon and the language server.
  - `warn-unused`: only `liyana check --warn-unused` reports it (unused-analysis warnings). `src/unused_analysis.rs` finds the uses through `src/type_names.rs` and the calls that the checker resolved, and an import is reported only when the program and the file compile without it. `src/unused_analysis/items.rs` has the warnings for the imports and items of a package (CALC-T22, #637): `PackageItems::add` takes each checked program and joins their uses by file and place, and `warnings` goes from the roots (`main`, functions with an attribute, what a library offers) through these uses. An `impl` of a trait counts when its type and its trait are reached; `Drop`, `Send` and `Sync` are always. The names in files outside of the checked programs are roots too. Tests: `tests/unused_items_tests.rs`. Example: `examples/e7/unused_items`.
  - `build`: the trigger passes the checker and code generation reports the code.
  - The fix must not report the code and must have no error diagnostics at all.
- Described modes are not run; their trigger/fix cells say how the code is produced and resolved:
  `cli` (a CLI command), `package` (manifest, lockfile, registry or workspace fixture),
  `internal` (defensive backstop the checker
  always pre-empts; the row names the code users see instead), `reserved` (never emitted),
  `retired` (no longer emitted).
- `tests/diagnostic_catalog_tests.rs` (run by `make test-unit`) parses the table, runs every runnable
  trigger and fix through `driver::run_frontend` (plus `unused_analysis` for `check` and `warn-unused`, plus
  `codegen` for `build`), and fails when:
  - a registered code has no row, a row names an unregistered code, or a code has two rows;
  - a row is malformed (wrong cell count, unknown mode, trigger/fix not one code span);
  - two rows share a trigger program, or two non-`reserved` rows share a description (the placeholder
    pattern this test replaced);
  - a trigger does not report its code, or a fix reports it or any error.
- `E5040` (a program with TLS and no OpenSSL) comes from `compile_with_clang_artifact_with_options_and_runtime` as a `DiagnosticError` (`src/diagnostics.rs`), the type that errors of `liyana.toml` have too. The daemon puts it into `diagnostics`. Use it for each error that the user has to fix and that a step after the check finds. `E5042` (the output is a folder) comes from the same function, before it looks for `clang`, so the command, the daemon and each other caller have one check. A link to a folder is no error for a program or a library, because `ar` and the linker of macOS replace it.
- `E5037` and `E5039` are the only `build` rows. `E5039` (an executable without `main`) comes from
  `FrontendOutput::build_diagnostics`, which each command that makes an executable asks before code
  generation. `Resolution::entry_main` is the `main` that starts the program; code generation gives it
  the name `aic_main`, also when an imported module has a `main`. The check/build parity policy
  (`docs/diagnostic-codes.md`) allows no other codegen error after a clean `liyana check`. Every other `E5xxx` row is `internal` and names
  the checker code that reports its programs first. A new `build` row is a parity bug to fix, not to
  document.
- Const initializers and struct field defaults: the checker and code generation share the evaluator
  in `src/const_eval.rs` (exact `i128` integers that take the declared integer type). The checker runs
  it after all items are checked (`Checker::evaluate_compile_time_values`) and reports `E1316`/`E1317`;
  codegen's reports (`E5002`, `E5006`, `E5007`, `E5023`) are backstops. Extend the evaluator, not one
  side, when you add a compile-time operator.
- When you add a diagnostic code: register it, and add its row with a verified trigger and fix.

### LSP support and IDE integration (E7-T4)

- Server entrypoint: `liyana lsp` (`src/lsp.rs`)
- Implemented methods:
  - `initialize`, `shutdown`
  - `textDocument/didOpen`, `textDocument/didChange`, `textDocument/didSave`
  - `textDocument/hover`, `textDocument/definition`, `textDocument/formatting`
  - `textDocument/references`, `textDocument/signatureHelp`
  - `textDocument/completion`, `textDocument/rename`
  - `textDocument/codeAction`, `textDocument/semanticTokens/full`
- What a name means (`src/lsp_names.rs`):
  - `Names::meaning` finds the declaration behind one word for hover and definition, and `Names::rename` finds all uses of a declaration. Both walk the syntax tree of the compiled program with its scopes. `src/type_names.rs` gives types, traits, functions and constants by the rule of the compiler, the checker gives the method behind a call and the struct of a field.
  - A name without a clear meaning is `Meaning::Unclear`. A rename has edits only when no such name can stand for the renamed declaration. Keep it like that when you add syntax: visit the new names in `Walk`, or they stop every rename that they could belong to.
  - A project has programs for several entry files (tests, examples). `rename` compiles as many of them as it needs to cover the files that contain the word.
  - `Names::uses` (`src/lsp/references.rs`) finds the uses with the same search as a rename, `meanings_in`. It leaves unclear names out, because an answer with most uses helps more than none. It has no limit for the number of programs: it drops the loaded ones after `MAX_PROGRAMS`. `other_name` knows the second names of `std` (`v.len()` is `vec_len`), by the rule of `check_std_method_call`.
  - The text of open files comes from the editor (`run_frontend_with_sources`).
- Help for arguments (`src/lsp/arguments.rs`): `call_at` finds the call around the cursor in the tokens, because the program of an unfinished call does not parse. `completed` writes the same text with an empty call, `f()`, and an end for the statement. Then `Names::meaning` tells which function it is. The checker records the function of a call before it compares the number of the arguments, and this has to stay so.
- Diagnostics (`publish_diagnostics`): one notification for the file, and one for each manifest or lockfile with diagnostics. `LspServer::manifests` remembers these files, so that a corrected one gets an empty list. Quick fixes and contract hints use the same program (`program_of`).
- Doc comment pipeline (`[DOC-T2]`):
  - symbol indexing extracts contiguous `///` blocks above declarations
  - hover renders fenced `liyana` signatures and markdown docs
  - completion emits summary in `detail` and full markdown in `documentation`
  - coverage includes functions, structs, enums, traits, and enum variants
- Diagnostics parity:
  - LSP diagnostics are built from frontend diagnostics and filtered by file.
  - Keep catalog examples separate from live repair advice. `diagnostic_reasoning` consults the same safe edit planner as the dry run. A hypothetical call has no editable occurrence, so `validate_call` clears probe edits before reporting them. Run the reasoning and `agent_protocol_tests` suites when this logic changes. The diagnostics library in `compiler/liyanac` handles parser error E1033. Its `applicable_replacements` filters probes, uncertain and incomplete ranges, duplicate edits and conflicting insertions. Test it with `liyana test compiler/liyanac/libs/diagnostics`.
  - JSON diagnostic transports may include optional `reasoning` metadata for supported high-frequency codes; absence is the stable fallback for unsupported families.
- Autofix integration:
  - code actions are emitted from diagnostic `suggested_fixes` with deterministic quick-fix edits
  - missing effect declaration diagnostics (`E2001`, `E2005`) carry deterministic effect-clause edits
- IDE docs:
  - `docs/ide-integration.md`
- Sample workspace:
  - `examples/e7/lsp_project/`
  - `examples/agent/lsp_workspace/`
  - `examples/vscode/doc_hover_completion_showcase.liy`

### Debug adapter bridge (VSCODE-T9)

- CLI bridge command: `liyana debug dap`
  - resolves backend in order: `--adapter`, `LIYANA_DEBUG_ADAPTER`, `lldb-dap`, `lldb-vscode`
  - forwards stdio directly to backend for DAP launch/step/breakpoint/variables/stack operations
- VSCode extension integration:
  - debug type contribution: `liyana`
  - command: `aic.debug.createLaunchJson`
  - launch resolution auto-builds `.aic` targets with `liyana build --debug-info`
  - optional `breakOnContractViolation` injects startup breakpoint at `aic_rt_panic`
- Example:
  - `examples/vscode/debugger_launch_demo.liy`

### One program for the tests of a file (PG-T3, #541)

- `test_suite::build` compiles one program for the cases of a file. The attribute runner and the property runner each call it, because a property needs more imports. `main` compares the number of the test with that of each case and runs the statements of this case (`Case::call`). The C function `case_of_test_runner` gives the number: a constructor reads `LIYANA_TEST_CASE` and removes it, so the test does not see it.
- One process for each test. Never run two tests in one process: a panic ends it, and the mocks, the environment and the seed are state of the process.
- An error in a test must not reach the other tests. An error at a test function, or at its case in `main`, belongs to this test, and `Builder::build` tries the program again without the function. Its lines stay, so the other lines keep their numbers. A test that calls a function that is left out gets an error too, and shows that of the called test. An error at another place is the result of each test. For this, the compiler has to report the misuse of a generic function at the call and not in its body; it does (`E1291`, `E1361`).
- `test_suite::run_files` gives the programs and their runs to `test_jobs::run_all`. The runs of a program come before the next program, so that its folder goes away soon. `--jobs` (`RunSettings::jobs`) is the limit for both kinds of jobs, and for the fixtures.
- `liyana coverage` uses the same programs. Some runs of a program can write the list of called functions at the same time, so `TestProgram::output` reads only whole lines.
- Tests: `src/test_suite.rs`, `src/test_jobs.rs`, `tests/test_programs_tests.rs`. Example: `examples/test/one_process_for_each_test.liy`.

### Built-in fixture harness (E7-T5)

- Harness modules:
  - `src/test_harness.rs`
  - `src/attr_test_runner.rs`
  - `src/property_test_runner.rs`
  - `src/test_suite.rs` and `src/test_jobs.rs`; see [One program for the tests of a file](#one-program-for-the-tests-of-a-file-pg-t3-541)
- Command:
  - `liyana test [path] --mode all|run-pass|compile-fail|golden [--filter <pattern>] [--seed <n>] [--replay <id|artifact>] [--timeout <seconds>] [--jobs <n>] [--json]`
- Fixture categories discovered by directory segment:
  - `run-pass`
  - `compile-fail`
  - `golden`
- Attribute-based test discovery (mode `all`):
  - `#[test]` marks runnable tests
  - `#[should_panic]` marks expected-failure tests
  - `#[allocation_limit(N)]` limits the bytes that a `#[test]` requests, see [Limits for the memory of a test](runtime.md#limits-for-the-memory-of-a-test)
  - helper assertions available in test files: `assert(...)`, `assert_eq(...)`, `assert_ne(...)`
- Property-based test discovery (mode `all`):
  - `#[property]` runs with default deterministic iterations
  - `#[property(iterations = N)]` overrides iteration count per property
  - a parameter can have every type with the trait `Arbitrary` of `std.testing`, also a derived one; see [Property tests](types.md#arbitrary-and-property-tests)
  - failing runs report seed + counterexample and perform shrinking for smaller repro inputs
- Effect mocking support (mode `all`):
  - `std.io` exposes `MockReader` / `MockWriter` helpers (`mock_reader_from_lines`, `install_mock_reader`, `mock_writer_take`)
  - runtime IO calls are interceptable in tests via mock APIs and deterministic env controls
  - attribute/property test subprocesses default to deterministic/isolated IO via `LIYANA_TEST_NO_REAL_IO=1` and `LIYANA_TEST_IO_CAPTURE=1` (overridable by caller env)
  - when `LIYANA_TEST_NO_REAL_IO=1`, accidental real `fs`/`net`/`proc` calls are rejected with structured `sandbox_policy_violation` diagnostics
- Replay metadata and deterministic rerun:
  - failing `liyana test --json` runs emit `replay` metadata (`replay_id`, artifact path, seed/time/mock/trace context)
  - replay artifacts persist under `.liyana-cache/test/replay/` of the project, at most 20 (`remove_old_replay_files` in `src/main.rs`)
  - `liyana test --replay <id|artifact>` replays with captured deterministic context
- CI/automation output:
  - JSON mode emits machine-readable report to stdout
  - each run persists `test_results.json` in `.liyana-cache/test/` of the project, or in `--output-dir`; `report_for_file` gives it paths from the root of the project
- Sample fixtures:
  - `examples/e7/harness/`
  - `examples/e7/test_framework/`
  - `examples/e7/property_framework/`
  - `examples/test/mock_io.liy`
  - `examples/test/replay_failure.liy`
  - `examples/test/mock_isolation_violation.liy`
  - `examples/test/derived_generators.liy`
  - `examples/test/edge_values.liy`
  - `examples/test/condition_values.liy`

### Deterministic incremental daemon (AG-T4)

- Server entrypoint: `liyana daemon` (`src/daemon.rs`)
- Transport: line-delimited JSON-RPC 2.0 over stdio.
- Implemented methods:
  - `check`
  - `build`
  - `stats`
  - `shutdown`
- Cache strategy:
  - frontend cache keyed by canonical input + `offline` + content fingerprint
  - build cache keyed by canonical input + output + artifact + `debug_info` + content fingerprint
- Invalidation:
  - `compute_input_fingerprint` covers the package, lockfile, dependency sources, resolved offline copies and dependency diagnostics.
  - `package_revision` checks for links while collecting the checksum. The digest used by package locks stays the same. A link or an entry outside the package sources prevents reuse for both checks and builds.
  - `toolchain::std_fingerprint` hashes the compiler's std version and the ordered roots used by the loader, including fallback modules and files that affect the version in E2127. An unvalidated library bypasses both caches.
  - For #725 the last complete check can answer another request after the same validation. Its entry count contributes to the frontend hit counter. A workspace resolution shares each path dependency checksum across members within that resolution only. Git verification and the offline lock checks remain separate.
  - `src/lsp/revisions.rs` keys the last program by the disk fingerprint and identity of an immutable set of open documents. Lookups recheck the canonical paths. Editing or closing any buffer invalidates the set. The language server checks loose files and small programs without a full program cache. Diagnostics are computed lazily from the same text. Ownership queries recompute their own facts.
  - Both services have a syntax cache bounded by 128 canonical paths and 4 MiB of source text, plus the corresponding trees. The loader compares the full current text before taking an immutable tree. It resolves imports and rebuilds the program after any change. A signature alone cannot validate callers of a changed body, trait, effect, capability or drop method. No proof or cost summary is saved.
  - Build hits verify the artifact digest and return the same warnings as a fresh build. See the external std, offline edit and trust tests in `tests/e7_cli_tests.rs` (#716).
- Determinism verification:
  - build responses include `output_sha256`
  - warm/cold parity tests compare artifact digests
- Docs:
  - `docs/agent-tooling/incremental-daemon.md`
- Example:
  - `examples/agent/incremental_demo/`

### Agent cookbook and task recipes (AG-T5)

- Recipe docs:
  - `docs/agent-recipes/README.md`
  - `docs/agent-recipes/feature-loop.md`
  - `docs/agent-recipes/bugfix-loop.md`
  - `docs/agent-recipes/refactor-loop.md`
  - `docs/agent-recipes/diagnostics-loop.md`
  - `docs/agent-recipes/memory-ownership.md`
- Coverage:
  - feature delivery loop
  - bugfix/autofix loop
  - deterministic refactor loop
  - diagnostics triage loop
- Recipe quality gates:
  - each recipe includes protocol fixture references and fallback behavior
  - docs-as-tests execute command blocks between recipe markers
- Validation tests:
  - `tests/agent_recipe_tests.rs`
  - `make test-e7` includes recipe docs-as-tests execution

### Agent-grade tooling documentation (AG-T6)

- Tooling index:
  - `docs/agent-tooling/README.md`
- Versioned protocol reference:
  - `docs/agent-tooling/protocol-v1.md`
- Positive fixtures:
  - `examples/agent/protocol_parse.json`
  - `examples/agent/protocol_check.json`
  - `examples/agent/protocol_build.json`
  - `examples/agent/protocol_fix.json`
  - `examples/agent/protocol_validate_call.json`
  - `examples/agent/protocol_validate_type.json`
  - `examples/agent/protocol_suggest.json`
- Negative fixtures:
  - `examples/agent/protocol_parse_error.json`
  - `examples/agent/protocol_build_error.json`
  - `examples/agent/protocol_fix_conflict.json`
- LSP request/response workflow examples:
  - `examples/agent/lsp_workflow.json`
- Validation gates:
  - `tests/agent_protocol_tests.rs` validates schemas, fixtures, and docs references
  - `make test-e7` includes agent protocol + recipe docs-as-tests suites

## Skeletons With a Value of Each Type (CALC-T2, #524)

- `src/default_values.rs` has the first value of each type of the language and of `std`: `default_value(ty, of_program)`. The names and kinds of the number types come from `const_eval::NumKind`, so a new number type needs no entry. `STD_VALUES` lists the types of `std`, their module and the call. `liyana scaffold` (`src/scaffold.rs`) parses the return type and uses it with no types of the program. `liyana synthesize` (`src/synthesize.rs`) passes `value_of_project_type`, which knows structs of each form, enums, refinement types and aliases.
- `TypeIndex::integer_at` finds the integer type that a `requires` bound compares. `boundary_cases` drops a bound whose values do not fit into it.
- `foreign_primitive_type_name` gives the name for `I32` or `U8`: the old table accepted these, although the compiler does not know them.
- Tests: `tests/skeleton_tests.rs` reads the primitive types from `docs/reference/types.md`, so a type that is added there is tested too. Example: `examples/e7/spec_first`.

## Spec Tests That Call the Project (CALC-T8, #530)

- `src/synthesize/project.rs` writes the tests that import the function of the project. `function_of` finds the function by its name, and by its signature when several files have the name. `tests` gives the file or the reason why there is none. `attr_test_runner::check_test_file` checks each file before it is used, so an import or a private name that does not work gives the self-contained form and not a broken file.
- The file has imports for the modules of the function and of the types in the signature. When the front end reports an error, `tests` tries again with the imports of the file of the function, because a clause can use them.
- The values are those of the self-contained tests when they fulfill all of `requires` (`cases_of_bounds`). For other clauses `searched_cases` checks a function with the same `requires` clause and gives it to `testgen::contract_arguments`, the search of `liyana testgen`.
- `src/synthesize/arguments.rs` finds the arguments (CALC-T21, #636). `Search` starts with the values of `positive_overrides` and changes one place at a time, the arguments with the fewest broken conditions first. The new values come from the clause: the other places, both sides of each comparison and the way between them, each with its neighbors. `accepted` makes the parts of the clause true together, and `cases` gives the edges and, for each part, arguments that break only this one. `Facts::broken_invariants` keeps out values that a type of the project refuses.
- `arguments::notes` names each part without a failing test. Before that, `project::tests` asks the search of `liyana testgen` about such parts (`Cases::completed`), because it knows the variants of enums and runs the functions of the project.
- `testgen::emit` writes a file for `--emit-dir` of both commands.
- Generated files have the modules `generated.testgen.*` and `generated.synthesize.*`. `is_generated_module` leaves them out of the type index.
- Tests: `a_comparison_of_two_parameters_has_tests_that_break_only_it`, `a_copy_of_the_function_has_the_same_tests_for_two_parameters`, `a_clause_without_a_test_is_in_the_notes`, `the_tests_of_a_spec_call_the_function_of_the_project` and `a_written_function_is_not_replaced` in `tests/skeleton_tests.rs`. Example: `examples/e7/spec_first`.

## Attributes and the Test Runner

- An attribute that nothing reads is `E1376` (`report_unknown_attribute` and `validate_test_attributes` in `src/parser.rs`). `known_attributes` has the names: `TEST_ATTRIBUTES`, `NO_SHARE`, `MUST_END` and `DERIVE`. A new attribute has to be there and in `ATTRIBUTE_COMPLETIONS` (`src/lsp.rs`); a unit test compares the two. The compiler has no attribute of a library, and a package cannot define one. The attributes of a web framework, `src/web_annotations.rs` and `aic web-gen` were removed with #553 (`E1096` and `E1097` are retired). `#[unstable]` is not in `known_attributes`, because only `std` can have it: `validate_unstable` and `validate_unstable_members` in `src/parser.rs` check its place, `src/unstable.rs` has its texts, and `std_policy.rs` writes it into the baseline (`tests/unstable_std_tests.rs`). `derive` has its own checks (see [Derive](types.md#derive-trait-t6-482)). Before, `#[tset]` did nothing without a message.
- `liyana test` finds its tests in the tokens of a file (`TestFile`, `src/test_functions.rs`), for `#[test]` and for `#[property]`. It does not use the syntax tree, so the tests of a file with a syntax error fail with that error and do not disappear. `TestFile::runnable` changes the text of the file for the run: it removes the attributes of the tests and those with `E1376`, adds their effects, the assertions and the imports, and renames its `main`. All of it goes by the places of tokens, so a line break, a comment or a string cannot change what runs.
- A panic has the position in the file of the user. `TestFile::runnable` returns an `EditedSource` (`src/codegen/edited_source.rs`), which knows where each piece of the text comes from, and `emit_llvm_of_edited_source` uses it, and the path of that file, for all positions, also for the `PanicInfo` of `std.panic`. The added assertions name the place of their call, as the ones of `std.testing` do (see **The place of a panic** at `panic.catch`). Tests: `a_position_does_not_depend_on_what_the_runner_adds`, `a_failed_assertion_has_the_position_of_its_call`, `positions_are_the_ones_of_the_original`.
- Each line of a test file keeps its number in the program that `TestFile` makes, because an error of the checker in that program has a position too. So imports go on the line of the `module`, or before the first line, and removed attributes become spaces. The assertions of a file without `import std.testing` are functions at its end with the same names, unless the file or an import has its own.
- `liyana test` has the rules of `liyana check` (#544). `Builder::attempt` (`src/test_suite.rs`) first runs the frontend on `TestFile::checkable`, which is the text of the user without the tests that have an error, with `Tests::OfEntry`: the tests of other modules fail in their own file. Only when it has no errors, the builder makes the program for the run, which has more imports and gives the assertions to all functions. Both texts take the place of the file (`run_frontend_on_text`), so they import the same modules, and `Builder::move_to_file` gives each error its place in the file. A `#[test]` that nothing can call (`TestFile::not_callable`) is out from the start.
- `check_args_of_unknown` (`src/typecheck/unknown_names.rs`) checks the arguments of a call whose function or method is unknown, and leaves out "cannot infer", which the parameters could answer. Before, an unknown `assert` hid a wrong comparison in its argument.
- Before, both runners read the file line by line. They did not run `#[test] fn a() ..` on one line, `#[test]` before `pub(crate) fn`, before another attribute or before a block comment, and reported nothing. A one-line test with a block or a struct literal in its body did not compile, because the effects went before the last `{` of the line.
- The other commands do not use `TestFile`. `src/program_tests.rs` changes the loaded program in `run_frontend_passes` (`src/driver.rs`). `run_frontend_without_tests`, for every command that compiles, takes the tests out before the IR is built (`leave_out`). Every other front end keeps them and gives them the effects and the plain assertions (`Additions`). An added assertion is a function in the module of the test with a name that no source can have (`separate_name(name, "")`), and only the calls in the tests are renamed to it. So another function that calls `assert` is still `E1218`, as in the build. `FrontendOutput::ast` does not have these functions; the IR has them behind the items of the program. A tool that shows a clause of a test takes it from the syntax tree (`unused_capabilities`).
- A test that another function names stays as it is in all commands. `free_paths` (`src/contracts/names.rs`) finds the names with their scopes, so a local variable with the name of a test is no use of it.
- `liyana test` looks at the modules that a file imports from the project before it adds an assertion (`TestFile::of_file`, `imported_assertions`). Before, its own `assert` hid the one of the project, and a call with other arguments was an error in `liyana test` only.
- A file with `E1376` has the failed case `<file>::<attributes>` (`attribute_errors`). `--filter` keeps it when the text of the file has the filter in it.
- Tests: `attributes_that_do_nothing_are_errors` (`src/parser.rs`), `a_test_runs_wherever_its_line_breaks_are` and `a_file_with_an_unknown_attribute_has_a_failed_case` (`src/attr_test_runner.rs`). Example: `examples/core/unknown_attributes_invalid.liy`. For tests in a program: `tests/programs_with_tests_tests.rs` and `examples/test/program_with_tests.liy`.

## Patch Operations (#531)

- `src/patch_protocol.rs` has the document, its operations and `PatchedProject`: the project with the texts that are not written yet. `src/patch_protocol/edits.rs` plans the edits of one operation in the text of one file. `src/patch_protocol/write.rs` writes all files or none.
- `PatchedProject::apply` runs the operations one after the other on texts in memory. A document with a conflict leaves the project as it was. `liyana session merge` applies the documents of its plan to one `PatchedProject`, so it copies nothing.
- The check (#632) uses these texts (`run_frontend_with_sources`) on the project in its place, so a dependency such as `../util` is found. The package loader finds a file that has a text and is not on the disk (`has_file` and `index_root` in `src/package_loader.rs`). The check runs once, after the last operation. `PatchedProject::search` goes through the programs of `liyana check` (`packages_of` and `check_package`), and then each changed file that none of them has. An old error in a program without a changed main file does not count, and its files get their own check, because the error can hide others. When there is an error, `search` runs again with the texts after each operation, from the last one back, for the operation that brought it. `ProjectError::key` has no line, because a patch moves lines.
- `src/full_check.rs` has the steps of `liyana check` after the frontend for one program: the setting for panics, `z3`, and the runs of functions. `liyana check` and `liyana patch` both call `complete_check`. A new check goes there, and then no command can miss it.
- `Tails` in `edits.rs` keeps the order of the document. It has the end of what earlier operations put after each anchor, and it follows the edits of every operation.
- `parser::parse_with_item_ranges` gives the range of each item with its attributes, its `pub` and its `;`. `Item::span` leaves these out. Use it when text goes before or after an item.
- `is_spec_file` in `src/spec_files.rs` (#633) says whether a file has only `spec fn` declarations. Each tool that reads the files of a project by itself asks it, and a new one has to do the same: a program never has such a file, so its `E1003` is no error of the project. `synthesize::spec_errors` checks a spec with the texts of a patch, and `Inputs::of` has the errors that it shares with `liyana synthesize`. `a_spec_file_changes_nothing_for_the_commands_of_a_project` in `tests/patch_command_tests.rs` compares the commands with and without a spec file.
- What is there already (#634): `edits/places.rs` finds a declaration by its name. `SourceFile::places` gives each `Place` with its whole range and its one `key`, such as `impl Show[Point]::show`. `replace_item`, `remove_item`, the anchors and the comments all use it, and `SymbolRecord::is_named` has the same rules for the search through the project. Change both together. `edits/signature.rs` changes only the clauses of a header that the document has, by their tokens, so all other text stays.
- `Progress::changed` has the last operation for each `key`. A `replace_item` or `remove_item` after it is an overlap, also for the parts of a block (`key::…`). `Tails::update` moves an anchor whose item is gone to the place where the item was.
- `Progress::names` collects the names of what gets another form or goes away (`names_with_a_new_form`). `PatchedProject::other_users` gives the files outside of `src` that have one of them, and `search` runs only the frontend for these. A new operation that can break a user of an item needs an arm there.
- The layout (#635) is in `edits/layout.rs`. Each new text goes through a function there (`items`, `members`, `body`, `arm`, `ty`, `condition`), which puts it into a small program at the same depth, calls `format_source` and cuts the part out. Without a result, or when a comment is lost, the text stays as the document has it. After an operation, `settle` formats the whole new text when the old one had the layout, and makes one edit of the difference. This also has the forms that need the rest of the file. `a_file_with_the_layout_keeps_it_after_each_operation` in `src/patch_protocol/tests/layout.rs` has a row for each kind of operation, and fails when a new kind has none.
- To add an operation: a variant of `PatchOperation` with its `target`, a function in `edits.rs`, an arm in `plan_operation` and in `Progress::claim`, its symbols in `touched_symbols_for_document` (`src/session.rs`), the schema `patch-request.schema.json`, and `patch-authoring.md`.
- Versions of the protocol (#588): `CLI_JSON_PROTOCOL_DEFAULT_VERSION` in `src/cli_contract.rs` is the version of an answer without `--protocol`, and it stays `1.0` for older clients. `parse_protocol_flag` reads the flag, and `NEWER_SCHEMAS` has the schema file of each later version. A new field of an answer needs a new version with a schema file of its own when the schema of the old one has `additionalProperties: false`.
- Receipts (#588, `src/patch_protocol/receipt.rs`): `receipt_of` collects what the last document depended on: the texts in `PatchedProject::files`, the files that the type checks read (`PatchedProject::checked`), `package_files`, and all sources when an operation searches its symbol. An apply compares three times: `check_document` before the planning, so that the answer names the changed files and not an operation that does not fit any more; `check_same` after it, which finds a file that the receipt does not have; and `check_files` in `write_files`, when only the renames are left. A new thing that decides an edit has to go into the receipt. `StagedWrite::replace` looks at the text of a file once more after it moved the file away.
- Text that goes into a file gets its indentation from `indent_lines`, which leaves the lines inside a string as they are.
- Tests: `src/patch_protocol/tests.rs` (`with_fault` makes a write fail at a chosen step, or changes a file at this moment), `src/patch_protocol/tests/items.rs` for the operations that change or remove an item, `tests/patch_command_tests.rs` (compares a patch with `liyana check`), `patch_command_*` in `tests/e7_cli_tests.rs`, and `a_merge_sees_the_files_and_items_that_documents_add` in `src/session.rs`. Examples: `examples/e7/patch_protocol/patches/new_file_patch.json` and `examples/e7/patch_signatures`.

## Pages of `liyana context` (#589)

- `src/context_query.rs` makes the whole report. `src/context_query/pages.rs` cuts it: `Cutter::cut` gets each section after the sorting and gives the page, its counts and the cursor of the next page. The parameter modes come after that, for the functions of the page only.
- A cursor is `<section>.<offset>.<query>.<state>`. `query` is a digest of the entry file, the target and the depth. `state` is a digest of the version of `liyana`, of `revision`, and of the entries of the section in their order. The entries are in it because a file can change between the analysis and `revision_of`. A new option that changes the entries has to go into `query`.
- `CallGraph::reach` finds what a list of functions leaves out: functions one call farther than the depth, and modules that the symbol index of the project does not have.
- `ContextReport` always has the pages, and the text output shows them. `without_pages` gives the answer of version 1.0.

### Local session coordination

- `src/session/client.rs` is the shared command dispatch for CLI and daemon.
  Keep protocol 1.0 field sets intact and update the 1.2 schema when changing
  extended results. See [the workflow](../../agent-tooling/sessions.md).
- Normalize the submitted documents before consulting mutable project state.
  `session/plan.rs` deduplicates typed operations and orders dependencies.
  `check_ordered` resolves selectors and checks leases. `validate_overlay` is
  the only document loop for merge and combined review. The checked paths
  from `PatchedProject` include inputs that the final program may no longer use.
- `session/preview.rs` binds those inputs and the net outputs to a receipt.
  `session/publish.rs` recognizes completed requests before revalidation.
  Under the project writer and then the registry guard, `session/journal.rs`
  stages, syncs and installs files. The atomic registry replacement determines
  which side of a crash to recover. Only apply and recover may enter a
  pending transaction. Never unlink the project lock to recover a stale PID.
- The process and schema regressions live in `tests/session_workflow_tests.rs`.
  The interruption harness in `src/session/journal/tests.rs` exits a real child
  unit-test process before and after commit. Fault injection is compiled only
  into that test binary.

- Compiler and package discovery must agree on accepted source names. Normalize
  a migrated source suffix only in the opaque declaration identity. Keep
  filenames in receipt inputs, output digests and navigation literal. Resolve
  both the writer lock and state from `sessions_root`. The [integration
  checks](../../agent-tooling/session-verification.md) cover these boundaries.
- `session/impact.rs` joins original and candidate call graphs with the changes
  from each document. `session/groups.rs` suggests preparation stages without
  changing execution order. `session/activity.rs` derives lease events from
  committed state changes and joins the publication ledger to saved reviews.
  Keep failed attempts and retries out of the committed activity stream.
