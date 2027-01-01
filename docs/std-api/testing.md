# Tests (`std.testing`)

`std.testing` provides assertions for tests, and the values for
[property tests](#property-tests). A failed assertion panics
(`effects { panic }`) with a structured report.

```liyana fragment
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
Liyana panic at src/main.liy:12:5: assertion failed: assert_eq
  left: 3
  right: 4
  message: totals differ
```

- `src/main.liy:12:5` is the place of the call of the assertion. An assertion that the
  program calls as a function value has no place.
- The first line is `assertion failed: <assertion>`, where `<assertion>` is
  `assert`, `assert_eq`, `assert_ne` or `fail` (the `_msg` forms use the name
  without `_msg`).
- `left` and `right` are present for `assert_eq` and `assert_ne`.
- `message` is present when a non-empty message was given.
- Strings are shown in double quotes and characters in single quotes. `\`,
  newline, carriage return and tab are escaped in every field, and `"` / `'`
  inside strings / characters, so each field stays on one line.
- The panic has no source location: the assertion runs inside `std.testing`.
  `liyana test` names the failing test.

`assertion_report(assertion, has_values, left, right, message)` builds the
same text without panicking.

## With `liyana test`

A test file that imports `std.testing` uses these functions:

```liyana
import std.testing;

fn half(n: Int) -> Int { n / 2 }

#[test]
fn test_half() -> () {
    assert_eq(half(4), 2);
    assert_ne_msg(half(6), half(4), "different numbers");
}
```

`liyana test --json` adds an `assertion` object to a failed case whose output has
a report: `{"assertion": "assert_eq", "left": "4", "right": "5", "message":
"..."}` (`left`, `right` and `message` only when present).

A test file that does not import `std.testing` has a plain `assert`, `assert_eq`
and `assert_ne`. They take values of every type that `==` compares, and report
only `assert_eq failed: left != right`. A function of the file, or of a module
of the project that the file imports, goes before the plain one with its name.

`liyana check` and `liyana test` have the same rules, and report the same errors at the
same places of the file:

- Each test has the effect `panic`, and without an `effects` or a `capabilities`
  clause `io` too. It declares every other effect as any function does.
- A test needs no `-> ()`.
- Only the tests have the plain assertions. A function that a test calls is a
  part of the program that `liyana build` makes, so `assert` in it is `E1218`
  without an import. `liyana diag apply-fixes` adds `import std.testing;`.
- A file imports what it uses, also in its tests: `println_str` needs
  `import std.io;`.

A failed `assert` that the test calls through a function value
(`let check = assert; check(false)`) has no position.

## A limit for memory

`#[allocation_limit(80)]` next to `#[test]` makes the test fail when it requests more than 80 bytes of heap memory. The limit says something only about the arguments of this test. [Memory](../reference/memory.md#allocation_limit) has the rules, and `examples/test/allocation_limit.liy` shows them.

## Tests that check nothing

A test that cannot fail finds no mistake. `liyana check` and `liyana test` warn about it. The test still passes:

```liyana
import std.testing;

fn half(n: Int) -> Int { n / 2 }

#[test]
fn test_constant() -> () effects { panic } { assert(true); }

#[test]
fn test_itself() -> () effects { panic } { let x = half(4); assert_eq(x, x); }

#[test]
fn test_empty() -> () { let x = half(4); }
```

```text
warning[E4020]: this assertion is about constants only, so it always passes
warning[E4020]: this assertion compares a value with itself, so it always passes
warning[E4019]: test 'test_empty' checks nothing, so it does not see a wrong result
```

- `E4019` is about a function with `#[test]` or `#[property]`. It has no warning when it can fail, or a function that it reaches: with an assertion, `panic`, a clause of a contract, a value of a type with a condition, a call of C code, or `env.exit`. A `#[test]` with `#[allocation_limit(N)]` has none either.
- An overflow or an index out of range is no check in a `#[test]`: it says that the code stopped, not that a result is right. It is one for `#[should_panic]`, and in a `#[property]` with parameters that calls or calculates something, because there it finds the values for which the code does not work.
- A clause that says nothing (`E4018`) is no check. See [Clauses that say nothing](../reference/contracts.md#clauses-that-say-nothing).
- `E4020` is about each assertion outside of `std`, also in a helper function. It is always true when it has only literals, when both sides read the same name or field, or when each value of the types fulfills it (`assert(n >= 0)` for a `UInt8`).
- There is no `E4020` for a value that can be different from itself (a `Float`, or a type with its own `Eq`), for a comparison of two calls, or for an assertion that is always false: the run shows that one.
- There is none either in one arm of a `match` or one branch of an `if` when another arm or branch of it can fail. `match mode { Fast => assert(true), _ => fail("wrong mode") }` checks the mode.
- `liyana test --json` has them in `warnings`, with the same fields as `liyana check --json`. They do not change the exit code. `--filter` leaves out those in tests that do not run.

Example: `examples/verify/says_nothing.liy`.

## A test that returns a `Result`

A test or property can return a `Result`, so that `?` works in it. An `Err` is a failure:

```liyana
import std.string;

fn port_of(text: String) -> Result[Int, String] {
    if text == "80" { Ok(80) } else { Err("no port") }
}

#[test]
fn test_ports() -> Result[(), String] {
    port_of("80")?;
    port_of("eighty")?;
    Ok(())
}
```

```text
Liyana panic: assertion failed: fail
  message: the test returned Err("no port")
```

The report shows the `debug()` text of the error, or `<Type>` for a type without `Debug`. `liyana test` does not look at a value of another type, such as `Bool` or `Option`: compare it with an assertion. With `#[should_panic]` a test has to panic, so an `Err` is not enough.

## Property tests

`liyana test` runs a function with `#[property]` many times (100, or `#[property(iterations = N)]`), each time with other arguments. A parameter can have every type with the trait `Arbitrary`:

```liyana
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

```liyana
import std.testing;

#[property]
fn prop_order(a: Int, b: Int) -> () effects { panic } {
    assert_eq(a + b, b + a);
}
```

```text
shrunk={a: 1, b: 9223372036854775807} failure=status=1 stdout="" stderr="Liyana panic at sums_test.liy:5:15: integer_overflow{op:add,type:Int}: Int addition overflows\n"
```

The code has this fault for real callers too. When they never use such numbers, say so in the property: take a smaller type (`a: Int32`, and `a as Int` in the sum), or a type of your own whose generator calls `gen.int_in(-1000, 1000)`.

A `Map`, `Set`, `Deque`, `Bytes`, function, reference or handle has no `Arbitrary`. Take a `Vec` and make the value from it: `fn prop(entries: Vec[(String, Int)])`. `liyana check` reports a parameter without `Arbitrary` as `E1258`, also a parameter whose type is a type parameter of the property.

`liyana testgen --strategy property --for function <name>` writes a property that calls a function with the arguments that its `requires` clause accepts, and checks its `ensures` clauses. See [the rules](../cli-contract.md#liyana-testgen-output-modes).

### Own generators

Write an `impl` when a type allows only some values, or when a test needs other ones. A `Gen` makes the choices:

| Method | Result |
|---|---|
| `gen.int_in(low, high)` | a number from `low` to `high`, with both ends; the ends come more often than other numbers, and a wide range also gives many small ones |
| `gen.pick(count)` | a number from 0 to `count - 1` |
| `gen.bool()` | `false` or `true` |

`T::arbitrary(gen)` makes a part. For a type with type arguments, write `Arbitrary::arbitrary::[Vec[Int]](gen)`.

```liyana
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

`seeded_gen(seed)` gives a `Gen` to code that runs without `liyana test`.

### A failing property

`liyana test` looks for a simpler counterexample. It runs the property again with fewer and smaller choices, up to 2000 times. So the `shrunk` values have the shortest lists and the numbers nearest to 0 that it found, for each type, and they still keep what the generator promises. `assert(a < 100000)` can fail with the largest `Int` first, and the report shows `100000`:

```text
iteration=3 seed=5164 counterexample={parcel: Parcel { size: Large, weight: 88, labels: ["k#", "9"] }} shrunk={parcel: Parcel { size: Small, weight: 51, labels: [] }} failure=status=1 ..
```

- `failure` is the report of the run with the `shrunk` values: the message of the panic, without the backtrace. A value and the message can have up to 2000 characters each. `liyana test --json` also has the parts of a failed assertion in `assertion`, as for a `#[test]`.
- The values are `debug()` texts. A type without `Debug` is shown as `<Parcel>`, and `hint=` at the end says where to add `#[derive(Debug)]`. So derive both traits.
- `--seed N` makes a run with the same arguments again.
- `gen_from_text`, `property_choices` and `property_value` are the functions of `std.testing` that `liyana test` uses for this.

A generator that panics fails the property too, and the report has no values then.

The derive and the parameters of a property need no import. An `impl Arbitrary` needs `import std.testing;`.

A complete example is `examples/test/derived_generators.liy`. `examples/test/edge_values.liy` has functions whose former mistakes only the edges show. `examples/test/condition_values.liy` has values of types with a condition. `examples/test/derived_generators_invalid.liy` shows the errors.

## Example

`examples/test/std_testing_asserts.liy`:

```bash
liyana test examples/test --filter std_testing --json
```
