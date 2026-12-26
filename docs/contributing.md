# Contributing

See also: [Architecture](./architecture.md), [Spec](./spec.md), [Reference Manual](./reference/syntax.md)

This guide defines the implementation workflow for contributors working in this repository. If you are new here, read [how to contribute](../CONTRIBUTING.md) first: it says what is welcome now, and how you send a change.

## Prerequisites

- Rust stable toolchain
- `clang` in `PATH`
- `make`
- `python3`
- OpenSSL 3 or 4 and `pkg-config`; without them, the TLS tests are left out, and the examples with TLS do not build
- `z3` 5.5.0 for `make solver-check` (optional)

[Local machine setup](./local-machine-setup.md#1-prerequisites) has the commands to install them.

## Local Setup

```bash
cargo build
make ci-fast
```

Install hooks:

```bash
make init
```

## Required Quality Bar

- Deliver complete behavior for the scoped change.
- Add only language features. What a package can do belongs into a package; see [the capability boundary](./prod-readiness/service-and-p2p-capability-boundary.md#the-rule).
- Do not leave incomplete or fake success paths in touched code.
- Update tests for both positive and failure paths.
- Update docs/spec/reference when behavior changes.
- Ensure deterministic outputs remain stable (formatting, diagnostics ordering, contract outputs).

## Development Workflow

1. Identify subsystem ownership
- Frontend grammar/parsing: `src/lexer.rs`, `src/parser.rs`, `src/ast.rs`
- Semantic checks: `src/resolver.rs`, `src/typecheck.rs`, `src/effects.rs`, `src/contracts.rs`
- Backend/runtime lowering: `src/codegen/`
- Package/workspace flows: `src/package_loader.rs`, `src/package_workflow.rs`, `src/package_registry.rs`

2. Implement and keep docs synchronized
- Update relevant files under `docs/reference/` for language behavior.
- Update `docs/spec.md` when externally visible guarantees change.

3. Add or update diagnostics when needed
- Register new diagnostic code in `diagnostic registry`.
- Update `docs/diagnostic-codes.md`.
- Verify `aic explain <CODE>` coverage.

4. Run targeted tests first
- Run the smallest suite that directly exercises the changed subsystem.

5. Run full validation gate
- `make ci`

6. Validate example behavior for language/runtime changes
- `make examples-check`
- `make examples-run`
- `make examples-leak-check`
- `make examples-asan-check`
- `make examples-tsan-check`
- `make memory-fuzz`
- `make memory-soak`
- `make memory-speed`
- `make memory-counts` (after a change that is right: `make memory-counts-update`)
- `make agent-tasks-check`
- `make solver-check`

`make examples-check` runs `aic check` on every `*.aic` file under `examples/`
(`scripts/ci/examples-check-all.py`). A file must pass, or be listed with the
exact codes it reports in `scripts/ci/example-check-failures.txt` (diagnostic
demonstrations, `aic test` files, tool inputs). A new example that fails on
purpose needs an entry with a reason; an entry whose file now passes, reports
other codes, or no longer exists fails the gate.

`make examples-check` and `make examples-run` run up to 8 checks at the same
time, all with one copy of the compiler. `AIC_GATE_JOBS` sets another number,
also for the memory gates. In `scripts/ci/examples.sh`, `expect_...` starts a
check with `in_parallel`, and `finish_jobs` waits for all of them and prints
what failed. An example must not write a file, or listen on a port, that
another example uses.

`make solver-check` runs the tests of `aic check --solver` that need the program
`z3` in the version that `src/contracts/solver/z3.rs` names. Without it, the last
line of the output (and of `make ci`) says `NOT RUN`. The Linux workflow installs
`z3` and sets `AIC_REQUIRE_Z3=1`, which makes a missing `z3` an error.

`make memory-speed` ends with `PASSED`, `FAILED`, `SKIPPED` or `UNMEASURED` and
the reason. The last two mean that your machine has no baseline or cannot count,
and are no error. The Linux workflows set `AIC_REQUIRE_SPEED_VERDICT=1`, which
makes them one. See [Speed gate](verification-quality/memory-gates.md#speed-gate).

`make program-speed` measures ten whole programs in the same way and shows how
many times more than Rust they need. Run it before and after a change of the
generated code or of the runtime. `nightly-speed.yml` runs it, `make ci` does
not. See [Speed of whole programs](verification-quality/program-speed.md).

`make examples-leak-check` (`scripts/ci/leak-gate.py`) runs every example that
has a `main` function with `aic run --check-leaks`. It fails when a program
leaks, releases a block twice or uses a freed block. A new example must close
the resource handles it opens. An example that panics in `main` on purpose is
checked too, and needs an entry in `PANICKING` (`scripts/ci/example_programs.py`)
for the sanitizer gates. An example that cannot run to its end for another
reason needs an entry in `NOT_FINISHING`, with the reason. `LEAK_ALLOWLIST` is
only for leaks that a tracked issue covers.
The gate also runs each program without `--check-leaks`, and in a build that
counts every copy, and compares the output. A program that prints something
else in every run, such as the time, needs an entry in `NOT_COMPARED`, with the
reason.

`make examples-asan-check` and `make examples-tsan-check`
(`scripts/ci/sanitizer-gate.py`) run the examples with AddressSanitizer, and
those that use threads with ThreadSanitizer. `make memory-fuzz` runs random
programs that move, share, borrow and change values, some of them with panics. See
[Memory gates](verification-quality/memory-gates.md) for what each gate finds
and how to work with a failure.

These gates are safe to run at the same time from several checkouts or
worktrees. `scripts/ci/examples.sh` and the Makefile targets keep every
scratch file in a per-run `mktemp -d` directory (under `$TMPDIR`, else `/tmp`)
and remove it on exit, so one run never reads another run's output. New CI
scripts and Makefile targets must follow the same rule: never write to a fixed
`/tmp/...` path.

## Open Language Issue Workflow

For open language issues `#128`, `#130`, `#136`, `#137`, `#138`, `#139`, use:

- `docs/reference/open-issue-contracts.md`

Required workflow for those issue IDs:

1. Confirm the exact `Current behavior` and `Target behavior` contract section before coding.
2. Implement syntax/typing/borrow/effect behavior only within the issue scope.
3. Add tests using the issue's `Minimal test matrix template`, including negative diagnostics.
4. Keep docs synchronized: update the relevant `docs/reference/*.md` pages and this contract file when scope changes.
5. Run quality gates:
- `make docs-check`
- targeted subsystem tests
- `make ci` before final completion

## Test Infrastructure Guide

### Canonical Cargo Test Command Style (Wave 5D, `#333`)

- Canonical targeted test command: `cargo test --locked --test <target> ...`
- Canonical exact filter form: `cargo test --locked --test <target> -- --exact <case_name>`
- Canonical ignored filter form: `cargo test --locked --test <target> -- --ignored`
- Command-style guard command: `make test-command-style-guard` (runs `python3 scripts/ci/test_command_style_guard.py`).
- Anti-pattern: unanchored name-filter invocations that omit `--test <target>`.

Wave 5D examples:

- `examples/data/wave5_numeric_end_to_end.aic`
- `examples/data/wave5_migration_buffer_u32.aic`

### Unit and golden

- Library/unit tests:
  - `cargo test --locked --lib`
  - `cargo test --locked --test unit_tests`
- Parser/formatter golden tests:
  - `cargo test --locked --test golden_tests`

### Execution and CLI/LSP integration

- LLVM execution tests:
  - `make test-exec`
  - Direct cargo equivalent: `cargo test --locked --test execution_tests`. Tests run in parallel with the libtest default thread count and need no `RUST_MIN_STACK`: the test helpers compile on a thread with the CLI's 64 MiB stack. `make test-exec EXEC_TEST_THREADS=1` runs them one at a time.
  - `make test-exec-levels` runs the tests of this file twice, with programs at `-O0` and at `-O1`. `EXEC_TEST_LEVELS=1` names other levels.
- Tests of std modules and of single commands:
  - `make test-std-and-cli`
- CLI/LSP and harness integration:
  - `cargo test --locked --test e7_cli_tests`
  - `cargo test --locked --test lsp_smoke_tests`
  - `cargo test --locked --test agent_protocol_tests`
  - `cargo test --locked --test agent_recipe_tests`

### Verification quality gates (E8)

- Conformance:
  - `cargo test --locked --test e8_conformance_tests`
- Fuzz regression and stress:
  - `cargo test --locked --test e8_fuzz_tests`
  - `cargo test --locked --test e8_fuzz_tests -- --ignored`
- Differential roundtrip:
  - `cargo test --locked --test e8_differential_tests`
- Execution matrix:
  - `cargo test --locked --test e8_matrix_tests`
- Performance gate:
  - `cargo test --locked --test e8_perf_tests`

### Release and security operations (E9)

- `cargo test --locked --test e9_release_ops_tests`

### Fixture harness

Run categorized `.aic` fixtures (`run-pass`, `compile-fail`, `golden`):

```bash
cargo run --quiet --bin aic -- test examples/e7/harness --mode all
cargo run --quiet --bin aic -- test examples/e7/harness --mode compile-fail --json
cargo run --quiet --bin aic -- test examples/e7/harness --mode golden --update-golden
cargo run --quiet --bin aic -- test examples/e7/harness --mode golden --check-golden
```

Golden workflow examples are documented in `docs/examples/test-golden-workflow.md`.

## Docs and Static Validation

- `make docs-check` validates required docs presence and schema JSON shape, compiles every `aic` code block in the repository's Markdown files (`cargo test --locked --test doc_code_blocks_tests`), and checks `docs/grammar.ebnf` against the parser (`cargo test --locked --test grammar_conformance_tests`). Update the grammar in the same change as any parser change. It also checks the links of the first pages, such as `README.md` (`cargo test --locked --test doc_links_tests`): a link to a file needs a file that git tracks, and the part after `#` needs a heading.
- A change that breaks older programs gets a line in [CHANGELOG.md](../CHANGELOG.md), and one in the table of [std compatibility](std-compatibility.md#migration-notes) when it is a change of `std`.
- For touched docs, run a marker scan to ensure no unfinished notes remain.

### Code blocks in docs

Every fenced code block whose info string starts with `aic` in a Markdown file that git tracks is compiled by `tests/doc_code_blocks_tests.rs`, which `make ci` runs. Untracked Markdown files are not checked; a new doc is checked once it is staged (`git add`). The rest of the info string says what the block is:

| Info string | Use it for | What the test does |
|---|---|---|
| `aic` | A whole program or module (imports, items, optionally `fn main`). | `aic check` must report no error, and `aic build --artifact obj --all-functions` must succeed. |
| `aic fragment` | Code that is not a whole program: API signature listings, statements without a function, one file of a multi-file layout. | Skips the block on purpose. |
| `aic error=E1234` | A deliberately wrong example. List every code it shows, comma-separated (`error=E1202,E1230`). | `aic check` must fail and report each listed code. |

Any other word after `aic` fails the test, so a misspelled marker cannot skip a block. Prefer a whole program over `fragment`: wrap statements in a function so the example stays checked. Code in other languages (`text`, `bash`, `json`, `ebnf`) is not compiled.

Run the test for some files only with `AIC_DOC_TEST_FILTER=<path substring>`, for example `AIC_DOC_TEST_FILTER=docs/reference cargo test --locked --test doc_code_blocks_tests`.

## Common Change Playbooks

### Adding syntax or expression features

- Update lexer/parser/AST/IR lowering/formatter.
- Add unit + golden + execution coverage.
- Refresh `docs/reference/syntax.md` and impacted reference pages.

### Adding type/effect/contracts rules

- Update semantic pass (`typecheck.rs`, `effects.rs`, `contracts.rs`).
- Add deterministic diagnostics with registered codes.
- Add compile-fail and positive tests.

### Adding std/runtime APIs

- Update std surface in `std/*.aic` and backend lowering in `src/codegen/`.
- Validate with execution tests and examples.
- Keep compatibility/deprecation policies coherent (`aic std-compat --check`).

## Continuous Integration Policy

- `.github/workflows/ci.yml` must be green on `main` for Linux and macOS. The jobs for Windows run only when somebody starts the workflow by hand with the option `windows`, because Windows is [not supported](release/lts-policy.md#supported-systems) at the moment. Treat a red `main` as a release blocker and fix it before merging unrelated work.
- Every job in `ci.yml` (Quality, Linux Full Validation, Linux Memory Gates, Execution Matrix, Cross Platform Build, Self-Host Bootstrap, VS Code Extension Build) is expected to be a required status check for `main`.
- `packages.yml` builds the newest version of each package in `scripts/ci/packages.txt` with the new compiler, each night and before a release. Its last line names the packages that a change of the compiler breaks. `make packages-check` does the same on your computer. `make ci` does not, because it needs the network.
- Run CI on a branch before merging with `gh workflow run ci.yml --ref <branch>`, or open a pull request against `main`.
- Scheduled workflows (`nightly-fuzz.yml`, `nightly-speed.yml`, `packages.yml`, `security.yml`, `repeat-lost-jobs.yml`) are disabled by GitHub after 60 days without repository activity. Re-enable them with `gh workflow enable <file>` and confirm the next scheduled run passes.

### When `main` is red

A pull request needs one check, `CI Status Summary`. It is green only when each job that it waits for passed. When it is red, open it: the page of the run and the error lines say for each job which of these cases it is.

| The check says | What it means | What to do |
|---|---|---|
| Failed | A test or a tool failed. | Look for the same failure in the newest run of `main`. If it is there, it is not from your change: say so in the pull request, and a maintainer corrects `main` first. If it is not there, it is from your change. |
| Not tested, because the job never started | GitHub had no free machine. No test failed. | Nothing. `repeat-lost-jobs.yml` starts these jobs again when nothing else failed, until the run has started 5 times. After that, a maintainer runs `gh run rerun <run> --failed`. |
| Stopped before the end | Somebody or a time limit stopped the job. | For a pull request, a newer push does this, and only the newest run counts. |

A push to `main` never stops a run of `main`. While a run is going on, one push waits, and a newer push replaces it. So on a day with many pushes, not each commit gets its own run, but the newest one always does, and its run tests the commits between too. The reason is the time: a run needs about 35 minutes and several macOS machines, and GitHub gives only a few of them to one account at the same time. To test one commit in between, use `gh workflow run ci.yml --ref <branch>` with a branch on this commit.

A release is stricter. `release.yml` publishes only when each of its jobs passed, and no workflow starts the jobs of a release again. See [Make A Release](release/matrix.md#make-a-release).

### Windows runtime notes

- The Windows compatibility shim (pthread, clock, socket and `sys/stat.h` macros) lives near the top of `src/codegen/runtime/part01.c` under `#ifdef _WIN32`. It must stay outside the POSIX `#else` branch of the platform include block; `runtime_windows_shim_is_active_only_under_win32` in `src/codegen/tests.rs` enforces this.
- The `aic` CLI runs on a dedicated thread with a 64 MiB stack (`src/main.rs`) because the default 1 MiB Windows main-thread stack is too small for the compiler.
- The runtime uses fixed-width `int64_t`/`uint64_t` for AICore `Int` values, never `long`: Windows is LLP64, so `long` is 32-bit there while LLVM declares runtime functions with `i64`.
- Generated programs put stdout/stderr in binary mode on Windows so program output is byte-identical (`\n`, not `\r\n`) across platforms.
- `std.proc` `run_with` passes environment overrides through the `CreateProcessA` environment block, so `%NAME%` expansion inside the command sees them.

## Final Pre-Submission Checklist

- `make ci` passes.
- Targeted subsystem tests pass.
- Example validation run (when applicable).
- Docs/spec/reference updated for behavior changes.
- Touched content is production-ready and free of unfinished notes.
