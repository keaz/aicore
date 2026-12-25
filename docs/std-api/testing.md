# Tests (`std.testing`)

`std.testing` provides assertions for tests, and the values for
[property tests](#property-tests). A failed assertion panics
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

A test file that imports `std.testing` uses these functions:

```aic
import std.testing;

#[test]
fn test_addition() -> () {
    assert_eq(1 + 1, 2);
    assert_ne_msg(1, 2, "different numbers");
}
```

`aic test --json` adds an `assertion` object to a failed case whose output has
a report: `{"assertion": "assert_eq", "left": "4", "right": "5", "message":
"..."}` (`left`, `right` and `message` only when present).

A test file that does not import `std.testing` has a plain `assert`, `assert_eq`
and `assert_ne`. They take values of every type that `==` compares, and report
only `assert_eq failed: left != right`. A function of the file, or of a module
of the project that the file imports, goes before the plain one with its name.

`aic test` gives each test the effect `panic`, and a test without an `effects`
or a `capabilities` clause `io` too. A test needs no `-> ()`. `aic check` does
the same, with one difference: there only the tests have the plain assertions. A
function that a test calls is a part of the program that `aic build` makes, so
it has none (`E1218`). Import `std.testing` in a file with such a function.

Two limits of positions:

- `aic test` checks a copy of the test file with its own code added. An error
  of the check, such as a wrong type, names this temporary file, and its
  position is the one in the copy. `aic check` on the test file gives the
  position in the file.
- A failed `assert` that the test calls through a function value
  (`let check = assert; check(false)`) has no position.

## Property tests

`aic test` runs a function with `#[property]` many times (100, or `#[property(iterations = N)]`), each time with other arguments. A parameter can have every type with the trait `Arbitrary`:

```aic
import std.iterator;
import std.testing;

#[derive(Debug, Arbitrary)]
enum Size { Small, Large }

#[derive(Debug, Arbitrary)]
struct Parcel { size: Size, weight: UInt8, labels: Vec[String] }

fn price(parcel: Parcel) -> Int {
    let base = match parcel.size { Small => 5, Large => 9 };
    base + (parcel.weight as Int) / 10
}

#[property]
fn prop_more_parcels_cost_more(parcels: Vec[Parcel], one: Parcel) -> () effects { panic } {
    let mut sum = 0;
    for parcel in parcels { sum += price(parcel); };
    assert(sum + price(one) > sum);
}
```

| Type | Values |
|---|---|
| `Int` and all signed integers | -100 to 100; about one of ten is at an edge of the type |
| unsigned integers | 0 to 100; about one of ten is at an edge of the type |
| `Float`, `Float32` | fractions from -10000 to 10000; about one of five is at an edge; never NaN or infinite |
| `Bool`, `()` | all |
| `Char` | the 95 printable characters of ASCII; about one of ten has two, three or four bytes, such as `é`, `€` and `😀` |
| `String` | up to 12 of these characters |
| `Vec[T]` | up to 8 items |
| `Option[T]`, `Result[T, E]` | each variant |
| tuples, `Box[T]` | by the parts |
| a struct or enum | `#[derive(Arbitrary)]`, or an `impl` |
| a [refinement type](../reference/types.md#refinement-types) | those that the condition allows, when it compares `self` with constants; else an `impl` |
| a newtype with such a condition | the same, with `#[derive(Arbitrary)]` |

The edges are the values where most mistakes are:

- For an integer: the smallest and the largest value of its type, the numbers next to them, and the powers of two from 128 with the numbers next to them. This holds for each size, also for `Int128` and `UInt128`.
- For a type with a condition: the first and the last value that it allows. A `Port` of 1 to 65535 is 1 or 65535 in some runs. A failure is shown with the simplest value that the condition allows.
- For a `Float`: `0.0`, `-0.0`, the largest number, the smallest numbers above 0, and whole numbers up to 2^53, each with both signs.

So a property about a sum fails when the sum can overflow:

```aic
import std.testing;

#[property]
fn prop_order(a: Int, b: Int) -> () effects { panic } {
    assert_eq(a + b, b + a);
}
```

```text
shrunk={a: 1, b: 9223372036854775807} failure=status=1 stdout="" stderr="AICore panic at 5:15: integer_overflow{op:add,type:Int}: Int addition overflows\n"
```

The code has this fault for real callers too. When they never use such numbers, say so in the property: take a smaller type (`a: Int32`, and `a as Int` in the sum), or a type of your own whose generator calls `gen.int_in(-1000, 1000)`.

A `Map`, `Set`, `Deque`, `Bytes`, function, reference or handle has no `Arbitrary`. Take a `Vec` and make the value from it: `fn prop(entries: Vec[(String, Int)])`. `aic check` reports a parameter without `Arbitrary` as `E1258`, also a parameter whose type is a type parameter of the property.

### Own generators

Write an `impl` when a type allows only some values, or when a test needs other ones. A `Gen` makes the choices:

| Method | Result |
|---|---|
| `gen.int_in(low, high)` | a number from `low` to `high`, with both ends; the ends come more often than other numbers, and a wide range also gives many small ones |
| `gen.pick(count)` | a number from 0 to `count - 1` |
| `gen.bool()` | `false` or `true` |

`T::arbitrary(gen)` makes a part. For a type with type arguments, write `Arbitrary::arbitrary::[Vec[Int]](gen)`.

```aic
import std.testing;

#[derive(Debug)]
struct Range { low: Int, high: Int } invariant low <= high

impl Arbitrary[Range] {
    fn arbitrary(gen: RefMut[Gen]) -> Range {
        let low = gen.int_in(-1000, 1000);
        Range { low: low, high: low + gen.int_in(0, 50) }
    }
}
```

- A struct with an `invariant` needs such an `impl`. A derive is `E1360`. A type with a condition that calls a function or calculates (`self % 2 == 0`) needs one too.
- 0 is the simplest choice. Give the simplest way the number 0: `match gen.pick(3) { 0 => .., 1 => .., _ => .. }`. In the generator of a recursive type, the way 0 has to end, because after 2000 choices all others are 0. For a derive, the simplest variant is the one that needs the fewest other enums, and the first of these in the declaration. The values of a recursive type with a derive have at most five levels.
- A generator should decide everything with its `gen`, so that the same choices give the same value again.
- `requires` protects both methods: `gen.int_in(5, 1)` is `E4006`.

`seeded_gen(seed)` gives a `Gen` to code that runs without `aic test`.

### A failing property

`aic test` looks for a simpler counterexample. It runs the property again with fewer and smaller choices, up to 2000 times. So the `shrunk` values have the shortest lists and the numbers nearest to 0 that it found, for each type, and they still keep what the generator promises. `assert(a < 100000)` can fail with the largest `Int` first, and the report shows `100000`:

```text
iteration=3 seed=5164 counterexample={parcel: Parcel { size: Large, weight: 88, labels: ["k#", "9"] }} shrunk={parcel: Parcel { size: Small, weight: 51, labels: [] }} failure=status=1 ..
```

- `failure` is the report of the run with the `shrunk` values: the message of the panic, without the backtrace. A value and the message can have up to 2000 characters each. `aic test --json` also has the parts of a failed assertion in `assertion`, as for a `#[test]`.
- The values are `debug()` texts. A type without `Debug` is shown as `<Parcel>`, and `hint=` at the end says where to add `#[derive(Debug)]`. So derive both traits.
- `--seed N` makes a run with the same arguments again.
- `gen_from_text`, `property_choices` and `property_value` are the functions of `std.testing` that `aic test` uses for this.

A generator that panics fails the property too, and the report has no values then.

The derive and the parameters of a property need no import. An `impl Arbitrary` needs `import std.testing;`.

A complete example is `examples/test/derived_generators.aic`. `examples/test/edge_values.aic` has functions whose former mistakes only the edges show. `examples/test/condition_values.aic` has values of types with a condition. `examples/test/derived_generators_invalid.aic` shows the errors.

## Example

`examples/test/std_testing_asserts.aic`:

```bash
aic test examples/test --filter std_testing --json
```
