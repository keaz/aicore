# Checked block sums

**Keep the scalar compiler path on arm64 and x86-64.** In this experiment
long vectors of small values benefited from checking a group of 16 elements.
Short inputs and accumulators near a limit often regressed. Both alternatives
increased the object text and compiler CPU. The x86-64 results cover generated
instructions and size only. A default transformation would need a reliable
profitability test and native timing on that architecture too.

## Reproduce

Use a release `liyana` with matching `std`, Python 3.10 or later, Clang, LLVM
tools and Rust with the arm64 and x86-64 targets for the host OS. Run on a
64-bit Mac or Linux machine. From the repository root, for example on macOS,

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --locked --release --bin liyana
dir=benchmarks/comparison/reductions
python3 -B "$dir/test_reductions.py"
python3 -B "$dir/reductions.py" target/release/liyana target/reductions \
  --llvm-bin "$(brew --prefix llvm)/bin"
```

On Linux the targets are `aarch64-unknown-linux-gnu` and
`x86_64-unknown-linux-gnu`. Point `--llvm-bin` at the directory containing
`llvm-objdump`, `llvm-size` and `llvm-nm`. Run without Python's `-O`.
To separate verification from timing, run the last command with `--prepare`,
then `--timing` with the same compiler, sources and output directory.

The script writes the generated AICore programs, objects, disassembly, symbol
tables and `code.json` for both targets. The native run records host and source
digests in `build.json`, differential results in `cases.json` and
`boundaries.json`, checked additions in `counts.csv`, compiler cost in
`compiler.csv` and CPU samples in `samples.csv`. `summary.json` includes
the median and range of both nanoseconds per call and same-round ratios.

## What is safe to combine

[reductions.py](reductions.py) generates only sums over an immutable vector
reference with a local accumulator. All three AICore programs use the same
checked addition in `reduce.aic`. The candidates read a complete block only
when `n - base >= 16`. Starting at zero and advancing by 16 keeps `base`
in `[0, n]` and `base + 16` representable whenever it is evaluated. There
are no user calls, observable actions or writes to the input in these loops.
The speculative sum and mask use defined modular arithmetic in locals.

For element width `w` let `K = 2^(w-6)`. The bitwise OR of nonnegative
values below `2K` is below `2K` because that bound is a power of two. Any
higher bit in even one value fails the test.

- For signed elements OR the bit patterns of `x.wrapping_add(K)`. A mask
  in `[0, 2K)` limits every `x` to `[-K, K)`. Require the incoming sum in
  `[-2^(w-2), 2^(w-2))`. Every prefix of at most 16 terms then fits, even
  the lower extreme `-2^(w-2) - 16K = MIN`.
- For unsigned elements OR the elements themselves and require the incoming
  sum below `2^(w-1)`. The largest possible additional prefix is
  `16 * (2K - 1)`, below `2^(w-1)`. No prefix can decrease the sum.

Only a successful test commits the block. On failure `block` replays those
16 checked additions in order from the original accumulator. `suffix`
switches to checked additions for the entire remaining input. Both use
checked scalar tails. Checking just the final result would miss the first
overflow in `[MAX, 1, -1]`.

There is no source rewrite, compiler option or generic inference of purity.
[boundaries.aic](boundaries.aic) exercises early exit, writes through one
of two vector copies, a failing index and output before overflow. Each must
keep its ordinary control flow, alias behavior and panic site. Floating point,
128-bit operations, arbitrary indexing, mutations and effectful loops are
outside the candidate set.

## Results on 5a013552

The compiler and standard library came from the same revision. The host was
macOS 27.2.1 arm64 with Apple Clang 21.0.0, Rust 1.100.1 and LLVM tools
23.1.7. AICore used `--release -O3 --artifact obj`. Checked Rust used
`-C opt-level=3 -C overflow-checks=yes -C panic=abort`. The same driver
called each separately compiled object using a read-only vector descriptor
and checked every answer against a wider accumulator narrowed at each step.
Each group had a warmup and 11 measured rounds with rotating order. Other
builds ran on this host, so wall times and small differences are uncertain.

The 352 workloads cover both signs at 8, 16, 32 and 64 bits, lengths
0, 1, 15, 16, 17, 31, 32, 33, 257, 4,096 and 65,539, and four inputs.
They use zeros, small values, large spikes or a start near MAX. Signed spikes
cancel in pairs every 144 elements. An unsigned spike leaves the sum at MAX.

The following medians are process CPU nanoseconds per call including the
common driver. The two right columns show the median and range of each
candidate divided by scalar in the same round.

| Input | Scalar | Block | Suffix | Checked Rust | Block ratio | Suffix ratio |
|---|---:|---:|---:|---:|---:|---:|
| i32, 1 small | 2.08 | 3.03 | 2.83 | 2.83 | 1.46 (1.13–1.58) | 1.36 (1.10–1.43) |
| i32, 15 small | 10.81 | 13.58 | 14.02 | 8.63 | 1.28 (1.00–1.35) | 1.30 (1.06–1.39) |
| i32, 16 small | 11.69 | 7.83 | 6.42 | 6.13 | 0.67 (0.66–0.75) | 0.55 (0.54–0.67) |
| i8, 65,539 small | 65,875 | 13,750 | 15,813 | 67,313 | 0.19 (0.16–0.32) | 0.25 (0.18–0.33) |
| u16, 65,539 small | 40,625 | 12,750 | 12,438 | 33,938 | 0.34 (0.24–0.40) | 0.32 (0.25–0.38) |
| i32, 65,539 small | 36,813 | 16,938 | 16,438 | 31,813 | 0.46 (0.43–0.63) | 0.45 (0.43–0.73) |
| i64, 65,539 small | 36,938 | 20,688 | 20,813 | 37,000 | 0.56 (0.47–0.67) | 0.57 (0.48–0.86) |
| i32, 65,539 spikes | 33,125 | 17,625 | 43,313 | 31,938 | 0.52 (0.38–0.67) | 1.15 (0.89–1.50) |
| u32, 65,539 spikes | 32,250 | 42,188 | 42,188 | 34,563 | 1.27 (0.87–1.87) | 1.16 (0.98–1.50) |
| u64, 65,539 edge | 39,250 | 61,000 | 46,750 | 38,625 | 1.39 (0.83–1.84) | 1.20 (0.88–1.51) |

Across the eight types at length 65,539 the medians of paired ratios for
`block` and `suffix` were 0.41 and 0.36 for small values and 1.14 and
1.15 near MAX. At length one, across all inputs, they were 1.43 and 1.36.
A separate instrumented build counted 65,539 → 3 checked steps for both
candidates on small i32. Signed i32 spikes left 7,299 checks for `block`
and 65,539 for `suffix`. Near MAX both executed all 65,539 checks.

The 368 native cases include 208 overflows. Each AICore candidate matched
the scalar exit status, file, line, column, operator, type and panic text.
An independent trace verified the first failing index, including every lane,
overflow followed by cancellation and failures in the tail. Successful
results, including empty inputs at MIN and MAX, also matched checked Rust.
The trace hook is absent from all timed objects.

| Eight functions per object | Scalar | Block | Suffix | Checked Rust |
|---|---:|---:|---:|---:|
| arm64 Mach-O text bytes | 1,240 | 9,784 | 5,568 | 792 |
| x86-64 Mach-O text bytes | 1,238 | 10,038 | 6,246 | 512 |
| arm64 ELF text bytes | 1,140 | 9,260 | 5,204 | 792 |
| x86-64 ELF text bytes | 915 | 9,283 | 5,607 | 478 |
| Native compiler CPU ms | 114.7 (103–131) | 179.3 (170–213) | 174.2 (150–192) | 126.5 (119–137) |
| Native compiler wall ms | 286 (185–428) | 330 (204–559) | 470 (262–766) | 301 (209–388) |

These are object sections before linking. AICore includes a weak panic
handler and Rust references external panic code. Native compiler time
includes child processes and excludes driver linking. ELF and x86-64 were
cross-compiled only. In the arm64 i32 loop, `adds` and `b.vs` still guard
the replay. The grouped path uses `add.4s`, `orr.16b` and `addv.4s`.
On x86-64 the analogous code uses `paddd` and `por`, with `addl` and
`jo` for scalar checking. Vector arithmetic alone cannot justify the
additional code or predict the frequency of replay.
