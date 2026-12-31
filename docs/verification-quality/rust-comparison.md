# Comparing with Rust

*For contributors to the compiler.*

`scripts/ci/rust-comparison.py` runs AICore programs next to the same programs in Rust, for a named set of programs and a named profile. The report says how each number was made. So two people get answers to the same question, and two reports that answer different questions are not compared.

It is no gate: a slower program does not make it fail, and CI does not measure with it. [`make program-speed`](program-speed.md) finds a loss of speed and has its own baseline.

```bash
python3 scripts/ci/rust-comparison.py list
python3 scripts/ci/rust-comparison.py run --set lists --profile checked
```

The report goes to `target/e8/rust-comparison/lists-checked.json`, or to the file of `--output`. `--liyana FILE --std FOLDER` measures another compiler with its own `std`. The commit in the report is then the one of the script, and `compiler` has the checksum of the compiler.

## Which question do you ask?

A factor to Rust depends on two things that a single number does not show: the programs, and the settings of Rust.

| Profile | Rust | An overflow in Rust | Use it for |
|---|---|---|---|
| `checked` | `opt-level=3` | stops the program | how good is the code of AICore, when both do the same work |
| `release` | `opt-level=3` | wraps | what does a user get, next to an ordinary `cargo build --release` |
| `checked-o2` | `opt-level=2` | stops the program | the comparison of commit `2efa4857` |
| `program-speed` | `opt-level=2` | wraps | the factors that `make program-speed` shows |

AICore is always `liyana build --release`, and an overflow always stops it. **With `release` and `program-speed`, a part of each factor is the price of this check, and no fault of the compiler.** The script tests each profile with a program that overflows, before it measures.

The check covers the code of the programs and their crates. The standard library of Rust is already compiled, so the setting does not reach most of it.

| Set | Programs |
|---|---|
| `lists` | 11 small loops over lists and texts |
| `original-2efa4857` | the 11 pairs of [the comparison of commit `2efa4857`](#the-pairs-of-an-old-comparison), with its own sources |
| `program-speed` | the 17 programs of `make program-speed` |
| `speed-plan` | the 21 programs of [the plan for the speed of Rust](../prod-readiness/rust-speed-plan.md): these 17, and `shapes`, `grid`, `tasks` and `server` |

`benchmarks/comparison/manifest.json` has each program with its amount of work, what it prints, and where it comes from:

- **In the repository:** the 17 programs of `make program-speed`.
- **Only the Rust program written again:** `for_in`, `read_fields`, `change_element`, `push` and `pass_string`. Their AICore programs are the ones of the speed gate.
- **Both written again**, from the description of the earlier comparison: `verify_updates`, `compound`, `one`, `two`, `preone` and `pretwo`. Their results need not be the same as the earlier ones.
- **Original:** the pairs of `original-2efa4857`, byte for byte. They have the same names as those of `lists`, and most of them are other programs. Never put the numbers of both sets next to each other.
- **Recovered:** `shapes`, `grid`, `tasks` and `server` are the programs of the plan. They were not in the repository before.

## How it measures

- The programs run in turns: each round has each pair once, and the first side changes from round to round. One round before is a warmup. Its numbers are in the report, and they do not count.
- Each run is a process of its own. It must end with 0, print the right output and write no error. The report has the expected output and the number of right runs for each pair.
- Instructions and cycles come from runs of their own, because the counter takes time too.
- A value is the median of 11 rounds. `--rounds`, `--warmups` and `--statistic best` change that. The report has the raw numbers of all runs in their order.

| Metric | Unit | What it is |
|---|---|---|
| `user_cpu` | seconds | the time of the processor in the program |
| `system_cpu` | seconds | the time of the processor in the system, for example for memory and files |
| `elapsed` | seconds | the time on the clock, with waiting |
| `peak_rss` | bytes | the most memory at one time |
| `instructions` | count | macOS: counted by the processor; Linux: by Cachegrind |
| `cycles` | count | only on macOS |

- **Start:** the report has the same metrics for an empty program, under `startup`. The other values include the start, and nothing is subtracted.
- **Noise:** a number has the mark `~` when the middle half of its runs is more than 5% apart. Then repeat it on a quiet machine.
- **Average:** the geometric mean of the factors, and only over a whole set. When one pair failed or was left out with `--skip`, there is none.
- **A time of 0:** a short program can end before the clock of the processor has moved. The report keeps the 0, but there is no factor and no average, because a 0 says nothing about either.
- **No number:** a metric that the machine cannot count is `unavailable`, with the reason. Linux also has no peak memory for a program that needs less than the script itself.
- The report also has the commit, the versions of the tools, the processor and the load, and a checksum of each source, of the compiler and of `std`. It has no local path and no name of a user.

## Two factors

The report and the output have two factors for each metric, and they need not be the same.

| Factor | How it is made | In the report |
|---|---|---|
| The median of the factors of the rounds | AICore / Rust in each round, then the median. Both programs of a round run one after the other, so a machine that gets slower changes it less. | `paired`, with the lowest and the highest round |
| The factor of both medians | the median of AICore / the median of Rust | `ratio` |

Use the first one to say how far AICore is from Rust, and say which one you give. When a round has a time of 0, there is no first factor. `compare` shows the second one, because it also shows the values that it comes from.

## The pairs of an old comparison

The set `original-2efa4857` has the 11 pairs of the comparison of commit `2efa4857` from 26 December 2026. They are in `benchmarks/comparison/original-2efa4857/`, exactly as they were measured. The programs of `lists` were written again before the old ones were found. All of its Rust programs and six of its AICore programs are other ones. For example, the loop of the old `compound` runs over `0..3000`, and the new one over `0..items.len`, which the compiler can prove in another way.

```bash
python3 scripts/ci/rust-comparison.py check-sources
python3 scripts/ci/rust-comparison.py check-work --set original-2efa4857
python3 scripts/ci/rust-comparison.py run --set original-2efa4857 --profile checked-o2
```

This works in a clean checkout, without another file. The profile `checked-o2` and the default of one warmup and 11 rounds are the settings of the old comparison. The old comparison used Apple clang for AICore. On a Mac with another `clang` first in the path, put `LIYANA_CLANG=/usr/bin/clang` in front of `run`. The report names the clang that it used. The programs are built with these commands, and the report has them too:

```text
liyana build NAME.aic --release -o PROGRAM
rustc -C opt-level=2 -C overflow-checks=yes NAME.rs -o PROGRAM
```

So Rust has no crate and no cargo here, as in the old comparison, and uses edition 2015, the default of `rustc`. Another profile changes only the two settings.

- **Do not change these files**, not even their layout. The list has the SHA-256 of each source, and `run` and `check-work` stop when one is different. A test also has a checksum of all 22 files together. A new program belongs in another set.
- **Where they come from:** the archive of the old comparison, which is not in the repository. The checksums are the ones that a later measurement of commit `7f4563f4` wrote down for its sources.
- **Compare only with the matching Rust program of the same run.** The old numbers come from another day, another load and other versions, so do not divide a new time by an old one.
- It is no gate, and the CI does not measure it. It has nothing to do with the baseline of `make program-speed`.

Two runs with these commands in a clean checkout, one after the other, on an Apple M4 Max with Homebrew clang 23.1.7 and Rust 1.100.1 on 28 December 2026. The load average was between 9 and 17 on 14 cores. Each number is AICore / Rust, the median of the factors of 11 rounds.

| Program | `instructions`, both runs | `peak_rss`, both runs | `user_cpu`, first run | `user_cpu`, second run |
|---|---|---|---|---|
| `for_in` | 0.93 | 0.93 | 0.99 | 0.99 |
| `read_fields` | 1.06 | 1.00 | 1.13 | 1.14 |
| `change_element` | 1.21 | 0.94 | 1.34 | 1.00 |
| `push` | 2.05 | 0.82 | 0.83 | 0.94 |
| `pass_string` | 1.09 | 0.90 | 1.01 | 1.02 |
| `verify_updates` | 1.28 | 0.94 | 1.14 | 1.26 |
| `compound` | 1.28 | 0.94 | 1.24 | 1.40 |
| `one` | 1.75 | 0.97 | 1.59 | 1.55 |
| `two` | 1.55, 1.56 | 0.98 | 1.51 | 1.52 |
| `preone` | 1.78 | 0.99 | 1.69 | 1.69 |
| `pretwo` | 1.57 | 1.00 | 1.59 | 1.54 |
| average | 1.37 | 0.95 | 1.25 | 1.25 |

Most of these times have the mark for noise, and the time of a single short program such as `change_element` can move by a third. The instructions and the memory do not. These are the numbers before the work of #713. [The plan for the speed](../prod-readiness/rust-speed-plan.md#filling-and-changing-a-list) has the later ones.

## Before and after

```bash
python3 scripts/ci/rust-comparison.py compare before.json after.json
```

Both reports must have the same set and programs, profile, method, machine, versions of clang and Rust, and sources. Otherwise the command names each difference and ends with 1. A report without one of these does not fit either, for example without the checksum of a source. That both print the same is no reason to compare them. Only the compiler, `std` and the commit may differ. A new version of clang or Rust therefore needs a new "before".

A value of 0 in one of the reports gives no change: the command shows the values of both languages, writes "not compared" for this pair and metric, and gives no average for the metric. The other pairs and metrics keep their numbers. A report with a number that no measurement gives is refused as a whole, and the command names the pair and the metric. That is a negative number, `NaN`, an infinite one, or a factor that is not the one of its two values. `run` ends with such an error too, when a tool says such a number.

For each metric you see both values, the change and both factors. Three notes tell you when not to trust a change: "noisy", "not more than the noise", and "Rust changed, so the machine was different".

## Do both programs do the same work?

The output of each program depends on its work, so the right output is a first proof. A second one changes the work:

```bash
python3 scripts/ci/rust-comparison.py check-work --set speed-plan
```

It makes each number under `work` larger in both programs, such as the items of a list, and builds them again. Numbers under `also` change with it, such as the index of the last item. Both must then print the same, and something else than before. One amount of work does not show in an output: how often `maps` changes its words. The command says so. The check does not prove that both take the same steps: a person must still read both programs. Run it after you change or add a pair.

## Add a pair

1. Write `benchmarks/comparison/programs/NAME.aic` and `benchmarks/comparison/rust/src/bin/NAME.rs`. Use the same steps in both, and write the Rust program as a Rust programmer would. Print a result that depends on all of the work.
2. Add it to `cases` in the list, with its work and its output, and to a set. A set with another program is another set: old reports of it do not fit any more. So give a new collection a new name.
3. Run `check-work` for the set, and `python3 scripts/ci/rust_comparison_tests.py`.

## A repeated run

The set `lists` with the profile `checked`, twice with the same compiler on an Apple M4 Max on 28 December 2026. Other work ran at the same time, with a load average of about 18 on 14 cores. So this shows how far two runs are apart, and it is no measurement of the speed.

| Metric | AICore / Rust, average of the first run | Average of the second run | Largest change of one AICore program |
|---|---|---|---|
| `instructions` | 1.32 | 1.33 | 1.0% |
| `peak_rss` | 0.94 | 0.94 | 0.5% |
| `cycles` | 1.19 | 1.16 | 16.0% |
| `user_cpu` | 1.25 | 1.26 | 9.8% |

`compare` said that both have the same compiler, and gave each change the note "not more than the noise". Instructions and memory hardly change on a busy machine. Read times and cycles only from a quiet one.
