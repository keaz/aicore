---
name: liyana-dry-principle
description: Remove duplicated validation, parsing or error handling across Liyana functions and modules. Use when multiple .liy callers repeat one rule but have distinct limits, effects or error contracts.
---

# Share one Liyana rule

Trace callers and compare their accepted inputs, error variants, ordering, effects and cleanup.
Identify which behavior must change together. Keep independent decisions at their call sites.

## Example

Both settings require a positive integer. Only a port has an upper bound of 65,535. A shared
parser can preserve that distinction.

```liyana
import std.string;
import std.testing;

fn positive(raw: String, field: String) -> Result[Int, String] {
    let value = string.parse_int(string.trim(raw))?;
    if value > 0 {
        Ok(value)
    } else {
        Err(f"{field} must be positive")
    }
}

fn parse_port(raw: String) -> Result[Int, String] {
    let port = positive(raw, "port")?;
    if port <= 65535 {
        Ok(port)
    } else {
        Err("port out of range")
    }
}

fn parse_timeout(raw: String) -> Result[Int, String] {
    positive(raw, "timeout")
}

#[test]
fn keeps_the_port_limit_local() -> () {
    assert_eq(parse_port("65535").unwrap_or(0), 65535);
    assert(parse_port("65536").is_err());
    assert_eq(parse_timeout("65536").unwrap_or(0), 65536);
    assert(parse_timeout("0").is_err());
    assert(parse_port("bad").is_err());
}
```

## Refactor without widening the API

1. Pin the original behavior of each caller with tests. Preserve existing typed errors and
   distinguish malformed input from a failed domain rule.
2. Start with a private pure helper. Promote it to a `pub fn` in a shared module only when another
   module needs it. Use a trait bound when different types genuinely need the same algorithm.
3. Keep resource acquisition and release visible to the owning caller. Recheck contracts, imports
   and transitive effects at every changed call site.
4. In a private project run `liyana check . --json` and `liyana test . --json`. In a managed
   checkout agree on one owner for the helper and any import edits. Submit the helper's proposal
   as a prerequisite and validate all dependent callers together.
