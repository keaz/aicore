# Which application changes are worth using?

The short-label store met its memory target. The batched builder met the CPU and memory targets on the reserved single-owner fill. Keep the existing typed JSON decoder. All three experiments are opt-in.

| Workload | Baseline | Candidate | Change |
| --- | ---: | ---: | ---: |
| Short labels, peak RSS | 28.781 MiB | 11.375 MiB | −60.5% |
| Mixed source locations, peak RSS | 40.312 MiB | 20.906 MiB | −48.1% |
| Typed JSON, CPU with an empty type marker | 37.934 ms | 38.401 ms | +1.2% |
| Typed JSON, CPU with a reused output vector | 37.857 ms | 45.397 ms | +19.9% |
| Reserved fill, CPU including reservation | 11.758 ms | 10.005 ms | −14.9% |
| Original reserved single-owner program, CPU | 10.818 ms | 8.418 ms | −22.2% |
| Original reserved snapshot program, CPU | 15.251 ms | 13.285 ms | −12.9% |

[Medians and raw samples for labels](packed_labels/RESULTS.md) · [JSON](typed_roundtrip/RESULTS.md) · [Vectors](reserved_fill/RESULTS.md) · [Reproduction](README.md)

The release compiler came from `1775e000`. The benchmark sources are at `704b16d2`. This Apple M4 Max ran macOS on ARM64 with background load. The 38 comparisons used 24 alternating pairs each, for 1,824 timed processes. Each comparison has its own baseline. Percentages compare the unrounded medians of the two sides. Absolute times can vary with host load. Each run record includes the load averages and source hashes. No default implementation changed.

## #765 · Pack labels that stay resident

Use [the packed collection](packed_labels/workload.aic.in) when many labels stay in memory and only some are retrieved. Keep the ordinary vector for frequent reads.

Side A reserves a vector and pushes 500,000 strings. Side B packs consecutive groups of up to 512 labels into byte pages with one end offset per label. A lookup checks the index and byte range, then validates the extracted text as UTF-8. There is no delimiter and no regeneration during reads. A partial final page holds the last 288 labels. The [inventory](packed_labels/run.json) records 977 retained pages, 500,000 end offsets and storage for 524,288 offsets. The ordinary vector has room for 524,288 strings.

* **Store** constructs the collection and sums byte lengths. The short labels run from `item-0` to `item-499999` and contain 5,388,890 bytes. The mixed input cycles through 16 repository paths and line numbers 1–40, retaining duplicates, for 14,856,142 bytes. Packing used 1.7% less CPU with short labels and 1.7% more with mixed lengths. The packed short case made 501,961 allocations against 500,006. Its advantage is the smaller retained representation. Temporary batches and page copies still cost work.
* **Scan** materializes all 500,000 labels in order. **Random** retrieves 500,000 labels with replacement from a fixed sequence. Each packed retrieval materialized one string. The [counted runs](packed_labels/counts.csv) show 500,000 more allocations than the packed store. Random reads alone took 9 ms on A and 15 ms on B for short labels. Mixed labels took 9 ms and 31.5 ms respectively. Whole-process CPU rose 26.1% and 90.7% respectively.
* The separate correctness run checked every retrieved value against the original vector. It included empty and repeated inputs, Unicode, embedded zeros, byte lengths 22–25, a 65,538-byte value, growth, incomplete pages, invalid indices, reversed ends and a byte range that splits a Unicode character.

## #766 · Keep the existing typed decoder

Neither [application alternative](typed_roundtrip/workload.aic.in) reached the 15% CPU goal. For 300 rounds of 200 records, the reference encodes the records, parses the resulting bytes and decodes them into typed values each time. The [original fixture](../speed/json.aic) and both alternatives returned 60,000. All four fields and every tag were checked outside timing.

* In `encode-parse`, A measures encoding and B measures parsing the wire text. They took 14.654 ms and 9.121 ms of CPU respectively. In the two decode comparisons A took 18.319 and 18.807 ms. Typed decoding was the largest component. Stage runs include process startup and preparing their inputs, so summing them overstates the cost of one round trip.
* In `marker`, B supplies `None` with the required vector type instead of a live vector. Both decode-only sides used 300,714 allocations. This variant won 11 of the 24 complete 200-record pairs. The small difference is within the observed spread. The `harness` row compares the unchanged fixture with the parameterized control.
* In `reuse`, B splits the array with `json.array_items`, decodes each entry, overwrites prior slots and removes surplus entries. On error it calls the typed vector decoder for the original diagnostic and path. Replacing the vector in the same branch that consumes it eliminated copy-on-write detaches. The [decode-only counters](typed_roundtrip/counts.csv) still show 360,715 allocations against 300,714, consistent with an additional temporary per record. The complete round trip lost all 24 pairs. Peak RSS rose from 1.969 to 2.000 MiB. At 20 and 2,000 records per batch, still totaling 60,000 records, CPU rose 19.5% and 20.9%. At 2,000 the RSS medians were 4.164 and 4.398 MiB.
* Tests check changing values at the same length, empty and shrinking batches, reordered and extra fields, missing and duplicate keys, escapes, Unicode, nested type errors, malformed input and invalid or out-of-range numbers. The runner also compares the wire bytes to an independent encoding. The public APIs provided no measured reason to replace the ordinary path.

## #767 · Batch large integer fills selectively

For large reserved vectors, consider [the block builder](reserved_fill/workload.aic.in). It initializes a 512-element scratch vector, overwrites every slot of each complete block, appends it and pushes the remainder in order. The comparison includes initialization, 7,812 block copies totaling 31,997,952 bytes and an extra 4,096-byte allocation. The single-owner control checked uniqueness 4,000,001 times against 24,205 for the block variant. These counts describe the work and do not isolate a single cause of the speedup.

* Rows beginning with `preone`, `pretwo`, `one` and `two` run the [unchanged programs](../comparison/programs) on A. On B only the fill loop is replaced. All four return 4,000,122. The `fill` rows use the same parameterized harness on both sides and stop before the edit. The block builder won all 24 reserved fill pairs at unchanged 32.094 MiB peak RSS. The alternative with eight checked pushes per loop saved 2.7% on this fill.
* The `phases` rows measure reservation, filling and the first write separately over 16 repetitions per sample. Reservation and the unshared first write were below millisecond resolution. With a snapshot the median per-pass fill changed from 6.156 to 4.000 ms, while the first shared write took 1.531 and 1.500 ms. Both snapshot programs detached once, copying 32,000,000 bytes for that edit. The unshared programs had zero detaches.
* The single-owner `preone` RSS median stayed at 32.0625 MiB. `pretwo` went from 62.594 to 62.609 MiB. Ordinary growth with one owner and a snapshot used 24.4% and 17.1% less CPU respectively with blocks, each with a 16 KiB increase in the median peak. This is a reason to measure before changing growth workloads.
* Scattered signed data at four million elements saved 14.6% CPU. Around 65,536 elements the results were mixed. CPU fell 5.9% just below the boundary, then rose 1.9% at it and 2.5% just above it. Keep simple pushes for small or irregular workloads. Tests compare every element before and after mutation, including each saved snapshot, at empty, single, partial-block, growth-boundary and full sizes.
