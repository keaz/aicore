# The Forms Of The Results Between Two Parts

The port goes part by part. A part of the candidate is right when it writes the same bytes as the same part of the reference. So the reference writes the result of each part in a form that is the same in each run. `make port-equal-all` compares these forms for the corpus: see [port-plan.md](port-plan.md#the-comparison).

## The Table

| Result | Command | Version | Milestone |
|---|---|---|---|
| Tokens | `liyana tokens` | 1 | S1 (`#668`) |
| Syntax tree | `liyana syntax` | 1 | S1 (`#669`, `#670`) |
| Resolved modules and names | `liyana names` | 1 | S2 (`#673`) |
| Diagnostics as text | `liyana check` | 1 | S1 for the errors of the parser (`#670`), S2 for all (`#680`) |
| Diagnostics as JSON | `liyana check --json` | 1 | S1 for the errors of the parser (`#670`), S2 for all (`#680`) |
| Program with its syntax tree, types, effects and contracts | `liyana ast --json` | 1.0 | S2 (`#680`) |
| Ownership report and cost report | `liyana check --report-ownership=full --json` | 2.1 | S2 (`#677`, `#679`) |
| List of checks | `liyana check --show-checks=all --json` | 1.0 | S2 (`#678`) |
| What is believed without a proof | `liyana check --trust --json` | 1.0 | S2 (`#678`) |
| Intermediate form | `liyana ir --emit json` | 1 | S2 (`#680`) |
| LLVM text of a debug build | `liyana build --emit-llvm` | 1 | S3 (`#681` to `#684`) |
| LLVM text for `-O0` | `liyana build --emit-llvm -O0` | 1 | S3 (`#681` to `#684`) |
| LLVM text for `-O1` | `liyana build --emit-llvm -O1` | 1 | S3 (`#684`) |
| LLVM text for `-O2` | `liyana build --emit-llvm -O2` | 1 | S3 (`#684`) |
| LLVM text for `-O3` | `liyana build --emit-llvm -O3` | 1 | S3 (`#684`) |

`COMMANDS` in `scripts/port/equal.py` has the same commands in the same order. A test in `tests/port_forms_tests.rs` compares the two, and the versions with those that the compiler writes.

## Rules For Each Form

- **Version.** A form has a version number. A change of a key, of the order or of the meaning of a value gets a new number, here and in the code. A change of what the compiler finds, such as a better message, does not. The spaces between the values are no part of the meaning: `liyana ast --json` kept its version 1.0 when it got its limit of 100 levels for the indentation. Each form except the diagnostics of `liyana check` writes its number: `version`, `schema_version` or the first line. The diagnostics are a plain list, and programs of users read it. So only this table has their number.
- **Order.** All lists and maps have a fixed order. No order depends on a hash, on a thread or on the order of a folder.
- **Paths.** The names of files in a report begin at the folder of the project. A diagnostic of `liyana check`, `liyana ast`, `liyana ir` and `liyana build` has the whole path, because editors need it. The hidden option `--relative-paths` gives it a name from the current folder, and `std/` for the standard library. The same is true for a path in a message, a label or a help text. `liyana tokens`, `liyana syntax` and `liyana names` always write such names.
- **No time, no address, no name of a computer.** `liyana check --report-shares --json` and `liyana check --show-panics --json` have the time of the run, so they are no forms for the comparison.

`make port-equal-all OPTIONS="--second-folder <checkout>"` runs the candidate in another checkout of the same commit, and both compilers with `--relative-paths`. It shows that no form depends on the folder.

## Commands Only For The Comparison

`liyana tokens`, `liyana syntax`, `liyana names`, `liyana build --emit-llvm` and `--relative-paths` are not in the help of `liyana`, and their own help says what they are for. They can change without a notice to users. The code is `src/port_forms.rs`, and `llvm_text` in `src/codegen/mod.rs`.

The first three write JSON without spaces, one record in each line. A record has one key, its kind. The first line has the name and the version of the form:

```json
{"form":"tokens","version":1}
{"file":"src/main.liy"}
{"token":{"kind":"KwFn","span":{"start":0,"end":2}}}
```

The exit code is 1 when the form has an error, and 0 without one.

### Tokens

The input is a file, or a folder: then it is each source file below it in the order of the paths, without hidden files and without `target` and `node_modules`.

| Record | Meaning |
|---|---|
| `file` | The next records are for this file. |
| `token` | A token with its kind, its value and its place. The last one is `Eof`. |
| `token_in_template` | A token of an expression in the f-string before it, also of an f-string in that expression. |
| `comment` | A comment. All comments follow the tokens of the file. |
| `diagnostic` | An error of the lexer, with the keys of `liyana check --json`. The records have the order in which the lexer finds the errors, and an equal error is not removed. |

### Syntax Tree

The input is the same as for the tokens. After `file` there are `module`, a record `import` for each import, a record `item` for each item, and `span`. The errors of the lexer and the parser follow as `diagnostic`. The nodes are those of `src/ast.rs`, as in `liyana ast --json`.

`liyana ast --json` is not the form for the parser. It also has the intermediate form, the types, the effects and the errors of all parts, so a compiler with only a parser cannot write it.

### Names

The input is that of `liyana check`. A workspace has no form, because it has no program of its own.

| Record | Meaning |
|---|---|
| `entry_module` | The module where the program starts, or `null` without a `module` line. |
| `module` | A module in the order in which it is loaded: its file, package, imports, the short names of the imports, and the names that others can use. |
| `alias`, `constant`, `effect` | A name with its module, visibility and place. |
| `function`, `struct`, `enum` | The same with the resolved names of the signature: types, bounds, effects and capabilities. |
| `trait` | The same with its methods, sorted by name. |
| `impls` | A trait, and the types that have it without type parameters. |
| `visible_functions` | The functions that the entry module can call without the name of a module. |
| `diagnostic` | An error of the loader, of the names or of the resolver. |

The errors about types and associated types are not in it. After an error of the loader or the parser, only those errors are in it, as in `liyana check`. The functions that the compiler makes for default methods are left out, because no source has their names.

### LLVM Text

`liyana build --emit-llvm` checks the program like a build, and prints the text that `clang` gets, after all passes of the compiler over it. It starts no `clang` and writes no file. All options that change the text work with it: `--artifact`, `--target`, `--debug-info`, `--all-functions`, `--system-allocator`, `--release` and `-O`. It does not work together with `--output`, `--manifest`, `--verify-hash` and `--count-memory`.

The first line has the version and the level that `clang` gets. A debug build takes `-O0` for a large program and `-O1` for the others. A large program with `-O0` has several files. A line `; file <name>` is before each one:

```text
; llvm text, version 1, for clang -O1
; file main.ll
target datalayout = "e-i64:64-i128:128"
source_filename = "main.ll"
```

A workspace has a line `; package <name>` before each member. Two parts depend on the computer: the text has the attributes of the system of `--target`, or of this computer without it. And a `clang` before version 18 for x86-64, or before version 20 for WebAssembly, places a 128-bit integer at a multiple of 8. Such a build has no `-i128:128` in the first line of a file, and `--debug-info` has other numbers for these types. This text always has the line for a new `clang`, so it does not depend on the installed one.
