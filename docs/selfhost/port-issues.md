# Issues For The Self-Hosted Compiler

*For the maintainer of AICore.*

Status: on GitHub since 2026-12-28. The epic is #659, and SELF-T1 to SELF-T42 are #660 to #701 in the same order (SELF-T*n* is #*659 + n*). The issues on GitHub are the source of truth from now on. This file keeps the first text. #419 has its new text since the same day.

This file has the text of each GitHub issue that is necessary to make the compiler in AICore complete and ready for production. It follows the accepted decision, [The Way To A Self-Hosted Compiler](port-decision.md): the Rust compiler is ported part by part, and the frozen compiler in `compiler/aic/` is not the start.

## What Was Measured (2026-12-28)

| Fact | Value | Command |
|---|---|---|
| Rust compiler, all of `src/` | 299,840 lines, of them 1,176 unit tests | `find src -name '*.rs' \| xargs cat \| wc -l` |
| Largest parts | code generation 70,588, type check 42,061, contracts 28,850, ownership 18,769, parser 15,548, cost 8,897 | the same, for each folder |
| C runtime (stays in C) | 34,376 lines | `find src -name '*.c' -o -name '*.h'` |
| Frozen compiler | 44,132 lines, 5 commands | `find compiler -name '*.aic'` |
| Commands of `aic` | 45 | `enum` of commands in `src/main.rs` |
| AICore files in the repository | 865 | `git ls-files '*.aic'` |
| Test files in `tests/` | 129 files, 2,741 tests. 72 files call the Rust library, 57 only start the program | `grep -l "aicore::" tests/*.rs` |
| Things to be ready first (`port-decision.md`) | all closed: #558, #562, #565, #567, #568, #573, #574 | `gh issue view` |
| Version 1.0 | not tagged. The newest tag is `v0.1.0` | `git tag` |

Three gaps of the language are known before the work starts:

- A program cannot set the size of a stack. The Rust compiler runs on a thread with 64 MiB (`COMPILER_THREAD_STACK_BYTES`), because the parser and the type checker call themselves for each level of the source.
- A `Map` cannot be a value in a `Map` (`E1362`), and `map.get` returns a copy of the value. The Rust compiler has 1,892 uses of `BTreeMap`, many of them with a map or a large struct as the value.
- `aic` has no command that writes the tokens, and no option of `aic build` that writes only the LLVM text.

## Words Of This File

- **Reference:** the Rust compiler, `aic`.
- **Candidate:** the new compiler in AICore. Its proposed place is `compiler/aicc/`, and its program is `aicc` until it becomes `aic` (SELF-T36).
- **Corpus:** all inputs of the comparison (SELF-T2).
- **Equal:** the same bytes on standard output and standard error, and the same exit code, for one command and one entry of the corpus.
- **Ratchet list:** the list of pairs (command, entry of the corpus) that must be equal. An issue adds pairs. No change removes a pair without a reason in the commit message.
- **Ledger:** the file that names the state of each Rust file: not started, in work, equal, removed (SELF-T5).

## Rules For All Issues Of This List

1. The Definition of Done of `AGENTS.md` is valid for each issue. An issue is closed only when its pairs are on the ratchet list and `make ci` is green.
2. The candidate has the design of the reference: the same parts, the same order of steps, the same names where AICore allows it. A cleaner design waits until the reference is gone.
3. No part of the candidate knows a name of its own source, of a test or of a package. `make port-names-check` (SELF-T8) proves it.
4. A change of a Rust file with the state "equal" changes the candidate in the same commit. The ratchet list in `make ci` enforces that.
5. A gap of the language or of `std` becomes an issue of its own, with the general feature in the title and not the compiler. The rule "Language Features Only" of `AGENTS.md` is valid.
6. Windows is out of scope. The systems are `linux-x64` and `macos-arm64`.

## Order

| Phase | Milestone | Issues | Result |
|---|---|---|---|
| A | before S1 | SELF-T1 to SELF-T8 | The comparison works with a test compiler, and the known gaps are closed |
| B | S1 | SELF-T9 to SELF-T13 | Lexer and parser are equal. Decision: continue or stop |
| C | S2 | SELF-T14 to SELF-T21 | All diagnostics and the intermediate form are equal |
| D | S3 | SELF-T22 to SELF-T26 | The LLVM text is equal, and built programs behave the same |
| E | S4 | SELF-T27 to SELF-T32 | The candidate builds itself, and `make ci` passes with it |
| F | S5 | SELF-T33 to SELF-T42, then #419 | The candidate is `aic`. The Rust compiler is removed or kept by a decision |

Phases C and D can each have two or three sessions at the same time, because their issues touch different packages. All other issues go one after the other.

Sizes are those of the execution plan: S, M, L, XL.

---

## [EPIC SELF] A compiler for AICore that is written in AICore

Labels: `epic`, `self-host`.

The epic lists SELF-T1 to SELF-T42 and #419 with their state, and it links this file and `port-decision.md`. It is closed when #419 is closed.

---

## Phase A: Before S1

### [SELF-T1] Record the start of the port: place, names, numbers and rules

- **Milestone:** before S1. **Depends on:** nothing. **Size:** S.

**Problem.** `port-decision.md` says what is ported and in which order. It does not say where the new compiler is, how it is named, which numbers a gate has, and what a developer does when a change touches both compilers. It also says "after version 1.0", and version 1.0 is not tagged, although all seven technical conditions are closed.

**Scope.**

- A new record, `docs/selfhost/port-plan.md`, that completes `port-decision.md` and does not change its decision.
- The place `compiler/aicc/` and the program name `aicc`. The frozen compiler stays in `compiler/aic/` until SELF-T13.
- The owner decides when each phase can start: now, or after the tag `v1.0.0`. The record names the decision and its date.
- A number for each gate: time and peak memory of the candidate divided by those of the reference. Proposed: at most 3.0 for S1 (decided), 2.0 for S2 to S4, and 1.5 for the default in S5.
- The six rules of this file, and the form of the evidence in an issue.
- The rule for the roadmap issues changes from "Rust compiler only" to "Rust compiler, and the candidate where the ledger says `equal`": `AGENTS.md`, the issue template and the execution plan.

**Acceptance criteria.**

- [ ] `docs/selfhost/port-plan.md` is accepted by the owner, and `port-decision.md` and `docs/selfhost/README.md` link it.
- [ ] Each gate of S1 to S5 has a number for time and for memory, and a command that measures it.
- [ ] `AGENTS.md`, `.github/ISSUE_TEMPLATE/roadmap-task.md` and `docs/prod-readiness/execution-plan.md` have the new rule. `docs/roadmap.md` says what has started.
- [ ] The label `self-host` exists, and the epic lists all issues of this file.
- [ ] `make docs-check` passes.

**Out of scope.** Any code of the candidate.

### [SELF-T2] One corpus with all inputs of the comparison

- **Milestone:** before S1. **Depends on:** nothing. **Size:** M.

**Problem.** "Equal for all AICore files of this repository and for all wrong programs of the tests" has no list. The repository has 865 files, but most wrong programs are text inside 129 Rust test files and 1,176 unit tests. Nobody can give them to a second compiler.

**Scope.**

- The test helpers in `tests/support/` and the unit test helpers in `src/` write each source that they compile into a folder, when `AIC_RECORD_CORPUS=<folder>` is set. One entry is a file or a folder of a package, with the command line of the test.
- `make port-corpus` runs the tests with the variable, removes duplicates by checksum, and writes `tests/port/corpus/` and `tests/port/corpus.json`. Each entry has an identifier, its origin (file and test name), its kind (file, package, workspace) and the commands that the test used.
- All tracked `.aic` files are entries too, with their package when they have one.
- A check in `make ci` fails when a test compiles a source that is not in the corpus.

**Acceptance criteria.**

- [ ] `tests/port/corpus.json` has an entry for each tracked `.aic` file and for each source that a Rust test compiles. The issue names both counts.
- [ ] Two runs of `make port-corpus` on two computers give the same bytes.
- [ ] A new test with a new wrong program makes `make ci` fail until the corpus is updated. A test proves it.
- [ ] The corpus has no absolute path, no time and no name of a user.
- [ ] `docs/selfhost/port-plan.md` describes the corpus and how to update it.

**Out of scope.** Random programs (SELF-T34).

### [SELF-T3] The comparison of two compilers, with a list that only grows

- **Milestone:** before S1. **Depends on:** SELF-T2. **Size:** M.

**Problem.** Each gate of the port is "the same bytes". Without one tool for all gates, each milestone invents its own comparison, and partial work has no test. `scripts/selfhost/parity.py` compares only the first diagnostic code of 116 cases.

**Scope.**

- `scripts/port/equal.py`: it runs a reference command and a candidate command for pairs of (command, entry), and compares standard output, standard error and the exit code as bytes. It runs the pairs in parallel and writes a report as JSON.
- The ratchet list `tests/port/equal.json`. `make port-equal` checks all pairs of the list. `make port-equal-all` checks all pairs of the corpus and reports the share that is equal.
- A list of exceptions, `tests/port/exceptions.json`. Each exception has a reason and an issue. The tool fails when the list has more than a fixed number of entries (proposed: 20), because then the comparison proves nothing (`port-decision.md`, "When The Port Stops").
- For each pair, the report has the time and the peak memory of both compilers, and the two ratios for the whole run.
- Tests with small test compilers, as `tests/selfhost_parity_tests.rs` does today.

**Acceptance criteria.**

- [ ] With the reference on both sides, `make port-equal-all` reports 100 percent equal for the commands `check --json`, `ast --json` and `ir --emit json`. This proves that the reference gives the same bytes in two runs.
- [ ] A test compiler that differs in one byte of one pair makes the tool fail, and the message names the pair and shows the first different line.
- [ ] A pair that leaves the ratchet list makes `make ci` fail. A test proves it.
- [ ] `make port-equal` is a part of `make ci` and needs less than 2 minutes with an empty list.
- [ ] The report has the two ratios, and a limit for each ratio is an option of the tool.

**Out of scope.** Programs that the built executables run (SELF-T26).

### [SELF-T4] The reference writes each result between two parts as stable text

- **Milestone:** before S1. **Depends on:** SELF-T3. **Size:** M.

**Problem.** A part can be compared only when the reference can write its result. Today this is true for the syntax tree (`aic ast --json`) and the intermediate form (`aic ir --emit json`). It is not true for the tokens and for the LLVM text. For names, types, ownership, proofs and costs, the forms exist in parts.

**Scope.**

- A stable text form for each of these results, as a command or an option of the reference: tokens, syntax tree, diagnostics of `check` (text and JSON), resolved modules and names, ownership report, list of checks and what is believed without a proof, cost report, intermediate form, LLVM text for each optimization level.
- Each form has a version number, a fixed order of all lists and maps, and paths relative to the project.
- Hidden commands are allowed for forms that users do not need. The help text says that they are for the comparison.

**Acceptance criteria.**

- [ ] `docs/selfhost/port-interfaces.md` has a table: result, command, version of the form, milestone that uses it.
- [ ] For each form, two runs of the reference are equal for the whole corpus (`make port-equal-all` with the reference on both sides).
- [ ] The run in a second folder with another path gives the same bytes.
- [ ] `aic build` has an option that writes the LLVM text and starts no `clang`.
- [ ] A unit test for each new form, with a program that has an error.

**Out of scope.** A change of what the compiler does.

### [SELF-T5] A ledger for each Rust file, and tables that both compilers share

- **Milestone:** before S1. **Depends on:** SELF-T1. **Size:** M.

**Problem.** The port needs months. Nobody can say which Rust file has a partner in AICore, and a change of a ported file can go into one compiler only. The tables of the reference would also be written a second time by hand: 480 intrinsic functions, 567 names of runtime functions, the diagnostic codes with their texts, the keywords, and the tables of `src/std_policy.rs`.

**Scope.**

- `docs/selfhost/port-ledger.json`: each tracked file under `src/` has a state (`not-started`, `in-work`, `equal`, `removed`, `stays-in-rust`), the package of the candidate, and the issue. `make port-ledger-check` fails for a file without an entry. It replaces `docs/selfhost/rust-reference-retirement.v1.json` when SELF-T13 removes the old gates.
- A hidden command of the reference writes the tables as JSON. `scripts/port/tables.py` writes AICore source from it into `compiler/aicc/libs/tables/`. `make ci` fails when the generated files are old.
- A short report: lines of Rust in each state, and the share of the ratchet list.

**Acceptance criteria.**

- [ ] Each tracked file under `src/` has an entry. A new file without an entry makes `make ci` fail.
- [ ] A new diagnostic code in `src/diagnostic_codes.rs` without new generated files makes `make ci` fail. A test proves it.
- [ ] The generated AICore files pass `aic check` and `aic fmt --check`.
- [ ] `make port-status` prints the report.

**Out of scope.** The use of the tables (from SELF-T9 on).

### [SELF-T6] A program can give a thread a larger stack

- **Milestone:** before S1. **Depends on:** nothing. **Size:** S to M.

**Problem.** A recursion that is too deep ends an AICore program with exit code 70. A program cannot ask for more stack. The reference compiles on a thread with 64 MiB, and the tests in `tests/deep_code_tests.rs` need it. Each program that walks a deep tree has the same problem: a parser, a JSON reader, a search.

**Why a package cannot do it.** The size of a stack is set when the runtime creates the thread.

**Scope.**

- A function of `std.concurrent` that starts a task on a thread with a given stack size, and returns an error when the system refuses the size.
- The documentation says what the main thread has on each system.
- The message of a stack overflow stays as it is, also on such a thread.

**Acceptance criteria.**

- [ ] A program with a recursion of 200,000 levels ends with exit code 70 on a normal thread, and gives the right result on a thread with 256 MiB. Tested on Linux and macOS.
- [ ] A size that the system refuses is an `Err`, and no panic.
- [ ] `--asan` and `--tsan` runs of the test pass.
- [ ] `docs/reference/memory.md` ("Running out of stack") and `docs/std-api` describe the function. An example is in `examples/core/` and in `scripts/ci/examples.sh`.

### [SELF-T7] Read a value in a `Map` without a copy, and keep a `Map` in a `Map`

- **Milestone:** before S1. **Depends on:** nothing. **Size:** M to L.

**Problem.** A table of a compiler is a map from a name to a large value, often to another map. In AICore, `map.get` returns a copy, and a `Map` as a value is `E1362`. A program has to keep a `Vec` of maps and a map of indexes, and it copies each value that it reads.

**Why a package cannot do it.** `Map` is a part of the runtime, and the ownership rules are in the compiler.

**Scope.**

- First a measurement: a program with 100,000 entries of a struct with five `Vec` fields, read one million times, in AICore and in Rust. The issue records time and memory.
- A read that borrows the value for the time of a block or a closure, with the rules of `docs/reference/memory.md` for borrows.
- A `Map` or `Set` as a value of a `Map`, with a clear rule for the owner. If the measurement or the design shows that this is not possible without a change of the memory model, the issue ends with a record that says so, and with the pattern that the candidate uses instead.

**Acceptance criteria.**

- [ ] The measurement is in the issue, before and after.
- [ ] The read without a copy is at most 1.5 times slower than `BTreeMap::get` of Rust for the measured program.
- [ ] `map.get` keeps its meaning. No existing program changes.
- [ ] Wrong uses (a change of the map while a value is borrowed) are errors of `aic check` with a code of their own, and a test covers each.
- [ ] `docs/reference/maps-and-sets.md` has the new rules, and an example runs in CI.
- [ ] `make memory-fuzz`, `make examples-asan-check` and `make ownership-check` pass.

### [SELF-T8] The workspace of the candidate, with its rules and its first three libraries

- **Milestone:** before S1. **Depends on:** SELF-T1, SELF-T3, SELF-T5. **Size:** M.

**Problem.** The candidate needs a place that CI builds and tests from the first day, and rules that keep 200,000 lines readable. Three libraries are used by all parts: positions in a source, diagnostics, and a JSON writer that gives the same bytes as `serde_json`.

**Scope.**

- `compiler/aicc/` as a workspace: `libs/source`, `libs/diagnostics`, `libs/json_text`, `libs/tables` (SELF-T5) and `tools/aicc`.
- `aicc` has `--version` and refuses each other command with one fixed diagnostic.
- `make port-build` builds `aicc` with the reference, and `make port-test` runs `aic test` for each package. Both are parts of `make ci`.
- Rules that CI checks for all sources of the candidate: `aic fmt --check`, `aic check --warn-unused` without a finding, no function with more than a fixed number of lines (proposed: 150), and `make port-names-check`: no text of the candidate names a file, a function or a package of the repository.
- `libs/json_text` writes numbers, texts and nested values as `serde_json` does, in the short and in the long form.
- `libs/diagnostics` writes a diagnostic as text and as JSON as `src/diagnostics.rs` does.

**Acceptance criteria.**

- [ ] `make port-build` and `make port-test` pass on Linux and macOS in CI.
- [ ] A test gives 500 JSON values (texts with all escapes, numbers at the limits, floats, deep values) to `serde_json` and to `libs/json_text`, and the bytes are equal.
- [ ] A test compares 50 diagnostics of the reference with the output of `libs/diagnostics`, as text and as JSON.
- [ ] A source of the candidate that breaks one of the rules makes `make ci` fail. A test proves each rule.
- [ ] A build of `aicc` after a change of one file needs less than 30 seconds (`make cached-builds` has the case).

**Out of scope.** Lexer and parser.

---

## Phase B: S1, Lexer And Parser

### [SELF-T9] The lexer

- **Milestone:** S1. **Depends on:** SELF-T4, SELF-T8. **Size:** M.

**Problem.** The first part of the port. Rust source: `src/lexer.rs` and `src/lexer/` (2,757 lines).

**Scope.** `compiler/aicc/libs/lexer`, with all tokens, literals of all bases and widths, f-strings, comments, and all lexer errors (`E0001` to `E0003` and the others of the lexer). The command `aicc tokens`.

**Acceptance criteria.**

- [ ] `tokens` is equal for all entries of the corpus, also for those with errors. The pairs are on the ratchet list.
- [ ] The files of `tests/fuzz/corpus` and `tests/fuzz/regressions` are equal too, and no input ends `aicc` with a panic.
- [ ] Time and memory ratio for the whole corpus are in the issue.
- [ ] The unit tests of `src/lexer.rs` exist as tests of the package, and `aic test` runs them.
- [ ] The ledger says `equal` for the files of the lexer.

### [SELF-T10] The syntax tree and `ast --json`

- **Milestone:** S1. **Depends on:** SELF-T8. **Size:** M.

**Problem.** Rust source: `src/ast.rs`, `src/ast_types.rs` (2,013 lines). The JSON of the tree comes from `serde`, so the order and the names of the fields are a part of the form.

**Scope.** `compiler/aicc/libs/ast` with all nodes, and a writer for the JSON of each node. The writer is generated from a description of the nodes, or written by hand, but one test proves that no node and no field is missing.

**Acceptance criteria.**

- [ ] For each kind of node and each variant, a test compares the JSON of the reference with the JSON of the candidate.
- [ ] A new field in `src/ast.rs` without the same change in the candidate makes `make ci` fail.
- [ ] The size of a node in memory is measured for the ten most frequent kinds and compared with Rust. A node that is more than 2 times larger has an issue.

### [SELF-T11] The parser, with all parse errors

- **Milestone:** S1. **Depends on:** SELF-T6, SELF-T9, SELF-T10. **Size:** L.

**Problem.** Rust source: `src/parser.rs` and `src/parser/` (15,548 lines). The parser also continues after an error, limits the depth of the source, and proposes corrections for forms of other languages (#552).

**Scope.** `compiler/aicc/libs/parser` and the command `aicc ast --json`. All items, statements, expressions, patterns, types, attributes and contracts. The same recovery after an error, the same limits of depth (`src/parser/levels.rs`), the same help texts and fixes.

**Acceptance criteria.**

- [ ] `ast --json` is equal for all entries of the corpus. All pairs are on the ratchet list.
- [ ] The diagnostics of the parser are equal as text and as JSON for all entries with a parse error, with all codes, spans, help texts and fixes.
- [ ] The cases of `tests/deep_code_tests.rs` give the same result with the candidate.
- [ ] `docs/grammar.ebnf`: each rule has at least one entry of the corpus. The issue lists the rules that had none, and adds entries.
- [ ] No input of the fuzz corpus ends `aicc` with a panic or with exit code 70.

### [SELF-T12] The gate of S1: measure, and decide to continue or to stop

- **Milestone:** S1. **Depends on:** SELF-T7, SELF-T11. **Size:** S.

**Problem.** `port-decision.md` makes S1 the test of the whole plan. The decision needs numbers, and it needs to be written down.

**Scope.**

- Measure `tokens` and `ast --json` for the whole corpus and for the five largest files, on Linux and macOS: time, peak memory, and the size of `aicc`.
- For a ratio above the limit, find the cause with a profile, and name the planned change of the compiler or of `std` that corrects it.
- A record `docs/selfhost/s1-result.md` with the numbers, the list of gaps that S1 found (each with its issue), the number of exceptions, and the decision of the owner: continue, or stop as `port-decision.md` describes.

**Acceptance criteria.**

- [ ] The time ratio is at most 3.0, or the record names the change that brings it there and the owner accepts it.
- [ ] The list of exceptions is empty for S1.
- [ ] `make port-equal` in CI has a limit for the two ratios, so a slower candidate fails.
- [ ] The record is accepted, and `docs/roadmap.md` says what comes next.
- [ ] If the decision is "stop": #419 is closed as "not planned", the tests of S1 stay as tests of the reference, and the other issues of this file are closed with a link to the record.

### [SELF-T13] Remove the frozen compiler and its gates

- **Milestone:** S1. **Depends on:** SELF-T12 with the decision "continue". **Size:** M.

**Problem.** Decision 4 of `port-decision.md`: the frozen compiler is deleted when S1 passes. It costs time in each `make ci` (`test-selfhost`, `selfhost-frozen-check`, `selfhost-retirement-audit`) and a CI job of more than half an hour.

**Scope.** Remove `compiler/aic/`, `scripts/selfhost/`, `tests/selfhost/`, `tests/selfhost_parity_tests.rs`, `src/selfhost_mode.rs`, the `selfhost-*` targets of the `Makefile`, the job `Self-Host Bootstrap`, the modes `selfhost`, `supported` and `default` of `--compiler-mode`, and the documents of the frozen compiler in `docs/selfhost/`. The ledger of SELF-T5 takes the role of the retirement inventory. The diagnostic codes of the frozen compiler (`E5101`, `E5102`, `E5200`, `E5202`) go the way that the catalog demands for a removed code.

**Acceptance criteria.**

- [ ] `rg -n "aic_selfhost|selfhost-bootstrap|compiler/aic/"` finds only the change log and the records of decisions.
- [ ] `make ci` passes, and the issue names how much shorter it is.
- [ ] `docs/cli-contract.md` and the help text of `aic` have no removed mode. A removed mode gives an error that names the record.
- [ ] `CHANGELOG.md` has the removal. #419 has a comment with the new evidence (the ledger).
- [ ] All links of `docs/` work (`make docs-check`).

---

## Phase C: S2, Names, Types, Ownership, Contracts, Intermediate Form

Each issue of this phase adds its diagnostics to the ratchet list in this way: a pair (`check --json`, entry) goes on the list when all diagnostics of this entry come from parts that are ported. SELF-T21 adds all the others.

### [SELF-T14] Packages, modules and names for `check`

- **Milestone:** S2. **Depends on:** SELF-T13. **Size:** L.

**Problem.** Rust source: `src/package_loader.rs`, `src/project.rs`, `src/project_root.rs`, `src/resolver.rs`, `src/std_policy.rs`, `src/std_names.rs`, `src/type_names.rs` and the parts of `src/driver.rs` that load a program (about 7,700 lines). Without them, the candidate can read only one file.

**Scope.** Find the root of a project, read `aic.toml` and `aic.lock`, load the packages of a program from folders and from the cache of git packages (the fetch is SELF-T28), load `std`, resolve imports and names, apply the visibility rules and the rules of `std_policy`. The command `aicc check` with the diagnostics of these parts, and the form "resolved modules and names" of SELF-T4.

**Acceptance criteria.**

- [ ] The form "resolved modules and names" is equal for all entries of the corpus.
- [ ] All diagnostics of these parts (the `E21xx` codes, and the codes for imports and visibility) are equal for the entries that have them.
- [ ] `std` is embedded in `aicc` in the same way as in `aic`, and `AIC_STD_ROOT` has the same effect.
- [ ] A workspace and a package with a git dependency in the cache are entries of the corpus and are equal.

### [SELF-T15] Type check 1: declarations, generics, traits and associated types

- **Milestone:** S2. **Depends on:** SELF-T14. **Size:** XL.

**Problem.** Rust source: the declaration parts of `src/typecheck.rs` and `src/typecheck/` (42,061 lines for the whole type check), `src/associated_types.rs`, `src/core_traits.rs`, `src/type_params.rs`, `src/default_values.rs`.

**Scope.** The representation of types, structs, enums, aliases, constants, traits, `impl` blocks, bounds, default methods, derive, associated types and constants, `dyn` and its rules, and all diagnostics of these parts.

**Acceptance criteria.**

- [ ] All entries of the corpus whose diagnostics come only from the parts up to this issue are equal with `check --json`, and are on the ratchet list. The issue names the count.
- [ ] The unit tests of the Rust files for these parts exist as tests of the candidate.
- [ ] The time ratio of `check` for `std` is in the issue.

### [SELF-T16] Type check 2: expressions, patterns, closures and inference

- **Milestone:** S2. **Depends on:** SELF-T15. **Size:** XL.

**Problem.** The largest part of `src/typecheck.rs`, with `src/match_usefulness.rs`, `src/parameter_modes.rs`, `src/projection.rs` and `src/diagnostic_reasoning.rs`.

**Scope.** All expressions and statements, inference of local types and of generic arguments, integer literals and their widths, patterns and the check that a `match` is complete, closures and function values, methods and their lookup, `?` and `IntoError`, f-strings, ranges and iterators, and the reasons that a diagnostic shows.

**Acceptance criteria.**

- [ ] The ratchet list has all entries whose diagnostics come only from the parts up to this issue. The issue names the count.
- [ ] `tests/golden/` (40 cases) and the catalog `docs/errors/catalog.md` (each trigger and each fix) give equal results with the candidate.
- [ ] The cases of `tests/check_build_parity_tests.rs` are equal.

### [SELF-T17] Type check 3: effects, capabilities, totality, constants and unused code

- **Milestone:** S2. **Depends on:** SELF-T16. **Size:** L.

**Problem.** Rust source: `src/effects.rs`, `src/fn_effects.rs`, `src/effect_names.rs`, `src/totality.rs`, `src/const_eval.rs`, `src/unused_analysis.rs`, `src/unstable.rs`, `src/trust.rs`, `src/panic_setting.rs`, `src/diag_fixes.rs` and the language versions of ADR 0005.

**Scope.** Effects and capabilities with effect variables, `total fn`, evaluation of constants with exact integers of 128 bits, warnings for unused items in all files of a project, unstable features, `panic = "deny"`, `#[no_panic]`, the rules for each language version, and the automatic fixes of all diagnostics up to here.

**Acceptance criteria.**

- [ ] `check --json` and `check --warn-unused --json` are equal for all entries whose diagnostics come from the parts up to this issue.
- [ ] The fixes in the JSON of each diagnostic are equal: the same spans and the same new text.
- [ ] A package with `language = 1` and one without the key are equal.

### [SELF-T18] Ownership

- **Milestone:** S2. **Depends on:** SELF-T16. Can go at the same time as SELF-T17. **Size:** XL.

**Problem.** Rust source: `src/ownership.rs`, `src/ownership/`, `src/last_use.rs`, `src/alias_scope.rs`, `src/list_room.rs` (21,709 lines). The result decides where a program frees memory, so a difference is a memory fault in a built program and not only a different message.

**Scope.** Moves, borrows, last uses, values with one owner, `drop`, `must_end`, the effects of a release, the capacity of lists (#596), and the versioned ownership report (#578).

**Acceptance criteria.**

- [ ] The ownership report is equal for all entries of the corpus.
- [ ] All ownership diagnostics are equal.
- [ ] All programs of `make memory-fuzz` (fixed seed) are equal in the report. The issue names their count.
- [ ] `make ownership-check` passes with the report of the candidate.

### [SELF-T19] Contracts and proofs

- **Milestone:** S2. **Depends on:** SELF-T17. Can go at the same time as SELF-T18. **Size:** XL.

**Problem.** Rust source: `src/contracts.rs`, `src/contracts/` (28,850 lines), `src/condition_ranges.rs`, `src/quantifiers.rs`, `src/intrinsic_verifier.rs`. The solver works with intervals, in rounds, on several threads, and it starts `z3` when the program is installed.

**Scope.** `requires`, `ensures`, invariants, the proofs with intervals and lengths (#608 to #610), the trial of contracts for functions without effects (#586), `--show-checks`, `--trust`, the contracts of `extern` functions, and the use of `z3` (#615) with a list of arguments. The result must not depend on the number of threads.

**Acceptance criteria.**

- [ ] `check --show-checks --json` and `check --trust --json` are equal for all entries of the corpus.
- [ ] The result is equal with 1 thread and with 8 threads. A test proves it.
- [ ] `make proofs-check`, `make checks-gate` and `make solver-check` pass with the candidate.
- [ ] With `z3` and without `z3`, the output is equal to the reference in the same state.
- [ ] The time ratio for the 20 entries with the longest proofs is in the issue.

### [SELF-T20] The cost model

- **Milestone:** S2. **Depends on:** SELF-T18. **Size:** L.

**Problem.** Rust source: `src/cost.rs` and `src/cost/` (8,897 lines), ADR 0004.

**Scope.** Costs for each function across calls and cleanup, the comparison of two reports, the evidence for agents (#584), and the two cost checks.

**Acceptance criteria.**

- [ ] The cost report and the comparison of two reports are equal for all entries of the corpus and for the cases of `tests/cost_model/`.
- [ ] `make cost-summary` gives the same numbers with the candidate.

### [SELF-T21] The intermediate form, and the gate of S2

- **Milestone:** S2. **Depends on:** SELF-T17 to SELF-T20. **Size:** L.

**Problem.** Rust source: `src/ir.rs`, `src/ir_builder.rs`, `src/ir_builder/`, `src/template_lowering.rs`, `src/mangle.rs` (about 4,400 lines). After this issue, the candidate does all of `aic check`.

**Scope.** The intermediate form with its identifiers (`docs/id-allocation.md`), `aicc ir --emit json` and `--emit text`, `ir-migrate`, and the gate.

**Acceptance criteria.**

- [ ] `ir --emit json` is equal for all entries of the corpus, and the output passes the schema of `docs/ir-schema.md`.
- [ ] `check`, as text and as JSON, with each option that changes the output, is equal for **all** entries of the corpus. The ratchet list has them all.
- [ ] The list of exceptions has at most 20 entries, each with an issue.
- [ ] Time and memory ratio of `check` are at most the number of SELF-T1 for: the whole corpus, `std`, and the candidate itself.
- [ ] `aicc check compiler/aicc` reports no error: the candidate accepts its own source.
- [ ] A record `docs/selfhost/s2-result.md` has the numbers.

---

## Phase D: S3, Code Generation

`src/codegen/` has 60 files. The issues name the largest ones. The ledger of SELF-T5 gives each file to one of the four issues before SELF-T22 starts.

### [SELF-T22] Code generation 1: functions, values, control flow and memory

- **Milestone:** S3. **Depends on:** SELF-T21. **Size:** XL.

**Problem.** Rust source: `src/codegen/mod.rs`, `generator_core.rs`, `generator_control_flow.rs`, `generator_memory.rs` and the layout of enums (about 24,000 lines of the 70,588 in `src/codegen/`).

**Scope.** The LLVM text of a module: types, constants, functions, calls, all integer and float operations with their checks, `if`, `match`, loops, `break` with a value, tail calls, structs, enums as large as their largest variant, tuples, `Box`, references, and the release of values where the ownership part says so.

**Acceptance criteria.**

- [ ] The LLVM text at `-O0` is equal for all entries of the corpus that use only these parts. The issue names the count.
- [ ] A program that adds two numbers builds with `aicc`, runs, and overflows with the same message and exit code as with `aic`.
- [ ] The order of all functions, types and names in the text does not depend on a hash or on a thread. Two runs are equal.

### [SELF-T23] Code generation 2: generics, traits, closures, collections and texts

- **Milestone:** S3. **Depends on:** SELF-T22. **Size:** XL.

**Problem.** Rust source: `generator_traits.rs`, `generator_collections.rs`, `generator_string_math.rs`, the instances of generic functions, closures and `dyn` values (about 15,000 lines).

**Scope.** One instance for each use of a generic function, trait methods and `dyn` calls, closures with their captured values, `Vec`, `Map`, `Set`, `Deque`, `String`, `Bytes`, `Char`, inline access (#565), f-strings, iterators, `Option` and `Result` with `?`.

**Acceptance criteria.**

- [ ] The LLVM text at `-O0` is equal for all files of `examples/core/` and `examples/data/`.
- [ ] The built programs of `make examples-run` give the same output and exit code with both compilers.

### [SELF-T24] Code generation 3: the intrinsic functions of `std`

- **Milestone:** S3. **Depends on:** SELF-T22. Can go at the same time as SELF-T23. **Size:** XL.

**Problem.** Rust source: `generator_io.rs`, `generator_fs_env.rs`, `generator_net_tls_buffer.rs`, `generator_json_regex.rs`, `generator_concurrency.rs` (15,603 lines). The frozen compiler knew none of the 480 intrinsic functions.

**Scope.** All intrinsic functions, taken from the generated tables of SELF-T5: input and output, files, environment, processes, time, random numbers, network, TLS, buffers, JSON, regular expressions, tasks, channels, locks, async. Each one calls the same function of the C runtime with the same arguments.

**Acceptance criteria.**

- [ ] Each intrinsic function of the generated table has its code in the candidate. A test fails for a function that is missing, and for one that the table no longer has.
- [ ] The LLVM text at `-O0` is equal for all files of `std/` and of `examples/io/`, `examples/crypto/` and `examples/interop/`.
- [ ] `make intrinsic-placeholder-guard` passes for the sources of the candidate.
- [ ] The built programs of `make examples-run` for these folders give the same output with both compilers.

### [SELF-T25] Code generation 4: options and targets

- **Milestone:** S3. **Depends on:** SELF-T23, SELF-T24. **Size:** L.

**Problem.** A build has options that change the text: `-O0` to `-O3`, `--release`, debug information with files, lines and variables (#567), only reachable functions (#562), `internal`, sanitizers, counters for memory, coverage, the kind of the result (program, object, library), and `--target`.

**Scope.** All options of `aic build` and `aic run` that change the LLVM text, and all targets that the reference accepts on Linux and macOS, with WebAssembly.

**Acceptance criteria.**

- [ ] `docs/selfhost/port-interfaces.md` lists each option and target. For each one, the LLVM text is equal for the whole corpus, or for a named part of at least 100 entries when the whole corpus needs more than 30 minutes.
- [ ] `make debugger-check` passes with a program that the candidate built.
- [ ] `tests/dead_code_tests.rs` and `tests/debug_info_tests.rs` pass with the candidate.

### [SELF-T26] The link step, and the gate of S3

- **Milestone:** S3. **Depends on:** SELF-T25. **Size:** L.

**Problem.** Rust source: `src/codegen/objects.rs`, `src/codegen/parts.rs`, `src/toolchain.rs`, `src/build_cache.rs`, `src/build.rs`, and the C runtime that `aic` carries in itself. After this issue, `aicc build` gives a program without the reference.

**Scope.** Find and check `clang`, write the C runtime or use the prepared one (#566), compile the parts in parallel, reuse the results of the last build (#574) with the same keys, link with the same arguments, optimization across the runtime. `clang` starts with a list of arguments (#558). The gate.

**Acceptance criteria.**

- [ ] The LLVM text is equal for all entries of the corpus at each level, and all pairs are on the ratchet list.
- [ ] The arguments of each `clang` call are equal for both compilers. A hidden option prints them.
- [ ] For each entry of the corpus that has a `main`, the program of the candidate and the program of the reference give the same output, the same exit code and the same files: `make port-run-equal`.
- [ ] `cargo test --test execution_tests`, with the candidate as the compiler, passes.
- [ ] `make examples-leak-check`, `examples-asan-check` and `examples-tsan-check` pass with programs of the candidate.
- [ ] `make cached-builds` passes with the candidate: a second build reuses the results.
- [ ] Time and memory ratio of `build` are at most the number of SELF-T1. A record `docs/selfhost/s3-result.md` has the numbers.

---

## Phase E: S4, The Program And The Bootstrap

### [SELF-T27] The command line: `check`, `build`, `run`, `ast`, `ir`

- **Milestone:** S4. **Depends on:** SELF-T26. **Size:** L.

**Problem.** `aic` reads its command line with the Rust library `clap`. The help texts, the errors for a wrong option and the exit codes are a contract (`docs/cli-contract.md`, `src/cli_contract.rs`). `std.args` left `std` with #559, so the candidate needs its own reader.

**Scope.** A reader for the command line in `compiler/aicc/libs/cli`, written for the candidate and not for `std`. The five commands with all their options, the environment variables that `aic` reads, colours and the check for a terminal, `--json` everywhere, the exit codes, and `run` with the exit code of the program (#538).

**Acceptance criteria.**

- [ ] `--help` of the program and of the five commands is equal to the reference.
- [ ] 200 wrong command lines (unknown option, missing value, two options that exclude each other) give equal output and exit code. The cases are files in `tests/port/cli/`.
- [ ] `scripts/ci/cli-smoke.sh` passes with `aicc` for these commands.
- [ ] The cases of `tests/e7_cli_tests.rs` for these commands pass with `aicc`.

### [SELF-T28] Packages: manifest, lock file, git dependencies and language versions

- **Milestone:** S4. **Depends on:** SELF-T27. **Size:** L.

**Problem.** Rust source: `src/package_workflow.rs`, `src/package_workflow/`, `src/package_git.rs`, `src/package_git/`, `src/package_registry.rs`, `src/migration.rs`, `src/migration/` (about 7,700 lines).

**Scope.** `aic lock`, `aic pkg`, `aic init`, `aic setup`, `aic cache`, `aic migrate`: fetch a git dependency with the installed `git`, the cache for all projects, `--offline`, checksums with SHA-256, one version of each package, and the check `aic = ">=..."`.

**Acceptance criteria.**

- [ ] `aic.lock` from the candidate has the same bytes as from the reference, for each package of `scripts/ci/packages.txt`.
- [ ] `make packages-check` passes with the candidate.
- [ ] `tests/check_package_tests.rs` and the package tests of `tests/e7_*` pass with the candidate.
- [ ] An address of a repository cannot start another command. The test of the reference runs with the candidate.

### [SELF-T29] `aic test`

- **Milestone:** S4. **Depends on:** SELF-T27. Can go at the same time as SELF-T28. **Size:** L.

**Problem.** Rust source: `src/test_harness.rs`, `src/test_program.rs`, `src/test_program/`, `src/attr_test_runner.rs`, `src/property_test_runner.rs`, `src/test_jobs.rs`, `src/test_suite.rs`, `src/test_functions.rs`, `src/program_tests.rs`, `src/coverage.rs`, `src/allocation_limit.rs`, `src/count_memory.rs` (about 5,700 lines). The candidate tests itself with this command.

**Scope.** All kinds of tests (`#[test]`, `#[should_panic]`, property tests, doc tests, golden, compile-fail), jobs in parallel, limits for memory and time, filters, the report as text and JSON, and coverage.

**Acceptance criteria.**

- [ ] `test --json` is equal for all packages of `examples/test/` and for the tests of `std`.
- [ ] The order of the report does not depend on the number of jobs.
- [ ] `make std-doc-check` passes with the candidate.
- [ ] `aicc test` runs all tests of `compiler/aicc/`, with the same results as `aic test`.

### [SELF-T30] The tests of the repository run with either compiler

- **Milestone:** S4. **Depends on:** SELF-T27. **Size:** XL.

**Problem.** The gate of S4 is "all tests of `make ci` pass with the new compiler". 57 test files start the program, and they find it through `tests/support/mod.rs`. 72 test files and 1,176 unit tests call functions of the Rust library, so no other compiler can run them. When the reference goes away, their knowledge goes away too.

**Scope.**

- `AIC_UNDER_TEST=<program>` makes all tests that start the program use this program. The scripts of `scripts/ci/` and the targets of the `Makefile` take the same variable.
- A table `docs/selfhost/port-tests.json` with each test of the 72 files and each unit test: `program` (it can run as a test of the program), `ported` (it is a test of a package of the candidate, with its name), `covered` (the ratchet list has the same case, with the pair), or `rust-only` (it tests a Rust detail, with a reason).
- Change the tests of the kind `program` so that they start the program.

**Acceptance criteria.**

- [ ] Each test has a row, and a new test without a row makes `make ci` fail.
- [ ] No row has the state `rust-only` without a reason, and the owner has accepted the list of reasons.
- [ ] `AIC_UNDER_TEST=target/aic cargo test --locked` passes, with the reference as the program. This proves the change of the helpers.
- [ ] The count of tests of each state is in the issue.

### [SELF-T31] The candidate builds itself: three stages with equal bytes

- **Milestone:** S4. **Depends on:** SELF-T28, SELF-T29. **Size:** M.

**Problem.** A compiler that builds itself must prove that the result is stable: the reference builds stage 1, stage 1 builds stage 2, stage 2 builds stage 3, and stage 2 and stage 3 are the same bytes.

**Scope.** `make port-bootstrap` with a report as JSON (time, memory and size of each stage, checksums). A CI job for Linux and macOS. Limits for time, memory and size in a file, as `docs/selfhost/bootstrap-budgets.v1.json` had them.

**Acceptance criteria.**

- [ ] Stage 2 and stage 3 are equal bytes on Linux and on macOS, without a step that removes parts of the files.
- [ ] Stage 1 and stage 2 give equal LLVM text for the source of the candidate.
- [ ] Two builds in two folders with different paths give equal bytes.
- [ ] The whole bootstrap needs at most 20 minutes in CI, and the issue has the numbers.
- [ ] `make port-names-check` passes: the candidate knows no name of its own source.
- [ ] A changed limit needs a reason in the commit message. A test of the script proves that a missing number fails.

### [SELF-T32] The gate of S4: `make ci` with the candidate

- **Milestone:** S4. **Depends on:** SELF-T30, SELF-T31. **Size:** L.

**Problem.** Until now, each part was compared alone. The gate proves that the candidate does the work of `aic` in all checks of the project.

**Scope.** `make ci AIC_UNDER_TEST=<stage 2>` for each target that needs only the thirteen commands of S4. A target that needs another command uses the reference for that command, and the issue lists these targets. A CI job runs the gate on each push to `main`.

**Acceptance criteria.**

- [ ] All these targets pass with stage 2 on Linux and macOS. The list of targets that still use the reference is in `docs/selfhost/s4-result.md`.
- [ ] `make memory-soak`, `make memory-speed` and `make program-speed` give results inside their limits with programs of the candidate.
- [ ] The packages of `scripts/ci/packages.txt` build and pass their tests with the candidate.
- [ ] The list of exceptions of the comparison has at most 20 entries.
- [ ] The record has time and memory ratio for the whole run.

---

## Phase F: S5, Production

### [SELF-T33] An error inside the compiler is a clear message, and limits are tested

- **Milestone:** S5. **Depends on:** SELF-T32. **Size:** M.

**Problem.** The reference catches a panic inside itself (`src/driver.rs`) and reports it. In the candidate, a panic, a stack overflow or the end of the memory is a fault of an AICore program. A user must get a message that says "this is a fault of the compiler", with what to report, and no half-written file.

**Scope.** One place that catches a panic of the candidate and writes a diagnostic with a code, the version, the command, and a stack trace with files and lines. The same for exit code 70 and for the end of the memory, as far as the runtime allows it. Output files are written to a temporary name and renamed at the end. Limits for the depth and the size of a source give a diagnostic and no fault.

**Acceptance criteria.**

- [ ] A hidden option makes the candidate panic in each phase. The output has the code, the phase and a stack trace, and the exit code is the one of the reference.
- [ ] After each such fault, no output file and no entry of the build cache exists that a later build would use.
- [ ] A source with 100,000 nested brackets, a file of 100 MB, and a function with 50,000 statements give a diagnostic or a correct result, as with the reference.
- [ ] `docs/debugging.md` says how to report a fault of the compiler and how to debug the candidate.

### [SELF-T34] Random programs through both compilers, each night

- **Milestone:** S5. **Depends on:** SELF-T32. **Size:** M.

**Problem.** The corpus has the programs that somebody wrote. Users write others. A difference that the corpus does not show must be found before a user finds it.

**Scope.** A nightly job gives both compilers the programs of `make memory-fuzz-nightly`, of `scripts/ci/proof-fuzz.py`, and changed copies of the corpus (removed tokens, swapped lines, changed literals). It compares `check --json` and the LLVM text, and it runs the built programs. Each difference becomes a file in `tests/port/regressions/` and an issue.

**Acceptance criteria.**

- [ ] The job runs at least 20,000 programs each night on Linux, with a seed in the report.
- [ ] A difference that is put in on purpose (a changed text of one diagnostic) is found by the job. A test proves it.
- [ ] Seven nights in a row without a difference and without a crash of the candidate.
- [ ] All files of `tests/port/regressions/` are entries of the corpus.

### [SELF-T35] The speed and the memory of the compiler have a gate

- **Milestone:** S5. **Depends on:** SELF-T32. **Size:** L.

**Problem.** A compiler that is correct but two times slower is not ready to be the default. The goal of the project is the speed of Rust.

**Scope.** `make port-speed`: time and peak memory of `check`, of a debug build and of a release build, for five programs: `std`, the largest example, the generated program of 18,000 lines, the largest package of `scripts/ci/packages.txt`, and the candidate itself. The same after a change of one file (reuse of the last build). The nightly job `nightly-speed.yml` records the numbers and fails above the limits. For each ratio above the limit: a profile, the cause, and a correction in the candidate, in `std` or in the code generation.

**Acceptance criteria.**

- [ ] Each ratio is at most the number that SELF-T1 names for the default (proposed: 1.5), on Linux and macOS.
- [ ] A debug build of the candidate after a change of one file needs at most 30 seconds.
- [ ] The numbers of seven nights are in the report, and none is above the limit.
- [ ] Each correction that changed the language or `std` has its own issue with the general feature in the title.

### [SELF-T36] A release with both compilers, and the candidate as the default

- **Milestone:** S5. **Depends on:** SELF-T33, SELF-T34, SELF-T35. **Size:** L.

**Problem.** `port-decision.md` asks for one release with both compilers and no reported difference. A user needs a way back with one option, and a way to report a difference.

**Scope.**

- The release has both programs. The thirteen commands of S4 use the candidate: `check`, `build`, `run`, `test`, `ast`, `ir`, `ir-migrate`, `lock`, `pkg`, `init`, `setup`, `cache` and `migrate`. `--compiler-mode reference` and `AIC_COMPILER_MODE=reference` use the Rust compiler for one command or for all. The other commands use the Rust compiler until SELF-T37 to SELF-T39 are done.
- `aic --version` names both compilers. `aic check --compare` runs both and prints a difference in a form that a user can put into an issue.
- The release workflow runs its checks for both modes, and the packages build in both modes.
- An issue template "The two compilers differ".

**Acceptance criteria.**

- [ ] A release candidate passes `release-check` in both modes on `linux-x64` and `macos-arm64`.
- [ ] `--compiler-mode reference` gives the old behaviour for each of the thirteen commands. A test proves each.
- [ ] One published release with the candidate as the default. In the 30 days after it, or until the next release if that is later, no open issue reports a difference.
- [ ] `CHANGELOG.md`, `docs/release/matrix.md`, `docs/cli-contract.md` and `docs/release/verify-download.md` describe the two modes.
- [ ] A difference that a user reports becomes an entry of the corpus before its issue is closed.

### [SELF-T37] Decide the place of each other command, and port the formatter and the tools for documents and diagnostics

- **Milestone:** S5. **Depends on:** SELF-T32. Can go at the same time as SELF-T33 to SELF-T36. **Size:** XL.

**Problem.** `aic` has 45 commands. The candidate has thirteen after S4. `port-decision.md` says that the others "come last, or stay in Rust". While one of them uses the Rust front end, the Rust compiler cannot go away.

**Scope.**

- A table in `docs/selfhost/port-plan.md` with each command: port, remove, or stay in Rust as a program of its own. The owner accepts it.
- Port: `fmt` (`src/formatter.rs`, `src/formatter/`, 5,804 lines), `doc`, `explain`, `diag`, `grammar`, `std-compat`, `verify-intrinsics`, `suggest`, `suggest-effects`, `suggest-contracts`, `validate-call`, `validate-type`, `contract`, `bench`, `metrics`, and the SARIF output.

**Acceptance criteria.**

- [ ] The table is accepted, and each command has a row.
- [ ] `fmt` gives equal bytes for all entries of the corpus, and a second run changes nothing.
- [ ] Each ported command is equal for the corpus or for the cases of its tests, and its pairs are on the ratchet list.
- [ ] `make docs-check` and `make std-doc-check` pass with the candidate.

### [SELF-T38] Port the commands for agents

- **Milestone:** S5. **Depends on:** SELF-T37. **Size:** XL.

**Problem.** Rust source: `src/context_query.rs`, `src/symbol_query.rs`, `src/patch_protocol.rs`, `src/review.rs`, `src/semantic_diff.rs`, `src/behavior_diff.rs`, `src/impact.rs`, `src/synthesize.rs`, `src/testgen.rs`, `src/scaffold.rs`, `src/checkpoint.rs`, `src/session.rs` and their folders (about 28,000 lines).

**Scope.** `context`, `query`, `symbols`, `patch`, `review`, `diff`, `impact`, `synthesize`, `testgen`, `scaffold`, `coverage`, `checkpoint`, `session`.

**Acceptance criteria.**

- [ ] The output of each command is equal for the cases of its test files, and the pairs are on the ratchet list.
- [ ] `make agent-tasks-check` and `make agent-pairs-check` pass with the candidate.
- [ ] `docs/agent-tooling/` needs no change, or the change is in the same commit.

### [SELF-T39] Port the commands that stay running: `lsp`, `daemon`, `repl`, `debug`

- **Milestone:** S5. **Depends on:** SELF-T37. Can go at the same time as SELF-T38. **Size:** XL.

**Problem.** Rust source: `src/lsp.rs`, `src/lsp_names.rs`, `src/lsp/`, `src/daemon.rs`, the REPL in `src/main.rs`, and the debug adapter (about 14,000 lines). These programs run for hours, so memory that grows is a fault here and not in a short `check`.

**Scope.** The four commands with all requests that the reference answers. The VS Code extension itself does not change.

**Acceptance criteria.**

- [ ] A recorded session for each command (requests and answers as files) gives equal answers with the candidate. The sessions cover each kind of request that `docs/ide-integration.md` names.
- [ ] A session with 10,000 changes of a file of 2,000 lines ends with a peak memory of at most 1.5 times the one of the reference, and the memory does not grow in the last half.
- [ ] The answer time for completion and for diagnostics after a change is at most 1.5 times the one of the reference.
- [ ] The tests of `tools/vscode-aic` pass with the candidate as the server.

### [SELF-T40] Build AICore from a release, without `cargo`

- **Milestone:** S5. **Depends on:** SELF-T36. **Size:** M.

**Problem.** When the Rust compiler is gone, the source of `aic` can be built only by an `aic`. A new developer, a CI job and a packager need one command that gets a trusted older `aic` and builds the new one.

**Scope.**

- A file `bootstrap/seed.json` with the version of the release that builds this source, and the checksum of its file for each system.
- `make bootstrap`: download the seed, check the checksum and the attestation of GitHub, build stage 1, stage 2 and stage 3, compare stage 2 and stage 3, and install stage 2.
- The rule: version N builds with version N-1, and a release changes the seed. A document shows the chain back to the last version that `cargo` built.
- A way without the network: `make bootstrap SEED=<file>`.

**Acceptance criteria.**

- [ ] On a new machine with only `git`, `make`, `python3` and `clang` (a CI job on Linux and on macOS), `make bootstrap` gives an `aic` that passes `make ci-fast`.
- [ ] A seed with a wrong checksum stops the build before it runs the file.
- [ ] The release workflow builds the release with the seed, and the result has the same bytes as stage 3 of a second build on another runner.
- [ ] `docs/local-machine-setup.md` and `CONTRIBUTING.md` have the new first steps.

### [SELF-T41] CI and the release without `cargo`

- **Milestone:** S5. **Depends on:** SELF-T38, SELF-T39, SELF-T40. **Size:** L.

**Problem.** `make ci` starts with `cargo fmt`, `cargo clippy` and `cargo test`. The release has a list of Rust packages (`sbom`), the licenses of Rust libraries, and a check of `Cargo.lock`. All of them need a partner or a removal before the Rust compiler can go.

**Scope.**

- `make ci` runs with the candidate alone: its tests with `aic test`, the ratchet list replaced by the tests that SELF-T30 names, and the rules of SELF-T8 in the place of `clippy`.
- The tests of the state `program` move from Rust test files to a form that needs no `cargo`.
- The release files: a list of the parts of `aic` without `Cargo.lock`, the licenses of the C runtime and of the libraries that it links, the checksums of the sources, the attestation. `make security-audit` and `make repro-check` get new content.

**Acceptance criteria.**

- [ ] `make ci` passes on a machine without the Rust toolchain. A CI job proves it.
- [ ] No test of the table of SELF-T30 is lost: each has a new place or an accepted reason.
- [ ] A test release (`workflow_dispatch`) passes all steps of `docs/release/matrix.md` without `cargo`.
- [ ] The time of `make ci` is in the issue, before and after.

### [SELF-T42] Documents for a compiler in AICore

- **Milestone:** S5. **Depends on:** SELF-T41. **Size:** M.

**Problem.** `docs/architecture.md`, `docs/contributing.md`, `docs/llvm-backend.md`, `docs/maintainer/`, `AGENTS.md` and `CONTRIBUTING.md` describe a Rust project. The rule that changes of the compiler from outside wait until version 1.0 needs a new text too, because the compiler is then an AICore program.

**Scope.** All documents for developers: the parts of the compiler and their packages, how to build, test and debug it, how to add a diagnostic, an intrinsic function and a command, and the rules for a change. The graph of the project (`graphify update .`).

**Acceptance criteria.**

- [ ] `rg -n "cargo |\.rs\b" docs/ AGENTS.md CONTRIBUTING.md README.md` finds only the change log, the records of decisions and the history.
- [ ] A new developer follows `docs/contributing.md` on a new machine and adds a diagnostic with its test. A CI job runs the commands of the page.
- [ ] `make docs-check` passes.

### #419 [SELFHOST-CUTOVER-2] Remove the Rust compiler, or keep it by a decision

The issue exists. Its text gets these changes:

- **Depends on:** SELF-T36 (one release without a difference) and SELF-T41.
- The inventory is the ledger of SELF-T5 and the table of tests of SELF-T30, and no longer `rust-reference-retirement.v1.json`.
- **Acceptance criteria:**
  - [ ] The owner accepts a record `docs/selfhost/rust-retirement.md`: remove, or keep as a program of its own with a named role.
  - [ ] A tag `rust-reference-final` marks the last commit with the Rust compiler. A test builds this tag with `cargo` and builds the next seed with it, so the chain of SELF-T40 can be made again from Rust source.
  - [ ] Each file of the ledger has the state `removed` or `stays-in-rust`, and no file is `equal`, `in-work` or `not-started`.
  - [ ] `src/`, `Cargo.toml`, `Cargo.lock` and the Rust tests are removed, or the record names what stays and why.
  - [ ] `--compiler-mode reference` is removed with a message that names the last release that had it.
  - [ ] `make ci`, `make release-preflight` and `make bootstrap` pass, and one release is published without the Rust compiler.

---

## What Is Open For The Owner

1. **When does the work start?** `port-decision.md` says after version 1.0. The seven technical conditions are closed, and version 1.0 is not tagged. Proposal: Phase A now, because it changes only tests, scripts and two general features. Phase B when Phase A is done. Phase C not before the tag `v1.0.0`, because from there each change of the type checker goes into two compilers.
2. **The numbers of the gates.** Proposal: 3.0, 2.0 and 1.5, as SELF-T1 says.
3. **The other commands.** Proposal: port all of them (SELF-T37 to SELF-T39), because each command that stays keeps the whole Rust front end alive.
4. **The place and the name.** Proposal: `compiler/aicc/` and `aicc`.
