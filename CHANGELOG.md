# Change Log

This file has a section for each release. The newest is at the top. Each section names the changes that break older programs, because a version before 1.0 can have them. The [support policy](docs/release/lts-policy.md) says which version gets corrections.

## 0.2.0 (not released yet)

### What is new

- Builds keep the objects that `clang` made and use them again when nothing changed, for all projects: [the build cache](docs/cli-contract.md#the-build-cache). `aic cache` shows it and `aic cache clear` removes it.
- A large `Vec` that grows needs up to half less memory at its peak, because its buffer grows in place or its pages move without a copy ([costs](docs/reference/memory.md#value-semantics-of-collections)).
- A debug build of a large program compiles only the parts that changed ([how](docs/llvm-backend.md#large-programs-in-parts)). In a stack trace of such a program, some names end with a checksum instead of a number.
- A small program is about five times as fast without `--release`, because a debug build of it has `-O1` now. Stack traces still have a line for each call. Large programs, `--debug-info` and builds with a check such as `--asan` keep `-O0` ([levels](docs/llvm-backend.md#optimization-levels-perf-t1)). The report of `aic test` has `"opt_level": "debug"` when no option chose a level.
- A test can have a limit for the memory that it requests: `#[allocation_limit(80)]` fails it above 80 bytes, and the message names the places with the most bytes ([rules](docs/reference/memory.md#allocation_limit)).
- `aic check --solver` shows arguments with which an operation stops the program, for example an overflow or an index out of the list. When only `z3` proves an operation, it proposes the `ensures` clause with which the compiler proves it too ([how](docs/reference/contracts.md#input-that-breaks-an-operation)). Both are notes: no program is refused for them.
- Release builds optimize across the C runtime, so programs that work with texts and maps need up to 14 % fewer instructions ([how](docs/llvm-backend.md#optimization-across-the-c-runtime)).
- A program that writes a file line by line is about three times as fast, because writes to an open file wait in a buffer. `fs.file_flush` writes them at once ([rules](docs/io-filesystem.md#when-a-write-reaches-the-file)).
- `aic check --report-ownership=full` names each loop that fills a list with `push`, says how many elements it adds, and gives the `vec.reserve` for the place before the loop ([guide](docs/agent-tooling/ownership-report.md#lists-that-a-loop-fills)).
- `vec.sort` needs about a fifth of the time and less memory. Equal elements keep their order, as before. It calls `less` in another order and a different number of times, which only a `less` with effects can see.
- Reading a file or the standard input line by line needs about half of the time.
- A count in a condition, such as `if found { count += 1; }`, and `vec.count` have no branch on the condition. They are faster when the condition has no pattern, and an overflow still stops the program at the same place.
- A call through a closure or function value borrows its arguments when the result cannot hold them, as in `vec.count`, `vec.find` and `vec.filter_vec` ([rule](docs/reference/memory.md#ownership-of-data)). A program that goes through lists of structs with closures needs about half of the instructions.
- A loop that changes the elements of a list is faster, for example a third fewer instructions for a list of structs with numbers: the program asks only once if the list has one owner.
- Values with small blocks of memory, such as short texts, boxes and small lists, are made and dropped faster, because the runtime has its own allocator for them: a program that builds and drops trees needs half of the instructions. `aic build --system-allocator` and `aic run --system-allocator` leave it out, for tools that look at each block ([when](docs/reference/memory.md#where-memory-comes-from)).
- Reading JSON into a type goes through the text once instead of several times: a program that writes, parses and reads a list of nested structs needs about 40 % less time ([how](docs/reference/json.md#reading)).
- Joining texts, and values inside of `f"..."`, need fewer instructions when the parts are short.
- An enum is as large as its largest variant and at most 8 bytes more. Before, it had a place for each variant. `Option[Box[T]]` is as large as `Box[T]` ([how](docs/llvm-backend.md#enum--adt-layout)). A list of enums with 7 variants needs a third of the memory.
- Lists and trees with `Box` end faster: a program that builds and drops trees needs a fifth fewer instructions.
- Channels, locks and sockets make fewer calls to the system: a thread wakes another one only when it waits, and a read or a send of a socket is mostly one call.
- A part of the standard library can have the mark `#[unstable]`: it can still change. The documentation and the editor show it ([policy](docs/compatibility-migration-policy.md#unstable-parts-of-std)). No part has it yet.
- `aic check --show-checks` knows the length of a `Vec`, a `String` and `Bytes`, and the number of characters of a `String`, so it proves more indexes ([what it knows](docs/reference/contracts.md#what-the-list-knows-about-lengths)).
- The `ensures` clauses in `std` say what a function does with a length, such as `vec_len(result) == vec_len(v) + 1` for `vec.push`. `aic doc` shows them, and `aic check --show-checks` reads them for its proofs ([rules](docs/intrinsics-runtime-bindings.md#clauses-about-c-code)). They cost nothing in a program.
- `aic doc` and the messages about contracts show the branches of a short `if` or `match` in a clause, and no longer `{ ... }`.
- `aic check --show-checks` finds the limits of the names that a loop changes, and knows more about `Bool` results, `match` in clauses, invariants of structs, and `/`, `%`, `&` and `|` ([what it knows](docs/reference/contracts.md#what-the-list-knows-about-loops-and-results)).
- `aic check --show-checks` counts on the `invariant` of a struct that a function gets from other code, and names the struct in the answer. It does not do so where a panic can leave a broken struct ([when it counts](docs/reference/contracts.md#an-invariant-of-a-value-from-other-code)).
- Correction of a memory error in version 0.1.0: `for _ in items` over a list of `Box` values, or of enums such as `Option[Box[T]]`, ended the items although the list still had them. A program that used the list after the loop read memory that was already free. A loop with a name, such as `for item in items`, was right.
- Correction of a wrong value in version 0.1.0: after a panic, a `drop` method and the code after `clear_panic` could read a `Port` of 0, although `Port` is a [refinement type](docs/reference/types.md#refinement-types) or a newtype whose condition forbids 0. The compiler leaves out checks that follow from the condition, so a division by it had no check either. A place that lost its value keeps such parts now ([rules](docs/reference/memory.md#panics)).
- One error causes fewer wrong ones: a value that has no type because of an error gets none from its uses. So a list without `import std.vec;` gives only the error about the import. An error at another place no longer gives `E1212` for `let v = make();` when a later use says the type. A closure such as `|x| { let s = f"{x}"; x }` gets the type of `x` from the call. The help about a conversion comes only for two different types.
- When `aic diag apply-fixes` is sure which function an unknown name means, the call has the type of that function. So `println(n * 2)` after `let n = min(a, 50);` becomes `println_int(n * 2)`. An operator with a value that failed gives no second error, also in the arguments of an unknown function.
- A text such as `f"{v}"` says that a value without a type is a `String` only when no other use says its type. `let v = make(); let s = f"{v}"; half(v)` was `E1214`, and now the call gives `v` its type. The same holds for the names of a pattern and for parameters with the type `_`.
- Functions with the same name in several modules can each have `_` in their signature. The compiler gave them one type together, so a call in the second module was `E1214`.
- The compiler no longer crashes when a call with open types goes to a function of the program that has the name of a function of `std` with fewer parameters.
- `std.math` has `asinh`, `acosh`, `atanh`, `expm1` and `log1p` ([page](docs/std-api/math.md)). `string.float_to_exponent(10.0, 3)` is `1.000e+01`, and the error for `f"{x:.3e}"` names it.
- A package can say in which version of the language it is written: `language = 1` in `aic.toml`. It does not need the line before version 1.0 ([key](docs/package-workflow.md#the-version-of-the-language)). A package with the line names the unstable parts of `std` that it uses.
- An error of `std.json` says where it is, such as `notes[2].title` ([errors](docs/reference/json.md#reading)).
- `#[name("userId")]` gives a field another name in written data ([names of fields](docs/reference/json.md#names-of-fields)).
- A constant can be a pattern of `match`, also as an end of a range ([rules](docs/reference/pattern-matching.md#constants-as-patterns)).
- With `--debug-info`, `AIC_BACKTRACE=1` shows the file and the line of each call after a panic, and `lldb` and `gdb` show the variables with their values ([debugging](docs/debugging.md)).
- Errors that `aic check` finds by running functions without effects: a function that always stops, or whose result breaks its own `ensures` ([rules](docs/reference/contracts.md#functions-that-fail-when-they-run)).
- A language server with "find all references" for all files of a project and help for arguments ([editors](docs/ide-integration.md)).
- A list of the places that can stop a program, with the condition that is missing at each one: [`aic check --show-checks`](docs/reference/contracts.md#the-places-that-can-stop-a-program).
- A package can ask for a proof that none of its places can stop the program: `panic = "deny"` in `[checks]` of `aic.toml` makes each open place an error, and `"warn"` a warning. `#[may_panic(overflow, reason = "..")]` before a function accepts its places of one kind ([rules](docs/reference/contracts.md#a-package-that-cannot-stop-by-mistake)).
- `#[no_panic]` before a function promises that no panic leaves a call of it. The compiler checks the function and everything that it calls, and an error shows the way to the place that can panic ([rules](docs/reference/contracts.md#a-function-that-never-panics)).
- `aic check --trust` names what a program believes without a proof: C functions with their clauses and calls, `unsafe` code, accepted places, checks at run time, and packages that are not strict ([report](docs/reference/contracts.md#what-a-program-believes-without-a-proof)).
- A comparison of what two versions return: `aic diff --behavior` calls the changed functions with the same arguments, and shows the shortest ones with two different results ([guide](docs/agent-tooling/commands/aic-diff.md#compare-the-results-of-functions)).
- A review of a change: `aic review --base <commit>` says when a test or an assertion is gone, a contract promises less, code may do more than before, a new variant falls into `_`, or a caller suffers. It has one verdict, for people and for programs ([guide](docs/agent-tooling/commands/aic-review.md)).
- `aic review --bug-fix` runs the new tests of a change on the base too. A test that passes there does not show the defect, and a bug fix without a test that fails there is a finding ([guide](docs/agent-tooling/commands/aic-review.md#a-bug-fix)).
- A declaration of a C function can have `requires` and `ensures` clauses. The program checks them before and after each call of the C code, and the proofs of the caller use `ensures` ([rules](docs/reference/contracts.md#contracts-of-c-functions)).
- `aic synthesize` writes tests for a contract that compares parameters with each other, such as `k <= n`, and names each part of a clause that has no test ([rules](docs/cli-contract.md#aic-synthesize-output-modes)).
- `aic patch` refuses a patch for each error that `aic check` would have afterwards, also for a function that breaks its own `ensures`, an open place in a package with `panic = "deny"`, and a file that the main program does not use. The message has the place of the error ([rules](docs/agent-tooling/patch-authoring.md#the-check-of-a-patch)).
- `aic check --warn-unused` looks at all modules of a package, and also names unused methods, constants and types ([what counts as used](docs/examples/unused-warnings-workflow.md#what-counts-as-used)).
- A file with only `spec fn` declarations no longer counts as a broken program: `aic coverage`, `context`, `query`, `symbols`, `impact` and `review` leave it out, also below `src`, and `aic patch` can create one ([spec files](docs/cli-contract.md#spec-files)).
- `aic patch` can change what is there: `replace_signature` for parameters, result, effects and contracts, `replace_item`, `remove_item` for an item, a method or an import, and a `///` comment that replaces the old one. New methods go into an `impl` block with `"after_symbol": "Type::method"`. A patch that breaks a test through a changed signature is refused ([guide](docs/agent-tooling/patch-authoring.md#supported-operations)).
- The text that `aic patch` adds has the layout of `aic fmt`. A file that passes `aic fmt --check` also passes after the patch, and in another file only the lines of the patch change ([rules](docs/agent-tooling/patch-authoring.md#the-layout-of-the-new-text)).

### Changes that break older programs

| Change | What to do |
|---|---|
| Writes to an open file wait in a buffer. A program that reads its own file through the path can miss the newest texts, one that is killed can lose the last 8 KiB of each file, and an error can come later. | Call `fs.file_flush` where this matters, and look at the result of `file_close` ([guide](docs/io-migration.md#17-writes-to-a-file-wait-in-a-buffer)). |
| A byte of a `String` that is no UTF-8 is one character, U+FFFD, for each function that works with characters. Such a byte can be there after `bytes.byte_substring`. Before, `string.char_count` counted it, but `s[i]` and `string.substring` stopped the program there, and `string.char_at` returned `None`. `string.trim`, `to_upper` and `to_lower` treat the other characters of such a text now as in every text. | Nothing for text without such bytes. To find them, use `string.is_valid_utf8` and not `None` of `char_at` ([rules](docs/reference/expressions.md)). |
| Six variants of `JsonError` have the path of the error as a value. | `aic check` names each place and says what to write. `aic diag apply-fixes` corrects most patterns ([guide](docs/json-migration.md#an-error-says-where-it-is)). |
| An `extern` function or an `unsafe fn` is a function value only in `unsafe`. | Write `let f = unsafe { raw };` ([rules](docs/reference/expressions.md)). |
| `concurrent.tl_get` has the clause `requires tl.handle != 0`, which only the result of a `thread_local` that failed breaks. The program stopped there before, too, with another message. | Use `try_thread_local` and handle its error ([row in the table](docs/std-compatibility.md#migration-notes)). |
| `aic check` runs functions without effects with a few values, and a function that always stops or breaks its own `ensures` is an error. | Correct the function, or say in a `requires` which values it does not take ([rules](docs/reference/contracts.md#functions-that-fail-when-they-run)). |

## 0.1.0 (2026-12-27)

The first release. The language and the standard library can still change, and a version `0.x` can break older programs.

### What it has

- The compiler `aic` for Linux and macOS, with `check`, `build`, `run`, `test`, `fmt`, `doc` and `migrate`, a language server, and commands for AI agents
- Edits by an agent that cannot replace a change that it has not seen: `aic patch --protocol 1.1` applies only the edits of a preview of the present files ([guide](docs/agent-tooling/patch-authoring.md#apply-only-what-you-previewed))
- Answers of `aic context` that say how many callers and dependencies are missing, with cursors for the rest: `--protocol 1.1` ([pages](docs/cli-contract.md#pages-of-aic-context))
- A comparison of two versions of a program: `aic diff --semantic` finds what breaks the callers, and the functions that keep or copy more values than before ([kinds of changes](docs/agent-tooling/commands/aic-diff.md#output-model))
- A language with types without `null`, traits, pattern matching, contracts, effects and capabilities, and memory that is freed without a garbage collector. The [status matrix](README.md#status) says what works and what is missing.
- Values that change without a copy when they have one owner: elements of a `Vec`, fields, and a text that grows in a loop with `text += line` ([costs](docs/reference/memory.md#value-semantics-of-collections))
- A standard library that `aic` writes to a folder of the user: `aic setup`
- An example in the documentation of each function of the standard library, which a test compiles and runs
- Packages in folders and in git repositories, with a lock file
- Exact counts of what a program does with its memory: [`aic run --count-memory`](docs/reference/memory-counts.md)
- Downloads that everybody can check with public information: [check and install a download](docs/release/verify-download.md)

### Known limits

**Systems**

- There are downloads for Linux on x64 and for macOS on Apple silicon. The program for Linux needs glibc 2.35 or newer, as in Ubuntu 22.04 and Debian 12. For Linux on ARM and macOS on Intel, build `aic` from the source.
- Windows is not supported.
- The program has no signature of Apple. The [page about downloads](docs/release/verify-download.md) says how you check it and start it on macOS.
- `aic` needs `clang` for each build. A program that opens TLS connections needs OpenSSL on each computer that runs it, with the same major version (3 or 4) as on the computer that builds it. To build it, you also need `pkg-config`.

**Language and standard library**

- A reference is a parameter or a local name. It cannot be stored or returned (`E1332`).
- A `Map` or `Set` cannot hold a value with one owner, such as a file or a type with a `drop` method (`E1362`). The [list of limits of the memory model](docs/reference/memory.md#limits-that-stay) has more of this kind, and what to do.
- A constant cannot be a pattern of `match`. Use the value itself, or a guard.
- The functions that `map` and `filter` of an iterator take cannot have effects. Use a `for` loop.
- Generic functions that call each other with a type that grows at each step pass `aic check`, and `aic build` refuses them (`E5037`).
- An error of `std.json` does not name the field that is wrong.
- The standard library has TCP, UDP and TLS, but no HTTP. HTTP, routing and other parts are packages.

**Tools**

- Packages come from folders and git repositories. There is no public registry.
- The message of a panic names the file and the line. A stack trace has only the names of the functions, and on Linux only addresses.
- The compiler is written in Rust. The [self-host compiler](docs/selfhost/README.md) in the repository is a demonstrator, and not for programs.

**Security**

- The sandbox of `aic run` is no protection against hostile code. Its checks are inside the program. The [page about the sandbox](docs/security-ops/sandbox-operations.md#what-the-sandbox-does-not-stop) says what it does not stop.
- Only the newest version gets corrections ([support policy](docs/release/lts-policy.md)).

### Changes that break older programs

There is no release before this one. "Older" means a program for a compiler that somebody built from `main` earlier. `aic check` reports each change of the language with the code in the table. `aic diag apply-fixes` and `aic migrate` correct a part of them.

**Language**

| Change | What to do |
|---|---|
| Integer `+`, `-`, `*` and unary `-` panic when the result does not fit. Before, the result was wrong without a message. | Use `wrapping_add`, `checked_add` or `saturating_add` where this is wanted ([integers](docs/reference/integer-arithmetic.md)). |
| `<<`, `>>` and `>>>` panic when the amount is negative or not smaller than the number of bits. Before, the result was any number. A wrong amount that is a constant is `E1320`. | Write `x << (n & 63)` when the amount is to start again at 0 ([shifts](docs/reference/integer-arithmetic.md#shifts-and-bitwise-operators)). |
| A value with a resource handle or a `drop` method has one owner. A use after a move is `E1277`, also for files, sockets, channels, tasks and locks after the call that ends them. | [Memory](docs/reference/memory.md#ownership-of-resource-handles) |
| A reference is a parameter or a local name only. It cannot be stored, returned or kept over an `await` (`E1332`). | Return the value, or put it into a `Box`. |
| A function that changes a `Map` or `Set` of its caller says so with a `RefMut` or `&mut self`, or it is `E1378`. | `aic migrate` |
| A lost result is an error: `E6008` for a call without another purpose, and `E6009` for a `Result`. | `aic diag apply-fixes` corrects `E6008`. For `E6009` use `?`, `match` or `let _ = ..;`. |
| `?` needs the same error type, or an `impl IntoError` for the two types. | [Error conversion](docs/reference/core-traits.md#error-conversion) |
| A type of a function names its effects: `Fn(Int) -> Int` takes no function with effects (`E2016`). | `Fn(Int) -> Int effects { io }`, or an [effect variable](docs/reference/effects.md#effect-variables) |
| An `extern` function names its effects, also when it has none (`E2010`). | Add `effects { }` or the effects. |
| The `drop` method of a value counts as a call where the value ends, so its effects belong to that function. | [Effects of `drop` methods](docs/reference/effects.md#effects-of-drop-methods) |
| A `for` loop that ends with the item that it keeps, as in `return Some(item);`, gives this item a second owner and reads all others where they are. In a function marked `#[no_share]` this is `E1372`, as it was for `return Some(items[i]);`. | Take the item out with `vec.take_at`, or remove the attribute. |
| An attribute that does nothing is an error (`E1376`). This includes the attributes of the former web framework, such as `get` and `validate`. | [Attributes of a web framework](docs/security-ops/migration.md#attributes-of-a-web-framework) |
| Private functions, types and fields of another module are out of reach (`E2102`). Only `std` can make handles. | Make them `pub`, or use a function of the module. |

**Standard library**

The [table of the standard library](docs/std-compatibility.md#migration-notes) has all changes, and what to do. These touch most programs:

| Change | What to do |
|---|---|
| `std.http`, `std.http_server` and `std.router` are gone. HTTP and routing are the packages [`http`](https://github.com/keaz/aicore-http) and [`routing`](https://github.com/keaz/aicore-routing). | [HTTP and routing are packages](docs/io-migration.md#14-http-and-routing-are-packages) |
| `std.url` is gone. The package `http` reads the URL of a request. | [Addresses without `std.url`](docs/io-migration.md#addresses-without-stdurl) |
| `std.pool`, `std.retry` and `std.secure_errors` are gone. Pools of connections and retries are the packages [`pool`](https://github.com/keaz/aicore-pool) and [`retry`](https://github.com/keaz/aicore-retry). | [Pools and retries are packages](docs/io-migration.md#15-pools-and-retries-are-packages) |
| `std.config` and `std.log` are gone. They are the packages [`config`](https://github.com/keaz/aicore-config) and [`log`](https://github.com/keaz/aicore-log), and a logger is a value there. | [Configurations and logs are packages](docs/io-migration.md#16-configurations-and-logs-are-packages) |
| `TlsConfig` holds the text of the certificates and of the key, and not their paths. | [`TlsConfig` holds certificates and not paths](docs/io-migration.md#12-tlsconfig-holds-certificates-and-not-paths) |
| A TLS client accepts only a certificate for the host that it wants. | [Check of the server name](docs/io-migration.md#13-a-tls-client-checks-the-name-of-the-server) |
| `encode` writes the name of an enum variant into the JSON text, and not its number. This version reads both. | [JSON migration](docs/json-migration.md) |
| `string.substring` and `string.char_at` give the part of a text in front of a character that `bytes.byte_substring` cut in two. Before, `substring` stopped the program and `char_at` gave `None` for every part of such a text. | Nothing. A part with the broken character still stops the program, or gives `None`. |
| `iter()` of a `Map` or `Set` returns another type, so that a loop over a large one is fast. | Change the type where a program writes it. A `for` loop stays as it is. |
| A float prints as the shortest text that reads back. | Update files that a test compares. |
| Parts of `std` that a package can do are gone, such as `std.args`, `std.error_context`, `IntChannel` and the framed reads of `std.net`. | `aic check` names what replaces each of them. |
| A process that `std.proc` starts gets no open file and no connection of its parent. | Give it the data as input, or the name of the file. For text from outside, use [`run_program`](docs/io-process-env-path.md#programs-and-the-shell), which needs no shell. |
| Arguments of the network, bytes and buffer functions have types with a fixed width, such as `UInt16`. | [Fixed-width migration](docs/fixed-width-primitives-migration.md) |

**Tools**

| Change | What to do |
|---|---|
| `aic web-gen` is gone. | See the attributes above. |
| `aic run` with a sandbox policy that denies something refuses a program with C code (`E5041`). The sandbox cannot stop C code. | Use functions of `std`, or a policy that denies nothing for a program that you trust ([sandbox](docs/security-ops/sandbox-operations.md)). |
| `aic build --compiler-mode` with `selfhost`, `supported` or `default` works only for the source in `compiler/aic/`, because the self-host compiler is a [demonstrator](docs/selfhost/README.md). | Leave the option out. |
| `aic release` is gone. It was only for the release of `aic` itself. | [Check a download](docs/release/verify-download.md) with public information. Maintainers use [`scripts/release/release_ops.py`](docs/maintainer/release-security-ops.md#commands). |
| `aic build --artifact lib` and `--artifact obj` export only the `pub` functions of the package. The C code in an executable (`[native]` in `aic.toml`) can call these functions too. Before, C code could call every function and method outside of `std`. | Add `pub` to the function, or write a `pub` function that calls the method ([names that a library exports](docs/llvm-backend.md#names-that-a-library-exports)). |
| An installed `aic` uses its own copy of the standard library, and not a `std` folder of the project. | `aic setup` after each update |
| **Security.** A `std/` folder of a project or of a package is no part of the standard library any more. A module `std.*` in it is an error (`E1314`), and a file such as `std/io.aic` replaces nothing (warning `E2127`). Before, its modules could reach any address in memory, also in a sandbox. | Rename the module. To use another standard library, set `AIC_STD_ROOT` to its folder. |
| `aic build` and `aic test` write their files into `.aic/` and `.aic-cache/`, and not next to the source. | Remove old `build.json` and `test_results.json` files. |
| A line of `aic.toml` that `aic` cannot use is an error (`E2128`), and a name that `aic` does not know is a warning (`E2129`). | The message names the line. |
