# Contributing

*For contributors to the compiler.*

See also: [Architecture](./architecture.md), [Spec](./spec.md), [Reference Manual](./reference/syntax.md)

This is the detailed guide. [CONTRIBUTING.md](../CONTRIBUTING.md) is the short way from an idea to a pull request, and says which changes are welcome now. The first part is for everybody: build, change, test, pull request. The part [For Maintainers](#for-maintainers) has the full gate and the rules for `main`.

## Set Up

[Local machine setup](./local-machine-setup.md#1-prerequisites) has the commands to install Rust, `clang`, `make`, `python3` and OpenSSL. Without OpenSSL and `pkg-config`, the TLS tests are left out, and the examples with TLS do not build. Then build the compiler:

```bash
cargo build
cargo run -- run examples/core/core_language_tour.liy
```

### Time, Memory And Disk Space

Measured in a fresh clone on a Mac with Apple silicon, with two build jobs (`CARGO_BUILD_JOBS=2`) and other work on the machine:

| Step | Time | Memory at most | `target/` after it |
|---|---|---|---|
| `cargo build`, first time | 4 min 15 s | 3.8 GB | 2.6 GB |
| `cargo build` after one changed line in `src/typecheck.rs` | 28 s | 2 GB | – |
| `cargo test --locked --test std_doc_examples_tests`, first time | 3 min 19 s | 7.2 GB | 4.9 GB |
| The same test again | 5 s | – | – |
| `make ci-fast` | 4 to 5 min | – | 6.3 GB |
| `make ci`, in a folder with an older build | about 30 min | – | at least 9.4 GB |

The first build of all tests, which `make ci` needs, takes 15 minutes with one build job. More build jobs need less time and more memory. On a computer with 8 GB, use `CARGO_BUILD_JOBS=1`; one job still needs up to 6 GB.

## Make A Change

- Deliver the whole behavior of the change, and no incomplete or fake success path.
- Add only language features. What a package can do belongs in a package; see [the capability boundary](./prod-readiness/service-and-p2p-capability-boundary.md#the-rule).
- Add tests for the result and for the failure.
- When the behavior changes, change the page in `docs/reference/`, and `docs/spec.md` for a guarantee that users see.
- The same input gives the same output: format, order of diagnostics, contracts.
- A new file in `tests/` needs no entry in the Makefile: `make test-std-and-cli` runs each file that no other target names.
- A new Rust file in `src/` needs an entry in the [ledger of the port](./selfhost/port-plan.md#the-ledger). `make port-ledger-check` names each file without one, and the command that adds it. A file that is gone leaves with `python3 scripts/port/ledger.py prune`.

[Architecture](./architecture.md) names the files for each kind of change. In short:

| Part | Files |
|---|---|
| Grammar and parser | `src/lexer.rs`, `src/parser.rs`, `src/ast.rs` |
| Checks | `src/resolver.rs`, `src/typecheck.rs`, `src/effects.rs`, `src/contracts.rs` |
| Backend and runtime | `src/codegen/` |
| Packages and workspaces | `src/package_loader.rs`, `src/package_workflow.rs`, `src/package_registry.rs` |

### Standard library

- The functions are in `std/*.liy`, and the parts that need the runtime in `src/codegen/`.
- Write an example into the comment of a new function, as a `liyana` block under `## Example`. In the finished modules it runs as a test: `cargo test --locked --test std_doc_examples_tests`. This is the easiest test for a function of `std`. In other modules, add a test file or an example. [Comments in std](std-api/index.md#comments-in-std) has the rules, and `make std-doc-check` finds a function without a comment.
- Do not run `liyana fmt` on a file of `std/`. 26 of the 32 files do not have its format, so a small change would become a large difference. Format only the lines that you change, by hand.
- `liyana std-compat --check` finds a change that breaks older programs.

### Syntax and expressions

- Change the lexer, parser, AST, IR and formatter together, and `docs/grammar.ebnf` in the same change.
- Add a unit test, a golden test and an execution test.
- Bring `docs/reference/syntax.md` and the pages of the feature up to date.

### Types, effects and contracts

- Change the pass: `typecheck.rs`, `effects.rs` or `contracts.rs`.
- Add tests for programs that compile, and for those that must not.

### Diagnostics

- Add a new code to the list in `src/diagnostic_codes.rs`, and a row to `docs/errors/catalog.md`. When two branches add rows, `git merge` keeps both.
- `liyana explain <CODE>` must have a text for it.

### Examples

- `make examples-check` checks each source file under `examples/`, with the ending `.liy` or `.aic`. An example that fails on purpose needs a line in `scripts/ci/example-check-failures.txt`, with its codes and the reason.
- An example that runs gets a line with its output in `scripts/ci/example-results.txt`, such as `examples/core/associated_types.liy prints 42`, at its place in alphabetical order. The head of that file has the other kinds of lines. The example must not write a file, or listen on a port, that another example uses. `make examples-run` runs all of them.
- It must close the handles that it opens: `liyana run <file> --check-leaks`.

## Run The Checks

Run the smallest test that covers your change. [tests/README.md](../tests/README.md) lists the test files.

| Who | Runs |
|---|---|
| You, before the pull request | the test files of the part that you changed; `make docs-check` for a page; `make examples-check` for an example |
| You, if you like, for a change in `src/` | `make ci-fast`: format, build, unit tests and golden tests |
| GitHub, for each pull request | everything in `ci.yml` on Linux and macOS |
| The maintainer | `make ci`, and the memory gates for a change of the compiler |

`make init` is optional for a contributor. It installs two git hooks: then each commit runs `make ci-fast`, and each push runs the full `make ci`. `make hooks-uninstall` removes them.

## Docs and Static Validation

- `make docs-check` validates required docs presence and schema JSON shape, compiles every `liyana` code block in the repository's Markdown files (`cargo test --locked --test doc_code_blocks_tests`), and checks `docs/grammar.ebnf` against the parser (`cargo test --locked --test grammar_conformance_tests`). Update the grammar in the same change as any parser change. It also checks the links of the first pages, such as `README.md` (`cargo test --locked --test doc_links_tests`): a link to a file needs a file that git tracks, and the part after `#` needs a heading.

### Code blocks in docs

Every fenced code block whose info string starts with `liyana` in a Markdown file that git tracks is compiled by `tests/doc_code_blocks_tests.rs`, which `make ci` runs. Untracked Markdown files are not checked; a new doc is checked once it is staged (`git add`). The rest of the info string says what the block is:

| Info string | Use it for | What the test does |
|---|---|---|
| `liyana` | A whole program or module (imports, items, optionally `fn main`). | `liyana check` must report no error, and `liyana build --artifact obj --all-functions` must succeed. |
| `liyana fragment` | Code that is not a whole program: API signature listings, statements without a function, one file of a multi-file layout. | Skips the block on purpose. |
| `liyana error=E1234` | A deliberately wrong example. List every code it shows, comma-separated (`error=E1202,E1230`). | `liyana check` must fail and report each listed code. |

Any other word after `liyana` fails the test, so a misspelled marker cannot skip a block. `aic`, the name from before, still works in its place. Prefer a whole program over `fragment`: wrap statements in a function so the example stays checked. Code in other languages (`text`, `bash`, `json`, `ebnf`) is not compiled.

Run the test for some files only with `LIYANA_DOC_TEST_FILTER=<path substring>`, for example `LIYANA_DOC_TEST_FILTER=docs/reference cargo test --locked --test doc_code_blocks_tests`.

## Send A Pull Request

- Push the branch to your fork, and open the pull request against `main`. One topic for each pull request.
- For your first pull request, the checks start after the maintainer allows them.
- One check is required: `CI Status Summary`. It needs all other jobs of `ci.yml`.
- A change that a user sees gets a file in [changes](../changes/README.md) with one line of text. The release puts these files into [CHANGELOG.md](../CHANGELOG.md).
- A change that breaks older programs says there what to do, and gets a line in the table of [std compatibility](std-compatibility.md#migration-notes) when it is a change of `std`.

### When `main` is red

A pull request needs one check, `CI Status Summary`. It is green only when each job that it waits for passed. When it is red, open it: the page of the run and the error lines say for each job which of these cases it is.

| The check says | What it means | What to do |
|---|---|---|
| Failed | A test or a tool failed. | Look for the same failure in the newest run of `main`. If it is there, it is not from your change: say so in the pull request, and a maintainer corrects `main` first. If it is not there, it is from your change. |
| Not tested, because the job never started | GitHub had no free machine. No test failed. | Nothing. `repeat-lost-jobs.yml` starts these jobs again when nothing else failed, until the run has started 5 times. After that, a maintainer runs `gh run rerun <run> --failed`. |
| Stopped before the end | Somebody or a time limit stopped the job. | For a pull request, a newer push does this, and only the newest run counts. |

A push to `main` never stops a run of `main`. While a run is going on, one push waits, and a newer push replaces it. So on a day with many pushes, not each commit gets its own run, but the newest one always does, and its run tests the commits between too. The reason is the time: a run needs about 35 minutes and several macOS machines, and GitHub gives only a few of them to one account at the same time. To test one commit in between, use `gh workflow run ci.yml --ref <branch>` with a branch on this commit.

A release is stricter. `release.yml` publishes only when each of its jobs passed, and no workflow starts the jobs of a release again. See [Make A Release](release/matrix.md#make-a-release).

## Tests By Kind

### Canonical Cargo Test Command Style (Wave 5D, `#333`)

- Canonical targeted test command: `cargo test --locked --test <target> ...`
- Canonical exact filter form: `cargo test --locked --test <target> -- --exact <case_name>`
- Canonical ignored filter form: `cargo test --locked --test <target> -- --ignored`
- Command-style guard command: `make test-command-style-guard` (runs `python3 scripts/ci/test_command_style_guard.py`).
- Anti-pattern: unanchored name-filter invocations that omit `--test <target>`.

Wave 5D examples:

- `examples/data/wave5_numeric_end_to_end.liy`
- `examples/data/wave5_migration_buffer_u32.liy`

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
  - `make test-exec-levels` runs the tests of this file twice, with programs at `-O0` and at `-O1`. Without it, they run at the level of a debug build. `EXEC_TEST_LEVELS=1` names other levels.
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

Run categorized `.liy` fixtures (`run-pass`, `compile-fail`, `golden`):

```bash
cargo run --quiet --bin liyana -- test examples/e7/harness --mode all
cargo run --quiet --bin liyana -- test examples/e7/harness --mode compile-fail --json
cargo run --quiet --bin liyana -- test examples/e7/harness --mode golden --update-golden
cargo run --quiet --bin liyana -- test examples/e7/harness --mode golden --check-golden
```

Golden workflow examples are documented in `docs/examples/test-golden-workflow.md`.

## For Maintainers

### The full gate

`make ci` runs everything, also the tools for examples and memory. Each one has a target of its own:

- `make examples-check`, `make examples-run`
- `make examples-leak-check`, `make examples-asan-check`, `make examples-tsan-check`
- `make memory-fuzz`, `make memory-soak`, `make memory-speed`
- `make memory-counts` (after a change that is right: `make memory-counts-update`)
- `make cached-builds`
- `make checks-gate` (after a change that is right: `make checks-update`), `make proofs-check`
- `make agent-tasks-check`, `make agent-pairs-check` (after a change to a pair or its scripts: `make agent-pairs-check-nightly`)
- `make solver-check`
- `make debugger-check`

Before a release or a change of the compiler goes to `main`: `make ci` passes, the tests of the changed part pass, the pages are up to date, and no unfinished note is left in the changed files.

`make examples-check` runs `liyana check` on every `*.liy` file under `examples/`
(`scripts/ci/examples-check-all.py`). A file must pass, or be listed with the
exact codes it reports in `scripts/ci/example-check-failures.txt` (diagnostic
demonstrations, `liyana test` files, tool inputs). A new example that fails on
purpose needs an entry with a reason; an entry whose file now passes, reports
other codes, or no longer exists fails the gate.

`make examples-check` and `make examples-run` run up to 8 checks at the same
time, all with one copy of the compiler. `LIYANA_GATE_JOBS` sets another number,
also for the memory gates. `scripts/ci/examples.sh` starts a check for each line
of `scripts/ci/example-results.txt`, and `finish_jobs` waits for all of them and
prints what failed. A line in the wrong order, a second line of one kind for one
example, or a path that does not exist fails the gate. A check of several
commands goes into `scripts/ci/examples.sh` itself. An example must not write a
file, or listen on a port, that another example uses.

`make solver-check` runs the tests of `liyana check --solver` that need the program
`z3` in the version that `src/contracts/solver/z3.rs` names. Without it, the last
line of the output (and of `make ci`) says `NOT RUN`. The Linux workflow installs
`z3` and sets `LIYANA_REQUIRE_Z3=1`, which makes a missing `z3` an error.

`make debugger-check` runs the tests that need lldb (macOS) or gdb or lldb (Linux). When
there is none, or when it cannot start a program, the last line says `NOT RUN`. The Linux
workflow installs gdb and sets `LIYANA_REQUIRE_DEBUGGER=1`, which makes this an error. On
macOS, `DevToolsSecurity -enable` allows lldb to start programs without a question.

`make memory-speed` ends with `PASSED`, `FAILED`, `SKIPPED` or `UNMEASURED` and
the reason. The last two mean that your machine has no baseline or cannot count,
and are no error. The Linux workflows set `LIYANA_REQUIRE_SPEED_VERDICT=1`, which
makes them one. See [Speed gate](verification-quality/memory-gates.md#speed-gate).

`make program-speed` measures ten whole programs in the same way and shows how
many times more than Rust they need. Run it before and after a change of the
generated code or of the runtime. `nightly-speed.yml` runs it, `make ci` does
not. See [Speed of whole programs](verification-quality/program-speed.md).

`make examples-leak-check` (`scripts/ci/leak-gate.py`) runs every example that
has a `main` function with `liyana run --check-leaks`. It fails when a program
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

`make proofs-check` looks for a wrong proof. It builds each example, and some random
programs (`scripts/ci/proof-fuzz.py`), with `LIYANA_CHECK_PROOFS=1`. Then a program keeps
all checks, also those that a normal build leaves out, and it knows which of them the
compiler proves. When a proved one fails, the program ends with `Liyana compiler error:
a proof is wrong at FILE:LINE`, and `catch` does not stop this. This is a defect of the
compiler, never of the program. `make proofs-check-nightly` also compares the output of
each example with a normal build, and runs the execution tests and more random
programs. No workflow runs it yet, so start it after a change of the proofs. The variable works for `liyana build`, `liyana
run` and `liyana test`, and only for programs, not for libraries. It has one limit: when a
call of an `async` function breaks a `requires` clause, the message does not say whether
the call was proved. `LIYANA_CHECK_PROOFS=wrong` says that each place is proved. Use it to
test the gate itself: then each check that fails is reported.

`make checks-gate` compares the places that the compiler proves in the examples and in
`std` with `benchmarks/checks/examples.json`. A place that lost its proof is an error. A
new proof is a note; write it to the list with `make checks-update`, and look at the
change before you commit it. `make packages-check` does the same for the packages, with
`benchmarks/checks/packages.json` and `make packages-update`.

These gates are safe to run at the same time from several checkouts or
worktrees. `scripts/ci/examples.sh` and the Makefile targets keep every
scratch file in a per-run `mktemp -d` directory (under `$TMPDIR`, else `/tmp`)
and remove it on exit, so one run never reads another run's output. New CI
scripts and Makefile targets must follow the same rule: never write to a fixed
`/tmp/...` path.

### How changes reach `main`

`main` changes in groups, about once or twice a day, and not with each commit. So a branch from outside stays close to `main` for some days.

1. The maintainer collects finished branches in one branch for integration.
2. `make ci` runs on the whole group there. When a check fails, the branch that broke it is repaired or leaves the group.
3. Only a group that passed goes to `main`, with the same commits that `make ci` checked. Nothing goes to `main` directly, not even a small correction.
4. An open pull request from outside goes first: when it is reviewed and its checks are green, it is merged before the next group. The group is then rebased and checked again.
5. When a pull request from outside has a conflict with work of the maintainer, the maintainer does the rebase. The contributor does not have to.

The work of the maintainer needs no pull request for each commit.

### Rules for `main`

- `.github/workflows/ci.yml` must be green on `main` for Linux and macOS. The jobs for Windows run only when somebody starts the workflow by hand with the option `windows`, because Windows is [not supported](release/lts-policy.md#supported-systems) at the moment. Treat a red `main` as a release blocker and fix it before merging unrelated work.
- The branch rule of `main` requires one check, `CI Status Summary`. A new job in `ci.yml` has to be in its `needs`, or its failure does not count.
- `packages.yml` builds the newest version of each package in `scripts/ci/packages.txt` with the new compiler, each night and before a release. It reports [verified migrations](compatibility-migration-policy.md) separately and names each broken package. `make packages-check` does the same on your computer. `make ci` does not, because it needs the network.
- Run CI on a branch before merging with `gh workflow run ci.yml --ref <branch>`, or open a pull request against `main`.
- Scheduled workflows (`nightly-fuzz.yml`, `nightly-speed.yml`, `packages.yml`, `security.yml`, `repeat-lost-jobs.yml`) are disabled by GitHub after 60 days without repository activity. Re-enable them with `gh workflow enable <file>` and confirm the next scheduled run passes.

### Windows runtime notes

- The Windows compatibility shim (pthread, clock, socket and `sys/stat.h` macros) lives near the top of `src/codegen/runtime/part01.c` under `#ifdef _WIN32`. It must stay outside the POSIX `#else` branch of the platform include block; `runtime_windows_shim_is_active_only_under_win32` in `src/codegen/tests.rs` enforces this.
- The `liyana` CLI runs on a dedicated thread with a 64 MiB stack (`src/main.rs`) because the default 1 MiB Windows main-thread stack is too small for the compiler.
- The runtime uses fixed-width `int64_t`/`uint64_t` for Liyana `Int` values, never `long`: Windows is LLP64, so `long` is 32-bit there while LLVM declares runtime functions with `i64`.
- Generated programs put stdout/stderr in binary mode on Windows so program output is byte-identical (`\n`, not `\r\n`) across platforms.
- `std.proc` `run_with` passes environment overrides through the `CreateProcessA` environment block, so `%NAME%` expansion inside the command sees them.
