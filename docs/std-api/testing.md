# Test assertions (`std.testing`)

`std.testing` provides assertions for tests. A failed assertion panics
(`effects { panic }`) with a structured report.

```aic fragment
fn assert(condition: Bool) -> () effects { panic }
fn assert_msg(condition: Bool, message: String) -> () effects { panic }
fn assert_eq[T: AssertValue](left: T, right: T) -> () effects { panic }
fn assert_eq_msg[T: AssertValue](left: T, right: T, message: String) -> () effects { panic }
fn assert_ne[T: AssertValue](left: T, right: T) -> () effects { panic }
fn assert_ne_msg[T: AssertValue](left: T, right: T, message: String) -> () effects { panic }
fn fail(message: String) -> () effects { panic }
```

`assert_eq` and `assert_ne` accept the integer types, the float types, `Bool`,
`Char` and `String`. Each has an `AssertValue` implementation that prints the
value. Another type (a struct, an enum, `Option`, `Vec`) is a missing-impl
error for `AssertValue`. Compare such values with `assert(left == right)`, or
show them in the message: `assert_msg(left == right, left.debug())` with
`import std.traits;`.

## Failure report

The panic message is a block of lines. The first names the assertion; each
further line is `  <field>: <value>`:

```text
AICore panic: assertion failed: assert_eq
  left: 3
  right: 4
  message: totals differ
```

- The first line is `assertion failed: <assertion>`, where `<assertion>` is
  `assert`, `assert_eq`, `assert_ne` or `fail` (the `_msg` forms use the name
  without `_msg`).
- `left` and `right` are present for `assert_eq` and `assert_ne`.
- `message` is present when a non-empty message was given.
- Strings are shown in double quotes and characters in single quotes. `\`,
  newline, carriage return and tab are escaped in every field, and `"` / `'`
  inside strings / characters, so each field stays on one line.
- The panic has no source location: the assertion runs inside `std.testing`.
  `aic test` names the failing test.

`assertion_report(assertion, has_values, left, right, message)` builds the
same text without panicking.

## With `aic test`

A test file that imports `std.testing` uses these functions. Declare
`effects { panic }` on the test functions so the file also passes `aic check`:

```aic
import std.testing;

#[test]
fn test_addition() -> () effects { panic } {
    assert_eq(1 + 1, 2);
    assert_ne_msg(1, 2, "different numbers");
}
```

`aic test --json` adds an `assertion` object to a failed case whose output has
a report: `{"assertion": "assert_eq", "left": "4", "right": "5", "message":
"..."}` (`left`, `right` and `message` only when present).

A test file that does not import `std.testing` keeps the older behaviour: the
runner renames `assert`, `assert_eq` and `assert_ne` calls to built-in helpers
that report only `assert_eq failed: left != right`, and the file fails a plain
`aic check` with `E1218`.

## Example

`examples/test/std_testing_asserts.aic`:

```bash
aic test examples/test --filter std_testing --json
```
