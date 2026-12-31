# Implementation Notes: Checks And Releases

*For the maintainer of AICore.*

Gates, fuzzing, speed, releases and the port of the compiler to AICore. The [index](../ai-agent-implementation.md) has the other parts.

## E8 Summary (Verification + Fuzzing + Performance Gates)

### Conformance suites (E8-T1)

- Conformance catalog (expected behavior source of truth):
  - `examples/e8/conformance_pack/catalog.json`
- Categories:
  - `syntax`
  - `typing`
  - `diagnostics`
  - `codegen`
- Runner API:
  - `load_catalog(path)` and `run_catalog(root, catalog)` in `src/conformance.rs`
- Test:
  - `tests/e8_conformance_tests.rs`

### Lexer/parser/typechecker fuzzing (E8-T2)

- Engine:
  - `src/fuzzing.rs`
- Targets:
  - `FuzzTarget::Lexer`
  - `FuzzTarget::Parser`
  - `FuzzTarget::Typecheck`
- Seed corpus:
  - `tests/fuzz/corpus/*`
- Regression replay corpus:
  - `tests/fuzz/regressions/*`
- Nightly stress gate:
  - ignored test in `tests/e8_fuzz_tests.rs`
  - workflow `.github/workflows/nightly-fuzz.yml`

### Differential roundtrip validation (E8-T3)

- Engine:
  - `src/differential.rs`
- Flow:
  - parse -> IR build -> format -> parse -> IR build -> semantic snapshot compare
- Report includes first divergence line when mismatch exists.
- Tests:
  - `tests/e8_differential_tests.rs`
- Reference file:
  - `examples/e8/roundtrip_random_seed.liy`

### Execution matrix across targets (E8-T4)

- Matrix definition:
  - `examples/e8/execution-matrix.json`
- Runner:
  - `run_host_matrix(root, matrix)` in `src/execution_matrix.rs`
- Modes:
  - `debug`
  - `release`
- CI:
  - dedicated `execution-matrix` job in `.github/workflows/ci.yml` (Linux + macOS).
- Platform policy:
  - Windows target is explicitly marked build-only (`execute=false`) with a documented note.

### Performance budgets (E8-T5)

- Budget policy:
  - `benchmarks/service_baseline/budget.v1.json`
- Target baselines:
  - `benchmarks/service_baseline/baselines.v1.json`
- Dataset stability lock:
  - `benchmarks/service_baseline/dataset-fingerprint.txt`
- Runner:
  - `run_perf_gate(...)` and `build_trend_report(...)` in `src/perf_gate.rs`
- Report artifact:
  - `target/e8/perf-report.json`
  - `target/e8/perf-report-<target>.json`
  - `target/e8/perf-trend-<target>.json`
- CI:
  - `make test-e8` in Linux full validation job.
  - per-target perf gate run in `execution-matrix` job (Linux + macOS) with perf artifacts uploaded.

### Compiler work

`src/telemetry/work.rs` appends one event per phase when the process starts
with `LIYANA_COMPILER_WORK_PATH` set. Give each invocation a new file. An event is
identified by `process` and `id`. `parent` refers to another event in that process,
which can appear later in the file. `start_ns` is relative to the first event in the
process. `elapsed_ns` includes children. `self_ns` subtracts only direct children
on the same thread. For a worker, `parallel` is true and `parent` identifies the
spawning phase. Never subtract the worker from its parent. The corresponding
`thread_cpu_ns` and `self_cpu_ns` use the thread CPU clock on macOS and Linux.
Both use the POSIX clock through the `rustix` libc backend. An explicit backend
keeps the release dependency list consistent with the normal build even when
test dependencies enable extra features. Other targets record `null`.
Counts in `work` belong only to the phase that recorded
them. Sum each once. A missing counter is unknown.

The old synthetic typecheck and codegen times still include earlier passes. Their
`dataset.*` events show where the time went. The opt-in [build summary](../../llvm-backend.md#measuring-a-build)
also keeps new phase names, including the separate lowering and ownership events.
The Python reader rejects invalid parent references, duplicate events and
inconsistent durations. Its tests run in `make cached-builds`.

`scripts/ci/compiler_work.py` uses the edit runner with a new project and cache
per size. It builds a clean entry and one module per part, repeats the build,
edits one body and then changes that function’s signature and caller. It executes
all four versions. An unchanged build must compile no new objects. Each size
allows one parse and one checked body per source, with one checker pass. These
bounds apply to this fixture. Run again with `--seed-extra-parse` to add a
zero-valued call and an extra module during the body edit. The measured work
must exceed the original bound. Remove that option to check recovery. Neither
elapsed nor CPU time decides the result.

### Deterministic concurrency stress/replay (AGX3-T3)

- Plan:
  - `examples/e8/concurrency-stress-plan.json`
- Gate:
  - `tests/e8_concurrency_stress_tests.rs`
- Coverage:
  - `examples/io/worker_pool.liy`
  - `examples/io/structured_concurrency.liy`
  - `examples/io/generic_channel_types.liy`
  - `examples/io/select_many_receivers.liy`
  - `examples/io/many_senders_and_receivers.liy`
- Artifacts:
  - `target/e8/concurrency-stress-report.json`
  - `target/e8/concurrency-stress-schedule.json`
  - `target/e8/concurrency-stress-replay.txt`
- Replay control:
  - `LIYANA_CONC_STRESS_REPLAY=<seed>:<round>:<case_id>`

### Verification-quality runbooks (QV-T6)

Agent-grade docs for all QV gates:

- `docs/verification-quality/README.md`
- `docs/verification-quality/contracts-proof-obligations.md`
- `docs/verification-quality/effect-protocols.md`
- `docs/agent-recipes/capabilities.md`
- `docs/verification-quality/fuzz-differential-runbook.md`
- `docs/verification-quality/concurrency-stress-replay.md`
- `docs/verification-quality/perf-sla-playbook.md`
- `docs/verification-quality/incident-reproduction.md`

Verifier-focused examples:

- `examples/verify/qv_contract_proof_fail.liy`
- `examples/verify/qv_contract_proof_fixed.liy`
- `examples/verify/capability_protocol_ok.liy`
- `examples/verify/capability_missing_invalid.liy`
- `examples/verify/fs_protocol_ok.liy`
- `examples/verify/fs_protocol_invalid.liy`
- `examples/verify/file_protocol.liy`
- `examples/verify/file_protocol_invalid.liy`
- `examples/verify/net_proc_protocol_ok.liy`
- `examples/verify/net_proc_protocol_invalid.liy`

## E9 Summary (Release Security + Operations)

### Reproducibility pipeline (E9-T1)

- Script: `scripts/release/release_ops.py` (`manifest`, `verify-manifest`). The release of `liyana` is no part of `liyana`.
- Local CI: `make repro-check`

### Release automation (E9-T2)

- Workflow:
  - `.github/workflows/release.yml`
- CI integration:
  - `.github/workflows/ci.yml` includes E9 checks in Linux full validation.
- Local preflight:
  - `make release-preflight`

### SBOM, checksums and attestations (E9-T3)

- Script: `scripts/release/release_ops.py sbom`
- Files of a release: `scripts/release/release_files.py` (`pack`, `sums`, `notes`)
- Licenses of the linked Rust packages: `scripts/release/third_party_licenses.py`. An unknown license or a missing text is an error, see `docs/release/matrix.md`.
- Check like a user: `scripts/release/check_download.sh`. The release workflow runs it before it publishes, and `tests/release_files_tests.rs` runs it with changed files.
- The commands of `docs/release/verify-download.md` and of the script are the same. A test compares them, so change both.

### Security audit and threat model (E9-T4)

- Threat model:
  - `docs/security-threat-model.md`
- Gate: `make security-audit` (`scripts/release/release_ops.py security-audit`). `src/main.rs` forbids `unsafe` code. `src/lib.rs` denies it, and `UNSAFE_PLACES` in the script counts the three places with `#[allow(unsafe_code)]`.

### Sandboxed resource limits (E9-T5)

- Runtime limits module:
  - `src/sandbox.rs`
- CLI:
  - `liyana run ... --sandbox none|ci|strict`
- Linux implementation:
  - `prlimit` wrapper in `run_with_limits(...)`
- Permissions in the runtime (`part01.c`):
  - `aic_rt_sandbox()` has the settings. `aic_rt_env_set_args` calls it before the program starts, and it reads the environment only then. Do not read `LIYANA_SANDBOX_*` or `LIYANA_TEST_NO_REAL_IO` in another place, because the program can change its environment.
  - `aic_rt_sandbox_keeps(name)` says which variables nobody may change. Each function that changes the environment, or takes variables for a child, asks it.
- C code: `SandboxPolicy::errors_for_c_code` gives `E5041` for each `extern` function and for `[native]`, when the policy denies something. `build_file` in `src/main.rs` and `run_profiled` in `src/profile.rs` call it before they generate code. A new way to run a program with a policy must call it too.

### Compatibility and migration policy (E9-T6)

- Policy doc:
  - `docs/compatibility-migration-policy.md`
- Migration runbook:
  - `docs/security-ops/migration.md`
- Support policy:
  - `docs/release/lts-policy.md`
  - `docs/release/compatibility-matrix.json`
- OPS runbooks:
  - `docs/security-ops/README.md`
  - `docs/security-ops/release-runbook.md`
  - `docs/security-ops/sandbox-operations.md`
  - `docs/security-ops/telemetry.md`
  - `docs/security-ops/migration.md`
  - `docs/security-ops/incident-response.md`
- CLI:
  - `liyana migrate <path> --dry-run --json`
  - `liyana migrate <path> --report <file>`
- Check: `scripts/release/release_ops.py policy`
  - `BRANCH_FIELDS` has the kinds of promises that `docs/release/compatibility-matrix.json` can make, so a promise such as a number of days needs a change of the script. `docs/release/lts-policy.md` has to name each branch and each system of that file.

## Verification Gate Blocking (EPIC-QV #63)

- Required gate command:
  - `make test-e8`
- Release-blocking chain:
  - `.github/workflows/release.yml` `release-preflight` runs `make ci`.
  - `make ci` runs `check`.
  - `check` includes `test-e8`.
- Continuous fuzz validation:
  - `.github/workflows/nightly-fuzz.yml` runs `make test-e8-nightly-fuzz`.
- Evidence artifacts:
  - `target/e8/perf-report.json`
  - `target/e8/perf-report-*.json`
  - `target/e8/perf-trend-*.json`
  - `target/e8/nightly-fuzz-report.json`
- Verification examples:
  - `examples/verify/qv_contract_proof_fail.liy`
  - `examples/verify/qv_contract_proof_fixed.liy`
  - `examples/verify/file_protocol.liy`
  - `examples/verify/file_protocol_invalid.liy`

## Operations Gate Blocking (EPIC-OPS #64)

- Release preflight workflow:
  - `.github/workflows/release.yml` runs `release-preflight` before build/publish.
  - `release-preflight` runs `make ci` + policy/LTS/security checks.
- Security workflow:
  - `.github/workflows/security.yml` runs `make security-audit`, policy/LTS checks, and `make repro-check`.
- Primary OPS commands:
  - `make test-e9`
  - `make security-audit`
  - `make repro-check`
  - `make release-preflight`
- OPS examples:
  - `examples/ops/migration_v1_to_v2/`
  - `examples/ops/observability_demo/`
  - `examples/ops/sandbox_profiles/`

## Validation Inventory

### Tests

- Library/unit tests in:
  - `src/package_workflow.rs`
  - `src/docgen.rs`
  - `src/std_policy.rs`
  - `src/fuzzing.rs`
  - `src/differential.rs`
  - `src/execution_matrix.rs`
  - `src/perf_gate.rs`
  - `tests/unit_tests.rs`
  - `tests/diagnostic_catalog_tests.rs` (every catalog trigger/fix program)
- Runtime/execution tests in:
  - `tests/execution_tests.rs`
  - `tests/e8_matrix_tests.rs`
  - `tests/e8_conformance_tests.rs`
  - `tests/e8_fuzz_tests.rs`
  - `tests/e8_differential_tests.rs`
  - `tests/e8_perf_tests.rs`
  - `tests/e9_release_ops_tests.rs`

### Examples

- `examples/e6/std_smoke.liy`
- `examples/e6/pkg_app/`
- `examples/e6/deps_checksum.liy`
- `examples/e6/doc_sample.liy`
- `examples/e6/deprecated_api_use.liy`
- `examples/e7/cli_smoke.liy`
- `examples/e7/diag_errors.liy`
- `examples/e7/explain_trigger.liy`
- `examples/e7/suggest_effects_demo.liy`
- `examples/e7/lsp_project/`
- `examples/e7/harness/`
- `examples/e8/conformance_pack/`
- `examples/e8/roundtrip_random_seed.liy`
- `examples/e8/matrix_program.liy`
- `examples/e8/large_project_bench/`
- `examples/e9/sandbox_smoke.liy`
- `examples/data/bitwise_protocol.liy`
- `examples/data/char_ops.liy`
- `examples/data/template_literals.liy`
- `examples/io/tcp_echo_client.liy`

What an example does has a line in `scripts/ci/example-results.txt`, in
alphabetical order: its last line of output, its exit code, or that `liyana fmt`
keeps it. `scripts/ci/example_results.py` reads the list and refuses a wrong
line. `scripts/ci/examples.sh` starts a check for each line, and has the checks
that need several commands. It writes all
scratch output (including captured stdout/stderr of each example) under its
per-run `ARTIFACT_DIR` (`mktemp -d`, removed by an `EXIT` trap); use
`"$EXAMPLE_OUT"`, `"$EXAMPLE_ERR"`, or a path under `"$ARTIFACT_DIR"` for new
checks, never a fixed `/tmp/...` path, so concurrent runs from different
worktrees stay isolated.

`each_result` and the `expect_...` functions run their checks with
`in_parallel`, next to the others: a process group with its own `TMPDIR`, `EXAMPLE_OUT` and `EXAMPLE_ERR`.
`finish_jobs` waits for them and fails when one failed. A command that changes
an example folder, or reads what another check wrote, comes after
`finish_jobs`. Bash 3.2 does not stop at a `[[ ... ]]` that is false, so a check
uses `if` and `exit 1`.

## Docs Match the Implementation (REL-T2, #475)

- Doc code blocks: `tests/doc_code_blocks_tests.rs` takes every Markdown file that git tracks (`git ls-files`, so a developer's untracked notes never fail `make ci`; outside a git checkout it walks the directory tree instead), skips hidden directories, `target`, `graphify-out` and `node_modules`, and compiles each fenced block whose info string starts with `aic`. `aic` blocks must pass `liyana check` and `liyana build --artifact obj --all-functions`; `aic fragment` blocks are skipped on purpose; `aic error=E1234,E5678` blocks must fail `liyana check` with each listed code. Any other word after `aic` fails the test. It runs the CLI binary (`CARGO_BIN_EXE_aic`) on up to 8 threads in a temporary directory, and `make docs-check` (part of `make ci`) runs it. `LIYANA_DOC_TEST_FILTER=<path substring>` limits it to some files. Author rules: `docs/contributing.md`, "Code blocks in docs".
- When you change behaviour that a doc example shows, the doc test fails until the example is updated. Prefer a whole program over `fragment`; use `error=` for wrong examples so the code they show stays the code the compiler reports.
- Links: `tests/doc_links_tests.rs`, also run by `make docs-check`, checks each link to a file or a heading of this repository in the pages of its list `PAGES`, and that `Cargo.toml`, the README, `COPYRIGHT.md` and the editor extension name the same license.
- Grammar: `docs/grammar.ebnf` (`mvp-grammar-v8`, `GRAMMAR_VERSION` in `src/main.rs`) is checked by `tests/grammar_conformance_tests.rs`, also run by `make docs-check`: the EBNF file must be well formed (no undefined, duplicate or unreachable rules); every lexer keyword and `TokenKind` must appear in it (contextual keywords are listed in the test); 2000 programs generated from it with a fixed seed must parse with no error, and every alternative must be generated at least once; an Earley recognizer must accept every file under `examples/`, `tests/golden/` and `std/` that the parser accepts, and these files together must use every rule (`Recognizer::add_used`), so that the corpus of the port has each rule. Restrictions that EBNF cannot state are listed in the grammar header (rules L1 to L5). A parser change that adds syntax fails this test until the grammar has it.
- Memory: `docs/reference/memory.md` "What is freed today" is the source for what is and is not freed (heap data is not freed until MEM-T2, #470). Update it in the same change as any MEM item.
- README status: the `## Status` matrix in `README.md` lists each area as Works, Partial or Not yet with the open roadmap items. Update the row when a roadmap item lands.
- `AICore_Analysis.md` and `REST_Microservice_Issues.md` moved to `docs/archive/` with an "out of date" banner; their code blocks are `aic fragment`.

## The First Compiler In AICore Is Gone (SELF-T13, #672)

- The first compiler in AICore, its gates and its documents are removed. `docs/selfhost/README.md` says what it was, and names the last commit with it.
- `compiler_of_mode` in `src/main.rs` reads `--compiler-mode` and `LIYANA_COMPILER_MODE`. `reference` is the only mode, with older names. A removed mode is an error that names `docs/selfhost/port-decision.md`. `a_removed_compiler_mode_gives_an_error_that_names_the_record` in `tests/e9_release_ops_tests.rs` tests it.
- Its diagnostic codes are `retired` in the catalog, and stay registered, so that no new error gets one of them. `E5200` belongs to `liyanac` now. `E1060` and `E1071` are `internal`, because the parser still has a check for them.
- The ledger has the role of the old audit of Rust files: `scripts/port/ledger.py check` fails for a file in `src/` without an entry, and for an entry without its file.
- `the_records_of_the_port_have_the_parts_that_others_name` and `no_document_offers_the_compiler_in_aicore_for_programs` in `tests/repo_hygiene_tests.rs` check the documents.
- `scripts/ci/edit-builds.py`, `scripts/ci/report-times.py` and `benchmarks/comparison/cost-emission/trial.py` use `compiler/liyanac/` as the large program. Numbers from before this change are for the first compiler, with 44,000 lines, and cannot be compared with new ones. All three measure the sources of the checkout that they are in, which end in `.liy`. For a compiler from before that ending, run the scripts of its own commit.

## One Corpus With All Inputs Of The Comparison (SELF-T2, #661)

[The plan of the port](../../selfhost/port-plan.md#the-corpus) describes the corpus, and how a test gets into it. The parts:

- `tests/support/corpus.rs` writes the records. It uses only `std`, because three programs contain it: the test files, the library in its unit tests (`src/lib.rs`, module `port_corpus`), and `tests/port/recorder.rs`.
- `tests/port/recorder.rs` stands in front of the compiler. `tests/support/recording.rs` builds it with `rustc` in the folder of the records, and gives each test a link of its own to it. The file next to the link names the test.
- `tests/support/library.rs` has the functions of the library that compile a source. Each one writes a record and calls the function of the same name.
- `scripts/port/corpus.py` makes the corpus from the records and compares them. It ignores a record that is older than its test program or than the last change of a source, prints the number of these records, and fails when one of their tests did not run again. A file with the text of `HEAD` changed when `HEAD` moved the last time, and not when a command wrote it again: `liyana lock` in the examples does that while the tests run. `scripts/port/corpus_tests.py` tests it.
- `tests/port_corpus_tests.rs` shows that a new wrong program in a test makes the check fail until the update.

## The Comparison Of Two Compilers (SELF-T3, #662)

[The plan of the port](../../selfhost/port-plan.md#the-comparison) describes the comparison, the ratchet list and the exceptions. The parts:

- `scripts/port/equal.py` reads the lists, writes the entries as files, gives the pairs to the measuring processes and writes the report. `History` finds a pair that left the ratchet list. `inputs_of` says what a compiler gets for an entry.
- `scripts/port/measure.py` runs both compilers and compares their files. It is a process of its own for each job, and imports little: on Linux the peak memory of a program is at least that of the process that started it.
- `scripts/port/equal_tests.py` tests both with small test compilers in shell: one that is equal, and others with one planted difference. `make port-equal` runs it first. Two of its test compilers are slower or need more memory, and fail with the limits of the `Makefile`.
- `scripts/port/gate.py` measures for the record of a gate (`make port-gate`, #671). It uses the same measuring processes, and one of them alone for a single file. `scripts/port/gate_tests.py` tests it.
- The job `tests-linux-full` of CI and the first job of the release get all commits (`fetch-depth: 0`), because the tool reads the history of the list.

## The Forms Of The Results Between Two Parts (SELF-T4, #663)

[port-interfaces.md](../../selfhost/port-interfaces.md) has the table of the forms and their rules. The parts:

- `src/port_forms.rs` writes the tokens, the syntax tree and the names, one record in each line. The names come from `NamedProgram` in `src/driver.rs`. It runs `resolve_names`, the same function as each check, and stops before the type checker.
- `llvm_text` in `src/codegen/mod.rs` gives the text for `liyana build --emit-llvm`. `ClangInput` has all passes over the text before `clang`, and a build uses it too, so the two cannot differ.
- `show_relative_paths` in `src/diagnostics.rs` is for `--relative-paths`. It changes only how a diagnostic is written, its places and its texts, and not the diagnostic.
- `tests/port_forms_tests.rs` tests each form with a right program and one with an error, in two folders. It also compares the table with `COMMANDS` in `scripts/port/equal.py` and with the versions that the compiler writes.

## The Rules For The New Compiler (SELF-T8, #667)

[The plan of the port](../../selfhost/port-plan.md#the-workspace-of-the-candidate) describes the packages, the commands and the rules. The parts:

- `scripts/port/candidate.py` checks the rules. The number of lines of a function comes from `liyana metrics`. `texts_of` finds the texts of a source in AICore and in Rust: it follows the braces in an f-string, because the code in them is no text, but can have texts.
- `scripts/port/candidate_tests.py` breaks each rule once in a small repository. `make port-rules-check` runs it first.
- `tests/port_libraries_tests.rs` compares `libs/json_text` with `serde_json` for more than 500 values, and `libs/diagnostics` with the Rust compiler for the diagnostics of the programs in the catalog. It compares `libs/ast` with `serde_json` for 1,000 random trees and for two trees with 2,000 levels.
- `tests/port/random_tree.rs` makes a random value of each type that `serde` can read, and the text that `std.json` reads as the same value. It takes the variant that was the least frequent until then. The test fails when a variant is in the trees fewer than 5 times, or when an optional field, a list or a `bool` always has the same content.
- `scripts/ci/cached-builds.py` changes one file of `liyanac` and builds it again: with objects from the cache, with the same bytes as a build without it, and in less than 30 seconds, or 60 seconds for a release build ([reason](../../verification-quality/memory-gates.md#a-build-after-a-change)). This build runs alone, after all others. `scripts/ci/cached_builds_tests.py` tests that.

## The Names In The Scripts (#777)

`scripts/ci/liyana_names.py` knows the names of files and settings, the present ones and the ones from before the rename. Each script takes them from there:

- `sources(folder)` finds the sources with both endings. It stops the script when it finds nothing, or a source that is there with both endings: a gate that checks nothing would pass, and one that checks a program two times would give wrong counts. `can_be_empty=True` is for a package or an older commit, where nothing can be right.
- `file_of`, `main_of` and `same` find a project file, the main file and a source in either layout.
- `name_here` gives the present name for a file of an older commit. The gates that compare with a commit use it, so a file with a new ending is the same program and not a new one: `ownership-gate.py`, `memory-counts.py` and their exemptions.
- `name_in_fingerprint` keeps the old ending in the fingerprints of `rust-comparison.py`. So the reports from before the rename can still be compared, and they stay as they are. `memory-speed.py` and `program-speed.py` know a program by its name without the ending.
- `setting` reads `LIYANA_X`, and `AIC_X` when only that is set. `for_any_compiler` sets both, for a script that also starts an older compiler: `report-times.py`, `edit-builds.py`, `rust-comparison.py`, `agent-pairs.py` and `scripts/port/equal.py`. The variables that only the scripts and tests of this repository read, such as `LIYANA_REQUIRE_Z3`, have no old name any more.
- The option for a compiler is `--liyana`. `--aic` still works.

The lists with names of programs, such as `example-results.txt`, have the exact name of each file. A script fails when a listed file is gone. In JSON results, the side of the language has the key `aic`, also in new ones, because the older results have it.

`scripts/ci/liyana_names_tests.py` tests the module, and `make last-release-check` uses it on the tree of the last release, which has the old names.

## The Ledger And The Shared Tables (SELF-T5, #664)

[The plan of the port](../../selfhost/port-plan.md#the-ledger) describes the states of the ledger and [the tables](../../selfhost/port-plan.md#the-tables). The parts:

- `scripts/port/ledger.py` checks, changes and reports `docs/selfhost/port-ledger.json`. It asks git for the files in `src/`, also for new ones that nobody added yet. `scripts/port/ledger_tests.py` tests it in a small repository.
- `src/port_tables.rs` gives the tables as JSON, for the hidden command `liyana port-tables`. Two lists have a new form for that: the macro `keywords!` in `src/lexer.rs` makes the list of the keywords and the `match` that finds one from the same lines, and `src/codegen/runtime_declarations.rs` has the text that `finish` writes into each module. The language server uses the same list of keywords.
- `scripts/port/tables.py` writes AICore source from the JSON, and the formatter of the compiler gives it its form. A field that the tool does not know is an error, so no value can get lost.
- `scripts/port/nodes.py` (`#669`) reads the declarations in `src/ast.rs` for [the nodes](../../selfhost/port-plan.md#the-nodes). It counts each derived `Serialize` in the file, so a declaration that it cannot read is an error too.
- `scripts/port/tables_tests.py` needs a compiler in `LIYANA`. A small script in front of it plays a compiler with a new diagnostic code: then the check fails until `make port-tables` runs. The same happens for a new field in a copy of `src/ast.rs`. Another test builds a program that prints each row, and compares the rows with the JSON.
