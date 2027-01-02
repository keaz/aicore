---
name: liyana-performance-best-practices
description: Measure and improve Liyana CPU time, throughput, allocation, copying or memory retention. Use for .liy hot paths, ownership reports and performance regressions in applications or libraries.
---

# Measure Liyana performance

## Establish a baseline

Choose representative input sizes and an independent correctness check. Record compiler version,
flags, platform, dependencies, workload and concurrency. Use the same inputs, warmup and
measurement window for both revisions. Alternate runs to reduce machine drift.

In a private project set `out` to a fresh writable directory outside the source tree. Use a
representative entry point. The following commands assume a runnable package.

```sh
liyana check . --report-ownership=full --json
liyana build . --release -o "$out/app"
liyana run . --release --count-memory --count-memory-output "$out/counts.json"
```

The ownership report locates possible costs and their callers. The instrumented run counts work
for this input. Time the ordinary release binary separately. Measure resident memory separately
too. In a managed checkout request a permitted isolated measurement from the operator if the
worker lacks these tools.

## Change one cost

For example, when only the first matching record matters, iterate directly over `string.split` and
return early. This lets Liyana process one part at a time. A list retained for later indexing has
different costs.

```liyana
import std.string;
import std.testing;

fn first_match(text: String, term: String) -> Option[String] {
    for line in string.split(text, "\n") {
        if string.contains(line, term) {
            return Some(line);
        };
    };
    None
}

#[test]
fn keeps_the_first_match_and_handles_a_miss() -> () {
    assert_eq(first_match("red\nblue\nblack", "bl").unwrap_or(""), "blue");
    assert(first_match("red", "bl").is_none());
}
```

Compare early hits, late hits and misses. Check that the change preserves order, errors and input
lifetime. Before adding concurrency, measure independent work, bound queues and account for
startup, cancellation and cleanup.

## Report the comparison

Run `liyana test . --release --json` alongside relevant regression cases. Report work completed,
sample counts, elapsed time, allocation and copy counts, and peak resident memory for each input.
For services include sustained throughput, p99 latency and memory after an equal cooldown. State
any tradeoff. Keep a change only when the measured benefit justifies it and the behavior still
matches.
