# Features That Help AI Agents Write Correct Code: Proposal

*For the maintainer of Liyana.*

Status: proposal of 2026-12-25. The user accepted proposals 1, 2, 3a and 6 for the first release on the same day; they are items 2.9 to 2.12 of the [execution plan](execution-plan.md), issues #549 to #552. The other proposals are open. Nothing in this document is implemented, unless it says "today". The tests ran with the compiler of commit `5e6001b9`. Numbers such as `#541` are issues of this repository.

- [Summary](#summary)
- [The yardstick](#the-yardstick)
- [What went wrong in the trials](#what-went-wrong-in-the-trials)
- [Proposals](#proposals)
- [Ranking](#ranking)
- [Rejected ideas](#rejected-ideas)
- [Decisions for the user](#decisions-for-the-user)
- [Method, limits and sources](#method-limits-and-sources)

## Summary

Liyana was started as an agent-native and verifiable language: its main author is an AI agent, effects are explicit, and everything is verified "compile-time when possible, otherwise runtime checks" ([the first brief](../archive/OriginalPrompt.md)). So one question decides about each idea here: **does it find a mistake earlier than today?** The best place is the compiler. The second best is a test run that nobody had to write. The worst is silence.

Silence is still common. I wrote 41 small programs with one typical mistake each. The compiler reported 5 as errors and 2 as warnings. For 6 it printed only a note, and for 28 nothing.

The five most useful proposals:

1. **[A function says what it changes](#1-a-function-says-what-it-changes).** Today a function without any effect can change the `Map` of its caller, and nothing in the signature shows it. Even a `requires` clause can do it. This is a hole in the promise "explicit effects", and an agent that reads only signatures draws wrong conclusions. The form that closes the hole exists already: `RefMut`.
2. **[No value is lost in silence](#2-no-value-is-lost-in-silence).** `items.push(x);` does nothing, and it was the most frequent mistake in my programs. `fs.write_text(..);` hides an error, and nothing reports it. Both become errors.
3. **[Contracts are tried without a test](#3-contracts-are-tried-without-a-test-and-weak-ones-show-it).** `liyana test` calls each function that has a contract with made-up values. It also shows a wrong result that the contract would accept. By hand, this found all 3 broken functions among 16, with no false alarm, and it showed a gap in each of the 16 contracts.
4. **[The compiler lists the checks that it left to run time](#4-the-compiler-lists-the-checks-that-it-left-to-run-time).** An index, a division or a `requires` clause that is not proved can stop the program. Today `liyana check` is silent about it. The compiler has the facts already, because `total fn` uses them.
5. **[`liyana review`: one verdict for a change](#5-liyana-review-one-verdict-for-a-change).** It answers the question "is this done?": it runs the checks and the tests, shows each contract and test that became weaker, and requires that new tests fail on the old code.

Before the first release I recommend four things. Proposals 1 and 2 make programs invalid that are valid today, so they get more expensive with each user. The small part of proposal 3 reports contracts and tests that say nothing. [Proposal 6](#6-a-wrong-name-or-a-foreign-form-gets-the-right-answer) stops automatic fixes that write wrong code today. All other proposals can wait until after the release.

## The yardstick

Each class of mistakes stands on one step of this ladder. A good proposal moves a class up.

| Step | A mistake is found | Example today |
|---|---|---|
| 4 | by `liyana check`, always | a missing effect, swapped newtypes |
| 3 | by `liyana test`, without a test written for it | nothing today |
| 2 | by a test that somebody wrote, or by a panic in use | an index out of range, a broken contract |
| 1 | never: the program gives a wrong result | an ignored `push`, a hidden error, a `Map` that a "question" changes |

Three more rules decided what is in the list:

- **A feature must not confuse.** An agent reads one page and then writes code. A second way to write the same thing makes each program harder to read.
- **A claim of the compiler must be true.** "No effects" must mean that nothing outside changes. Agents trust the signature, because reading all bodies costs too much.
- **Numbers before opinions.** Each proposal names what happened in a trial, or says that there is no evidence yet.

## What went wrong in the trials

### Writing programs

I wrote 11 programs of 60 to 170 lines from the documents only: a parser, a log tool, a ring buffer, a state machine, a word counter with tasks, an HTTP handler, a ledger, a cache, search and sort, an order of tasks, and CSV. I also changed a copy of an existing calculator.

| What | Result |
|---|---|
| Programs that passed the first `liyana check` | 2 of 11, and one of these two was wrong: it ignored a `push` |
| Errors in the first rounds, in total | 28 |
| More rounds until `liyana check` passed, in total | 19 |
| First answers with syntax errors only, which hid all type errors | 5 of 11 |
| Programs with an ignored `push` | 4 of 11, in 8 places |
| Programs that passed their own tests at once after `liyana check` passed | 10 of 11 |
| Errors from one missing `#[derive(..)]` | 9, with 9 KB of JSON |

So the type checker does its work: what passes is mostly right. The cost is in the first rounds, and in the mistakes that no step reports.

The change of the calculator shows such a mistake. I added `log2` to the list of known names and forgot the case that computes it. An existing `_` arm took it. `log2(8)` printed `8`. `liyana check` was clean, and all 11 tests passed. When I replaced the name `log2` in the list by another word, all 11 tests still passed.

### Six fresh agents

Six agents (Sonnet, no knowledge of Liyana) got a task and hidden tests. Three had the documents of the repository. Three had one file: a page of rules and the signatures of the modules they needed. "Tokens read" is what came on top of the start.

| Task | Help | Rounds with errors | Tokens read | Time | Hidden tests |
|---|---|---|---|---|---|
| stock list | documents | 2 | 45,600 | 45 s | 5 of 5 |
| stock list | documents | 0 | 43,400 | 41 s | 5 of 5 |
| stock list | one file | 0 | 26,100 | 27 s | 5 of 5 |
| stock list | one file | 1 | 27,800 | 31 s | 5 of 5 |
| job pool with channels and JSON | documents | 1 | 64,300 | 56 s | 6 of 6 |
| job pool with channels and JSON | one file | 1 | 33,200 | 35 s | 6 of 6 |

- All six programs were right in the end. One good file did not make the code more correct. It saved about 40 to 50 % of the reading and a third of the time.
- Two of the six forgot `import std.testing;`. The compiler answered 17 and 7 times `did you mean 'insert'?`.
- One agent could not find out what `string.parse_int` accepts, and wrote its own check.

### Contracts and tests

- **Weak contracts.** I ran 16 functions with contracts (14 from the examples, 2 from my programs) with made-up values, and then asked each contract about changed results. Each of the 16 contracts accepted at least one wrong result. Example: `insertion_sort` with "sorted and of the same length" accepts `[0]` for `[1]`.
- **Changed code.** I made 63 small changes in 8 of my programs, such as `+` to `-`. The compiler refused 11, tests found 33, contracts found 10, and 9 stayed unnoticed. Of these, 4 did not change what the program does, and 5 were real gaps in my tests.
- **Praise for nothing.** `ensures result >= 0 || result < 0` gets the note "discharged at compile time". `assert(true)` and an empty test pass.

### Errors that nobody sees

- 17 programs (16 examples and one of mine) have 131 calls to the file system that can fail. I replaced one call at a time by a failure and tried 19 of them, all in examples. All 19 runs ended with exit code 0 and without an error message. One run printed exactly the same text as before.
- A larger client program has 178 arms `Err(_)` outside of its tests, and 43 of them go on with a plain value such as `0`, `""` or `false`.
- In the same program 53 of 74 matches on its own enums have a `_` arm. A new variant goes there without a word.

### Tasks

A test in which two tasks read and then write one counter has a race. It passed in 35 of 37 runs.

## Proposals

The goals are: **(1)** correct code at the first try, **(2)** understand existing code with little context, **(3)** a fast and exact answer of the compiler, **(4)** check that the program does what was asked.

### 1. A function says what it changes

**Goals:** 1, 2 and 4. **Step:** 1 to 4.

**What happens today.** `Map` and `Set` change in place, and this needs no effect and no mark:

```liyana fragment
/// Looks like a question. It has no effect in its signature.
fn has_stock(stock: Map[String, Int], name: String) -> Bool {
    match map.get(stock, name) {
        Some(n) => n > 0,
        None => { map.insert(stock, name, 100); false },
    }
}

fn take(stock: Map[String, Int], name: String) -> Int requires has_stock(stock, name) || true { map.size(stock) }
```

- After `has_stock(stock, "tea")` the map of the caller has one entry more. `liyana check` says nothing.
- `liyana context` prints `stock borrows: the caller keeps the value`. This is true for the ownership and misleading for the content.
- `take` changes the map through its *contract*. The [contracts reference](../reference/contracts.md) says "A contract only reads".
- The same works for a field (`map.insert(shop.stock, ..)`), in a `&self` method, for `Set`, and in a closure of the type `Fn() -> Int`. My closure gave 1 and then 5 for the same call.
- A related case: my ledger program failed, because `ensures total(result) == total(ledger) + initial` read a map after the body had changed it. The right form is `old(total(ledger))`, and nothing said so.

**Proposal.** A function that changes a `Map` or `Set` of its caller takes a `RefMut`. This is the form that all other types have today, and it works for maps already:

```liyana fragment
fn remember(stock: RefMut[Map[String, Int]], name: String) -> () { map.insert(*stock, name, 100); }

remember(&mut stock, "tea");      // the call shows the change too
```

```text
error[E13xx]: `has_stock` changes its parameter `stock`, and its signature does not say so
  --> shop.aic:9:19
  help: take `stock: RefMut[Map[String, Int]]` when the caller should see the change,
        or take the map and return it
```

- The rule is also for a part of a parameter (a field, an element) and for `&self`.
- A function can still change its own maps, and a map that it takes and returns.
- `liyana context`, `liyana symbols` and the hover text get a third mode next to `borrows` and `takes`: `changes`.

**Fit.** *Ownership:* `src/ownership.rs` computes already whether a function keeps a parameter. The new mode needs the same walk over the calls. *Effects:* a function without effects is then really pure for everything except time and memory. Proposals 3, 7 and 8 need this to be true. *Contracts:* a clause that calls such a function is `E2002`, as the reference promises.

**Cost:** medium. `src/ownership.rs`, `src/ownership/data.rs`, marks for 6 to 10 functions in `std/map.aic` and `std/set.aic`, `src/typecheck.rs` for `E2002`, the catalog, the documents.

**Risks.** Programs that are valid today become invalid. A text search found 38 functions with a `Map` or `Set` parameter in `std` and the examples. Apart from `insert` and the other functions of these two modules, 2 change it without returning it. It does not see maps inside of structs. Closures need a decision of their own: a closure that changes a captured map must not have the type `Fn() -> Int`. A control effect in the function type, like `panic`, would fit.

**Test that it helps.** The programs above must be errors. Then run all examples and count the changes that were needed. Add two agent tasks in which a helper must not change the map of its caller.

**Depends on:** nothing. It should land close to #495 and #497, because they change the same rules. Swift and languages with "mutable value semantics" have the same rule for the same reason: a reader can think about one function at a time ([S1]).

### 2. No value is lost in silence

**Goals:** 1 and 4. **Step:** 1 to 4.

**What happens today.**

```liyana fragment
fn save(text: String) -> () effects { fs } capabilities { fs } { fs.write_text("out.txt", text); }  // nothing
for n in all { if n != "" { found.push(n); }; };                                                   // warning E6008
```

- `E6008` is a warning. `liyana check` ends with success, and the program gives a wrong result. The help text says exactly what to write (`found = found.push(n);`), but there is no automatic fix.
- An ignored `Result` of a call with effects gets nothing at all, so a full disk is invisible.
- Unused variables and parameters are found only with `--warn-unused`.

**Proposal.**

```text
error[E6008]: the result of 'push' is not used, and the call does nothing else
  help: write `found = found.push(n);`                                   fix: certain
error[E60xx]: this call can fail, and its `Result` is not used
  help: handle it with `?` or `match`. To ignore the error on purpose, write `let _ = fs.write_text(..);`
```

- `let _ = ..` is the one way to say "on purpose". The examples write it already, 184 times together with `let _name = ..`.
- An unused variable is a warning by default. A name that starts with `_` is not reported, as today.

**Fit.** *Ownership:* values with `#[must_end]` keep their stricter rule. *Effects:* the rule looks at the type of the call, not at its effects. *Contracts:* no change.

**Cost:** small. `src/typecheck/unused_results.rs`, `src/diag_fixes.rs`, the catalog, a few examples.

**Risks.** Few programs need a change: a rough text search found 28 ignored results in 570 files of `std` and the examples, and none in two larger programs. Rust has the same rule as a warning ([S2]). Here an error is better, because an agent stops at the first "ok".

**Test that it helps.** Count ignored values in programs that pass `liyana check`: 8 in my 11 programs today, 0 afterwards.

**Depends on:** nothing.

### 3. Contracts are tried without a test, and weak ones show it

**Goals:** 4 and 1. **Step:** 2 to 3.

**What happens today.** A contract is proved, or it waits for a call that breaks it. `liyana check` says "kept as residual runtime obligation" (`E4003`) for most contracts: 19 of 25 in my programs. With `--solver` it was 30 of 62. If no test makes the bad call, nobody hears about it. `liyana testgen` writes tests, but somebody must run it, read them and keep them. `liyana check --solver` finds counterexamples, but it needs `z3`, and it does not know what a call such as `vec.get` does.

**Part (a), small: report what says nothing.**

- a clause that is true for each result, such as `ensures true` or `ensures result >= 0 || result < 0`
- a test without a check, a check of constants (`assert(true)`), and a check of a value with itself (`assert_eq(x, x)`)

**Part (b), medium: try each contract.** `liyana test` calls each function that has a contract, no effects, and parameters for which values can be made. `requires` selects the values, and `ensures` is the judge.

```text
$ liyana test --contracts
share           BROKEN     share(7, 2) = 3 breaks `result * parts == total` (6 == 7)
gcd             100 calls, holds
insertion_sort  100 calls, holds
                gap: for [1] the contract also accepts [0]
charge          NOT TRIED  only 3 of 1000 made-up values fulfill `requires amount >= 1000`
```

The line with "gap" is the new idea. The tool takes the right result, changes it a little, and asks the `ensures` clause again. It does not run the function again, so this is cheap. A gap is information and never an error, because a contract does not have to say everything. It is the fastest way to show an agent what its specification forgot.

**What the trial by hand showed.** I did both steps for 16 functions with a script. It found the 3 functions that are broken on purpose and nothing else. All 16 contracts had a gap. One run takes one to two seconds.

**Fit.** *Effects:* they decide which functions are safe to call. *Ownership:* each call gets fresh values. A function that changes a parameter needs proposal 1, so that the tool can make a copy first. *Contracts:* this is the missing step between "proved" and "breaks in use". A proved clause does not have to be tried.

**Cost:** (a) small: `src/contracts.rs`, `src/attr_test_runner.rs`. (b) medium: `src/property_test_runner.rs`, `src/testgen.rs`, `src/contracts.rs`.

**Risks.** Values that never fulfill `requires` give false comfort, so "not tried" must be a line of its own. The number of lines must stay small: gaps are shown only for functions that changed, or on request.

**Test that it helps.** Take 20 functions with contracts, break each one, and count what is found without a written test. Then give agents the gaps and count how many of the next contracts are complete.

**Depends on:** #528 (contracts with floats). The idea is proven: AutoTest for Eiffel uses `requires` as the filter and `ensures` as the judge ([S3]). Research on specifications measures the same gap as "completeness" ([S4], [S5]).

### 4. The compiler lists the checks that it left to run time

**Goals:** 1 and 3. **Step:** 2 to 4.

**What happens today.** These functions pass `liyana check` without a word: `v[i]`, `a / b`, and a call of `need(n)` where `need` has `requires n > 0`. Each one can stop the program. `total fn` refuses all of them with a good help text, but it is all or nothing. I marked all functions of 5 programs as `total`. 34 errors were calls of functions without the mark, and nearly all of these belong to `std`: `vec.vec_len` and `map.get` have no mark.

**Proposal.** A list of what is not proved, with the condition that is missing:

```text
$ liyana check --show-checks src/search.aic
3 checks stay at run time in 2 functions

  average  30:5   total / count    the divisor can be 0
                  proved by: requires count != 0      or: checked_div
  lookup   12:17  names[at]        known here: at >= 0        missing: at < names.len()
  main     44:9   need(n)          `n > 0` is not known here
```

- It is a list and no warning. An agent decides for each line: prove it, handle it, or accept it.
- `total fn` stays the strict form. Its list is empty.
- The functions of `std` that always return get their `total` mark, so that the strict form is usable.
- `E4003` gets the reason in the same words. With `--solver` a part of the notes has one today.

**Numbers.** In 5 of my programs with 524 lines the list would have 40 lines, so about 8 for 100 lines of code: contracts and invariants 18, arithmetic 11, index and element 10, division 1. An agent can read that.

**Fit.** *Contracts:* a missing condition is a proposal for a `requires` clause. *Effects:* a panic from an index is not in the effects, and this stays so. The list makes it visible without noise in the signatures. *Ownership:* no change.

**Cost:** medium. `src/totality.rs`, `src/contracts/intervals.rs`, `src/codegen/overflow_facts.rs`, `src/main.rs`, and marks in `std`.

**Risks.** A long list in old code. So the default is a count, and `liyana review` shows only new lines.

**Test that it helps.** Give an agent 10 functions with an unproved index or division, with and without the list, and count the panics that hidden tests cause.

**Depends on:** the loop proofs of #490. SPARK, the verifiable part of Ada, has "absence of run-time errors" as a level of its own, between correct data flow and the proof of properties ([S6]).

### 5. `liyana review`: one verdict for a change

**Goals:** 4 and 3. **Step:** all of them, for one change.

**What happens today.** The parts exist: `liyana check`, `liyana test`, `liyana impact`, `liyana coverage`, and `liyana diff --semantic`, which reports a changed contract or signature between two files. An agent must know them all and put the results together. No command compares the *tests* of two versions, and none says "done".

This matters, because agents bend the test instead of the code. In ImpossibleBench a test contradicts the task on purpose, so an honest agent must fail. One model "passed" 76 % of the tasks of one kind ([S7]). DafnyBench counts a solution only when the contracts did not change ([S8]).

**Proposal.**

```text
$ liyana review --base main
check       ok    0 errors
tests       ok    14 passed, 10 of them call changed code
contracts   STOP  merge: `result.len() == a.len() + b.len()` became `result.len() >= 0`
old tests   STOP  `refuses_too_many` is gone
new tests   STOP  `adds_log2` also passes on the old code, so it does not test the change
effects     note  load_rates now has `net`
variants    note  the new variant `Refunded` falls into `_` in 3 places: ship.aic:12, bill.aic:40, bill.aic:77
run time    note  2 new checks are not proved (`--show-checks`)

NOT DONE: 3 points
```

- The exit code is 0 only for "done". `--json` gives the same data.
- A person can accept a changed contract with `--accept contract:merge`. The verdict then says "done, 1 accepted change", so it stays visible.
- *New tests must fail on the old code.* The benchmark SWE-bench uses this rule to select its tests ([S9]).
- *Variants* closes the gap of `_` without a new rule for programs.

**Fit.** *Effects:* a new effect of an old function is worth a line in each review. *Contracts:* the base version is the locked specification. Nothing is copied into a second file. *Ownership:* a parameter that changes from `borrows` to `takes` or `changes` is an API change.

**Cost:** medium. `src/semantic_diff.rs` (tests, variants, whole projects), `src/main.rs`, reading a base from git or from `liyana checkpoint`. No change of the type checker.

**Risks.** It must use the other commands and not copy them. It takes as long as the tests, so #541 comes first.

**Test that it helps.** Write 10 bad changes (weaker contract, removed test, `assert(true)`, hidden error, forgotten variant) and 10 good ones. All bad ones must stop, and all good ones must pass.

**Depends on:** #541, and part (a) of proposal 3.

### 6. A wrong name or a foreign form gets the right answer

**Goals:** 1 and 3. **Step:** fewer rounds, and no wrong fixes.

**What happens today.** An unknown name gets the word with the most similar letters, and `liyana diag apply-fixes` writes it into the file:

| Written | Fix that is applied today | Right |
|---|---|---|
| `assert(..)` without the import | `insert(..)` | `import std.testing;` |
| `min(count, 5)` without the import | `main(count, 5)` | `import std.math;` |
| `fs.read_file(p)` | `fs.temp_file(p)` | `fs.read_text(p)` |
| `P { a }` as a value | `P; { a }` | `P { a: a }` |
| `if n === 1` | `if n ==0= 1` | `if n == 1` |

Of 17 wrong names in a known module, 2 got the right suggestion. `map.has`, `vec.len`, `json.dumps` and `string.length` got none. Of about 50 forms from Rust, Python, TypeScript and Go, about 30 got no useful help: `for (i, x) in ..`, `..base`, `&mut T` as a type, `x = 1` in a `match` arm, `and`, `not`, `===`, `a ? b : c`.

**Proposal.**

```text
error[E1218]: unknown function 'assert'
  help: `assert` is in `std.testing`, which is not imported
  fix (certain): add `import std.testing;`

error[E1218]: `map` has no function 'has'
  help: contains_key(m: Map[K, V], key: K) -> Bool
  fix (guess): `map.contains_key`
```

1. The compiler looks into all of `std` before it compares letters. When the name exists there, the answer is the import.
2. For a known module it lists the nearest functions with their signatures, three at most.
3. A table has the usual names of other languages (`len`, `has`, `put`, `println`, `dumps`). A test checks that each target exists.
4. A second table has the foreign forms, each with the Liyana form.
5. Each fix has a field `confidence`: `certain` or `guess`. `apply-fixes` applies only `certain`. A similar spelling is always a `guess`.

**Fit.** It adds nothing to the language. The foreign forms stay errors.

**Cost:** small. `src/typecheck.rs`, `src/parser.rs`, `src/diag_fixes.rs` (today one list of codes decides, and `E1218` is on it), `docs/diagnostics.schema.json`.

**Risks.** Old tables. The test of point 3 prevents it.

**Test that it helps.** The probes of this study become a test: at least 90 % of the names and forms get the right answer, and no automatic fix changes one error into another.

**Depends on:** #544 and #545 (parts of the same problem) and #535. Rust marks its fixes in the same way ([S10]).

### 7. Error paths are tried

**Goals:** 4 and 1. **Step:** 1 to 3.

**What happens today.** An error path runs only when a test causes the error, and most errors of files and networks are hard to cause. See [the numbers](#errors-that-nobody-sees): 19 of 19 failures ended without a message.

**Proposal.** The effects tell the test runner which calls can fail. So it can make them fail, one after the other:

```text
$ liyana test --faults
backup_keeps_the_old_file   6 calls can fail
  fs.write_text  backup.aic:31   ok        the test saw Err(Io)
  fs.delete      backup.aic:47   UNSEEN    the result is the same as without the failure
  fs.rename      backup.aic:52   PANIC     index out of range at backup.aic:60
```

"Unseen" is no error, because some failures may be ignored. With proposal 2 the code then says `let _ =`, and the line is not shown.

**Fit.** *Effects:* this works only because each such call has an effect and returns a `Result`. *Ownership:* after each run no handle may be open. The tools for this exist. *Contracts:* they are checked in the failed runs too, and that is where they are weak.

**Cost:** medium. A counter in the runtime functions of `fs`, `net`, `proc` and `time`, and `src/attr_test_runner.rs`.

**Risks.** Many runs. A limit for each test, and only changed functions in `liyana review`.

**Test that it helps.** The 19 failures of this study must be reported. Then count hidden errors in agent programs with and without the command.

**Depends on:** #497. Today `liyana test` refuses real files, so there is little to try. SQLite tests its error paths in this way: the first call fails, then the second, and so on ([S11]).

### 8. Ask instead of guess

**Goals:** 2 and 1. **Step:** fewer wrong assumptions.

**(a) `liyana eval`, small.** Documents do not answer each question. The comments in `std` do not answer these three, and one agent stopped at the first one:

```text
$ liyana eval 'string.parse_int(" +5")'      $ liyana eval 'vec.remove_at([1, 2, 3], 7)'
$ liyana eval 'string.split("a,,b", ",")'
```

Today an agent writes a program with 5 imports and waits about 2 seconds. `liyana repl` says `unsupported expression in repl: function call`. The answers can surprise: `remove_at` with a wrong index returns the vector without a change. `liyana eval` runs one expression and prints its value. It accepts only expressions without effects, so it is always safe to call.

**(b) Compact signatures, small.** `liyana symbols` shows only the project, as much text as the source itself: 30 KB for a program of 32 KB. `liyana query` finds nothing in `std`. The sources of `std` have 909 KB, and all their signatures 86 KB. One module needs 1 to 13 KB.

```text
$ liyana symbols std.map --brief
struct Map[K, V]                                                  one owner
fn insert[K, V](m: Map[K, V], key: K, value: V) -> Map[K, V]      changes m
fn contains_key[K, V](m: Map[K, V], key: K) -> Bool
```

Internal and deprecated functions are left out. `--budget 2000` cuts the text and says what is missing.

**(c) One page for a new agent, small.** The page has the rules that differ from other languages, 8 KB at most, with tested examples. `liyana explain guide` prints it, so it is there without the repository. The documents for agents and the reference have 886 KB today, too much to read for one task.

**Fit.** (a) needs true signatures, so proposal 1 comes first. (b) shows effects, contracts and the modes of parameters.

**Cost:** small each. `src/symbol_query.rs`, `src/docgen.rs`, `src/main.rs`, one document.

**Risks.** A gap in the page costs a round: my page did not mention `let mut`, and one agent got 11 errors. So the page needs its own test with agents. The [memory recipe](../agent-recipes/memory-ownership.md) has such a test: 26 of 27 agents wrote no version that did not compile.

**Test that it helps.** The six runs above are the start: 40 to 50 % less to read. Add tasks that need `std` to `benchmarks/agent-tasks`.

**Depends on:** #534 (real comments in `std`) for the best result.

### 9. All errors in one round, one message for one cause

**Goal:** 3. **Step:** fewer rounds.

**What happens today.** One syntax error hides all type errors of the file. This cost 5 of my 11 programs at least one round. One cause gives many messages: a missing import 17, a missing `#[derive(..)]` 9.

**Proposal.** The parser skips only the broken function and keeps its signature. The other functions are type checked. An error that depends on the broken function is not reported. Equal errors become one:

```text
error[E1218]: unknown function 'assert' (17 places: 41, 42, 47, .. 118)
```

**Fit.** No change of the language.

**Cost:** medium. `src/parser.rs`, `src/driver.rs`, `src/typecheck.rs` (a type for "unknown because of another error"), `src/diagnostics.rs`.

**Risks.** Wrong follow-up errors are worse than a second round. When in doubt, the compiler stays silent.

**Test that it helps.** Put one syntax error into files with known type errors. The type errors must all be there, and no new ones.

**Depends on:** #544 for the case of tests.

### 10. A failure shows its values

**Goals:** 3 and 4. **Step:** a faster way from failure to cause.

**What happens today.** `contract_violation{kind:ensures,owner:share}: ensures failed in share`, and then seven lines of addresses. The values are missing. In my ledger program this cost two more runs.

**Proposal.**

```text
contract broken in share at 4:68: ensures result * parts == total
  total = 7, parts = 2, result = 3         left side 6, right side 7
  called at 7:50
```

A failed property test has its values today. New is `liyana testgen --from-replay <id>`: it writes the case as a `#[test]`, so it stays in the project. Kani does this for its counterexamples ([S12]).

**Fit.** *Effects:* the runtime prints only numbers, `Bool`, `Char`, short texts and lengths. It never calls a `debug` method of the program. *Ownership:* values are read before they move, and only when the clause uses them.

**Cost:** small to medium. `src/contracts.rs`, code generation of contract checks, the runtime.

**Risks.** A text can be a password. So values are shown in `liyana test` and in debug builds, and not in release builds.

**Test that it helps.** Give an agent 10 failing contracts with and without values, and count its runs until the fix.

**Depends on:** nothing.

### 11. `liyana mutate`

**Goal:** 4. **Step:** shows gaps in tests.

**What happens today.** `liyana coverage` says which functions the tests call. It does not say whether a test would notice a mistake. In the calculator all lines around `log2` ran, and the wrong result stayed.

**Proposal.** `liyana mutate --for lookup` or `--base main` changes one operator, constant or condition at a time and runs the tests that call the function:

```text
cache.aic:41:21   `clock + 1` -> `clock - 1`   nothing notices it
8 changes: 2 refused by the compiler, 4 found by tests, 1 by a contract, 1 not found
```

**Fit.** It finds gaps in tests, and proposal 3 finds gaps in contracts. *Effects:* only functions that `liyana test` can run without real files or networks.

**Cost:** medium. A new module on top of `src/patch_protocol.rs` and the test runners.

**Risks.** Of my 9 unnoticed changes, 4 did not change what the program does. So the result is a hint, and at most 20 changes run. A change took 0.3 to 8 seconds.

**Test that it helps.** Repeat the 63 changes of this study. The 5 real gaps must be in the list.

**Depends on:** #541.

### 12. `todo`: an open part that the compiler knows

**Goals:** 1 and 4. **Step:** keeps unfinished code visible.

**What happens today.** `liyana check --show-holes` shows a missing *type* (`let b: _ = ..`). For a missing *expression*, `_` is `E1041`, and `panic("todo")` needs `effects { panic }` in each caller.

**Proposal.** `todo("read the header")` fits each type. `liyana check` prints a warning with the expected type and the names in scope that fit. `liyana test` runs, and the open part panics when it is reached. `liyana build --release` and `liyana review` refuse the program.

**Fit.** *Effects:* it needs no `panic` effect, because the program is not finished. *Contracts:* a function with an open part has no proofs. *Ownership:* the open part uses nothing.

**Cost:** medium. Parser, type checker, code generation.

**Risks.** An agent can leave it behind and call the work done. So it makes sense only together with `liyana review`.

**Evidence.** Weak. None of the six agents and none of my programs needed it: agents write whole functions. Research supports typed holes for a model that works inside of an editor ([S13]), and Gleam has `todo` ([S14]).

**Depends on:** proposal 5.

## Ranking

| Rank | Proposal | Goals | Cost | When | Why |
|---|---|---|---|---|---|
| 1 | [A function says what it changes](#1-a-function-says-what-it-changes) | 1, 2, 4 | medium | **before the first release** | closes a hole in the core, and changes valid programs |
| 2 | [No value is lost in silence](#2-no-value-is-lost-in-silence) | 1, 4 | small | **before the first release** | most frequent mistake, and changes valid programs |
| 3a | [Contracts and tests that say nothing are reported](#3-contracts-are-tried-without-a-test-and-weak-ones-show-it) | 4 | small | **before the first release** | today they get praise |
| 6 | [The right answer for a wrong name](#6-a-wrong-name-or-a-foreign-form-gets-the-right-answer) | 1, 3 | small | **before the first release** | automatic fixes write wrong code today |
| 3b | [Contracts are tried without a test](#3-contracts-are-tried-without-a-test-and-weak-ones-show-it) | 4, 1 | medium | first after it | best effect for correct results at run time |
| 4 | [List of the checks at run time](#4-the-compiler-lists-the-checks-that-it-left-to-run-time) | 1, 3 | medium | after | the facts exist, and `std` needs marks |
| 5 | [`liyana review`](#5-liyana-review-one-verdict-for-a-change) | 4, 3 | medium | after | grows with 3, 4 and 7 |
| 8 | [Ask instead of guess](#8-ask-instead-of-guess) | 2, 1 | small | after, the page (c) can come earlier | saves reading, not mistakes |
| 7 | [Error paths are tried](#7-error-paths-are-tried) | 4, 1 | medium | after #497 | nothing else finds hidden errors |
| 9 | [All errors in one round](#9-all-errors-in-one-round-one-message-for-one-cause) | 3 | medium | after | saves rounds |
| 10 | [A failure shows its values](#10-a-failure-shows-its-values) | 3, 4 | small to medium | after | saves runs |
| 11 | [`liyana mutate`](#11-liyana-mutate) | 4 | medium | after #541 | useful, but slow until then |
| 12 | [`todo`](#12-todo-an-open-part-that-the-compiler-knows) | 1, 4 | medium | wait for evidence | nobody needed it in the trials |

These ideas are sound, but they are not worth a place in the plan yet:

| Idea | What I found | When to look again |
|---|---|---|
| Keep the result of a test without effects until its code changes | 176 of 247 tests have no effects except `panic`, so their result depends only on the code. Unison does this ([S15]). | after #541, if tests are still slow |
| Run tests with tasks in many controlled orders | The race above passed 35 of 37 runs. The effect `concurrency` marks the tests that need it. Shuttle does this for Rust ([S16]). Large. | when programs with tasks are common |
| Warning when two arguments stand crosswise to the parameter names, as in `transfer(to, from)` | No false alarm in 2,118 calls, but also no hit. Google found 2,305 such mistakes in its code ([S17]). Small. Named arguments exist and are the fix. | with the next work on calls |
| `liyana diff --behavior`: call the old and the new version of a function with the same values | It would show the `log2` mistake. Large, because two versions must be in one program. | after proposal 3b, which makes the values |
| Report code that cannot be right: `x == x`, `v[-1]`, `a / 0`, equal branches, code after `return` | The compiler reports none of them, and `a / 0` or `v[-1]` stops the program. None was in my 11 programs. Small. | when a program shows one |
| Note for a new function that is equal to an existing one | A larger program has 14 groups of equal functions among 914, some with different names. | as a line in `liyana review` |

## Rejected ideas

**They would confuse, or make a second way for the same thing**

| Idea | Reason |
|---|---|
| Units of measure | Newtypes do this today. A swap of two newtypes was an error in my probe. |
| Accept foreign forms: `for (i, x) in`, `Point { x, y }`, `..base`, `and`, `===` | Each one is a second way. The right hint costs one round once ([proposal 6](#6-a-wrong-name-or-a-foreign-form-gets-the-right-answer)). For `..base` the form is `let mut next = old; next.status = Paid;`. |
| Examples in the signature (`example half(4) == 2`) | This is `#[test]` in another place. |
| Laws for traits, such as "`decode` undoes `encode`" | This is `#[property]`. |
| A clause for errors (`fails NotFound when ..`) | `ensures match result { .. }` says it today. |
| The specification in a file of its own, or in a lock file | Two places for one truth drift apart. `liyana review` compares with the base version. |
| Comments with an intent (`@intent "keeps the order"`), or links to requirement numbers | The compiler cannot check them. An old comment is worse than none. |
| Forbid `_` for the own enums of a program | 53 of 74 matches in a larger program would be errors, and most are right. `liyana review` names the places when a variant is new. |

**They exist, or bring too little**

| Idea | Reason |
|---|---|
| A check that stays running | `liyana check` took 0.1 to 0.7 seconds, also for 4,500 lines. `liyana daemon` exists. |
| A new numbered form for errors | Codes, places, edits and JSON exist. Only the confidence of a fix is missing. |
| Tests for the examples in documents | They exist for Markdown. The comments in `std` are #534. |
| A trace of a run that can be searched | Large, much text, and no trial needed it. The values of [proposal 10](#10-a-failure-shows-its-values) answer the same question. |
| Record all effects of a run and play them again | Large. `liyana test --replay` repeats seeds and times today. Look again after #497. |
| An MCP server | Each agent can call a command line, and the answers have JSON. Tool descriptions cost context in each session. |

**They work against the core**

| Idea | Reason |
|---|---|
| An interpreter for fast tests | Two implementations of one language can disagree, and correct results come first. |
| Apply fixes inside of `liyana check` | A check must not change files. |
| A language model in the compiler | Its answers are not the same each time. The compiler is deterministic. |
| A grammar that forces a model to write only valid programs | Research shows fewer than half of the compile errors ([S18]), but it needs control over the model. Most agents have none. `liyana grammar` exists for those that do. |
| Shorter syntax to save tokens | Reading costs more than writing, and clear code is easier to check. |

## Decisions for the user

Decided on 2026-12-25: question 3 as recommended. The accepted proposals also answer questions 1, 2 and 5 as recommended. Questions 4, 6 and 7 are open.

1. **Must a function say that it changes a `Map` or `Set` of its caller?** I recommend yes, with `RefMut`, before the first release. It changes the language, so the decision is yours.
2. **Is an ignored `Result` an error or a warning?** I recommend an error, with `let _ =` as the only way to ignore it.
3. **Which proposals come before the first release?** I recommend 1, 2, 3a and 6. They add about one medium and three small pieces of work to #476.
4. **What is the locked specification in `liyana review`?** I recommend the base version in git, or a checkpoint. A changed contract stops the review until a person accepts it. I do not recommend a lock file.
5. **Do foreign forms stay errors?** I recommend yes, with exact hints.
6. **Is one page of 8 KB the official start for agents?** I recommend yes, with a test by agents before each release.
7. **Do messages of release builds show values?** I recommend no, because a value can be a secret.

## Method, limits and sources

**Method.** I read the documents, the open issues and two larger Liyana programs, and worked on copies. I did not build or change the compiler. Counts of source text come from scripts that read text, so they are close and not exact. Measure proposals with `benchmarks/agent-tasks`: it gives tasks to agents and judges the answers. It needs tasks for `std`, errors and changes of existing code.

**Limits.** Six agents are few. Two agents with the same task and the same help had 2 rounds and 0 rounds with errors, so a comparison needs at least five runs for each side. My own programs are from one author who had read the documents. The faults of proposal 7 were tried in examples, which are simpler than real programs.

**Sources**

- [S1]: D. Racordon and others, "Mutable value semantics"
- [S2]: Rust, the attribute `must_use`
- [S3]: B. Meyer and others, "Programs That Test Themselves" (AutoTest)
- [S4]: MutDafny, a changed program that still verifies shows a weak specification
- [S5]: S. Lahiri, evaluation of specifications by the share of wrong results that they refuse
- [S6]: SPARK User's Guide, "Applying SPARK in Practice"
- [S7]: ImpossibleBench
- [S8]: DafnyBench
- [S9]: SWE-bench Verified, tests that fail before the change and pass after it
- [S10]: Rust, `Applicability` of suggestions
- [S11]: How SQLite is tested
- [S12]: Kani, concrete playback
- [S13]: A. Blinn and others, typed holes and language models
- [S14]: Gleam, `todo`
- [S15]: Unison, cached test results
- [S16]: Shuttle, tests of concurrent Rust programs
- [S17]: A. Rice and others, "Detecting argument selection defects"
- [S18]: Type-constrained code generation, PLDI 2025

[S1]: https://research.google/pubs/mutable-value-semantics/
[S2]: https://doc.rust-lang.org/std/attribute.must_use.html
[S3]: https://www.academia.edu/16738341/Programs_That_Test_Themselves
[S4]: https://arxiv.org/abs/2511.15403
[S5]: https://arxiv.org/abs/2406.09757
[S6]: https://docs.adacore.com/spark2014-docs/html/ug/en/usage_scenarios.html
[S7]: https://arxiv.org/abs/2510.20270
[S8]: https://arxiv.org/abs/2406.08467
[S9]: https://openai.com/index/introducing-swe-bench-verified/
[S10]: https://doc.rust-lang.org/stable/nightly-rustc/rustc_errors/enum.Applicability.html
[S11]: https://www.sqlite.org/testing.html
[S12]: https://model-checking.github.io/kani-verifier-blog/2022/09/22/internship-projects-2022-concrete-playback.html
[S13]: https://arxiv.org/abs/2409.00921
[S14]: https://tour.gleam.run/advanced-features/todo/
[S15]: https://www.unison-lang.org/docs/usage-topics/testing/
[S16]: https://github.com/awslabs/shuttle
[S17]: https://www.cl.cam.ac.uk/~acr31/pubs/rice-defects.pdf
[S18]: https://arxiv.org/abs/2504.09246
