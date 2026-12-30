# The Result Of S1: The Lexer And The Parser In Liyana

*For the maintainer of Liyana.*

S1 is the first part of [the port](port-plan.md) and the test of the whole plan ([decision](port-decision.md#when-the-port-stops)). This record has the numbers, what the port found, and the decision (`#671`).

**In short:** the lexer and the parser in Liyana write the same bytes as those in Rust for each entry of the corpus, without an exception. All measured ratios are below the limit of 3.0, on macOS and on Linux (both arm64). On x86-64 Linux the release build was wrong at first. It is corrected, and all pairs are [equal there too](#on-x86-64). For the corpus the new compiler is a little faster. For the five largest files it needs 1.7 to 2.7 times as long, and up to 2.8 times the memory.

## What Was Measured

- The reference is `liyana`, and the candidate is `aicc`, both from `b65388d1`. Since `#779` the candidate is called `liyanac` and is in `compiler/liyanac/`. This record keeps the name and the paths of its time.
- Both are release builds: `cargo build --release` and `liyana build --release`.
- The commands are `tokens` and `syntax`. `ast --json` has the results of later parts and belongs to S2 (`#680`).
- The corpus has 11,880 entries. All 23,760 pairs are equal: output, errors and exit code.
- The systems are macOS arm64 with 14 processors and Linux arm64 with 4 processors and 8 GB. The plan names `linux-x64` for a gate. It is **not measured** with a release build of the reference, [see below](#on-x86-64).
- `make port-gate` made the tables. Nothing else ran on the computer. [The plan](port-plan.md#the-comparison) describes the command.

## The Numbers

A ratio is the number of the candidate divided by the number of the reference. The limit is 3.0.

### The Whole Corpus

The middle one of three rounds. Four pairs run at the same time.

| System | Command | Reference | Candidate | Time ratio | Reference | Candidate | Memory ratio |
|---|---|---:|---:|---:|---:|---:|---:|
| macOS | `tokens` | 45.1 s | 39.9 s | 0.89 | 60,514 MB | 38,614 MB | 0.64 |
| macOS | `syntax` | 47.0 s | 43.4 s | 0.92 | 71,120 MB | 50,229 MB | 0.71 |
| **macOS** | **both** | 92.0 s | 83.4 s | **0.91** | 131,634 MB | 88,843 MB | **0.67** |
| Linux | `tokens` | 15.9 s | 12.7 s | 0.80 | 129,571 MB | 129,713 MB | 1.00 |
| Linux | `syntax` | 17.3 s | 15.1 s | 0.87 | 134,371 MB | 135,141 MB | 1.01 |
| **Linux** | **both** | 33.2 s | 27.8 s | **0.84** | 263,942 MB | 264,854 MB | **1.00** |

A time is the sum for all pairs, and the memory is the sum of their peaks. The memory ratio of the corpus on Linux says nothing: Linux reports at least 10.6 MB for each program here, the memory of the process that started it, and most programs need less.

Most entries are short: 10,119 of 10,275 single files have less than 10 KB. So these ratios show mostly how fast a compiler starts. For an empty file, on macOS, the candidate needs 2.5 ms and 3 MB, and the reference 3.0 ms and 5 MB. On Linux these are 0.6 ms and 1.1 ms.

### The Five Largest Files

They show how fast the lexer and the parser work. A time is the median of 21 runs, and nothing runs beside it.

| File | Bytes | Command | Time, macOS | Time, Linux | Memory, macOS | Memory, Linux |
|---|---:|---|---:|---:|---:|---:|
| `compiler/aic/libs/backend_llvm/src/main.aic` | 945,356 | `tokens` | 1.71 | 2.59 | 2.77 | 1.78 |
| | | `syntax` | 2.52 | 2.65 | 2.36 | 1.49 |
| `c63d84421a84f74a7fc5` | 837,859 | `tokens` | 1.76 | 2.57 | 2.48 | 1.34 |
| | | `syntax` | 2.61 | 2.70 | 2.37 | 1.84 |
| `cf22d96c4b8d4b3ad364` | 831,299 | `tokens` | 1.81 | 2.57 | 2.49 | 1.35 |
| | | `syntax` | 2.63 | **2.72** | 2.35 | 1.83 |
| `e1814fc116dc2465d5b5` | 555,694 | `tokens` | 1.74 | 2.50 | 2.57 | 1.43 |
| | | `syntax` | 2.50 | 2.44 | 2.10 | 1.35 |
| `61fa5f2e32970d085554` | 455,427 | `tokens` | 1.70 | 2.46 | 2.10 | 1.17 |
| | | `syntax` | 2.54 | 2.60 | 2.05 | 1.53 |

The longest run is `syntax` for the third file: 190 ms against 72 ms on macOS, and 210 ms against 78 ms on Linux. The first file is a part of the frozen compiler. The others are programs that tests make.

### The Size Of The Programs

| System | `aicc` | `liyana` |
|---|---:|---:|
| macOS | 1,979,344 bytes | 39,095,776 bytes |
| Linux | 2,147,880 bytes | 39,728,632 bytes |

The reference has all parts of the compiler, and `aicc` only the first two. So the two sizes cannot be compared yet.

### What The Numbers Say About S2

The limit of S2 is 2.0, for the corpus, `std` and the source of the candidate. The corpus is below it now. The large files are not: on Linux each time of the table above is over 2.0, and on macOS each time of `syntax` and each peak. No ratio of S1 is above its limit, so there was no profile, and the cause is not known. One part that is known is the size of two nodes of the tree: a statement is 4.8 times larger than in Rust, and an item 2.2 times (`#744`).

## What The Port Found

### In The Language And `std`

No gap stopped the lexer or the parser. Two gaps were closed before S1 started, because the plan named them:

| Gap | Issue | State |
|---|---|---|
| A thread with a larger stack, for deep programs | `#665` | closed |
| Read a value of a `Map` in its place, and keep a `Map` in a `Map` | `#666` | closed |
| A 128-bit integer in an enum makes each value of it large | `#744` | open |

### In The Rust Compiler

The comparison showed errors that no test had found:

| Error | Issue | State |
|---|---|---|
| `E0005` shows two backslashes for the one in the source, and an open string gives `E0006` twice | `#668` | corrected in `b1d363a3` |
| The digits of a number in an f-string have a wrong place in `ast --json` | `#663` | corrected in `f519bbff` |
| The compiler never ends for a form of another language without its closing bracket | `#670` | corrected in `6faac36d` |
| A match arm without a comma is refused before a pattern that starts with `(`, `-` or `..=` | `#670` | corrected in `2f1b5bb8` |
| A module can call a function of another module by its bare name without the `import`, also a private one. Only the module with `main` was checked. The result could be wrong, see below | `#762` | corrected in `b2c26a8f` |
| `check --trust --json` and `check --show-checks=all --json` took 270 s for a program with many calls. Both results were correct. | `#764` | [The compiler avoids repeated searches for integer bounds](../maintainer/implementation/effects-and-contracts.md#integer-bounds-in-large-reports-764) |
| The error for a name that starts with two underscores does not say what is wrong | `#763` | corrected in `0298c47b` (`E0011`) |

The missing check of imports could give a wrong result. When two modules had a public function `price`, and a third one called `price()` without an import, the imports of `main` decided which one ran. With both imported, the compiler took one of them without a message. Each module needs its own import now. No program in `std/`, `examples/` and `compiler/aicc/` had such a call, and one in the corpus had it, a real mistake in a program of a test.

### On x86-64

The first comparison with a release build on `linux-x64` came after the measurements, on GitHub for `b535eb92`. `tokens` was equal for all 11,880 entries. For `syntax`, `aicc` stopped without output for 3,061 entries. Two defects of the Rust compiler were behind the release builds for x86-64, and both are corrected. No part of `aicc` was wrong.

| Defect | Cause |
|---|---|
| A release build can stop on `linux-x64` | The compiler gave LLVM a program without the layout of the target. So a place on the stack for a value with a 128-bit integer got an alignment of 8, and later instructions needed 16. The parser has such a value for each field of a struct literal. |
| A release build of a large program for `macos-x64` fails | The optimizer makes tables with the distance to a text. After the division of the program into parts, the text could be in another object file, and macOS has no such distance. |

macOS arm64 and Linux arm64 gave no error, because arm64 allows these addresses. The numbers above are from before the correction.

With the correction (`e9cb9db4`) all 23,766 pairs of the 11,883 entries are equal on `linux-x64`. The step "Equal results of the two compilers" of the job "Linux Full Validation" shows it for each push. Its ratios:

| Inputs | Time ratio | Memory ratio |
|---|---:|---:|
| All pairs | 0.75 | 0.89 |
| 58 pairs from 100 KB | 1.96 | 1.16 |

These are not the numbers of a gate. The reference there is the `dev` build, which is slower than a release build, so the real time ratios are higher. On Linux arm64 the same step gives 2.03 for the large files, and `make port-gate` with release builds gives 2.44 to 2.72 for the five largest. The ratios on `linux-x64` are close to those of the same step on arm64, so nothing points to a ratio above 3.0 there, but nobody has measured it.

### Exceptions

The list of exceptions (`tests/port/exceptions.json`) is empty. The port stops when it needs more than 20.

Two differences are known, and no entry of the corpus shows them. Both belong to the diagnostics of `#676`:

- The reference writes a type `Fn[Int, Int]` in a message as `Fn(Int) -> Int`, and the candidate writes it as it is in the source.
- The candidate knows the reasoning only for `E1033`. No other code of the parser has one.

## The Reasons To Stop

[The decision](port-decision.md#when-the-port-stops) names three reasons to stop after S1:

| Reason | What S1 shows |
|---|---|
| The new parts are more than 3 times slower, and no planned change corrects that | No ratio is above 3. The highest one is 2.77 on macOS (memory) and 2.72 on Linux (time), each for one of the largest files. |
| Equal bytes need so many exceptions that the comparison proves nothing | There is no exception. |
| The work for both compilers delays corrections for users | No number shows this. A change of the lexer or the parser now needs the same change in `compiler/aicc/`: the correction of the match arm was one commit for both. |

## The Decision

**Continue.** The owner decided on 30 December 2026 that the port goes on with S2. This record shows none of the three reasons to stop. S2 starts after the tag `v1.0.0`, as [the plan](port-plan.md#phases) says. The frozen compiler in `compiler/aic/` was removed on the same day (`#672`).
