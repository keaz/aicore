# How AICore Gets the Speed of Rust

*For the maintainer of AICore.*

Status: accepted by the user on 2026-12-26 with all recommendations. Item 2.40 of [the execution plan](execution-plan.md), whose Wave 6 has the steps. The numbers are measurements and trials of that day; nothing here was implemented then.

- [Answer](#answer)
- [How it was measured](#how-it-was-measured)
- [Where AICore is today](#where-aicore-is-today)
- [The causes](#the-causes)
- [The steps](#the-steps)
- [Before the first release](#before-the-first-release)
- [What stays slower than Rust](#what-stays-slower-than-rust)
- [What can be faster than Rust](#what-can-be-faster-than-rust)
- [The issues](#the-issues)
- [Limits of these numbers](#limits-of-these-numbers)

## Answer

**Yes for most programs. The language is not the main cause.** Over 21 programs, AICore needs 2.3 times the cycles of Rust. With changed copies of the compiler and the runtime, the same programs needed 1.5 times, and 1.2 times with an allocator of our own. Against Rust with overflow checks, which AICore always has, these are 1.4 and 1.2.

1. **The largest cause is the C runtime, not the generated code.** It searches texts, writes numbers, reads JSON and writes files in a slow way. About 440 lines of C bring the largest gain, and the language does not change.
2. **Three causes are in the compiler:** the runtime is a separate object, a callback takes its arguments instead of borrowing them, and a loop asks at each write if the list has one owner.
3. **Two causes stay by decision:** the check for overflow, and a list between two steps such as `filter_vec` and `map_vec`.
4. **Debug builds have the largest factor that people notice.** They need 5.4 times the cycles of a release build. With a prepared runtime this can be 1.1, and the build gets faster at the same time.

## How It Was Measured

- **Machine:** Apple M4 Max, clang 23.1.7, Rust 1.100.1, compiler of commit `2efa4857`, `aic build --release`. The main table and most trials ran with a load average between 2 and 5, and the trials for quicksort and for the steps 3, 9, 10 and 11 with up to 10. That changes cycles by a few percent. Each number is the best of 4 to 6 runs.
- **Rust** means the release profile of cargo without a change (`opt-level=3`). `make program-speed` uses `opt-level=2`. That changes only `bodies` (1.55 times slower) and `orders` (1.14).
- **Programs:** the ten pairs of [`make program-speed`](../verification-quality/program-speed.md) and eleven new ones: `words` (count the words of a text), `orders` (JSON of nested structs), `calc` (a parser with trees), `shapes` (traits, `dyn` and generic), `closures`, `groups` (a map of lists), `grid` and `bodies` (floats), `files`, `tasks` (channels and a lock) and `server` (TCP with small requests). The Rust side uses the standard library as a Rust programmer would, for example `BufWriter` and iterators. Both sides print the same.
- Seven of the new pairs are now in `benchmarks/speed/`. The other four are not: `shapes` and `grid` show nothing new, and the counts of `tasks` and `server` change by up to 54 % from run to run.
- **A cause counts as proved** when a changed copy of the runtime, of the generated code or of the program removes it and the number falls. Where I only have an idea, the text says so.
- **Average** is the geometric mean of the factors.

## Where AICore Is Today

| Program | Million instructions | Million cycles | Instructions, times Rust | Cycles, times Rust | Cycles, times Rust with overflow checks | Peak memory, MB, AICore / Rust | Size, KB, AICore / Rust |
|---|---|---|---|---|---|---|---|
| `files` | 8,346 | 1,675 | 16.88 | **18.29** | 18.35 | 20.0 / 5.4 | 74 / 460 |
| `sort` | 2,488 | 600 | 11.70 | **9.91** | 9.97 | 45.0 / 19.6 | 55 / 454 |
| `orders` | 3,580 | 601 | 8.13 | **7.03** | 6.96 | 4.5 / 3.4 | 91 / 578 |
| `closures` | 589 | 130 | 3.96 | **5.32** | 2.97 | 1.9 / 1.6 | 72 / 454 |
| `words` | 3,421 | 769 | 3.28 | **4.00** | 3.91 | 17.6 / 14.4 | 91 / 477 |
| `tasks` | 2,892 | 1,702 | 4.13 | **3.73** | 3.67 | 1.6 / 1.5 | 95 / 551 |
| `json` | 1,996 | 328 | 3.44 | **3.29** | 3.47 | 1.9 / 1.9 | 90 / 579 |
| `groups` | 2,403 | 365 | 2.44 | **2.32** | 2.27 | 24.4 / 21.1 | 74 / 455 |
| `strings` | 2,290 | 433 | 1.94 | **2.28** | 2.27 | 1.9 / 2.0 | 72 / 454 |
| `bodies` | 1,388 | 178 | 4.65 | **1.87** | 1.88 | 1.3 / 1.3 | 71 / 453 |
| `calc` | 3,225 | 502 | 1.79 | **1.75** | 1.72 | 1.4 / 1.4 | 72 / 454 |
| `updates` | 515 | 67 | 2.49 | **1.72** | 1.33 | 1.5 / 1.5 | 55 / 436 |
| `sieve` | 305 | 59 | 3.02 | **1.46** | 1.48 | 15.0 / 8.6 | 55 / 436 |
| `trees` | 2,979 | 482 | 1.46 | **1.43** | 1.40 | 7.7 / 3.5 | 55 / 436 |
| `collatz` | 3,901 | 1,897 | 1.28 | **1.42** | 0.98 | 1.3 / 1.4 | 53 / 436 |
| `server` | 3,810 | 2,508 | 1.32 | **1.33** | 1.38 | 1.8 / 1.5 | 113 / 507 |
| `maps` | 754 | 147 | 1.14 | 1.17 | 1.22 | 10.5 / 6.4 | 72 / 455 |
| `grid` | 982 | 158 | 1.56 | 1.12 | 1.22 | 50.3 / 37.5 | 73 / 472 |
| `shapes` | 683 | 232 | 1.15 | 1.00 | 1.00 | 1.9 / 1.7 | 73 / 473 |
| `enums` | 666 | 98 | 1.10 | 1.00 | 1.00 | 1.3 / 1.4 | 72 / 436 |
| `mandelbrot` | 1,159 | 622 | 0.99 | 0.98 | 0.99 | 1.3 / 1.3 | 53 / 436 |
| **Average** | | | 2.59 | **2.33** | 2.21 | 1.29 times | 0.15 times |

Rust with overflow checks needs 1.05 times the cycles of Rust on average. Only `closures` (1.79), `collatz` (1.45) and `updates` (1.29) get slower.

**Linux** (arm64, a virtual machine, clang 18): processor time is 2.28 times Rust on average, and instructions are 2.50 times without `tasks` and `server`. The order of the programs is the same, with one exception: `files` is 7.1 times slower and not 18, because a write to a file costs less there.

**Time of a build:** a release build needs 2.1 s for each of these programs, and cargo 0.13 to 0.64 s. In AICore, 1.6 s of it is the C runtime, which each build compiles again. `aic check` needs 0.09 s.

### Debug builds

| | AICore, debug | Rust, debug | AICore, debug, trial with `-O1` |
|---|---|---|---|
| Time of a build | 0.64 s | 0.11 to 0.25 s | about 0.3 to 0.4 s, *estimate* |
| Cycles, times the same build of Rust, average | 1.76 | 1 | 0.37 |
| Cycles, times the release build of AICore, average | 5.4 | – | 1.12 |
| `bodies`, times the release build | 53 | – | – |

The slowest against Rust are `bodies` (8.8), `tasks` (5.4), `files` (4.9), `closures` (3.4) and `calc` (3.1). A prepared runtime alone does not help `bodies`, because its time goes to generated code without any optimization. The load was 7 to 13 during this table, so read it with one digit.

## The Causes

The third column removes one cause after the other. Each number is measured, in cycles, times Rust. Where it says "allocator", the runtime used [the small allocator of step 5](#the-steps).

| Program | Today | Left when these causes are gone, one after the other | What is still left |
|---|---|---|---|
| `files` | 18.0 | 6.6 without a call of the system for each write; 4.9 with a faster `read_line`; 3.0 with faster texts and numbers; 2.0 allocator | 2.0. `string.split` makes a list with a text for each cell, and Rust looks at the line in place. That is likely and not proved. |
| `sort` | 9.9 | 4.8 with a merge between two lists instead of new lists at each step; 1.5 with quicksort and no check at all | The checks inside of `std` prevent code without branches. |
| `orders` | 7.0 | 2.0 with faster JSON and numbers; 1.9 allocator | The text of a nested struct is read again at each level: 49 % of what is left. |
| `closures` | 5.3 | 2.8 when callbacks borrow | Rust that makes the same two lists needs 1.6, and 1.9 with overflow checks. The last 1.5 has no explanation. |
| `words` | 3.9 | 2.8 with a faster search; 2.0 with faster `to_lower` and check of UTF-8; 1.8 with faster numbers; 1.3 allocator | 1.15 with optimization across the runtime |
| `tasks` | 3.7 | 2.0 without a wake-up when nobody waits | Waiting for the lock of the channel in the kernel: a third of the samples. The values of this program vary between 2.0 and 2.9. |
| `json` | 3.3 | 1.1 with faster JSON and numbers; 0.96 allocator | – |
| `groups` | 2.3 | 2.0 with faster numbers and f-strings; 1.5 allocator | 1.2 with optimization across the runtime |
| `strings` | 2.4 | 1.5 with a faster search; 1.4 with a faster check of UTF-8; 1.2 with faster numbers; 0.65 allocator | – |
| `bodies` | 1.9 | 1.5 without the question for one owner | Rust sees that the list has five items. When it cannot see that, it needs 1.5 too. |
| `calc` | 1.75 | 1.6 with optimization across the runtime; 1.3 with a short way to release a `Box`; 0.7 allocator | – |
| `updates` | 1.7 | 1.4 without the question for one owner; 1.0 without overflow checks | Rust with overflow checks needs 1.3. |
| `sieve` | 1.5 | 1.2 without overflow checks; 1.0 without index checks | – |
| `trees` | 1.4 | 1.3 with optimization across the runtime; 1.15 with a short way to release a `Box`; 0.5 allocator | A cell has 40 bytes, and 16 in Rust. Rust with cells of 48 bytes needs 7 % more cycles. |
| `collatz` | 1.4 | 1.0 without overflow checks | Rust with overflow checks needs 1.45. |
| `server` | 1.3 | 1.1 without a `poll` before each read | 1.06 with optimization across the runtime |

What the runtime does in detail:

- **Search:** `contains` and `split` call `memcmp` at each byte. `memchr` finds the first byte 8 to 16 at a time.
- **UTF-8:** each function that makes a text checks it byte by byte. Eight ASCII bytes can be checked at once.
- **Numbers:** the text of an integer uses divisions with 128 bits and a block of its own, also in an f-string.
- **JSON:** a string is read one character at a time, each field of a struct starts a new search from the front, and the encoder checks its own output again.
- **Files:** each `file_write_str` ends with `fflush`, so 200,000 lines are 200,000 calls of the system: 65 % of the time. `file_read_line` takes a lock for each character.
- **Channels:** each `send` and `recv` wakes a waiting task, also when nobody waits, and reads the clock.

## The Steps

The gain is the change of the average over all 21 programs, in cycles on macOS. Steps with the largest gain for the work come first. "Measured" means with a changed copy.

| # | Step | Size | Needs | Gain | Single programs, times Rust | Issue |
|---|---|---|---|---|---|---|
| 1 | Texts, numbers and JSON in the runtime | M | – | −20 %, measured | `orders` 7.0 to 2.0, `json` 3.3 to 1.1, `words` 3.9 to 1.8, `strings` 2.4 to 1.2 | [#571], first part |
| 2 | Writes to a file go through a buffer | S | [a decision](#before-the-first-release) | −5 %, measured | `files` 18.0 to 6.6 | [#617] |
| 3 | Prepared runtime and optimization across it | M | – | −7 %, measured | release build 2.1 s to 0.4 s; `calc` 1.75 to 1.6, `trees` 1.4 to 1.3 | [#566] |
| 4 | Debug builds optimize a little | S | 3 | debug programs 4.8 times faster, measured | all | [#566] |
| 5 | An allocator for small blocks | M–L | – | −17 %, measured; −12 % of the time on Linux | `trees` 1.15 to 0.5, `strings` 1.1 to 0.5, `calc` 1.3 to 0.7 | [#618] |
| 6 | Channels wake only who waits; a read from a socket waits in the read, without a `poll` before it | S–M | – | −3.5 %, measured | `tasks` 3.7 to about 2, `server` 1.27 to 1.13 | [#619] |
| 7 | `sort` merges between two lists | S | – | −3.5 %, measured | `sort` 9.9 to 4.8 | [#571], second part |
| 8 | A `Box` with one owner ends the short way | S | – | −1.5 %, measured | `trees` 1.4 to 1.15, `calc` 1.7 to 1.5 | [#620] |
| 9 | A callback borrows what its result cannot hold | M | – | −3 %, measured | `closures` 5.2 to 2.8 | [#621], decided in [#585] |
| 10 | A local remembers that it is the only owner | M | – | −2.5 %, measured | `updates` 1.7 to 1.4, `bodies` 1.9 to 1.5 | [#622] |
| 11 | `sqrt`, `min` and `max` are instructions | S | – | −0.3 %, measured | `grid` 1.15 to 1.05 | [#566] |
| 12 | JSON is read in one pass | M | 1 | −2 %, *estimate* | `orders` 1.9 to about 1.2 | [#571], third part |
| 13 | A proved range needs no check | L | [#610] | at most −5.5 %, measured without any overflow check | `collatz` 1.4 to 1.0, `updates` 1.4 to 1.0, `sieve` 1.5 to 1.2 | [#610] |
| 14 | An enum is as large as its largest variant | L | – | −0.3 %, measured with Rust | `trees` 7 %, half of its memory | [#568] |

One trial had the steps 1 to 11 together, without step 4: 1.24 instead of 2.33, and 1.49 without step 5. The gains above do not add up, because some steps remove the same cost.

### Risks and acceptance

The numbers are for `make program-speed` on the machine above. The other gates of `make ci` stay as they are, and no program of the test may get slower by more than 3 %.

1. **Texts, numbers and JSON.** *Risk:* low, no change of the language. Wrong results at the end of a text or for rare numbers are possible. *Done when:* `orders` needs at most 1,000 million instructions, `json` 700, `words` 2,100, `strings` 1,650 and `groups` 2,150; a test compares the old and the new functions with random texts, broken UTF-8, all lengths up to 64 and the smallest and largest numbers; AddressSanitizer passes.
2. **Buffered writes.** *Risk:* what a program promises to others. Data can be lost when the program is killed, and an error of the disk shows up later. *Done when:* `files` needs at most 3,300 million instructions; `file_close` reports an error of the last write; the end of a handle, a panic and the normal end write the rest; a read through the same handle sees the data.
3. **Prepared runtime.** *Risk:* medium. An old file in the cache would give wrong programs. The criteria of [#566] cover it. *Done when also:* the second release build of a small program needs at most 0.5 s and a debug build 0.4 s; `trees` needs at most 450 million cycles and `calc` 470. The targets for `strings` and `enums` in [#566] are reached already since [#565]. *Result:* −3.6 % cycles and −4.3 % instructions for the 17 programs of `make program-speed`, after steps 5, 8, 9 and 10, which had removed a part of the same cost. [Optimization across the C runtime](../llvm-backend.md#optimization-across-the-c-runtime) has the details.
4. **Debug builds.** *Risk:* a debugger shows fewer variables at `-O1`, and [#567] wants more of them. So this needs a look at [#567] first. *Done when:* the average of debug programs is at most 1.3 times the release build; stack traces name the same functions as today.
5. **Allocator.** *Risk:* the highest of all steps. The trial had a list of free blocks in each thread, and blocks of 16 to 512 bytes from one large region. It kept a block that another thread frees, so memory can grow when one task makes values and another one ends them. `tasks` went from 1.7 to 11.4 MB. *Done when:* blocks go back to their thread; `trees` needs at most 250 million cycles and `strings` 130; no program needs more than 10 % more memory; `make memory-soak` passes; builds for AddressSanitizer and leak checks use the allocator of the system; the gain exists on Linux too.
6. **Channels and sockets.** *Risk:* a lost wake-up stops a program forever. *Done when:* `tasks` needs at most 1,900 million instructions and `server` 3,300; ThreadSanitizer and the stress test for tasks pass; `server` is measured on Linux too, because the trial had this part only on macOS; the time limits of `recv` stay exact.
7. **Sort.** *Risk:* low. The criteria of [#571] about equal elements and broken comparisons cover it. *Done when:* `sort` needs at most 300 million cycles and 35 MB. The target of [#571], 3 times Rust, is not reachable with this step. It needs step 13 for the inside of `std`. `std.vec` cannot write `v[i]` in its own functions today: a program that does not import `std.vec` then gets `E2102`. The step has to repair that or use the functions behind it.
8. **The end of a `Box`.** The runtime takes the general way for shared values also when a `Box` has one owner. *Risk:* low. The order of `drop` and the limit for deep trees must stay. *Done when:* `trees` needs at most 410 million cycles; the tests with deep lists pass; no program leaks.
9. **Callbacks.** *Risk:* medium: the call, the closure and the adapter of a named function must follow the same rule, or a value ends twice. *Done when:* `closures` needs at most 75 million cycles, and the conditions of [candidate 4](ownership-optimizations.md#4-callbacks-that-only-read) hold.
10. **One owner.** *Risk:* high when it is wrong: a write would change another value. The mark must go away at each store to the local and at each new share of it. *Done when:* `updates` needs at most 55 million cycles and `bodies` 150; the memory fuzz makes shares inside of loops with writes.
11. **Math.** *Risk:* low. *Done when:* `grid` needs at most 150 million cycles; NaN, −0.0 and infinity give the same results as before. *Decided:* `sqrt` stays a call. As an instruction it makes `bodies` two times slower on arm64, also with step 10: LLVM then loads two fields with one instruction right after one of them was stored, and the processor waits.
12. **One pass for JSON.** *Risk:* low to medium: errors must name the same place as today. *Done when:* `orders` needs at most 110 million cycles.
13. **Proved ranges.** *Risk:* high when a proof is wrong. A second way to check it is needed. *Done when:* the checks of `count += 1` in a counted loop are gone, and `sieve` needs at most 50 million cycles.
14. **Enums.** The criteria of [#568] stay. It is worth more for memory and for the size of the code than for speed.

## Before the First Release

**No step has to be done before.** AICore gives right results today, and each step can come later without a change for programs. There is one exception, and it is a decision and not work:

**When does a write to a file reach the system?** Today each `file_write_str` does it at once, as a plain `File` in Rust does. Programs can rely on that, for example with a log that another program reads. A later change to a buffer could surprise them.

- **A: a buffer, written out by `file_close`, a new `file_flush` and the end of the program.** `files` gets 2.8 times faster without a change of the program.
- **B: stay as it is, and add a way to ask for a buffer.** Nobody is surprised, but few programs will ask.

**Decided: A.** The recommendation was to take A, and to write the promise into the documentation of `std.fs` before the release. The code can follow with step 2.

If there is a free week before the release, step 1 is the one to take: it has the largest gain, the smallest risk and no change of the language.

## What Stays Slower Than Rust

| Decision of the language | What it costs | Who else pays it |
|---|---|---|
| Overflow stops the program | up to 1.45 times in loops of plain arithmetic, nothing in most programs | Rust with `overflow-checks=on` |
| `filter_vec` and `map_vec` make a list | 1.6 times in `closures` | Rust with `collect` between the steps. The lazy `iter()` of AICore avoids the list and has [a cost of its own](ownership-optimizations.md#5-closures-that-move). |
| An index out of range stops the program | about 1.2 times in `sieve`, close to nothing elsewhere | Rust too, but its iterators need no check |
| Values are shared and counted | 1.3 times in loops with writes until step 10, then close to nothing | Rust with `Rc` |

- `sort` stays about 5 times slower until `std` can use proved operations. After that 1.5 is realistic. The rest is the algorithm: Rust uses years of work with `unsafe` code.
- `tasks` stays at about 2. I know where the time goes, but no trial made it better without doubt.
- `files` stays at about 2, as long as `split` gives texts and not views. [Views were refused](ownership-optimizations.md#12-views-of-a-part), and this alone does not change that.

## What Can Be Faster Than Rust

I looked for facts that AICore knows and Rust does not. Two ideas worked, and three did not.

**Worked:**

- **An allocator of our own** (step 5). Against Rust on macOS: `trees` 0.47, `strings` 0.53, `calc` 0.71, `maps` 0.80, `json` 0.91. On Linux in time: `trees` 0.61, `strings` 0.64, `json` 0.94. A Rust programmer can choose another allocator too and then gets a similar gain. The advantage of AICore is that every program has it.
- **Sums that check for overflow only once for a block.** In a loop without effects, the compiler can add a block of numbers without checks, and compute it again step by step when one of them is large enough to overflow. The result and the panic are the same. A trial in C needed 108 million cycles instead of 217 with a check at each step, and 49 without any check. Rust with overflow checks does not do this. It belongs to step 13, because it needs the same knowledge about loops.

**Did not work:**

- **Telling LLVM that two lists never overlap.** For ten lists in a struct, LLVM finds this out itself with a test before the loop. The program is as fast as Rust when the owner question and the index checks are gone (145 against 156 million cycles), and the extra facts add nothing.
- **Telling LLVM that lists of different types never overlap.** Rust cannot promise this. For a sum in a field of a row, a value in a register would be 8 times faster. LLVM lost the marks on the way, because the generated code loads a list as a whole, and the program did not get faster. It could work in a pass of `aic` before LLVM. That is an idea without a proof, so it is not a step.
- **Reserving the exact size of a list before a loop** ([#596]). `sieve` needs the same cycles with it. It needs 6.4 instead of 15.0 MB, which is less than the 8.6 of Rust. So for large lists [#596] and [#595] are worth doing for memory, and not for speed. A list with 5 to 2,000 elements is different: with a `reserve`, the loop that fills it needs [25 to 67 % fewer cycles](ownership-optimizations.md#15-room-for-a-list-before-a-loop).

## The Issues

**Extend:**

- [#571]: split it into step 1, step 7 and step 12. Step 1 does not need [#566]: the trial reached the targets for JSON and strings without it. The target for `sort` has to be 5 times for now.
- [#566]: add steps 4 and 11, and the new targets of step 3.
- [#568]: note that the gain in speed is about 7 % for trees. Its reason is memory and the size of the code.
- [#574]: after step 3 a small program builds in 0.4 s, so [#574] matters only for large ones. Objects for each package must keep the optimization across the runtime.
- [#596]: note that it saves memory and no time for large lists.
- [#610]: note the numbers of step 13, and the sums above.

**New:** buffered writes ([#617]), an allocator for small blocks ([#618]), wake-ups ([#619]), the end of a `Box` ([#620]), callbacks that borrow ([#621]) and one owner in a local ([#622]). Step 5 and step 10 reverse a "no" of [the earlier study](ownership-optimizations.md#decisions):

- *Candidate 11* kept a few free blocks and made `trees` slower. The allocator of step 5 does not call the one of the system for small blocks at all.
- *Candidate 10* expected only a small gain. After [#565] the check is still one load and one compare, but the slow path behind it stays in the loop, so LLVM has to load everything again after each write. With a mark in the local that path leaves the loop.

## Limits of These Numbers

- The trials show what is possible. They are not finished: the mark of step 10 is only right for the measured programs, and the allocator of step 5 has the fault that its risk names.
- All programs are small, and I chose them. The average depends on the choice: for the ten pairs of [#564] alone it is 1.84 today and 1.09 with all steps.
- `tasks` and `server` depend on the scheduler of the system. Read their factors with one digit.
- Cycles are from one processor. Linux has only time and instructions, from a virtual machine.
- The numbers with "allocator" on Linux are times, because the first count under Valgrind did not use it: Valgrind refused a region of 64 GB. A region of 4 GB worked.

[#564]: https://github.com/keaz/aicore/issues/564
[#565]: https://github.com/keaz/aicore/issues/565
[#566]: https://github.com/keaz/aicore/issues/566
[#567]: https://github.com/keaz/aicore/issues/567
[#568]: https://github.com/keaz/aicore/issues/568
[#571]: https://github.com/keaz/aicore/issues/571
[#574]: https://github.com/keaz/aicore/issues/574
[#585]: https://github.com/keaz/aicore/issues/585
[#595]: https://github.com/keaz/aicore/issues/595
[#596]: https://github.com/keaz/aicore/issues/596
[#610]: https://github.com/keaz/aicore/issues/610
[#617]: https://github.com/keaz/aicore/issues/617
[#618]: https://github.com/keaz/aicore/issues/618
[#619]: https://github.com/keaz/aicore/issues/619
[#620]: https://github.com/keaz/aicore/issues/620
[#621]: https://github.com/keaz/aicore/issues/621
[#622]: https://github.com/keaz/aicore/issues/622
