# How Liyana Gets the Speed of Rust

*For the maintainer of Liyana.*

Status: the user accepted the first plan on 2026-12-26. Its steps are in the compiler. The last one, [a proved step has no overflow check](#the-steps), came on 2026-12-28 and is not in the numbers below. This page has the measurement after them, and [the next steps](#the-next-steps). The user accepted the steps A, B and C on 2026-12-27. They, D, E and F are in the compiler. [What the trials of E and F showed](#what-the-trials-of-e-and-f-showed) has the measurements of the last two.

- [Answer](#answer)
- [How it was measured](#how-it-was-measured)
- [Where Liyana is today](#where-liyana-is-today)
- [The causes of what is left](#the-causes-of-what-is-left)
- [The next steps](#the-next-steps)
- [What stays slower than Rust](#what-stays-slower-than-rust)
- [What is faster than Rust](#what-is-faster-than-rust)
- [The steps of the first plan](#the-steps)
- [What did not work](#what-did-not-work)
- [Limits of these numbers](#limits-of-these-numbers)

## Answer

**Liyana needs about 1.14 times the cycles of Rust, as an average of 21 programs. Before the first plan it was 2.33, and after it 1.28.** The numbers below are from after the first plan. [The next steps](#the-next-steps) have the programs that changed since then.

After the first plan, five programs were faster than Rust, and seven more needed at most 1.2 times its cycles. Nine needed more:

1. **Two of the nine had a cause that was easy to remove.** `sort` (4.8 times) was a merge sort with a branch that the processor often guesses wrong. `files` (3.7 times) took a lock for each character that it reads. Now `sort` needs about 1.9 times the cycles of Rust, and `files` 1.8 times.
2. **A condition with `n += 1` cost too much.** The check for overflow keeps LLVM from code without a branch. The compiler and `std` write it without one now, which helps `closures` and `sieve`.
3. **Two are a decision of the language:** `collatz` and `updates` pay only for the check for overflow. Rust with the same check needs nearly the same cycles. The lists between the steps of `closures` are a decision too.
4. **`bodies` differs only with `opt-level=3`.** Rust then sees that the list has five items and unrolls the loops. When Rust cannot see it, both need the same. With `clang` 21 and 22, Liyana had a fault of its own here, and [step H](#what-changed-for-programs) removed it.

## How It Was Measured

- **Machine:** Apple M4 Max, clang 23.1.7, Rust 1.100.1, the compiler of commit `67215dd2` and `liyana build --release`. The table is from a quiet machine, as the best of all rounds.
- **The trials** ran next to other work. They are the best of 4 to 15 runs in turn. **Read their cycles as provisional**, with an error of about 5 %. Instructions change by less than 1 %.
- **Rust** means the release profile of cargo without a change (`opt-level=3`). `make program-speed` uses `opt-level=2`. That changes only `bodies` (1.55 times slower) and `orders` (1.12).
- **Programs:** the 17 pairs of [`make program-speed`](../verification-quality/program-speed.md), and `shapes` (traits, `dyn` and generic), `grid` (floats), `tasks` (channels and a lock) and `server` (TCP with small requests). The Rust side uses the standard library as a Rust programmer would, for example `BufWriter` and iterators. Both sides print the same. The programs of Liyana have 54 to 112 KB, and those of Rust 436 to 579.
- **A cause counts as proved** when a changed copy of the runtime, of the generated code, of `std` or of the program removes it and the number falls. Where I only have an idea, the text says so.
- **Average** is the geometric mean of the factors.
- **To repeat it:** `python3 scripts/ci/rust-comparison.py run --set speed-plan --profile release --statistic best` measures these 21 programs with the same settings of Rust. `--profile checked` is Rust with overflow checks. [Comparing with Rust](../verification-quality/rust-comparison.md) says how to read the numbers. Do not compare a factor of this page with one of another set or profile.

## Where Liyana Is Today

This is the state after the first plan and before the steps A, B and C.

| Program | Million instructions | Million cycles | Instructions, times Rust | Cycles, times Rust | Before the first plan | Cycles, times Rust with overflow checks | Peak memory, MB, Liyana / Rust |
|---|---|---|---|---|---|---|---|
| `sort` | 567 | 291 | 2.67 | **4.81** | 9.91 | 4.80 | 26.6 / 19.6 |
| `files` | 1,860 | 310 | 4.05 | **3.65** | 18.29 | 3.58 | 24.0 / 5.5 |
| `closures` | 268 | 67 | 1.81 | **2.74** | 5.32 | 1.57 | 1.7 / 1.6 |
| `tasks` | 1,517 | 831 | 2.36 | **1.99** | 3.73 | 1.80 | 1.7 / 1.5 |
| `groups` | 1,321 | 207 | 1.53 | **1.50** | 2.32 | 1.46 | 24.4 / 21.2 |
| `bodies` | 742 | 139 | 2.49 | **1.46** | 1.87 | 1.44 | 1.3 / 1.4 |
| `collatz` | 3,901 | 1,902 | 1.28 | **1.42** | 1.42 | 1.00 | 1.3 / 1.4 |
| `sieve` | 278 | 55 | 2.76 | **1.38** | 1.46 | 1.37 | 7.5 / 8.6 |
| `updates` | 395 | 53 | 1.91 | **1.37** | 1.72 | 1.06 | 1.4 / 1.5 |
| `words` | 1,082 | 207 | 1.15 | 1.18 | 4.00 | 1.25 | 16.8 / 14.5 |
| `orders` | 587 | 95 | 1.36 | 1.12 | 7.03 | 1.11 | 4.1 / 3.4 |
| `grid` | 847 | 142 | 1.35 | 1.05 | 1.12 | 1.09 | 50.3 / 37.5 |
| `server` | 3,011 | 1,798 | 1.05 | 1.00 | 1.33 | 1.01 | 2.0 / 1.6 |
| `shapes` | 683 | 233 | 1.15 | 1.00 | 1.00 | 1.00 | 1.9 / 1.8 |
| `mandelbrot` | 1,159 | 619 | 0.99 | 0.98 | 0.98 | 0.98 | 1.3 / 1.4 |
| `enums` | 697 | 95 | 1.15 | 0.98 | 1.00 | 0.98 | 1.3 / 1.4 |
| `maps` | 473 | 102 | 0.76 | 0.87 | 1.17 | 0.90 | 10.5 / 6.4 |
| `calc` | 1,226 | 191 | 0.89 | 0.85 | 1.75 | 0.84 | 1.4 / 1.5 |
| `json` | 418 | 65 | 0.80 | 0.71 | 3.29 | 0.74 | 1.7 / 2.0 |
| `trees` | 947 | 185 | 0.54 | 0.66 | 1.43 | 0.64 | 7.9 / 3.5 |
| `strings` | 686 | 108 | 0.65 | 0.65 | 2.28 | 0.65 | 2.0 / 2.0 |
| **Average** | | | 1.36 | **1.28** | 2.33 | 1.21 | 1.21 times |

Rust with overflow checks needs 1.06 times the cycles of Rust on average. Only `closures` (1.75), `collatz` (1.42) and `updates` (1.28) get slower. `tasks` changes from run to run.

**Linux** (arm64, a virtual machine, clang 18), in processor time: `closures` needs 2.8 times the time of Rust, `files` 1.7 and `groups` 1.3. I did not measure the others again. `shapes` was 12 % slower there after the step for enums, because LLVM 18 made two tests for each item where LLVM 23 makes one. That is corrected: 83 ms, as before ([#646]). Only 4 % more instructions came with it, so `make program-speed` cannot find such a loss. A unit test of the code generator looks at the optimized code of loops instead.

**Debug builds** need 1.26 times the cycles of a release build of Liyana, as an average of 17 programs. It was 5.4 times. Two are above 1.4: `closures` (2.9) and `enums` (2.0).

## The Causes of What Is Left

Also this table is from before the steps A, B and C. Each number is million cycles, of a trial that changes one thing. "Today" is from the same run as the trial, so it can differ a little from the table above.

| Program | Today | Cause, and the trial that shows it | Rust |
|---|---|---|---|
| `sort` | 295 | **The merge guesses.** Each step of the merge has a branch on the comparison. With random numbers, the processor guesses many of them wrong. The same merge sort written in Rust needs 235. A merge that chooses the index without a branch needs 189; with a merge from both ends at the same time, 132; with groups of four that are sorted without a branch, 115. One comparison before each merge, for lists that are sorted already, makes it 118. Without any check it would be 106, so the checks are the small part. | 62 |
| `files` | 315 | **A lock for each character.** `file_read_line` calls `fgetc`, which takes the lock of the file, although the function holds it already. It needs 193 of the 315 for reading alone. With `getc_unlocked` instead, the same program needs 173. The rest: writing the lines 71, and 40 in Rust. | 92 |
| `closures` | 69 | **A count with a branch** in `vec.count`: `if predicate(value) { total + 1 }`. The processor guesses many of them wrong. LLVM would add 0 or 1 instead, but the check for overflow is in the way. `count` that adds 0 or 1 brings the program to 53. **Lists between the steps** are the rest: the part with `filter_vec`, `map_vec` and `fold_vec` needs 36, and Rust without lists 14, or 29 with overflow checks. | 26; 45 with overflow checks |
| `tasks` | 1,136 | **Tasks sleep and wake up.** 60 % of the time is in the system. Rust with a channel of the same design (one lock and two conditions, all receivers wait at the condition) needs 672 instead of 504. Each value also goes through a table of its own next to the channel, and that costs another 265 in the Rust copy. Waiting in a loop for a moment before a task sleeps made it slower: 1,718 to 1,851. | 504 |
| `groups` | 221 | **The key is searched twice**, once by `map.get` and once by `map.insert`. A map has no function that changes a value in place. The Rust program uses `entry` and searches once. Written with a search for each part, it needs 202. The list also has two owners between `get` and `insert`. Without the questions about that, it needs 188. | 164 |
| `bodies` | 141 | **Rust knows the length.** It sees that the list has five items and unrolls the loops. When its `step` cannot see the length, Rust needs 142. No check matters with `clang` 23: without index checks Liyana needs the same. With `clang` 21 the program needed 284, see [step H](#what-changed-for-programs). | 96 |
| `collatz` | 1,903 | **The check for overflow**, and nothing else: without it 1,336. Rust with overflow checks needs 1,911. Two cheaper forms of the check brought nothing. | 1,337 |
| `sieve` | 56 | Three parts. **`count += 1` in a condition**, as in `closures`: 49 without the branch. **One owner:** the loop that writes asks its mark at each write, 13 instructions instead of 7: 47 without the question. **The check for overflow** in all three loops: 45 without it. Rust with overflow checks needs the same as without, so none of this is a decision. | 42 |
| `updates` | 54 | **The check for overflow**, and nothing else: without it 40. | 40; 51 with overflow checks |

`words` (1.18) and `orders` (1.12) are below the limit of 1.2, and I did not study them.

**Memory.** `files` needs 24 MB and Rust 5.5. `string.split` of the whole file makes 200,000 texts before the loop starts, and Rust looks at one line at a time. [Step G](#what-changed-for-programs) changed this. `trees` needs 7.9 MB and Rust 3.5, because a block has a header of 16 bytes. Later, [smaller nodes](ownership-optimizations.md#17-smaller-nodes-of-a-tree) brought it to 5.4 MB.

## The Next Steps

The gain is the change of the average over all 21 programs, in cycles on macOS. "Measured" means with a changed copy.

| # | Step | State | Size | Gain | Single programs, times Rust |
|---|---|---|---|---|---|
| A | `sort` merges without a branch ([#649]) | done | S, about 60 lines in `std/vec.aic` | −4 % | `sort` 4.8 to 1.9 |
| B | Reading a line takes the lock once ([#650]) | done | S, 3 functions of the runtime | −3 % | `files` 3.7 to 1.8 |
| C | `if c { n += 1 }` adds 0 or 1 ([#651]) | done | S in `std` (`vec.count`) and in the compiler | −2 % | `closures` 2.7 to 2.1, `sieve` 1.4 to 1.2 |
| D | A loop asks for the one owner only in its first turn ([#652]) | done | S, one pass of the code generator | −0.7 %, measured | `sieve` 1.2 to 1.0 |
| E | A map changes a value in place ([#654]) | done, as `map.update` | M, a new function in `std.map` | −1.2 %, measured | `groups` 1.4 to 1.1 |
| F | Values go through a channel without a second table ([#655]) | done, in the form "direct" | M, in the compiler, `std` and the runtime | −0.3 %, measured | `tasks` 5 to 6 % fewer cycles |
| G | A loop over `string.split` makes one part at a time ([#704]) | done | M, one pass of the analysis, the code generator and 1 function of the runtime | not measured for all 21; `files` −9 %, `words` −10 %, `strings` −6 % of the processor time | `files` 1.56 to 1.43, `words` 1.10 to 1.00, both in processor time |
| H | `sort` needs room for half of a long list ([#707]) | done | M, about 90 lines in `std/vec.aic` | none for the time: it saves memory | `sort` 1.67 to 1.63 in processor time, no clear difference; its peak memory goes from 25.9 to 14.4 MiB, and Rust needs 19.4 |
| I | `list[i].x += e` looks for the item once, and small functions of the runtime go into the program with `clang` 23 on macOS too ([#705]) | done | M, in the code generator and in the options of `clang` | 6 % fewer instructions for 17 programs with `clang` 23 | `bodies` 1.9 to 0.9 with `clang` 21, against `opt-level=2` |

A, B and C together: 1.28 to about 1.16. With D: about 1.15. With E: about 1.14.

What the finished steps changed, as the best of 12 runs in turn. Other programs ran at the same time (load about 17 on 14 cores). On a quiet Mac, the best of 80 runs is lower: `sort` 113, `files` 144, `closures` 51 and `sieve` 46 million cycles.

| Program | Million cycles, before and now | Million instructions, before and now |
|---|---|---|
| `sort` | 297 to 117 | 567 to 706 |
| `files` | 318 to 151 | 1,862 to 894 |
| `closures` | 68 to 52 | 268 to 278 |
| `sieve` | 56 to 48 | 278 to 278 |

On Linux (processor time, median of 9 runs), `sort` goes from 99 to 39 ms, `closures` from 21 to 16 and `sieve` from 21 to 18. I did not measure `files` there.

`sort` needs a quarter more instructions, because it computes each choice instead of guessing it. The 13 other programs of `make program-speed` have the same instructions as before, with a difference below 0.5 %.

E matters most for programs with long lists in a map. F matters for programs in which many tasks use one channel, and hardly for the average.

Step D came later. These are 60 rounds in turn on a Mac with little other work (load about 8 on 14 cores). Only five of the 17 programs of `make program-speed` get other code. The other twelve have the same.

| Program | Million cycles, best, before and now | Median | Million instructions |
|---|---|---|---|
| `sieve` | 46.0 to 39.7 | 50.7 to 45.2 | 278 to 233 |
| the loop of `sieve` that writes, alone | 40.5 to 33.9 | 43.3 to 37.8 | 243 to 198 |
| `sort` (15 rounds) | 115 to 113 | 118 to 115 | 706 to 568 |
| `bodies` (15 rounds) | 140 to 140 | 152 to 150 | 743 to 783 |
| `updates`, `words` (15 rounds) | no difference | no difference | no difference |

### Filling and changing a list

[The 11 pairs of an old comparison](../verification-quality/rust-comparison.md#the-pairs-of-an-old-comparison) needed 1.37 times the instructions of Rust with the same checks for overflow. The worst ones fill a list (`push`, `preone`, `one`) or write to it in a loop (`verify_updates`, `compound`). [#713] looked for the causes, with one small program for each phase in the life of a list, in million instructions. The cycles are factors, as the median and the middle half of 15 rounds in turn. Other programs used the Mac at the same time (load about 40 on 14 cores), so the instructions are the main result.

| Phase | Before | Now | Rust | Cycles, now / before | Cycles, now / Rust |
|---|---|---|---|---|---|
| Fill a list, with its size known | 822 | 621 | 383 | 0.58 (0.49 to 0.65) | 0.59 (0.47 to 0.69) |
| Fill it, and let it grow | 832 | 631 | 396 | 0.53 (0.49 to 0.54) | 0.56 (0.51 to 0.65) |
| Many lists with a few elements | 654 | 611 | 1092 | 0.83 (0.79 to 0.86) | 0.60 (0.53 to 0.66) |
| Take a snapshot, and drop it | 187 | 181 | 909 | 0.92 (0.88 to 1.02) | 0.23 (0.21 to 0.24) |
| First write while a snapshot is alive | 466 | 464 | 439 | 1.06 (0.97 to 1.16) | 0.98 (0.91 to 1.03) |
| `v[i] = v[i] + 1` in a loop | 498 | 437 | 439 | 0.80 (0.74 to 0.85) | 0.96 (0.92 to 0.98) |
| `v[i] += 1` in a loop | 499 | 438 | 438 | 0.83 (0.79 to 0.91) | 1.03 (0.99 to 1.08) |
| Fill a list, and keep a snapshot every 1,000 elements | 726 | 512 | 166 | 0.74 (0.72 to 0.84) | 2.02 (1.73 to 2.20) |

Rust has `opt-level=2` here. With `opt-level=3` it needs the same instructions, with a difference of 1 % at most. The cycles show no clear difference between before and now for the snapshot and for the first write behind it.

**Causes that are gone:**

- **Each push asked for the one owner and for the end of the buffer.** A push with room needed 21 instructions. A local list now remembers the answer from one push to the next, as it does for writes ([#622]). It needs 14, and 8 in Rust.
- **LLVM did not know the length of a list after a push**, because the runtime gave it back. So a later loop over all elements kept its check of the index. Now the generated code adds one itself, and the loop of `verify_updates` needs 7 instructions for an element and not 9, the same as Rust.
- **A push behind a snapshot in the same buffer** took a new reference and gave the old one back. The last program did this 2.95 million times, and now 3,800 times.

**What is no cause:** `v[i] = v[i] + 1` and `v[i] += 1` need the same instructions. A snapshot costs Liyana a counter, and Rust a copy. The first write behind a snapshot copies the list in both languages, for nearly the same price.

**What is left:** a push needs 14 instructions and 8 in Rust. Four of them handle the elements that were removed at the front, which the list counts in the word with its capacity. Two store the new end in the buffer, so that values with different lengths can share it. Two are for the mark. Rust stores its length and loads its capacity instead. Changing this means another form of the list. A push behind a snapshot still goes to the runtime each time, and the program for it needs two times the cycles of Rust, with less than half of the memory.

The pairs, Liyana / Rust, with 33 rounds in 3 batches, before and now in turn. The time is the processor time, as the median and the middle half:

| Program | Instructions, before | Now | Time, before | Time, now | Peak memory, before | Now |
|---|---|---|---|---|---|---|
| `push` | 1.98 | 1.40 | 1.17 (1.05 to 1.34) | 0.63 (0.58 to 0.72) | 0.71 | 0.70 |
| `one` | 1.72 | 1.32 | 1.73 (1.61 to 1.78) | 1.13 (1.01 to 1.19) | 0.97 | 0.97 |
| `two` | 1.50 | 1.22 | 1.52 (1.44 to 1.58) | 1.10 (1.02 to 1.16) | 0.98 | 0.98 |
| `preone` | 1.77 | 1.33 | 1.79 (1.72 to 1.89) | 1.16 (1.12 to 1.22) | 0.99 | 0.99 |
| `pretwo` | 1.52 | 1.21 | 1.58 (1.54 to 1.63) | 1.14 (1.08 to 1.17) | 1.00 | 1.00 |
| `verify_updates` | 1.28 | 1.00 | 1.14 (1.09 to 1.21) | 0.99 (0.97 to 0.99) | 0.94 | 0.94 |
| `compound` | 1.28 | 1.00 | 1.15 (1.11 to 1.20) | 0.99 (0.97 to 1.01) | 0.95 | 0.94 |
| `change_element` | 1.21 | 0.99 | 1.14 (1.08 to 1.21) | 0.98 (0.92 to 1.04) | 0.94 | 0.95 |
| `for_in` | 0.93 | 0.93 | 0.94 (0.90 to 0.99) | 0.97 (0.92 to 0.99) | 0.93 | 0.93 |
| `read_fields` | 1.07 | 1.06 | 1.15 (1.08 to 1.19) | 1.15 (1.08 to 1.18) | 1.01 | 1.00 |
| `pass_string` | 1.08 | 1.08 | 1.00 (0.96 to 1.04) | 1.04 (0.97 to 1.06) | 0.90 | 0.90 |
| average | 1.36 | 1.13 | 1.27 | 1.01 | 0.93 | 0.93 |

The time shows no clear difference for `for_in`, `read_fields` and `pass_string`, and their instructions did not change. All other pairs are faster. The lists allocate, copy and share as often as before: the counts of `--count-memory` are the same for the 11 pairs. In [`make program-speed`](../verification-quality/program-speed.md), `sieve` needs 36 % fewer instructions, `updates` 10 %, `bodies` 8 % and `closures` 6 %. No program needs 0.5 % more, and the size of the programs is the same.

### What changed for programs

- **A. Sort.** Equal items keep their order. A comparison that gives broken answers, such as `<=`, still ends and loses no item: a test tries each length up to 100. A list that is sorted already needs about the same cycles as before, and a list of 200,000 texts 15 % fewer. A comparison function with effects runs in another order than before, and `std` never promised one.
- **B. Reading.** A line still belongs to one reader. The standard input has the same change.
- **C. Count.** `n + 0` never overflows, so the panic comes at the same place. Only a literal moves out of the condition: a larger expression made a loop with a condition that is mostly false slower (29 to 38). A build with `--debug-info` keeps the branch, because a debugger shows each line that runs. A condition that is mostly false costs nothing: 40 million items with a true one in 1,000 need 46 million cycles, and 48 before, but a third more instructions. With a random condition they need 46 instead of 305.
- **D. One owner.** The first write of a loop still asks, and not the start of the loop. So a loop without a turn, or one that writes nothing, asks nothing and copies nothing. The question goes away after the first turn only when nothing in the loop can make another owner, and only for lists whose elements own nothing: the runtime can refuse the mark for the others.
- **E. Maps.** `map.update(m, key, first, change)` is new. `get` and `insert` do the same as before. The program `groups` uses `update` now, because the Rust program beside it uses `entry`. [The rules](../reference/maps-and-sets.md#change-a-value-in-its-place) say what happens when `change` panics, and in a map that threads share.
- **G. Loops over parts.** `for line in string.split(whole, "\n")` makes one line in each turn, because no other code can see the list ([rules](../reference/memory.md#value-semantics-of-collections)). The parts are the same as those of the list, and each is still a text of its own.
- **H. Sort in less memory.** A list of more than 512 elements needs room for half of them, and not for two more lists. A list that nothing else uses is sorted in its own memory, and a list in order comes back as it is ([rules](../reference/memory.md#value-semantics-of-collections)). The result and the order of equal elements are the same.
- **I. Changes of an item.** `list[i].x += e` still computes `e` first and then looks for the item, so a panic comes at the same place. LLVM writes two numbers next to each other with one instruction now. Before, `clang` 21 wrote one of them alone and then read both, and the processor waited each time. No operation with floats has another order.

Step G in numbers, from a quiet Mac: 11 rounds in turn after one for the warmup. The time is user and system time of the processor. A factor is the median of the factors of the rounds.

| Program | Time, before and now | Now / before | Times Rust, before and now | Peak memory in MiB, before, now and Rust |
|---|---|---|---|---|
| `files` | 47.0 to 42.8 ms | 0.91 | 1.56 to 1.43 | 23.4, 5.8, 6.0 |
| `words` | 68.9 to 62.3 ms | 0.90 | 1.10 to 1.00 | 16.6, 15.5, 14.6 |
| `strings` | 29.1 to 27.3 ms | 0.94 | 0.50 to 0.46 | 2.4, 2.2, 2.7 |

The last loop of `files` alone, which loads a text and goes through its lines:

| Lines | Bytes of the text | Longest line | Time, before and now | Peak memory in MiB: text loaded, no loop | with the loop, before | with the loop, now |
|---|---|---|---|---|---|---|
| 20,000 | 363,184 | 18 | 2.4 to 2.2 ms | 2.2 | 4.1 | 2.2 |
| 200,000 | 4,031,850 | 20 | 7.7 to 5.8 ms | 5.7 | 23.3 | 5.7 |
| 800,000 | 17,038,516 | 21 | 25.9 to 18.7 ms | 18.1 | 88.5 | 18.1 |
| 200,000 | 44,031,850 | 220 | 20.5 to 11.8 ms | 43.8 | 99.4 | 43.9 |

- **The loop adds nothing that grows with the text.** What stays is the text itself, and one part.
- **`files` writes and reads its file line by line before that.** These two parts need 2 MB for each size of the file, and have no change.

Step H in numbers. The program before had the list and two more of the same size at once. Now it has the list and a half, and a copy of the list only when the program uses the old one again. The Mac was busy with other builds, so the main result is the instructions and the peak memory, which do not depend on them. The time is the processor time of 11 rounds in turn: the median of the factors inside the rounds, with the quartiles.

| Program | Million instructions, before and now | Peak memory in MiB, before, now and Rust | Time, now / before | Time, times Rust, before and now |
|---|---|---|---|---|
| `sort`: 1,000,000 numbers | 495 to 512 | 25.9, 14.4, 19.4 | 0.95 (0.92 to 1.02) | 1.67 to 1.63 |
| the same, and the program reads the old list after it | 500 to 517 | 25.9, 22.1, 27.1 | 1.01 (0.98 to 1.04) | 1.63 to 1.63 |
| 1,000,000 numbers in order | 127 to 64 | 25.9, 10.6, not measured | 0.58 (0.51 to 0.61) | not measured |
| 200,000 texts | 547 to 540 | 23.5, 16.7, not measured | 0.93 (0.80 to 1.07) | not measured |
| 200,000 texts, old list still in use | 544 to 549 | 23.5, 21.3, not measured | 0.96 (0.93 to 1.12) | not measured |
| 200,000 records of 64 bytes | 528 to 506 | 52.2, 33.9, not measured | 0.91 (0.88 to 0.96) | not measured |
| 200,000 records, old list still in use | 531 to 529 | 52.2, 46.2, not measured | 0.96 (0.93 to 1.08) | not measured |

- **The time is about the same for a list that is not in order.** For `sort`, the quartiles are on both sides of 1, so this shows no clear difference. In a second program with numbers, the sort of a list that stays in use needed 2 % more time. Records out of use needed 9 % less. A list in order needs about half of the time.
- **1,000,000 numbers ask for 4 MB** beside the list, and 16 MB before. With the old list still in use they ask for 12.4 MB.
- **Short lists pay a little.** Each step is a call now. Lists of 2 to 50 numbers need up to 34 % more instructions when the program uses the old list again, which is 80 for a sort of 4 numbers and 260 for one of 8. Out of use, the old list is the second one, and lists of texts from 5 elements on need fewer instructions than before.

Step I in numbers, for the 17 programs of `make program-speed` in turn, as an average of all of them. Every program prints the same as before, and needs the same memory.

| `clang` | Rounds | Cycles, best, now / before | Instructions, now / before | `bodies`, million cycles, best | `bodies`, million instructions |
|---|---|---|---|---|---|
| 21 (Apple) | 9 | 0.95 | 0.98 | 284 to 139 | 701 to 602 |
| 23 | 15 | 0.98 | 0.94 | 143 to 141 | 787 to 535 |

The 15 rounds had more noise: single programs change by up to 8 % between two runs of the same code. So trust only the instructions of the second line. In 11 more rounds on a busy Mac, only `bodies` and `words` had clearly fewer cycles, by 9 and 11 %. The programs with the largest change of the instructions are `bodies` (−32 %), `groups` (−15 %), `strings` (−10 %) and `words` (−7 %).

`bodies` with another number of bodies, given as an argument, so that neither compiler knows it (7 rounds, million cycles, best):

| Bodies | `clang` 21, before and now | `clang` 23, before and now | Rust, `opt-level=2` | Rust, `opt-level=3` |
|---|---|---|---|---|
| 1 | 266 to 106 | 269 to 106 | 287 | 85 |
| 2 | 569 to 555 | 572 to 558 | 682 | 607 |
| 3 | 425 to 294 | 297 to 295 | 311 | 292 |
| 5 | 283 to 148 | 141 to 142 | 152 | 141 |
| 8 | 193 to 105 | 114 to 107 | 112 | 99 |
| 50 | 447 to 124 | 133 to 137 | 128 | 121 |

So with a length that nobody knows, Liyana needs at most 1.25 times the cycles of the faster Rust. The numbers of the bodies agree with those of Rust in each bit after each turn.

### Risks and acceptance

- **E. Maps.** *Risk:* low for the code. It is a new function that everybody has to know. It needs the runtime, so a package cannot have it. The user accepted `map.update(m, key, first, change)` on 2026-12-28.
- **F. Channels.** *Risk:* high: a lost wake-up stops a program forever. `each_value_of_a_channel_comes_once_and_ends_once` checks today's channels now, and has to pass for a new form too.

### What the trials of E and F showed

Both ran in copies of the runtime, on a quiet Mac, in turn with the programs of today. The numbers are medians.

**E. A map changes a value in place.** 15 rounds, in million cycles. `cells` changes one number in one of 100 lists with 1,000 numbers. `aliases` does the same, and now and then a second owner has the lists. `counts` adds 1 to an `Int`. In `fresh`, each key is new.

| Program | Today: `get`, change, `insert` | With `remove` before the change | The runtime remembers the last entry | A new `map.update` |
|---|---|---|---|---|
| `groups` | 210 | 326 | 210 | 164 |
| `cells` | 186 | 33 | 184 | 20 |
| `aliases` | 189 | 56 | 187 | 39 |
| `counts` | 152 | 551 | 150 | 169 |
| `fresh` | 163 | 178 | 166 | 161 |

- **The copy costs more than the second search.** After `get`, the list has two owners, so `list[i] = x` copies all of it. In `cells` that is 1.6 GB.
- **To remember the last entry brings nothing**, because the copy stays.
- **`map.update` moves the value out, changes it and puts it back.** The entry has to keep its place in the index of the map, with a mark. The first trial took it out of the index, and `counts` needed 374.
- **For a value without a heap block** the trial needs 11 % more than today, because it calls a function.

What is in the compiler now, in million cycles, as the best of 80 rounds in turn. No other build or test ran:

| Program | `get`, change, `insert` | `map.update` | Rust with `entry` |
|---|---|---|---|
| `groups` | 192 | 147 | 139 |
| `cells` | 181 | 18 | |
| `aliases` | 184 | 37 | |
| `counts` | 149 | 153 | |
| `fresh` | 150 | 144 | |

- **`groups`** needed 1.39 times the cycles of Rust, after other changes since the first table, and needs 1.04 to 1.06 times with `map.update`.
- **A counter needs 3 % more** than with `get` and `insert`, and not 11 % as in the trial. The second half does not write the key again, because its bytes are still in the entry.
- **No gain** in a map that threads share, and for a list of closures or `dyn` values. Both still copy.

**F. Values in the queue of the channel.** Cycles for one message with 32 bytes. "Before" is the runtime without the correction below. "Carry" is a trial that needs no change of the compiler. "Direct" is what it could be at best: one copy into the queue and one out of it, measured in C.

| Threads | Messages in flight | Before | Now | Carry | Direct |
|---|---|---|---|---|---|
| one, with its own channel | 64 | 118 | 124 | 138 | 95 |
| eight, each with its own channel | 64 | 11,521 | 407 | 152 | 101 |
| one sender and one receiver | 64 | 1,308 | 695 | 581 | 596 |
| 4 senders and 4 receivers at one channel | 64 | 15,293 | 15,205 | 12,054 | 11,230 |
| the same | 1,024 | 9,163 | 8,448 | 4,125 | 3,275 |
| the same, and each message waits for the one before | 1 | 20,721 | 20,818 | 20,481 | 20,330 |

- **`tasks`** needs 9 to 14 % fewer cycles with carry than now, in three runs of 60 rounds: 1,355 to 1,226, 1,369 to 1,248 and 1,546 to 1,331. In two more runs, while other programs used the Mac, there was no difference.
- **Carry is not worth it.** A thread that uses a channel alone pays up to 22 % more, and the value waits in a place of the thread between two calls of the runtime.
- **Direct is done.** `send` and `recv` call two new functions of the runtime. They copy the value once into the queue and once out of it. A value above 64 bytes gets a block of its own, and the queue has its address.

Cycles for one message with 32 bytes, now measured in programs with Liyana code on a quiet Mac:

| Threads | Messages in flight | Table and queue | Direct |
|---|---|---|---|
| one, with its own channel | 64 | 127 | 105 |
| eight, each with its own channel | 64 | 420 | 95 |
| one sender and one receiver | 1 | 10,330 | 10,410 |
| the same | 64 | 516 | 445 |
| the same | 1,024 | 462 | 259 |
| 4 senders and 4 receivers at one channel | 1 | 19,800 | 19,600 |
| the same | 64 | 14,940 | 10,410 |
| the same | 1,024 | 8,430 | 2,540 |

- **`tasks`** needs 5 to 6 % fewer cycles in three runs of 120 rounds: 984 to 933, 1,026 to 964 and 1,015 to 953 million. A rank test finds the difference in each run.
- **No size loses.** With 0 to 128 bytes and with a text in the message, one thread with its own channel needs 10 to 25 % fewer cycles.
- **The order of the fields in the slot of a channel decides.** The first version had the lock and the queue in two lines of the cache. Then one sender and one receiver with 1,024 messages in flight needed 1,390 cycles for a message, three times as many as before, because each core took both lines from the other one all the time. In one line they need 259.
- **One case is slower.** One task asks with `try_send` or `try_recv` in a loop without a pause, and one other task waits for it, with room for 1 or 2 values. 30,000 messages take 40 to 70 ms and took 20 to 40 ms before. The task that waits is faster now, so it finds the queue full or empty more often and sleeps. Such a loop is a mistake in most programs: `recv` and `recv_timeout` wait without work. With four such pairs at one channel the new way is 11 to 20 % faster, because a call that cannot succeed does not take the lock.

**A defect that these trials found is corrected.** All maps, messages and values behind a lock have a place in a table of the runtime. Each new one and each closed one changed the same word of the table, so tasks that share nothing waited for each other. Eight tasks that make and drop their own maps needed 100 times as long as one. Now each thread has up to 32 free places for itself. With eight tasks, the program needs 1.1 times the cycles of one for each map, and before 80 times. `tasks` itself may need 4 to 6 % more than before; the three runs are too different to prove it.

## What Stays Slower Than Rust

| Decision of the language | What it costs today | Who else pays it |
|---|---|---|
| Overflow stops the program | `collatz` 1.42, `updates` 1.37, a part of `closures`, nothing in most programs | Rust with `overflow-checks=on` |
| `filter_vec` and `map_vec` make a list | 36 million cycles in `closures`. Rust without lists needs 14, or 29 with overflow checks. | Rust with `collect` between the steps. The lazy `iter()` of Liyana avoids the list and has [a cost of its own](ownership-optimizations.md#5-closures-that-move). |
| `string.split` gives texts and not views | a block for each part. A loop directly over the call has only one of them at a time ([#704]). | Rust with `to_string` for each part. [Views were refused](ownership-optimizations.md#12-views-of-a-part). |

- **Leaving out proved checks does not change the first line.** A proved step has no overflow check ([#653]), but the slow steps of these two programs have no proof: nobody can prove that `3 * n + 1` stays in range in `collatz`, and the compiler does not know a limit for the numbers in the list of `updates`. So both stay at 1.4, as long as overflow stops the program. It helps loops with counters, such as `sieve`. That is less than the first plan said.
- **`sort` stays at about 2.** Rust uses years of work with `unsafe` code, and finds parts that are sorted already.
- **`bodies` stays at 1.5 against `opt-level=3`.** Since step I, LLVM knows the length of a list from a literal inside of one function. In `bodies` the list goes to another function that is not small enough to become a part of its caller. I know no change that is worth it for a list with a fixed length.

## What Is Faster Than Rust

- **Programs with many small texts, boxes and trees:** `strings` 0.65, `trees` 0.66, `json` 0.71, `calc` 0.85, `maps` 0.87. The reason is the allocator for small blocks ([#618]). A Rust programmer can choose another allocator too and then gets a similar gain. The advantage of Liyana is that every program has it.
- **Checked block sums stay experimental.** An early C trial took 108 million cycles with one check per block, 217 with a check per step and 49 without checks. The [Liyana experiment for #743](../../benchmarks/comparison/reductions/README.md) proves every prefix safe or replays checked additions from the unchanged sum. Long lists of small values benefited on arm64. Short lists and sums near a limit often slowed down, and code size grew on arm64 and x86-64. The compiler keeps the scalar loop.

## The Steps

The first plan. The gain is what its trial had measured before the work. Cycles are million cycles before the plan and today.

| # | Step | Issue | State | Gain in the trial | Cycles, before and today |
|---|---|---|---|---|---|
| 1 | Texts, numbers and JSON in the runtime | [#571], first part | done | −20 % | `words` 769 to 207, `json` 328 to 65, `strings` 433 to 108 |
| 2 | Writes to a file go through a buffer | [#617] | done | −5 % | `files` 1,675 to 310 |
| 3 | Prepared runtime and optimization across it | [#566] | done | −7 % | −3.6 % for 17 programs, because steps 5, 8, 9 and 10 had removed a part of the same cost |
| 4 | Debug builds optimize a little | [#566] | done | debug programs 4.8 times faster | 5.4 to 1.26 times a release build |
| 5 | An allocator for small blocks | [#618] | done | −17 % | `trees` 482 to 185, `calc` 502 to 191 |
| 6 | Channels wake only who waits; a read from a socket waits in the read | [#619] | done | −3.5 % | `tasks` 1,702 to 831, `server` 2,508 to 1,798 |
| 7 | `sort` merges between two lists | [#571], second part | done | −3.5 % | `sort` 600 to 291 |
| 8 | A `Box` with one owner ends the short way | [#620] | done | −1.5 % | in `trees` and `calc` |
| 9 | A callback borrows what its result cannot hold | [#621], decided in [#585] | done | −3 % | `closures` 130 to 67 |
| 10 | A local remembers that it is the only owner | [#622] | done | −2.5 % | `updates` 67 to 53, `bodies` 178 to 139 |
| 11 | `min` and `max` are instructions | [#566] | done | −0.3 % | `grid` 158 to 142 |
| 12 | JSON is read in one pass | [#571], third part | done | −2 %, *estimate* | `orders` 601 to 95, together with step 1 |
| 13 | A proved range needs no check | [#653], with the proofs of [#610] | done for overflow checks of `+` and `-` | −1.6 % | −1.4 % for 17 programs: `closures` 53 to 48, `sieve` 48 to 44, `calc` 197 to 188, `sort` 119 to 114 |
| 14 | An enum is as large as its largest variant | [#568] | done | −0.3 % | for memory more than for speed |

Two decisions belong to these steps:

- **A write to a file waits in a buffer** until `file_close`, `file_flush` or the end of the program ([rules](../io-filesystem.md#when-a-write-reaches-the-file)). Before, each write reached the system at once.
- **`sqrt` stayed a call** until step I. As an instruction it made `bodies` two times slower on arm64: LLVM then loaded two fields with one instruction right after one of them was stored, and the processor waited. With step H these two writes are one, so the instruction costs nothing.

Step 5 and step 10 reversed a "no" of [the earlier study](ownership-optimizations.md#decisions). *Candidate 11* kept a few free blocks and made `trees` slower. The allocator of step 5 does not call the one of the system for small blocks at all. *Candidate 10* expected only a small gain, because the check is one load and one compare. But the slow path behind it stayed in the loop, so LLVM had to load everything again after each write.

## What Did Not Work

- **A cheaper check for overflow in `collatz`.** A multiplication with a constant can compare the range instead of a second multiplication. LLVM makes the same number of instructions from it. When both arms of the `if` are computed and one is chosen, the program needs twice the instructions and 4 % more cycles.
- **Waiting in a loop before a task sleeps.** Fewer tasks sleep, but `tasks` needs more cycles and more time, with 5, 20 and 50 tries.
- **Telling LLVM that two lists never overlap.** For ten lists in a struct, LLVM finds this out itself with a test before the loop.
- **Telling LLVM that lists of different types never overlap.** Rust cannot promise this. For a sum in a field of a row, a value in a register would be 8 times faster. LLVM lost the marks on the way, because the generated code loads a list as a whole. It could work in a pass of `liyana` before LLVM. That is an idea without a proof, so it is not a step.
- **Leaving out index checks that are proved** ([#653]). Seventeen programs needed 2.9 % more cycles and 4.4 % more instructions on average: `enums` 97 to 128, `updates` 55 to 65, `sort` 120 to 127. The branch of the check tells LLVM the range of the index, and without it some loops get worse code. `sieve` and `closures` gained nothing from it.
- **Reserving the exact size of a list before a loop** ([#596]). For large lists it saves memory and no time. A list with 5 to 2,000 elements is different: with a `reserve`, the loop that fills it needs [25 to 67 % fewer cycles](ownership-optimizations.md#15-room-for-a-list-before-a-loop).

## Limits of These Numbers

- The trials show what is possible. They are not finished code.
- All programs are small, and I chose them. The average depends on the choice: without `sort` it is 1.19 today.
- `tasks` and `server` depend on the scheduler of the system. Read their factors with one digit.
- Cycles are from one processor. Linux has only time and instructions, from a virtual machine. `files` gains less from step B there: its library takes no lock for `fgetc` as long as a program has one thread.

[#566]: https://github.com/keaz/aicore/issues/566
[#568]: https://github.com/keaz/aicore/issues/568
[#571]: https://github.com/keaz/aicore/issues/571
[#646]: https://github.com/keaz/aicore/issues/646
[#649]: https://github.com/keaz/aicore/issues/649
[#650]: https://github.com/keaz/aicore/issues/650
[#651]: https://github.com/keaz/aicore/issues/651
[#652]: https://github.com/keaz/aicore/issues/652
[#654]: https://github.com/keaz/aicore/issues/654
[#655]: https://github.com/keaz/aicore/issues/655
[#704]: https://github.com/keaz/aicore/issues/704
[#707]: https://github.com/keaz/aicore/issues/707
[#713]: https://github.com/keaz/aicore/issues/713
[#585]: https://github.com/keaz/aicore/issues/585
[#596]: https://github.com/keaz/aicore/issues/596
[#610]: https://github.com/keaz/aicore/issues/610
[#617]: https://github.com/keaz/aicore/issues/617
[#618]: https://github.com/keaz/aicore/issues/618
[#619]: https://github.com/keaz/aicore/issues/619
[#620]: https://github.com/keaz/aicore/issues/620
[#621]: https://github.com/keaz/aicore/issues/621
[#622]: https://github.com/keaz/aicore/issues/622
[#653]: https://github.com/keaz/aicore/issues/653
[#705]: https://github.com/keaz/aicore/issues/705
