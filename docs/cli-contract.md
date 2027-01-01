# CLI Contract (E7)

*For users of Liyana.*

Liyana CLI command/flag behavior is versioned by the contract version emitted by:

```bash
liyana contract --json
```

Current contract version: `1.0`

## The Name Of The Command

The command is `liyana`. The answer of `liyana contract --json` has its name in `command.name`, and the older names that still start it in `command.former_names`. A program that finds no `command` in the answer talks to a version from before the new name: its command is `aic`.

The old name `aic` works until version 1.0. It starts the `liyana` in its own folder with the same arguments, so standard output and the exit code are the same. On standard error it writes one line first:

```text
note: `aic` is now `liyana`; the old name works until version 1.0
```

A program that reads standard error of `aic` as a whole, or that expects it to be empty, sees this line. Start `liyana` instead. When there is no `liyana` next to `aic`, `aic` says so and ends with exit code `3`.

The version of the contract stays `1.0`, because no answer lost a field or changed its meaning. These names stay too: the protocol `aic-compiler-json`, the tool name `aic` in SARIF, and the codes of the diagnostics. [The policy](compatibility-migration-policy.md#the-rename-to-liyana) has the reasons.

Agent JSON protocol negotiation:

```bash
liyana contract --json --accept-version 1.2,1.0
```

`protocol.selected_version` gives the newest version both sides support. Request that version with `--protocol <version>`. Existing commands default to `1.0`. New session operations select `1.2` as [described below](#liyana-session-output-modes). `schemas.<phase>.newer_versions` lists the schemas for later versions. A phase without this field supports only `1.0`. An unsupported version is a usage error (exit status `2`).

Published parse/check/build/fix/testgen/session/patch/validate/suggest/context/query/symbols schemas:

- `docs/agent-tooling/schemas/parse-response.schema.json`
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
- `docs/agent-tooling/schemas/session-response.schema.json`, `docs/agent-tooling/schemas/session-response-1.2.schema.json` and `docs/agent-tooling/schemas/session-plan-1.2.schema.json`
- `docs/agent-tooling/schemas/patch-response.schema.json`, and `docs/agent-tooling/schemas/patch-response-1.1.schema.json` with `--protocol 1.1`
- `docs/agent-tooling/schemas/validate-call-response.schema.json`
- `docs/agent-tooling/schemas/validate-type-response.schema.json`
- `docs/agent-tooling/schemas/suggest-response.schema.json`
- `docs/agent-tooling/schemas/context-response.schema.json`, `docs/agent-tooling/schemas/context-response-1.1.schema.json` with `--protocol 1.1`, and `docs/agent-tooling/schemas/context-response-1.2.schema.json` with `--ownership`
- `docs/agent-tooling/schemas/query-response.schema.json`, and `docs/agent-tooling/schemas/query-response-1.2.schema.json` with `--ownership`
- `docs/agent-tooling/schemas/symbols-response.schema.json`

Published schema of the report of `liyana run --count-memory`:

- `docs/agent-tooling/schemas/memory-counts.schema.json`

Published patch authoring schema:

- `docs/agent-tooling/schemas/patch-request.schema.json`
- `docs/agent-tooling/schemas/patch-request-1.1.schema.json` (with the `receipt` of a preview)

## Canonical schema mapping by live surface

- `liyana check --json` and `liyana diag --json` emit raw diagnostics arrays conforming to `docs/diagnostics.schema.json`.
- `liyana check --report-shares --json` emits an object conforming to `docs/agent-tooling/schemas/check-response.schema.json`, with `shares`.
- `liyana check --show-panics --json` emits an object conforming to the same schema, with `panics`.
- `liyana check --report-ownership --json` emits an object conforming to `docs/agent-tooling/schemas/ownership-report.schema.json`.
- `liyana check --show-checks --json` emits an object conforming to `docs/agent-tooling/schemas/checks-report.schema.json`.
- `liyana check --trust --json` emits an object conforming to `docs/agent-tooling/schemas/trust-report.schema.json`.
- `liyana diff --ownership --json` emits an object conforming to `docs/agent-tooling/schemas/ownership-diff.schema.json`, also when the two reports cannot be compared.
- `liyana diff --behavior --json` emits an object conforming to `docs/agent-tooling/schemas/behavior-diff.schema.json`, also when a version has errors.
- `liyana review --json` emits an object conforming to `docs/agent-tooling/schemas/review.schema.json`, for each verdict.
- `liyana build` is text-only in the CLI contract (no JSON payload surface).
- `liyana daemon` JSON-RPC `result` payload mappings:
  - `parse` -> `docs/agent-tooling/schemas/parse-response.schema.json`
  - `check` -> `docs/agent-tooling/schemas/check-response.schema.json`
  - `build` -> `docs/agent-tooling/schemas/build-response.schema.json`
- Other machine-readable CLI commands map to their corresponding protocol schemas via `liyana contract --json` `surface_schemas[]`.

## How Many Messages `liyana check` Shows

`liyana check` shows at most 20 messages, or as many as `--max-errors <n>` says. This holds for the text, for `--json` and for `--sarif`. When there are more, errors stay before warnings and notes. An error at its own place stays before `E2005` and `E2009` of the functions that call it. The messages come in the order of the files and of the places in them. The standard error has one line more:

```text
check: 20 of 410 messages; `--max-errors 410` shows all
```

The exit code counts all errors.

## Machine Path Policy

Machine-facing filesystem paths (protocol path fields and diagnostic span files) follow one normalization policy:

- absolute path form
- canonical existing-prefix resolution (including symlink resolution for existing filesystem segments)
- `/` as the only path separator in emitted JSON

Session lock symbol file segments stay project-relative by design, but still use `/` separators.

## Search for Sources

A command that gets a folder, or looks through a project, skips the files and folders whose names begin with a point, for example `.git`, `.liyana-cache` and `src/._main.liy`. macOS writes files such as `._main.liy` next to the others on a drive with exFAT and into a tar archive. They have no text.

A file or folder that the command line names is used all the same: `liyana check .notes/try.liy`, `liyana fmt .notes`.

## Exit codes

- `0`: success
- `1`: diagnostic/runtime failure (compile/type/effect/contracts/codegen or harness assertion failure)
- `2`: command-line usage error (argument parsing/conflicting flags)
- `3`: internal/tooling failure (unexpected IO/process/runtime error), and a [`liyana review`](#liyana-review-output-modes) in which a check has no answer

A file or folder that is not there is the diagnostic `E2131` and exit code `1`. No command falls back to the project around it.

`liyana run` returns `1` for every program that does not end with exit code 0, whatever its own exit code or signal was. With `--propagate-exit-code` it returns the exit code of the program:

| What happened | Exit code | Text on the standard error |
|---|---|---|
| The program ended with an exit code, also after a panic (`1`) | the same one | what the program writes |
| A signal ended the program | 128 and the number of the signal, as in a shell: 134 for `SIGABRT`, 139 for `SIGSEGV` on Linux and macOS | `` liyana run: signal 6 ended the program `` |
| The program has an error or could not start | `1`, `2` or `3`, as in the list above | `` liyana run: exit code 1 is from `liyana`, not from the program `` |
| The command line is wrong | `2` | `error:` and `Usage:` |

## Stable commands

- `liyana init`
- `liyana cache` and `liyana cache clear` (text: folder, number of objects and size of [the build cache](#the-build-cache))
- `liyana check`
- `liyana diag`
- `liyana explain` (per-code text from `docs/errors/catalog.md`: cause, wrong and right example or how the code is produced, fix strategy, spec refs; `--json` fields `code`, `known`, `title`, `summary`, `mode`, `wrong_example`, `right_example`, `produced_by`, `remediation`, `spec_refs`, `examples`)
- `liyana fmt [file or folder] [--check]` (a folder means each source below it, without `.liyana`, `.liyana-cache`, `target` and other generated folders; `--check` writes `format check failed: <path>` to stderr for each file that would change and exits `1`; a path that cannot be used gives `cannot format <path>: <reason>` and exit code `2`)
- `liyana ir`
- `liyana impact`
- `liyana suggest-effects`
- `liyana suggest-contracts`
- `liyana validate-call`
- `liyana validate-type`
- `liyana suggest`
- `liyana context`
- `liyana query`
- `liyana symbols`
- `liyana scaffold`
- `liyana synthesize`
- `liyana testgen`
- `liyana checkpoint`
- `liyana session`
- `liyana patch`
- `liyana metrics`
- `liyana coverage`
- `liyana ir-migrate`
- `liyana migrate`
- `liyana lock`
- `liyana pkg` (`publish`, `install`, `search`)
- `liyana build`
- `liyana doc`
- `liyana std-compat`
- `liyana diff`
- `liyana review`
- `liyana lsp`
- `liyana debug` (`dap`)
- `liyana daemon`
- `liyana test`
- `liyana contract`
- `liyana run`

Stable `patch` flags include:

- `--preview` (compute deterministic edit plan without filesystem writes)
- `--apply` (write patched files only when no conflicts are present)
- `--project <path>` (symbol/index resolution root)
- `--protocol <version>` (version of the answer, `1.0` by default; from `1.1` on, a preview gives a receipt, and an apply needs it)
- `--json` (machine-readable patch response)

Stable `context` flags include:

- `--for <target...>` (target selector; supports `function <name>` or `<module>.<name>`; `<Type>::<name>` chooses one of several methods with a name)
- `--depth <N>` (transitive dependency/caller traversal depth)
- `--limit <N>` (truncate ranked `dependencies[]`, `callers[]`, and `related_tests[]` after deterministic ordering)
- `--project <path>` (project root used for symbol index + call graph extraction)
- `--json` (machine-readable context response)

Stable `query` flags include:

- `--project <path>` (project root used for deterministic workspace symbol indexing)
- `--kind <kind>` (`function|struct|enum|variant|trait|impl|module|effect|type|const`)
- `--name <pattern>` (exact or wildcard symbol-name filter)
- `--module <pattern>` (exact or wildcard module-name filter)
- `--effects <effect[,effect...]>` (comma-delimited effect filter; all listed effects must be present; `db` also finds an effect with a path, such as `storage.db`)
- `--has-contract` (matches symbols with any published contract clause)
- `--has-invariant` (struct-contract filter; rejected with non-struct `--kind`)
- `--generic-over <type_param>` (match symbols declaring the named generic parameter)
- `--has-requires` / `--has-ensures` (function-contract filters; rejected with non-function `--kind`)
- `--limit <N>` (deterministic pagination guard; current maximum is `500`)
- `--json` (machine-readable query response envelope)

Stable `symbols` flags include:

- `--project <path>` (project root used for deterministic workspace symbol indexing)
- `--format <format>` (`text|json`)
- `--json` (machine-readable symbols response envelope; equivalent to `--format json`)

In both payloads a function has `parameters[]`: `name`, `mode` (`borrows|takes`), `value` (`unique|data|generic`), optional `only_if_result_kept`, `uses_up`, `changes` and `implementations`, for each parameter that is not plain. The field is missing when the modes are unknown, because the file has errors or no type implements the trait method. See "How to see the mode of a parameter" in `docs/reference/memory.md`.

Symbol indexing skips testgen-owned modules under `generated.testgen.*` so generated attribute-test fixtures do not shadow user-authored source symbols in `liyana query`, `liyana symbols`, `liyana context`, or `liyana testgen` target selection.

Stable `scaffold` flags include:

- `struct <name> --field <NAME:TYPE>... [--with-invariant <expr>]`
- `struct <name> { name: Type, ... }` (inline trailing field list form)
- `enum <name> --variant <NAME[:TYPE]>...`
- `enum <name> { Variant, Payload(Type), ... }` (inline trailing variant list form)
- `fn <name> --param <NAME:TYPE>... --return <TYPE> [--effect <EFFECT>] [--capability <CAP>] [--requires <expr>] [--ensures <expr>]`
- `match <expr> --arm <PATTERN=>BODY>... [--exhaustive]`
- `test --for <target> [--run-pass] [--compile-fail]`
- `--json` (machine-readable scaffold payload with `kind`, `name`, and `content`)

Stable `synthesize` flags include:

- `--from <kind>` (`spec` in the current implementation)
- `--project <path>` (project root used to discover `spec fn` files, dependent types and the function to test)
- `--emit-dir <path>` (also write the artifacts to files below this folder, each one at its `path_hint`)
- `--json` (machine-readable synthesis response)

Stable `testgen` flags include:

- `--strategy <kind>` (`boundary|invariant-violation|exhaustive-match|effect-coverage|property`)
- `--for <target...>` (target selector; supports `function <name>`, `struct <name>`, `enum <name>`; `<Type>::<name>` chooses one of several methods with a name)
- `--project <path>` (project root used for symbol discovery and source loading)
- `--emit-dir <path>` (materialize generated fixtures under the provided root using each artifact `path_hint`)
- `--seed <N>` (deterministic value-synthesis seed)
- `--json` (machine-readable test-generation response)

Stable `checkpoint` flags include:

- `create --project <path>` (capture deterministic workspace snapshot rooted at the resolved project path)
- `list --project <path>` (enumerate stored checkpoints in deterministic id order)
- `restore <checkpoint> --project <path>` (validate snapshot integrity and restore checkpointed files)
- `diff <checkpoint> [--to <checkpoint>] --project <path>` (compare checkpoint to workspace or another checkpoint)
- `--json` (machine-readable checkpoint response envelope)

The `session` command keeps the original `subcommands:create,list,lock,conflicts,merge`
entry in `stable_flags`. To discover all session commands, read every
`subcommands:` entry. A second entry lists `close,plan,apply,recover,activity,handover`.

Stable `session` flags include:

- `--protocol 1.2` to request [extended session results](agent-tooling/sessions.md)
- `lock acquire --strict`, `conflicts --strict` and `merge --strict` to require a complete index
- `conflicts --overlap-only` for exploration and `conflicts --now-ms <N>` for tests
- `create --project <path>` (create a deterministic collaboration session rooted at the resolved project path)
- `create --label <name>` (attach a human-readable label to the session)
- `create --now-ms <N>` (override lease/event clock for deterministic automation/testing)
- `list --project <path>` (enumerate recorded sessions and current lock table)
- `list --now-ms <N>` (mark expired locks deterministically during listing)
- `lock acquire <session> --for <target...>` (claim exclusive symbol ownership for an existing session)
- `lock acquire --lease-ms <N>` (lease duration in milliseconds before another session may reclaim an expired lock)
- `lock acquire --operation-id <id>` (associate the lease with a specific planned operation)
- `lock acquire --project <path>`
- `lock acquire --now-ms <N>`
- `lock release <session> --for <target...> --project <path>`
- `lock release --now-ms <N>`
- `conflicts <plan.json> --project <path>` (machine-readable overlap/ownership analysis for patch-backed session plans)
- `merge <plan.json> --project <path>` (validation-only merge of a patch-backed session plan)
- `merge --offline` (validate merge under offline dependency resolution)
- `merge --now-ms <N>`
- `lock acquire-many <session> --for <selector> --for <selector> [--if-revision <revision>] [--lease-ms <N>]`
- `lock renew <session> --handle <handle> --generation <N> [--lease-ms <N>]`
- `lock release <session> --handle <handle> --generation <N>`
- `close <session>`
- `plan <plan.json> [--impact] [--groups] [--limit <N>] [--if-revision <revision>] [--offline]`
- `apply <plan.json> --receipt <receipt.json> --request-id <id> [--offline]`
- `recover --project <path>`
- `activity [--after <sequence>] [--limit <N>]`
- `handover [plan.json] [--receipt <receipt.json>] [--request-id <id>]`

Stable `lock` flags include:

- `[path]` (a project or a workspace; default: the current folder)
- `--offline` (ask no git repository: take the commits from the old `liyana.lock` and the files from the cache)

`liyana lock` asks the repositories of the [packages from git](package-workflow.md#packages-from-git) for their tags. The commands that load a program get a commit of `liyana.lock` that the cache does not have, and with `--offline` they end with `E2108`. A line on standard error names the package before a fetch. The cache is `packages/git` in `LIYANA_HOME`, or in `~/.liyana`.

Stable `validate-call` flags include:

- `--arg <type>` (repeatable argument type list in call-order)
- `--project <path>` (resolved project root used for symbol tables/import aliases)
- `--offline` (disable dependency/network resolution during fast-path load)

Stable `validate-type` flags include:

- `<type_expr>` (type expression to validate against the current project/import context)
- `--project <path>` (resolved project root used for visible type aliases/structs/enums/traits)
- `--offline` (disable dependency/network resolution during fast-path load)

Stable `suggest` flags include:

- `--partial <text>` (partial symbol text to rank against the workspace symbol index)
- `--project <path>` (resolved project root used for symbol index extraction)
- `--limit <N>` (maximum number of ranked candidates returned)

Stable `run` flags include:

- `--offline`
- `--sandbox` (`none|ci|strict`)
- `--sandbox-config` (JSON policy file path; with this option or `--sandbox`, a policy that denies something refuses a program with C code: `E5041`)
- `--check-leaks` (tracks every heap block; exits non-zero on leaks, double release and use after free)
- `--asan` (compile/run with AddressSanitizer: the generated code and the runtime)
- `--tsan` (compile/run with ThreadSanitizer, which reports data races; not together with `--asan`)
- `--count-memory` (counts allocations, copies and references, and writes a [report](reference/memory-counts.md) to a file; not together with `--check-leaks`, the sanitizers and `--profile`)
- `--count-memory-output <FILE>` (the file for that report; the default is `memory-counts.json`)
- `--system-allocator` (every block of memory comes from [the allocator of the system](reference/memory.md#where-memory-comes-from))

- `--release` and `--opt-level <LEVEL>` or `-O<LEVEL>`, as in `liyana build`; also with `--profile`
- `--propagate-exit-code` (end with the [exit code of the program](#exit-codes))

`run --profile` accepts none of the two sanitizers and no `--system-allocator`. When `liyana run` or `liyana test`
is stopped, by a signal or a time limit, the programs that it started are stopped too (Linux
and macOS).

Temporary folders: `run`, `build`, `test`, `patch`, `session merge` and the daemon write
their temporary files to a folder `aicore-<command>-...` in the system's temporary folder
(`TMPDIR`). The test runners use `.liyana-cache/harness/` when the tests belong to a package.
The command removes its folder when it ends: after success, after an error, and when it is
stopped by Ctrl-C, a signal or a time limit (Linux and macOS). Nothing needs the folder
later. Debug information is in the output of `build` or next to it.

Environment toggles:

- `LIYANA_LEAK_TRACE=1` lists the live blocks and `LIYANA_LEAK_STATS=1` prints allocation count and peak heap use, for `run --check-leaks`.
- `LIYANA_RUN_ASAN=1` enables the same ASan path as `--asan`.
- `LIYANA_COUNT_MEMORY_OUTPUT=<FILE>` is the file for the report of a program from `liyana build --count-memory`. `liyana run` sets it itself.
- `LIYANA_ASAN=1` enables ASan for direct `liyana build`/codegen compile paths, and `LIYANA_TSAN=1` enables ThreadSanitizer there.
- `LIYANA_TEST_KEEP_HARNESS=1` keeps the folders of `#[test]` functions, one for each file with tests, with the generated program `test_case.liy`. They are in `.liyana-cache/harness/liyana-attr-test/` of the package, or in `harness/liyana-attr-test/` of the temporary folder.

Stable `pkg` flags include:

- `--registry` (alias or path)
- `--registry-config` (JSON registry settings file)
- `--token` (auth token for private registries)

Stable `build` flags include:

- `-o <FILE>`, `--output <FILE>` (the [file that the build writes](#the-output-of-a-build); a folder is `E5042`)
- `--artifact` (`exe|obj|lib`; the default `exe` needs a `main` in the entry file, else `E5039`; `exe` and `lib` need OpenSSL and `pkg-config` when the program opens TLS connections, else `E5040`)
- `--compiler-mode <mode>` (`reference`, the Rust compiler, is the only one, see below)
- `--debug-info`
- `--all-functions` (translates also the functions that nothing calls, and reports the `E5xxx` errors in them; without it a program has [only the code that it needs](llvm-backend.md#only-the-code-that-a-program-needs-speed-t1))
- `--release` (defaults optimization level to `O2`)
- `--opt-level <LEVEL>` (`0|1|2|3` or `O0|O1|O2|O3`; without it and `--release`, [`liyana` chooses `-O1` or `-O0`](llvm-backend.md#optimization-levels-perf-t1))
- `-O<LEVEL>` shorthand (for example `-O2`)
- `--verify-hash <sha256>`
- `--manifest <path>` (writes a [manifest of the build](#files-that-liyana-build-and-liyana-test-write); without it there is none)
- `--count-memory` (the program [counts its memory operations](reference/memory-counts.md) and writes a report when it runs; for `exe` and `lib` of one program, not for a workspace, `wasm32` or Windows)
- `--system-allocator` (every block of memory comes from [the allocator of the system](reference/memory.md#where-memory-comes-from), for tools that look at each block)

`liyana build` prints the warnings of the program to the standard error, and `built <path>` to the standard output. `liyana run` prints no warnings, because the standard error belongs to the program: use `liyana check` for them.

`--compiler-mode reference` names the Rust compiler, which builds every program, also without the option. `fallback` is an older name for it. The environment variable `LIYANA_COMPILER_MODE` has the same values, and the option wins. For each other value the exit code is `2`. For a mode that was removed, such as `selfhost`, the error names [the record](selfhost/port-decision.md).

Stable `debug` flags include:

- `dap --adapter <path>` (override debug adapter backend; defaults to `lldb-dap`/`lldb-vscode` lookup)

Stable `test` flags include:

- `--mode` (`all|run-pass|compile-fail|golden`)
- `--filter <pattern>`
- `--seed <N>`
- `--replay <id-or-artifact>`
- `--json`
- `--output-dir <DIR>`
- `--update-golden`
- `--check-golden`
- `--timeout <SECONDS>` (default 60, 0 for no limit)
- `--jobs <N>` (how many programs to compile or run at the same time; default: the number of cores)
- `--release` and `--opt-level <LEVEL>` or `-O<LEVEL>`, as in `liyana build`

The report names the level of the test programs: `level=O1` in the text and `"opt_level": "O1"` in the JSON. Without an option it is `debug`: then `liyana` chooses the level of each program [by its size](llvm-backend.md#optimization-levels-perf-t1). A replay file has it too, so `--replay` runs the tests at the same level. `--release` or `-O` next to `--replay` chooses another one. The values of a property test do not depend on the level. `liyana run` and `liyana test` keep no program for a later run, so a result is always from the level of the command.

The report has warnings about contracts and tests that say nothing (`E4018`, `E4019`, `E4020`): after the cases in the text, and in `warnings` in the JSON, with the fields of a diagnostic of `liyana check --json`. They do not change the exit code. See [Tests that check nothing](std-api/testing.md#tests-that-check-nothing). A test that returns an `Err` fails.

Test programs:

- `liyana test` compiles one program for the `#[test]` functions of a file, and one for its `#[property]`
  functions. It starts the program one time for each test. So a panic, a time limit, a mock, `exit` or a
  changed environment variable affects one test only.
- Before it compiles a program, `liyana test` checks the file with the rules of `liyana check`. The `details`
  of a test that fails with an error of the compiler have the code, the message, the place in the file and
  the help, as `liyana check` prints them.
- A test with an error of the compiler fails with it, and the other tests of the file run. A test that
  calls it fails too. An error outside of the tests is the result of each test in the file. An error in a
  test of an imported module is the result of that test only.

Tests in the other commands, for the functions with `#[test]` or `#[property]` in all modules:

- `liyana check` checks them with what `liyana test` gives them: the effects `io` and `panic`, the capability
  `io`, and the plain `assert`, `assert_eq` and `assert_ne` when the file neither has nor imports a
  function with that name. A test needs no `-> ()`; `liyana fmt` writes it.
- `liyana build` and `liyana run`, also with `--profile`, and a `build` of the daemon leave them out. So a
  program can have tests in the file with `main`, and an error in a test is only for `liyana check` and
  `liyana test`. An error of the syntax is for every command.
- A test that another function of the program names, for example `main`, is a function like the others:
  each command takes it as it is written, without the plain assertions.

Time limit:

- `--timeout` is the most time for one run of a test program. The time of the compiler does not count.
  A property test runs its program once for each set of values, and each run has the limit.
- A test that takes longer is stopped and fails, also one with `#[should_panic]`. `details` says
  `the test did not end within 60s and was stopped`. For a property test it has the values too; the
  runner does not look for smaller ones. For a fixture it shows the start of the standard error, and
  of the standard output as far as the program has sent it. The text of attribute and property tests
  stays inside of the program (`LIYANA_TEST_IO_CAPTURE`), so it is lost.
- A test that writes more than 64 MiB to one of its outputs is stopped and fails too, also one with
  `#[should_panic]`. `details` says `the test wrote more than 64 MiB and was stopped` and shows the
  start of the text for all kinds of tests. Text that a test takes out with `mock_writer_take` does
  not count any more.
- A process that the test started and did not wait for goes on. When it keeps the output of the test open,
  the runner waits for it until the limit; the result is the one of the test.

Replay contract:

- Failed `liyana test --json` runs include a `replay` object:
  - `replay_id`
  - `artifact_path`
  - `seed`
  - `time_ms`
  - `mock_no_real_io`
  - `mock_io_capture`
  - `trace_id` (optional)
  - `generated_at_ms`
- Replay artifacts are written to `replay/<replay_id>.json` in the [folder of the results](#files-that-liyana-build-and-liyana-test-write). The 20 newest stay.
- `liyana test --replay <id-or-artifact>` re-runs with captured deterministic context. The path in the artifact starts at the root of the project, so an artifact from CI works on another machine. Run it in the same project, and with the same `--output-dir` when you give an id. When the tests of the artifact are not there any more, for example because their file has another name now, the replay is an error and not a run without a failure.
- The values of a property test depend on the seed, the path of the file in its project and the name of the test. They do not depend on the machine, on the way the path is written, or on the ending: a file that gets the ending `.liy` keeps its values.

Assertion contract:

- Each case in `liyana test --json` has `category`, `file`, `passed` and `details`.
- A failed attribute or property test whose output holds a `std.testing`
  report also has an `assertion` object: `assertion` (`assert`, `assert_eq`,
  `assert_ne` or `fail`) and, when present in the report, `left`, `right` and
  `message`. Passed cases and other failures have no `assertion` field.
- A test file that imports `std.testing` runs its assertions from that module;
  other test files keep the runner's built-in `assert` / `assert_eq` /
  `assert_ne` helpers. See `docs/std-api/testing.md`.

### Allocations of a test

A test with [`#[allocation_limit(N)]`](reference/memory.md#allocation_limit) has an `allocations` object in `liyana test --json`, also when it passed:

```json
{"limit_bytes": 80, "requested_bytes": 224, "complete": true, "places": [{"file": "squares_test.liy", "line": 7, "column": 15, "function": "squares", "bytes": 224}]}
```

- `places` has at most three places, those with the most bytes first.
- `complete` is `false` when other threads still ran at the end of the test. `requested_bytes` has what was counted until then.
- The object is missing for a test without a limit, and when the test ended without a report: it did not compile, ran too long or crashed.

Workspace note:

- `liyana build <workspace-root>` keeps existing workspace artifact behavior.
- `--verify-hash` and `--manifest` are rejected for workspace-mode builds; invoke `liyana build` on a specific member entry path for hermetic manifest output.

## `liyana impact` JSON output

Usage:

```bash
liyana impact <function> [input]
```

Output keys:

- `function`
- `direct_callers`
- `transitive_callers`
- `affected_tests`
- `affected_contracts`
- `callers_complete`: `false` when some callers cannot be found
- `unknown_callers`: one sentence for each reason why callers can be missing
- `blast_radius` (`small|medium|large|unknown`)

`<function>` is a function (`area`), a method (`Sq::area`) or one of these after its module
(`app.math.area`, `app.shapes.Sq::area`). A name that several modules declare is an error that lists
the full names, except `main`, which is the one of the input.

The report covers the input, its imports and all other sources of the package, so also test
files. Names carry their module; a function in a file without a `module` line is `path::name`, as in
`liyana test`. Calls in closures, contracts and struct invariants count, and so do implicit calls such as
`==` for a type with `Eq`. A call through a trait counts for every implementation.

`blast_radius` is `unknown` instead of `small` or `medium` when `callers_complete` is `false`.
`affected_tests` can be empty; when callers are present, this indicates an untested impact zone.

## `liyana suggest-effects` JSON output

Usage:

```bash
liyana suggest-effects <input>
```

Per-suggestion fields (deterministic ordering by function name, only functions of the package and not
of `std` or a dependency):

- `function`
- `module` (missing in a file without a `module` line)
- `current_effects`
- `required_effects`
- `missing_effects`
- `current_capabilities`
- `required_capabilities`
- `missing_capabilities`
- `missing_imports` (modules that declare a missing effect and that the file does not import; missing when there are none)
- `reason` (effect-to-call-chain mapping, for example `"io": "top -> middle -> leaf"`)
- `capability_reason` (capability-to-call-chain mapping, for example `"io": "top -> middle -> leaf"`)

A call chain ends with the place that has the effect. That can be a function value (`"E": "apply -> f"`)
or a `drop` method that runs at the end of a value (`"io": "quiet -> Lease::drop"`).

`required_capabilities` has less than `required_effects` when a function works on values it gets, see
[Capabilities](reference/effects.md#capabilities). `panic`, `diverge` and an
[effect variable](reference/effects.md#effects-in-function-types) such as `E` are no capabilities, so only the
effect fields name them. A
[declared effect](reference/effects.md#declared-effects) has the name that is right in the file of the
function: `db`, or `storage.db` when the file sees two effects `db`.

Exit behavior:

- returns `0` when no diagnostics errors exist for the input
- returns `1` when diagnostics include errors (including missing effect/capability declarations)

## `liyana suggest-contracts` output modes

Usage:

```bash
liyana suggest-contracts <input>
liyana suggest-contracts <input> --json
```

JSON payload:

- `suggestions[]` (deterministic ordering by function name, only functions of the package with at least
  one suggestion)
- `function` (`Type::method` for a method)
- `module` (missing in a file without a `module` line)
- `suggested_requires[]`
  - `expr`
  - `confidence`
  - `reason`
- `suggested_ensures[]`
  - `expr`
  - `confidence`
  - `reason`

Contract inference scope:

- a precondition is a condition that the function itself refuses arguments without. It comes from an `if`
  whose one branch always panics or returns `Err` or `None`, and from `assert(..)` of `std.testing`. For
  `if depth > 200 { return Err("too deep"); }` the clause is `depth <= 200`
- an `if` that selects one of two results suggests nothing, and neither does the condition of a loop or of a
  `match` guard. A check after an earlier `return` with a result suggests nothing too: the function has a
  result for some of those arguments
- so a function with the suggested clauses still accepts each argument for which it had a result other than
  `Err` or `None`
- the confidence is `0.95` for an assertion, `0.85` for a panic, and `0.45` for `Err` or `None`, because such
  a function can report a bad argument itself. A clause with `||` has 0.6 times this value
- postcondition suggestions come from deterministic return expression patterns where feasible
- the program has no errors with all the suggested clauses. For example, no clause calls a function with
  effects (`E2002`)
- a clause is about the arguments of the call: there is none with a name that the body declares again or
  assigns, and none that passes `&mut self` or a `RefMut` to a function
- a program with errors gets no suggestions. The text mode says so, and the exit code is `1`
- a suggestion is a guess from the code, not a proof. `result == x` is false when `x` is a `Float` with the
  value NaN
- confidence scores are bounded in `[0.0, 1.0]`

Text mode:

- default mode (without `--json`) is human-readable and grouped by function

## `liyana validate-call` JSON output

Usage:

```bash
liyana validate-call math.add --arg Int --arg Int --project examples/e7/api_conformance
```

JSON payload:

- `schema_version`
- `command` (`validate-call`)
- `ok`
- `fast_path`
- `project_root`
- `target`
- `arg_types[]`
- optional `resolved`
  - `qualified_name`
  - `name`
  - optional `module`
  - `signature`
  - `location` (`file`, `line`, `column`, `span_start`, `span_end`)
  - `arity`
  - `is_async`
  - `is_unsafe`
  - `is_extern`
  - optional `extern_abi`
  - optional `effects[]`, `capabilities[]`, `generics[]`, `generic_bindings`, `requires`, `ensures`
- optional `suggestions[]`
  - `qualified_name`
  - `kind`
  - `match_kind`
  - `distance`
  - `score`
- `diagnostics[]`

Behavior:

- validates callable existence against the resolver/typechecker fast-path without codegen
- normalizes single-segment module aliases (for example `math.add`) through the current entry-module import table
- performance budget is front-end only: parse, resolve, and signature/type compatibility checks; no codegen, execution, artifact writes, or daemon state mutation
- returns `1` on unknown callables, arity mismatch, or argument type mismatch

## `liyana validate-type` JSON output

Usage:

```bash
liyana validate-type 'Result[User, AppError]' --project examples/e7/api_conformance
```

JSON payload:

- `schema_version`
- `command` (`validate-type`)
- `ok`
- `fast_path`
- `project_root`
- `type_expr`
- optional `canonical`
- optional `kind` (`unit|named|dyn_trait|hole`)
- optional `named_types[]`
- `modules[]`: the modules of the package that can write the type, the entry module first (`<root>` for
  a file without a `module` line)
- `diagnostics[]`

Behavior:

- validates type-expression syntax and resolver visibility against the current project/import context
- `ok` is `true` when at least one module of the package can write the type: a private type is valid
  in its own module, and `modules` then holds only that module
- when no module can write it, `diagnostics[]` are those of the module with the fewest errors
- combines parser diagnostics for malformed expressions with fast-path type availability/arity diagnostics
- performance budget is front-end only: parse, resolve, and type-shape validation; no codegen, execution, artifact writes, or daemon state mutation
- returns `1` when any error diagnostics are present

## `liyana suggest --partial` JSON output

Usage:

```bash
liyana suggest --partial add --project examples/e7/api_conformance --limit 5
```

JSON payload:

- `schema_version`
- `command` (`suggest`)
- `ok`
- `fast_path`
- `project_root`
- `partial`
- `candidate_count`
- `candidates[]`
  - `qualified_name`
  - `name`
  - `kind`
  - optional `module`
  - `signature`
  - `match_kind` (`exact|case_insensitive_exact|prefix|substring|wildcard|fuzzy`)
  - `distance`
  - `score`
  - `location`
- `diagnostics[]`

Ranking behavior:

- candidate source is the workspace symbol index (`liyana symbols`/`liyana query` source data), not a full compile
- performance budget is resolve/index only; `liyana suggest --partial` must not trigger codegen, execution, or file writes
- ordering is deterministic by match bucket, edit distance, name-length delta, kind priority, module, name, file, and span
- fuzzy fallback is bounded by the length of the query: one edit up to 4 characters, two up to 7, three beyond; two neighbours in the wrong order are one edit. Unmatched queries return an empty `candidates[]` array with exit `0`

## `liyana context` output modes

Usage:

```bash
liyana context --project . --for function process_user --depth 2 --json
```

JSON payload:

- `protocol_version`
- `phase` (`context`)
- `depth`
- optional `limit`
- `signature` (top-level target signature mirror for agent convenience)
- `target` (`name`, `kind`, `signature`, optional `module`, optional `parameters[]` as in `liyana query`, optional `doc`)
- `dependencies[]` (`name`, `kind`, `signature`, optional `module`, `relation`, `distance`, optional contracts/effects/capabilities/`parameters[]`/`doc`)
- `callers[]` (`name`, `signature`, optional `module`, `distance`)
- `contracts` (`requires`, `ensures`, `invariant`)
- `related_tests[]`

`--limit <n>` gives the first `n` entries of `dependencies[]`, `callers[]` and `related_tests[]`, each. In version `1.0` the answer does not say that entries are missing. Use [version 1.1](#pages-of-liyana-context) for that.

A declared effect of the target is a dependency with the relation `effect`, and `doc` is its `///` text. `--for "effect db"` shows the effect itself.

When the project has no such function, the target is looked up in `std`: `map.close_map` and `std.map.close_map` both work, also without a project.

`--project` is a folder or a file. A folder without `liyana.toml` works too: the report then uses the sources in it.

Functions of two modules can have one name, and each has its own dependencies and callers. For the program of the project, the type checker says which function a call means. For a file that the program does not load, the name of the call and the imports of the file say it, with these limits:

- A method that several types of the visible modules have is listed for each of them. The same is true for a call through a trait, also in the program.
- A `for` loop, `v[i]` and a list literal use functions of `std` without a call in the text. They are listed only for the program.

### Pages of `liyana context`

With `--protocol 1.1`, the answer says how much of each section it has:

```bash
liyana context --project examples/e7/context_query --for function process_user --depth 2 --limit 1 --protocol 1.1 --json
```

```json
"sections": {
  "dependencies": { "offset": 0, "returned": 1, "total": 4, "complete": false, "next_cursor": "dependencies.1.…", "beyond_depth": false },
  "callers": { "offset": 0, "returned": 1, "total": 3, "complete": false, "next_cursor": "callers.1.…", "beyond_depth": false },
  "related_tests": { "offset": 0, "returned": 1, "total": 1, "complete": true, "beyond_depth": false }
}
```

- `total`: the entries of the section at this depth, without the limit
- `offset` and `returned`: the entries before this page, and the entries on it
- `complete`: no entry comes after this page. Exactly then there is no `next_cursor`
- `beyond_depth`: a greater `--depth` gives more entries. `--depth` counts calls. The types in the signature of the target are always there, and their fields are not followed.
- `excluded_modules[]`: modules outside of the project, such as `std.string`, whose functions the target or a listed function calls. Their functions are not in the section. Ask for one of them with `--for std.string.len`. In `callers` these are modules that the index of the project leaves out and that call a listed function, such as those of `generated.testgen`. The field is missing when there are none

Two more fields are about the whole answer:

- `revision`: a digest of all files that the answer depends on: the sources of the project, the files of the program with those of packages and of `std`, `liyana.toml`, `liyana.lock` and `liyana.workspace.toml`
- `skipped_files[]`: files with errors, as in `liyana query`. Their functions are in no section and in no `total`, so callers can be missing even when `complete` is `true`. The field is missing when there are none, and in the answer for a cursor. The text output names three of them

`--cursor <next_cursor>` gives the next page. Repeat the target, `--depth` and `--project`:

```bash
liyana context --project examples/e7/context_query --for function process_user --depth 2 --limit 1 --cursor <next_cursor> --json
```

- The answer has only the section of the cursor, always in version `1.1`. The other sections are missing in the answer and in `sections`.
- All pages together are the section without a limit: each entry once, in the same order.
- `--limit` can be different for each page. Without it, the page has the rest of the section.
- A cursor belongs to one state of the project. After a change of a file that the answer depends on, the command gives no answer, the exit status `1` and the text `the cursor is out of date`. Start again without a cursor. A cursor of another target, depth or project has the exit status `1` too, with `the cursor belongs to another query`.
- Do not take a cursor apart or build one. Its form can change.

A limit has to be at least `1`. `--limit 0`, a limit that is no number, and a text that is no cursor are usage errors (exit status `2`). A limit that is larger than a section gives the whole section.

Each call reads and checks the project again, so a page takes as long as the whole report. Pages make the answers small, not the work. Take the largest limit that fits.

The text output, without `--json`, always has the same information: `callers (1 to 1 of 3):`, the cursor, the modules that are not listed, and files with errors.

[`examples/agent/all_callers.py`](../examples/agent/all_callers.py) gets all callers of a function in this way, and starts again when the project changes.

### Costs in `liyana context` and `liyana query`

With `--ownership`, the answer says what a call of a function costs. The facts are those of [the ownership report](agent-tooling/ownership-report.md):

```bash
liyana context --project examples/e7/ownership_patch --for function sell_all --ownership --json
liyana query --project examples/e7/ownership_patch --kind function --ownership --json
```

The answer is in version `1.2`, and only this flag gives it. `--protocol 1.2` without the flag gives the answer of version `1.1`, so a client that does not know the field never gets it, and a call without the flag does no work for it.

`liyana context` has `ownership` for the target. `liyana query` has it for each function, without `sites`, `shares` and `evidence`:

- `model_version`, `target`, `profile`: what the answers are about, as in the report. `liyana query` has these three once, at the top
- `status`: only `known` has costs. `program_has_errors`, `no_body` (a method of a trait without a default), `not_a_function` and `not_checked` say why there are none. They never mean "costs nothing"
- `digest`: the program that the answer is about, as in the report
- `promises[]`: each attribute about costs (`attribute`) with its `status`:
  - `kept`, `broken`
  - `not_proven`: the function reaches code that the compiler does not know (`E1385`)
  - `not_checked`: another error stopped the check, or no code uses the generic function
- `instances`: a function, or each use of a generic function with other types. An entry has `key`, `possible`, `unknown` and `share_count` as in the report, and in `liyana context` also:
  - `sites`: the places that cost, those in a loop first, then the most expensive ones
  - `shares`: the values that get a second owner, with `later_use` and `hints`. The [table of the hints](agent-tooling/ownership-report.md#one-function) says when a hint does not fit
  - `evidence`: the command that gives everything about this instance, one word for each element. `digest` is equal there when the program did not change

`instances`, `sites` and `shares` have at most 5 `entries`, with `returned`, `total` and `complete`. `complete: false` means that entries are missing: run `evidence`.

A program whose only errors are broken promises still has its costs, so the answer shows why the promise does not hold. In all other programs with errors, only the functions of files that compile on their own have an answer. The same program gives the same bytes.

The text output has the same facts under `costs of a call:`, or after `costs:` in `liyana query`.

## `liyana synthesize` output modes

Usage:

```bash
liyana synthesize --from spec validate_user --project . --json
liyana synthesize --from spec validate_user --project . --emit-dir .
```

Spec discovery and current scope:

- reads restricted `spec fn` declarations from the sources of the project, typically under `specs/`. A file with nothing else is a [spec file](#spec-files)
- supports body clauses on separate lines:
  - `requires <expr>`
  - `ensures <expr>`
  - `effects { ... }`
  - `capabilities { ... }`
- prints deterministic artifacts with `path_hint`, and writes them only with `--emit-dir`
- `--emit-dir` never replaces a function: it leaves out the function artifact when the project has the function, or when the file is there. `notes[]` says so. It writes the tests again

JSON payload:

- `protocol_version`
- `phase` (`synthesize`)
- `source_kind` (`spec`)
- `target`
- `spec_file`
- `artifacts[]`
  - `kind` (`function`, `attribute-test-fixture`)
  - `name`
  - `path_hint`
  - `content`
  - `form` of an `attribute-test-fixture`: `imports-project` or `self-contained`
  - optional `written_path` when `--emit-dir` materializes the artifact
  - optional `reason`
- `notes[]`

Synthesis behavior:

- when the project has the function of the spec, the tests call it (`form: imports-project`). The file is the module `generated.synthesize.<name>_spec_tests` and imports the module of the function. The happy-path test asserts the whole `ensures` clause of the spec, with a name for each `old(e)`. Each failing test breaks a part of the `requires` clause. So a test fails when the function breaks the contract of the spec, or does not check `requires`
- finds arguments for a `requires` clause that calls functions of the project (`is_even(x) && x > 10`) as `liyana testgen` does: it runs the clause with different values
- writes one failing test for each part of the `requires` clause (between `&&`). Its arguments break only this part where the search finds such arguments, so it fails when the function forgets the part. For `k >= 0 && k <= n`, the test `test_<name>_requires_k_le_n` has `n = 0` and `k = 1`
- writes a test at the edge of each comparison between parameters, fields or sums of them, when the happy path is not at this edge: `test_<name>_at_last_lt_all` for `last < all`. The arguments of the happy path and of these tests fulfill the whole clause
- names in `notes[]`, and in the text output, each part of a clause that no test breaks, with its text: for example `n * n >= 0`, which every `n` fulfills. A note also says when a type refuses the arguments that would break a part, so that no call happens
- gives `self-contained` tests of a copy of the function when the project does not have the function, or when a file of its own cannot call it: it is private (use `pub(crate)`), its file has no `module` line, it is generic, `async` or `unsafe`, or its signature does not fit the spec. `reason` and `notes[]` say why
- emits an executable function skeleton carrying the declared signature/contracts/effects
- formats the synthesized function artifact into the compiler's canonical source shape before returning it
- writes a `capabilities` clause only when the spec has one
- emits an attribute-test fixture with at least one happy-path test and one failing contract test when supported by the spec
- keeps the whole `requires` and `ensures` clause of the spec in the function. The body is a first value that fulfills as much of `ensures` as possible: `result == x` and `result >= x` give `x`, and `result > -5` gives `-4`
- keeps in the self-contained tests only the parts of the clauses (between `&&`) that are true for the values of the first test, and that use nothing but the parameters, `result`, literals, operators and the constructors of the types in the signature. `notes[]` has each other part with the reason: a call of a project function, for example, has no meaning in a file of its own
- gives each parameter in the tests its type (`let x: UInt8 = 0;`) and a value that fits: a primitive type, a tuple, `Option`, `Result`, a struct, enum, newtype, refinement type or type alias of the project, or one of `Bytes`, `ByteBuffer`, `Vec`, `Map`, `Set`, `Deque`, `Box`, `JsonValue`, `BigInt` and `Decimal` of `std`. For a type of `std` both artifacts start with its `import`
- writes no failing test for a bound that every value of the type keeps, such as `x >= 0` for a `UInt8`, and names it in `notes[]`
- refuses a function type, a `dyn` type, a type hole and a type of `std` without a simple value (`FileHandle`) in the signature, because the fixture needs a value of each type
- reports spec parse/signature-type failures against the original spec file path with line/column spans and remediation hints on stderr
- ignores previously materialized `generated.testgen.*` and `generated.synthesize.*` fixtures when resolving project type dependencies, so generated tests do not create duplicate type definitions for later synthesis runs

### Spec files

A file that has only `spec fn` declarations and comments is a spec file. It can be in each folder of a project, also below `src`. Only `liyana synthesize` and `liyana patch` read it:

- A command that reads all files of a project leaves a spec file out and says nothing about it: `check`, `coverage`, `context`, `query`, `symbols`, `impact`, `review`, `fmt`, `doc` and `test`. The files do not count in `files_scanned` and `files_total`. `liyana review` lists a changed one in `changed_files`, and `liyana checkpoint` keeps it.
- `liyana patch` can create one. It checks the declarations as `liyana synthesize` does, and a conflict names the place of the error ([guide](agent-tooling/patch-authoring.md#create_file)).
- A command that gets the path of a spec file as its input, such as `liyana check specs/half.liy`, reports `E1003`: the file is no program.
- A file with a `spec fn` and code of a program, a `module` line or an `import` is no spec file. Each command reports `E1003` for it.

## `liyana testgen` output modes

Usage:

```bash
liyana testgen --strategy boundary --for function normalize_age --project . --emit-dir . --seed 17 --json
liyana testgen --strategy boundary --for function normalize_age --project . --solver
```

JSON payload:

- `protocol_version`
- `phase` (`testgen`)
- `strategy` (`boundary|invariant-violation|exhaustive-match|effect-coverage|property`)
- `seed`
- `target` (`name`, `kind`, optional `module`)
- `artifacts[]`
  - `kind` (`attribute-test-fixture`, `module-tests`, `run-pass-fixture`, `compile-fail-fixture`)
  - `name`
  - `path_hint`: the path of a new file, with the ending of the file of the target, or for `module-tests` the file that gets the test functions
  - `content`
  - optional `written_path` when `--emit-dir` materializes the artifact
  - optional `reason`
- `notes[]`

Generation behavior:

- the program must pass `liyana check`; with an error in it, the command names the first error and generates nothing
- the tests call the real function or make the real struct; they hold no copy of the target
- the compiler runs the target with many arguments and keeps those at the edge of a comparison: where `requires`, `ensures`, an `if` or a loop condition changes its answer. A condition can have several parameters, fields and calls of other functions (`first + 2 * second <= SEATS`). The tests show where each comparison changes its answer; they do not show that each side of an `||` can accept arguments alone
- for a `Float32` or `Float64` at a limit, the tests use the limit and the next float on each side: `x <= 1.0` gets `1.0` and `1.0000000000000002`. The compiler works with the floats of the program, so a sum is rounded as there. No test has NaN or an infinity as an argument, and a condition that calls a function of `std.math` which the compiler cannot run gets a note
- a `String` changes by its length in bytes (at most 300) and to the texts that the target compares it with, in `==`, `!=` or a pattern. The compiler does not run other functions of `std.string`; a condition that needs one gets a note
- a test with accepted arguments asserts each `ensures` clause. A test with rejected arguments has `#[should_panic]`. The comment above a test names the edge
- `boundary` (function) emits tests for these edges, for both ways of each `if`, and for loops that make no full pass, one, and more. When it can, a way through the function also gets a case whose numbers all differ, because equal numbers hide mistakes that mix two values up
- `exhaustive-match` emits for a function one test for each arm of each `match` and for each variant of an enum parameter, and for an enum one test per variant with a `match` that names all variants
- `invariant-violation` (struct) emits values that the invariant accepts and rejects, and a write to one field that breaks it, in one file
- `effect-coverage` (function) emits a `run-pass` fixture that calls the function with its effects and, for a target with effects, a `compile-fail` fixture without them
- `property` (function) emits one [property](std-api/testing.md#property-tests), which calls the function with random arguments and asserts each `ensures` clause:
  - A clause of `requires` that compares one parameter with constants becomes the condition of a type for this parameter: `requires n >= 1000` gives `type TestedPriceN = Int where self >= 1000;`. So `liyana test` makes only accepted arguments, the first and the last one among them, and no run is without a call
  - There is no property when a clause limits two parameters together (`a <= b`), a `String` or a part of a struct, or does more than compare (`n % 2 == 0`). The command fails and names the clause. `boundary` finds arguments for such a function
  - Each type of a parameter needs [`Arbitrary`](std-api/testing.md#own-generators)
- tests of a private target cannot be in a module of their own. Without `--emit-dir` the artifact has the kind `module-tests`: test functions to add to the file in `path_hint`. With `--emit-dir` the command fails and names `pub(crate)`
- when a test fails now, because the function breaks its own `ensures` clause, a note names the test, the clause and the arguments: change the function and not the test
- when a target does not end after 20,000 steps of the compiler for the arguments of a test, a note names the test and the arguments: the test may run for ever, and `liyana test` stops it after its `--timeout`
- a note names each condition that has no test, each arm that the search did not reach, and code that the compiler cannot run itself
- `--solver` (with `boundary`) asks `z3` for arguments with which the function breaks a contract, and adds a test for each. Without `z3` the command fails with the text of `E4009`
- a type parameter is `Int`. The command fails for a parameter that is a function, a reference that can write, or a type with a `drop` method, and for functions that are `async`, `unsafe` or `extern`
- every generated file passes `liyana check` (a `compile-fail` fixture has the expected error) and has the form of `liyana fmt`
- generated values are deterministic for a fixed seed and selector
- previously materialized `generated.testgen.*` fixtures are ignored for future target discovery, so rerunning the same command stays idempotent
- unsupported strategy/target pairs fail with actionable diagnostics instead of producing partial output

## `liyana patch` output modes

Usage:

```bash
liyana patch --preview patches/valid_patch.json --project . --json
liyana patch --apply patches/valid_patch.json --project . --json
```

Patch authoring contract:

- request schema: `docs/agent-tooling/schemas/patch-request.schema.json`
- authoring guide: `docs/agent-tooling/patch-authoring.md`

JSON payload:

- `protocol_version`
- `phase` (`patch`)
- `mode` (`preview|apply`)
- `ok`
- `files_changed[]`
- `applied_edits[]`
  - `file`
  - `start`
  - `end`
  - `replacement`
  - `message`
  - `operation_index`
- `previews[]`
  - `file`
  - `start`
  - `end`
  - `before`
  - `after`
  - `message`
  - `operation_index`
- `conflicts[]`
  - `operation_index`
  - `kind`
  - `message`
  - optional `file`
  - with `kind = "receipt"`: `reason`, `paths[]`, `recovery`
- `receipt` (only from protocol `1.1` on, in a preview with `ok: true`)

Patch behavior:

- supported operation kinds are `create_file`, `add_import`, `add_function`, `add_item`, `add_doc_comment`, `replace_function_body`, `replace_signature`, `replace_item`, `remove_item`, `add_match_arm`, `modify_match_arm`, and `add_field`
- operations with the same anchor keep the order of the document, and an operation can name what an earlier one added
- new text gets the layout of `liyana fmt`, and a file that passes `liyana fmt --check` also passes after the patch ([rules](agent-tooling/patch-authoring.md#the-layout-of-the-new-text))
- `preview` is deterministic and write-free for a fixed project + patch document
- `apply` writes only after every operation parses cleanly and the patched project has no error of `liyana check`, also none of `[checks] panic = "deny"` and of the functions that the check runs ([which checks run](agent-tooling/patch-authoring.md#the-check-of-a-patch))
- a project that is semantically invalid after the last operation is rejected as `conflicts[].kind = "validate_semantics"` with the `operation_index` that brought the error; the states in between may be invalid
- overlapping semantic targets are rejected as `conflicts[].kind = "overlap"` before any write is attempted
- apply uses staged temp outputs plus atomic rename commit per touched file
- `files_changed[]` is empty when there is a conflict
- an apply with the receipt of a preview writes nothing when the operations, the project or a file that the patch depends on is different now: `conflicts[].kind = "receipt"` names the files. The guide has [the reasons and the limits](agent-tooling/patch-authoring.md#apply-only-what-you-previewed)
- apply is all-or-nothing across touched and new files:
  - `write_prepare` / `precondition` conflicts abort before commit
  - `commit` conflicts trigger rollback to original file contents

## `liyana checkpoint` output modes

`liyana checkpoint restore` writes the files of the checkpoint and leaves all other files as they are. When a file of the checkpoint has another name in the project now, such as `src/math.liy` for `src/math.aic` or `liyana.toml` for `aic.toml`, the restored file takes the place of this one. When both are there, the restore changes nothing and names them.

Usage:

```bash
liyana checkpoint create --project . --json
liyana checkpoint list --project . --json
liyana checkpoint diff ckpt-0001 --to ckpt-0002 --project . --json
liyana checkpoint restore ckpt-0001 --project . --json
```

JSON payloads:

- common envelope:
  - `protocol_version`
  - `phase` (`checkpoint`)
  - `command` (`create|list|diff|restore`)
- `create`
  - `checkpoint` (`id`, `file_count`, `total_bytes`, `digest`)
- `list`
  - `checkpoints[]` (`id`, `file_count`, `total_bytes`, `digest`)
- `diff`
  - `from`
  - `to`
  - `summary`
    - `added`
    - `removed`
    - `modified`
    - `unchanged`
    - `semantic_breaking`
    - `semantic_non_breaking`
  - `files[]`
    - `path`
    - `status` (`added|removed|modified|unchanged`)
    - optional `old_sha256`
    - optional `new_sha256`
    - optional `semantic` (`changes[]`, `summary.breaking`, `summary.non_breaking`)
    - optional `semantic_error` when text/hash comparison succeeded but semantic parsing failed
- `restore`
  - `checkpoint`
  - `restored_files`
  - `restored_paths[]`
  - optional `replaced_paths[]`, the present names of files that got their names from before again
  - `verified`

Checkpoint behavior:

- snapshots include deterministic project inputs under the resolved project root: `liyana.toml`, `liyana.workspace.toml`, `liyana.lock`, and all sources, each with the name that it has
- metadata is versioned with `schema_version = 1`; readers reject unknown future versions
- snapshot manifests and per-file SHA256 hashes are validated before diff/restore proceeds
- restore uses staged temp files plus rollback of backed-up originals so validation failures never partially rewrite the workspace
- `diff` defaults to `checkpoint -> current workspace`; `--to` switches to checkpoint-to-checkpoint comparison
- semantic summaries are produced for changed sources using the same semantic engine as `liyana diff --semantic`

### Concurrent checkpoints

Checkpoint creation and restore share the local project writer lock. A creator chooses its ID while holding the lock, copies into its own private directory and publishes by renaming that directory. A failed request cleans only its own stage. The snapshot format and restore checks are unchanged. A busy project returns a retry error after 30 seconds. Keep source stable during capture when using editors, older binaries or other writers that do not take this lock. A checkpoint cannot give a consistent point in time across those writes.

## `liyana session` output modes

Put `liyana` on `PATH` or set `LIYANA` to the compiler’s absolute path. Run the [collaboration walkthrough](agent-tooling/protocol-v1.md#collaboration-session-workflow-ag-t8) from the repository root. It creates two sessions in a temporary project, builds a plan with the returned IDs, verifies a denial and a successful validation, and releases the grant.

```bash
python3 examples/e7/session_protocol/walkthrough.py
python3 examples/e7/session_team/workflow.py --publish
```

The second example coordinates three sessions and runs the resulting project
test. See [coordinated changes](agent-tooling/sessions.md) for the 1.2 JSON
fields, plan schema, lock handles, acquire-many, renew, close, plan, apply,
recover, activity and handover. New operations select 1.2 by default.
For existing commands, request `--protocol 1.2` for index status, typed
recovery and generations. Neither preflight nor merge publishes files.

### Session JSON in version 1.0

- common envelope:
  - `protocol_version`
  - `phase` (`session`)
  - `command` (`create|list|lock|conflicts|merge`)
- `create`
  - `session` (`id`, optional `label`, `created_ms`, `active_locks`)
- `list`
  - `sessions[]` (`id`, optional `label`, `created_ms`, `active_locks`)
  - `locks[]`
    - `session_id`
    - optional `operation_id`
    - `acquired_ms`
    - `expires_ms`
    - `expired`
    - `target`
- `lock`
  - `action` (`acquire|release`)
  - `ok`
  - `session_id`
  - `target`
  - optional `lock`
  - optional `denied_by`
  - optional `reclaimed_from`
  - `message`
- `conflicts`
  - `plan`
  - `ok`
  - `operations[]` (`session_id`, `operation_id`, `patch`, `symbols[]`)
  - `conflicts[]`
    - `kind`
    - optional `symbol`
    - `sessions[]`
    - `operation_ids[]`
    - `patches[]`
    - `message`
- `merge`
  - `plan`
  - `ok`
  - `valid`
  - `entry`
  - `merged_files[]`
  - `operations[]`
  - `conflicts[]`
  - `diagnostics[]`

Session behavior:

- CLI and daemon resolve the same canonical directory from a file, directory or symlink using the nearest package manifest. A nested package has its own registry. For loose files use their directory, or the parent of the conventional `src/` tree. The plan path is relative to the process working directory. Patch paths in it are relative to the project.
- The registry is `.liyana-sessions/state.json` at that root. An existing `.aic-sessions` directory stays in use until the new directory exists. A second registry or interrupted publication hidden by the rename or left in a subdirectory gives `divergent_registry`. Stop writers and back up **both** directories outside the package. Compare outstanding work and owners. Recover any interrupted publication with only its own registry active before changing paths. Let leases expire or agree releases, then archive the extra directory and recreate the needed sessions and leases at the root. Never concatenate the files or assume duplicate session IDs refer to the same agent.
- session ids are deterministic (`sess-0001`, `sess-0002`, ...)
- lock ownership is exclusive per resolved symbol key; active conflicting acquisitions return `ok: false` with `denied_by`
- expired leases are reclaimable deterministically; successful reclaims surface `reclaimed_from`
- `conflicts` and `merge` use the same ownership checks. Both accept `--now-ms` for deterministic tests. A missing, expired (including equality) or foreign lease yields `lock_missing`, `lock_expired` or `lock_ownership`, exit 1 and a domain conflict in RPC. Neither command changes the registry or source. Only `merge` validates the program.
- Use `conflicts --overlap-only` before acquiring leases. Its 1.2 response marks `overlap_only: true`, expands the same symbols and checks overlaps without authorizing a write.
- Items and files that a patch adds have a `pending:` key, such as `pending:function:src/main.liy:helper` or `pending:file:src/new.liy`. They need no lock. Two sessions that add the same symbol overlap. Requests to create `src/new.aic` and `src/new.liy` also overlap. The conflict shows the first requested path.
- Without dependencies, both commands report the plan array in submitted order. The validator applies each document to the previous result in that order. Reassigning a session, changing an operation ID or renaming a patch cannot move the operation. Put a new helper before the caller that needs it. Conflict summaries are sorted separately.
- `merge` is validation-only: it applies plan patches in memory, rejects individually invalid patch documents as `conflicts[]`, then runs the frontend on the merged result and rejects type/effect-invalid combined state with structured `diagnostics[]`
- Treat the lock key as opaque. Within the canonical package it identifies the file, module, kind, qualified owner (including the implementation head) and declared name. Moving unrelated text changes navigation spans only. Renaming only the source suffix from `.aic` to `.liy` preserves the grant and requires fresh review of edits to the new path. A declaration rename, move to another module or deletion leaves the old key reserved until release or expiry. Reacquire the new selector explicitly. Ambiguous selectors fail. Reintroducing the *same* qualified declaration in the same file before expiry uses its existing reservation. No source history can tell a delete followed by an identical reintroduction from a body edit.
- The current registry uses format 5. Upgrades preserve existing grants. Format 2 replaces span keys, 3 adds handles and generations, 4 records completed requests and 5 adds bounded history. Stop older binaries before the first upgrade. The new reader re-resolves version 1 by file, module, kind and name and persists unique plain declarations on the next successful change. If a target disappeared, an owner was omitted or multiple grants collapse to one, the reader stops. Back up state, release the legacy grants with the old binary on the original sources or archive the registry after all clients stop and their leases expire. Recreate sessions and acquire again. Older binaries reject the new state version. CLI and RPC clients can still use the version 1.0 wire format.

## `liyana metrics` JSON output

Usage:

```bash
liyana metrics <file>
liyana metrics <file> --check --max-cyclomatic 15
```

Per-function fields (deterministic ordering by function name):

- `name`
- `cyclomatic_complexity`
- `cognitive_complexity`
- `lines`
- `params`
- `effects`
- `max_nesting_depth`
- `rating`

Check mode:

- `--check` enables threshold gating.
- Thresholds are loaded from nearest `liyana.toml` `[metrics]` section.
- `--max-cyclomatic` overrides configured `max_cyclomatic`.
- Exit code is non-zero when any threshold violation is present.

## `liyana coverage` JSON output

Usage:

```bash
liyana coverage [path]
liyana coverage [path] --check --min 80 --report target/coverage.json
liyana coverage [path] --timeout 10
```

The command runs what `liyana test` runs (attribute tests, property tests and `run-pass` fixtures) and
reports the functions of `path` that the tests call. `path` is a file or a folder, by default the
current folder. The tests are those of the package of `path`, or of `path` itself without a package.
`--timeout` is the time limit of `liyana test`; the calls of a test that is stopped count.

JSON payload:

- `phase` (`coverage`)
- `schema_version` (`2.0`)
- `input`
- `tests`
  - `root`, `total`, `passed`
  - `failed[]`: names of the failed tests; `liyana test` shows why they failed
- `summary`
  - `files_total`, `functions_total`, `functions_covered`
  - `coverage_pct`: `functions_covered` of `functions_total` in percent, `100.0` without functions
- `check` (only with `--check`): `min_pct`, `passed`
- `files[]` (files with a function): `path`, `functions_total`, `functions_covered`
  - `functions[]`: `name` (`Type::method` for a method), `line`, `covered`

The numbers count functions and not lines or branches: a function is covered when a test calls it, also
when the test ends with a panic, and whatever part of it runs. `main` and functions that no test reaches
count as not covered. A closure belongs to the function that has it. Test functions and the files in the
folders `tests`, `run-pass`, `compile-fail` and `golden` below `path` do not count, and neither do
[spec files](#spec-files).

Exit behavior:

- returns `0` when all tests pass and, with `--check`, `coverage_pct` is at least `--min`
- returns `1` when a test fails (the report is still printed), when the minimum is not reached, or when
  a file of `path` does not parse (no report)

Schema `1.0` called every function of a file without errors covered and ran no test.

## `liyana diff --semantic` JSON output

Usage:

```bash
liyana diff --semantic <old-file> <new-file>
liyana diff --semantic <old-file> <new-file> --fail-on-breaking
```

Output shape:

- `changes[]`
  - `kind` (for example `function_added`, `function_removed`, `params_changed`, `changes_changed`, `parameter_mode_changed`, `share_added`, `effects_changed`, `capabilities_changed`, `cost_contracts_changed`, `accepted_places_changed`, `requires_changed`, `constant_type_changed`, `field_type_changed`, `variant_added`, `impl_removed`)
  - `module`
  - `function`, for a function or a method: `area`, `Circle::area`, `Shape::area` for the method of the trait and `Shape[Circle]::area` for the one of an `impl`
  - `effect` instead, for a declared effect
  - `item` instead, for a constant (`LIMIT`, `Shape::SIDES`), an associated type (`Shape::Unit`), a trait or an `impl` (`Shape[Circle]`), a struct, an enum or a type alias, a field (`Point.x`) or a variant (`Shape::Dot`)
  - `breaking` (`true|false`)
  - `old` (optional, prior semantic payload/value)
  - `new` (optional, new semantic payload/value)
  - `detail` (optional, extra classification/delta details)
- `summary`
  - `breaking`
  - `non_breaking`

Semantic comparisons include:

- function signature components: generics, params, return type
- effect-set changes
- parameters whose `Map` or `Set` the function changes and hands back (`changes_changed`, with `detail.added` and `detail.removed`): breaking when one is added, because the signature stays the same
- parameters that the function takes now and borrowed before (`parameter_mode_changed`, with the parameter in `old` and `new`): breaking when the caller loses the value, and non-breaking for data, where only the cost changes
- values that get a second owner in the new version only (`share_added`, with the entry of `liyana check --report-shares --json` in `new`, and `in_loop`): non-breaking. See [ownership](agent-tooling/commands/liyana-diff.md#ownership)
- contract changes (`requires`, `ensures`)
- structs with their fields and invariants, newtypes and refinement types with the values that their conditions allow, enums with their variants, and type aliases
- methods as functions, and the traits, `impl` blocks, constants and associated types; see [the kinds of changes](agent-tooling/commands/liyana-diff.md#output-model)

Check mode behavior:

- `--fail-on-breaking` returns non-zero when `summary.breaking > 0`

## `liyana diff --ownership` output modes

```bash
liyana diff --ownership --before <report> --after <report>
liyana diff --ownership --before <report> --after <report> --json
liyana diff --ownership --before <report> --after <report> --fail-on-regression
```

It compares two saved reports of `liyana check --report-ownership --json` and compiles nothing. [The guide](agent-tooling/commands/liyana-diff.md#compare-two-ownership-reports) has the kinds of changes and how the functions of the two reports are matched.

- Text: for each function with a difference its place, its name, the verdict and the reason, and a last line with the numbers.
- `--json`: one object.
  - always: `schema_version`, `phase` (`ownership_diff`), `ok`, `error` (`code`, `message`, and for a wrong report `report`, `file`, `field` and `key`; or `null`), `summary` and `functions`
  - with `ok: true`: `model_version`, `target`, `profile`, `form` and `function` of both reports, `before` and `after` (`compiler_version`, `complete`), and `same_source`
  - `summary`: `worse`, `review`, `better`, `added`, `removed`, `equal`, and `renamed`, which are in the other numbers too
  - `functions[]`: `key`, `before_key`, `match` (`key`, `moved`, `renamed`, `maybe_renamed`), `verdict`, `file`, `line`, `begins_in` and `changes[]` (`kind`, `verdict`, `in`, `operations`, `old`, `new`, `reasons`, `way`), or `answers` for a function that only one report has
- `schema_version` has the rules of the ownership report: a new field or kind raises the second number, and a change that breaks a reader the first one.
- Exit code `0`: the comparison is complete, also when a function is worse. `1`: with `--fail-on-regression`, when `summary.worse > 0`. `2`: a report is not complete or not right, or the reports cannot be compared (`ok` is `false`, `summary` and `functions` are `null`, and stderr has the message), or an option is wrong.
- `--semantic` and its options do not mix with this mode: a usage error (exit code `2`).

## `liyana diff --behavior` output modes

```bash
liyana diff --behavior <old> <new>
liyana diff --behavior <old> <new> --json
liyana diff --behavior <old> <new> --fail-on-difference
liyana diff --behavior <old> <new> --max-steps <N>
```

It calls the changed functions without effects in both versions with the same arguments. [The guide](agent-tooling/commands/liyana-diff.md#compare-the-results-of-functions) has the meaning of each result, and the limits.

- Text: a line with the numbers, and for each changed function its place, its name and the result. A difference has the shortest arguments and what each version does.
- `--json`: one object with `schema_version`, `phase` (`behavior_diff`), `ok`, `error` (`message`, `diagnostics`, or `null`), `old`, `new`, `max_steps`, `solver` (`name`, `ran`, `reason`), `summary`, `functions` and `notes`.
  - `summary`: `unchanged`, `different`, `no_difference`, `same_when_both_return`, `equal`, `not_compared`, and `contract_changes`, which are in the other numbers too
  - `functions[]`: `function`, `file`, `line`, `changed`, `result`, `calls` and `different_calls`; when there is something to say also `example` (`arguments`, `old`, `new`, `found_by`), `calls_over_limit`, `ended_once`, `unknown_calls`, `contract_changes[]`, `other_stop` (`arguments`, `old`, `new`), `proof` (`by`, `proves`) and `reason`
- `equal` stands only for a proof by `z3`, which `proof` names. The exit code never depends on `z3`.
- Exit code `0`: the comparison is complete, also with differences. `1`: with `--fail-on-difference`, when a run found a difference; or a version has errors (`ok` is `false`, and `summary` and `functions` are `null`). `2`: an option is wrong. A change of the contract does not count: `liyana diff --semantic --fail-on-breaking` is for it.
- `--max-steps`: the most steps of one call, 20,000 without the option. All calls of a function have 25 times as many.

## `liyana review` output modes

```bash
liyana review [PATH] --base <revision>
liyana review [PATH] --base <revision> --head <revision>
liyana review [PATH] --base <revision> --json
liyana review [PATH] --base <revision> --bug-fix
liyana review [PATH] --base <revision> --accept <id> --reason <text>
```

It compares a change with a commit. [The guide](agent-tooling/commands/liyana-review.md) has the checks, each `reason`, and the rules for the tests.

- Text: the verdict with numbers, the two versions, then the findings with their ids, what has no answer, and the notes.
- `--json`: one object with `schema_version`, `phase` (`review`), `compiler_version`, `verdict`, `project`, `base`, `candidate`, `options`, `changed_files`, `summary`, `checks`, `findings`, `unknown`, `notes`, `exceptions`, `clauses`, `comparisons`, `changes`, `rules`, `tests`, `regression` and `evidence`.
  - `checks[]` has each check once: `check`, `status` (`passed`, `findings`, `unknown`, `not_requested`) and the numbers of its items
  - `findings[]`, `unknown[]` and `notes[]` have the same form: `id`, `check`, `reason` and `message`; when there is something to say also `certainty`, `can_be_accepted`, `accepted`, `module`, `item`, `file`, `line`, `old` and `new`
  - `regression` has the new tests of a bug fix with their results on both sides: `runs`, `put_in_base[]` and `tests[]`. Without `--bug-fix` the lists are empty
  - `verdict` follows from `checks`: `incomplete` with an `unknown`, else `findings` with a `findings`, else `pass`
- Exit code `0`: `pass`. `1`: `findings`. `3`: `incomplete`, also next to findings. `2`: an option is wrong, and there is no report.
- The same two versions with the same options and the same compiler give the same report, as long as the tests do.
- The command writes nothing into the checkout.

## Diagnostics output modes

The input is a file, or a directory with `liyana.toml`. A directory has the diagnostics of the main file and of each other file under `src`, also of those that `main` does not import. Without an argument it is the working directory. See [Modules](reference/modules.md#semantics-and-rules).

`liyana check` and `liyana diag` expose stable output modes:

- text (default)
- `--json` (conforms to `docs/diagnostics.schema.json`)
- `--sarif` (SARIF 2.1.0 structure)
- `--warn-unused` (opt-in, see [the workflow](examples/unused-warnings-workflow.md)):
  - For all modules of the package: unused imports (`E6004`), and functions, methods, constants and types that no code can reach (`E6005`). For a file, these are the modules of its program. For a directory, these are all files under `src`. Each item has one warning.
  - With a `main` function in the package, a `pub` item that the program cannot reach has a warning too. Without one, a `pub` item, a constant and a type alias count as used, because another package can use them.
  - What a test, another program of the package or another package of the workspace uses has no warning. Other packages and `std` have none.
  - For the entry file: effects that no function has (`E2024`), and `capabilities` clauses that are too large (`E2030`).
  - Unused variables of the entry file (`E6006`) are a warning without the flag.
- `liyana check --show-holes` emits typed-hole inference JSON:
  - `{"holes":[{"line":<line>,"inferred":"<type>","context":"..."}]}`

`--json`, `--sarif`, and `--show-holes` are mutually exclusive for `liyana check`.

`liyana check --solver` also asks the program `z3` about each contract that the interval verifier leaves open, about each call of a function with `requires`, and about each struct with an `invariant` (see "The solver" in `docs/reference/contracts.md`). It can add the errors `E4007`, `E4008` and `E4009`, and it works with each output. It never accepts a program that `liyana check` refuses. It also asks about each operation that `--show-checks` calls open, and answers with notes only: `E4029` has arguments that stop the program there, and `E4005` can have a proposed `ensures` clause (see "Input that breaks an operation" there). In a project it keeps the answers of `z3` in `.liyana-cache/solver/`; this changes no output.

`liyana check` and `liyana diag` also run the functions of the package that have no effects, with a few small arguments (see [Functions that fail when they run](reference/contracts.md#functions-that-fail-when-they-run)). They report the errors `E4026`, `E4027` and `E4028`. `liyana build`, `liyana run` and the editor do not do this. The limits are numbers of steps, so the result is the same on each computer.

`liyana check --show-panics` adds a list of all these functions. It changes neither the diagnostics nor the exit code, and it works with text output and `--json`; with `--sarif`, `--show-holes`, `--report-shares` or `--report-ownership` it is a usage error (exit code `2`).

- Text: after the usual output, one line for each function: it stops in some calls, in no call, or it did not run and why.

  ```text
  check: ok
  panics: 2 functions ran, 1 did not
    main.liy:3: 'average' stops in 6 of 25 calls, for `total = 0` and `count = 0`: it divides by zero
    main.liy:5: 'double_of_small' stops in none of 5 calls
    main.liy:7: 'main' did not run: it has effects: `io`
  A function that stops in no call here can still stop for other arguments.
  ```

- `--json`: one object with the fields of the daemon's `check` result and `panics`. Each entry has `function`, `file`, `start`, `end`, `line`, `result` (`always_stops`, `breaks_ensures`, `can_stop`, `none_stops`, `not_tried`), `calls`, `failed`, and `example` or `reason`. `panics` is `null` for a program with errors that have nothing to do with a run.

`liyana check --report-shares` adds a report of the places where a value of a data type gets a second owner (see "Ownership of data" in `docs/reference/memory.md`). It changes neither the diagnostics nor the exit code, and it works with text output and `--json`; with `--sarif` or `--show-holes` it is a usage error (exit code `2`).

- Text: after the usual output, two lines for each share and a last line with their number (`shares: none`, `shares: 1 place`, `shares: 3 places`). A program with errors has no report: `shares: not computed, because the program has errors`.

  ```text
  check: ok
  main.liy:6:22: 'base' gets a second owner here: 'vec.push' keeps it, and it is read again at 7:22
      type Vec[Int]
  shares: 1 place
  ```

- `--json`: one object with the fields of the daemon's `check` result and `shares`. Each share has `span`, `function`, `value`, `type`, `kept_by` (`kind`, `name`), `reason` (`read_again`, `element`, `closure`, `caller`, `drop`, `scope_end`), `later_use` (a span or `null`) and `in_loop`. `shares` is `null` for a program with errors.
- The report covers the modules of the program, not those of `std`, sorted by file and position. If the input is itself a module of `std`, the report covers that module.

`liyana check --report-ownership` reports what each function of the package can cost, together with all that it calls: `allocate`, `copy`, `retain` and the other operations of [ADR 0004](adr/0004-cost-model.md). [The Ownership Report](agent-tooling/ownership-report.md) explains the answers, and which report is for which question. It is an answer of its own and not the array of `liyana check --json`.

- `--report-ownership=full` adds the places in each function, a way to each operation and the values with a second owner. `--function <NAME>` gives this for one function, with its name or its `key`. `--profile library` asks about a library for C code; the default is `program`. Both options need `--report-ownership`.
- Text: one line for each function, and a last line with their number.

  ```text
  main.liy:3: label: allocate, copy, release, free
  main.liy:7: main: none
  ownership: 2 functions, and all of their code is known
  ```

- `--json`: one object with `schema_version`, `ok`, `complete`, `compiler_version`, `model_version`, `target`, `profile`, `form`, `function`, `diagnostics`, `error` and `programs`. Each program has `package`, `input`, `digest` and `functions`, sorted by `key`. No two functions of a program have the same [key](agent-tooling/ownership-report.md#one-function), and the layout of the source does not change it. The paths are from the folder of the check, and nothing depends on the time or the computer. A new field raises the second number of `schema_version`, and a change that breaks a reader the first one.
- The exit code is `1` when the program has errors (`programs` is `null`) or when nothing has the name of `--function` (`error.code` is `function_not_found`).
- With `--report-shares`, `--sarif` or `--show-holes` it is a usage error (exit code `2`).

`liyana check --show-checks` lists the places that can stop the program: integer operations, indexes, broken clauses and `panic`, each with the condition that the compiler does not prove. [The places that can stop a program](reference/contracts.md#the-places-that-can-stop-a-program) explains the kinds and the answers. It is an answer of its own and not the array of `liyana check --json`.

- `--show-checks=all` also lists the places with a proof.
- Text: some lines for each place, and at the end the numbers for each kind.
- `--json`: one object with `schema_version`, `phase`, `ok`, `compiler_version`, `form`, `diagnostics` and `programs`. Each program has `package`, `input`, `counts`, `tests_left_out`, `setting` and `functions`, and each function has its `places`. A place has `kind`, `detail`, `number`, `answer`, `line`, `column`, `source`, `relies_on`, `reason`, `missing`, `known` and `has_check`. The `answer` is `proved`, `not_reached`, `proved_with_invariant`, `counter`, `accepted` or `open`. A place with `proved_with_invariant` has the structs of the proof in `relies_on`, and `counts` keeps it apart from `proved`. `has_check` says for an `overflow` whether the program tests it there, and a place of another kind does not have it. `without_check` in `counts` is the number of places where it does not, and these places are in the other numbers too. Nothing depends on the time or the computer. A new field raises the second number of `schema_version`, and a change that breaks a reader the first one.
- `setting` is `null` without `[checks] panic` in `liyana.toml`. With it, `panic` is `warn` or `deny`, `is_program` says whether a proof with an invariant is enough, `refused` is the number of places that `deny` does not allow, and `dependencies_that_can_stop` has the packages without `panic = "deny"`.
- The exit code is `1` when the program has errors (`programs` is `null`), or when `refused` is not 0. In this case the list has the places, and there is no `E4021`. Other open places are no error.
- With `--report-shares`, `--report-ownership`, `--sarif` or `--show-holes` it is a usage error (exit code `2`).

`liyana check --trust` names what a program believes without a proof: C functions, `unsafe` code, accepted places, checks that stay at run time, packages that are not strict, and how many functions of the runtime the program reaches. [What a program believes without a proof](reference/contracts.md#what-a-program-believes-without-a-proof) explains the parts and what no report can show.

- Text: the parts one after the other. The places of another package are only counted there.
- `--json`: one object with `schema_version`, `phase`, `ok`, `compiler_version`, `diagnostics` and `programs`. Each program has `package`, `input`, `is_program`, `tests_left_out`, `packages`, `c_functions`, `unsafe_functions`, `unsafe_blocks`, `accepted`, `open` and `intrinsics`. An entry in `accepted` and `open` is a place of `--show-checks` with its `package`, its function (`in`) and its `file`. The files have names from the folder of the check, also in `diagnostics`, and nothing depends on the time or the computer.
- The exit code is `1` when the program has errors (`programs` is `null`). Nothing in the report is an error, also no place that `panic = "deny"` refuses.
- With `--show-checks`, `--report-shares`, `--report-ownership`, `--show-panics`, `--sarif` or `--show-holes` it is a usage error (exit code `2`).

Diagnostic JSON versioning notes:

- `diagnostics[*].tried_call` is optional. `E4026`, `E4027`, `E4028` and `E4029` have it: `function`, `arguments` (each with `name` and `value`), `result` when the function returns, and `reason`.
- `diagnostics[*].reasoning` is optional. Omission means no reasoning strategy pack is published for that diagnostic/code path yet.
- When present, `reasoning.schema_version` is currently `1.0`.
- Additive reasoning fields remain compatible within `schema_version: 1.x`; a breaking reasoning-shape change must bump `reasoning.schema_version` and update the published schemas/examples.
- `liyana check --json` and `liyana diag --json` are the canonical reasoning-bearing surfaces for supported families (`E1033`, `E1100`, `E1214`, `E1218`, `E1250`, `E2001`, `E2102` in this wave).

Autofix API:

```bash
liyana diag apply-fixes <file-or-workspace> --dry-run --json
liyana diag apply-fixes <file-or-workspace> --json
liyana diag apply-fixes <file-or-workspace> --warn-unused --dry-run --json
liyana diag apply-fixes <file-or-workspace> --warn-unused --json
```

- Dry-run mode computes deterministic edit plans without writing files.
- Apply mode writes only non-conflicting safe edits.
- Conflicts are reported in `conflicts[]` and produce non-zero exit. A conflict stops the run: no file is written.
- `applied_count` is the number of edits written (apply) or that apply would write (dry-run); it is `0` when a conflict stops the run. `skipped[]` lists every error and warning the run does not fix, with `skipped_count` entries, each with `code`, `message`, `file`, `start`, `end` and a `reason`: `no-fix` (no machine-applicable fix), `unsafe-fix` (the code's fixes are not applied automatically), `guess` (each fix of the diagnostic has the confidence `guess`) or `conflict`. Notes are not listed.
- `ok` is `false` when an edit conflicts, or when the input has errors and the run applies no edit; the exit code is then `1`. Clean or warning-only input with nothing to apply is `ok: true`.
- The text form prints `diag apply-fixes (mode=<mode>): <applied> applied, <skipped> skipped, <conflicts> conflicts`, one `apply` line per edit, and one `skip <code> (<reason>): <message>` line per skipped diagnostic on stderr.
- `--warn-unused` extends fix planning with the safe edits for unused imports and for `capabilities` clauses that are too large. The edits for unused variables need no flag.
- A new value that a statement throws away (`E6008`) gets a fix that keeps it, `v = v.push(x);`, when the first value of the call is a variable that can change, or a field of one. An ignored `Result` (`E6009`) has no fix, because only the author knows whether the error matters.
- Missing declared effects diagnostics (`E2001`, `E2005`) include deterministic suggested fixes that add/update function `effects { ... }` declarations.
- Each entry of `suggested_fixes` has a `confidence`. `certain`: the edit gives the program that the author meant, and it has no new error. `guess`: the edit is one of several answers, such as the name with the most similar spelling. `apply-fixes` applies only the `certain` ones. The language server offers both and marks the `certain` ones as preferred.
- Names: an unknown variable (`E1208`), function (`E1218`), type, field or method (`E1228`), or function of a module (`E2102`) is first looked up in `std`, then in a table with the names of other languages (`src/std_names.rs`), and only then compared with the visible names.
  - A function that exists in a module without an import: the fix writes `math.min(3, 5)` for `min(3, 5)` and inserts `import std.math;`.
  - A name from another language: `println(n)` becomes `println_int(n)`, `map.has(m, k)` becomes `map.contains_key(m, k)`, `s.to_uppercase()` becomes `s.to_upper()`, `x: i32` becomes `x: Int32`. The fix is `certain` when the call with the other name has no error. When the function does something else, or has other arguments, the help has its signature: `fs.read_file(p)` names `read_text(path: String) -> Result[String, FsError]`.
  - A similar name (`countr` for `count`): the fix is always a `guess`.
  - Imports inserted at the same offset are merged into one edit.
- Forms of other languages (`E1325`): `for (i, x) in v`, `x = 1` in a `match` arm, `and`/`or`/`not`, `a ? b : c`, `T[]`, `func`, `class`, `use std::io;` and others have the form of Liyana in the message, and a fix where one text fits all programs. The list is in [Syntax from other languages](reference/syntax.md#syntax-from-other-languages).
- Missing imports: `E1300` (IO call without `std.io`), `E1301` (`len` without `std.string`), `E1304` (indexing, slicing, range or list literal without its std module), `E1313` (std type without its module) and `E2102` (a module that is not directly imported, or a function that exactly one module defines) carry a fix that inserts `import <module>;` after the last import.
- Numbers of two types: an operator with operands of different types (`E1230`, `E1231`, `E1232`) gets a fix that converts the narrower one, `a == b` to `(a as Int) == b`, when the other type holds each of its values and the place of the result takes that type. An argument of the wrong integer type, also inside of another type such as `Vec[Int]` for `Vec[UInt8]` (`E1214`), gets a fix when it is a variable with a literal as its value: `let v: Vec[UInt8] = [1, 2];`. The literal has to fit, and each use of the variable has to be such an argument. A conversion that could lose a value has only a help, which names `.checked_to_u8()`.
- Non-exhaustive matches (`E1246`-`E1249`, `E1290`): the fix adds one `<pattern> => unreachable("unhandled pattern: <pattern>")` arm per missing witness pattern before the closing brace, keeping the arms' indentation (one line per arm) or the one-line layout, and adds the comma the last arm lacks. Range bounds at the end of a type's domain stay open (`..=-1`, `2..`). Because `unreachable` has the `panic` effect, further edits declare `panic` on the function and every caller that does not declare it; other effect fixes for those functions (`E2001`, `E2005`) become the same edit, so one run yields code that passes `liyana check`. No fix is offered inside a `total fn`. Replace the `unreachable` calls with real handling.
- Variants with a value: a pattern without it (`E1242`), such as `MissingField` after a new version gave the variant a value, gets `MissingField(_)`, `UnknownVariant(_, _)` or `Rect { .. }`. The arm means the same as before. A value without it (`E1208`, `E1215`) has a help with the declaration and no fix, because only the program knows the value.

Incremental daemon API:

```bash
liyana daemon
```

- Protocol: line-delimited JSON-RPC 2.0 over stdio.
- Methods: `parse`, `check`, `build`, `stats`, `shutdown`.
- Reference: `docs/agent-tooling/incremental-daemon.md`.

Agent cookbook references:

- `docs/agent-recipes/feature-loop.md`
- `docs/agent-recipes/bugfix-loop.md`
- `docs/agent-recipes/refactor-loop.md`
- `docs/agent-recipes/diagnostics-loop.md`
- `docs/agent-recipes/memory-ownership.md`

Agent tooling references:

- `docs/agent-tooling/README.md`
- `docs/agent-tooling/protocol-v1.md`
- `examples/agent/lsp_workflow.json`

## Files that `liyana build` and `liyana test` write

| Command | Files |
|---|---|
| `liyana build` | the output, and a copy of it in `.liyana/artifacts/` next to it |
| `liyana build --manifest <path>` | also the manifest: the hash of the output, and its paths from the folder of the manifest |
| `liyana test` | `test_results.json` and `replay/` in `.liyana-cache/test/` of the project; outside a project, in the folder of the tests |
| `liyana test --output-dir <DIR>` | the same files in `<DIR>`, for CI |

### The output of a build

Without `-o`, the output has the name of the input and lies in the current folder:

| Command | Output |
|---|---|
| `liyana build` in a package with `src/main.liy` | `main` |
| `liyana build work/app.liy`, or `liyana build work/app` for a package | `app` |
| `liyana build work/app --target wasm32` | `app.wasm` |
| `liyana build work/app --artifact obj` | `app.o` |
| `liyana build work/app --artifact lib` | `libapp.a` |

A build writes a file. When the output is a folder, it stops before `clang` runs, with the error `E5042` and the exit code `1`. This happens in the folder above a package, because the output of `liyana build app` has the name of the folder of the package there. Name a file with `-o`:

```bash
liyana build app -o app/main
```

`app/main` is also the output of `liyana build` in the folder `app`, and the `.gitignore` of `liyana init` hides it. A name with a `/` at its end, such as `-o out/`, is the name of a folder too, also when there is no such folder.

### What git sees

`.liyana/` and `.liyana-cache/test/` hide themselves from git with a `.gitignore` of their own. `liyana init` writes a `.gitignore` for the project too, with a line for the default output `main`.

`test_results.json` has the report of `liyana test --json` for the last run, in each mode. Its paths start at the root of the project; the report on stdout has the paths as you wrote them.

### The build cache

`clang` needs most of the time of a build. So `liyana` keeps the object files that `clang` made, and uses them again when nothing changed. One cache serves all projects of the user. This holds for all commands that build a program: `build`, `run`, `test`, `bench`, `profile` and the daemon.

- **What decides.** `liyana` checks the program and makes its code in each build. It uses an object again only when `clang` would read the same code with the same options, the same C runtime and headers, the same version of `clang` and `liyana`, and the same variables such as `CPATH`. So there is no list of dependencies, and a changed interface, generic function or contract cannot be missed. The linker runs in each build and reads the C code and the libraries of the program anew. In a release build, the object of the program has [parts of the C runtime](llvm-backend.md#optimization-across-the-c-runtime) in it, so a change of the runtime or of its headers makes both again.
- **Place.** `~/.liyana/cache/build`, or `cache/build` in `LIYANA_HOME`. `LIYANA_BUILD_CACHE=<folder>` names another folder, and `LIYANA_BUILD_CACHE=off` switches the cache off. Only the user can read the folder. A compiler that runs from its build folder keeps the cache there.
- **Size.** At most 1 GB, or `LIYANA_BUILD_CACHE_MB=<number>`. When it is full, the objects with the oldest use go first. A build looks at the size at most once in a minute, so the cache can be larger for a short time.
- **Faults.** Each object has a checksum, which a build compares at each use. When an object is damaged, or when the cache cannot be read or written, `clang` runs as if there were no cache. When the link fails with an object from the cache, `liyana` says so in one line and makes all objects again.
- **Large programs.** A program with more than about 2,000 lines has several small objects instead of one, so a change of one function gives work for one or two of them ([how](llvm-backend.md#large-programs-in-parts)). This holds for debug builds, `--debug-info` and `--release`. `clang` runs for several objects at a time: one for each processor, or at most `LIYANA_BUILD_JOBS=<number>`.
- **What stays slow.** With `--release`, `clang` optimizes the whole program after each change, and only the machine code comes from the cache. For a program with 44,000 lines, a build after a change of one function needs about 20 seconds with `--release`, and 6 to 8 seconds in a debug build with or without `--debug-info`.
- **What it does not see.** `clang` can load files by itself, such as a plugin that its configuration file names. `liyana` does not notice when the content of such a file changes. `LIYANA_BUILD_CACHE=off liyana build main.liy` builds once without the cache, and `liyana cache clear` removes the old objects for all later builds.
- **Scripts.** When `LIYANA_CLANG` names a script, there is no cache, because nobody knows what the script does.

`liyana cache` prints the folder and the size, and `liyana cache clear` removes all objects. The only case that needs this is a changed file that the cache does not see.

A package is part of the program that uses it, and a program has only the functions that it needs. So two programs share the object of the C runtime, but each one translates the package itself: a package with 3,000 lines costs less than two seconds, once for each project.

### Migration

Earlier versions wrote these files where git sees them. You can delete `build.json`, `test_results.json` and `.aic-replay/`.

| Before | Now |
|---|---|
| `build.json` in the current folder after each `liyana build` | only with `--manifest build.json` |
| paths in the manifest as in the command line | paths from the folder of the manifest |
| `test_results.json` in the folder of the tests, after a run with attribute or property tests | `.liyana-cache/test/test_results.json` of the project after each run, or `<DIR>/test_results.json` with `--output-dir <DIR>` |
| `.aic-replay/<id>.json`, schema `aic-test-replay-v1` | `replay/<id>.json` next to the results, schema `aic-test-replay-v2`. Run the tests again for a new file. |
| other values in a property test for another way to write the path | the same values, so the values of a given seed changed once |

## Breaking-change policy

Any command/flag/output shape changes require a contract version bump and migration notes in docs.
