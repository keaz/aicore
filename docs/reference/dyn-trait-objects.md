# Dyn Trait Objects

See also: [Types](./types.md), [Generics](./generics.md), [Expressions](./expressions.md), [Memory](./memory.md)

This page describes runtime trait objects using `dyn Trait`. Object safety is checked in `src/typecheck.rs`; the fat pointer, vtables and dispatch are generated in `src/codegen/generator_core.rs`.

## What `dyn Trait` means

`dyn Trait` is a runtime-dispatch type. Values are stored as a fat pointer:

- `data_ptr`: pointer to heap-allocated concrete value
- `vtable_ptr`: pointer to method table for `(Trait, ConcreteType)`

A concrete value becomes a `dyn Trait` where that type is expected (a `let` annotation, an argument, a return value, a `Vec[dyn Trait]` element). The concrete type needs an `impl Trait[ConcreteType]`. Method calls like `h.method(...)` are dispatched through the vtable at runtime.

## Basic usage

```aic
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

`dyn Trait` can be used inside container types such as `Vec` and `Option`.

```aic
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
    let mut items: Vec[dyn Handler] = vec.new_vec();
    items = vec.push(items, A { base: 10 });
    items = vec.push(items, B { base: 20 });
    items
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
- Trait methods must not be generic.
- The first method parameter must be `Self`.
- `Self` may only appear in the receiver position (`other: Self` and `o: Option[Self]` are rejected).
- `Self` may not appear in return types (`-> Self`, `-> Option[Self]`).

Violations are reported by `aic check` as `E1370` where the trait is used as `dyn Trait`; a trait that is never used as `dyn` is not checked for object safety.

Because a `dyn` trait has no type parameters, it cannot be a generic bound (`T: Handler` is `E1259`): bounds need a trait whose one type parameter is the implementing type (see [Generics](./generics.md)). Declare two traits if you need both.

```aic error=E1370
trait Cmp {
    fn same(self: Self, other: Self) -> Bool;
}

fn check(c: dyn Cmp) -> Int { 0 }

fn main() -> Int { 0 }
```

## Current impl syntax note

To implement a non-generic trait for a concrete type, write the type in brackets after the trait name: `impl TraitName[ConcreteType] { ... }`. The receiver can be written `self: ConcreteType` or `self`:

```aic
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

```aic error=E1324
trait Greeter {
    fn greet(self: Self) -> Int;
}

struct Person { age: Int }

impl Greeter for Person {
    fn greet(self: Person) -> Int { self.age }
}

fn main() -> Int { 0 }
```
