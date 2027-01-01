# Speed of whole programs

*For contributors to the compiler.*

`make program-speed` measures 17 programs, compares them with the numbers of the last version that a person accepted, and shows how many times more than Rust they need. It runs each night in a workflow of its own (`.github/workflows/nightly-speed.yml`), so that a loss of speed does not fail a run of the memory gates. It takes about a minute on a Mac. For a comparison with Rust under other settings, or before and after a change, use [the comparison with Rust](rust-comparison.md). The test is not a part of `make ci`: for the memory management, `make ci` has the [speed gate](memory-gates.md#speed-gate).

`benchmarks/speed/NAME.liy` and `benchmarks/speed/rust/src/bin/NAME.rs` do the same work in the same way. Both print a result at the end that depends on all of the work.

| Program | What it does | Instructions, times Rust | Cycles, times Rust |
|---|---|---|---|
| `collatz` | the longest Collatz chain: integers with overflow checks | 1.28 | 1.42 |
| `mandelbrot` | floating point numbers in loops | 0.99 | 0.98 |
| `maps` | inserts, reads and changes of a `Map`, next to a `HashMap` | 1.11 | 1.21 |
| `trees` | makes, reads and releases trees of `Box` | 1.46 | 1.41 |
| `strings` | splits, joins and formats text | 1.91 | 2.25 |
| `json` | reads and writes JSON, next to `serde_json` | 3.39 | 3.10 |
| `enums` | a small machine whose instructions are enums and structs in a `Vec` | 1.10 | 0.98 |
| `sieve` | a sieve in a `Vec[Bool]` | 3.01 | 1.39 |
| `sort` | sorts one million numbers | 11.7 | 9.99 |
| `updates` | changes each element of a `Vec` in its place many times, and adds them | 2.49 | 1.71 |
| `words` | counts the words of a large text and sorts them | 3.25 | 3.89 |
| `orders` | writes and reads JSON of nested structs | 7.95 | 6.19 |
| `calc` | reads formulas into trees of `Box` and computes them | 1.75 | 1.72 |
| `closures` | `filter_vec`, `map_vec`, `fold_vec`, `count` and `find` over a list of structs | 3.96 | 5.32 |
| `files` | writes and reads a file line by line, next to `BufWriter` and `BufReader` | 18.1 | 19.5 |
| `groups` | a `Map` whose values are lists | 2.34 | 2.28 |
| `bodies` | the planets of the sun: structs of floats in a list, changed in place | 2.58 | 1.21 |

The numbers are from an Apple M4 Max with clang 23.1.7 and Rust 1.100.1 with `-C opt-level=2`, on 2026-12-26. With `-C opt-level=3`, Rust needs a third fewer cycles for `bodies`, and the others change by less than 15%.

[How Liyana gets the speed of Rust](../prod-readiness/rust-speed-plan.md) has the cause of each factor above 1.2, and a plan. Before generated code read and wrote the elements of a `Vec` itself (#565), `enums` needed 3.68 times the cycles of Rust, `sieve` 7.09, `sort` 23.0 and `updates` 9.76.

## Results

The test works as the speed gate: it has the same four results, the same exit codes and options, and `LIYANA_REQUIRE_SPEED_VERDICT=1` has the same meaning. `scripts/ci/speed_gate.py` has what both share.

- **It fails** when a program needs 20% more instructions or, on macOS, cycles than the baseline in `benchmarks/speed.json`, or more than that. A loss of exactly 20% fails here, and passes in `make memory-speed`. It fails also when one of the two programs of a pair prints something else than `outputs` in that file, or does not compile or run.
- **It only shows** the factors to Rust, the size of each program and the time of its build. A new version of Rust changes the factors, and other work on the machine changes the time. On Linux, Cachegrind counts instructions only, so there the factor is one of instructions and says nothing about the time. The first build is slower, because it compiles the C runtime for all of them.
- **Another version of clang** than the one of the baseline can change each count. The test still compares, and its last line names both versions. When the counts moved because of clang, make a new baseline.
- `target/e8/program-speed.json` has all numbers, also after a loss. The nightly run uploads it as `program-speed-ubuntu-latest` and `program-speed-macos-latest`.

Two runs of one compiler differed by less than 0.5% in instructions and by less than 3% in cycles, with a load average between 11 and 16 on 14 cores. A baseline has the best of 80 runs, and the best of the first 12 can be about 6% above it.

## Baselines

`python3 scripts/ci/program-speed.py --record` writes the baseline of your processor (macOS). Do that when programs get faster, so that the next loss counts from there. When a loss is intended, say why in the commit.

Linux takes its baseline only from three reports of GitHub, as [the speed gate does](memory-gates.md#speed-gate). There is none yet, so on GitHub the test shows the numbers and ends with `SKIPPED`. To make one, or a new one:

1. Start the workflow three times for one commit, for example on a branch that nobody changes. Wait for the end of each run, because a new run stops an older one on the same branch.

   ```bash
   gh workflow run nightly-speed.yml --repo keaz/aicore --ref BRANCH
   ```

2. Get the three reports, and write the baseline from them:

   ```bash
   gh run download RUN_ID --repo keaz/aicore --name program-speed-ubuntu-latest --dir speed/1
   python3 scripts/ci/program-speed.py --accept speed/*/program-speed.json
   ```

3. Review the spread that the script prints, the versions of the tools and the difference of `benchmarks/speed.json`. Say in the commit why the numbers change.

The script measures nothing and only writes the file. It refuses reports with different versions of clang or `rustc`, with changed files, without all counts, or with counts that are more than 2% apart. Reports of two commits count together only when both have the same `src/`, `std/`, `Cargo.lock`, `Cargo.toml`, `speed_gate.py` and programs.

After that, give the step in `nightly-speed.yml` the variable `LIYANA_REQUIRE_SPEED_VERDICT`, as the step for `make memory-speed` in `nightly-fuzz.yml` has it.

## A new program

1. Write `benchmarks/speed/NAME.liy` and `benchmarks/speed/rust/src/bin/NAME.rs` with the same steps. Give both the same data structures, and let both print a number that depends on all of the work, or a compiler can leave it out. About 0.1 to 0.5 seconds is a good length.
2. Add what they print to `outputs` in `benchmarks/speed.json`.
3. Record new baselines. A baseline must have all programs, so first remove the old ones from the file. Keep their `targets`.
