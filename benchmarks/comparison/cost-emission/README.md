# Recording cost facts during LLVM emission

The normal compiler still reads LLVM. This experiment for #739 builds a
temporary compiler with both paths. It checks whether recording facts during
emission saves time for a full ownership report. The report, cost promises
and panic checks must all agree with [ADR 0004](../../../docs/adr/0004-cost-model.md).

## Reproduce

From the repository root on macOS or Linux, use the normal Rust build tools,
Python 3 and a clean standard library. The large case is the compiler in
`compiler/liyanac/` (`compiler/aicc/` before `#779`), as input only. A release build in a temporary directory
can take several minutes.

```sh
probe=benchmarks/comparison/cost-emission
python3 "$probe/test_trial.py"
cargo build --locked --release --bin liyana
python3 "$probe/trial.py" --reference target/release/liyana --large --runs 15 --output target/emission.json
python3 "$probe/report.py" target/emission.json
```

Use `--runs 0` to check equality without timing. Omit `--large` for a short
run. The default build copies the Rust sources, standard library, manifest,
lock file and documentation into a temporary directory. The hooks require
specific source matches and stop if the relevant code has changed.
`--trial` can reuse an instrumented executable from the same revision.
All measurement switches belong to that temporary compiler.

## What has to survive

The source alone misses generated drops, calls through wrappers, spills to
async frames, cleanup on a panic and operations on behalf of other calls.
The compiler queues instructions as strings. A source location or call
recorded before the last rewrite can have the wrong position, linkage or
callee. The recorder uses file, scope, line and byte column from the debug
builder. It decodes the final instruction as it enters the output buffer,
keeping byte ranges into that buffer. It reads the declaration and constant
prefix with the existing reader. It still needs the text for value flow and
the analysis of calls.

The typed module includes parameter names and types, address-taken functions,
vtable constants, direct and indirect calls, proof marks, returns and edges
between blocks. The end of a function resolves forward edges. Deferred
release blocks contribute references without charging a second time for the
outer release. Both paths use the same runtime table, trace, fixed point and
reporting code. No trace is attached to the user's program.

## Checks and measurements

* For each input, check the program and library profiles. Compare the
  unmodified compiler, the reader in the temporary build, both modules in
  one process and the isolated trial. Require identical JSON, other
  diagnostics and exit status. The comparison includes locations, unknown
  reasons, completeness and both the successful and failed promises.
* Fail closed on a module difference. In comparison mode use the reader's
  answer, record the difference and stop before timing. The fixtures also
  force disagreement on a cost promise and a separate panic check to test
  that path. A guard clears collected facts on every exit.
* Exercise `E1382`, `E1383`, `E1384` and `E1390`. Confirm the foreign and
  opaque calls still have different unknown reasons. Check for a proved call
  in the executable lowering, deferred cleanup and a real indirect call.
* Use fresh processes, one discarded warmup pair and alternating order. Both
  timed modes use the same optimized executable. Endpoint samples exclude
  phase timers and work counts. CPU is user plus system time. Wall time
  includes process startup. RSS is peak resident memory from `wait4`.
* Time the phases in a separate series. Emission includes attaching and
  writing metadata and writing code. The reader's source map is part of
  parsing. The trial obtains most locations directly during emission and
  only reads the prefix map during code writing. These nested intervals
  overlap. The parse interval in the trial is only the handoff to the trace.
* Compare simultaneous capacities at the end of emission and while reading.
  Count string and vector capacity and the occupied map entries. Exclude
  unused tree slots, the allocator's bookkeeping and unrelated compiler data.
  The reader builds its module after the generator drops the line buffers.
  The trial holds those buffers, the text, the module and the source map
  together. Use RSS separately for the process as a whole.

## Measurements on macOS arm64

The compiler source was `e3a2d977b8954998c00af3b37e06373b801458d7`. Both profiles of 17 inputs matched. All 37 generated modules agreed, including the extra lowerings for promises. Six injected disagreements selected the original reader. The reports matched the unmodified compiler too.

The first series used seven pairs. A second series repeated every check and used fifteen pairs. Other builds were active. Entries give the median and range. The percentage in the last column is the median change within pairs.

| Program | Pairs | Metric | Reader | Recorder | Change |
|---|---:|---|---:|---:|---:|
| Orders | 7 | CPU ms | 252.03 (242.66–254.60) | 249.32 (247.89–262.65) | -0.36% |
| Orders | 7 | Wall ms | 316.46 (270.45–337.05) | 321.16 (301.09–363.46) | +1.49% |
| Orders | 7 | Peak RSS MiB | 54.64 (54.03–54.94) | 54.98 (54.62–55.27) | +1.00% |
| Orders | 15 | CPU ms | 265.51 (252.95–269.09) | 261.36 (252.45–273.19) | -0.77% |
| Orders | 15 | Wall ms | 394.07 (316.03–483.67) | 418.40 (330.40–545.45) | +3.43% |
| Orders | 15 | Peak RSS MiB | 54.94 (54.23–56.42) | 55.17 (54.19–55.81) | +0.20% |
| Large | 7 | CPU ms | 4,682.76 (4,647.31–4,737.97) | 4,647.39 (4,575.38–4,676.66) | -0.73% |
| Large | 7 | Wall ms | 5,739.98 (5,171.16–6,093.02) | 5,550.77 (5,285.00–6,428.43) | -0.20% |
| Large | 7 | Peak RSS MiB | 376.70 (349.38–391.22) | 383.20 (369.19–390.23) | +0.51% |
| Large | 15 | CPU ms | 4,930.26 (4,568.58–5,318.72) | 4,930.72 (4,864.69–5,136.09) | -0.32% |
| Large | 15 | Wall ms | 6,631.78 (5,073.33–9,117.42) | 7,110.33 (6,189.58–14,370.65) | +3.86% |
| Large | 15 | Peak RSS MiB | 368.70 (338.77–390.73) | 367.55 (324.69–390.05) | +2.34% |

Median elapsed milliseconds from the separate fifteen-pair phase series on the large input follow. A handoff under one microsecond rounds to zero.

| Phase | Reader | Recorder |
|---|---:|---:|
| emit | 2,366.179 | 2,372.526 |
| debug attach | 128.698 | 131.299 |
| write code | 19.060 | 242.596 |
| debug write | 34.810 | 30.592 |
| parse | 296.984 | 0.000 |
| source map | 78.061 | 0.408 |
| trace | 142.052 | 144.880 |
| summaries | 19.975 | 19.980 |

The large program of these measurements was the first compiler in AICore, with 44,000 lines, which `#672` removed. It contained 2,619 functions, 28,227 blocks, 36,760 edges and 35,822 calls. 34,052 calls had a place in the source. The table below shows simultaneous buffer capacity in bytes.

| Observation | Reader | Recorder |
|---|---:|---:|
| End of emission | 137,692,665 | 154,465,024 |
| During reading or handoff | 64,553,157 | 61,924,755 |
## Decision

Keep the LLVM reader as the one source of cost facts. The trial eliminated
the final scan of function bodies, but the work moved into the last write
of each instruction. On the large input the median write step grew from
19 to 243 ms. The separate endpoint series showed less than one percent
paired CPU savings on either input. The second series had slower median
paired wall times on both inputs. The generator held another 16 MiB of
buffer capacity at the end of emission. Those results do not justify a
second decoder in the shipping compiler.

If the generator later keeps typed instructions through the last rewrite,
repeat this check with their existing typed operands. Changing the reader
would still need the same locations, unknowns and contract verdicts,
including the separate lowering for a panic promise.
