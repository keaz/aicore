---
name: liyana-kiss-principle
description: Simplify Liyana control flow, nested conditionals, unnecessary wrappers or premature abstractions in .liy code while preserving the API and behavior.
---

# Simplify Liyana control flow

Write down the result for each boundary and the order of observable effects. Preserve these along
with the signature, contracts, ownership and failure behavior.

- Use an early return for exceptional input. Keep the normal result as the last expression. An
  `if` used as a statement ends in `;`.
- Use an exhaustive `match` for variants. Preserve the difference between `None` and `Err`. A
  fallback is appropriate only when the domain assigns it meaning.
- Inline a wrapper if it only forwards arguments and obscures the caller. Retain a boundary that
  owns a resource, names a domain rule, translates an error or limits capabilities.
- Prefer a concrete type until more than one implementation needs the abstraction. A shorter
  expression can still change overflow behavior or evaluate an effect twice.

## Example

These branches specify four ranges. The original score policy has no upper limit.

```liyana
import std.testing;

fn classify(score: Int) -> String {
    if score < 0 {
        return "invalid";
    };
    if score >= 90 {
        return "excellent";
    };
    if score >= 75 {
        "good"
    } else {
        "ok"
    }
}

#[test]
fn classifies_every_transition() -> () {
    assert_eq(classify(-1), "invalid");
    assert_eq(classify(0), "ok");
    assert_eq(classify(74), "ok");
    assert_eq(classify(75), "good");
    assert_eq(classify(89), "good");
    assert_eq(classify(90), "excellent");
}
```

For a private project, format the edited file with `liyana fmt` and run `liyana check . --json`
and `liyana test . --json`. For a managed draft, check the resulting proposal for unrelated
formatting changes before combined validation.
