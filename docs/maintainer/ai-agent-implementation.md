# AI Agent Implementation Guide (E4 + E5 + E6 + E7 + E8 + E9)

*For the maintainer of Liyana.*

This document is implementation-oriented and intended for autonomous contributors working on compiler/runtime/package changes.

Wave 5 numeric adoption planning artifacts:

- `docs/maintainer/numeric-api-adoption-wave5.md`
- `docs/maintainer/numeric-api-adoption-wave5.json`

## The Parts

The [managed checkout companion](../agent-tooling/managed-checkout.md)
lives in `packages/team`. Run `make -C packages/team check` after building
the compiler. Keep the protocol, client policies and supervisor outside
the compiler and its standard library.

The [operator tutorial](../agent-tooling/managed-checkout-setup.md)
exercises the lifecycle in disposable checkouts. In `packages/team/src`,
`setup.liy` owns the optional project profile and uses the same checkout
lock as `coordinator.liy`. `doctor.liy` repeats admission checks at join.
`overview.liy` builds the operator report from selected fields. Keep that
report and enrollment off the participant socket. Test new tool descriptors
with `make team-managed-check` and the [contention schedules](../agent-tooling/managed-checkout-load.md).
Update the profile upgrade test when the catalog changes.

The drift scan and the Git plan both use `branch_ref` in `tree.liy`.
The revision digest includes the original Git output with its newline.
Trim it only when a command needs a ref name. The Git and publication
tests check a detached HEAD at the same commit and an approval that
expires between admission to the queue and execution. Keep the queue
timestamps in those checks so a refusal at admission cannot pass as
an expiry during the wait.

For validation, `host.liy` starts a Liyana watcher as the process
group leader before launching the confined compiler in that group.
`native/host.c` supplies the POSIX group operations. Keep the leader
waitable until group cleanup finishes. `validation.liy` checks the
coordinator generation before polling any process. Test cancellation,
coordinator loss and watcher loss with `tests/test_validation.py`
in the package.

The [qualification record](../agent-tooling/managed-checkout-qualification.md)
links the saved offline groups and restart reports. `trials.liy` checks
their structure and consistency against the pinned versions and catalog.
When changing the fixture, client pins or public tool contract, rerun
`make -C packages/team installed-check` on a qualified Mac. Review the
two sanitized JSONL files and their new digests together. Keep raw client
transcripts and account-backed checks out of the repository and CI.

In the client launcher, keep Claude Code's prompt on a fresh pipe. A
client can read a seekable input from the beginning even after a launcher
has read the gateway token. Exercise the same pipe in replay with a
disposable value. Check the request body as well as the authorization
header in the installed-client tests.

For direct Codex access, keep the local app server on the same worker
profile as the gateway client with port zero. `client.liy` checks the
operator pipes before enrollment. `shield.liy` constructs the environment
and starts the process group. The native launcher rechecks the three
descriptors at spawn. Only that child may inherit them. The watcher and
ordinary validation keep their own redirection. Test argument and file
refusals in `tests/test_clients.py`. On macOS also run
`make -C packages/team codex-local-check` for the installed app server,
interruption and reconnect.

The macOS client environment uses `C.UTF-8`. Under `C`, Codex CLI
0.180.0 restored non-ASCII bytes in `LIYANA` and `LIYANA_STD_ROOT` as
replacement characters. A working launcher could then fail to format a
draft. The installed restart test copies the compiler and library to a
path with Japanese characters and verifies the formatter in both
processes. Keep ordinary validation and the Linux environment on `C`.

Each part of the compiler has its own page. Write about a change on the page of the part that it changes, below the section that it belongs to and not at the end: then two changes seldom meet.

| Page | Content |
|---|---|
| [Syntax](implementation/syntax.md) | Lexer, parser, formatter, statements, expressions and patterns. |
| [Types, Traits And Names](implementation/types.md) | Type checker, generics, traits, modules and names. |
| [Effects And Contracts](implementation/effects-and-contracts.md) | Effects, capabilities, contracts, proofs and panics that a signature names. |
| [Ownership](implementation/ownership.md) | What the compiler decides about owners, borrows, copies and costs. |
| [Runtime](implementation/runtime.md) | The C runtime: memory, threads, handles, files and panics. |
| [Code Generator](implementation/backend.md) | LLVM IR, layouts, artifacts and debug builds. |
| [Standard Library](implementation/std.md) | The modules of `std` and their documentation. |
| [Packages](implementation/packages.md) | Manifests, lock files, git, workspaces and native libraries. |
| [Commands And Tools](implementation/tools.md) | CLI, diagnostics, editor support and the commands for agents. |
| [Checks And Releases](implementation/checks.md) | Gates, fuzzing, speed, releases and the port of the compiler to Liyana. |

## Wave 5D Migration Markers (`#333`)

- Agent-facing Wave 5D example markers: `wave5_migration_buffer_u32`, `wave5_numeric_end_to_end`.
- Canonical verification snippet style should keep explicit test-suite selection (`--test`) to avoid command-shape drift.
- Numeric drift + command policy guard reference: `tests/unit_tests.rs` (`unit_wave5d_docs_examples_and_command_policy_markers_are_present`).
- Docs/examples CI wiring guard reference: `tests/agent_recipe_tests.rs` (`wave5d_numeric_docs_examples_and_ci_policy_are_consistent`).

```bash
cargo run --quiet --bin liyana -- check examples/data/wave5_migration_buffer_u32.liy
cargo run --quiet --bin liyana -- run examples/data/wave5_migration_buffer_u32.liy
cargo run --quiet --bin liyana -- check examples/data/wave5_numeric_end_to_end.liy
cargo run --quiet --bin liyana -- run examples/data/wave5_numeric_end_to_end.liy
cargo test --locked --test unit_tests unit_wave5d_docs_examples_and_command_policy_markers_are_present
cargo test --locked --test agent_recipe_tests wave5d_numeric_docs_examples_and_ci_policy_are_consistent
```

The rules of the language are in [the reference](../reference/syntax.md). For services, see [the guide for REST services](../agent-recipes/rest-services.md).

## Pipeline Touch Points

- Frontend orchestration: `src/driver.rs`
- Build cache: `src/build_cache.rs` keeps the objects (checksum, size, rights) and never fails. `src/codegen/objects.rs` starts `clang` and makes the key of an object: the text that `clang` reads, the output of `clang -###`, the files of the compiler, and the variables in `VARIABLES_OF_CLANG`. The path of the work folder must not come into an object, because the next build has another one. So a new option for `clang` needs nothing, but a new input that is in neither of these (a file, a variable) must go into the key and gets a row in `tests/build_cache_tests.rs`. A release build joins the program with the C runtime (`Source::joined`, [how](../llvm-backend.md#optimization-across-the-c-runtime)): the key of its object has the key of the runtime in it. Only the functions of the runtime that the LLVM IR names come in, so a function that LLVM calls by itself, such as `__muloti4`, needs `__attribute__((used))`. Never add a list of dependencies between functions or modules.
- Large programs: `src/codegen/parts.rs` divides the finished LLVM IR into modules ([design](../llvm-backend.md#large-programs-in-parts)). A build is fast after a small change only when the text of the other parts stays the same. So three things need care in the generator. A name with a number that counts through the program must be one that `number_in` finds. A runtime function that gets a line of the source must be in `PANICS`. A new kind of line in the module needs a branch in `Module::read`, or large programs are not divided any more. Such a mistake makes builds slower and not wrong. The table in `a_changed_program_in_parts_is_the_one_of_a_clean_build` (`tests/build_cache_tests.rs`) shows it, and `make cached-builds` compares programs in parts with whole ones. Two more files belong to this. `debug_nodes.rs` gives each part the metadata that it needs. `optimized_parts.rs` prepares the text that LLVM writes for a release program after the optimizer. A new version of LLVM can write something new there. Then `divide` gives nothing, `clang` makes the whole program in one piece, and `a_changed_release_program_in_parts_is_the_one_of_a_clean_build` fails.
- Types in the code generator: `LType::Struct` and `LType::Enum` share their layout (`Rc`), and `llvm_type` can give a name instead of a text (`src/codegen/type_names.rs`). Do not read the text of a type without `type_names::text_of`. After `Rc::make_mut` on a layout, set `llvm` to its default, or the copy keeps the old LLVM type.
- Temporary folders: `src/work_dir.rs`. Never build a path from `std::env::temp_dir()` for a command; create a `WorkDir` and keep it as long as the files are used. Dropping it removes the folder. For the case that a signal ends `liyana`, a small shell in a process group of its own waits for the end of a pipe that only `liyana` holds, and removes the folder then (not on Windows). `tests/work_dir_tests.rs` counts the folders that are left after `run`, `build`, `test` and interrupted commands.
- Package loading and imports: `src/package_loader.rs`
- The programs that `liyana check <folder>` checks for a package: `src/package_check.rs`. It calls the frontend for `main` and then for each file under `src` that no checked program has (`module_files`), files that others import last. `liyana check`, `liyana diag` and the daemon use it. Tests: `tests/check_package_tests.rs`
- Searches for source files in a folder: each one asks `is_hidden` in `src/package_workflow.rs` for each entry and skips a name that begins with a point, also `src/build.rs`, which embeds `std`. The path that the user named is not asked. `is_part_of_package` is the rule for what a package has (checksum, publish, install, git). Tests: `tests/hidden_files_tests.rs`
- Project root search for every path argument: `src/project_root.rs`
- Manifest/lock/checksum/cache: `src/package_workflow.rs`; packages from git: `src/package_git.rs`
- One name for each type: `src/type_names.rs` (see [Equal Type Names](implementation/types.md#equal-type-names))
- Effects normalization + validation: `src/effects.rs`, `src/typecheck.rs`
- Type/effect checking + generic instantiation recording: `src/typecheck.rs`
- Contract static verification + runtime lowering: `src/contracts.rs`
- LLVM backend + runtime ABI: `src/codegen/`
- API doc generation: `src/docgen.rs`
- Std compatibility/deprecation policy: `src/std_policy.rs`
- SARIF diagnostics export: `src/sarif.rs`
- Diagnostic explain metadata: `src/diagnostic_explain.rs`
- LSP server: `src/lsp.rs`
- Built-in fixture harness: `src/test_harness.rs`
- Conformance suite runner: `src/conformance.rs`
- Fuzzing engine + corpus replay: `src/fuzzing.rs`
- Differential roundtrip engine: `src/differential.rs`
- Cross-target execution matrix runner: `src/execution_matrix.rs`
- Performance budget runner: `src/perf_gate.rs`
- CLI command surface: `src/main.rs`
- The old name of the command: `src/bin/aic.rs` writes one line on standard error and starts the `liyana` in its own folder, on Unix with `exec`. When `aic` is a link, this is the folder of the file, not the one of the link. It does not use the library. `CLI_NAME` and `CLI_FORMER_NAMES` in `src/cli_contract.rs` are the names in `liyana contract --json`. Tests: `tests/command_name_tests.rs`, and `support::old_name` in `tests/support/mod.rs`
- Compiler stack size: the front end and code generator recurse once per nested expression, and an unoptimized build needs about 64 KiB of stack per level of `Checker::check_expr_with_expected` (a 40-term `+` chain needs more than 2 MiB). Run the compiler through `driver::run_on_compiler_stack`, which uses a thread with `driver::COMPILER_THREAD_STACK_BYTES` (64 MiB). The CLI (`src/main.rs`) and the `run_frontend`/`emit_llvm_*` wrappers in `tests/execution_tests.rs` do this, so the execution tests need neither `RUST_MIN_STACK` nor `--test-threads=1`. New in-process test harnesses that compile large programs must do the same.
- Source formatter (`liyana fmt`, LSP formatting): `src/formatter.rs`

## Safe Extension Checklist

1. Keep lockfile schema deterministic; sort dependencies and outputs.
2. Do not bypass checksum validation when lockfile is present.
3. Keep offline mode conservative: fail fast on missing/corrupted cache.
4. When changing std API surface, update baseline intentionally and review deprecations.
5. Keep new diagnostics registered in `diagnostic registry`.
6. Run `make ci` before commit.
7. For E8 changes, update corpus/budget docs and ensure `make test-e8` remains deterministic.
8. For E9 changes, run `make test-e9`, `make security-audit`, and `make repro-check`.
