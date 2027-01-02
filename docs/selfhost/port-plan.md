# The Plan Of The Port

*For the maintainer of Liyana.*

Status: Accepted (2026-12-29)

Issue: `#660` (SELF-T1). Epic: `#659`.

This record completes [The Way To A Self-Hosted Compiler](port-decision.md). That record says what is ported, in which order, and when the port stops. This one says when each phase starts, where the new compiler is, which numbers a gate has, and what a change does that touches both compilers.

## Decisions Of The Owner

Decided on 2026-12-29:

| Question | Decision |
|---|---|
| When does the work start? | Phase A starts now, and phase B when phase A is done. Phases C to F wait for the tag `v1.0.0`. |
| Which numbers does a gate have? | At most 3.0 for S1, 2.0 for S2 to S4, and 1.5 for S5, for time and for peak memory. |
| Which commands are ported? | All commands of `liyana`. |
| Where is the new compiler? | In `compiler/liyanac/`. The program is `liyanac`. |
| What does the gate of S1 compare? | `liyana tokens` and `liyana syntax` (`#663`). `liyana ast --json` follows in S2. |
| How deep does `liyana ast --json` indent? | At most 100 levels, as `liyana ir --emit json` does (`#663`). The text of a source of 45 kB with very deep code had 6.9 GB, and has 84 MB with the limit. The value of the JSON stays the same. |

[port-decision.md](port-decision.md) puts the whole port after version 1.0, because the language changes until then. Phase A changes tests, scripts and general features of the language, and phase B needs only the lexer and the parser. So these two do not wait. From phase C on, each change of the type checker goes into two compilers. So phase C waits for the tag.

## Words

- **Reference:** the Rust compiler in `src/`, the program `liyana`.
- **Candidate:** the new compiler in Liyana, in `compiler/liyanac/`. Its program is `liyanac` until it becomes `liyana` (`#695`).
- **Frozen compiler:** an older compiler in Liyana, a demonstrator. It was not the start of the candidate, and `#672` removed it on 2026-12-30.
- **Corpus:** all inputs of the comparison (`#661`), see [below](#the-corpus).
- **Equal:** the same bytes on standard output and standard error, and the same exit code, for one command and one entry of the corpus.
- **Ratchet list:** the list of pairs (command, entry of the corpus) that must be equal (`#662`). An issue adds pairs. No change removes a pair without a reason in the commit message.
- **Ledger:** the file that names the state of each Rust file: `not-started`, `in-work`, `equal`, `removed` or `stays-in-rust` (`#664`), see [below](#the-ledger).

## Phases

| Phase | Milestone | Issues | Starts | Result |
|---|---|---|---|---|
| A | before S1 | `#660` to `#667` | now | The comparison works with a test compiler, and the known gaps are closed |
| B | S1 | `#668` to `#672` | when phase A is done | Lexer and parser are equal. The owner decided on 2026-12-30: [continue](s1-result.md#the-decision) |
| C | S2 | `#673` to `#680` | after the tag `v1.0.0` and phase B with the decision "continue" | All diagnostics and the intermediate form are equal |
| D | S3 | `#681` to `#685` | after phase C | The LLVM text is equal, and built programs behave the same |
| E | S4 | `#686` to `#691` | after phase D | The candidate builds itself, and `make ci` passes with it |
| F | S5 | `#692` to `#701`, then `#419` | after phase E | The candidate is `liyana`. The Rust compiler is removed or kept by a decision |

Each issue also names the issues that it depends on.

## Numbers Of The Gates

A ratio is the number of the candidate divided by the number of the reference, on the same machine, for the same inputs, both as release builds. A gate passes when both ratios are at most the limit, on `linux-x64` and on `macos-arm64`.

| Gate | Time | Peak memory | What is measured | Command |
|---|---|---|---|---|
| S1 (`#671`) | 3.0 | 3.0 | `tokens` and `syntax` for the corpus | `make port-gate` |
| S2 (`#680`) | 2.0 | 2.0 | `check` and `ir` for the corpus, `std` and the candidate | `make port-equal-all` |
| S3 (`#685`) | 2.0 | 2.0 | `build` for the corpus | `make port-equal-all` |
| S4 (`#691`) | 2.0 | 2.0 | the commands of S4 for the corpus | `make port-equal-all` |
| S5 (`#694`) | 1.5 | 1.5 | `check`, debug builds and release builds of five programs, each also after a change of one file | `make port-speed` |

[The comparison](#the-comparison) describes `make port-equal-all` and `make port-gate`. Both print the two ratios, and a limit for each is an option. The record of S1 is [s1-result.md](s1-result.md). `make port-speed` does not exist yet: `#694` adds it, and the gate of S5 cannot pass before.

The equal bytes of [port-decision.md](port-decision.md#milestones) are a condition of each gate too. A change of a number needs a decision of the owner and a line in this record.

S1 measures `liyana syntax`, and not `liyana ast --json`. `liyana ast --json` also has the types, the effects and the errors of later parts, so a compiler with only a parser cannot write it. It has to be equal in S2.

## The Corpus

`tests/port/corpus.json` lists all inputs of the comparison (`#661`): each `.liy` or `.aic` file that git tracks, and each source that a Rust test compiles.

**A test with a new source needs a new corpus.** `make ci` fails and names the command. For the tests of one file it is:

```bash
make port-corpus TEST=ownership_tests
```

`TEST=lib` is for the unit tests in `src/`. Without `TEST`, all tests run. The command runs these tests, writes `tests/port/`, and leaves the entries of all other tests as they are. Commit `tests/port/` together with the test. A new or removed `.aic` file needs a new corpus too, and `TEST=none` is enough for it: that runs no test. Then `used` does not name each test that reads all examples until all tests run again. The check does not ask for that.

### The Files

- `tests/port/corpus.json` has one line for each entry. The key is the identifier: the path for a file or a folder of the repository, and a checksum of the names and texts for all others.
  - `kind`: `file`, `package` (a folder with more than one file, or with `liyana.toml`) or `workspace` (with `liyana.workspace.toml`).
  - `package`: for a file of the repository, the folder of its package.
  - `used`: the Rust file, the test, and the commands of the test. `run` has the arguments of `liyana`, and `call` has the function of the library. `{file}` is the only file of the entry, and `{entry}` is its folder. `{host}` is the target of the computer, and `{other}` is Linux on the other processor (`x86_64-linux` or `aarch64-linux`). `in` is the working folder inside the entry. `of` is the input of a function. When it is a path without `{entry}`, the entry is a new file for that place of the repository, such as a new module of `std`. A tracked file that no test compiles has no `used`.
- `tests/port/corpus/<test file>.jsonl` has the texts of the entries that are not in the repository, one line for each entry. When tests of more files use an entry, it is in the first one. A file with the same text as a tracked file is only `same_as` with its path. So a change of `std` does not change the packages that have a copy of it.

`python3 scripts/port/corpus.py extract <folder>` writes these entries as normal files, each in a folder with its identifier.

The texts are lines of JSON and not thousands of small files for three reasons: git and all tools that look for sources stay fast, no such tool takes a wrong program of a test for a program of this repository, and two branches that both add entries merge without a conflict (`merge=union` in `.gitattributes`). After a merge, two lines can have the same identifier, or the order can be wrong. That is no error, and the next `make port-corpus` corrects it.

### How The Tests Write It

With `LIYANA_RECORD_CORPUS=<folder>`, each test writes what it compiles into that folder. Without the variable, nothing changes for the tests.

On macOS each test gets an independent copy of the recorder beside its caller file.
When several paths share a hard link, macOS can refuse to start the recorder before it
writes the input. Other Unix systems use hard links when both paths are on the same disk.

- `support::liyana()` gives the path of a small program (`tests/port/recorder.rs`) in place of the compiler. It writes the sources of the command and becomes the compiler. For `liyana lsp` and `liyana daemon` it reads the messages. Each message gives the files as the server has them then, with the texts that are open in the editor. A test that changes a file waits for the answer to its last message first, because the message is recorded when the server gets it.
- `support::library` has the functions of the library that compile a source. Use them, and not those of `aicore`. `tests/repo_hygiene_tests.rs` fails for a test that does not.
- In the unit tests of `src/`, the parser and the loader of packages write the source. No test has to do something for it.
- A thread that a test starts has no name of a test. Give it its work with `support::corpus::in_new_thread(work)`.
- Some work is done once for all tests of a file, by the test that is the first one. Put it into `support::corpus::for_all_tests("name_of_the_function", work)`, because another test is the first one in the next run.

`make ci` sets the variable for its test runs, so no test runs twice. `CORPUS_TESTS` in the `Makefile` names these targets. A target with tests that is missing there fails `scripts/port/corpus_tests.py`. Then `make port-corpus-check` compares what the tests wrote with the corpus. When a source changed after a test, the check fails until the test runs again.

### Equal On Each Computer

- The folder of a test is `/entry` in the texts, another temporary folder is `/temporary/1`, and the repository is `/repository`. `/tmp` in a source is `/temporary` too, because on Linux nothing tells such a text from the folder of a test. The corpus has no path of a computer, no time and no name of a user.
- Some tests make a repository of git, and a commit has the time in its checksum. So the commits, and the checksums of the packages from git, are zeros in `liyana.toml`, `liyana.lock` and the arguments. The same is true for an argument that a test takes from an answer and that the compiler makes from a path: a cursor of `liyana context` and the identifier of a replay.
- A test must compile the same source in each run. A source with a port, a process number, a time, a new key or a result of the C library is an error of the test. Give the value to the program as an argument or in its environment, or put it into a module that the test adds to `std`. `make port-corpus` refuses a private key.
- A test for one system does not run on the others. Its entries stay as long as the function of the test is in its file. The same is true for tests that need `z3` or a debugger that is not there. To add such a test, run `make port-corpus TEST=<file>` on that system.

### What Is Not In It

- Random programs, and files that a generator changes: `liyana::fuzzing`, `run_randomized_roundtrip` and `parse_with_stats`. `#693` compares random programs. `LIBRARY_WITHOUT_SOURCES` in `tests/repo_hygiene_tests.rs` lists these functions.
- Texts that the compiler makes from an entry: the output of the formatter, the variants of `liyana review`, the tests of `liyana testgen`. The comparison gets them when it runs the command.
- Parts of a source, such as the signature or the expression that a unit test gives to a function inside the compiler.
- `std` as a part of an entry. A program is compiled with the `std` of this repository, also when its test changed a copy.
- Packages from git or from a registry that a test makes. The entry has the project, and its commands can fail without them.
- Files that are no input of the check, such as C sources and objects for the linker, also when a test calls a program `tool.liy`.

## The Workspace Of The Candidate

`compiler/liyanac/` is a workspace. An issue that ports a part adds its package to `liyana.workspace.toml`.

| Package | Content | Place in the reference |
|---|---|---|
| `libs/source` | A span and its JSON, and the lines and columns of a source | `src/span.rs`, `Lines` in `src/diagnostics.rs` |
| `libs/json_text` | JSON with the bytes of `serde_json`, in the short and in the long form | `src/json_text.rs` |
| `libs/ast` | The nodes of the syntax tree and their JSON, see [The Nodes](#the-nodes) | `src/ast.rs` |
| `libs/diagnostics` | A diagnostic, its text and its JSON, and the short names of files in them | `src/diagnostics.rs`, `src/machine_paths.rs`, `diagnostics_pretty` in `src/driver.rs`. Of `src/diagnostic_reasoning.rs` only `E1033`, see below |
| `libs/lexer` | The tokens of a source, those of the expressions in an f-string, and all errors of the lexer | `src/lexer.rs` and `src/lexer/` |
| `libs/parser` | The syntax tree of a source, and all errors of the parser | `src/parser.rs`, `src/parser/` and small files that it uses |
| `libs/forms` | The text forms of [port-interfaces.md](port-interfaces.md), and the files that a form is about | `src/port_forms.rs` |
| `libs/tables` | The shared lists, see [The Tables](#the-tables) | |
| `tools/liyanac` | The program `liyanac` | `src/main.rs` |

`liyanac` has `--version`, `tokens` and `syntax`. It refuses each other command with `E5200` and the exit code 2, until an issue ports the command. `--relative-paths` is allowed and changes nothing for `tokens` and `syntax`, because a form always has such paths. `std/` stands for the folder in `LIYANA_STD_ROOT`, which the comparison sets. The other places of `std` come with the loader of packages (`#673`).

The parser gives a reasoning only for `E1033`, so `libs/diagnostics` has only that part of `src/diagnostic_reasoning.rs`, with its texts written out. `#676` ports the rest, and the catalog that the texts come from.

`libs/lexer` looks at the bytes of a source and not at its letters, because no byte of a letter outside of ASCII can be a sign of the language. Its tests are in the module `lexer.lexer_tests`: the tests of f-strings and of text in other quotes need the whole lexer, and the lexer imports the modules of both, so tests in these modules would be a circle of imports.

| Command | What it does |
|---|---|
| `make port-build` | Builds `target/port/liyanac` with the reference, as a release build |
| `make port-test` | Runs `liyana test` for all packages |
| `make port-rules-check` | Checks the form of the source, see below |
| `make port-names-check` | Checks the texts in the source, see below |

All four are parts of `make ci`.

### Rules For The Source

- Each file has the form of `liyana fmt`.
- `liyana check --warn-unused` has no finding.
- No function has more than 150 lines. This rule is not for the files that `make port-tables` writes.
- No text names a part of this repository: a file, a folder, a function, a module or a package. The frozen compiler had such names, and so it could compile itself and little else. `std` is not meant, and a word that is in a text of the reference is allowed, because the candidate writes the same texts. The files that `make port-tables` writes are left out, because their texts are those of the reference.

The last rule reads the texts, also those in an f-string, and no comments.

### Tests Against The Reference

`tests/port_libraries_tests.rs` sends JSON values, trees and diagnostics to a program with these libraries, `tests/port/libraries`, and compares the answer with the bytes of the reference. A library that no command of `liyanac` shows gets such a test. When a command shows it, the pairs of the ratchet list are the test.

## The Comparison

`scripts/port/equal.py` gives the same command and the same entry of the corpus to both compilers. It compares the bytes of standard output, the bytes of standard error and the exit code. When the exit codes differ, it also says how each program ended, for example with `signal 11 (SIGSEGV)`, and shows the first line of its errors.

- `make port-equal` checks each pair of the ratchet list. It is a part of `make ci`. The list has `tokens` (`#668`) and `syntax` (`#670`) for all entries.
- `make port-equal-all` checks all pairs of the corpus, and prints the share of equal pairs for each command.
- `make port-gate` measures both compilers for the record of a gate. It refuses numbers of pairs that are not equal.

| Variable | Meaning |
|---|---|
| `REFERENCE` | The command of the reference. Without it: a copy of `target/debug/liyana`. |
| `CANDIDATE` | The command of the candidate. Without it, `make port-build` builds `target/port/liyanac` first. |
| `OPTIONS` | More options of the tool, see below. |

`CANDIDATE=target/debug/liyana` with `make port-equal-all` compares two runs of the reference. That shows that the reference gives the same bytes in each run. `make port-equal` refuses the reference as the candidate as soon as the list has a pair, because that comparison proves nothing.

The whole corpus needs up to 1 GB of free disk space for each job, because `ast --json` writes 250 MB for each side of the largest program.

A gate needs release builds, and a computer that does nothing else:

```bash
cargo build --locked --release --bin liyana
make port-gate REFERENCE=target/release/liyana OPTIONS="--time-limit 3 --memory-limit 3"
```

`make port-gate` prints tables for the whole corpus in three rounds, for the five largest files of the corpus and of the repository, and for the shortest file, which shows the start of a compiler. The limits are for the corpus, and the middle round counts. `target/port-equal/gate.json` has all numbers. Its options are `--command`, `--jobs`, `--rounds`, `--runs` (of each single file), `--timeout` and the two limits.

These are the options of `make port-equal-all`. The ones without another note are for `make port-equal` too:

| Option | Meaning |
|---|---|
| `--time-limit <ratio>`, `--memory-limit <ratio>` | Fail when the ratio of all pairs or that of the large files is above this number. |
| `--command "ast --json"` | Only this command. The option can be there more than once. Only for `make port-equal-all`. |
| `--add` | Add the equal pairs to the ratchet list. Only for `make port-equal-all`. |
| `--second-folder <checkout>` | Run the candidate in this other checkout of the same commit, and both compilers with `--relative-paths`. It shows that no output depends on the folder. Only for `make port-equal-all`. |
| `--jobs <number>` | So many pairs run at the same time. Without it: one for each processor. |
| `--timeout <seconds>` | The limit for one run, 300 without the option. A run without an end is a difference, also when both compilers have none. |

The commands that the tool knows are in `COMMANDS` at its start. [port-interfaces.md](port-interfaces.md) says what each one writes. An issue that ports another command adds it to both.

### What A Compiler Gets

Both compilers run in the same folder, so that a path in the output is the same. They use the `std` of this repository. No variable `LIYANA_*` or `AIC_*` of the user counts.

- A file or a package of the repository: its path. The working folder is the repository.
- Another entry: its files are in `target/port-equal/entries/<identifier>`, and that is the working folder. The input is `main.liy` or `src/main.liy`, or the same with `.aic`, or the folder of the package. An entry with more packages has more inputs. When a package or a folder has no program, each of its sources is an input too. The pair is equal when all inputs are equal.

### A Difference

The tool names the pair, the first different line on both sides, and a command that shows the result of the candidate again:

```text
`check --json` for 000525b05853589f098a: standard output, line 3
    reference: '    "code": "E1214",\n'
    candidate: '    "code": "E1215",\n'
    cd target/port-equal/entries/000525b05853589f098a && liyanac check --json main.liy
```

It prints the first ten pairs. `target/port-equal/report.json` has all of them.

### The Report

The report has the exit codes, the time and the peak memory of both compilers for each pair. For the whole run it has the two ratios:

- Time: the sum of the times of the candidate, divided by the sum of the times of the reference. In one half of the pairs the candidate runs first, because the second run finds the files in the memory of the system. Both compilers start once before the measurement, because the first start of a new program is slow. With few small pairs this ratio says nothing: use a limit with the whole corpus. `make port-equal` has limits, see below.
- Peak memory: the same with the sum of the peaks. The highest peak of each compiler is in the report too.

On Linux, the system reports for a small program at least the memory of the process that started it, about 11 MB. `least_peak` in the report is this number. Most pairs of the corpus need less, so there the memory ratio of all pairs is near 1.00 and says nothing. The one of the large files is a little too near to 1.

Most entries of the corpus are short, so the ratios of all pairs show mostly how fast a compiler starts. The report also has both ratios for the files with at least 100 KB (`large`). They show how fast it works.

### The Limits Of `make port-equal`

`make port-equal` fails when one of the four ratios is above 3: time and peak memory, for all pairs and for the large files. The numbers are in `PORT_LIMITS` in the `Makefile`.

In `make port-equal` the reference is the `dev` build of `cargo`, and the candidate is a release build. So these ratios are not the ones of a gate, which has two release builds.

| Run | Time, all | Memory, all | Time, large files | Memory, large files |
|---|---:|---:|---:|---:|
| macOS arm64, a quiet computer, three runs | 0.90 to 0.92 | 0.56 | 1.49 to 1.59 | 1.99 |
| Linux arm64, three runs | 0.64 to 0.67 | 0.99 | 2.07 to 2.09 | 1.28 |
| The candidate built without `--release`, macOS | 1.33 | 0.77 | 9.25 | 2.06 |

- **Why the large files:** a candidate that works about six times slower has 1.33 for all pairs, and a limit for all pairs alone would accept it. For the large files it has 9.25 and fails.
- **Why 3:** it is the number of the gate of S1. With the slower `dev` build as the reference, a ratio above 3 means that the gate would fail too. The highest ratio of a normal run is 2.09, so the noise of a busy computer has room up to 43 percent. On macOS, with another build beside it, the ratio went from 1.59 to 1.69. The memory is the same in each run, so its limit only leaves room for changes that are wanted.
- **What it does not find:** a small step. A candidate that needs half as much time again still passes. `make port-gate` on a quiet computer shows that.

A later gate has another number. Its issue changes the limits too.

### The Ratchet List

`tests/port/equal.json` has one line for each entry, with the commands that must be equal. The line `"*"` is for all entries, also for those that come later. `--add` writes this line when all pairs of a command are equal.

**The list only grows.** `make port-equal` reads the history of the list. It fails when a commit, a merge or a change without a commit takes a pair away. When there is a good reason, the message of the commit has it:

```text
Ratchet-Removed: <reason>
```

A pair can leave without a reason together with its entry, for example when a test has a new source. `make port-equal` then names the command that removes such lines: `python3 scripts/port/equal.py prune`. The check needs all commits, so it fails in a clone with only a part of the history.

### The Exceptions

`tests/port/exceptions.json` lists the pairs that may be different:

```json
[{"command": "check --json", "entry": "<identifier>", "reason": "<one sentence>", "issue": 662}]
```

Each exception needs a reason and the number of an issue. The tool fails when an exception is equal, so that it leaves the list. It also fails when there are more than 20: then the comparison proves nothing, and ["When The Port Stops"](port-decision.md#when-the-port-stops) counts.

## The Ledger

`docs/selfhost/port-ledger.json` has one line for each file in `src/`, also for the C runtime:

```json
"src/lexer.rs": {"issue": 668, "package": "libs/lexer", "state": "not-started"},
```

- `package`: the folder in `compiler/liyanac/` that gets the file. Several files can have one package, and the issue that makes the package can change its name. A file with the state `stays-in-rust` has `null`.
- `issue`: the issue that ports the file. For `stays-in-rust` it is the issue with the reason, or the one that removes the file.
- `state`: one of these:

| State | Meaning | Who sets it |
|---|---|---|
| `not-started` | The candidate has nothing of the file. | The change that adds the file |
| `in-work` | An open issue ports the file. | The first commit of that issue |
| `equal` | The candidate has all of the file, and the pairs that show it are on the ratchet list. | The commit that adds these pairs |
| `removed` | The Rust file is gone, and the candidate does its work. | The commit that removes the file |
| `stays-in-rust` | The candidate never gets the file: the C runtime, and parts that only the Rust compiler or its tests need. | The change that adds the file |

A file goes back from `equal` to `in-work` only together with its pairs, so the message of the commit has the line `Ratchet-Removed: <reason>`.

This command changes the entries of one or more files. An option that is not there leaves its value as it is:

```bash
python3 scripts/port/ledger.py set src/lexer.rs src/lexer/templates.rs --state in-work
```

**A new file in `src/` needs an entry.** `make port-ledger-check` is a part of `make ci`. It fails for a file without an entry, and names the command that adds it. Take the package and the issue of a file next to it:

```bash
python3 scripts/port/ledger.py set src/lexer/numbers.rs --package libs/lexer --issue 668
```

For a file that you remove, `python3 scripts/port/ledger.py prune` takes the entry out. A file with the state `equal` keeps its entry, with the state `removed`. For a file with a new name, do both.

Two branches that add files merge without a conflict (`merge=union`). When both change the same file, it has two lines after the merge, and the check asks for one of them.

`make port-status` prints the lines of code in each state, the open files of each issue, and the share of the ratchet list for each command.

The ledger replaced `rust-reference-retirement.v1.json` with `#672`. It finds a new file in `src/`, also before the commit, and a file that is gone (`scripts/port/ledger_tests.py`).

## The Tables

Some parts of the reference are only lists. Nobody writes them a second time: `make port-tables` writes them as Liyana source into the package `compiler/liyanac/libs/tables/`.

| Module | Function | Content | Place in the reference |
|---|---|---|---|
| `tables.version` | `COMPILER_VERSION`, a constant | the version that `liyanac --version` prints | `Cargo.toml` |
| `tables.keywords` | `keywords` | each keyword with the name of its token | `KEYWORDS` in `src/lexer.rs` |
| `tables.diagnostic_codes` | `diagnostic_codes` | each code with its row of the catalog | `src/diagnostic_codes.rs`, `docs/errors/catalog.md` |
| `tables.intrinsics` | `runtime_intrinsics` | each intrinsic function that is one call of the C runtime: that function, and the types | `INTRINSIC_BINDING_EXPECTATIONS` in `src/codegen/mod.rs` |
| `tables.intrinsics` | `lowered_intrinsics` | the intrinsic functions with code of their own in the code generator | `BUILTIN_INTRINSIC_LOWERINGS` in `src/codegen/mod.rs` |
| `tables.runtime_declarations` | `runtime_declarations` | the lines that declare functions of the C runtime in each LLVM module | `src/codegen/runtime_declarations.rs` |
| `tables.std_policy` | `deprecated_apis`, `removed_modules`, `removed_items`, `removed_fields` | what a program must not use any more, and what to use | `src/std_policy.rs` |
| `tables.words` | `core_traits`, `promises`, `panic_kinds`, `known_effects` | the names in attributes and in clauses for effects that the parser knows | `src/core_traits.rs`, `src/cost/contracts.rs`, `src/contracts/places.rs`, `src/effects.rs` |
| `tables.foreign_names` | `std_constructors`, `foreign_types` | the function for `new Map()`, and the type for `int` | `src/std_names.rs` |

Some functions of the runtime are declared only in a module that calls them. These declarations are not in the table: their text can depend on a type, so it is a part of the code that writes the call.

**A change of such a list needs new files.** `make ci` fails and names the command:

```bash
make port-tables
```

Commit `compiler/liyanac/libs/tables/` together with the change, and do not edit these files. `make port-tables-check` compares them with the tables of the compiler. It also runs `liyana check` and `liyana fmt --check` for each one, and a program that prints all values.

Each function makes a new list, so call it once and keep the result. `liyana port-tables` is a hidden command. It prints the tables as JSON for `scripts/port/tables.py`, and it is no part of the contract of the command line.

A new table needs three changes: its JSON in `src/port_tables.rs`, its form in `sources` in `scripts/port/tables.py`, and its name in `NAMES` in `scripts/port/tables_tests.py`.

`std_constructors` has only what the parser needs, because `src/std_names.rs` is not ported yet. `#673` ports it and can replace this table.

`removed_modules` names packages. That is the one table with such names, also in the reference (`Non-Negotiable Rule: Language Features Only` in [AGENTS.md](../../AGENTS.md)).

## The Nodes

The declarations in `src/ast.rs` are the only description of the syntax tree. `make port-tables` reads them too, and writes two files of the package `compiler/liyanac/libs/ast/`:

| Module | Content |
|---|---|
| `ast.nodes` | each struct and each enum of `src/ast.rs` that has a derived `Serialize`, with its comments |
| `ast.written` | for each one a function that writes its JSON, such as `write_program` |
| `ast.values` | written by hand: the two forms of a number with 128 bits |

**A change of a node needs new files**, as a change of a table does. `make port-tables-check` fails until `make port-tables` ran.

- The JSON has the fields that `serde` writes, in the same order and with the same names. The tool knows the attributes `default`, `skip`, `skip_serializing_if` and `with`, and the types that the nodes have now. Each other attribute or type is an error, so nothing gets lost. Add its meaning to the lists at the start of `scripts/port/nodes.py`.
- A field with the name of a keyword of Liyana has another name in the source: `module_decl` for `module`. `#[name("module")]` in front of it says the name in the JSON. The list `FIELDS` in the tool has these names.
- Each variant with parts has a writer of its own, so a node needs only the stack for its own parts. The deepest tree that the parser of the reference allows has 2,000 levels. The stack of the main thread is enough for it: on macOS a program without optimization writes an `else if` chain with 3,800 levels.
- The functions of `src/ast.rs` that answer a question about a node are not in the package. The issue that needs one ports it.

`tests/port_libraries_tests.rs` makes 1,000 random trees. `serde` itself tells the test the fields and the variants, so a new one is in the trees without a change of the test. The program with the libraries reads each tree and writes its JSON, and the bytes are those of the reference.

## Rules For Each Issue Of The Port

1. The Definition of Done of [AGENTS.md](../../AGENTS.md) is valid for each issue. An issue is closed only when its pairs are on the ratchet list and `make ci` is green.
2. The candidate has the design of the reference: the same parts, the same order of steps, the same names where Liyana allows it. A cleaner design waits until the reference is gone.
3. No part of the candidate knows a name of its own source, of a test or of a package. `make port-names-check` looks for such names in all texts of its source.
4. A change of a Rust file with the state `equal` changes the candidate in the same commit. The ratchet list in `make ci` enforces that.
5. A gap of the language or of `std` becomes an issue of its own, with the general feature in the title and not the compiler. The rule "Language Features Only" of [AGENTS.md](../../AGENTS.md) is valid.
6. Windows is out of scope. The systems are `linux-x64` and `macos-arm64`.

## A Change That Touches Both Compilers

This rule is for each issue of the language, not only for the port:

- Change the Rust compiler, `std` and the runtime. When the ledger says `equal` for a Rust file that you change, change its partner in `compiler/liyanac/` in the same commit.
- A Rust file with the state `in-work` belongs to an open issue of the port. Name your change in that issue, so that the port gets it too.
- For each other state, nothing changes in the candidate.
- A new file in `src/` needs an entry in [the ledger](#the-ledger), and a change of a shared list or of a node of the syntax tree needs `make port-tables` ([The Tables](#the-tables), [The Nodes](#the-nodes)).

## Evidence In An Issue

An issue of the port is closed with this comment:

```text
Implemented in <sha> on origin/main.
- Acceptance criteria: <one line each, with the test or the command that proves it>
- Equal: <command>: <pairs before> -> <pairs after> of <pairs of the corpus>; exceptions: <number>
- Ratios: time <number>, peak memory <number>, limit <number>, on <system>
- Ledger: <Rust files with a new state, and the state>
- Tests: make ci (pass); <targeted commands>
- Docs: <files>
```

An issue without pairs, for example one of phase A, writes "none" at "Equal", "Ratios" and "Ledger".

An issue of the language writes one line in its evidence:

```text
- Self-host: candidate: <partners changed, or "no Rust file with the state equal">
```
