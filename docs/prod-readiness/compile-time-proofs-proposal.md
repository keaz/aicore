# Prove At Compile Time That A Program Does Not Stop: Study And Proposal

*For the maintainer of Liyana.*

Status: proposal of 2026-12-26, accepted on the same day with all [five decisions](#decisions-for-the-user) as proposed. Nothing here is implemented, unless it says "today". The steps 1 to 9 are #607 to #615, and [the execution plan](execution-plan.md#wave-7-programs-that-cannot-stop) has their order. The measurements ran with changed copies of the compiler of commit `da32ce3a`. Numbers such as `#565` are issues of this repository.

The user asked for as many mistakes as possible at compile time, with three points:

1. A contract that is not proved is a check at run time today. It should be able to fail the build.
2. An overflow and a bad index are a panic today. It should be possible to prove that they cannot happen.
3. Unsafe code and C code are trusted today. Unsafe code should be verified. C stays trusted.

A statement with the mark *(read)* comes from the code or the documents, and *(estimate)* is a guess. The rest I measured.

- [Conclusion](#conclusion)
- [Where a program can stop](#where-a-program-can-stop)
- [What each step proves](#what-each-step-proves)
- [What is left, and what a programmer writes](#what-is-left-and-what-a-programmer-writes)
- [The strict form](#the-strict-form)
- [The solver `z3`](#the-solver-z3)
- [Unsafe code, C code and `std`](#unsafe-code-c-code-and-std)
- [What stays possible](#what-stays-possible)
- [Speed of programs](#speed-of-programs)
- [Steps](#steps)
- [Decisions for the user](#decisions-for-the-user)
- [Method and limits](#method-and-limits)

## Conclusion

**A strict mode is realistic, and it does not need `z3`.**

1. **The compiler can prove much more than it uses today.** It has two ways to prove things. The code generation uses simple intervals: they prove 11 of the 451 calculations in the Postgres client that could overflow. The proofs of `total fn` follow each way through a function. They prove 289 of the 451, but today they run only for `total` functions, loops and values with a condition. So the first step is mostly a connection between two existing parts.
2. **Known lengths help most in code that reads texts and lists.** In seven packages the proved places grow from 77 to 112 of 209.
3. **The rest is small enough to write by hand.** I changed copies of seven packages, the calculator and a part of the Postgres client. That took 24 new or changed lines for 1,000 lines of code. 156 open places became 24.
4. **The open places are worth a look.** I tried four of them in the Postgres client with unusual input. All four panic. Two more panics turned up in `std.time` and in the package `http`.

I recommend this:

- **The default does not change.** A new list shows the open places.
- **A package can choose the strict form** in `aic.toml`. Then an open place in its own code is an error, unless the code accepts it with a reason.
- **`#[no_panic]` before a function** is the stronger promise. It counts everything that the function calls.
- **`liyana init` does not switch the strict form on yet.** The first idea was to do it when the numbers allow it. They do not yet: without help from the programmer there is still one open place for each 38 to 130 lines.

Before the first release I would only add missing `requires` clauses to `std` and fix the defects that this study found. All the rest adds something and breaks no program, so it can come later.

## Where a program can stop

These are the places in the projects' own functions, without tests and without `std`. "Today" is what `liyana build` proves with intervals. "All ways" is the engine of `total fn` as it is now, used for each function.

| Code | Lines | Places | Proved today (overflow, index, division, shift) | Proved with "all ways" |
|---|---|---|---|---|
| Seven packages | 4,548 | 209 | 6 | 77 |
| Calculator | 914 | 49 | 0 | 14 |
| Postgres client | 18,637 | 526 | 75 | 358 |
| Self-host compiler | | 876 | 0 | 562 |
| Examples | | 1,805 | 98 | 485 |

The column "today" leaves out contracts, because my trial compiler does not count what the interval check proves about them.

By kind:

| Kind | Packages | Calculator | Postgres client | Self-host compiler | Examples |
|---|---|---|---|---|---|
| Overflow | 130 | 35 | 451 | 645 | 1,322 |
| Index of a list, a text or bytes, a slice, a key of a map | 74 | 9 | 2 | 0 | 144 |
| Division | 3 | 0 | 46 | 0 | 80 |
| Shift | 0 | 0 | 22 | 0 | 17 |
| `requires` at a call | 0 | 2 | 0 | 200 | 75 |
| `ensures` | 0 | 3 | 0 | 17 | 76 |
| Invariants and conditions of types | 0 | 0 | 0 | 14 | 70 |
| `panic` in the code | 2 | 0 | 5 | 0 | 9 |

The examples also have 12 checks of other kinds. The Postgres client has few indexes because it uses `vec.get` nearly everywhere. All five explicit panics of the client are in its helpers for tests.

**`std` is in good shape.** It has 199 such places in 1,077 functions. 88 are proved without a change and 111 with the steps below. Of the 88 that stay open, 41 are in `std.testing`, 39 in `std.time`, and 8 in all other modules together. There is no `unwrap` or `expect` in `std`.

Most functions have no open place. In the Postgres client 72 of 1,147 functions have one, with the steps below.

## What each step proves

Each column adds one step to the column before. All steps run without `z3` and give the same answer on each machine.

| Code | Places | All ways | + lengths | + size limit | + loop limits | + `Bool` results | + more work |
|---|---|---|---|---|---|---|---|
| Packages | 209 | 77 | 112 | 117 | 121 | 119 | 125 |
| Calculator | 49 | 14 | 23 | 23 | 23 | 25 | 27 |
| Postgres client | 526 | 358 | 363 | 384 | 382 | 383 | 397 |
| Self-host compiler | 876 | 562 | 576 | 591 | 590 | 619 | 634 |
| Examples | 1,805 | 485 | 533 | 540 | 773 | 797 | 872 |

- **Lengths.** The length of a `Vec`, a `String` and `Bytes` is a value that the proofs know. They also know what `std` functions do with it, for example that `vec.push` adds one and that `bytes.from_string(t)` has the length of `t`. After a check that did not panic, its condition is a fact. The content of `Some(x)` and `Ok(x)` is known.
- **Size limit.** No list or text has more than 2^56 elements, because no machine has the memory. So `i + 1` cannot overflow for an index `i`. The exception is a list whose elements need no memory: there 2^56 calls of `push` would be needed.
- **Loop limits.** The compiler finds simple limits of the names that a loop changes, and keeps facts where several ways meet.
- **`Bool` results.** Clauses such as `ensures !result || at < len` and `ensures match result { Some(n) => n >= 0, None => true }` work, and so does the declared invariant of a struct.
- **More work.** The proof of a function stops after a fixed number of steps. This column allows 15 times as many as today. In places where a column has a smaller number than the one before, the new facts cost work and some proofs ran out of steps.

`for i in 0..v.len()` with `v[i]` needs the first two steps. Facts from an `if` and from `requires` are part of "all ways" already. Ranges of call results come from `ensures` clauses.

**A search for missing clauses gives little.** The compiler can look at all callers of a private function and guess a `requires` clause. With the work limit of today this proves 11 more places in the packages and 8 in the calculator. In the Postgres client it was 1, with an earlier version of the trial. It is slow, and a changed caller could break a proof far away. It is better as a tool that proposes a clause for the source code.

**The cost of the check.** `liyana check` of a program with a large part of the Postgres client needs 0.56 s of processor time. With the proofs for all functions it needs 5.99 s. For the package `http` it is 0.48 s and 0.90 s. The copy of the compiler was built with little optimization and also prints its results, so the real numbers are lower. Still, this is too much for each build. The proofs should run only when someone asks for the list or uses the strict form.

## What is left, and what a programmer writes

Open places after all steps except "more work", by reason:

| Reason | Packages | Calculator | Postgres client | What to write |
|---|---|---|---|---|
| An index has no known relation to the length | 32 | 7 | 1 | an `invariant` of the struct or the loop, or `v.get(i)` |
| A counter goes up or down by a small number | 15 | 4 | 34 | often nothing useful, see below |
| The result of a call, or a part of a value, has no limits | 15 | 2 | 34 | `ensures`, a type with a condition, a smaller type |
| A parameter or a field has no limits | 15 | 4 | 32 | `requires`, a type with a condition |
| A sum or product in a loop | 8 | 0 | 11 | `checked_add` and an error value, or a limit |
| The result of `/`, `%`, `&` or `\|` | 0 | 0 | 10 | nothing: a better proof can do this |
| A contract | 0 | 5 | 0 | a clause at the caller; for `Float` an accepted place |
| `panic` in the code | 2 | 0 | 5 | it is visible already |
| Others | 3 | 2 | 16 | |

### Written by hand

I changed copies until the list was empty or only hard places were left. The proofs had a higher work limit here.

| Code | Lines | New or changed lines | For 1,000 lines | Open before | Open after |
|---|---|---|---|---|---|
| `log` | 166 | 0 | 0 | 0 | 0 |
| `args` | 753 | 6 | 8 | 7 | 2 |
| `retry` | 118 | 2 | 17 | 2 | 0 |
| `http` | 2,539 | 45 | 18 | 59 | 1 |
| `config` | 88 | 2 | 23 | 1 | 0 |
| `routing` | 346 | 8 | 23 | 4 | 1 |
| `pool` | 538 | 13 | 24 | 9 | 0 |
| Calculator | 914 | 34 | 37 | 22 | 5 |
| Postgres `codec.aic`, dates and binary numbers | 1,651 | 63 | 38 | 52 | 15 |
| **All** | **7,113** | **173** | **24** | **156** | **24** |

I chose the part of the Postgres client because it has the most open places. The whole client needs fewer lines *(estimate)*.

Of the 173 lines, 53 use a `saturating_` or `wrapping_` function, 31 are clauses, 4 use `get`, and 85 are other code, such as a tuple in place of a list of three numbers. Most of them replace a line. In total 190 lines went away.

The tests of the calculator and of the packages `args`, `config`, `pool`, `retry` and `routing` pass with the changes. For `http` this is not shown: most of its tests need the network, which my test run did not allow, and 37 of 45 failed with and without the changes. The changed part of the Postgres client passes `liyana check`; I did not run its tests.

The 24 places that stay open:

- Five are contracts about `Float` in the calculator. No proof without `z3` knows a `Float`.
- Two are lists in `args` that grow together with a counter.
- Fifteen are calendar formulas and values that go through nested `Option` values in the Postgres client. A better proof can do a part of them.
- One is an `ensures` clause of a method that changes `self`, and one is the index in a loop over two lists.

### Two warnings from this work

**`saturating_add` can hide a mistake.** It is the fastest way to an empty list, and an agent will find it at once. I used it 28 times in `http`. For a time limit it is right: "very long" stays very long. For the digits of a number it is wrong: a text with 30 digits becomes the largest `Int` without an error. So the compiler must not propose it in general. Its proposals should have this order: a limit where the value comes in, then `checked_add` with an error value, then `v.get(i)`. It names `saturating_` only for times and `wrapping_` never.

**A counter is a special case.** A name that starts at 0 and grows by 1 needs 292 years to overflow, with one step each nanosecond. There is no useful code to write against it. I propose that the compiler accepts this case for a local name that starts with a constant and that each pass of a loop changes by 1. The list says "needs more than 100 years", not "proved", and the check stays in the program. The rule cannot hold for a field, because other code can store any number there.

### Real mistakes that the list found

| Place | Input | Result |
|---|---|---|
| Postgres client, four calculations | numbers from outside that are very large | panic, three of them called through a probe |
| Package `http` | a very large time limit in the configuration | panic |
| `std.time.add_days` | the largest `Int` | panic |

For the three places with a probe I called a private function. I did not trace the way from the public functions. I did not try the other open places, so I cannot say how many are real.

`z3` can find such input itself. In the Postgres client it gave a counterexample for 29 calculations.

## The strict form

I recommend two forms, because they answer two questions.

### For a package: "each place in my code is looked at"

```toml
[checks]
panic = "deny"
```

- An open place in the package's own functions is an error. It shows the condition that is missing and what the compiler knows.
- A `requires` clause of a called function must be proved at the call. So a bad argument for `std` or a dependency is found at this place.
- Without the key, nothing changes. `"warn"` gives a count and the list.
- A dependency keeps its own setting. The report names the dependencies that are not strict. An error in the code of somebody else would help nobody.

### For a function: "a call never panics"

```text
#[no_panic]
fn sum_of(prices: Vec[Price]) -> Int { .. }
```

This is `#[no_alloc]` for panics. The rules in [Memory](../reference/memory.md) fit, and so does the analysis: it works on the generated code, follows calls into `std` and the C runtime, and has a name for the panic functions already *(read)*.

| Case | Rule |
|---|---|
| A called function, also in `std` and in dependencies | counts, with the way to the panic in the error |
| A generic function | must keep the promise for each type that the program uses |
| A closure | counts where it is called; a value that outside code can make is "not proven" |
| A trait bound and `dyn` | counts what the methods of the program can do |
| `panic.catch` | the panic inside does not leave the function, so it does not count |
| No memory left | does not count, and the documents say so |

`total fn` stays the strongest form: it also proves that the function ends. It refuses more code, for example closures and most of `std`.

In a strict function without a panic, the invariant of an argument can be a fact. Today it is none, because a panic can leave a struct that breaks it. **This needs care.** Another function can leave such a struct, and code can open a lock again with `clear_panic`. So the invariant may help the proof of the list, but it must not remove a check until this case is closed.

### Accepted places

Some places stay open for a good reason. The code must show them:

```text
#[may_panic(overflow, reason = "the counter of sent bytes cannot reach 2^63")]
fn add_sent(total: Int, count: Int) -> Int { total + count }
```

- The attribute names the kind and needs a reason. It covers one function, so the function should be small.
- An attribute that covers nothing is a warning, so old ones go away.
- The report lists each accepted place with its reason, and `liyana diff --semantic` shows a new one.
- `panic("..")` and `unreachable("..")` are visible in the code and in the effect `panic`. The package form allows them and lists them. `#[no_panic]` does not.

### Is it usable?

For a package: yes, after the steps 1 to 4 [below](#steps). 24 lines for 1,000 lines is a small price for code that many programs use.

For each new project: not yet. There is still one open place for each 38 lines in the calculator, 51 in the packages and 130 in the Postgres client. A beginner would meet the error in the first hour, often for a counter. I would decide this again when agents have written ten programs in the strict form. A fair limit is at most five false open places for 1,000 lines, and no more wrong programs than without the strict form.

## The solver `z3`

**A strict build should not need `z3`.** I let `z3` answer the overflow and division places too:

| | Packages | Calculator | Postgres client |
|---|---|---|---|
| Only `z3` proves it | 20 | 3 | 19 |
| Only the built-in proofs prove it | 4 | 1 | 72 |

So `z3` adds 42 places, and lengths in the built-in proofs cover a part of them. In 32 cases it gave up. That does not justify a second program that each user must install in one exact version.

The rule stays: the same source gives the same program with and without `z3`. I add a second rule: **the same source is accepted or refused with and without `z3`**.

**Proofs in the repository.** There are three ways, and only one is sound without `z3`:

| What the repository has | A build without `z3` | Sound? |
|---|---|---|
| "`z3` proved this", with a hash of the question | believes a file | no: anybody can write the file, and nothing notices |
| A complete proof from `z3` | needs a second checker for the rules of `z3` | yes, but it is a large part to trust and to maintain |
| The missing step as a clause in the source code | proves the step itself | yes |

I recommend the third way. When `z3` can prove a place and the compiler cannot, `liyana check --solver` proposes a clause that closes the gap. The programmer reads it, and each build proves it again.

`z3` stays useful for **counterexamples**. "This place panics for `seconds = 9223372036854776`" convinces more than "not proved". The evaluator runs the example first, so it is always right *(read)*.

**A new compiler must not prove less.** Otherwise an update breaks strict packages. A test in CI keeps the list of proved places of the examples and packages, and it fails when one disappears.

## Unsafe code, C code and `std`

### Unsafe code is small in this language

There is no raw pointer that a program can read. `unsafe` allows a call of an `unsafe fn` or of an `extern` function, and nothing else. In the packages, the calculator and the Postgres client I found no use of it. A few examples have it.

So "verify unsafe code" means: verify each call.

- **`unsafe fn` with `requires`.** Today the clause is a check at run time, and a call that always breaks it is an error (`E4006`). In the strict form it must be proved at the call.
- **`extern` with `requires`.** (Done with [#614](https://github.com/keaz/aicore/issues/614), except for the strict form.) Before, this was an error (`E1066`). I propose to allow it. The compiler checks the clause before the call, because C cannot do it. In the strict form it must be proved.
- **`extern` with `ensures`.** This is a claim about C code. I propose to check it after each call, always, also in the strict form. Then a wrong claim stops the program at the right place, and the proofs may use the clause as a fact. It is never only believed.
- **What a clause cannot say**, such as "C keeps no copy of this text", belongs in a reason. The trust report shows it.

### The larger trusted part is under `std`

`std` calls 461 intrinsic functions. Behind them are 31,492 lines of C. The proofs believe the signatures of all of them. A program cannot call them itself (`E2102`).

- **Some of them panic without a clause.** `string.repeat("a", 0 - 1)` stops the program, and the signature does not say so. The formatting of a `Float` with a number of digits has the same gap *(read)*. In all of `std` only two functions, both in `std.testing`, have a `requires` clause.
- **The proofs need facts about lengths.** In the trial I put them into a table in the compiler. The right place is an `ensures` clause in `std`, checked against the body where there is one, and tested with random values where the body is C.
- **Less C is the real answer.** Each function that moves from C to Liyana leaves the trusted part. The self-host plan goes this way. Until then, the runs with the sanitizers and the random programs are the evidence for the C part.

### The trust report

`liyana check --trust` (and `--json`) names what a program believes without a proof:

- each `extern` declaration, with its clauses, its effects and the places that call it
- each `unsafe` block and each `unsafe fn`
- each accepted place, with its reason
- each contract and each operation that stays a check
- each dependency that is not strict
- the intrinsic functions that the program reaches, as a count by module

It is an option of the compiler and no package, because only the compiler knows which places it proved.

## What stays possible

The documents should say this next to the strict form:

- **No memory left, and no stack left.** Deep recursion can end the program.
- **Programs that do not end**, and tasks that wait for each other. Only `total fn` proves an end.
- **A wrong contract.** The compiler proves what the clause says, not what the author wanted.
- **A wrong result without a panic**, for example after `saturating_add`.
- **Errors in C code**, in the runtime and in libraries such as OpenSSL.
- **Errors in the compiler, in its proofs, in LLVM and `clang`.**
- **The outside world:** a lost connection, a full disk, a signal, `exit`.

Two measures make an error in the proofs harmless. First, **a proof removes no check at first.** A wrong proof then costs a surprise and not a wrong program. Second, all tests, examples and random programs run in CI in a mode where a place that was proved and still panics is an error of the compiler.

## Speed of programs

The answer of the [earlier study](compiler-improvements-proposal.md#what-proofs-can-save) stays: the gain is small. The upper limit was 20 % and 22 % fewer instructions for two programs full of arithmetic, and 28 % for a program with a grid.

Many more checks could go now: 289 in place of 11 in the Postgres client. But they are not in hot code. In five small programs for measuring speed, the proofs close 11 of 24 overflow checks. The open ones are the sums and products inside the loops, and these cost the time. I did not measure a program without the proved checks.

So speed is no reason for this work. Removing checks is a separate decision for later, after the proofs have run in CI for some months.

## Steps

Each step can be merged alone. They are sorted by gain. S is up to about two days, M is up to a week and L is more, for one agent with review *(estimate)*.

| Step | What | Size | Needs | When |
|---|---|---|---|---|
| 0a | `requires` clauses for `std` functions that panic on a bad argument | S | | done, `tests/std_argument_tests.rs` |
| 0b | Fix the defects: `std.time`, package `http` | S | | `std.time` is done, `http` before the first release |
| 1 | The list of open places, with the proofs of `total` for all functions | M | | after |
| 2 | Lengths, size limit, contents of `Some` and `Ok` | M | 1 | after |
| 3 | `ensures` clauses about lengths in `std` | M | 2 | after |
| 4 | Loop limits, `Bool` results, `&` and `%`, a higher work limit | M | 2 | after |
| 5 | The strict form of a package, and accepted places | M | 1 to 4 | after |
| 6 | The trust report | S | 5 | after |
| 7 | `#[no_panic]` | M | 1 to 4 | after |
| 8 | Contracts of `extern` declarations | S | 1 | after |
| 9 | Counterexamples of `z3` for operations, and proposed clauses | M | 1 | after |

**Acceptance criteria:**

- **0a.** Each public `std` function that panics for some argument says so in a `requires` clause. A test calls each one with the argument that breaks the clause, and the message names the clause. `string.repeat("a", 0 - 1)` is an error of `liyana check`.
- **0b.** `add_days` and `add_hours` have a clause or an error value for large numbers. The time of `from_utc_millis` does not depend on the year. No time in the configuration of `http` panics.
- **1.** `liyana check --show-checks` lists each open place with the missing condition. It proves at least 289 of the 451 calculations of the Postgres client. A normal build is not slower. This is proposal 4 of the [proposal about agent features](agent-features-proposal.md#4-the-compiler-lists-the-checks-that-it-left-to-run-time) with better proofs. The CI mode for proved places that panic is part of this step.
- **2.** `for i in 0..v.len()` with `v[i]` is proved for `Vec`, `String` and `Bytes`. At least 112 of the 209 places in the packages are proved.
- **3.** The table in the compiler is empty. The clauses are visible in `liyana doc`. A test with random values checks each clause of a function in C.
- **4.** At least 125 places in the packages and 397 in the Postgres client are proved. A program with the size of the Postgres client needs less than two more seconds.
- **5.** The packages of this project build with `panic = "deny"`. An accepted place without a reason, or without effect, is reported.
- **6.** The report of an example with C code names each declaration and each call. The output is the same on each machine.
- **7.** The tests of `#[no_alloc]` have a counterpart for generic functions, traits, closures, `std` and C.
- **8.** A broken `requires` clause stops the program before the C function runs. A broken `ensures` clause stops it right after.
- **9.** Each counterexample is confirmed by a run. Without `z3`, `liyana check` accepts and refuses the same programs.

Not proposed: a search for clauses in each build, `z3` as a part of the build, a language for proofs written by hand, and proofs about `Float`.

## Decisions for the user

The user accepted the recommendation for each of them on 2026-12-26.

1. **The strict form:** both the setting for a package and `#[no_panic]`, as proposed? With only one of them, I would take the package.
2. **New projects:** is it right that `liyana init` does not switch it on yet?
3. **Accepted places:** an attribute with a reason for a whole function, as proposed, or a new form for a single expression? The second is more exact, but it is new grammar.
4. **Counters:** may the compiler accept "needs more than 100 years" for a local counter, with its own words in the list?
5. **Before the first release:** only 0a and 0b?

## Method and limits

- The trial is a changed copy of the compiler that prints each place and the answer of the proofs. It is not for a merge. It has no tests of its own, so a few of its proofs can be wrong. The numbers show what is possible, and a real implementation can differ.
- The packages are `args`, `config`, `http`, `log`, `pool`, `retry` and `routing`. I changed only copies. The copy of the Postgres client needed changes for this compiler before the study.
- 111 of 568 example files gave no result. Most of them are wrong on purpose.
- A place that no way through its function can reach counts as proved.
- The proofs stop at the border of a function. A function without clauses must hold for each argument. That is why so many parameters are "without limits".
- I did not measure how well agents write strict code. This is the largest open question.
