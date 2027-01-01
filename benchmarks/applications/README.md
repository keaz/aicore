# Application performance experiments

[Read the results and recommendations](FINDINGS.md) for the three application experiments.

These three opt-in studies use the existing language and public library. Each has its own workload and measurements. The [runner](measure.py) and [runner tests](test_measure.py) live here so all three use the same clock, memory counters and pairing rules. No experiment is built by default.

| Issue | Workload | Question |
| --- | --- | --- |
| [#765](https://github.com/keaz/aicore/issues/765) | [Short labels](packed_labels/workload.liy.in) | What does packing cost at construction and lookup? |
| [#766](https://github.com/keaz/aicore/issues/766) | [Typed JSON](typed_roundtrip/workload.liy.in) | Where does a round trip spend its time? |
| [#767](https://github.com/keaz/aicore/issues/767) | [Integer vectors](reserved_fill/workload.liy.in) | Can a builder reduce fill time and keep the first shared write correct? |

## Reproduce

Run from the root of this checkout on macOS or Linux with Python 3.10 or later and a release build of Liyana. The runner uses the Python standard library. No other language implementation is needed.

```sh
cargo build --locked --release
python3 -B benchmarks/applications/test_measure.py
python3 -B benchmarks/applications/measure.py --liyana target/release/liyana --out target/application-tests --test-only
python3 -B benchmarks/applications/measure.py --liyana target/release/liyana --out target/application-run --pairs 12
```

Use a fresh output path for each build. Add `--only packed_labels`, `--only typed_roundtrip` or `--only reserved_fill` for a single study. The last command runs correctness checks before taking measurements. Prefer a quiet machine. Each `workload.liy.in` is complete Liyana source. As with the [grid benchmark](../memory/grid/), only the opt-in runner writes compiler inputs in the output folder. Tracking new `.liy` programs directly would add inputs to the port corpus. The original fixtures and manifests stay unchanged.

The following commands exercise the compiled examples, independently of the timer, after a full run.

```sh
target/application-run/packed_labels packed short verify 500000
target/application-run/typed_roundtrip verify reuse 200 300
target/application-run/reserved_fill block pretwo 4000000 sequence verify
```

The first prints `5388890`, the second exits successfully after checking each field, and the third prints `4000122`. The vector checks cover the entire live value and its retained snapshot. To inspect a generated candidate, open the matching source such as `target/application-run/preone-block.liy`.

## What is measured

* Each side gets one warm-up process. Odd pairs run A then B. Even pairs reverse the order. Each timed child is a fresh uninstrumented release program. The runner checks exit status, stderr and the expected output every time.
* `os.posix_spawn` starts the executable directly. `os.wait4` reports that child's user and kernel time and peak RSS. Elapsed time includes launch and exit. All three process times are stored in microseconds. Peak memory is stored in bytes, with Linux's KiB converted to bytes. The tables show medians and the CPU range. CPU is the sum within each run before taking the median.
* Separate `-O 2 --count-memory` builds supply one complete counter report per side and case. Allocation counts cover the entire program including setup and arguments. Reallocation requests and copies are separate. Allocation traffic over time can exceed the memory retained at once.
* The raw pairs, counters and build metadata go into `results/<study>` under the output path. A table can be checked against its source hashes, case order, checksums, timing fields and counts with `python3 -B benchmarks/applications/measure.py --audit` for the checked-in data. Use the revision named in the run record for reproduction. The checked-in runs are from before the language got the name Liyana, so that revision has the command `aic` and the ending `.aic`. Only names changed in the runner since then.
