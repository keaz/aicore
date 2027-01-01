# ADR 0004: The cost model: operations, places and three answers

*For contributors to the compiler.*

- Status: accepted (2026-12-26). Implemented: the model, the trace of a program, the costs of a function together with its calls (`src/cost.rs`), and the promises `#[no_alloc]`, `#[no_copy]` and `#[no_rc]` ([#579]). `aic check --report-ownership` shows the costs ([#578]), see [The Ownership Report](../agent-tooling/ownership-report.md), and `aic diff --ownership` compares two of its reports ([#580]).
- Date: 2026-12-26
- Applies to: the Rust reference compiler (`src/`), its runtime (`src/codegen/runtime/`) and `std/`. The self-host compiler is frozen and out of scope.
- Builds on: [ADR 0002](0002-ownership-memory-model.md) (borrow, take, share)
- Issue: COST-T1 ([#576]), epic [#575]. The model is the base of [#577], [#578], [#579] and [#581].

## Summary

A program costs memory and time in places that its author does not see: a second owner, a copy before a write, a text
that grows. This record says which **operations** the compiler counts, to which **place** in the source each of them
belongs, and which three **answers** a tool may give: proven absent, possible, unknown.

## Context

`aic check --report-shares` lists the places where a value gets a second owner. It is a list of decisions about
ownership, and not of work:

- It says `shares: none` for `t = add(t, "x")` in a loop, where `add` is `text + part`. This line asks for a new text and copies the old one at each turn.
- One share can be several operations (a struct with two texts), or none (a generic function with `Int`).
- Generated code has operations that no share explains, such as the count of a result that comes out of a temporary.

Four tasks need one answer to "what does this function cost": a summary over calls, a report for agents, the attributes
`#[no_alloc]`, `#[no_copy]` and `#[no_rc]`, and counters in a special build. [What the comparison
shows](#what-the-comparison-shows) has the numbers.

## Decision

### 1. Decisions and operations are two lists

A **decision** is what the ownership analysis finds in the source. It has no cost of its own.

| Decision | Meaning |
|---|---|
| `borrow` | Something reads a value, and the owner keeps it. |
| `move` | The owner hands the value over: this was its last use. |
| `share` | The value gets a second owner, because it is also needed elsewhere. |

An **operation** is work that generated code or the runtime does.

| Operation | Meaning |
|---|---|
| `allocate` | Asks for a new block on the heap. |
| `reallocate` | Gives the one owner of a block a larger or smaller one, as for a `Vec` or a text that grows. What is in the block moves. |
| `copy` | Duplicates the contents of a block, so that they exist twice afterwards. The size is not known from the type. |
| `detach` | A write finds a second owner, or a block that several threads can see, and gives the writer a block of its own. |
| `retain` | Adds a reference to a block, or an owner to a handle. |
| `release` | Removes a reference or an owner. |
| `free` | Gives a block back to the heap, after the last `release` or `reallocate`. |
| `check_unique` | Reads a count to decide whether a write can be done in place. It does not change the count. |
| `cross_thread` | Goes through a value that another thread gets. It marks the blocks as shared between threads, or copies those that have a second owner. |
| `bookkeeping` | Says why there is an `allocate`: the runtime needs memory for itself, such as a list for the release of a very deep value, a table of handles, its settings, or the output that a test captures. |

A `detach` is never alone: its place also has `allocate`, `copy`, `retain` (the parts of the elements) and `release`
(the old block). The detach of a `Box` has no `copy`, because its type says how large its contents are.
`bookkeeping` is never alone either: its place also has `allocate`. So a tool that asks for `allocate`
finds each request for memory without a special rule, and the other name says why.

A release needs such a list only when more than 128 releases run inside each other. The analysis counts how many can: that
of a `Vec[String]` runs those of the texts, which makes two. So the release of a value costs no `allocate`, except

- when its type contains itself, such as a tree or a list with `Box`;
- when only the block knows what is in it (a closure, a `dyn` value, a `Map`, a `Box`), and the program has a type of the
  first kind or a closure that captures a closure. Without them the release has a known end here too;
- when its type is more than 127 levels deep.

`retain` and `release` count the owners of a block, and also those of a handle such as `Mutex`, `Task` or `Sender`.

These are **not** operations: a load or a store of a value in registers or on the stack; the first count of a new block,
which is a part of `allocate`; and static data, such as a text literal, which is never counted and never freed. A `retain` of a literal stays in the list, because the code does not know where a text comes from.

`copy` is about the contents of a block. A move of a large struct or enum also copies bytes, from one place of the stack
to another, and the model does **not** count that. [#568] makes such values smaller.

### 2. Each operation has a place

The place is the expression or the statement of the source that the code was written for, as in the debug information.
Code that the compiler adds belongs to the place that needs it: temporaries are released at the statement that made them,
and a `return` releases what the function still has. The other origins are these:

| Origin | Code |
|---|---|
| `source` | An expression or a statement. |
| `scope_end` | The end of a block: its result gets an owner, and its locals go away. The place is the closing `}`. |
| `entry` | The start of a function: a closure reads what it keeps, and the checks of `requires` release their values. |
| `async_frame` | The frame of an `async fn`: the functions that run, drop and copy it. No place. |
| `wrapper` | A function that adapts another one: for a function value, a `dyn` method, a task, a caught panic or `main`. No place. |

Functions that the compiler writes for a type (retain, release, copy, hand over, equality, JSON) have no place of their
own. Their operations belong to each place that uses them.

A place is **direct** for the function that has it, and **transitive** for its callers. It says whether the operation
happens **always** when the place is reached or **sometimes** (a count, a capacity, a variant or a check of an argument
decides), and whether the place is in a loop. A loop does not multiply anything: the model names places, and [#581] counts what runs.

### 3. Three answers

For one function and one operation there are three answers:

| Answer | Meaning | Must have |
|---|---|---|
| `absent` | No call of the function can do it. This is proven. | – |
| `possible` | There is a place that can do it. | the place, and the calls that lead there |
| `unknown` | The compiler cannot see all of the code. | the reason |

- Two parts of a function are joined like this: `possible` wins over `unknown`, and `unknown` wins over `absent`. The
  reasons for `unknown` stay in the result when there is also a place, so nobody reads the list of places as complete.
- A report about an attribute names a `possible` place first, and then it still lists each `unknown` one. So the repair of
  one place does not uncover the next error without a warning.
- `possible` does not promise that it happens. `absent` promises that it does not.
- A measurement never turns `unknown` or `possible` into `absent`.

The reasons for `unknown`:

| Reason | Meaning |
|---|---|
| `function_value` | The call goes to a function value or to a `dyn` method. |
| `contents` | A block names the routine for what is in it: a `Box`, a closure, a `dyn` value, a value on its way to another thread. The type at the place does not say which routine that is. |
| `extern` | A C function of the program. The reason names it. |
| `library` | A function of the system or of OpenSSL that can ask for memory without the allocator of the runtime, such as `fopen`, `pthread_create` or `getaddrinfo`. The reason names it. |
| `runtime` | C code of the runtime that the reader cannot follow: a call through a pointer, or a function that it does not find. The reason names it. |
| `host` | On `wasm32` the host has the runtime. |
| `no_instance` | The program has no code for the function: a generic function that nothing uses, or one of `std` that nothing uses or that the compiler writes at each call, such as `vec.push`. |

### 4. Work after the start of a panic is not counted

`+`, `-`, `*`, `/` and `v[i]` can panic. If the message and the unwinding counted, no function with arithmetic could be
free of allocations. In a study for [#575], 144 of 261 functions had no request for memory, and only 66 when those of a
panic counted. So the answers describe calls that return, normally or with an error value.

- A panic starts when the runtime function for it is called. The arguments of `panic(..)` are evaluated before, so
  `panic(f"bad value {x}")` allocates.
- Everything that runs while the stack unwinds is left out, also `drop` methods. A `drop` method that runs at the normal
  end of a scope counts.
- `panic.catch` returns normally with a text. So its own place has `allocate`.

### 5. The answer is for one kind of build

The unit is one concrete instance of a function, in one build profile.

- **`program`**: `aic check`, `aic run`, `aic test` and `aic build` of an executable. A function borrows the parameters
  that it only reads.
- **`library`**: `aic build --artifact obj` or `lib`. C code can call the `pub` functions of the package, so each of them
  owns its parameters and releases them. `pub fn size(v: Vec[Int]) -> Int { v.len() }` has no `release` in a program, and
  it has one in a library. In an executable that is linked with C code, this is so for the functions that the C code names.

`aic check` judges the profile `program`. A build judges the profile that it builds, so a contract can hold in the check
and fail in `aic build --artifact lib`. Every report names its profile.

The model reads the code that the compiler gives to LLVM. LLVM can remove an operation, for example a `retain` and its
`release`, and it never adds one. So `absent` holds at each `-O` level.

### 6. What depends on the target and the runtime

| Part | Depends on |
|---|---|
| Decisions, and the places of `retain`, `release`, `allocate` and `cross_thread` in generated code | the profile only |
| Where a count changes: in generated code or in a call of the runtime | `--check-leaks`, AddressSanitizer and `wasm32` count in the runtime. It is the same operation at the same place. |
| Whether the count changes with an atomic operation | the block at run time, after `cross_thread` marked it. [#581] counts both kinds. |
| What a runtime function does | the C source of the runtime, see below. A function that names another one counts as a caller, so the answer can have an operation too many. What the reader cannot follow is `unknown` and never `absent`. The parts for Windows and for `--check-leaks` are left out. On `wasm32` the host has the runtime, and the answer is `unknown`. |
| Whether a `reallocate` keeps its address, and how large a block really is | the allocator. The model does not say it. |
| What a function of the C library, of the system or of OpenSSL does inside | nobody reads it. A short list names those that never ask for heap memory, such as `strlen`, `memcpy`, `read`, `write` and `clock_gettime`. Each other function is `unknown` (`library`), also `fwrite`, which makes the buffer of its stream. |

The build script of the compiler reads the C source and writes a table, which is a part of `aic`. On the computer of the
user nothing reads C code or looks for a C compiler. So the answers stay the same with a runtime that is compiled in
advance ([#566]).

### 7. The costs of a function are those of everything that it can run

`liyana::cost::analyze` is the one analysis for the checker, the builds and the reports ([#577]). It reads the code that
the compiler gives to LLVM, so it has the drops, the glue and the frames that no source line shows, and it needs no
second list of operations. It gives an answer for each function of the package, also for one that nothing calls.

What a call can run:

| Call | Functions that count |
|---|---|
| A function by its name | This function. |
| A function in a parameter, such as `f` in `apply(f, x)` | For a caller of `apply`: the functions that the caller hands over. For `apply` alone: each function with this type whose address the program has. |
| Another function value, or a method of a `dyn` value | The functions that the value can have, when the code that makes it is in reach: the same function, a function that returns it, or a caller. Otherwise each one with this type. |
| The routine of a block, when a value goes away or gets another owner | The routine that the code names. When only the block knows it, each routine of this kind in the program. |

- A library, a program without `main`, and an executable whose C code calls functions of the package can get function
  values and blocks from code that the compiler does not see. There `function_value` and `contents` stay as reasons for
  `unknown`, together with the functions that are known.
- The search for a function value stops after 60 levels or 2,000 steps. Then each function with this type counts. So the
  limit can add an operation, and it never takes one away.
- `possible` for `apply` alone can come from a function in another part of the program that has the same type. The witness
  names it.
- A list for releases is a cost of the outermost release. The release around another one runs the same routines and more,
  so each call counts as if it were the outermost. A `drop` method starts a new count.
- Functions that call each other have the costs of all of them. The search visits each function once for each operation,
  so it always ends.

The **witness** is a shortest list of calls from the function to a place that does the operation. The same program always
gives the same list. A list longer than 32 calls shows the first 31 and the last one, and says how many are left out.

Nothing is kept from one run to the next. Each run reads the whole program again, so a change in one function reaches all
of its callers, also those in other modules. [Decision 9](#9-nothing-is-kept-between-runs) has the reason, and [What the
analysis takes](#what-the-analysis-takes) the times. `aic check`
runs it only when a report or an attribute asks for it.

### 8. A limit in bytes is measured, and not proven

[#583] asked for `#[allocation_limit(N)]` on every function: the compiler proves that no call requests more than `N`
bytes. The attribute exists only for tests, and it compares `N` with the counts of one run. The user decided this on
2026-12-27, after these measurements.

A proof needs an upper bound for the size of each request and for the number of requests. In AICore the size of a `Vec`
or a `String` is a value of the run and no part of its type, so for most functions no such number exists. The analysis
of this record sorts the functions like this:

| Functions | `examples/` | `std` | Two larger packages |
|---|---:|---:|---:|
| All | 1,833 | 475 | 156 |
| Request nothing: `#[no_alloc]` says so already | 850 | 140 | 71 |
| Run code that the analysis does not know | 676 | 238 | 24 |
| Request memory, and all code is known | 307 | 97 | 61 |
| – of these, only blocks of a fixed size and no loop | 14 | 7 | 4 |

- A proved limit above 0 could stand on 14 of the 1,833 functions of the examples. With a rule for the length of a
  number in an f-string it would be at most 61, and in the functions looked at by hand about 35, which is 2 of 100.
- Such a function requests one small block, a `Box` or a closure. Nobody needs a limit there.
- The functions for which a limit is useful build lists and texts. Their bound depends on their arguments. It would be a
  formula such as `8 * count`, which needs a language for costs in signatures. That is another feature.

So the limit is a test. It gives an exact answer for the arguments of the test, and none for other ones. The reference
[says this first](../reference/memory.md#allocation_limit). `#[no_alloc]` stays the only proven promise.

- **What is compared:** `allocate` without `bookkeeping`, plus `reallocate`, in bytes. `free` gives no credit: the sum
  does not depend on the order in which threads run, and a largest use at one moment does.
- **No answer is a failure.** A report that is not complete can show that a test is over its limit, and never that it
  is in its limit.
- **Properties have no limit.** Each case has other values. The sum over all cases depends on the seed, and a limit for
  each case is a statement about the largest random value.

### 9. Nothing is kept between runs

[#648] asked whether a report after a small change can use parts of the one before. The answer of 2026-12-28 is no, with
these measurements of the self-host compiler (44,000 lines, 39 MB of code for LLVM in 2,619 functions):

| Change in one function | Functions with other code | The same without the numbers in it |
|---|---:|---:|
| Its body | 1,097 | 1 |
| Its parameters, and one call | 1,116 | 8 |
| A parameter that it keeps now | 1,346 | 23 |

- **There is something to save, and no safe key for it.** Few functions really change. But the generator has one state for
  the whole program: the numbers of texts and debug entries, the helpers that an earlier function needed, and what the
  called functions do with their arguments. The key of a function would have to name all of this. A key that forgets one
  thing gives a wrong "proven absent", and nobody sees it.
- **It would save about a third at most.** Only the code for LLVM and reading it belong to one function: 1.2 s of 3.2 s.
  The check, the plan of the calls, the search through the calls and the report need the whole program in each run. The
  store itself takes time and room too: 39 MB of text for each state of a program, or 5 MB when it is packed, and
  something has to remove the old ones.
- **A store for a program without a change** would save more, and nobody waits for it: whoever has the report can keep it
  with `--json`, and `aic diff --ownership` reads it.
- **What one run did more than once is gone.** The report found the second owners and the modes of the parameters with
  the same analysis of all functions, and did it more than once. Now it is one. And a program with `#[no_alloc]`,
  `#[no_copy]` or `#[no_rc]` had two analyses of its costs, one for the promise and one for the report. The report now
  takes those of the check (`KnownCosts`), when both are for the same build. This helps the first run as much as each
  later one. There is nothing to clean up, and no entry can be old or broken.

This can change when the generator writes each function without the state of the others, for example to use several
threads. Then the key is the input of one function.

## What this means for the next tasks

| Rule | Forbids |
|---|---|
| `#[no_share]` (exists, unchanged) | the decision `share` in the body, `E1372`. It says nothing about operations. |
| `#[no_alloc]` | `allocate`, `reallocate` |
| `#[no_copy]` | `copy`, `detach` |
| `#[no_rc]` | `retain`, `release`, `cross_thread` |

`possible` breaks the rule, with the place. `unknown` breaks it too, as "not proven" (`E1385`), with the reason.

- The three attributes are there since [#579], with `E1382`, `E1383` and `E1384`. The
  [reference](../reference/memory.md#no_alloc) has the rules for users.
- `#[no_panic]` (`E1390`, [#613]) is a fourth row of the same table, but it is no promise about costs. It uses the way
  through the calls of this analysis, with other code and other tables. The
  [reference](../reference/contracts.md#a-function-that-never-panics) has its rules.
- `no_instance` is only a warning, and only in `aic check`: no program can break the promise of code that does not exist,
  and a build without the tests must not fail when the check passes.

- `cross_thread` makes the count of a block atomic and visits all parts of the value, so `#[no_rc]` forbids it.
- `check_unique` only reads a count. It is allowed everywhere, and so is `free`.
- `bookkeeping` breaks `#[no_alloc]`, because its place also has `allocate`.
- In the study for [#575], 143 of the 144 functions without a request for memory also had no share and no release. The
  analysis finds more: of the 1,865 functions of the examples, 885 can have `#[no_alloc]`, 916 `#[no_copy]` and 882
  `#[no_rc]`. 42 functions keep the first one and not the last one: they give data a second owner, or end a value. All three
  are rows of one table (`CONTRACTS` in `src/cost/contracts.rs`), so the third one costs no code of its own.
- A change of a `Vec` or a text counts as `copy`, because the analysis does not know that the value has one owner. This
  includes a literal with more than one element, which is built with one call for each further element.

`shares[]` of `aic check --report-shares --json` and `E1372` do not change.

## How the model is tested

`tests/cost_model_tests.rs` reads the code that the compiler gives to LLVM and the C source of the runtime. No build has a
trace in it. A test reads the C source again and compares the result with the table in the compiler.

- `tests/cost_model/cases/` has eleven programs, each with the expected decisions and operations at each place.
- A call that does work and has no place and no origin of the table above is an error of the test. So is an expected file
  that stays the same without one of the calls, and a function of the runtime that changes a count and is in no table.
- `an_allocation_that_c_code_hides_is_never_absent` hides requests for memory in C code: behind helpers, macros, tables and
  pointers, in a function of the library, and in one that is missing.
- `tests/cost_calls_tests.rs` has the calls: other modules, recursion, function values, `dyn` values, C functions,
  libraries and `wasm32`. It compares the search with a second way to the same result, which joins the calls again and
  again until nothing changes. It also runs a program with `-O0` and `-O2` and counts its requests for memory: a function
  whose answer is `absent` adds none.
- `cargo test --test cost_model_tests -- --ignored --nocapture` compares the shares with the code of all examples.

## What the comparison shows

Measured on commit `3c91b285` with the example of this change, on macOS and arm64: the 379 programs below `examples/`
that have a `main` and no error, in the profile `program`. A place counts once, also when several instances or programs
have it. "Code" is a `retain` in a function that the program reaches. "`std`" has the modules that these programs import.

| | Examples | `std` |
|---|---:|---:|
| Shares in the analysis | 346 | 157 |
| – with a `retain` | 148 | 57 |
| – the code has none | 194 | 31 |
| – in a function that no program uses | 4 | 69 |
| Places with a `retain` | 146 | 61 |
| – that belong to a share | 122 | 52 |
| – that no share explains | 24 | 9 |

The totals do not have to agree. These are the reasons.

A share without a `retain`:

- **Handles and closures** (187 in the examples, 14 in `std`). The analysis says `scope_end` for each kept value that can
  hold a handle or a closure. The code still hands over a temporary value, and a handle at its last use.
- **A generic function** (6 and 17). The analysis sees `T`. Each instance in these programs has a plain type such as
  `Int`, or its code hands the value over.
- **A part of a temporary value** (1). `match arc_get(own) { Ok(words) => vec.push(words, ..) }` in
  `examples/io/shared_values.aic`: the analysis says `element`, and the code takes `words` out of the result.

A `retain` without a share, in the 24 places of the examples:

- A text literal in a variable is not handed over (4).
- A closure or a `dyn` value has an owner while it is called or read in a loop (4).
- A closure reads what it keeps when it starts (4).
- `self.items = vec.push(self.items, item)` and the same with the value of a lock (6): the old value stays in its place
  until the new one is there. `vec.push` still appends in the same block, so it does not copy.
- `clone()` of a derived type (2), a call in a contract (2), and a part of a value in an f-string (2).

Two differences of the plan (3.9) have an explanation now. The three results of `json.encode` and `json.decode_with` that
were copied out of a temporary got a `retain` that no share explained. Commit `d9e15e4b` removed it, and the case
`json_temporaries` keeps it that way. In `std`, 111 shares stood against 81 in the code: the instances of generic
functions with a plain type share nothing, as the case `generic_values` shows with `Int` and `String`.

## What the analysis takes

Measured with a release build of `aic` on macOS and arm64, in milliseconds. "Check" is the front end, which `aic check`
runs in any case. The other columns are what the analysis adds.

Measured again on 2026-12-28 for [#648], the median of five runs. "Small" is a program of 36 lines that uses `std`,
and "large" is the self-host compiler with 44,000 lines. "Before" is the compiler without the changes of [decision
9](#9-nothing-is-kept-between-runs), and both ran in turn.

| Run | Small, before | Small | Large, before | Large | Memory, large |
|---|---:|---:|---:|---:|---:|
| `aic check` | 124 | 123 | 786 | 814 | 200 MB |
| `aic check --report-ownership=full --json` | 232 | 209 | 4,202 | 3,515 | 465 MB |
| The same again, nothing changed | 228 | 200 | 4,047 | 3,216 | 465 MB |
| After a change of one body | 232 | 198 | 3,946 | 3,254 | 465 MB |
| After a change of a signature and its call | 230 | 203 | 3,955 | 3,414 | 465 MB |
| After a parameter is kept that was only read | 230 | 198 | 3,854 | 3,161 | 465 MB |
| `aic check` of a program with a promise | 158 | 151 | 2,721 | 2,553 | 420 MB |
| The report for a program with a promise | 248 | 201 | 5,669 | 3,124 | 456 MB |

Two runs of `aic check` differ by up to 7 %. Both compilers do the same work there.

| Part of the report, before | Small | Large |
|---|---:|---:|
| Second owners and modes of the parameters (now about half) | 41 | 1,150 |
| Plan of the calls | 5 | 480 |
| Code for LLVM | 13 | 1,080 |
| Reading it | 1 | 150 |
| Trace, calls and answers | 1 | 70 |
| The report itself | 15 | 240 |

- A normal `aic check` does not run the analysis.
- A report takes the same time after a change as at first.
- The code generator is the largest part. An analysis of the source would be faster, and it would need a second list of
  all operations that the code generator adds, which can differ from the code.

### An analysis keeps all overflow checks

[#653] lets a build leave out an overflow check when a proof shows that the step cannot fail. To find these steps, the
compiler walks through each function on several threads. The analysis used the same code as a build, so each report did
this too, and its processor time grew more than its time on the clock ([#703]). Now only a build looks for these steps.
The code that an analysis reads has all checks. A check that stays changes no answer: it asks for no memory and does not
copy, and what happens after a panic does not count ([decision
4](#4-work-after-the-start-of-a-panic-is-not-counted)).

Measured on 2026-12-28 with the full report of the self-host compiler: the median of five runs, all compilers in turn,
each with its own `std`. "Promise" is the same program with one function that has `#[no_alloc]`. [#653] came before
[#648].

| Compiler | Time | Processor | Memory | Instructions | Promise: time | Promise: processor |
|---|---:|---:|---:|---:|---:|---:|
| Before #653 | 3.61 s | 3.61 s | 437 MB | 45.1 G | 5.10 s | 5.09 s |
| With #653 | 4.60 s | 7.01 s | 471 MB | 79.1 G | 7.10 s | 11.88 s |
| With #653 and #648 | 3.98 s | 6.36 s | 479 MB | 70.9 G | 3.91 s | 6.22 s |
| Only a build looks for the steps | 2.98 s | 2.97 s | 436 MB | 37.1 G | 2.95 s | 2.95 s |

- After a change of one body, the full report went from 6.29 s of processor time to 2.98 s, the short one from 6.16 s to
  2.80 s, and `aic check` of the program with a promise from 5.62 s to 2.29 s.
- `aic check` without a promise takes 0.75 s with each of them, and the reports of the small program need 1 % fewer
  instructions.
- `python3 scripts/ci/report-times.py --aic old=<path> --aic new=<path>` repeats the measurement, and says whether the
  compilers write the same report. With `--phases` it also shows how long each phase takes and how often it runs.

### One request asks once

`aic review`, and `aic context` and `aic query` with `--ownership`, asked for the parameter modes and for the second
owners of a program one after the other, and each question did the same analysis ([#710]). With a promise, `context` and
`query` also analyzed the costs twice: once for the check of the promise and once for the answer. Now each program has
one analysis of each kind in a request. The base and the candidate of a review stay two programs, and nothing is kept
for the next request ([decision 9](#9-nothing-is-kept-between-runs)).

Measured like the table above, after a change of one body in the self-host compiler. "Before" has the change of [#703].

| Request | Time, before | Time | Memory, before | Memory | Promise: time, before | Promise: time |
|---|---:|---:|---:|---:|---:|---:|
| `aic review` | 3.71 s | 2.97 s | 393 MB | 400 MB | 6.72 s | 5.99 s |
| `aic context --ownership` | 3.34 s | 2.97 s | 444 MB | 445 MB | 4.85 s | 2.97 s |
| `aic query --ownership` | 3.13 s | 2.75 s | 420 MB | 426 MB | 4.64 s | 2.76 s |

- All of them run on one thread, so the processor time is the same as the time.
- A review of a program with a promise needs the costs of both versions, and got them once each before too.
- `aic check` and its reports take the same time as before.

[#566]: https://github.com/keaz/aicore/issues/566
[#568]: https://github.com/keaz/aicore/issues/568
[#575]: https://github.com/keaz/aicore/issues/575
[#576]: https://github.com/keaz/aicore/issues/576
[#577]: https://github.com/keaz/aicore/issues/577
[#578]: https://github.com/keaz/aicore/issues/578
[#579]: https://github.com/keaz/aicore/issues/579
[#580]: https://github.com/keaz/aicore/issues/580
[#581]: https://github.com/keaz/aicore/issues/581
[#583]: https://github.com/keaz/aicore/issues/583
[#613]: https://github.com/keaz/aicore/issues/613
[#648]: https://github.com/keaz/aicore/issues/648
[#653]: https://github.com/keaz/aicore/issues/653
[#703]: https://github.com/keaz/aicore/issues/703
[#710]: https://github.com/keaz/aicore/issues/710
