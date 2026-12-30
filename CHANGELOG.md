# Change Log

This file has a section for each release. The newest is at the top. Each section names the changes that break older programs, because a version before 1.0 can have them. The [support policy](docs/release/lts-policy.md) says which version gets corrections.

What is on `main` and not in a release yet has one file for each change in the folder [changes](changes/README.md).

## 0.2.0 (2026-12-31)

Update from 0.1.0: that version can give a wrong result or stop with a memory error in the cases below. One of them is a crash of programs for Linux on x64 with an `Int128` or `UInt128` inside a larger value. This version can break older programs, and the table at the end of this section says what to do.

### What is new

**Corrections of wrong results and memory errors**

- Programs for Linux on x64 with an `Int128` or `UInt128` inside a larger value could stop with a memory error, in version 0.1.0 too. This is a value of a struct, an enum or a tuple with many fields, such as a node of a syntax tree, for example when `push` puts it into a `Vec`. Debug builds and builds with `--release` were affected, but not `-O0`. Build such a program again. Programs without 128-bit integers and programs for ARM are not affected.
- An element of a `Vec` that a variable owns on one path only cannot outlive this variable: `let o = { let p = if known { all[0] } else { [new_map()] }; p[0] };` is `E1327` for maps, sets, buffers, handles and values with a `drop` method. The program read an element that was closed there ([ownership](docs/reference/memory.md#ownership-of-resource-handles)).
- The new warning `E6011` shows a change of a `Map` or `Set` from `arc_get`, `read_lock` or `tl_get` that nothing reads afterwards ([rules](docs/reference/maps-and-sets.md#memory)).
- A variable or a field cannot get a value that its old value keeps, as in `node = node.parts[0]`, when the value has one owner (`E1327`). The old value ended and closed the new one, so a map in it was empty, and a `drop` method ran too early. `vec.take_at` takes the part out first ([memory](docs/reference/memory.md)).
- The use of a reference is `E1277` when its value went away with the owner: `let x = v[0]; let r = &x; v[0] = new_map(); map.size(*r)`. The program read a map that was closed there ([references](docs/reference/memory.md#references)).
- Correction of a wrong value in version 0.1.0: a function whose body only calls `vec.get`, `vec.first` or `vec.last` with all its parameters, such as `fn late(v: Vec[String], i: Int) -> Option[String] requires i > 3 { vec.get(v, i) }`, checks its `requires` and `ensures` now, also those of its trait. A `match` or a `let` with a call of it read the element and left the [checks](docs/reference/contracts.md) out.
- A map, set, buffer or value with a `drop` method in a vector no longer closes too early when two values shared the vector and one of them changed: after `{ let a = v[0]; v[0][0] = x; }`, `v[0][1]` was an empty map. The same for a `Box` ([ownership](docs/reference/memory.md#ownership-of-resource-handles)).
- Correction of a wrong value in version 0.1.0: after a panic, a `drop` method and the code after `clear_panic` could read a `Port` of 0, although `Port` is a [refinement type](docs/reference/types.md#refinement-types) or a newtype whose condition forbids 0. The compiler leaves out checks that follow from the condition, so a division by it had no check either. A place that lost its value keeps such parts now ([rules](docs/reference/memory.md#panics)).
- An element that a call reads through a `RefMut` stays valid when a closure of the same call changes its place: `after((*r)[0], || -> Int { (*r)[0] = item(7); 1 })`. The program read memory there that was already released ([references](docs/reference/memory.md#references)).
- A call that gets an element and a `RefMut` to its vector, as in `replace(v[0], &mut v)`, keeps the element until it returns. A map in the element was empty when the call had replaced it, and a `drop` method ran too early ([references](docs/reference/memory.md#references)).
- Correction of a memory error in version 0.1.0: `for _ in items` over a list of `Box` values, or of enums such as `Option[Box[T]]`, ended the items although the list still had them. A program that used the list after the loop read memory that was already free. A loop with a name, such as `for item in items`, was right.
- A program with TLS does not stop with a memory error when `main` ends while a task still uses a connection. OpenSSL 3 freed its data at that moment.
- A map, set, buffer or value with a `drop` method no longer closes too early when a variable owns it on one path only, as in `let mut m = if c { maps[0] } else { new_map() }; m = map.insert(m, k, v);`. The program saw an empty map there ([ownership](docs/reference/memory.md#ownership-of-resource-handles)).
- A lock stays usable when a part of its value with one owner moves out of the guard and comes back, as in `guard.value.names = set.add(guard.value.names, name);`. Before, the lock closed at the end of the guard ([rules](docs/reference/memory.md#values-that-cross-threads)).
- `read_lock`, `arc_get` and `tl_get` give a `Map` or `Set` of its own, also inside of another value. Before, they gave the stored map itself, and a reader could change it without the lock ([rules](docs/reference/memory.md#values-that-cross-threads)).

**Checks and proofs**

- Errors that `aic check` finds by running functions without effects: a function that always stops, or whose result breaks its own `ensures` ([rules](docs/reference/contracts.md#functions-that-fail-when-they-run)).
- `aic check --show-checks` counts on the `invariant` of a struct that a function gets from other code, and names the struct in the answer. It does not do so where a panic can leave a broken struct ([when it counts](docs/reference/contracts.md#an-invariant-of-a-value-from-other-code)).
- `aic check --show-checks` knows the length of a `Vec`, a `String` and `Bytes`, and the number of characters of a `String`, so it proves more indexes ([what it knows](docs/reference/contracts.md#what-the-list-knows-about-lengths)).
- `aic check --show-checks` finds the limits of the names that a loop changes, and knows more about `Bool` results, `match` in clauses, invariants of structs, and `/`, `%`, `&` and `|` ([what it knows](docs/reference/contracts.md#what-the-list-knows-about-loops-and-results)).
- A list of the places that can stop a program, with the condition that is missing at each one: [`aic check --show-checks`](docs/reference/contracts.md#the-places-that-can-stop-a-program).
- `aic check --solver` shows arguments with which an operation stops the program, for example an overflow or an index out of the list. When only `z3` proves an operation, it proposes the `ensures` clause with which the compiler proves it too ([how](docs/reference/contracts.md#input-that-breaks-an-operation)). Both are notes: no program is refused for them.
- `aic check --trust` names what a program believes without a proof: C functions with their clauses and calls, `unsafe` code, accepted places, checks at run time, and packages that are not strict ([report](docs/reference/contracts.md#what-a-program-believes-without-a-proof)).
- A declaration of a C function can have `requires` and `ensures` clauses. The program checks them before and after each call of the C code, and the proofs of the caller use `ensures` ([rules](docs/reference/contracts.md#contracts-of-c-functions)).
- `#[no_panic]` before a function promises that no panic leaves a call of it. The compiler checks the function and everything that it calls, and an error shows the way to the place that can panic ([rules](docs/reference/contracts.md#a-function-that-never-panics)).
- A package can ask for a proof that none of its places can stop the program: `panic = "deny"` in `[checks]` of `aic.toml` makes each open place an error, and `"warn"` a warning. `#[may_panic(overflow, reason = "..")]` before a function accepts its places of one kind ([rules](docs/reference/contracts.md#a-package-that-cannot-stop-by-mistake)).
- The `ensures` clauses in `std` say what a function does with a length, such as `vec_len(result) == vec_len(v) + 1` for `vec.push`. `aic doc` shows them, and `aic check --show-checks` reads them for its proofs ([rules](docs/intrinsics-runtime-bindings.md#clauses-about-c-code)). They cost nothing in a program.
- `aic synthesize` writes tests for a contract that compares parameters with each other, such as `k <= n`, and names each part of a clause that has no test ([rules](docs/cli-contract.md#aic-synthesize-output-modes)).

**Language and messages**

- The error for a function without its import (`E2102`) comes in every module, for a call, for a function used as a value and in the invariant of a struct ([rules](docs/reference/modules.md#semantics-and-rules)). Before, only the module with `main` had this check for calls, and an import in `main` could change the result of another module.
- `aic check --warn-unused` looks at all modules of a package, and also names unused methods, constants and types ([what counts as used](docs/examples/unused-warnings-workflow.md#what-counts-as-used)).
- A `const` and the default of a field can be a list or a tuple: `const PRIMES: Vec[Int] = [2, 3, 5];` (#758). The elements are a part of the program, so a table with many thousands of numbers builds fast, and a use of it needs no memory. An index that is never inside of a constant list is `E1320`.
- A constant can be a pattern of `match`, also as an end of a range ([rules](docs/reference/pattern-matching.md#constants-as-patterns)).
- With `--debug-info`, `AIC_BACKTRACE=1` shows the file and the line of each call after a panic, and `lldb` and `gdb` show the variables with their values ([debugging](docs/debugging.md)).
- `aic doc` and the messages about contracts show the branches of a short `if` or `match` in a clause, and no longer `{ ... }`.
- A [type alias](docs/reference/types.md#type-aliases) makes values and patterns, as the reference said: with `type Spot = Point;`, `Spot { x: 1 }` is a value and a pattern, and so are `Web(80)` for a tuple struct and `Mark::Dot(1)` for an enum. These were `E1218`, `E1224` and `E1244`. An alias with type arguments, such as `type Pair[T] = Both[T, T];`, also checks that the value has such a type. Rename and "go to definition" follow the alias to the fields and the variants of the type.
- The compiler no longer crashes when a call with open types goes to a function of the program that has the name of a function of `std` with fewer parameters.
- A release build of a large program for `x86_64-macos` works. It failed with "unsupported relocation with subtraction expression".
- Functions with the same name in several modules can each have `_` in their signature. The compiler gave them one type together, so a call in the second module was `E1214`.
- `concurrent.select2` takes a value faster and always ends at its time limit. It slept a millisecond between two looks, and now it waits at the channels. In a sandbox without the clock it did not end when no value came.
- When `aic diag apply-fixes` is sure which function an unknown name means, the call has the type of that function. So `println(n * 2)` after `let n = min(a, 50);` becomes `println_int(n * 2)`. An operator with a value that failed gives no second error, also in the arguments of an unknown function.
- A text such as `f"{v}"` says that a value without a type is a `String` only when no other use says its type. `let v = make(); let s = f"{v}"; half(v)` was `E1214`, and now the call gives `v` its type. The same holds for the names of a pattern and for parameters with the type `_`.
- The type arguments in `Wrap::[Int](value)` count for a tuple struct and a newtype. The compiler ignored them, so `Wrap::[Int]("x")` was accepted and gave a `Wrap[String]`.
- One error causes fewer wrong ones: a value that has no type because of an error gets none from its uses. So a list without `import std.vec;` gives only the error about the import. An error at another place no longer gives `E1212` for `let v = make();` when a later use says the type. A closure such as `|x| { let s = f"{x}"; x }` gets the type of `x` from the call. The help about a conversion comes only for two different types.
- A language server with "find all references" for all files of a project and help for arguments ([editors](docs/ide-integration.md)).
- A package can say in which version of the language it is written: `language = 1` in `aic.toml`. It does not need the line before version 1.0 ([key](docs/package-workflow.md#the-version-of-the-language)). A package with the line names the unstable parts of `std` that it uses.
- A name that starts with two underscores, such as `__a`, has one error that says so (`E0011`, [rule](docs/reference/syntax.md#lexical-tokens)). Before, one or more errors named something else, such as a missing `=`. No program that compiled before gets an error.

**Standard library**

- `std.concurrent`: `try_spawn_with(value, |value| ..)` and `try_scope_spawn_with` give a value with one owner to a new task, for example a connection that the task closes or upgrades to TLS (#759). No channel is needed for it. The help of `E1327` names them.
- Each error enum of `std` has `Debug`: `error.debug()` gives the name of the variant, and an enum with a `NetError` in it can derive `Debug` ([core traits](docs/reference/core-traits.md)).
- A program that writes a file line by line is about three times as fast, because writes to an open file wait in a buffer. `fs.file_flush` writes them at once ([rules](docs/io-filesystem.md#when-a-write-reaches-the-file)).
- `std.fs` has `open_with` and `mkdir_private` for files that only one user can open, and `file_try_lock`, `file_lock` and `Dir.try_lock`, so that two programs do not change the same data ([rules](docs/io-filesystem.md#open-a-file-with-options)).
- `std.fs` reads and writes bytes at a position of a file with `file_read_at` and `file_write_at`, also of a file that is larger than the memory ([rules](docs/io-filesystem.md#read-and-write-at-a-position)).
- An error of `std.json` says where it is, such as `notes[2].title` ([errors](docs/reference/json.md#reading)).
- `#[name("userId")]` gives a field another name in written data ([names of fields](docs/reference/json.md#names-of-fields)).
- `to_upper` and `to_lower` change every letter of Unicode 17.0 that has one partner, so `to_upper("łódź")` is `ŁÓDŹ`. Before, they knew ASCII, Latin-1, basic Greek and basic Cyrillic ([what is not covered](docs/verification-quality/fuzz-differential-runbook.md)).
- `tcp_listen` asks for the longest queue of new connections that the system allows. It was 128 before ([rules](docs/io-runtime/net-time-rand.md)).
- `map.update(m, key, first, change)` changes a value of a `Map` in its place, with one search for the key, so that a write to a `Vec` in a map does not copy it ([rules](docs/reference/maps-and-sets.md#change-a-value-in-its-place)).
- A `Map` can own values with one owner: another `Map`, a `Set`, a file, or a type with a `drop` method. `m[key]` gives a name for the value in the map, so a change of an inner map stays in the outer one, and `map.update` makes or changes a value in its place. A name that is used after a change of its map is the error `E1277`, and `map.values`, `map.entries` and `for` over such a map are `E1328`, because they copy the values. See [maps and sets](docs/reference/maps-and-sets.md#values-with-one-owner). (#666)
- `std.math` has `asinh`, `acosh`, `atanh`, `expm1` and `log1p` ([page](docs/std-api/math.md)). `string.float_to_exponent(10.0, 3)` is `1.000e+01`, and the error for `f"{x:.3e}"` names it.
- `std.net` and `std.tls`: one thread waits for all async operations, so a process can have tens of thousands of waiting connections (#753). There is no fixed limit any more, `AIC_RT_LIMIT_NET_ASYNC_OPS` and `AIC_RT_LIMIT_TLS_ASYNC_OPS` set one. `async_ready_set` tells which of many operations is over, and `async_wait_many_*` waits without looking every millisecond.
- `std.net`: `unix_listen` and `unix_connect` are for programs on one computer, through a file (#757). `UnixAccess` says who can connect, and `unix_peer` returns the user and the group of the program at the other end. The streams work as those of TCP.
- `std.secret`: the new type `Secret` is for passwords, keys and tokens (#760). The end of its owner erases the bytes, and neither a text, `==` nor JSON accepts it. `fs.read_secret`, `env.take_secret`, `net.tcp_recv_secret` and `tls.tls_recv_secret` read into a secret without another copy, and `crypto.hmac_sha256_raw_secret` and `crypto.pbkdf2_sha256_secret` use it. [ADR 0006](docs/adr/0006-secrets.md) says what it protects and what not.
- `concurrent.try_spawn_with_stack(stack_bytes, f)` starts a task with a stack of the given size, for a recursion that goes deeper than a normal task allows. A size that cannot work is an error ([sizes and errors](docs/reference/memory.md#running-out-of-stack)).
- A program with `--tsan` can have more than 65,000 nested calls. Before, it ended with an error of ThreadSanitizer or did not end.
- `std.fs` has `file_sync`, `sync_dir` and `Dir.sync_dir`, which wait until data is on the disk, so that it survives a loss of power. An error stays: a later call does not report a success for lost data ([rules](docs/io-filesystem.md#when-a-write-survives-a-loss-of-power)).
- `tls_peer_certificate`, `tls_peer_name` and `tls_export` give the certificate of the other side, the parts of its name, and the bytes for a channel binding ([rules](docs/std-api/tls.md#certificates-of-clients)).
- A TLS server reads its certificate once with `tls_server`, can ask a client for a certificate without requiring one, and lets clients continue a session ([rules](docs/std-api/tls.md#a-server-for-many-connections)).
- A part of the standard library can have the mark `#[unstable]`: it can still change. The documentation and the editor show it ([policy](docs/compatibility-migration-policy.md#unstable-parts-of-std)). No part has it yet.

**Tools for changes and reviews**

- A comparison of what two versions return: `aic diff --behavior` calls the changed functions with the same arguments, and shows the shortest ones with two different results ([guide](docs/agent-tooling/commands/aic-diff.md#compare-the-results-of-functions)).
- `aic diff --ownership` refuses a report that is not complete with exit code 2: a field is missing or has another type, also `diagnostics`, `error` and `function`, two fields do not fit, or a function is there twice (`duplicate_function`). `error` says which report it is, the field and the function ([reports that do not fit](docs/agent-tooling/commands/aic-diff.md#reports-that-do-not-fit)). Before, such a report could give "no change".
- `aic patch` can change what is there: `replace_signature` for parameters, result, effects and contracts, `replace_item`, `remove_item` for an item, a method or an import, and a `///` comment that replaces the old one. New methods go into an `impl` block with `"after_symbol": "Type::method"`. A patch that breaks a test through a changed signature is refused ([guide](docs/agent-tooling/patch-authoring.md#supported-operations)).
- `aic patch` refuses a patch for each error that `aic check` would have afterwards, also for a function that breaks its own `ensures`, an open place in a package with `panic = "deny"`, and a file that the main program does not use. The message has the place of the error ([rules](docs/agent-tooling/patch-authoring.md#the-check-of-a-patch)).
- The text that `aic patch` adds has the layout of `aic fmt`. A file that passes `aic fmt --check` also passes after the patch, and in another file only the lines of the patch change ([rules](docs/agent-tooling/patch-authoring.md#the-layout-of-the-new-text)).
- `aic review --bug-fix` runs the new tests of a change on the base too. A test that passes there does not show the defect, and a bug fix without a test that fails there is a finding ([guide](docs/agent-tooling/commands/aic-review.md#a-bug-fix)).
- A review of a change: `aic review --base <commit>` says when a test or an assertion is gone, a contract promises less, code may do more than before, a new variant falls into `_`, or a caller suffers. It has one verdict, for people and for programs ([guide](docs/agent-tooling/commands/aic-review.md)).
- A file with only `spec fn` declarations no longer counts as a broken program: `aic coverage`, `context`, `query`, `symbols`, `impact` and `review` leave it out, also below `src`, and `aic patch` can create one ([spec files](docs/cli-contract.md#spec-files)).

**Speed and memory of programs**

- A small program is about five times as fast without `--release`, because a debug build of it has `-O1` now. Stack traces still have a line for each call. Large programs, `--debug-info` and builds with a check such as `--asan` keep `-O0` ([levels](docs/llvm-backend.md#optimization-levels-perf-t1)). The report of `aic test` has `"opt_level": "debug"` when no option chose a level.
- Release builds optimize across the C runtime, so programs that work with texts and maps need up to 14 % fewer instructions ([how](docs/llvm-backend.md#optimization-across-the-c-runtime)).
- Lists and trees with `Box` end faster: a program that builds and drops trees needs a fifth fewer instructions.
- A loop that changes the elements of a list is faster, for example a third fewer instructions for a list of structs with numbers: the program asks only once if the list has one owner. When nothing in the loop shares the list, no write after the first one looks at the answer: a loop that only writes numbers needs a fifth fewer instructions.
- A change of an item in a list, such as `list[i].x += 1.0`, looks for the item only once. A program with structs of floats in a list needs half the cycles with `clang` 21 or 22 on an Apple processor. With `clang` 23 on macOS, small functions of the runtime become a part of a release build again, which saves 4 % of the instructions on average ([how](docs/llvm-backend.md#optimization-across-the-c-runtime)).
- A value goes through a channel with one copy into the queue and one out of it. A task with its own channel needs 10 to 25 % fewer cycles for a message, and eight such tasks 60 to 80 % fewer. A channel with room for many values needs memory only for the ones that wait in it. A loop that calls `try_send` or `try_recv` again and again against one other task, with room for one or two values, needs about twice the time.
- A call through a closure or function value borrows its arguments when the result cannot hold them, as in `vec.count`, `vec.find` and `vec.filter_vec` ([rule](docs/reference/memory.md#ownership-of-data)). A program that goes through lists of structs with closures needs about half of the instructions.
- A count in a condition, such as `if found { count += 1; }`, and `vec.count` have no branch on the condition. They are faster when the condition has no pattern, and an overflow still stops the program at the same place.
- An enum is as large as its largest variant and at most 8 bytes more. Before, it had a place for each variant. `Option[Box[T]]` is as large as `Box[T]` ([how](docs/llvm-backend.md#enum--adt-layout)). A list of enums with 7 variants needs a third of the memory.
- Joining texts, and values inside of `f"..."`, need fewer instructions when the parts are short.
- A loop directly over `string.split`, such as `for line in string.split(text, "\n")`, makes one part in each turn and has no list of all parts, so a large text needs no more memory for the loop than its longest line ([rules](docs/reference/memory.md#value-semantics-of-collections)).
- An f-string with numbers or `Bool` values needs one block of memory, not one more for each of them ([costs](docs/reference/memory.md#where-memory-comes-from)).
- A program has no overflow check at a `+` or `-` when the compiler proves from its own facts that the result fits, for example at the counter of a loop. `aic check --show-checks=all` marks these places with "without a check" ([which ones](docs/reference/contracts.md#overflow-checks-that-a-build-leaves-out)).
- Values with small blocks of memory, such as short texts, boxes and small lists, are made and dropped faster, because the runtime has its own allocator for them: a program that builds and drops trees needs half of the instructions. `aic build --system-allocator` and `aic run --system-allocator` leave it out, for tools that look at each block ([when](docs/reference/memory.md#where-memory-comes-from)).
- `vec.sort` of more than 512 elements needs room for half of them while it runs, and not for two more lists. It sorts a list that nothing else uses in its own memory, and returns one that is in order already without a copy ([rules](docs/reference/memory.md#value-semantics-of-collections)).
- Channels, locks and sockets make fewer calls to the system: a thread wakes another one only when it waits, and a read or a send of a socket is mostly one call.
- Tasks that share nothing no longer wait for each other when they make maps, send messages through their own channels or use their own locks. Before, a program with eight such tasks could need 100 times as long as with one.
- A tree such as `enum Tree { Leaf, Node(Box[Tree], Box[Tree]) }` needs a third less memory: 32 bytes for each node instead of 48. An enum of two variants has no number for the variant when one has no payload and the other one has a `Box`, a function value or a `dyn` value among its parts ([how](docs/llvm-backend.md#enum--adt-layout)). After a panic, an empty place with such an enum is the variant without a payload, also when that variant is not the first one ([the rule](docs/reference/memory.md#panics)).
- Reading a file or the standard input line by line needs about half of the time.
- Reading JSON into a type goes through the text once instead of several times: a program that writes, parses and reads a list of nested structs needs about 40 % less time ([how](docs/reference/json.md#reading)).
- `m[key]` and `map.get(m, key)` read a value where the map keeps it, without a reference count, as an element of a `Vec` ([what a read costs](docs/reference/maps-and-sets.md#reading-costs)).
- A thread that waits in a call of `std.net` or `std.tls` uses no processor time any more, and a close wakes it at once. A server with 1,000 quiet connections needed 22 % of a core over TCP and 41 % over TLS before ([rules](docs/io-concurrency-runtime.md#threads-that-wait-for-a-socket)).
- A large `Vec` that grows needs up to half less memory at its peak, because its buffer grows in place or its pages move without a copy ([costs](docs/reference/memory.md#value-semantics-of-collections)).
- `vec.sort` needs about a fifth of the time and less memory. Equal elements keep their order, as before. It calls `less` in another order and a different number of times, which only a `less` with effects can see.

**Memory of a program**

- `aic check --report-ownership=full` names each loop that fills a list with `push`, says how many elements it adds, and gives the `vec.reserve` for the place before the loop ([guide](docs/agent-tooling/ownership-report.md#lists-that-a-loop-fills)).
- `aic check --report-ownership` names each closure and each method by its place in the source: two closures on one line, the closures of each instance of a generic function, and methods with the same name of two traits are functions of their own ([keys](docs/agent-tooling/ownership-report.md#one-function)). Before, only one of them was in the report, and `aic diff --ownership --fail-on-regression` could miss a function that got worse. Closures and methods have other keys now, so the report has the version `2.0`, and `aic diff --ownership` refuses older reports: make both again.
- The advice to call `reserve` before a loop ([lists that a loop fills](docs/agent-tooling/ownership-report.md#lists-that-a-loop-fills)) always compiles: it has the form of the resolved call, also for a list with a name such as `outpush`, and no number that is too large for an `Int`. New reasons say why there is no advice: `count_too_large` and `name_taken`. The report also knows the number when the ends of the range are constants.
- `aic run --count-memory` says why a `Vec` that grew got another buffer: whether the allocator gave it a new size, the runtime moved the elements or another owner made a copy necessary, with the reason and the copied bytes for each place ([how to read it](docs/reference/memory-counts.md#why-a-vector-got-another-buffer)).
- A test can have a limit for the memory that it requests: `#[allocation_limit(80)]` fails it above 80 bytes, and the message names the places with the most bytes ([rules](docs/reference/memory.md#allocation_limit)).

**Speed of the compiler**

- `aic ast --json` indents a line for at most 100 levels, as `aic ir --emit json` does. The value of the JSON stays the same. The answer for a source of 45 kB with very deep code has 84 MB now, and had 6.9 GB ([commands](docs/agent-tooling/aic-command-playbook.md)).
- A debug build of a large program compiles only the parts that changed, also with `--debug-info`, and a release build makes the machine code only of these parts ([how](docs/llvm-backend.md#large-programs-in-parts)). In a stack trace of such a program, some names end with a checksum instead of a number.
- Builds keep the objects that `clang` made and use them again when nothing changed, for all projects: [the build cache](docs/cli-contract.md#the-build-cache). `aic cache` shows it and `aic cache clear` removes it.
- A build of a program with long functions and many branches is much faster. Since overflow checks with a proof are left out, the compiler needed more than a second for one such function. It now needs less than a tenth of this, and leaves out the same checks and a few more.
- `aic check --report-ownership` needs about a quarter less of the time that the report adds to a check, and in a program with a promise such as `#[no_alloc]` about half less. One run did the same analysis several times. The [reports](docs/agent-tooling/ownership-report.md) are the same, and a check without a report does the same work as before. The compiler still keeps nothing between two runs, see [the decision](docs/adr/0004-cost-model.md#9-nothing-is-kept-between-runs).
- `aic review`, `aic diff --semantic`, and `aic context` and `aic query` with `--ownership` analyze each program once. Before, a program with a promise such as `#[no_alloc]` was analyzed twice for one answer. The answers are the same ([how the times were measured](docs/adr/0004-cost-model.md#one-request-asks-once)).

**Work on AICore itself**

- A new page records what the counts gate and the ownership gate said about each commit on `main`, and what must be true before they can stop a build ([page](docs/verification-quality/memory-gate-record.md)).
- The nightly run of the random memory programs has five parts on Linux and four on macOS in place of two, and builds four of five programs without dividing them, which needs about a quarter less processor time. A failing program is printed and saved at once, so a job that reaches its time limit keeps its seeds.
- `scripts/ci/nightly-local.sh` ends with `GREEN` only when `make memory-speed` measured this commit. On Linux on x86-64 a run without a result is `RED`, and on other machines the last line says that nothing was measured ([page](docs/verification-quality/memory-gates.md#full-runs-on-a-local-machine)).
- `scripts/ci/rust-comparison.py` compares AICore with Rust for a named set of programs and a named profile, with or without overflow checks in Rust. Its report says how each number was made, and two reports that do not fit are not compared ([page](docs/verification-quality/rust-comparison.md)).
- `make program-speed` fails at a loss of exactly 20%, and says when the baseline is from another version of clang. `--accept` refuses reports of two commits that do not have the same compiler, `std` and programs ([page](docs/verification-quality/program-speed.md#baselines)).

### Known limits

The limits of [version 0.1.0](CHANGELOG.md#010-2026-12-27) stay, except for these:

- A `Map` can own values with one owner. A member of a `Set` and a key of a `Map` still cannot have one owner (`E1362`).
- A constant can be a pattern of `match`.
- An error of `std.json` names the field that is wrong.
- With `--debug-info`, a stack trace has the file and the line of each call.
- The first compiler in AICore, the demonstrator, is gone. The Rust compiler is [ported part by part](docs/selfhost/port-plan.md), and builds every program.

### Changes that break older programs

`aic check` reports most of these with the code in the table.

| Change | What to do |
|---|---|
| `aic build --compiler-mode` and `AIC_COMPILER_MODE` have only the mode `reference`. The modes `selfhost`, `supported`, `default` and `experimental` were removed together with the first compiler in AICore, and give an error ([record](docs/selfhost/port-decision.md)). | Leave the option out. The Rust compiler builds every program, as before. |
| `aic explain --json` has no field `selfhost_meaning`. | Do not read it. It was about the removed compiler, and only 8 codes had it. |
| An element with one owner that outlives a `Vec` which is new on one path only is `E1327`, or `E1277` after an assignment to the `Vec`. | Declare the variable of the `Vec` in an outer scope, or let the function return the `Vec` and read the element afterwards. |
| A module that uses a function of another module by its bare name needs its own `import`, also when it is not the module with `main`. Such a use was accepted before, also for a private function, and is `E2102` now. | Run `aic diag apply-fixes`: it adds the missing `import` when only one module has the function. When several have it, add the one you mean. Mark a private function `pub` before another module uses it. |
| `aic check` runs functions without effects with a few values, and a function that always stops or breaks its own `ensures` is an error. | Correct the function, or say in a `requires` which values it does not take ([rules](docs/reference/contracts.md#functions-that-fail-when-they-run)). |
| `Wrap::[Int]("x")` for a tuple struct `Wrap[T](T)` is `E1226`, and a wrong number of type arguments is `E1312`. | Write the type that the value has, or leave the type arguments out. |
| `concurrent.tl_get` has the clause `requires tl.handle != 0`, which only the result of a `thread_local` that failed breaks. The program stopped there before, too, with another message. | Use `try_thread_local` and handle its error ([row in the table](docs/std-compatibility.md#migration-notes)). |
| Writes to an open file wait in a buffer. A program that reads its own file through the path can miss the newest texts, one that is killed can lose the last 8 KiB of each file, and an error can come later. | Call `fs.file_flush` where this matters, and look at the result of `file_close` ([guide](docs/io-migration.md#17-writes-to-a-file-wait-in-a-buffer)). |
| Six variants of `JsonError` have the path of the error as a value. | `aic check` names each place and says what to write. `aic diag apply-fixes` corrects most patterns ([guide](docs/json-migration.md#an-error-says-where-it-is)). |
| `to_upper` and `to_lower` change letters that they left alone before, such as `Ł` and `Ő`. | When a program stored texts that they made, such as keys in lower case, make these texts again. |
| A change of a `Map` or `Set` from `arc_get`, `read_lock` or `tl_get` no longer reaches the stored value. | Put the map into a `Mutex`, as in `Arc[Mutex[Map[K, V]]]`, change it in the guard of `write_lock`, or give the changed map to `tl_set` ([rules](docs/reference/maps-and-sets.md#memory)). |
| The map from `arc_get` or `tl_get` has one owner. After `let next = map.insert(all, key, value);`, a use of `all` is `E1277`. | Use `next`, as for each other map ([rules](docs/reference/memory.md#ownership-of-resource-handles)). |
| A byte of a `String` that is no UTF-8 is one character, U+FFFD, for each function that works with characters. Such a byte can be there after `bytes.byte_substring`. Before, `string.char_count` counted it, but `s[i]` and `string.substring` stopped the program there, and `string.char_at` returned `None`. `string.trim`, `to_upper` and `to_lower` treat the other characters of such a text now as in every text. | Nothing for text without such bytes. To find them, use `string.is_valid_utf8` and not `None` of `char_at` ([rules](docs/reference/expressions.md)). |
| An `extern` function or an `unsafe fn` is a function value only in `unsafe`. | Write `let f = unsafe { raw };` ([rules](docs/reference/expressions.md)). |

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
