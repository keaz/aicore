# Types Reference

See also: [Syntax](./syntax.md), [Generics](./generics.md), [Memory](./memory.md), [Expressions](./expressions.md)

This page describes the surface type grammar (parsed by `parse_type` in `src/parser.rs`) and the type relations enforced by the type checker in `src/typecheck.rs`.

## Grammar

```ebnf
type           = unit_type | tuple_type | "(" type ")" | named_type | dyn_type | fn_type | hole_type ;
unit_type      = "(" ")" ;
tuple_type     = "(" type "," ")"                  (* one-element tuple *)
               | "(" type ("," type)+ ","? ")" ;
hole_type      = "_" ;                             (* typed hole, see below *)
named_type     = type_name type_args? ;
dyn_type       = "dyn" type_name ;
type_name      = module_path? ident ("::" ident)* ;
module_path    = (ident ".")+ ;                    (* `a.util.Id`, see Modules *)
type_args      = "[" type ("," type)* ","? "]" ;

fn_type        = "Fn" "(" type_list? ")" "->" type effects_clause? ;   (* see Effects *)
type_list      = type ("," type)* ","? ;

struct_decl    = "struct" ident generics? ( "{" fields "}" ("invariant" expr)?
                                          | "(" tuple_fields ")" ("invariant" expr)? ";"
                                          | ";" ) ;           (* a unit struct has no invariant *)
tuple_fields   = visibility? type ("," visibility? type)* ","? ;   (* `pub (Int, Int)` is a public tuple field *)
newtype_decl   = "newtype" ident generics? "=" visibility? type type_condition? ";" ;   (* see Newtypes *)
type_alias     = "type" ident generics? "=" type type_condition? ";" ;   (* with a condition: see Refinement types *)
type_condition = "where" expr ;
```

## Semantics and Rules

- Primitive built-in types include `Int`, `Int8`, `Int16`, `Int32`, `Int64`, `Int128`, `UInt8`, `UInt16`, `UInt32`, `UInt64`, `UInt128`, `ISize`, `USize`, `UInt`, `Float32`, `Float64`, `Float`, `Bool`, `Char`, `String`, and `()`. `UInt` is another name for `USize`, and `Float` for `Float64`. Both names are one type, so a second `impl` of a trait for the other name is a duplicate (`E1105`).
- `()` is an ordinary value with exactly one value, also written `()`. It can be a return type, a `let` binding, a function, method or closure parameter, a struct field, a tuple element, an enum payload (`Option[()]`, `Err(())`), a match scrutinee or a `break` value, and a type argument (`Vec[()]`, `Box[()]` for a user `struct Box[T]`, `fn id[T](x: T) -> T` called with `()`). A trait can be implemented for `()` (`impl Tag[()]`) and a `()` value coerces to `dyn Tag`. In code generation a function that returns `()` returns LLVM `void`; every other `()` slot (local, parameter, argument, field, tuple element, payload, `Vec` element) is one byte that always holds 0. `() == ()` is `true`. `std.json` encodes `()` as `null` and decodes only `null` into it.
- User-defined nominal types come from `struct` and `enum` declarations.
- A program can declare a type with the name of a type of `std`, for example its own `Task`, `Box`, `FileHandle` or `Response`, also when it uses the module of `std` that has one. It is a type like any other: it has no handle that closes, and it is copied, compared and released by its own fields. `Option`, `Result`, `String`, `Ref`, `RefMut` and `Async` can be declared too and then hide the built-in type in that module. The names of the primitive types, `Fn` and `Tuple` cannot be declared (`E1100`). For equal names in several modules see [Modules](./modules.md).
- `Option` and `Result` are always available. The collection and data types `Vec`, `Map`, `Set`, `Deque`, `Bytes`, `ByteBuffer`, `JsonValue`, and `Box` are defined in std modules (`std.vec`, `std.map`, `std.set`, `std.deque`, `std.bytes`, `std.buffer`, `std.json`, `std.box`) and are not prelude types: code generation takes their layout from the module. Using one in a type position while its module is not loaded fails `liyana check` with `E1313`, and the help line names the `import` to add. A module loaded through another import (for example `std.vec` through `std.string`) is enough.
- Tuple structs (`struct Meters(Int);`, `struct Pair[T](T, T);`) have positional fields named `0`, `1`, ...: they are built by calling the name (`Meters(5)`, or `Pair::[Int](1, 2)` with the type arguments, `E1213` for a wrong number of values), read with `.0` / `.1`, and matched with `Meters(x)` / `Pair(a, b)` patterns (`E1242` for a wrong number of sub-patterns; on a one-field tuple struct, extra sub-patterns are read as one tuple pattern and report `E1245`). Unit structs (`struct Origin;`) have no fields and exactly one value, written `Origin` (as an expression and as a pattern; `Origin()` is `E1213`). Both can have methods and generics, and a tuple struct can have an invariant, which names its fields as `self.0`, `self.1` (`self.field` also works in the invariants of other structs). `liyana fmt` writes the declarations back in the same form. `let Pair(a, b) = p;` gives names to the parts, see [Statements](./statements.md). A [newtype](#newtypes) is the short form of a tuple struct with one field.
- Every type name in a function signature, `let` or closure annotation, struct field, enum payload, type alias, impl header, or trait method signature must name a built-in type, a generic parameter of the enclosing declaration (`Self` inside traits and impls), or a visible struct, enum, trait, or type alias. Unknown names fail `liyana check` with `E1228` and a "did you mean" hint, so typos never reach code generation. Spellings from other languages are mapped in the hint: `i32` -> `Int32`, `u8` -> `UInt8`, `f64` -> `Float64`, `bool` -> `Bool`, `str` -> `String`, `Unit` -> `()`, `HashMap` -> `Map`.
- `Self` in a method of an `impl` is the type that the `impl` is for, in the signature, the contracts and the whole body: `let s: Self = ..`, `Self { n: 1 }`, `Self(1)`, `Self::make(1)`, `Self::Leaf(n)`, `|s: Self|`, also in patterns and for a type of the language (`impl Show[Option[Int]]`). In an inherent `impl Pair` of a generic type it is `Pair` without type arguments, so a signature needs `Pair[A]`. In `impl[T] Stack[T]` it is `Stack[T]`, so `Self::new()` makes a stack of this `T`; write `Stack::new::[Int]()` for another one. In a trait `Self` is any type that implements the trait, so it has no fields, variants or functions of its own.
- The checker is strict: there are no implicit casts or coercions between unrelated types. The only implicit conversion is lossless integer widening where a type is expected (`let` annotation, assignment, call argument, return value) or where [paths with different integer types](#integers-of-different-types) meet: an `Int8` value is accepted as `Int`, a `UInt8` as `UInt16` or `Int`. Narrowing, a signed value to an unsigned type, an integer to a float and `Float32` to `Float64` need `as` or a conversion method (`E1204` in a `let`, `E1214` in an argument, `E1202` for a return value).
- Widening converts a value, never a type argument. `Vec[UInt8]` is not `Vec[Int]`, and the same holds for `Option`, `Result`, tuples (`(UInt8, Int)` is not `(Int, Int)`), `Fn` types, user generic types and nested arguments (`Vec[Option[UInt8]]`), at every position: `let` annotation (`E1204`), call argument (`E1214`), return value (`E1202`), struct field (`E1226`), assignment (`E1269`) and closure result (`E1281`). The diagnostic's help names the integer types. Build a new value from converted elements (`vec.push(out, b)` widens each `b`). Integer types of the same width but another name are distinct too (`Vec[Int64]` is not `Vec[Int]`); `UInt` and `USize` are one type. A value still widens where its type is fixed by the context: `let o: Option[Int] = Some(small)`, `Ok(small)` and `Err(small)` returned as `Result[Int, Int]`, each field of a variant (`Resize(small, 4)`), a struct field (`P { a: small }`, also in a generic struct literal whose type the context or an earlier field fixes), and a generic argument whose type parameter an earlier argument bound (`vec.push(ints, small)`, `pick(n, small)` for `fn pick[T](a: T, b: T)`). The first binding wins, so `pick(small, n)` is `E1214`.
- Generic type arity is validated for all known generic families, including built-ins such as `Option`, `Result`, `Async`, `Ref`, `RefMut`, and tuple wrappers, and for user structs, enums and type aliases (`E1250`). A type that takes no type arguments cannot be given any: the numeric primitives (`Int`, `Int8` to `Int128`, `UInt8` to `UInt128`, `ISize`, `USize`, `UInt`, `Float32`, `Float64`, `Float`), `Bool`, `Char`, `String`, a struct or enum declared without generic parameters, and a generic parameter itself (`T[Int]`, `Self[Int]`). `Int[Bool]` is `E1250` (`expected 0, found 1`) wherever a type is written: parameters, return types, struct fields, enum payloads, `let` annotations, type aliases, consts, closure signatures, trait and impl method signatures, extern parameters, `as` targets, explicit call type arguments (`f::[Int[Bool]](x)`), and nested inside tuples, `Fn` types and other type arguments.
- The type of a function value is `Fn(A, B) -> R`, or `Fn(A, B) -> R effects { io }` when a call has [effects](./effects.md#effects-in-function-types). A function type is one type argument, field type or parameter type like any other. As the return type of a function it needs parentheses when it has effects: `-> (Fn(A) -> R effects { io })`.
- Borrow expressions synthesize wrapper types:
  - `&x` has type `Ref[T]`
  - `&mut x` has type `RefMut[T]`
  - a reference can be the type of a parameter or of a local name, and nothing else: a field, a payload, a tuple or container element, a return type, a type argument or a parameter of an `async fn` with a reference in it is `E1332`. See [References](./memory.md#references)
- `dyn Trait` is supported for runtime-dispatch trait objects. See [Dyn Trait Objects](./dyn-trait-objects.md) for object-safety and runtime details.
- `async fn` calls produce `Async[T]`; only `await` can unwrap the `T`.
- Postfix `?` works on `Result[T, E]` and `Option[T]` and yields `T`. On a `Result`, the enclosing function must return a `Result`. With the same error type, `?` returns the error value unchanged. With another error type, an `impl IntoError` for the two types converts the error, and without one the error is `E1262`: see [Error conversion](./core-traits.md#error-conversion). Nothing converts by itself. An `Int8` error does not widen to `Int` through `?`, `Int64` is not `Int`, and a concrete error does not become a `dyn Trait`. Convert such an error with `map_err` (`r.map_err(|e: Int8| -> Int { e as Int })?`), or `match` and `return Err(e)`, where the payload widens into the function's error type. On an `Option`, the enclosing function must return an `Option` (`E1261` otherwise). `?` on any other type is `E1260`.
- Type inference is local and deterministic. When inference cannot resolve a concrete type, the checker reports an error and uses unresolved internal marker `<?>` for continued analysis.
- `null` is forbidden both as a symbol and as a type fragment; use `Option[T]` for absence.
- Equality (`==`, `!=`) is defined for the types with the core trait `Eq`: the primitive types, `Option`, `Result`, tuples and the collections when their parts have it, and structs and enums when all their fields and payloads have it. A type without it (`Fn`, `dyn Trait`, a file handle, or a struct with one of these in it) fails `liyana check` with `E1291`. A generic function may compare values of a type parameter `T` without a bound; every call must then instantiate `T` with a type that has `Eq`, also through generic callers (`f[T]` calling `g[T]`). Order (`<`, `<=`, `>`, `>=`) needs the trait `Ord`, which a struct or enum has only with an `impl`. See [Core Traits](./core-traits.md).
- `Map[K, V]` takes every key type with `Hash` and `Eq` (`E1361` otherwise), and `Set[T]` the same types as members. A value can be of any type that is data, or have one owner, such as another `Map`. A key with one owner, a reference and a value that must be ended cannot be stored (`E1362`). A type parameter is checked where it becomes concrete. See [Maps and Sets](./maps-and-sets.md).
- `Ref[T]` and `RefMut[T]` are the address of a place with a `T`. `*r` is the value in that place. A field, an element, a method call and `match` look through the reference: `r.x`, `r[0]`, `r.len()`. Everything else needs the `*`: `*r + 1`. There is no conversion between `T`, `Ref[T]` and `RefMut[T]` (`E1214`): write `&x` or `*r`, and `&*r` for a `Ref` to what a `RefMut` names.
- A struct or enum can contain itself only behind a pointer: in a `Box` or a `Vec`, or in the signature of a function value. Any other way, directly or through other types (a field, a payload, a tuple, `Option`, another generic type), has no finite size and fails with `E1294`. The message names the path (`it contains itself via A.b: B -> B.items: Option[A]`), and the help shows the field with a `Box`. A generic type whose type arguments grow with each step (`struct Grow[T] { next: Option[Box[Grow[Vec[T]]]] }`) is `E1337`. See [`Box` and recursive types](#box-and-recursive-types).
- Generic functions are monomorphized. A generic function that calls itself with a growing type argument (polymorphic recursion, `f[T]` calling `f[Option[T]]`) fails with `E1293`. Mutual polymorphic recursion through several functions is caught in code generation (`E5037`).
- The entry function `main` takes no parameters and returns an integer type, `Bool`, or `()` (`async fn main` returns the same inside `Async`). Other signatures fail with `E1295`. It has to be in the entry file: `liyana build` and `liyana run` of a file without `main` fail with `E5039`, and a `main` of an imported module is a function like the others. Read command-line arguments with `std.env` (`env.args()`). The package [`args`](https://github.com/keaz/aicore-args) reads flags from them.
- Integer arithmetic stays within the operand type: `+`, `-`, `*` and unary `-` panic when the result does not fit (`integer_overflow{op:..,type:..}`), and `wrapping_*`, `checked_*` and `saturating_*` methods choose another policy. A shift by a negative amount or by at least the number of bits panics too (`shift_out_of_range{op:..,type:..}`). See [Integer Arithmetic and Overflow](./integer-arithmetic.md).
- Integer and float literal suffixes (`65u8`, `1.5f32`) are kept on the literal itself, so they type the literal in every module of a program. The suffix wins over the expected type: `let x: Float64 = 1.5f32;` is `E1204`. A literal without a suffix takes its type from its context, see [Number literals](#number-literals).
- `liyana check` rejects a literal that is out of the range of its type (`E1204`). This holds for every call argument, including std functions that code generation lowers directly to the runtime: `buffer.buf_write_u8(buf, 1)` writes a `UInt8`, `buffer.buf_write_i16_be(buf, -2)` an `Int16`, and `buffer.buf_write_u8(buf, 256)` is `E1204`. The same applies to `-literal` and to arithmetic on literals (`buf_write_u8(buf, 1 + 2)`). An integer value of a narrower type widens into such a parameter as into a user function's (`print_int(small)` with `small: UInt8`, `vec.get(v, idx)` with `idx: UInt8`); an `Int` value does not narrow (`E1214`).
- Type aliases may not expand to themselves, directly or through other aliases or type arguments (`type A = B; type B = A;`, `type A = Option[A];`): `E1318`.
- A type alias is another name for its type in the module that declares it and in modules that import that module. An `impl` for an alias is one for the type. The name also makes values and patterns, see [Type aliases](#type-aliases). An alias does not change what the same name means elsewhere: a type parameter or a type of another module keeps its own meaning.
- `const` initializers and struct field defaults are evaluated at compile time by `liyana check`, with the same evaluator code generation uses. Integer results are exact and take the declared integer type, so `const A: Int8 = 1;` and `struct S { x: UInt16 = 7 }` are valid; a single literal that does not fit is `E1204` (`const K: UInt8 = 300;`), and a computed result that overflows the declared type, a division or modulo by zero, or a shift by a negative amount or at least the bit width fails with `E1317`. A `Float32` constant is rounded after each operation, as at run time. Constants that depend on each other in a cycle fail with `E1316`, or with `E1347` when one of them belongs to a trait or a type. `String` constants support `==`, `!=`, ordering and `+`.
- A constant or a field default can be a tuple struct, a [newtype](#newtypes) or a [refinement type](#refinement-types): `const HTTP: Port = Port(80);`, also with constants, operators and other tuple structs in it, `const SPAN: Range = Range(1, HTTP.0 + 9);`. `HTTP.0` is a constant value too. `liyana check` computes the invariant of the struct, and a false one is `E1317` (`const ZERO: Port = Port(0);`: `it breaks the invariant of 'Port'`). So is an invariant that the check cannot compute, for example one that calls a function. A struct with named fields is no constant value (`E1287`). Each use of the constant is a new value.
- A constant or a field default can be a list or a tuple of such values: `const PRIMES: Vec[Int] = [2, 3, 5];`, `const NAMES: Vec[(Int, String)] = [(1, "one"), (2, "two")];`, also a list of lists. See [Constant lists](#constant-lists).
- `std.json` serialization (`encode`, `decode_with`, `schema`) needs a type with a JSON form (`E1319`). Plain types have one by their parts. A function value, a `dyn` value, an `Async` value, a type of `std` that stands for a resource, a `Set`, a `Deque` and a `Map` with other keys than `String` have none. See [JSON Forms of Types](./json.md).
- `decode_with` makes no struct that the program could not build: when all fields of a struct are there and its `invariant` is false, the result is `Err(InvalidInput(path))`, at each level of the value. It is no panic, because the text comes from outside. (An `invariant` that panics itself, such as `10 / n > 1` for `n == 0`, panics here too.) `drop` does not run for a value that the program did not receive.
- An object with a key that is there twice is `Err(InvalidInput(path))` for `object_get`, `object_set`, `object_keys`, `object_values` and `decode_with`. JSON does not say which of the values counts, and other programs take the first or the last one.
- Tuple types use `(T, U, ...)`; a single parenthesized type remains grouping, and `(T,)` with a trailing comma is a one-element tuple (`let x = (5,);`, read with `x.0`).
- `_` in a type position is a typed hole: `liyana check` infers the type from use and reports it as warning `E6003` (`fn f(x: Int) -> _ { x + 1 }` warns that `_` is `Int`); `liyana check --show-holes` lists every hole. Replace holes with the inferred types before you finish.
- Extern C-ABI signatures accept only C-compatible scalar/value forms for parameters and returns: `Int`, every fixed-width integer type (`Int8` to `Int128`, `UInt8` to `UInt128`, `ISize`, `USize`, `UInt`), `Bool`, `Float32`, `Float64` (`Float`), `Char`, `String`, and `()`. Any other type (a struct, `Option`, a tuple) is `E2123`, and an extern function cannot declare generic parameters (`E1065`). A `()` return is a C `void` result. A `()` parameter carries no data and is not passed to C: `extern "C" fn abs(u: (), x: Int32) -> Int32` declares the C function `int32_t abs(int32_t)`, and `abs((), -7i32)` calls it with one argument.
- `String` in an extern signature is the current target's `ptr-len-cap` value view (`{ i8*, i64, i64 }` in LLVM); keep native consumers aligned with that layout. The C function borrows a `String` argument: it must not free it or keep the pointer. A `String` that it returns is copied into Liyana's own storage before use, so the C side stays responsible for the memory it returned. See [Memory and Mutability](./memory.md).

## Constant lists

```liyana
import std.io;
import std.vec;

const STEPS: Vec[UInt16] = [1, 10, 100, 1000];
const RANGES: Vec[(Int, Int, String)] = [
    (0x41, 0x5a, "capital letters"),
    (0x61, 0x7a, "small letters"),
];

fn name_of(code: Int) -> String {
    for range in RANGES {
        let (first, last, name) = range;
        if code >= first && code <= last {
            return name;
        };
    }
    "another character"
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(name_of(0x62));
    let more = STEPS.push(10000);
    print_int(more.len() - STEPS.len());
    0
}
```

- The compiler writes the elements into the program, as it does the text of a string literal. A use of the constant and a read of an element ask for no memory and copy nothing, however long the list is. A list literal in a function makes a new list each time the function runs, so use a constant for a table.
- The list is a normal `Vec`. A change makes a copy first, so the constant stays as it is.
- `liyana check` computes each element: one that does not fit its type is `E1204` or `E1317`, and one of another type is `E1288`. An index that is a constant too and is never inside of the list is `E1320` (`STEPS[4]` here).
- An element is a number, a `Bool`, a `Char`, a `String`, or a list, a tuple, a tuple struct or a newtype of them. A value with one owner, such as one with a `drop` method, cannot be an element (`E1287`). There is no constant `Map`: make it in a function, or search a sorted list.
- A constant that belongs to an `impl` with type parameters is computed by the program, so there the list is a new one for each use.

## Type aliases

`type Spot = Point;` gives the type `Point` another name. The two names mean one type, so each can stand where the other one can: in types, in values, in patterns and in front of `::`.

```liyana
import std.io;

struct Point { x: Int, y: Int }
struct Port(Int);
enum Shape { Dot(Point), Empty }
struct Both[A, B] { a: A, b: B }

impl Point {
    const ZERO: Int = 0;
    fn on_axis(x: Int) -> Point { Point { x: x, y: Point::ZERO } }
}

type Spot = Point;
type Web = Port;
type Mark = Shape;
type Pair[T] = Both[T, T];

fn width(mark: Mark) -> Int {
    match mark {
        Mark::Dot(Spot { x, .. }) => x,
        Mark::Empty => Spot::ZERO,
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let Web(number) = Web(8080);
    let pair = Pair { a: Spot::on_axis(1), b: Spot { x: 2, y: 3 } };
    println_int(number + width(Mark::Dot(pair.a)) + pair.b.y);
    0
}
```

- An alias can stand for another alias, and for `Option` and `Result`: with `type Found = Option[Int];`, `Found::Some(1)` and `Found::None` are values.
- **The type arguments of an alias count.** With `type IntPair = Both[Int, Int];`, `IntPair { a: 1, b: "x" }` is an error, and `IntPair { .. }` is no pattern for a `Both[Int, String]` (`E1245`). `Pair { a: 1, b: "x" }` is an error too, because `Pair` has one type for both fields. `Pair::of::[Int](1, 2)` gives the type arguments of the alias first, and then those of the function.
- **The rules of the type stay.** A private field stays private in other modules, also the value of a [newtype](#newtypes), and an alias of a [refinement type](#refinement-types) checks the condition.
- An alias has the lowest rank of all names for a value. A variable, a function, a constant or a variant with the same name goes first.
- An alias of a type that has no name for its values makes none: `type Count = Int;` has no `Count(1)`, and neither has an alias of a tuple or of a function type.

[`type_aliases.liy`](../../examples/core/type_aliases.liy) is a complete program.

## Newtypes

`newtype UserId = Int;` declares a type of its own around a value of another type. Nothing converts between the two, or between two newtypes of the same type, so an `OrderId` in the place of a `UserId` is an error of the check:

```liyana error=E1214
newtype UserId = Int;
newtype OrderId = Int;

fn load(id: UserId) -> Int { id.0 }

fn main() -> Int {
    load(OrderId(7))
}
```

- `UserId(4)` makes a value, `id.0` reads the value in it, and `UserId(n)` is the pattern, also in `let UserId(n) = id;`.
- Between the names of a module nothing is hidden. **For other modules the value is private**: with `pub newtype UserId = Int;` they can pass a `UserId` on, but `UserId(4)`, `id.0` and the pattern `UserId(n)` are `E2102`. The module gives them the functions that they need. `pub newtype Meters = pub Int;` opens the value to all, and `pub(crate) Int` to the package.
- The type can be any type, and the newtype can have type parameters: `newtype Id[T] = Int;` makes `Id[User]` and `Id[Order]` two types.
- A newtype has no operators, methods or traits of the type in it. `a + b` is `E1230`; write `a.0 + b.0`. `impl UserId { .. }` adds methods, and `#[derive(Ord, Hash)]` [core traits](./core-traits.md#derive). It has `Eq` when its value has it, as every struct.
- It costs nothing: a `UserId` has the layout of an `Int`.
- [JSON](./json.md#the-forms) shows the value alone, `4`.
- A constant can be a newtype: `const ROOT: UserId = UserId(0);`.
- `newtype` is a word of the language only before a name where a declaration starts, so it stays usable as a name.

A newtype is a struct with one field without a name. Everything that this reference says about `struct UserId(Int);` holds for it, except the JSON form. `type UserId = Int;` is no new type but another name for `Int`. `newtype Percent = Int where ..;` adds a condition, see [Refinement types](#refinement-types).

[`newtypes.liy`](../../examples/verify/newtypes.liy) is a complete program, and [`newtypes_invalid.liy`](../../examples/verify/newtypes_invalid.liy) shows what the check finds.

## Refinement types

`type Port = Int where 1 <= self && self <= 65535;` declares a type for the integers that fulfill the condition. `self` in the condition is the value. Each `Port` is also an `Int`, but an `Int` becomes a `Port` only through a check:

```liyana
import std.io;

type Port = Int where 1 <= self && self <= 65535;

fn listen(port: Port) -> Int { port }

fn main() -> Int effects { io } capabilities { io } {
    match Port::try_new(8080) {
        Some(port) => println_int(listen(port)),
        None => println_str("no port"),
    };
    0
}
```

**Making a value.** There are two ways, and no other:

- `Port(n)` is for numbers that the program knows to be right. `Port(0)` is an error of the check, and so is each call whose argument can only be wrong there (`E4006`, see [Calls](./contracts.md#calls)). `liyana check --solver` finds more of them (`E4007`). In all other cases the program checks the condition, and a false one panics: `contract_violation{kind:invariant,owner:Port}`.
- `Port::try_new(n)` is for numbers from outside. It returns an `Option[Port]`, with `None` when the condition is false. The compiler makes this function, so an `impl` cannot have one with this name (`E1369`).

```liyana error=E4006
type Port = Int where 1 <= self && self <= 65535;

fn main() -> Int { Port(0) }
```

- A constant can have such a type: `const HTTP: Port = Port(80);`. `liyana check` computes the condition, and a false one is `E1317`.
- A `total` function can use `Port(n)` where the compiler proves the condition, for example after `if n < 1 || n > 65535 { return None; }`. See [Total functions](./effects.md#total-functions).
- [JSON](./json.md) has the bare value, `80`. Reading a value that breaks the condition gives `Err(InvalidInput(path))`.
- Nothing changes the number inside of a `Port`. `port.0 = 0`, `&mut port.0` and a `&mut self` method of `Int` are `E1368`. Give the variable a new value: `port = Port(port + 1);`.

**Reading a value.** A `Port` stands wherever an `Int` can stand, and it becomes one there:

- `let n: Int = port;`, an argument, a field, a returned value and a `match` with numbers take a `Port`.
- Operators work on the `Int`, so `port + 1` is an `Int` and `port += 1` is `E1269`. Two values of one refinement type compare with `==` and `<`, and so do a `Port` and an `Int`.
- Type arguments stay as they are. A `Vec[Port]` is no `Vec[Int]`, and a `RefMut[Port]` no `RefMut[Int]`, because someone could put `0` into it.
- `Port(n)` is also a pattern, and `port.0` the `Int`.

**The condition** has the type `Bool` (`E1203`) and no effects (`E2002`). It can call functions and use constants. When no value fulfills it, it is `E4004`. The base is a number, `Bool`, `Char` or `String` (`E1367`). For a value with parts, take a struct with an `invariant`. The whole condition stands in one place: a refinement type cannot be the base of another one.

**What the compiler knows.** Each `Port` fulfills its condition at each time, so the [verifiers](./contracts.md) count on it:

- A check that is always true is left out: `Port(port - 1)` below `if port > 1`, also in a loop. So are the guards of an operation that cannot fail: `100 / port` needs no check for zero, and `port + 1` none for an overflow.
- So a [total function](./effects.md#total-functions) can make such values and calculate with them. It can call `Port::try_new` when the condition only compares and calculates with operators that cannot fail (`self % 2 == 0`). A condition that calls a function or has `self + 1` can panic, so then `try_new` is not `total` (`E2013`).
- A clause such as `ensures result >= 1` is proved for each function that returns a `Port`. It says nothing about the function, because no `Port` breaks it, so it gets the warning `E4018`.
- The compiler knows a condition that compares `self` with constants, with `&&`, `||` and `!`. Of other ones, such as `self % 2 == 0`, it knows only what the code around `Even(n)` asks in the same way: `if n % 2 == 0 { Even(n) }`. `liyana check --solver` counts on the whole condition of an argument.
- This holds only for a value of the type. An `Int` that was a `Port` before, or an `Int` in a field, has no condition.

```liyana
import std.io;

type Port = Int where 1 <= self && self <= 65535;

total fn below(port: Port) -> Port { if port > 1 { Port(port - 1) } else { port } }

total fn share(port: Port) -> Int { 100 / port + port }

fn main() -> Int effects { io } capabilities { io } {
    println_str(f"{below(Port(80))} {below(Port(1))} {share(Port(50))}");
    0
}
```

**In tests.** A [property](../std-api/testing.md#property-tests) can have a parameter with such a type, and `liyana testgen` makes tests with the first and the last value that the condition allows. `liyana diff --semantic` reports a change of the condition.

**Traits.** A refinement type has the [core traits](./core-traits.md) of its base without a derive: `Port` can be the key of a map. An `impl` of one of them is `E1356`, and `#[derive(..)]` is `E1358`. `debug()` shows the type, `Port(80)`, and `display()` and `f"{port}"` only the number. The hash of a `Port` is not the one of its number. An `impl Port { .. }` and the traits of the program are allowed.

**A newtype with a condition** has both: `newtype Percent = Int where 0 <= self && self <= 100;` is no `Int`, and never above 100. It has `Percent(n)`, `Percent::try_new(n)` and the same checks. Its value is private to the module like the one of each newtype, and then `try_new` is private too. `= pub Int where ..` opens both.

`type Count = Int;` without a condition is no new type but another name for `Int`.

[`refinement_types.liy`](../../examples/verify/refinement_types.liy) is a complete program, and [`refinement_facts.liy`](../../examples/verify/refinement_facts.liy) has total functions with such values. [`refinement_types_invalid.liy`](../../examples/verify/refinement_types_invalid.liy) and [`refinement_values_invalid.liy`](../../examples/verify/refinement_values_invalid.liy) show what the check finds.

## Number types

| Type | Values | Suffix |
|---|---|---|
| `Int8` | `-128` to `127` | `i8` |
| `Int16` | `-32768` to `32767` | `i16` |
| `Int32` | `-2147483648` to `2147483647` | `i32` |
| `Int64` | `-9223372036854775808` to `9223372036854775807` | `i64` |
| `Int128` | `-170141183460469231731687303715884105728` to `170141183460469231731687303715884105727` | `i128` |
| `UInt8` | `0` to `255` | `u8` |
| `UInt16` | `0` to `65535` | `u16` |
| `UInt32` | `0` to `4294967295` | `u32` |
| `UInt64` | `0` to `18446744073709551615` | `u64` |
| `UInt128` | `0` to `340282366920938463463374607431768211455` | `u128` |
| `Int`, `ISize` | the values of `Int64` | – |
| `USize` | the values of `UInt64` | – |
| `Float32` | floating point with 32 bits | `f32` |
| `Float64` | floating point with 64 bits | `f64` |

- `Int` is the integer type for general use.
- `ISize` and `USize` have 64 bits on each system.
- `UInt` is an alias of `USize`, and `Float` is an alias of `Float64`. The two names are the same type.
- `Int`, `Int64` and `ISize` have the same values and are three types, and so are `UInt64` and `USize`.
- The operands of an operator have the same type. There is no conversion between them: `Float32` with `Float64` is an error, and so is `Int8` with `Int16`. The code is `E1230` for arithmetic, `&`, `|`, `^` and shifts, `E1231` for `==` and `!=`, and `E1232` for `<`, `<=`, `>` and `>=`.
- Another suffix is `E0009` for an integer and `E0010` for a float: `1u7`, `1usize`, `1.5u8`.
- [Conversions](./expressions.md) between number types are `as` and methods such as `checked_to_u8`.

## Number literals

A number literal without a suffix has no type of its own. The checker looks for one in this order:

1. **The expected type.** An annotation, a parameter, a field, a payload, a result or an assigned place says the type: `let n: Int16 = 3;`, `let v: Vec[UInt8] = [1, 2];`, `let r: Range[UInt8] = 0..3;`. It reaches the literals inside `-`, `~`, arithmetic, `if`, `match` and blocks: `let n: UInt8 = ~5;`, `let n: Int32 = -(1 + 2);`.
2. **A value beside the literal.** The literal takes the type of that value, and it does not matter which of them comes first.
3. **Nothing says it.** An integer literal is an `Int`, and a literal with a `.` or an exponent is a `Float64`.

| Beside | With `n: UInt8`, each literal is a `UInt8` |
|---|---|
| The other operand | `3 < n`, `n + 3`, `2 * (1 + n)`, `Some(3) == some_byte` |
| The other bound of a range | `0..n`, `for x in n..10 { .. }` |
| The elements of a list | `[1, 2, n]` |
| The arguments for one type parameter | `max(3, n)` for `fn max[T: Ord](a: T, b: T) -> T`, `Pair { a: 3, b: n }` |
| The other branches | `if ready { n } else { 0 }`, `match x { 1 => 0, _ => n }` |

- The order has a reason: in `let total: Int = n + 3;` the literal is an `Int`, so the sum of an `Int` and a `UInt8` is `E1230`. A sum in `UInt8` could overflow, although the result has room. Write `(n as Int) + 3`.
- The count of a shift does not say the type of the value: `1 << n` is `E1230`. Write `1u8 << n`.
- An integer literal never becomes a float. Write `2.0 * x`.
- The type decides the range and the result: `300 < n` is `E1204`, and `~5` is `250` for a `UInt8` and `-6` for an `Int`.
- Values that are empty (`[]`, `None()`) get their type from the values beside them too, see [Generics](generics.md).
- Constants follow the same order: `const IS_LIMIT: Bool = ~5 == LIMIT;`.

## Integers of different types

The paths of an `if`, a `match` or a `loop` (each `break`) can end with integers of different types. The whole expression then has

1. the expected type, when it is an integer type that holds the values of all paths: `let x: Int = if c { a_int8 } else { a_uint8 };`
2. else the type of a path that holds the values of all others: `if c { a_uint8 } else { an_int }` is an `Int`, in both orders.

The other values widen, so nothing is lost. When no type holds them all, as for `Int8` and `UInt8` without an expected type, the expression is an error (`E1220`, `E1221`, `E1274`). An `else if` is an `if` in the `else` branch, so its own paths need a common type first. Widening does not reach into type arguments: `Some(a_uint8)` and `Some(an_int)` are different types.

## Examples

Tuple and unit structs, lossless widening, and `?` on `Option`:

```liyana
struct Meters(Int);
struct Origin;

fn total(a: Meters, b: Meters) -> Int {
    match a {
        Meters(x) => x + b.0,
    }
}

fn widen(small: Int8) -> Int {
    small
}

fn next(o: Option[Int]) -> Option[Int] {
    let v = o?;
    Some(v + 1)
}

fn main() -> Int {
    let o = Origin;
    let n = match o { Origin => 0 };
    let r = match next(Some(1)) { Some(v) => v, None => 0 };
    total(Meters(2), Meters(3)) + widen(4i8) + n + r
}
```

`()` in a local, a parameter, a struct field, a tuple element and a type argument:

```liyana
struct Step {
    done: (),
    weight: Int,
}

struct Slot[T] {
    value: T,
}

fn finish(u: ()) -> () {
    u
}

fn main() -> Int {
    let u = ();
    let mut s = Step { done: finish(u), weight: 40 };
    s.done = ();
    let pair = (s.done, 2);
    let slot: Slot[()] = Slot { value: pair.0 };
    let back: () = slot.value;
    s.weight + pair.1
}
```

A type that contains itself without a `Box` or a `Vec` is rejected:

```liyana error=E1294
enum Tree {
    Leaf,
    Branch(Tree, Tree),
}

fn main() -> Int { 0 }
```

## `Box` and recursive types

`Box[T]` from `std.box` is one value of type `T` on the heap. `box.new_box(value)` makes it, and it takes the value.

A generic wrapper can break a cycle. What matters is where the wrapper stores its type argument. In this example `Link[Node]` keeps the next node in a box. Changing the field to `Option[T]` would put another `Node` inside every node and produce `E1294`.

```liyana
import std.box;

struct Link[T] { next: Option[Box[T]] }
struct Node { value: Int, link: Link[Node] }

fn main() -> Int {
    let end: Link[Node] = Link { next: None() };
    let tail = Node { value: 42, link: end };
    let first = Node { value: 1, link: Link { next: Some(box.new_box(tail)) } };
    match first.link.next {
        Some(node) => (*node).value - 42,
        None => 1,
    }
}
```

```liyana
import std.box;

enum List {
    Nil,
    Cons(Int, Box[List]),
}

struct Point { x: Int, y: Int }

// A pattern looks through a box, so it can go down several cells.
fn describe(list: List) -> Int {
    match list {
        Nil => 0,
        Cons(only, Nil) => only,
        Cons(first, Cons(second, _)) if first == second => first,
        Cons(_, rest) => describe(*rest),
    }
}

fn main() -> Int {
    let list = Cons(1, box.new_box(Cons(4, box.new_box(Cons(4, box.new_box(Nil()))))));
    let mut at = box.new_box(Point { x: 1, y: 2 });
    let before = at;
    (*at).x = 38;                   // `before` keeps the old point
    describe(list) + (*at).x + (*before).x - 1
}
```

- `*b` is the value in the box. It is a place like a field: `*b = v;` and `(*b).x = v;` change it when `b` is `mut`. `*` on a value that is not a `Box` is `E1338`.
- There are no methods or fields to look through: write `(*b).x` and `(*b).size()`.
- A pattern for `T` also matches a `Box[T]`, at any depth, and the checks for missing and unreachable arms know that. A name, such as `rest` above, is the box.
- A `Box[T]` is a value: a copy of it is independent. Copies share the cell until one of them changes. It costs a count, not a copy of the contents. When `T` has one owner (a handle or a `drop` method in a part), so has `Box[T]`. See [Memory](./memory.md#box).
- `a == b` compares the contents, and so do the other [core traits](./core-traits.md): `Box[T]` has `Eq`, `Ord`, `Hash`, `Debug` and `Clone` when `T` has. It has no `Display`; show the contents with `f"{*b}"`.
- A `Box` is no `Map` key or value (`E1292`) and no argument of an `extern "C"` function (`E2123`).

[`box_list.liy`](../../examples/core/box_list.liy), [`box_tree.liy`](../../examples/core/box_tree.liy) and [`box_expression_ast.liy`](../../examples/core/box_expression_ast.liy) are complete programs.
