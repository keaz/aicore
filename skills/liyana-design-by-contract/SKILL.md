---
name: liyana-design-by-contract
description: Design, test and troubleshoot Liyana requires, ensures, invariant and decreases clauses. Use for caller obligations, postconditions, state transitions, runtime contract failures and proof diagnostics in .liy code.
---

# Specify Liyana contracts

- Use `requires` for a condition callers must establish. Validate external values first and return
  a recoverable error for bad input. A violated precondition can stop the program.
- Use `ensures` to relate `result` to the arguments on every return path. Include early returns
  and `?`. For an in-place update, use `old(expression)` to name an entry value.
- A struct `invariant` must hold when constructed and after mutation. A loop invariant must remain
  true through each iteration. Use `decreases` for a well-founded progress measure when proving
  termination.
- Write clauses after the return type and any effects and capabilities. Keep predicates pure.
  Repeated preconditions or postconditions are conjunctive. Avoid arithmetic that can overflow in
  the predicate itself.

## Example

The caller checks funds before subtracting. The result preserves the type rule and accounts for
exactly the amount withdrawn.

```liyana
import std.testing;

struct Balance {
    cents: Int,
} invariant cents >= 0

fn withdraw(before: Balance, amount: Int) -> Balance
    requires amount >= 0 && amount <= before.cents
    ensures result.cents == before.cents - amount
{
    Balance {cents: before.cents - amount}
}

#[test]
fn accepts_both_limits() -> () {
    let account = Balance {cents: 25};
    assert_eq(withdraw(account, 0).cents, 25);
    assert_eq(withdraw(account, 25).cents, 0);
}
```

## Check the obligation

Use `liyana check . --json` and `liyana check . --show-checks=all --json` in a private project. In
managed mode use draft validation and request the relevant evidence through the coordinator.

Distinguish a proven violation from an obligation left for runtime. Inspect the severity and
location. A note such as `E4003` can leave a runtime check in place. Exercise values just inside
and outside the boundary through the public API. Test an intentional violation in isolation so a
panic cannot terminate unrelated work. Before changing a clause, review the existing callers and
preserve what they rely on.
