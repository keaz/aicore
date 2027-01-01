# Capacity of nested vectors

For a rectangular table whose dimensions are known and bounded, reserve the **number of rows** in the outer vector and the **number of cells** in each new row. The table in [grid](../../comparison/programs/grid.liy) includes the initial row and column for the empty strings.

```liyana fragment
let mut table: Vec[Vec[Int]] = vec.new_vec_with_capacity(a.len + 1);
for i in 0..=a.len {
    let mut row: Vec[Int] = vec.new_vec_with_capacity(b.len + 1);
    for j in 0..=b.len {
        row = vec.push(row, if i == 0 { j } else if j == 0 { i } else { 0 });
    };
    table = vec.push(table, row);
};
```

This is an explicit choice. A reservation changes `vec.vec_cap` and can fail before the first push. Check additions for overflow and bound both dimensions before allocating from external input. To handle failure, start empty and match the result of `vec.try_reserve`. Keep growing on demand when the final length is uncertain. The [decision on implicit reservation](../../../docs/prod-readiness/ownership-optimizations.md) still applies.

## Reusing an initial row

When every interior cell starts at zero, build one zero row of the right width beside the first row. For each remaining row the first write makes a private copy. The initial row stays unchanged. The [runner](measure.py) generates the complete functions for both languages.

```liyana fragment
for i in 1..=a.len {
    let mut row = empty;
    row[0] = i;
    table = vec.push(table, row);
};
```

The 2,001 × 2,041 example copies 32,656,000 bytes in 2,000 deliberate detachments. This replaces more than four million individual pushes of zeros. The bytes appear in `counts.copy` and the detachments in `counts.detach`. A copy to grow a vector would be a separate event under `vector_growth`. The extra initial row costs one row of storage while constructing the table.

## Why a few spare cells matter

At `5a013552` on arm64 macOS 27.2.1, the 2,001 × 2,041 table stored 32,720,352 logical bytes including the row descriptors. With growth, a row held 2,048 slots. Its 16,384 bytes of cells and 16-byte header occupied a 20 KiB block. With a reservation the row asked for 16,344 bytes, which fit in a 16 KiB block.

| AICore table | Requested bytes | Usable bytes |
|---|---:|---:|
| Growing rows | 32,865,568 | 41,046,016 |
| Reserved rows | 32,752,384 | 32,833,536 |

Reserving saved 113,184 bytes of capacity and 8,212,480 bytes of usable storage in total. In the full grid the runtime transferred 36,439,008 bytes during vector growth without reservations and zero with them. Neither of these two versions copied a shared vector. The row template uses the same final capacities as explicit reservation. At width 2,047 even the reserved row crossed the 16 KiB boundary. The exact gain depends on the allocator and width. [Issue #714](https://github.com/keaz/aicore/issues/714) tracks the cross-platform runs and CPU comparison.

For the same table on Linux arm64 with glibc 2.39, usable bytes fell from 32,881,584 to 32,752,384. After the growing table was freed, that process held about 0.4 MiB in the allocator. The reserved case still held about 31 MiB despite its in-use count falling below 11 KiB. In the row-template run the allocator held only 208,896 bytes after release. A smaller live table can leave more memory with the allocator. Check both measurements for the sizes and allocator used by your application.

In eleven rotating release rounds the original grid peaked at 48.61 MiB on macOS and 33.63 MiB on Linux. Both reservation and the template reduced the medians to 35.72 and 32.88 MiB, respectively. The template reduced median paired CPU time for all nine table widths on both hosts. Other builds were active, particularly on the Linux guest. See the issue for raw timing ranges.

## Repeat the comparison

Use the compiler built from the same source tree, Python 3.10 or later, clang and rustc on 64-bit macOS or Linux. Run the last command on an idle machine.

```sh
python3 benchmarks/memory/grid/test_measure.py
python3 benchmarks/memory/grid/measure.py target/release/liyana target/grid --prepare
python3 benchmarks/memory/grid/measure.py target/release/liyana target/grid --timing
```

- `--prepare` builds the original AICore and Rust programs unchanged. A second pair changes only the capacity at construction. A third reuses a zero row with copy-on-write in AICore and `Vec::clone` in Rust. Rust already collects the two input matrices from iterators with exact lengths. The generated programs stay in the output directory.
- Each phase runs in its own process. Matrix construction builds two 300 × 300 inputs and sums their entries. Product includes input construction, multiplication and the trace. The distance phase builds all 2,001 rows for prefixes of the same second string. The nine widths span the 8 and 16 KiB boundaries with and without the AICore header. The phases overlap and their peaks and times do not add up.
- The runner checks `2025000.0 1760` on each full run. Both languages report every cell for five small examples including empty inputs. A separate rolling row provides the final answers for the width sweep. [shared_rows.liy](shared_rows.liy) checks aliases, overwrites, empty rows, a failed reservation and cleanup under both the forced-copy and release leak checks.
- `--timing` runs uninstrumented release programs built at O3. AICore checks integer overflow and Rust wraps. Each case gets one warmup (round 0) and 11 measured rounds with rotating order. `samples.json` retains user and system CPU in microseconds, peak resident bytes from `wait4`, answers and load. A small parent process avoids inheriting Python’s memory peak on Linux. `summary.json` gives medians and ranges, pairing total CPU within each round for every ratio. The flat control alternates order. Both flat entries run the identical [push](../speed/push.liy) binary to show timing noise without changing growth.

## Read the storage measurements

`storage.json` holds two independent probes, excluded from timings.

- `counts` and `vector_growth` come from `liyana build --count-memory`. In particular, `transfer.copied_bytes` counts bytes moved by the runtime while growing a unique vector. `shared_copy` counts copies triggered by sharing. Internal copies by the system allocator are unknown. Rust has no equivalent counters here. Files named for individual AICore cases retain the full source-level reports.
- `drops` samples each dense matrix or table immediately before it is released. The C probe reads the outer vector and each numeric row at the last release. The Rust probe reads the corresponding capacities and pointers from live vectors. `logical` counts 24 bytes per row descriptor and 8 per live number. `capacity` includes spare slots. `requested` adds the 16-byte AICore header per allocation. `usable` sums the allocator sizes returned for the outer allocation and each row, including rounding. A pooled block uses its own size class.
- `rss_before` and `rss_after` are process resident bytes around a single drop. `used_*` and `reserved_*` are allocator-wide bytes in use and bytes held. On macOS these use Mach task info and malloc zone statistics. Linux uses `/proc/self/statm` and, on glibc 2.33 or later, `mallinfo2` with mapped blocks included in both totals. Allocator data include unrelated objects and metadata. Space retained for reuse can remain resident after a successful free. An unavailable measurement is `null`.
