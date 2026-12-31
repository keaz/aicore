# Mixed generic predicates

[Issue #741](https://github.com/keaz/aicore/issues/741) asks whether a second
instantiation can change the work done on an ordinary String. In
[predicate.aic](predicate.aic), the same generic predicate handles text and
a packet that owns a channel sender. The application can observe exactly when
the last sender closes. All the calls infer their type arguments.

## Reproduce

Use a native Unix host with Python 3.10 or newer, Clang, `size` and the runtime
libraries needed for the requested sanitizers. From the repository root, run

```sh
cargo build --locked --release --bin liyana
study=benchmarks/memory/generic_predicates
python3 -B "$study/test_measure.py"
python3 -B "$study/measure.py" target/release/liyana target/predicate-study \
  --runs 21 --guards leaks asan tsan
```

Choose an unused results directory for each run. Set `LIYANA_STD_ROOT` when using
a compiler built against a different copy of the standard library. The default
guard checks for leaks. Use `--candidate path/to/aic` to compare a second
compiler on the exact mixed source with the same standard library. This
comparison requires matching full ownership reports and identical LLVM for
the fallback program. Compare builds from the same revision and toolchain.

## What is held constant

* **Alone** sends only String through the six generic functions. The sender
  exercises equivalent concrete functions, keeping the channel and its
  cleanup live in the same executable.
* **Mixed** instantiates each generic for both String and Packet.
* **Split** gives the ordinary indexed read, iteration and moved-vector
  predicate separate generic definitions. This source control estimates
  the benefit of different ownership decisions. It keeps every opaque call
  on the shared path.
* **Candidate**, when supplied, uses the mixed source unchanged. Compile
  both sides with the same native flags. The check also requires the same
  generated memory calls for each Packet body, modulo numbered helpers.

The alias case keeps an element in a local variable. The moved-vector case
rebinds the vector before reading it. Last use builds a fresh vector from
the shared text on each iteration. Transfer moves an independently created
String into a vector and consumes its final read in the predicate.

The driver checks six concrete generic bodies in Alone and twelve in Mixed,
Split and Candidate before inlining. The eight generic bodies in
[fallback.aic](fallback.aic) cover a captured callback, a foreign call,
an async function and an observable destructor. Each program must print its
expected results. The two destructors must print 7 twice before 42. The
sender must be live at the final read and closed on return, including after
joining a worker and recovering from a panic. The panic check matches both
source locations and diagnostics.

## Measurements

* `--release` builds supply the timed executables. `ir/` contains emitted
  LLVM and replayed optimized LLVM before link-time optimization. The
  summary counts static calls and invokes to runtime retain and release
  helpers there. Dynamic counts come from separate `-O 2 --count-memory`
  builds. The driver includes operations during unwinding, checks the
  allocation balance and requires any decrease in local retains to match
  the decrease in releases.
* Counted runs use 1,000 calls per ordinary mode. A timed process runs
  1,000,000 calls. After one warm-up per mode, each round shuffles the
  modes and alternates the program order. CPU includes user and system
  time. `times.jsonl` contains every process, including warm-up round zero.
  The printed values are medians with 25th and 75th percentiles.
* The preselected limit allows at most one extra body per eligible generic
  and no duplicate concrete instance. The whole program's native text may
  grow by at most 1% and at most 2,048 bytes, whichever is smaller.
  `budget.json` records the observed change. The benchmark reports
  timings without setting a machine-dependent speed threshold.
* Separate leak and sanitizer runs execute every ordinary and exceptional
  path. The driver checks for the leak diagnostic or sanitizer initialization
  symbol in the corresponding binary and rejects instrumented timing builds.
  The controls also compare local, owner and atomic counts for the
  alias, direct, by-value, sender and opaque cases. The complete ownership
  report must continue to identify unknown foreign behavior.

## Decision

Keep the shared conservative plan. The mixed program did more work on
ordinary String reads, and selecting a local plan recovered much of that
time. The same executable also got slower on the by-value control. The
experiment covered a narrow set of String predicates and gave no general
rule for every concrete type or callback. The change here adds the
benchmark and its tests. The compiler keeps its current behavior.

### Trial

The study used 2de22ddd994309981b539424dd7d8b7afd9c37c8 with the seven
source changes from [#738](https://github.com/keaz/aicore/issues/738).
The earlier revision and the #738 release compiler generated identical
reports, LLVM, executable bytes and runtime counts on these inputs.
The runs used Apple Clang 21.0.0 on macOS arm64 with `-O2`,
`-fexceptions` and full link-time optimization.

The candidate kept every existing symbol and parameter mode. It chose
different local borrows and last uses for the String bodies of `test_at`,
`test_items` and `test_moved` when a different instantiation could have
an observable final release. It left all Packet bodies alone. An eligible
definition needed a single unbounded type parameter, a vector, a known
read-only predicate, a scalar result and a closed set of checked callers.
The candidate checked the identities of helpers and callback targets.
Unknown callees, foreign calls, asynchronous work and observable drops
kept the original plan. The trial restored the enclosing plan after
generating each nested body. All syntax and type inference stayed the same.

### Recorded results

These 21 paired rounds timed only the generated release executables.
Split and Candidate had identical counts in all twelve checked modes.
The two rightmost columns compare Mixed with either of those variants.

Each CPU value is the median [25th, 75th percentile] in milliseconds.
Local counts show retains/releases for 1,000 calls, including setup and cleanup.

| Mode | Alone | Mixed | Split | Candidate | Mixed local | Split or Candidate local |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| at | 3.37 [2.57, 3.69] | 4.71 [3.56, 5.53] | 3.07 [2.63, 3.45] | 3.21 [2.73, 3.68] | 1,001/1,004 | 1/4 |
| items | 5.59 [5.11, 6.15] | 32.12 [30.60, 35.32] | 5.57 [4.97, 5.97] | 5.51 [5.03, 6.75] | 2,001/2,004 | 1,001/1,004 |
| alias | 2.76 [2.60, 3.60] | 2.83 [2.44, 3.16] | 2.91 [2.57, 3.25] | 2.84 [2.40, 3.31] | 1/4 | 1/4 |
| moved | 3.17 [2.64, 3.40] | 4.51 [3.87, 5.05] | 2.85 [2.37, 3.47] | 2.95 [2.58, 3.36] | 1,001/1,004 | 1/4 |
| value | 7.01 [5.82, 7.45] | 5.90 [4.78, 6.17] | 6.62 [5.57, 6.79] | 6.65 [6.37, 7.18] | 1,001/1,004 | 1,001/1,004 |
| last | 19.53 [17.35, 22.60] | 19.50 [18.61, 22.61] | 19.69 [17.60, 20.90] | 19.46 [17.29, 20.81] | 2,001/3,004 | 1,001/2,004 |
| transfer | 38.66 [33.12, 42.73] | 37.38 [34.32, 39.49] | 37.03 [33.94, 41.15] | 36.74 [33.24, 41.66] | 1,001/3,004 | 1/2,004 |
| opaque | 19.79 [18.44, 21.76] | 19.95 [17.84, 21.93] | 19.92 [17.45, 20.92] | 20.68 [17.87, 22.80] | 1,001/2,004 | 1,001/2,004 |
| direct | 2.95 [2.52, 3.33] | 2.92 [2.64, 3.26] | 3.02 [2.72, 3.38] | 3.25 [2.71, 3.52] | 1/4 | 1/4 |

| Case | Bodies | Retains in LLVM | Releases in LLVM | Text bytes | File bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Alone | 6 | 34 | 82 | 41,080 | 94,736 |
| Mixed | 12 | 40 | 94 | 43,332 | 111,344 |
| Split | 12 | 34 | 82 | 41,080 | 94,752 |
| Candidate | 12 | 34 | 82 | 41,080 | 94,752 |

Iteration went from 1,000 uniqueness checks to zero per 1,000 calls.
Owner and atomic operations matched for every case. The sender kept
6 owner retains, 8 owner releases and 3 uniqueness checks. The worker kept
2 owner retains and 6 owner releases as the local pairs fell by 1,000.
Unwinding needed two local releases instead of three because a matching
retain was removed. Every counted run balanced allocations and frees.
The candidate emitted no extra bodies and saved 2,252 bytes of native text
against a permitted increase of 433 bytes.

The by-value case kept exactly the same memory operations. Its median
paired CPU change was +20.1%. To check ordering effects, a second run
alternated ABBA and BAAB for 24 blocks, with two executions per arm in
each block. The by-value case was slower in 18 blocks, with median
paired change +11.9% [4.7%, 20.0%]. Indexing, iteration and the moved
vector were faster in every block, with median changes of −31.7%, −80.1%
and −33.4%. Allocating fresh text on each call gave no clear benefit.
These results leave the cause of the by-value slowdown open.

### Safety checks

The first trial changed the conservative ownership report. A second trial
preserved it but accepted a user-defined `get` wrapping a foreign call.
The final trial checked the resolved helper and its reachable calls.
The mixed report then matched byte for byte. The foreign control matched
on full reports, LLVM, operation counts and leak-checked output. The
captured, shadowed and indirect predicates also kept the original plan.

All 150 guarded runs passed across 18 independently checked leak, address
sanitizer and thread sanitizer binaries. They included the final sender,
joined worker, both caught panics and both observable destructors.
Forcing nested generation through up to ten deferred bodies preserved
the last-use plan of the caller and the next unrelated function.
A production version would need type-independent eligibility and a cost
model that also protects unrelated code in the same executable.

### Reproduce the helper guard

The separate [nested_get.aic](nested_get.aic) control calls a local
`get` immediately before and after a read. That function looks harmless
at the call site but reaches a foreign operation through an unsafe block.
With the same `study` variable and compiler as above, run

```sh
target/release/liyana build "$study/nested_get.aic" -O 2 --count-memory \
  -o target/nested-get
LIYANA_COUNT_MEMORY_OUTPUT="$PWD/target/nested-counts.json" target/nested-get
```

The program prints 42. On the measured revision the conservative build
had 3 local retains, 6 local releases, 2 owner retains and 4 owner releases.
Matching the helper by name alone produced 1 local retain and 4 local
releases despite the same output. Rejecting the unresolved or unsafe
path restored all four counts. This check needs the counters because
the output alone cannot distinguish those two implementations.

To repeat the trial, start from the Mixed source. Keep the full report
and all calling conventions shared. Collect checked callback targets
once for all candidate symbols, then reject each candidate that has a
missing target, an effect or an unverified helper. Check the reachable
body of `get` as well as those of named callbacks. Verify the lowered
iterator helpers resolve to `Vec::iter` and `LazyIter::next`. For an
eligible String instance only, recompute local borrowing without
the final-release requirement of other types. Reject changed argument
modes. Recompute last uses for the selected body, save the active plan
before each nested generation and restore it on return. Compare the
result with `--candidate` and the same standard library.

A separate stress test generated 1, 16 and 64 mixed predicates. The
corrected caller scan visited 1,040 functions once for the 64-predicate
case. Repeating that scan per candidate would visit 66,560 functions.
Both compilers emitted exactly 128 concrete predicate bodies.
Text fell from 54,332 to 35,484 bytes. The development compiler's
median call-plan wall time over five rounds was 38.64 ms [38.42, 55.75]
for the control, 114.44 ms [79.79, 119.04] for repeated scans and
65.48 ms [43.53, 70.05] for the corrected trial. These measurements
include scheduling noise. They cannot establish a release compiler
speedup.

### Recheck with the integrated runtime

A second run on macOS arm64 compared the release compiler built from
the `5fa14dec` tree with the #738 change applied to the same tree.
In this recheck the second compiler only shares immutable ownership
indexes. Both compilers use the conservative generic plan. The mixed
program emitted twelve bodies, contained 41 static retain calls and 90
static release calls in optimized LLVM, and used 43,732 native text
bytes. Reports, counts, generated LLVM and release binaries agreed for
the mixed and fallback programs. Optimized LLVM agreed after excluding
the module identifier with the input path. All 150 leak and sanitizer
runs passed.

The table compares the mixed and split **source** controls on this
runtime. Times are median CPU milliseconds per million calls with
the middle half of seven paired rounds in brackets.

| Mode | Mixed | Split |
| --- | ---: | ---: |
| Indexed read | 5.875 [5.746, 6.924] | 4.235 [3.931, 4.643] |
| Iteration | 8.355 [7.772, 8.711] | 7.798 [7.055, 7.815] |
| Moved vector | 6.084 [6.025, 6.401] | 4.090 [3.816, 5.027] |
| By value | 8.160 [7.910, 8.345] | 8.061 [7.707, 8.764] |

Splitting the generic removed 1,000 local retain and release pairs per
1,000 calls in the first three modes. It removed 1,000 uniqueness checks
during iteration. The relative timing of iteration changed considerably
with this runtime, so the earlier trial times apply only to that build.
This recheck confirms the extra reference traffic. The decision to keep
the existing compiler behavior stands.
