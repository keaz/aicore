# 06 Generics

## Goal
Write reusable types and functions with type parameters.

## Syntax you need
- Declare generic parameters with brackets: `struct Pair[T, U]`.
- Generic functions use the same bracket form: `fn id[T](x: T) -> T`.
- Instantiate generic types with concrete arguments: `Pair[Int, Bool]`.
- Type arguments are often inferred from call arguments.
- Trait-bounded generics use `T: TraitName` when constraints are required.

## Runnable snippet
```liyana
import std.io;

struct Pair[T, U] {
    left: T,
    right: U,
}

fn pair_first[T, U](x: Pair[T, U]) -> T {
    x.left
}

fn main() -> Int effects { io } capabilities { io } {
    let pair = Pair { left: 42, right: true };
    print_int(pair_first(pair));
    0
}
```

## Run it
```bash
liyana run examples/e5/generic_pair.liy
```

Expected output:
```text
42
```

## A trait
A trait is a list of functions that a type promises to have. An `impl` keeps the promise for one type. A generic function with `T: Priced` takes each type that has made the promise, so it can call `price`.

```liyana
import std.io;

trait Priced[T] {
    fn price(self: Self) -> Int;
}

struct Book {
    pages: Int,
}

struct Ticket {
    zones: Int,
}

impl Priced[Book] {
    fn price(self: Book) -> Int {
        5 + self.pages / 50
    }
}

impl Priced[Ticket] {
    fn price(self: Ticket) -> Int {
        self.zones * 3
    }
}

fn price_for_two[T: Priced](item: T) -> Int {
    item.price() * 2
}

fn main() -> Int effects { io } capabilities { io } {
    println_int(price_for_two(Book { pages: 200 }));
    println_int(price_for_two(Ticket { zones: 4 }));
    0
}
```

A book with 200 pages costs 9, and a ticket for 4 zones costs 12. The program prints the price for two of each:
```text
18
24
```

## What to remember
- Generic arity must match declarations (`Pair[T, U]` needs two type arguments).
- Generic substitution is enforced for function calls, struct construction, and field access.
- Without the bound, `price_for_two` cannot call `price`, because not each type has this function.
- `Self` in a trait stands for the type that implements it.
