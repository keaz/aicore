# Ownership Optimizations That Are Left (MEM-T12)

*For the maintainer of Liyana.*

Decided on 2026-12-26 for [#585]. This page says what the compiler does already, where programs spend memory operations, what each remaining optimization would bring, and whether to build it. The numbers are instructions of `--release` programs (M: million), because other work ran on the machine and made times useless.

## Decisions

The candidates, the largest gain in usual programs first. "Now" is the compiler with the three changes that this issue made, except for these three, where it is the compiler before.

| # | Candidate | Workload | Now | With it | Size | Decision |
|---|---|---|---|---|---|---|
| 1 | [A loop that leaves with an item reads the others in place](#1-a-loop-that-leaves-with-an-item) | search in 1,000 items | 2,196 M | 69 M | S | **yes, done** |
| 2 | [A list literal asks for one block](#2-one-block-for-a-list-literal) | list of three numbers | 3,018 M | 1,868 M | S | **yes, done** |
| 3 | [`substring` reads only what it needs](#3-parts-of-a-text) | 8 characters of 19,000 | 127,740 M | 1,619 M | S | **yes, done** |
| 4 | [A callback borrows what its result cannot hold](#4-callbacks-that-only-read) | `vec.count` with a closure | 86 M | 28 M | M | **yes**, an issue for Wave 6 |
| 5 | [A closure moves at its last use](#5-closures-that-move) | `iter().filter().map()` | 1,049 M | 343 M | M | **yes**, the same issue |
| 6 | [A loop that keeps its items takes them out in place](#6-a-loop-that-keeps-all-its-items) | a new vector of the same items | 267 M | 79 M | M | **yes**, see [#709] |
| 7 | [A number is written into the f-string](#7-numbers-in-an-f-string) | `f"item {n}"` | 3,859 M | about 2,664 M | S | **yes, done** for [#658], see [the numbers](#7-numbers-in-an-f-string) |
| 8 | [A list on the stack](#8-a-list-on-the-stack) | list of three numbers | 1,364 M | 326 M | L | **no** for now |
| 9 | [Reuse of `Box` cells](#9-reuse-of-box-cells-mem-t12) | insert into a tree | 821 M | 156 M | M | **no**: the program can do it today |
| 10 | [Fewer uniqueness checks](#10-fewer-uniqueness-checks) | writes to a vector | 546 M | 427 M | M | **no** |
| 11 | [A cache of free blocks](#11-a-cache-of-free-blocks) | insert into a tree | 842 M | 521 M | S | **no**: worse for other programs |
| 12 | [Views of a part of a vector](#12-views-of-a-part) | 1,000 elements of 100,000 | 107 M | 105 M | M | **no**: nothing to gain |
| 13 | [A cheaper way to another thread](#13-the-way-to-another-thread) | 100,000 texts, 200 times | 791 M | – | L | **no** |
| 14 | [A later end of large values](#14-the-end-of-large-values) | 1,000,000 values | up to 38 ms | – | M | **no** |
| 15 | [Room for a list before a loop](#15-room-for-a-list-before-a-loop) | lists of 5 to 2,000 numbers | – | 25 to 67 % fewer cycles | M | advice in the report: **yes, done** ([#596]); by the compiler itself: **no** |
| 16 | [Short texts inside of the value](#16-short-texts-inside-of-the-value) | `f"{prefix}{n}"`, 7 to 23 bytes | 67 to 70 cycles | about 49 to 52 at best | L | **no**: [candidate 7](#7-numbers-in-an-f-string) brings the same |
| 17 | [Smaller nodes of a tree](#17-smaller-nodes-of-a-tree) | tree of 2,097,151 nodes | 100.8 MB | 67.3 MB | S | no number in the enum: **yes, done** ([#708]); a header of 8 bytes: **no** |

"Size" is the work in the compiler, as in the execution plan. No candidate costs a program anything that does not use it, except where the text says so.

### MEM-T12

[Section 3.11](ownership-implementation-plan.md#311-mem-t12-reuse-of-blocks-and-borrowed-parameters-of-fn-values-optional) of the ownership plan has three parts:

- **Reuse of blocks: no.** The change of a box in place exists, and it needs an eighth of the instructions for a list and a fifth for a tree. Only 4 of the 17 lines that make a `Box` in the examples could use an automatic reuse, and none in the packages. [`box_map_in_place.aic`](../../examples/core/box_map_in_place.aic) shows the way to write it.
- **Uniqueness test left out where the analysis proves one owner: no.** A compiler that never asks would save at most a quarter of the instructions and 16 % of the cycles in a loop that only writes, and less than 3 % in the other programs.
- **Borrowed parameters of `Fn` values: yes**, but by the type of the result and not by looking at every closure that can arrive. That needs no analysis of the whole program.

So #585 closes MEM-T12: the first two parts are not built, and the third gets an issue of its own.

## How It Was Measured

- **Machine.** Apple M4 Max, 36 GB, macOS 27.2.1, Homebrew clang 23.1.7. All programs are for arm64.
- **Compilers.** *Before*: `7e584e59`. *After*: the same with the three changes. *Inline*: after, together with the direct access to elements of [#565] (`3cbbc335`), which comes in Wave 6 and makes other costs visible. *Trials*: inline with a prototype.
- **Workloads.** [`benchmarks/memory/candidates/`](../../benchmarks/memory/candidates) has the programs with fixed inputs. Each argument is one case, and most cases have a second one that computes the same without the cost in question. `owners.aic` has the same change for a vector with one owner, with a second name, with a closure that captures it and with elements that have a `drop` method.
- **Runs.** One run to warm up and five that count (three for `substring` before the change). The programs are built with `--release` and count nothing. A second build with `--count-memory` gives the numbers of operations, and has to print the same.
- **Spread.** The tables have the best run. The worst one has usually less than 0.5 % more instructions, and never more than 5 %. Cases below 100 million instructions vary more, up to 12 %, because the start of the program counts too. The machine was busy (a load of 40 to 60), so cycles are less certain, and no decision depends on a difference below 10 %.
- **Raw results.** [`results.jsonl`](../../benchmarks/memory/candidates/results.jsonl) has every run and all counts. To repeat them:

```bash
python3 benchmarks/memory/candidates/measure.py target/debug/liyana after --raw results.jsonl
```

The numbers 546 and 427 (candidate 10) and 842 and 521 (candidate 11) come from earlier trials on `e3dd6f42`, with changed copies of the generated code or the runtime. They are not in the raw results.

## What the Compiler Does Already

These paths exist, so none of them is a candidate.

| Path | Where |
|---|---|
| A direct call borrows the arguments that the function only reads | `src/ownership/calls.rs` |
| Names, patterns and items of a loop that only read borrow | `src/ownership/data.rs`, `src/last_use.rs` |
| A closure that does not leave has its environment on the stack: no block (`small.aic`, `closure`) | `emit_borrowed_box` in `src/codegen/generator_borrow.rs` |
| The last use hands a value over, also into a `return` and to another thread | `src/last_use.rs`, `src/ownership/data.rs` |
| `v[i] = f(v[i])`, `*b = f(*b)` and `x.f = f(x.f)` move the old value into the call | `src/ownership/data.rs` |
| A part leaves a box that ends there, and a change through `*b` stays in the cell | `src/codegen/generator_box.rs` |
| `pop`, and taking the first element, are views of the same buffer | `aic_rt_vec_pop` in `src/codegen/runtime/part01.c` |
| A `Vec` of 16 KB or more grows with `realloc`: the old and the new buffer are not there at the same time ([#595]) | `aic_rt_vec_try_resize` in `src/codegen/runtime/part01.c` |
| `text += part` writes behind the old bytes | `src/codegen/runtime/part03.c` |
| Direct access to the elements of a `Vec` and the bytes of a text | [#565], Wave 6 |
| A value ends without recursion, however deep it is | `aic_rt_releases` in `src/codegen/runtime/part01.c` |

Other issues own these: the size of an enum ([#568]), sort, JSON and the text of numbers ([#571]), and the room for a loop that fills a vector ([#596], [candidate 15](#15-room-for-a-list-before-a-loop)).

## Where the Operations Are

- **The 379 programs in `examples/`.** 41 % of the blocks are boxes, 30 % come from f-strings and 9 % from list literals. A bit more than half of the questions for one owner get the answer "yes". Nearly all shares come from one program, which shares on purpose.
- **The programs of the speed test ([#564]).** Almost no shares. With [#565] most of them need 0.98 to 1.68 times the cycles of the same program in Rust. Three are further behind, and not because of ownership. `sort` (9.2 times) spends 54 % in `vec.sort`, which makes new vectors at each step, and 27 % in the allocator. `json` (3.2 times) spends 39 % in the JSON functions of the runtime and 25 % in the allocator. `strings` (2.3 times) spends 29 % in the allocator and 29 % in `split`, which compares at each byte. These belong to [#571]. The numbers come from the work on [#565], on an earlier base.
- **A web service.** One request for the state costs 47 blocks, 39 shares and 21 questions. 13 of the shares were items of a `for` loop that looked for a route, and finding task number 50 took 50 more. Candidate 1 removes them. No request made a hidden copy of a shared vector.
- **A calculator.** 10,000 lines cost 397,000 blocks for 27 MB. 6.4 MB of them are vectors with one element and room for four, because `push` makes that room ([#596]).

## The Candidates

### 1. A loop that leaves with an item

**Before.** `for item in items { if item.id == id { return Some(item); }; }` keeps an item on one path. So the loop took every item out of the vector: a question and, with a second owner of the vector, a share for each one. A search with an index needed a quarter of the instructions.

**Now.** The loop reads the items where they are, and only the item that leaves gets an owner: 10,000 shares for 10,000 searches, and 7,515,000 before.

**Safe because** an item that is kept on a path that leaves the loop cannot be read by a later turn, and the loop keeps the vector until it ends, as every loop does that only reads. When the loop can go on after an item is kept, nothing changes. A `drop` method runs in the same order as before, also for values that a closure in an item holds.

**What a program sees.** The compiler now knows about the share of the item that leaves. So `#[no_share]` refuses such a loop (`E1372`), as it always refused `return Some(items[i]);`, and `--report-shares` names it. Before, the shares were made in the runtime, and no report had them. To move the item, a function takes it out with `vec.take_at`.

**Cost.** One set operation for each item that a loop keeps, in an analysis that runs anyway. In the packages and the examples, 60 loops keep an item, and 7 of them only when they leave. These 7 are the searches: headers, parameters and routes.

### 2. One block for a list literal

**Before.** `[a, b, c]` asked for a block with room for one element, and the second element for a block with room for four.

**Now.** The first request has room for all elements. A program never needs more requests than before, also when the list grows later. `vec.vec_cap([1, 2, 3])` is 3 and no longer 4.

**Safe because** only the size of the block changes. The elements still arrive one after the other, so a panic in the third one ends the first two as before.

**Cost.** The generator counts the elements once. 176 of the 259 list literals in the packages and the examples have two or more elements.

### 3. Parts of a text

**Before.** `string.substring` and `string.char_at` checked the UTF-8 encoding of the whole text in each call, and then counted characters from the start. Eight characters of a text of 19,000 cost 319,000 instructions on average, and a walk through the whole text also when they were at its start.

**Now.** Both functions read the text once and stop at the end of the part. They count eight bytes at a time while these are ASCII.

**Behavior.** A `String` that `bytes.byte_substring` cut inside of a character is not valid. `substring` stopped the program for each part of it, and `char_at` gave `None` for each index. Now the characters before the broken one can be read. Since version 0.2.0, each broken byte is a character too, U+FFFD, and nothing stops the program.

### 4. Callbacks that only read

**Today.** A call of a function value hands every argument over, because the caller does not know what the closure does. `vec.count(users, |u: User| -> Bool { u.age > 60 })` therefore makes a share for each user and releases it: 86 M instead of 30 M for the same loop without a callback. The same happens in `any`, `all`, `find`, `filter`, the comparison of `sort` and a field such as `applies: Fn(User) -> Bool`.

**Proposal.** The type of the function decides. When the result is `Bool`, a number, or `()`, it has no room for the argument, and the function borrows its data. When the result can hold the argument, as in `fold`, the function takes it as today, so `fold(items, [], |out, x| out.push(x))` keeps growing in place.

**Measured.** A rule in a struct 257 M to 24 M, `count` 86 M to 28 M, `sort` 639 M to 606 M. The first two are then as fast as a loop without a callback. The prototype gave the same output as before in all four kinds of build, without leaks.

**Safe when** both sides follow the same rule. There are three places: the call, the body of a closure, and the adapter of a named function. The analysis has the first two as well. A closure that keeps such an argument, for example in a channel, adds a share there. Values with one owner still move.

**Go** when the gate of the examples, the leak gate and the memory fuzz tests pass, and no program of [#564] gets slower. **Size** M. 61 of the 147 calls of a function value in the packages, the examples and `std` pass data, and 26 of these have such a result.

### 5. Closures that move

**Today.** A closure can hold a value with a `drop` method. So a name with a closure in it is never handed over at its last use; it gets a second owner, and the name ends with its scope. A lazy iterator hands its state from step to step, with a closure in it: 11 shares for each item.

**Measured.** With a hand over at the last use, `all.iter().filter(..).map(..)` needs 343 M instead of 1,049 M. A plain loop needs 23 M.

**Safe when** nobody can see that the closure ends earlier. The documents promise the end at the end of the scope, so this needs a rule: only when nothing in the captures can have a `drop` method. The type of a function value does not say this, but the checker knows it for a closure that it sees. For a parameter it needs a mark in the environment, or a promise in the documents that is weaker than today.

**Decision after #621 and #712.** Preserve scope-end cleanup for observable captures. A final use of a directly stored closure can transfer its reference if the [environment check](../maintainer/implementation/ownership.md#last-use-of-a-closure-environment-mem-t26) proves that an earlier final release is invisible. A signature alone never suffices. In the lazy pipeline, transfers reduced local retains from 11,177,000 to 1,431,000. The one million user-name retains did not change. The earlier 343 M result above was an exploratory version without this guard.

### 6. A loop that keeps all its items

**Before.** A loop that hands its items over calls `next` of the iterator, which takes the first element of a vector and makes a new view of the rest. A loop with an index makes a share for each item and is still faster: 87 M instead of 363 M.

**Proposal.** Step through the buffer as in candidate 1. When the loop is the only owner of the vector, move each item out and mark the slots as empty; otherwise share the item. One question at the start of the loop is enough, because nobody else can get the vector while the loop has it.

**Safe when** a `break`, a `return` or a panic in the body ends the items that are left, once and in the same order. The runtime does that already when a vector gives its first element away.

**Go** when `moved` needs no more instructions than `moved_index`, and the order of `drop` is the same in the tests of the loops. **Size** M. 53 loops in the packages and the examples are of this kind.

**Measured for [#709], 2026-12-28.** In `loops.aic`, a loop that takes ordinary data now keeps the original owner until the loop ends. It checks the buffer once. If it can take items, it clears each slot as the item leaves. If another owner might need an item, the loop takes its own reference instead. An early exit gives up the owner with the unread items still in place. Items with visible cleanup and iterators supplied by the program keep their old order of calls.

These are median instructions in millions over 21 alternating pairs on macOS arm64 with `--release` and the same six checked results, starting at `5a013552`. The table above uses this comparison for candidate 6. The older 363 M figure used an earlier compiler.

| Case | Before | After |
|---|---:|---:|
| `moved` | 267.05 | 78.97 |
| `moved_index` | 86.29 | 86.05 |
| `shared` | 243.29 | 86.53 |
| `shared_index` | 86.78 | 86.23 |
| `both` | 1,556.02 | 333.27 |
| `read` | 119.32 | 119.93 |

The slowest `moved` used 80.83 M instructions, fewer than the fastest `moved_index` at 84.89 M. Separate counts for `moved` show 1,009,007 tests for one owner, down from 2,018,007. It still takes no extra references. `shared` keeps all 1,001,000 references it needs. No case changed its count of copies.

### 7. Numbers in an f-string

**Today.** `f"item {n}"` writes the number into a block of its own and copies it into the text: two blocks for each text. The same text with a `String` in it needs 2,664 M instead of 3,859 M.

**Proposal.** The runtime writes the number into the block of the text. An integer of 64 bits has at most 20 characters, so the room is known. **Safe** because nothing can see the block between. **Go** with [#571], which writes numbers with 64 bits at the same place. Blocks of f-strings are 30 % of all blocks of the examples.

**Done for [#658], 2026-12-28.** [#571] was closed without this change. Now the function has room on its stack for the texts of numbers, and the f-string copies them into its own block. This also works for `Float64`, `Float32` and `Bool`, and for a number in front. In the program of #658, 2,005 allocations became 1,005, and 2,000 copies 1,000. The table has cycles for one `f"{prefix}{n}"`. The raw results have the names `text before` and `text room`.

| | 7 bytes | 23 bytes | 24 bytes | 64 bytes |
|---|---|---|---|---|
| with the pool of small blocks | 68 → 45 | 70 → 51 | 71 → 52 | 77 → 57 |
| `--system-allocator` | 136 → 84 | 141 → 87 | 142 → 89 | 151 → 96 |

In [`benchmarks/speed/`](../../benchmarks/speed), `strings` needs 27 % fewer instructions, `files` 14 %, `calc`, `maps` and `groups` 9 % and `words` 7 %. `orders` and `json` stay the same. A text that is only one number, `f"{n}"`, has one block already. It became slower in a trial, so it has the same machine code as before.

### 8. A list on the stack

**Today.** `let all = [a, b, c];` in a function that only reads the list needs one block: 1,364 M, and 326 M without a list. About 520 instructions of each call are for the list.

**Idea.** A list that does not leave its function can be on the stack, as the environment of a closure is. That needs an analysis of where a vector goes, and a mark in the value for the runtime, because every function of `std` can get such a list.

**No for now.** The gain is large only for small lists in functions that run very often. The ten programs of [#564] make at most 200 lists with a literal, and the web service makes none for a request. **Go again** when a real program spends more than 5 % of its instructions on such blocks. The counts of `--count-memory` show it: `allocate` at a list literal, with the same number of `free` in the same function.

### 9. Reuse of `Box` cells (MEM-T12)

**Today.** `Node(box.new_box(insert(*left, key)), here, right)` frees the cell of `left` and asks for a new one.

| | New cells | In place |
|---|---|---|
| list of 1,000 cells, changed 2,000 times | 1,128 M | 137 M |
| tree with 50,000 keys, built by insertion | 821 M | 156 M |

**In place** is what the language can do today: `let mut side = left; *side = insert(*side, key); Node(side, here, right)`. The contents move into the call, and the result goes back into the cell. With a second owner the cell is copied first, so the other owner sees no change.

The plan asked for a list with 1,000,000 cells. A function that calls itself for each cell overflows the stack there, so the check used 100,000: the program has 100,026 blocks in all, and no cell is new.

**No.** The automatic reuse would bring at most the same, for the 4 places in the examples that are written the other way, and it needs a new analysis in each branch of a `match`. The guide for agents and the reference show the pattern instead. **Go again** when programs with trees are slow and their authors cannot use it.

### 10. Fewer uniqueness checks

**Bound.** [#565] asks at every write in place, also in a loop over a vector that the function made. The trial answered every question with yes, without looking. So no analysis can be better. On top of [#565], `updates` needed 427 instead of 546 million instructions and 71 instead of 84 million cycles, `sieve` 252 instead of 337 and 68 instead of 76. `sort` and `strings` got 2 to 3 % better, and all others stayed as they were.

**No.** The check is one load and one compare that the processor predicts. An analysis that proves one owner for a whole loop would find a part of these cases and save a part of these numbers.

**Asked again.** [The comparison with Rust](rust-speed-plan.md#the-steps) found a cheaper way without an analysis: the local remembers the answer. `updates` needed 20 % fewer cycles with it and `bodies` 22 %. The user accepted it on 2026-12-26: [#622](https://github.com/keaz/aicore/issues/622).

### 11. A cache of free blocks

**Trial.** The runtime kept the last free blocks of each small size and gave them out again without the allocator.

**No.** Trees built by insertion (842 to 521), small lists (2,712 to 1,783) and `sort` (2,478 to 1,967) got better, but `trees` of [#564] got worse (3,004 to 3,941), and so did the list with new cells (1,158 to 1,493). The allocator of the system is good at this already. The cache would also hide errors from AddressSanitizer.

**Asked again.** An allocator that never calls the one of the system for small blocks made `trees` twice as fast, see [the comparison with Rust](rust-speed-plan.md#the-steps). The user accepted it on 2026-12-26: [#618](https://github.com/keaz/aicore/issues/618).

### 12. Views of a part

**Measured.** `vec.slice` copies its part, and a loop over the copy needs 107 M. A loop with an index over the same part needs 105 M. A copy of numbers is cheap, and a view would keep the whole buffer alive.

**No.** `string.split` makes a text for each part, about 700 instructions. A view of a text would change what a `String` is in every function of the runtime. That is a question for the language and not for this issue.

**Later.** A loop directly over `string.split` needs no view to save the list: it makes one part in each turn ([#704](https://github.com/keaz/aicore/issues/704), [rules](../reference/memory.md#value-semantics-of-collections)). Each part is still a text of its own.

### 13. The way to another thread

**Measured.** A vector with one owner goes to another thread without a copy. The runtime walks through its 100,000 texts and asks each one for its owners: about 30 instructions for each text and each time. A vector of numbers has nothing to ask. A sender that keeps the value copies it, 10,189 M: that is the rule of [values that cross threads](../reference/memory.md#values-that-cross-threads), and an `Arc` avoids it.

**No.** The walk is the proof that nobody else has a part. Leaving it out needs a mark in each buffer that every share clears, and shares are far more frequent than sends.

### 14. The end of large values

**Measured.** On the busy machine, the end of 1,000,000 texts takes 14 ms, of a map with 1,000,000 texts 14 ms, of a list with 1,000,000 boxes 38 ms, and of 1,000,000 numbers less than 1 ms. Making these values takes 8 to 144 ms.

**No.** A program that cannot wait can send the value to a task that ends it. A runtime that ends values later would give up a promise of the language: a value ends when its last owner goes.

### 15. Room for a list before a loop

**Question.** `for i in 0..n { v = vec.push(v, x); }` adds `n` elements, and the compiler knows this. Should it reserve the room itself? ([#596])

**Measured.** Median of 7 runs on macOS with `--release`, against the same loop without a `reserve`:

| Elements | Cycles with `vec.reserve(v, n)` | Cycles with room for at most 16 KB |
|---|---|---|
| 0 | about 3 cycles more for each loop | about 3 cycles more for each loop |
| 5, 10, 20, 100 | 54, 64, 67, 56 % less | 56, 61, 68, 56 % less |
| 1,000 and 2,048 | 30 and 25 % less | 25 and 22 % less |
| 100,000 and more | no clear difference | no clear difference |

2,097,153 numbers need 17.3 instead of 34.5 MB with the whole `reserve`, and the same as before with the limit.

**Now.** The report on the ownership finds these loops and gives [the statement to write](../agent-tooling/ownership-report.md#lists-that-a-loop-fills), or the reason why there is none.

**No** for a compiler that does it itself. It could only reserve up to 16 KB, because `n` can come from outside, and only in a loop without effects. The report finds 4 such loops outside of `benchmarks/`: 3 in the 594 files of `examples/`, 1 in `tests/`, and none in `std` and in three larger projects outside of this repository. `benchmarks/` has 32. Most lists grow in a `while`, in a loop that can end early, or by a condition. That is too little for a change that every program carries, and which moves the place where a program without memory ends. Ask again when loops over a list (`for x in xs`) and `while` with a counter have a known number too.

**Nested lists.** When the sizes of a dense table are known, reserve the rows and each row separately. A few spare cells per row can push every allocation into the next size class. The [grid comparison](../../benchmarks/memory/grid) measures both sizes, copies and resident memory, with the original program as a control ([#714](https://github.com/keaz/aicore/issues/714)).

### 16. Short texts inside of the value

Before maps with any key type (#483), a map kept texts of up to 23 bytes in its own entry. [#658] asked whether short texts need such a form again. [`texts.aic`](../../benchmarks/memory/candidates/texts.aic) does each step alone, with compiler `28b60612` in two rounds, so before [candidate 7](#7-numbers-in-an-f-string). The raw results have the names `text pool`, `text system` and, for the trial of candidate 7, `text stack`. The table has cycles for one text and one step, without the loop that makes the texts. "System" is a build with `--system-allocator`, so without the pool of small blocks (#618).

| Step | 7 bytes | 23 bytes | 24 bytes | 64 bytes | 7, system | 23, system |
|---|---|---|---|---|---|---|
| build it from a text and a number | 67 | 70 | 71 | 76 | 136 | 141 |
| build it from two texts | 44 | 47 | 48 | 53 | 77 | 82 |
| add one byte to a text with a second owner | 60 | 63 | 58 | 61 | 98 | 100 |
| put it into a list too | 47 | 47 | 47 | – | 47 | 46 |
| hash it | 9 | 21 | 21 | 58 | 9 | 21 |
| insert it as a value, `Map[Int, String]` | 103 | 105 | 106 | 107 | 106 | 105 |
| the same with a number, `Map[Int, Int]` | 52 | – | – | – | 53 | – |
| insert it as a key, `Map[String, Int]` | 128 | 134 | 119 | 144 | 123 | 129 |
| find it as a key | 66 | 69 | 57 | 85 | 66 | 66 |
| read it as a value | 37 | 38 | 36 | – | 36 | 37 |

- **Only making a text asks for a block.** All other steps have the same number of instructions with and without the pool, within 2 %. A map stores the value of 24 bytes and counts one more owner. It asks for blocks only when it grows.
- **Nothing special happens at 23 bytes.** UTF-8 costs the same as other text with as many bytes.
- **The pool did the largest part.** Without it, a text from a text and a number costs twice as much. The [map with a text that is replaced](../../examples/core/map_string_workload.aic) makes no text, so the pool does not help there: 5 million turns for each of two lengths need 2,657 M instructions with it, and 2,566 M without.
- **The peak of memory** is 102 MB with the pool and 98 MB without it, for 900,000 texts of 6 and 7 bytes in three lists, of which two maps have 300,000. With 23 bytes in place of 7 it is 109 and 111 MB.

**No.** A form inside of the value could save one block for each new text of up to 23 bytes. That is about 20 cycles of 70, and [candidate 7](#7-numbers-in-an-f-string) saves the same for every length. Each read of a text would have to ask which form it has. A view of the bytes could not stay when a list or a map moves its values, and a C function gets a pointer to them. That is a new ABI for one block. Ask again when a real program still spends its time on blocks of short texts.

### 17. Smaller nodes of a tree

**Question.** `trees` needs half of the time of the same program in Rust, but twice the memory. Where does it go? ([#708]) [`trees.aic`](../../benchmarks/memory/candidates/trees.aic) makes trees of different depths, payloads, owners and lifetimes. The raw results have the names `trees before`, `trees before, system`, `trees address` and `trees address, steps of 8`.

**Where the bytes of a node were.** For `enum Tree { Leaf, Node(Box[Tree], Box[Tree]) }`:

| Part | Before | Now |
|---|---|---|
| two addresses | 16 | 16 |
| number of the variant, and bytes behind it so that the addresses are at a multiple of 8 | 8 | – |
| header: the count, and a word for the size or the routines | 16 | 16 |
| rounded up to a size of the pool, a multiple of 16 | 8 | – |
| table of the pages, and the end of a page that has no room for one more block | 1.7 | 1.0 |
| **sum** | **49.7** | **33.0** |

The sums are measured: the peaks of a tree of depth 18 and one of depth 20, divided by the nodes between them. Nothing is left that these parts do not explain. The allocator of the system needs 48.3 bytes for the same node. Rust needs 16, because a `Box` there has no header and no second owner.

**Now.** The address of the first box shows the variant, so the enum has no number. This was so for `Option[Box[T]]` before, and now it also works when the address is only a part of the payload ([rules](../llvm-backend.md#enum--adt-layout)).

| Peak in MB | Before | Now | Before, `--system-allocator` |
|---|---|---|---|
| depth 10, 2,047 nodes | 1.4 | 1.4 | 1.4 |
| depth 14, 32,767 nodes | 2.9 | 2.3 | 2.8 |
| depth 16, 131,071 nodes | 7.6 | 5.4 | 7.3 |
| depth 18, 524,287 nodes | 26.2 | 17.8 | 25.4 |
| depth 20, 2,097,151 nodes | 100.8 | 67.3 | 97.8 |
| eight trees of depth 16 at the same time | 51.1 | 34.4 | 49.5 |
| list of 131,071 cells with a number in each | 7.6 | 5.4 | 7.4 |
| depth 16, a number in each node | 7.6 | 7.6 | 7.4 |
| depth 16, three numbers or a text in each node | 9.6 | 9.6 | 9.4 |
| depth 16, each part has two owners | 1.3 | 1.3 | 1.3 |

The number of blocks, shares and questions is the same as before. The release of a node with one owner ([#620](https://github.com/keaz/aicore/issues/620)) did not change either, so the whole gain comes from the size of a node.

**Time.** 11 rounds, in which the programs ran one after the other, after one round to warm up. The factor is the median of the CPU time (user and system) within a round, with the quartiles in brackets. The Mac was busy, so differences of a few percent say nothing.

| | Peak in MB: before, now, Rust | Now, times before | Before, times Rust | Now, times Rust |
|---|---|---|---|---|
| [`trees`](../../benchmarks/speed/trees.aic) of the speed test | 7.6, 5.4, 3.4 | 0.87 (0.86–0.90) | 0.63 (0.61–0.63) | 0.55 (0.53–0.57) |
| depth 14 | 2.9, 2.3, 1.8 | 1.00 (0.94–1.04) | 0.75 (0.71–0.78) | 0.75 (0.72–0.76) |
| depth 16 | 7.6, 5.4, 3.4 | 0.98 (0.93–1.02) | 0.68 (0.66–0.71) | 0.65 (0.61–0.68) |
| depth 18 | 26.2, 17.8, 9.4 | 0.90 (0.83–0.94) | 0.69 (0.63–0.69) | 0.59 (0.57–0.62) |
| depth 20 | 100.8, 67.3, 33.5 | 0.85 (0.83–0.86) | 0.67 (0.64–0.69) | 0.56 (0.55–0.58) |
| eight trees at the same time | 51.1, 34.4, – | 0.86 (0.85–0.88) | – | – |
| list with numbers | 7.6, 5.4, – | 0.90 (0.89–0.95) | – | – |
| a number in each node | 7.6, 7.6, – | 0.93 (0.90–0.97) | – | – |
| three numbers in each node | 9.6, 9.6, – | 1.02 (0.98–1.08) | – | – |
| a text in each node | 9.6, 9.6, – | 1.07 (1.00–1.12) | – | – |

Depths 14 and 16, and the nodes with three numbers or a text, show no clear difference. All programs in the table need 2 to 9 % fewer instructions than before.

**Safe because** no `Box`, function value or `dyn` value has the address zero. One case needs care: a pattern can move the box out and leave the other parts, and then the value looks like `Leaf`. So the code that ends or copies such a value does not ask for the variant. It goes through all parts, and the variant without a payload has only zeros there. A test takes each part out of such values alone, also with `drop` methods, and the programs of the memory fuzz test do it too.

**`Option` stays as it was** when the address is only in a part of its payload. The answers of lists, maps and iterators get their variant at run time, and the rule with the zeros needs a variant that the compiler knows. Whether a change there is worth it was not measured. Most of these values exist only for a moment, so they need little memory.

**No** for a header of 8 bytes, which would bring the node to 24 or 32 bytes. The second word of the header is in use: a list keeps its number of elements there, and a box the routines that end its value. A count of 32 bits next to it could overflow, or needs a check at each share. The compiler in Liyana writes the header of 16 bytes into its own output and uses the same runtime, so both had to change together.

**Not now** for sizes in steps of 8 instead of 16 bytes. A trial changed one constant of the pool. Nodes with a number then need 6.6 instead of 7.6 MB, and those with three numbers or a text 8.6 instead of 9.6. The node with two boxes, the list and the number of instructions stay the same. But each thread then has twice as many sizes with a page of their own. That needs a measurement with many threads first.

## Values With a Second Owner, a Capture or a `drop` Method

`owners.aic` makes 2,000 changes of one element in a vector of 1,000 rows.

| Case | Instructions | Copied | What happens |
|---|---|---|---|
| one owner | 15.6 M | 6 KB | in place |
| `let before = all;` is read later | 88 M | 62,506 KB | the vector is copied before each change |
| a closure captures it and is called later | 89 M | 62,506 KB | the same |
| a struct with a closure keeps it | 90 M | 62,506 KB | the same |
| elements with a `drop` method go to a new vector, 200 times | 83 M | 6 KB | each element moves, no share |

A copy of a vector costs a share for each element with data in it. None of the candidates changes these cases, and the three changes of this issue are tested with all of them: with a vector that the caller still has, a loop over a new vector, a body that changes the vector, and closures that hold a value with a `drop` method.

## What It Cost the Compiler

The first compiler in Liyana, with 44,000 lines, was the largest program in the repository until `#672` removed it. `liyana check --report-shares` on it runs the whole ownership analysis. Before the three changes it needed 65,874 million instructions, and after them 65,570. That is no difference: both are the best of three runs of a compiler that was built without optimization. The three changes add no pass and no new data, only one test for each kept item and one count for each list literal.

The prototypes for the candidates 4 and 5 were not measured here, because they are not finished. They look at the type of each called function value once.

[#564]: https://github.com/keaz/aicore/issues/564
[#565]: https://github.com/keaz/aicore/issues/565
[#568]: https://github.com/keaz/aicore/issues/568
[#571]: https://github.com/keaz/aicore/issues/571
[#585]: https://github.com/keaz/aicore/issues/585
[#595]: https://github.com/keaz/aicore/issues/595
[#596]: https://github.com/keaz/aicore/issues/596
[#658]: https://github.com/keaz/aicore/issues/658
[#708]: https://github.com/keaz/aicore/issues/708
[#709]: https://github.com/keaz/aicore/issues/709
