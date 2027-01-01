# Core Traits (`std.traits`)

`std.traits` declares the traits behind the operators, the interpolation and `?`. The compiler implements the first six for the types of the language and of `std`; a program implements them for its own structs and enums. `IntoError` has only the `impl`s of the program. [Core Traits](../reference/core-traits.md) in the language reference has every rule and its reason.

## Signatures

| Trait | Method | Used by |
|---|---|---|
| `Eq[T]` | `fn eq(self: T, other: T) -> Bool` | `==`, `!=`, `vec.contains`, `vec.index_of` |
| `Ord[T]` | `fn cmp(self: T, other: T) -> Ordering` | `<`, `<=`, `>`, `>=` |
| `Hash[T]` | `fn hash(self: T) -> UInt64` | |
| `Display[T]` | `fn display(self: T) -> String` | `f"{x}"` |
| `Debug[T]` | `fn debug(self: T) -> String` | |
| `Clone[T]` | `fn clone(self: T) -> T` | |
| `IntoError[E, Target]` | `fn into_error(self: E) -> Target` | `?` on an error of another type than the function returns ([Error conversion](../reference/core-traits.md#error-conversion)) |

`enum Ordering { Less, Equal, Greater }` is the result of `cmp`.

All methods are pure. They only borrow their operands, except `into_error`, which takes the error over.

## Built-in implementations

| Type | Traits |
|---|---|
| integers, `Bool`, `Char`, `String` | all six |
| floats | `Eq`, `Display`, `Debug`, `Clone` |
| `()`, `Bytes` | all but `Display` |
| `Option`, `Result`, tuples, `Vec`, `Deque` | all but `Display`, when the parts have the trait |
| `Map`, `Set` | `Eq`, `Debug`, when the parts have the trait |
| structs and enums | `Eq`, when every field and payload has it |

## Example

```liyana
import std.io;
import std.traits;
import std.vec;

struct Task { priority: Int, name: String }

impl Ord[Task] {
    fn cmp(self: Task, other: Task) -> Ordering {
        (self.priority, self.name).cmp((other.priority, other.name))
    }
}

impl Display[Task] {
    fn display(self: Task) -> String { f"{self.name} ({self.priority})" }
}

fn main() -> Int effects { io } capabilities { io } {
    let first = Task { priority: 1, name: "test" };
    let second = Task { priority: 2, name: "ship" };
    println_str(f"{first} before {second}: {first < second}");
    println_str([Some(1), None].debug());
    0
}
```

It prints:

```text
test (1) before ship (2): true
[Some(1), None]
```

## Errors

A type without the trait is an error of `liyana check`, and the help names the missing part or the `impl` to write:

```liyana error=E1355
struct Task { priority: Int }

fn first(a: Task, b: Task) -> Bool { a < b }
```

The codes are `E1291` (`==`), `E1355` (`<`), `E1204` (interpolation), `E1228` (a method), `E1258` (a bound), `E1356` (an `impl` for a type that is not of the program) and `E1357` (a method that takes a value with one owner over). See [Diagnostic Codes](../diagnostic-codes.md).
