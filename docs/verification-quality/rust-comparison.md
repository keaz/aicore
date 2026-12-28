# Comparing with Rust

*For contributors to the compiler.*

`scripts/ci/rust-comparison.py` runs AICore programs next to the same programs in Rust, for a named set of programs and a named profile. The report says how each number was made. So two people get answers to the same question, and two reports that answer different questions are not compared.

It is no gate: a slower program does not make it fail, and CI does not measure with it. [`make program-speed`](program-speed.md) finds a loss of speed and has its own baseline.

```bash
python3 scripts/ci/rust-comparison.py list
python3 scripts/ci/rust-comparison.py run --set lists --profile checked
```

The report goes to `target/e8/rust-comparison/lists-checked.json`, or to the file of `--output`. `--aic FILE --std FOLDER` measures another compiler with its own `std`. The commit in the report is then the one of the script, and `compiler` has the checksum of the compiler.

## Which question do you ask?

A factor to Rust depends on two things that a single number does not show: the programs, and the settings of Rust.

| Profile | Rust | An overflow in Rust | Use it for |
|---|---|---|---|
| `checked` | `opt-level=3` | stops the program | how good is the code of AICore, when both do the same work |
| `release` | `opt-level=3` | wraps | what does a user get, next to an ordinary `cargo build --release` |
| `checked-o2` | `opt-level=2` | stops the program | the comparison of commit `2efa4857` |
| `program-speed` | `opt-level=2` | wraps | the factors that `make program-speed` shows |

AICore is always `aic build --release`, and an overflow always stops it. **With `release` and `program-speed`, a part of each factor is the price of this check, and no fault of the compiler.** The script tests each profile with a program that overflows, before it measures.

The check covers the code of the programs and their crates. The standard library of Rust is already compiled, so the setting does not reach most of it.

| Set | Programs |
|---|---|
| `lists` | 11 small loops over lists and texts |
| `program-speed` | the 17 programs of `make program-speed` |
| `speed-plan` | the 21 programs of [the plan for the speed of Rust](../prod-readiness/rust-speed-plan.md): these 17, and `shapes`, `grid`, `tasks` and `server` |

`benchmarks/comparison/manifest.json` has each program with its amount of work, what it prints, and where it comes from:

- **In the repository:** the 17 programs of `make program-speed`.
- **Only the Rust program written again:** `for_in`, `read_fields`, `change_element`, `push` and `pass_string`. Their AICore programs are the ones of the speed gate.
- **Both written again**, from the description of the earlier comparison: `verify_updates`, `compound`, `one`, `two`, `preone` and `pretwo`. Their results need not be the same as the earlier ones.
- **Recovered:** `shapes`, `grid`, `tasks` and `server` are the programs of the plan. They were not in the repository before.

## How it measures

- The programs run in turns: each round has each pair once, and the first side changes from round to round. One round before is a warmup. Its numbers are in the report, and they do not count.
- Each run is a process of its own, and its output must be right.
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

## Before and after

```bash
python3 scripts/ci/rust-comparison.py compare before.json after.json
```

Both reports must have the same set and programs, profile, method, machine, versions of clang and Rust, and sources. Otherwise the command names each difference and ends with 1. Only the compiler, `std` and the commit may differ. A new version of clang or Rust therefore needs a new "before".

A value of 0 in one of the reports gives no change: the command shows the values of both languages, writes "not compared" for this pair and metric, and gives no average for the metric. The other pairs and metrics keep their numbers. A report with a number that no measurement gives is refused as a whole, and the command names the pair and the metric. That is a negative number, `NaN`, an infinite one, or a factor that is not the one of its two values. `run` ends with such an error too, when a tool says such a number.

For each metric you see both values, the change and both factors. Three notes tell you when not to trust a change: "noisy", "not more than the noise", and "Rust changed, so the machine was different".

## Do both programs do the same work?

The output of each program depends on its work, so the right output is a first proof. A second one changes the work:

```bash
python3 scripts/ci/rust-comparison.py check-work --set speed-plan
```

It makes each number under `work` larger in both programs, such as the items of a list, and builds them again. Both must then print the same, and something else than before. One amount of work does not show in an output: how often `maps` changes its words. The command says so. The check does not prove that both take the same steps: a person must still read both programs. Run it after you change or add a pair.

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
