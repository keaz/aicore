---
name: liyana-best-practices
description: Review a Liyana change for correctness, compatibility and test coverage, or diagnose failing liyana check, build and test runs. Use on existing .liy code, including agent proposals.
---

# Review a Liyana change

## Establish the contract

Read the package entry point in `liyana.toml`, the affected public declarations and their callers.
In a managed checkout use the assigned MCP view and the combined review. Keep shell commands below
in an independent, single-writer project.

- Compare the old and new types, visibility, effects, capabilities, contracts and error variants.
  A stricter `requires` can break a caller even when its argument types still match.
- Distinguish an absent value (`Option[T]`) from an operation that failed (`Result[T, E]`). Check
  every `?` and early return for lost context or skipped cleanup. A fallback that turns bad input
  into a valid value needs a domain reason.
- Trace empty input, both edges of each range and non-ASCII text. Check the units of string
  indices. `string.byte_count` and `string.char_count` answer different questions. Check for
  overflow before evaluating arithmetic.
- For shared work, check what the combined revision changes outside the proposed functions.
  Require a test of the caller when two individually valid edits interact.

## A test that protects an API decision

An empty list has no first item. Zero is a valid item.

```liyana
import std.testing;
import std.vec;

fn first(values: Vec[Int]) -> Option[Int] {
    vec.get(values, 0)
}

#[test]
fn absence_differs_from_zero() -> () {
    let empty: Vec[Int] = [];
    assert(first(empty).is_none());
    assert_eq(first([0]).unwrap_or(-1), 0);
}
```

## Diagnose and verify

1. Capture the original failing command. `liyana check . --json` returns a diagnostic array.
   Inspect severity, code, span and related locations. Address the earliest causal error, then
   rerun. Use `liyana explain E1214` for an argument mismatch, substituting the actual code.
2. Reproduce the disputed behavior with a small regression test. Check that it failed for the
   expected reason before the fix. Keep its expected value independent of the implementation.
3. Run `liyana fmt --check` on changed source paths individually. Check the package, build its
   intended target and inspect `liyana test . --json` for the expected case names and counts. A
   successful run with no matching case gives no coverage of that path.
4. In the Liyana compiler repository, use its `AGENTS.md` and relevant Make targets. In another
   project use that project's gates. Report findings by impact, with the affected declaration, a
   reproducer and what remains unverified.
