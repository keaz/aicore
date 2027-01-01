# Which Improvements Can The Compiler Make: Study And Proposal

*For the maintainer of Liyana.*

Status: proposal of 2026-12-26. Nothing here is implemented, unless it says "today". No issue exists for these ideas yet. The user decides about them. The measurements ran with the compiler of commit `48a89e36`, and the trials with changed copies of the compiler of `baa30326`. Numbers such as `#565` are issues of this repository.

Each statement comes from a program that I ran, unless it has the mark *(read)* or *(estimate)*. Speed is given in counted instructions, because other work ran on the machine. Each number is the best of three runs. The issues #575 to #585 about the cost of memory came after the first version. [A section of its own](#the-issues-about-cost-575-to-585) says what my evidence means for them.

- [Conclusion](#conclusion)
- [Part 1: Mistakes that the compiler can find](#part-1-mistakes-that-the-compiler-can-find)
- [Part 2: Speed and memory of built programs](#part-2-speed-and-memory-of-built-programs)
- [The issues about cost, #575 to #585](#the-issues-about-cost-575-to-585)
- [Part 3: Ideas that need the facts of this language](#part-3-ideas-that-need-the-facts-of-this-language)
- [Ideas that I checked and do not recommend now](#ideas-that-i-checked-and-do-not-recommend-now)
- [Ranking](#ranking)
- [Decisions that change](#decisions-that-change)
- [Drafts for issues](#drafts-for-issues)
- [Method and limits](#method-and-limits)

## Conclusion

**The most useful next step is not a faster program. It is a compiler that runs the code it checks.** A function without effects depends only on its arguments. So the compiler can call it while it checks, with values that it makes up. Few languages can do this safely, because few know which functions have no effects.

The part that is needed exists already. The solver has an evaluator that confirms its counterexamples. In a trial I used it for more:

1. **It finds panics and broken contracts that `liyana check` does not mention.** It found all 9 of my small programs that always panic. In 176 functions of the examples it reported one, and that one is broken on purpose.
2. **It compares two versions of a function.** I changed one operator in 402 places of working functions. `liyana check` accepted 357 of these changes. The comparison showed a different result for 287 of them, with the arguments that show it. For an agent that changes code, this is the answer to "did I break something?".
3. **Its answers were right.** For 2,295 calls of 193 functions, the built program gave the same result each time.

For speed, two causes of slow programs are not in any issue yet: a list such as `[a, b, c]` asks for memory twice and calls C for each value, and `text = text + part` copies the whole text each time. Both have a simple way out.

I recommend this order after the first release:

| Step | What | Size |
|---|---|---|
| 1 | `liyana check` runs functions without effects, and tries contracts | M |
| 2 | `liyana diff --behavior` compares two versions of the code | M |
| 3 | One request of memory for a list, and appending to a text in place | S and M |
| 4 | The lock file shows the effects of each package | S |

**One decision should come before the first release:** what `1 << 70` means. Today it has two results. See [the defect](#a-defect-shifts-that-are-too-far).

## Part 1: Mistakes that the compiler can find

### What happens today

I used 25 programs of one or two lines. Each has one typical mistake. Two of them were not valid tests, so 23 count.

| Result of `liyana check` | Programs |
|---|---|
| An error that names the mistake | 1 (an argument that breaks `requires`) |
| A warning about an unused variable that leads to the mistake | 3 |
| Nothing about the mistake | 19 |

Of the 19 programs, 9 always panic. Examples:

```text
let z = 0; 10 / z                              silent, panics
let v = [1, 2, 3]; v[5]                        silent, panics
while i <= v.len() { s = s + v[i]; i = i + 1 } silent, panics
let i = 0; while i < 10 { s = s + 1; }         silent, never ends
fn f(n: Int) -> Int { f(n) + 1 }               silent, uses up the stack
```

Some things are good already. A result that nobody uses is an error (`E6008`). An overflow of two constants is an error (`E1320`).

### Four ways to find more

I built each way into a copy of the compiler. Then I ran it on code that works, because a report there is a false alarm. The code was 444 example files, seven packages, a calculator, the self-host compiler and `std`.

| Way | Finds of my 19 | Reports in working code | Usable as |
|---|---|---|---|
| **A. Run code that needs no arguments** | 9 | 1 in 176 functions, broken on purpose | error |
| **B. Proof that an operation always fails**, with the engine of `total` | 5, all also found by A | 3, all in examples that show a panic | error |
| **C. Rules for code that makes no sense** | 5 others | see below | warning |
| **D. Call functions with made-up values** | | | |
| – all values fail | | 0 | error |
| – some values fail | | 181 | only on request |

A and C together find 14 of the 19. The other 5 are a shift that is too far, a comparison of floats, a condition that is always true, two crossed arguments, and a loop over a list that the body changes. The last one is no mistake: the loop uses the old list.

**The rules of way C** gave these reports in working code:

| Rule | Reports | False alarms |
|---|---|---|
| `x == x` | 9 | 7 test a float for "not a number". Without floats: none. The other 2 are examples that compare equal texts. |
| Both branches are equal | 3, all in the self-host compiler | none in the two that I read completely |
| A loop whose condition never changes | 1 | 1: `while stop {}` with `stop` false |
| Code after `return` | 1 | none, an example shows it |
| A value that is replaced before it is read | 0 | none |
| A function that always calls itself | 0 | none |

**Way D needs care.** In 181 functions some made-up values fail. Most of them fail only with the largest number of a type. The rest is often a function that is right but does not say what it needs, such as `percent(part, whole)` with `whole` 0. As a warning this would be noise. As a list on request it is useful, and it is what [proposal 4](agent-features-proposal.md#4-the-compiler-lists-the-checks-that-it-left-to-run-time) wants.

A proof that an operation fails "on one path" is not usable. One of its two reports, in the package `args`, was wrong: the path cannot happen.

### What it costs

For an example file, the proofs of way B need 2.5 ms and the calls of way D need 0.8 ms on average. For the calculator it is 249 ms and 64 ms. The copy of the compiler was built with less optimization, so the real numbers are lower. For the self-host compiler with 1,883 functions, the proofs need 20 s. So way B needs a limit of time for each function. Ways A and D have a limit of steps.

### A defect: shifts that are too far

`1 << 70` prints 19 as a constant expression and 64 through a function `up(n) = 1 << n`. The [reference](../reference/integer-arithmetic.md) says that such a shift is not defined. A language that checks each index should not have an operation without a rule. I recommend a panic, as for an overflow, and an error when the compiler knows the number. This changes what programs mean, so it should come before the first release. It is number 160 in the defect list of the project.

## Part 2: Speed and memory of built programs

The numbers are billions of instructions.

| Program | Today | With the change | Covered by |
|---|---|---|---|
| Sum of a list, `v[i]` | 11.55 | 0.34 | #565 |
| Largest value of a list | 11.76 | 0.45 | #565 |
| Binary search | 4.13 | 0.89 | #565 |
| Neighbors in a grid | 23.07 | 3.24 | #565 |
| A list of three values in a function, 20 million calls | 27.43 | 9.58 with one request, 0.05 on the stack | **new** |
| A text of 200,000 parts, `text = text + part` | 4.09 | 0.07 | **new** |
| A JSON page of 5,000 rows, built 20 times | 5.06 | 0.60 | **new** |

### A list asks for memory once

**Today.** The compiler turns `[a, b, c]` into a list with one value and two calls of `push`. The first block has room for one value, so the list needs a second one. One call of the small function needs 1,370 instructions.

**Proposal.** The compiler knows the length. It asks for one block of the right size and writes the values. This needs 2.9 times fewer instructions. Size S.

**Later.** When a list does not leave its function, it can be on the stack. In the trial LLVM then removed the list completely. #585 covers this under the name "escape analysis", so I do not propose it again. The gain in real programs is not known.

### Appending to a text in place

**Today.** `text = text + part` makes a new text, copies both parts and releases the old one. The cost grows with the square of the length: for twice the length, the program needs 3.6 to 3.8 times the instructions.

**Proposal.** When the old text has only one owner and gets the new value, the runtime appends in place, as `push` does for lists. The code does not change. In the trial, the JSON program needed 0.02 s instead of 0.39 s, and less memory. Today it asks for 1.2 million blocks with 21.6 GB in total, to make 4.4 MB of text. Size M. #571 names the speed of texts, but not this cause.

**How often.** I found fewer than 40 such lines in `std`, the packages and the examples. The documents teach a list with `string.join`, which is fast. An agent that knows other languages writes the slow form.

**Risks.** A text with a second owner must not change. The text needs room to grow, so a finished text can hold more memory than today.

### Smaller values

One list with 4 million values needs this memory at its peak:

| Type of the value | MB |
|---|---|
| `Bool`, `UInt8` | 9 |
| `Int` | 64 |
| An enum with three names and no data | 64 |
| `Option[Int]` | 127 |
| A struct of a `Bool`, this enum and an `Int` | 189 |

An enum without data needs 8 bytes, and one byte is enough. #568 makes an enum as large as its largest variant plus at most 8 bytes. I propose one more line for its acceptance criteria: the number of the variant takes one byte when there are at most 256 variants.

### What proofs can save

This result surprised me. The compiler could use the proofs of `total` to remove checks in all functions. **With #565 in place, the gain is small.** LLVM removes most index checks itself, or they cost almost nothing. Only the grid became faster, by 28 %. Without any overflow check, two programs full of arithmetic need 20 % and 22 % fewer instructions. That is the upper limit, because not each check can be proved:

| Operation | Proved in the examples | Proved in packages, calculator and self-host compiler |
|---|---|---|
| Overflow | 232 of 1,226 | 575 of 810 |
| Index | 26 of 116 | 21 of 83 |
| Division by zero | 70 of 76 | 3 of 3 |

So this idea should wait until #564 can measure real programs.

## The issues about cost, #575 to #585

These issues cover contracts for the cost of memory (`no_alloc`, `no_copy`, `no_rc`, `allocation_limit`), a report about ownership, a comparison of two versions, counters, and MEM-T12. I do not propose any of that again. I made more trials for them. **They support the goal, and they suggest a smaller start and another order.**

### The case is real

Two programs differ in one line: the second one reads a list after the call that updates it. Both print the same.

| | Read before | Read after |
|---|---|---|
| Instructions | 0.028 billion | 0.665 billion |
| Requests of memory | 14 | 20,014 |
| Bytes requested | 0.5 MB | 5,243 MB |

`--report-shares` finds the place. `liyana diff --semantic` reports no change when a parameter goes from "borrow" to "take".

### What the evidence says about each issue

| Issue | Evidence | Suggestion |
|---|---|---|
| #576, #577 | A simple search through the LLVM text answers "can this function reach a request of memory?". It follows the calls into the C runtime. The compiler has such a search for #562 (`src/codegen/reach.rs`). | **Shrink.** Start with this search over the generated functions, and add the exact places later. Then the answer cannot differ from the code. |
| #579 | See [the table below](#three-attributes-or-one). | **Shrink:** `no_alloc` first. **Decide first** what a panic means. |
| #580, #582 | Working code has many shares: 979 inside of loops in ten projects, 914 of them in the self-host compiler. 496 of the 979 are texts, which are never copied for a change today. | **Change the rule.** "A new share in a loop" would warn too often. Warn when a share can lead to a copy, or when a counter grows. |
| #581 | `AIC_LEAK_STATS=1` with `--check-leaks` prints the number of requests already. I added counters for requests, bytes and shares to the C runtime with about ten lines. They gave the same numbers in each run, and cost at most 1.5 % more instructions. | **Move to the front, in two steps.** The totals are small work. The place of each event can follow. |
| #583 | No measurement. The size of a text or list is mostly known only at run time. | Keep it last. |
| #585 | A list on the stack: 0.05 instead of 9.58 billion instructions. For the reuse of `Box` blocks I have no evidence. | The list comes first among its candidates. |

### Three attributes or one

I asked for each function in the examples and packages what it can reach. This covers 215 functions in examples of the folders `core` and `verify`, and 46 in the calculator and four packages.

| The function can reach | Examples | Calculator and packages |
|---|---|---|
| A panic | 168 | 27 |
| A request of memory, with the text of the panic | 168 | 27 |
| A request of memory, without panics | 101 | 16 |
| A request, a share or a release, without panics | 102 | 16 |

This shows three things:

- **A panic asks for memory.** If `no_alloc` counts this, each function with `v[i]` or `a + b` breaks it, unless a proof removes the check. Only 66 of 261 functions could have the attribute, instead of 144. I recommend that `no_alloc` does not count the way into a panic, and that the documents say so.
- **`no_alloc` and `no_rc` give nearly the same answer.** Of the 144 functions without a request, 143 also have no share and no release. So `no_rc` can wait until a program needs it. I did not measure `no_copy`.
- **A release can ask for memory too.** The runtime keeps a list of work for values inside of values, and this list can grow. In 13 functions of the examples this is the only request. Either `no_alloc` names this exception, or the list gets a fixed size.

### The order that I suggest

1. The totals of #581, and the growth check of [idea 7](#7-a-program-that-grows-too-fast).
2. #576 and #577 as a search over the generated functions, and `no_alloc` from #579.
3. #578 and #580.
4. #582, after texts append in place. That change makes a share of a text matter, so older numbers do not fit any more.
5. #585, #583 and the other attributes.

`liyana diff --ownership` (#580) and [`liyana diff --behavior`](#2-did-this-change-alter-the-behavior) belong together. The first one says that a change costs more, and the second one says that it gives the same results. An agent that makes code faster needs both answers.

## Part 3: Ideas that need the facts of this language

### 1. The compiler runs the code that it checks

**Facts that it needs:** effects, contracts. **Covered:** partly, by proposal 3b. **Size:** M.

**Today.** This function forgets the first value:

```liyana error=E4027
import std.vec;

fn reversed(v: Vec[Int]) -> Vec[Int] ensures result.len() == v.len() {
    let mut out: Vec[Int] = [];
    let mut i = v.len() - 1;
    while i > 0 {
        out = vec.push(out, v[i]);
        i = i - 1;
    };
    out
}

fn main() -> Int {
    reversed([1, 2, 3]).len()
}
```

`liyana check` says that the contract waits for run time (`E4003`). `liyana check --solver` says that it does not know what `vec.new_vec()` does. In the trial, 5 of 6 made-up lists broke the contract, and the shortest one is `[1]`.

**Proposal.** `liyana check` does three things for functions without effects:

1. It runs code that needs no arguments. A panic there is an error.
2. It calls each function that has a contract with made-up values. A broken `ensures` is an error, with the values.
3. It calls the other functions too. When each call panics, this is an error. When some panic, it says nothing, unless somebody asks.

**Gain.** Proposal 3b wanted this for `liyana test`. In `liyana check` the answer comes earlier, without a build, and the solver is not needed. **Risks.** It knows only a part of the language. It could run 596 of 1,677 functions in the examples, and 80 of 301 in the packages and the calculator. Most others have effects or type parameters. When it does not know something, it must stay silent.

### 2. Did this change alter the behavior?

**Facts that it needs:** effects, contracts, the solver. **Covered:** a later idea of the older proposal. **Size:** M.

**Today.** `liyana diff --semantic` compares signatures and contracts. For a changed body it answers `"changes": []`, also when the results are different.

**Proposal.** `liyana diff --behavior old new` answers in three steps for each function whose body changed:

1. It calls both versions with the same values and shows the shortest arguments with two different results.
2. When it finds none, it asks the solver for a proof that both are equal.
3. When there is no proof, it says "no difference in 300 calls", and not "equal".

**Evidence for step 1.** I changed one operator in 402 places of functions that work.

| Result | Changes |
|---|---|
| `liyana check` refused the program | 45 |
| Accepted, and the comparison showed a different result | 287 |
| Accepted, and all results were equal | 60 |
| Accepted, and nothing could be compared | 10 |

Without the old version, trying functions finds only panics. In a second set of 302 changes, that was 34 of the 264 accepted ones. So the old version is what makes the difference: 80 % instead of 13 %. Some of the 60 changes are truly equal, such as `>` and `>=` in a function for the largest value. All 402 comparisons together took 26 s.

**Evidence for step 2.** The solver can do it today, when somebody writes the old function into a contract. For two versions of `clamp`, it proved the good one. For the bad one it answered:

```text
'clamp_bad' can return a value that breaks `result == clamp_old(n, low, high)`: `-2` for `n = 0`, `low = -1` and `high = -1`
```

**Gain.** An agent can make a function faster or simpler and get an answer at once. This is the strongest part of [`liyana review`](agent-features-proposal.md#5-liyana-review-one-verdict-for-a-change). `aic mutate` can use the same part. **Risks.** A wanted change is a difference too, so the output is a list and not an error. In one test the old version was a loop of 1,000 rounds, and the limit of 5,000 steps ended it before the difference showed. The limit must be larger when a person waits for the answer.

### 3. The compiler proposes the missing `requires`

**Facts that it needs:** the values of idea 1. **Covered:** new, it repairs an existing command. **Size:** S, after idea 1.

**Today.** `liyana suggest-contracts` repeats the body: for `part * 100 / whole` it proposes `ensures result == part * 100 / whole`. It does not propose the useful part, `requires whole != 0`.

**Proposal.** Idea 1 gives two groups of values: those that work and those that fail. The compiler looks for one short condition that divides them, such as `whole != 0`, `v.len() > 0` or `0 <= i && i < v.len()`.

**Evidence.** For 32 functions that fail with normal values, a list of six simple conditions explained 8. All 8 are free functions with numbers and lists. For methods it needs conditions on fields. **Risk.** A condition that fits the values can still be too strict. So it is a proposal and not a fix that runs by itself.

### 4. A package cannot gain an effect in silence

**Facts that it needs:** effects. **Covered:** new. **Size:** S.

**Today.** I had a package with `add(x, y)`, and a program that uses files itself. Then the new version of `add` deleted a file. It declared the effect `fs`, as it must. `liyana lock` and `liyana check` said nothing, because the program has `fs` too. The lock file has only a checksum.

**Proposal.** The lock file lists the effects of the public functions of each package, and whether it has C code. When they grow, `liyana lock` says it: `util: add now has the effect fs`. An option makes it an error for CI.

**Gain.** Other languages need separate tools to guess this. Here the compiler has checked it already. Agents update packages without reading them, so this matters more each year. **Risk.** `extern "C"` can hide an effect, so C code must be in the list.

### 5. Tasks that wait for each other

**Facts that it needs:** ownership of channels and guards. **Covered:** new. **Size:** M for the report at run time, M for the check.

**Today.** Two small programs pass `liyana check` and then never end. The first one waits for a message from a channel, and holds the only sender itself. In the second one, two tasks take two locks in the opposite order. Neither prints anything. The time limit of `recv` is 24.8 days.

**Proposal.** First, the runtime counts the tasks that wait without a time limit. When all of them wait and nothing from outside can wake them, the program stops and shows the place of each one. Go does this. Second, `liyana check` reports a `recv` while the function still owns the only sender. A check of the order of locks can follow.

**Risks.** Timers, signals, sockets and C code can wake a task, so the runtime must count them. A wrong stop would be worse than the silence.

### 6. Constants can call functions

**Facts that it needs:** effects, `total`. **Covered:** new, #569 is near. **Size:** M.

**Today.** `const TABLE: Int = square(7);` is an error (`E1287`): a constant "cannot call functions at compile time".

**Proposal.** A constant can call a function without effects. The compiler runs it and writes the result into the program. A panic becomes an error of `liyana check`. **Risk.** Two parts of the compiler now calculate with constants, and the shift above shows that such parts can disagree. They should become one part first.

### 7. A program that grows too fast

**Facts that it needs:** effects, for calls that always do the same. **Covered:** new, it uses the counters of #581. **Size:** S after #581.

An agent often writes code that is right for 10 values and too slow for 100,000. A test does not show it. `--report-shares` says "shares: none" for `text = text + "x"` in a loop, because each round makes a new text and shares nothing.

I counted the bytes that this program requests for 50,000, 100,000, 200,000 and 400,000 parts: 1.25, 5.00, 20.0 and 80.0 GB. For twice the size it is four times as much, so the cost grows with the square. The number of requests only doubles, so it does not show the problem. Counted instructions show it less clearly, with powers from 1.84 to 1.94.

**Proposal.** `liyana bench` calls a function with `n`, `2n` and `4n` values and reports the power. This needs no stored numbers from an older version, unlike #582, and the load of the machine does not matter. I tested it with one program only.

### 8. A built program limits itself

**Facts that it needs:** effects and capabilities. **Covered:** partly, by `liyana run --sandbox`. **Size:** L.

The effects of `main` say what a program can do. So a program without `net` could ask the operating system at its start to forbid all sockets. This protects against defects in C code, which the compiler cannot check. Linux and macOS need different code. I did not try it. It should wait until programs with C packages exist.

## Ideas that I checked and do not recommend now

| Idea | What I found |
|---|---|
| Tell LLVM which functions have no effects | No gain. LLVM puts small functions into the caller before it uses the fact. A loop with such a call needed 2.43 billion instructions before and after. |
| Move a call out of a loop when its arguments do not change | Up to 111 times fewer instructions in a program made for it, and 1.8 times in a more natural one. But I found only 23 such places in the examples, and most of them are `len()`, which is cheap. Look again with #564. |
| Remove checks that a proof makes unnecessary | At most 20 to 28 %, see [above](#what-proofs-can-save). |
| Remember the results of functions without effects | It needs memory that nobody asked for, and nobody can see when it is released. A program can do it with a `Map`. |
| Run `map` over a list in parallel | A package can do it today *(read)*: the type of a closure says that it has no effects. |
| Warn when some values make a function fail | 181 reports in working code. |

## Ranking

The order follows the question of the user: mistakes at compile time first, then speed and memory.

| Rank | Idea | Size | Evidence | Status |
|---|---|---|---|---|
| 1 | The compiler runs the code that it checks | M | strong | extends proposal 3b |
| 2 | `liyana diff --behavior` | M | strong | was "later" |
| 3 | One request of memory for a list | S | strong | new |
| 4 | Effects of packages in the lock file | S | one program | new |
| 5 | Appending to a text in place | M | strong | new, near #571 |
| 6 | Errors for operations that always fail, and four rules | S | few hits | was "later" |
| 7 | The missing `requires` | S after 1 | 8 of 32 | new |
| 8 | A report when all tasks wait | M | two programs | new |
| 9 | One byte for the number of a variant | with #568 | measured | extends #568 |
| 10 | Constants can call functions | M | one program | new |
| 11 | Report of the growth of a function | S after #581 | one program | extends #581 |
| 12 | Fewer checks through proofs | M | small gain | new |
| 13 | A built program limits itself | L | none | new |

**What comes first.** Start with rank 1, because ranks 2, 7 and 10 use the same part. Rank 3 can run beside it, and it fits well with #565. Nothing here blocks the first release, except the decision about shifts.

## Decisions that change

My evidence changes three statements of [the older proposal](agent-features-proposal.md):

- **"An interpreter for fast tests" was rejected**, because two implementations can disagree. The reason is still right for tests: only the built program can say "passed". But the compiler has such an interpreter now, inside of the solver, and it agreed with the built programs in all 2,295 calls. So I propose a rule: it may report a failure, and it never says that something is right. When the two disagree, this is a defect of the compiler.
- **`liyana diff --behavior` was "large"**, because two versions had to be in one program. With the evaluator this is not necessary. It is medium now.
- **Reports for code that cannot be right** waited for a program that shows one. The self-host compiler has three places with equal branches. That is weak evidence, but the cost is small.

## Drafts for issues

These are drafts. No issue exists.

1. **`liyana check` runs functions without effects.** It runs code without arguments, and it calls functions that have contracts with made-up values. A failure is an error with the shortest arguments. Unknown parts stay silent. Acceptance: the 9 programs of this study give errors, the examples and packages give no false alarm, and a test compares the evaluator with built programs.
2. **`liyana diff --behavior`.** It compares each function whose body changed, first with values and then with the solver. The output is JSON and text, with the arguments and both results. Acceptance: it finds at least 75 % of the changes of one operator in the examples, and it never says "equal" without a proof.
3. **A list with a known length asks for memory once.** Acceptance: one request for each list, and the memory gates pass for values with owners, also when a value in the middle panics.
4. **`text = text + part` appends in place.** Acceptance: 400,000 parts need less than 2.5 times the instructions of 200,000. A text with a second owner stays unchanged.
5. **The lock file lists the effects of each package.** Acceptance: a new effect or new C code is reported by `liyana lock`, and it is an error with an option.
6. **Reports for code that always fails or makes no sense.** An operation that always fails is an error. Equal branches, `x == x` without floats, code after `return`, and a function that always calls itself are warnings. Acceptance: no false alarm in the examples, the packages and `std`.
7. **A program says when all its tasks wait.** Acceptance: both programs of this study end with a message that names the places, and a program that waits for a timer, a signal or a socket does not end.
8. **A shift that is too far has one meaning.** It panics, and it is an error when the compiler knows the number. The reference says it. This one should come before the first release.

## Method and limits

- **Trials for part 1 and part 3:** a changed compiler ran the proofs of `total` over all functions, and the evaluator over functions without effects and type parameters. I added lists, bit operations and texts to the evaluator. It used up to 300 calls and 5,000 steps for each call.
- **Trials for the issues about cost:** the counters are in the C runtime. The search for requests of memory uses the LLVM text of debug builds, before clang optimizes it. It takes calls through a pointer as harmless, and 16 functions of the examples can reach such a call. So the numbers of functions without a request are upper limits. 37 of 145 programs did not build alone and are missing.
- **Trials for part 2:** I changed the LLVM text between the compiler and clang, and for texts also the C runtime. These changes show the gain. They are not finished code.
- **Code that was checked:** of 555 example files, 444 pass `liyana check` alone. The others need their project, or they show an error on purpose. A web application and a Postgres client did not pass with this version of `std`, so they are not in the numbers.
- **The changed operators** are not the mistakes that agents make. They show what a comparison can see, and not how often it helps.
- **Only macOS on arm64.** I measured nothing on Linux.
- **Not examined:** a limit for the stack from `decreases`, more facts about pointers for LLVM, and the order of tasks in tests.
