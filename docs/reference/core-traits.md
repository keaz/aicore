# Core Traits: Equality, Order, Hash, Text, Clone and Error Conversion

See also: [Types](./types.md), [Expressions](./expressions.md), [Generics](./generics.md), [Memory and Mutability](./memory.md)

The module `std.traits` declares six core traits, which the operators, the interpolation and the maps use, and the trait [`IntoError`](#error-conversion), which `?` uses. [`#[derive(..)]`](#derive) gives a struct or enum the six traits by its parts, the traits [`Serialize` and `Deserialize`](./json.md) of `std.json`, and [`Arbitrary`](../std-api/testing.md#property-tests) of `std.testing`. The rules are in `src/core_traits.rs` and `src/typecheck/core_traits.rs`, and `src/codegen/generator_traits.rs` makes the functions.

| Trait | Method | Used by |
|---|---|---|
| `Eq` | `fn eq(self: T, other: T) -> Bool` | `==`, `!=`, `vec.contains`, `vec.index_of` |
| `Ord` | `fn cmp(self: T, other: T) -> Ordering` | `<`, `<=`, `>`, `>=` |
| `Hash` | `fn hash(self: T) -> UInt64` | the keys of a `Map`, the members of a `Set` |
| `Display` | `fn display(self: T) -> String` | `f"{x}"` |
| `Debug` | `fn debug(self: T) -> String` | |
| `Clone` | `fn clone(self: T) -> T` | |

`Ordering` is `enum Ordering { Less, Equal, Greater }`.

The operators and the interpolation need no import. `#[derive(..)]` needs none either. `import std.traits;` is needed to write an `impl`, to use a trait as a bound, and to call a method such as `x.cmp(y)`.

A program can declare a trait with the name of a core trait, such as its own `Eq`. It is a trait of its own: the operators do not use it, and a bound means the `Eq` that the module sees. A module that sees both writes the path, `T: std.traits.Eq` (see [Modules](./modules.md)).

## Which types have which trait

| Type | `Eq` | `Ord` | `Hash` | `Display` | `Debug` | `Clone` |
|---|---|---|---|---|---|---|
| integers, `Bool`, `Char`, `String` | yes | yes | yes | yes | yes | yes |
| `Float`, `Float32`, `Float64` | yes | no | no | yes | yes | yes |
| `()`, `Bytes` | yes | yes | yes | no | yes | yes |
| `Option`, `Result`, tuples, `Vec`, `Deque`, `Box` | parts | parts | parts | no | parts | parts |
| `Map`, `Set` | parts | no | no | no | parts | no |
| a struct or enum | parts, or `impl` | derive or `impl` | derive or `impl` | derive or `impl` | derive or `impl` | derive or `impl` |
| a [refinement type](types.md#refinement-types) | base | base | base | base | base | base |
| other handles, function values, `dyn Trait`, `Ref`, `RefMut`, `Async` | no | no | no | no | no | no |
| `JsonValue`, `BigInt`, `BigUInt`, `Decimal` | no | no | no | no | no | no |

"parts" means: the type has the trait when every type argument, field or payload has it. "base" means: `type Port = Int where ..;` has each trait that `Int` has, without a derive or an `impl` (`E1356`, `E1358`).

- **A struct or enum has `Eq` by itself.** Two values are equal when all fields are equal, or when they have the same variant and equal payloads. An `impl Eq` replaces this rule, also where the value is inside another one. The reason: this comparison is the only one that needs no decision, and without it each program would write it by hand. The other traits need a [`#[derive(..)]`](#derive) or an `impl`, because the order of the fields or the text of a value is a decision of the author, and because a program should not depend on them by accident.
- **Box.** Two boxes are compared by their contents, not by their address. The hash and the `debug()` text of a box are those of its contents.
- **Order.** `false < true`. Strings and `Bytes` compare byte by byte. A tuple compares its elements from left to right. A `Vec` or `Deque` compares item by item, and a shorter one that is the start of a longer one comes first. `None < Some(x)`, and `Ok(x) < Err(e)`. `a.cmp(b)` must be `Equal` exactly when `a == b`; the compiler cannot check this for an `impl`.
- **Floats.** `==` and `<` on two floats follow IEEE 754: NaN is not equal to itself, every order comparison with it is false, and `0.0 == -0.0`. `Float` has `Eq`, so a struct with a `Float` field has `==`, and it is not equal to itself when the field is NaN. `Float` has no `Ord`, because NaN has no place in a total order: `<` works on two floats and not on `(Float, Int)`. It has no `Hash`, because a NaN key could never be found again.
- **Hash.** The hash depends only on the value. It is the same in every run and on every platform, and equal values have equal hashes. The function is not protected against input that someone chooses to make many equal hashes. A map protects most key types itself, see [Keys from outside](maps-and-sets.md#keys-from-outside). An `impl Eq` that ignores a part of the value needs an `impl Hash` that ignores it too.
- **Map and Set.** Two maps are equal when they have the same keys with equal values, in any order of insertion. `debug()` lists the entries in the [order of the map](./maps-and-sets.md#order). They have no `Clone`, because the copy would need a second set of entries; build a new map from `map.entries`.
- **The errors of `std`.** Each error enum of the standard library has `Debug`, such as `NetError` and `FsError`, and so have `Signal`, `TlsVersion` and `JsonKind`. `error.debug()` is the name of the variant with its payload, for a log. They have `Eq` like each enum, and no `Display`: the text for a user is a decision of the program.
- **Types without a trait.** Two `JsonValue`s, `BigInt`s or `Decimal`s can stand for one value and have different text, so they have none of the traits. Use the functions of their modules.

## Derive

`#[derive(..)]` before a struct or enum gives it core traits by its parts, by the same rule as for a tuple or an `Option`:

```liyana
import std.io;
import std.map;

#[derive(Ord, Hash, Debug, Clone)]
struct Version { major: Int, minor: Int }

#[derive(Ord, Hash, Display, Debug)]
enum Level { Low, High }

#[derive(Debug, Clone)]
enum Event {
    Start,
    Resize(Int, Int),
    Release { version: Version, notes: Vec[String] },
}

fn main() -> Int effects { io } capabilities { io } {
    let old = Version { major: 1, minor: 9 };
    let new = Version { major: 1, minor: 10 };
    println_bool(old < new);
    println_str(f"{Level::Low}");
    let counts: Map[Level, Int] = map.insert(map.new_map(), Level::High, 1);
    println_int(map.size(counts));
    0
}
```

| Trait | What the derive does |
|---|---|
| `Eq` | The same as without it. It is a promise that the compiler checks: a part without `Eq` is an error at the type, and not first at a `==`. |
| `Ord` | Compares the fields from top to bottom. The variants of an enum are in the order of the declaration, and equal variants compare their payloads. A new field in the middle changes the order of the values. |
| `Hash` | Mixes the hashes of all fields, or of the variant and its payload. |
| `Debug` | Writes the value like the code that makes it: `Version { major: 1, minor: 9 }`, `UserId(7)` for a tuple struct, `Start`, `Resize(80, 24)`, `Release { version: .., notes: [..] }`. |
| `Display` | For a struct with exactly one field, the text of this field. For an enum without payloads, the name of the variant. For every other type it is `E1360`, because the text for a reader is a decision of the author. |
| `Clone` | Clones each part. |
| `Serialize`, `Deserialize` | Write and read the parts as JSON. See [JSON Forms of Types](./json.md). |
| `Arbitrary` | Makes a value for [property tests](../std-api/testing.md#property-tests): one variant by chance, and then each part. |

- **Only these nine names** (`E1358`). They always mean the traits of `std.traits`, `std.json` and `std.testing`, also in a module with an own trait of this name. A trait of the program needs an `impl`. One attribute can have several names, a type can have several attributes, and no name can be there twice.
- **Each part needs the trait** (`E1359`). The error is at the name in the derive and shows all fields and payloads without the trait.
- **Type parameters are no error.** `#[derive(Ord)] struct Pair[T] { a: T, b: T }` gives `Pair[Int]` an order, and `Pair[Float]` none. A bound on `T` is not needed. The use of the trait is checked with the type arguments, and the help names the part (`field 'Pair.a': 'Float64' has no `Ord``). The same holds for a part with an [associated type](./generics.md#associated-types), such as `item: S::Item`: a generic function needs `where S::Item: Ord` to use the order.
- **An `impl` of a part decides** inside the derived type too, for example an `impl Debug` that hides a password.
- **Derive or `impl`, not both** (`E1351`), also when the `impl` is for one instance such as `Pair[Int]`.
- **`Hash` and `Ord` next to an `impl Eq`** are `E1360`: equal values need the same hash, and `cmp` must be `Equal` exactly for them. The derive cannot know which parts the `impl Eq` reads. Write all of them.
- **`Clone` for a type with a `drop` method** is `E1360`. `drop` would run for the value and for its copy, for example for one lease twice. The other derives work for such a type, because they only read it or make a new value.
- **`Clone`, `Deserialize` and `Arbitrary` for a type with `#[must_end(..)]`** are `E1360`: they would make a value that nobody ends (see [Values that must be ended](memory.md#values-that-must-be-ended)).
- **`Serialize` next to an `impl Deserialize`**, or the other way round, is `E1360`: one reads what the other writes. Write both.
- **`Arbitrary` for a type with a condition.** A [refinement type](./types.md#refinement-types) has it without a derive, and a newtype with one, when the condition only compares `self` with constants: `1 <= self && self <= 65535`. The values are the ones that it allows, and the edges are its ends. For another condition, such as `self % 2 == 0`, write an `impl` (`E1258`, `E1359`, `E1360`).
- **`Arbitrary` for a struct with an `invariant`** is `E1360`, because values by chance would break it. It is `E1360` too for a type such as `struct Endless { next: Box[Endless] }`, where each value needs another one first. A `Map`, `Set`, `Deque` or `Bytes` has no `Arbitrary` (`E1359`).
- **Total functions.** A derived trait is total when the methods of its parts are.
- **Keys from outside.** A derived `Hash` is protected in a map, and an `impl Hash` is not (see [Maps and Sets](maps-and-sets.md#keys-from-outside)).

A derive adds no code to a program that does not use the trait.

## Implementing a core trait

```liyana
import std.io;
import std.traits;
import std.vec;

struct Version { major: Int, minor: Int }

impl Ord[Version] {
    fn cmp(self: Version, other: Version) -> Ordering {
        (self.major, self.minor).cmp((other.major, other.minor))
    }
}

impl Display[Version] {
    fn display(self: Version) -> String { f"v{self.major}.{self.minor}" }
}

fn newest[T: Ord](items: Vec[T], first: T) -> T {
    let mut found = first;
    for item in items {
        if item > found { found = item; } else { () };
    };
    found
}

fn main() -> Int effects { io } capabilities { io } {
    let versions = [Version { major: 1, minor: 9 }, Version { major: 1, minor: 10 }];
    println_str(f"{newest(versions, versions[0])}");
    0
}
```

- A core trait can be implemented for a struct or enum of the program only. An `impl` for a built-in type, a type of `std` or a type parameter is `E1356`: the program could change what `==` means inside `std`. Put the value into a struct of the program.
- An `impl` for one instance of a generic type (`impl Eq[Pair[Int]]`) is for this instance. `Pair[String]` keeps the comparison by fields.
- An `impl` can be for all instances, `impl[T] Eq[Pair[T]]`, or for those whose type arguments have a trait: `impl[T: Display] Display[Pair[T]]`. A `Pair` that does not satisfy the bound does not have the trait. This also holds for `Eq`: with `impl[T: Shape] Eq[Pair[T]]`, a `Pair[String]` has no `==`, also not by its fields.
- An `impl` for all types is `E1353`, also with a bound (`impl[T: Shape] Eq[T]`): each new `impl Shape` would change what `==` means for a type. Implement the core trait for each type, or for a generic struct that holds the value.
- Only the traits of `std.traits` have these meanings. A trait `Eq` that a program declares itself changes no operator.
- A method can be `total`, and then a `total fn` can use the operator (`E2013` otherwise).
- The built-in implementations call the methods of the program for the parts: `[a] == [b]` and `Some(a) == Some(b)` run `impl Eq` of the item type.

## Recursive types

A type that contains itself through a [`Box`](./types.md#box-and-recursive-types) or a `Vec` has `==` by itself, like every other struct or enum. `#[derive(Ord)]` gives it an order by its parts too. An `impl` calls the same method for the parts:

```liyana
import std.box;
import std.io;
import std.traits;

enum List { Nil, Cons(Int, Box[List]) }

impl Ord[List] {
    fn cmp(self: List, other: List) -> Ordering {
        match (self, other) {
            (Cons(a, rest), Cons(b, more)) => (a, rest).cmp((b, more)),
            (Nil, Nil) => Equal(),
            (Nil, _) => Less(),
            (_, Nil) => Greater(),
        }
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let short = Cons(1, box.new_box(Nil()));
    let long = Cons(1, box.new_box(Cons(2, box.new_box(Nil()))));
    println_str(f"{short == long} {short < long}");
    0
}
```

How deep the value can be:

- **`==` works at any depth.** The comparison of two lists with a million items needs no more stack than that of two short ones. It puts what is too deep into a list and compares it later. An `impl Eq` that calls `==` for a part starts a comparison of its own, so there the next rule holds.
- **`cmp`, `hash`, `display`, `debug` and `clone` need stack for each level**, because the method calls itself, like every other recursive function of the program. This holds for a derived one too. A list with 100,000 items works with methods such as the one above, and with derived ones. A value that is much deeper [runs out of stack](memory.md#running-out-of-stack), which ends the program with a message. Write such a method as a loop when the depth has no limit.
- A `debug` that builds its text from the texts of the parts copies the inner text once for each level. A loop that adds to one text is faster for a long list.

## Generic functions

`x < y`, `x.hash()` and `f"{x}"` on a type parameter need the bound: `fn newest[T: Ord]`. Without it the error is `E1355`, `E1228` or `E1204`, and the help names the bound.

`==` and `!=` work without a bound. Every call is then checked with its type: when the type has no `Eq`, the error is `E1291` at the call. A bound with another trait, such as `T: Debug`, changes nothing here. With `T: Eq` the missing trait is `E1258`, as for other bounds. This was the rule before the traits existed, and programs depend on it.

## Memory

Comparing, hashing and formatting only borrow their operands. They make no second owner, so `liyana check --report-shares` lists nothing for them, and they are allowed in a `#[no_share]` function.

- This also holds for a value with one owner. A struct with a `drop` method or with a `Map` field has `==` like any other struct. A struct with a file handle has `==` when its author writes `impl Eq`.
- A method of an `impl` may only borrow the values with one owner. A method that keeps, returns or ends its parameter is `E1357`. For data it may do so; the caller then keeps its own reference.
- `x.clone()` returns a value that is equal to `x` and independent of it. For data this is a second owner of the same storage, which is copied when one of the two changes, like every other share ([Memory](./memory.md#ownership-of-data)). So `clone` on data costs a reference count. A `Vec` whose items have an `impl Clone` gets new items from it.
- The clone of a `Box` whose contents have an `impl Clone` is a new box with a clone of them. Otherwise the two boxes share the cell until one of them changes.
- A value with one owner has no `Clone` unless its author writes one, and a derive is an error (`E1359` for a part with one owner, `E1360` for a type with `drop`). A copy of the handle would be a second owner of the file or lock. The `impl` has to build a new resource, for example a new `Map` with the same entries.

## Text

`f"{x}"` and `x.display()` show a value to the reader of the output. `x.debug()` shows its structure to the author of the program:

| Value | `debug()` |
|---|---|
| `1`, `1.5`, `true` | `1`, `1.5`, `true` |
| `"a\n"`, `'x'` | `"a\n"`, `'x'` with quotes and escapes |
| `Some(1)`, `None`, `Err("no")` | `Some(1)`, `None`, `Err("no")` |
| `(1, "a")`, `()` | `(1, "a")`, `()` |
| `[1, 2]`, a `Deque` | `[1, 2]` |
| a `Map`, a `Set` | `{"a": 1}`, `{1, 2}` |
| a `Box` | the text of its contents |
| `Bytes` | `b"ab\n"` |

A struct or enum needs `#[derive(Debug)]` or an `impl Debug` to be shown inside a `debug()` text. [Derive](#derive) has the form of the derived text.

## Error conversion

`x?` on a `Result` returns the error of `x` from the function. When the function returns another error type, an `impl IntoError` says how the error converts:

```liyana
import std.traits;

enum ParseError { Empty, TooLong(Int) }
struct RangeError { value: Int, max: Int }
enum AppError { Input(ParseError), Range(String) }

impl IntoError[ParseError, AppError] {
    fn into_error(self: ParseError) -> AppError { Input(self) }
}

impl IntoError[RangeError, AppError] {
    fn into_error(self: RangeError) -> AppError { Range(f"{self.value} is more than {self.max}") }
}

fn parse(text: String) -> Result[Int, ParseError] {
    if text == "" { Err(Empty) } else { Ok(1) }
}

fn limit(value: Int, max: Int) -> Result[Int, RangeError] {
    if value > max { Err(RangeError { value: value, max: max }) } else { Ok(value) }
}

fn load(text: String) -> Result[Int, AppError] {
    let value = parse(text)?;
    Ok(limit(value, 40)?)
}
```

The trait is `trait IntoError[E, Target] { fn into_error(self: E) -> Target; }`. Here `parse(text)?` means `match parse(text) { Ok(v) => v, Err(e) => return Err(e.into_error()) }`.

- **Only an `impl` converts.** `?` uses the `impl` for exactly the two error types. Without one the error is `E1262`, and the help shows the `impl` to write. Numbers do not widen, and a value does not become a `dyn Trait`. Equal error types never convert.
- **One step.** `?` never combines two conversions. With `impl`s from `A` to `B` and from `B` to `C`, an `A` in a function that returns `C` is `E1262`.
- **The two types choose the method.** One error type can have an `impl` for each of several targets. `?` always runs the method of the `impl` for its two types, also when the error type has an inherent method `into_error`.
- **No import at the `?`.** Only the module with the `impl` needs `import std.traits;`.
- **One of the two types belongs to the program** (`E1365`). The source or the target has to be a struct or enum of the program or of a package that it uses. Otherwise one `impl IntoError[Int, String]` would change `?` in modules that know nothing about it. The outer type counts: `Vec[AppError]` is a type of `std`, and `Option[AppError]` a type of the language. An alias stands for its type.
- **For many errors at once.** `impl[E: Display] IntoError[E, AppError]` converts every type with `Display`. An `impl` for a single error type next to it is an overlap (`E1351`) when that type has `Display`.
- **Type parameters.** A generic function asks for the conversion with a trait of its own: `trait IntoApp[E]: IntoError[E, AppError] {}` and `fn run[E: IntoApp](r: Result[Int, E])`. `?` on an error of the type `E` then works (see [Supertraits](./generics.md#supertraits)).
- **Unknown types.** While a part of the error type is not known, `?` gives it the error type of the function, as without a conversion.
- **Effects and totality.** `into_error` has no effects. In a [`total` function](./effects.md#total-functions) the method has to be `total` too.
- **Memory.** `into_error` takes the error over. The early exit is like an explicit `return`: the locals are dropped, and `ensures` is checked for the converted error.
- **`Option`.** `?` on an `Option` returns `None` and converts nothing. Use `value.ok_or(error)?` in a function that returns a `Result`.

`std` has no `impl IntoError` for its own error types. A conversion between them can lose the reason: `from_fs_error` of `std.io` turns `FsError.NotFound` into `IoError.EndOfInput`. Such a conversion stays visible in the program: `read_text(path).map_err(from_fs_error)?`. A program can write an `impl` for its own error type that keeps the reason: `impl IntoError[FsError, AppError]`.

[`error_conversion.liy`](../../examples/core/error_conversion.liy) is a runnable program, and [`error_conversion_invalid.liy`](../../examples/core/error_conversion_invalid.liy) shows the errors.

## Diagnostics

| Code | Meaning |
|---|---|
| `E1291` | `==` or `!=` on a type without `Eq`. The help names the field, payload or type argument that has none. |
| `E1355` | `<`, `<=`, `>` or `>=` on a type without `Ord`. |
| `E1204` | Interpolation of a type without `Display`. |
| `E1228` | A method such as `x.hash()` on a type without the trait, or without `import std.traits;`. |
| `E1258` | A type argument without the trait of a bound. |
| `E1231`, `E1232` | The operands have different types. |
| `E1356` | An `impl` of a core trait for a type that is not a struct or enum of the program. |
| `E1357` | A method of an `impl` takes a value with one owner over. |
| `E1351` | A trait is derived for a type that has an `impl` of it. |
| `E1358` | `#[derive(..)]` has no names, an unknown name or one name twice, or is not before a struct or enum. |
| `E1359` | A field or payload has no trait that is derived. |
| `E1360` | The parts of the type do not decide what the derived trait does. |
| `E1262` | `?` on an error of another type, without an `impl IntoError` for the two types. |
| `E1365` | An `impl IntoError` between two types that are not structs or enums of the program. |

[`box_expression_ast.liy`](../../examples/core/box_expression_ast.liy) uses the traits on a tree. The programs [`core_traits.liy`](../../examples/core/core_traits.liy) and [`core_traits_invalid.liy`](../../examples/core/core_traits_invalid.liy) show the rules, and [`derive.liy`](../../examples/core/derive.liy) and [`derive_invalid.liy`](../../examples/core/derive_invalid.liy) those of a derive. [`derived_generators.liy`](../../examples/test/derived_generators.liy) uses `#[derive(Arbitrary)]` in property tests.
