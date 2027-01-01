# Dyn Trait Objects

See also: [Types](./types.md), [Generics](./generics.md), [Expressions](./expressions.md), [Memory](./memory.md)

This page describes runtime trait objects using `dyn Trait`. Object safety is checked in `src/typecheck.rs`; the fat pointer, vtables and dispatch are generated in `src/codegen/generator_core.rs` and `src/codegen/generator_dyn.rs`.

## What `dyn Trait` means

`dyn Trait` is a runtime-dispatch type. Values are stored as a fat pointer:

- `data_ptr`: pointer to the concrete value
- `vtable_ptr`: pointer to method table for `(Trait, ConcreteType)`

A concrete value becomes a `dyn Trait` where that type is expected (a `let` annotation, an argument, a return value, a `Vec[dyn Trait]` element). The concrete type needs an `impl Trait[ConcreteType]`. The compiler uses the vtable for a call such as `h.method(...)`. When the concrete type is known, the native optimizer can resolve the call directly. The table also has the methods that the `impl` leaves out because the trait has a [default body](./generics.md#default-method-bodies) for them.

A trait object usually has a counted box on the heap. When an immutable local holds a small struct of scalar fields and its only use is a method call in the next statement, the compiler can keep that box in the current frame. The method still gets the same receiver. A value stored in a collection, returned or captured by a closure keeps its counted box. Compare [a local receiver](../../benchmarks/memory/traits/receivers.liy) with the [list of handlers](../../examples/core/dyn_trait_objects.liy).

The branches of an `if`, the arms of a `match` and the values of `break` are such places too, so they can give values of different types:

```liyana
trait Handler {
    fn value(self: Self) -> Int;
}

struct Fast { base: Int }
struct Safe { base: Int }

impl Handler[Fast] { fn value(self: Fast) -> Int { self.base } }
impl Handler[Safe] { fn value(self: Safe) -> Int { self.base + 1 } }

fn pick(fast: Bool) -> dyn Handler {
    if fast { Fast { base: 1 } } else { Safe { base: 1 } }
}
```

When one path is a `dyn Handler` already, the others turn into one, also without an expected type. A path without a value (`()`) does not, and without an expected `dyn` type the paths need one type (`E1220`, `E1221`, `E1274`).

## Basic usage

```liyana
trait Handler {
    fn value(self: Self) -> Int;
}

struct PlusOne { base: Int }

impl Handler[PlusOne] {
    fn value(self: PlusOne) -> Int {
        self.base + 1
    }
}

fn score(h: dyn Handler) -> Int {
    h.value()
}

fn main() -> Int {
    let h: dyn Handler = PlusOne { base: 41 };
    score(h)
}
```

## Collections and wrappers

`dyn Trait` can be used inside container types such as `Vec`, `Option`, `Result`, tuples and generic structs.

- A new container takes values of different types: `let v: Vec[dyn Handler] = [A { base: 1 }, B { base: 2 }];`. The type that the context expects decides, so the annotation, the parameter type or the return type must name `dyn Handler`. The same holds for `Some(..)`, `Ok(..)`, `Err(..)`, a tuple, the variants of an enum, a generic struct and a generic function whose result has the type.
- A container that exists already is not converted. With `let a = [A { base: 1 }];`, `let v: Vec[dyn Handler] = a;` is `E1204` and passing `a` for a `Vec[dyn Handler]` is `E1214`. A conversion would have to copy the container and put each element in a new box, which one line of code should not do unseen. The help text of the error says so. Annotate the first name, or build a new container from the elements.

```liyana
import std.vec;

trait Handler {
    fn value(self: Self) -> Int;
}

struct A { base: Int }
struct B { base: Int }

impl Handler[A] {
    fn value(self: A) -> Int { self.base + 1 }
}

impl Handler[B] {
    fn value(self: B) -> Int { self.base + 2 }
}

fn total(v: Option[dyn Handler]) -> Int {
    match v {
        Some(h) => h.value(),
        None => 0,
    }
}

fn build() -> Vec[dyn Handler] {
    [A { base: 10 }, B { base: 20 }]
}

fn main() -> Int {
    let mut sum = 0;
    for h in build() {
        sum = sum + h.value();
    }
    let one: dyn Handler = B { base: 1 };
    sum + total(Some(one)) + total(None)
}
```

`main` returns `36`: the two handlers give `11 + 22`, and `Some(one)` gives `3`.

## Object-safety rules

A trait can be used as `dyn Trait` only when it is object-safe:

- Trait-level generics are not allowed.
- Trait methods must not be generic. This and the next rules also hold for a method with a default body.
- The first method parameter must be `Self`.
- `Self` may only appear in the receiver position (`other: Self` and `o: Option[Self]` are rejected).
- `Self` may not appear in return types (`-> Self`, `-> Option[Self]`).
- [Constants](./generics.md#associated-constants) and [associated types](./generics.md#associated-types) are not allowed: the value does not say which one is meant.
- All [supertraits](#supertraits) follow these rules too. `Eq`, `Ord` and `Clone` do not, because their methods take or return a second value of the type.

Violations are reported by `liyana check` as `E1370` where the trait is used as `dyn Trait`; a trait that is never used as `dyn` is not checked for object safety.

Because a `dyn` trait has no type parameters, it cannot be a generic bound (`T: Handler` is `E1259`): bounds need a trait whose one type parameter is the implementing type (see [Generics](./generics.md)). Declare two traits if you need both.

```liyana error=E1370
trait Cmp {
    fn same(self: Self, other: Self) -> Bool;
}

fn check(c: dyn Cmp) -> Int { 0 }

fn main() -> Int { 0 }
```

## Supertraits

A `dyn Solid` has the methods of `Solid` and of all its [supertraits](./generics.md#supertraits). Where a `dyn Shape` is expected, a `dyn Solid` becomes one when `Shape` is a supertrait of `Solid`, also over several levels.

```liyana
trait Shape {
    fn area(self: Self) -> Int;
}

trait Solid: Shape {
    fn height(self: Self) -> Int;
}

struct Crate { side: Int }

impl Shape[Crate] {
    fn area(self: Crate) -> Int { self.side * self.side }
}

impl Solid[Crate] {
    fn height(self: Crate) -> Int { self.side }
}

fn area_of(shape: dyn Shape) -> Int { shape.area() }

fn main() -> Int {
    let solid: dyn Solid = Crate { side: 3 };
    solid.height() * solid.area() + area_of(solid) - 36
}
```

- The conversion copies nothing. The new value has the same box and the vtable of the supertrait. The value in the box ends with the last value that uses the box, as before.
- The other direction is an error: a `dyn Shape` does not become a `dyn Solid`, because the type in the box may have no `impl Solid`.
- A container that exists is not converted: a `Vec[dyn Solid]` is not a `Vec[dyn Shape]`. A new `Vec[dyn Shape]` takes a `dyn Solid` as an element.
- A supertrait can have type parameters: `trait Count: Convert[Self, Int]`. The `dyn Count` has its methods, and there is no `dyn Convert` to turn it into.
- When two supertraits have a method with one name, a call of it is `E2104`. Convert the value first: `let left: dyn Left = value;`. A method of the trait itself hides those of its supertraits.
- `Display`, `Debug` and `Hash` can be supertraits. Then `value.display()` works on the `dyn` value. The interpolation `f"{value}"` does not: a `dyn` type has no core traits of its own.
- A `dyn` value does not satisfy a bound, also not one of a supertrait.
- The box keeps its value, and each method call works with this value. So a value with a `drop` method or a handle in it does not go into a `dyn` value when a method of the trait changes `self` (`E1327`): the change would be lost. See [Changes of a value with one owner](./memory.md#changes-of-a-value-with-one-owner).

## Current impl syntax note

To implement a non-generic trait for a concrete type, write the type in brackets after the trait name: `impl TraitName[ConcreteType] { ... }`. The receiver can be written `self: ConcreteType` or `self`:

```liyana
trait Greeter {
    fn greet(self: Self) -> Int;
}

struct Person { age: Int }

impl Greeter[Person] {
    fn greet(self) -> Int { self.age }
}

fn main() -> Int {
    let g: dyn Greeter = Person { age: 30 };
    let direct = Person { age: 1 }.greet();
    g.greet() + direct
}
```

This is the current supported trait-impl surface for dyn-dispatchable traits. The Rust form `impl Greeter for Person` is rejected:

```liyana error=E1324
trait Greeter {
    fn greet(self: Self) -> Int;
}

struct Person { age: Int }

impl Greeter for Person {
    fn greet(self: Person) -> Int { self.age }
}

fn main() -> Int { 0 }
```
