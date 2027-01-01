# Architecture

*For contributors to the compiler.*

See also: [Contributing](./contributing.md), [Syntax Reference](./reference/syntax.md), [Type Reference](./reference/types.md)

This document describes the current Liyana compiler/runtime architecture as implemented in `src/`.

## Repository Layers

- CLI orchestration: `src/main.rs`, `src/cli_contract.rs`, `src/coverage.rs`, `src/impact.rs`, `src/profile.rs`
- Frontend pipeline: `src/package_loader.rs`, `src/parser.rs`, `src/ir_builder.rs`, `src/resolver.rs`, `src/typecheck.rs`, `src/effects.rs`, `src/contracts.rs`, `src/driver.rs`
- Backend/code generation: `src/codegen/` (runtime C in `src/codegen/runtime/`). The compiler in `compiler/liyanac/` is the port to Liyana, and the CLI does not use it ([plan](selfhost/port-plan.md)).
- Tooling surfaces: `src/lsp.rs`, `src/daemon.rs`, `src/docgen.rs`, `src/diag_fixes.rs`
- Package/workspace workflows: `src/package_workflow.rs`, `src/package_registry.rs`
- Verification and test harness support: `src/conformance.rs`, `src/differential.rs`, `src/fuzzing.rs`, `src/execution_matrix.rs`, `src/perf_gate.rs`, `src/test_harness.rs`
- Policies and operations: `src/std_policy.rs`, `src/sandbox.rs`, `src/telemetry.rs`

## Compiler Pipeline

Core frontend entrypoint: `driver::run_frontend_with_options`.

1. Load modules and dependencies
- `package_loader::load_entry_with_options` resolves entry/module graph and merges parsed module items.

2. Parse source to AST
- `lexer::lex` tokenizes.
- `parser::parse` builds `ast::Program` with error recovery.

3. Lower AST to canonical IR
- `ir_builder::build` generates `ir::Program` with stable `SymbolId`, `TypeId`, and `NodeId` allocation.

4. Normalize effect declarations
- `effects::normalize_effect_declarations` validates effect names, removes duplicates, and sorts signatures.

5. Resolve symbols and namespaces
- `resolver::resolve_with_item_modules` builds function/type/trait/impl/module visibility maps.

6. Type/effect/borrow/pattern checking
- `typecheck::check` enforces type rules, effect usage, contract purity, generic bounds, borrow discipline, and match exhaustiveness. `ownership::check` finds uses of a value after it moved or ended.

7. Static contract verification
- `contracts::verify_static` classifies obligations as false/true/residual.

Frontend output is `driver::FrontendOutput` (`ir`, `resolution`, `typecheck`, `diagnostics`, timing metrics).

## Build and Run Pipeline

Build and run commands compose frontend with backend lowering:

1. Frontend (`run_frontend_with_options`)
2. Runtime-contract lowering (`contracts::lower_runtime_asserts`)
3. LLVM emission (`codegen::emit_llvm_with_options`)
4. Native artifact generation via clang (`codegen::compile_with_clang_artifact_with_options`)

Artifacts:
- `exe`
- `obj`
- `lib`

Workspace builds use `package_workflow::workspace_build_plan` and deterministic member ordering with incremental fingerprint skipping.

## Command-to-Module Flow

- `liyana check` / `liyana diag`: frontend diagnostics, optional JSON/SARIF output (`src/sarif.rs`)
- `liyana impact`: frontend + typecheck call graph + test/contract cross-reference (`src/impact.rs`)
- `liyana coverage`: runs the tests and reports the functions that they call (`src/coverage.rs`); `src/test_program.rs` compiles the test programs and, only for this command, lets each function report its first call
- `liyana fmt`: parse + IR format with comment trivia from `lexer::lex_with_comments`, then re-parse self-check (`src/formatter.rs::format_source`; line breaks: `src/formatter/layout.rs`; files and folders: `src/format_files.rs`; see [`liyana fmt` guide](agent-tooling/commands/liyana-fmt.md))
- `liyana ir`: frontend + IR emit
- `liyana build`: frontend + contract lowering + codegen + clang
- `liyana run`: build pipeline + sandboxed process execution (`src/sandbox.rs`)
- `liyana run --profile`: profiled build/execute pipeline with deterministic profile report JSON (`src/profile.rs`)
- `liyana doc`: frontend + doc rendering (`src/docgen.rs`)
- `liyana test`: fixture harness (`src/test_harness.rs`), `#[test]` and `#[property]` functions (`src/attr_test_runner.rs`, `src/property_test_runner.rs`); `src/test_suite.rs` makes one program for the tests of a file, and `src/test_jobs.rs` has the threads
- `liyana lsp`: language server endpoint (`src/lsp.rs`)
- `liyana daemon`: incremental daemon endpoint (`src/daemon.rs`)

## Extension Points

### 1) Language grammar and AST
- Edit: `src/lexer.rs`, `src/parser.rs`, `src/ast.rs`, `src/ir.rs`, `src/formatter.rs`
- Update reference docs: `docs/reference/*.md`
- Validate with: `tests/golden_tests.rs`, `tests/unit_tests.rs`, `tests/e8_differential_tests.rs`

### 2) Type/effect/contracts semantics
- Edit: `src/resolver.rs`, `src/typecheck.rs`, `src/effects.rs`, `src/contracts.rs`
- Add/maintain diagnostic codes: `src/diagnostic_codes.rs`, `docs/errors/catalog.md`
- Validate with: `tests/unit_tests.rs`, `tests/e7_cli_tests.rs`, `tests/e8_conformance_tests.rs`

### 3) Backend lowering and runtime ABI
- Edit: `src/codegen/`
- Keep behavior aligned with std APIs in `std/*.liy`
- Validate with: `tests/execution_tests.rs`, `tests/e8_matrix_tests.rs`

### 4) Package/workspace and registry behavior
- Edit: `src/package_loader.rs`, `src/package_workflow.rs`, `src/package_registry.rs`
- Validate with: `tests/e7_cli_tests.rs`, `examples/pkg/*`, `make examples-check`

### 5) Tooling and automation surfaces
- LSP/daemon: `src/lsp.rs`, `src/daemon.rs`
- Agent protocol schemas/docs: `docs/agent-tooling/*`, `docs/agent-recipes/*`
- Validate with: `tests/lsp_smoke_tests.rs`, `tests/agent_protocol_tests.rs`, `tests/agent_recipe_tests.rs`

## Test Infrastructure Map

Primary orchestration is Make-based:
- `make ci`: full gate (`fmt`, `clippy`, build, tests, examples, docs, security, reproducibility)
- `make ci-fast`: fast local loop
- `make test-e8`: conformance/fuzz/differential/matrix/perf verification pack
- `make test-e9`: release/security operations suite

Detailed test suite ownership and commands are documented in [Contributing](./contributing.md).

## Determinism and Observability

Determinism contracts:
- stable parse/lower traversals
- deterministic diagnostic ordering
- canonical formatting from IR
- deterministic workspace build order and lockfile/checksum workflow

Observability hooks:
- phase/metric emission in frontend, codegen, and run paths via `src/telemetry.rs`
- machine-readable diagnostics JSON and SARIF output contracts
