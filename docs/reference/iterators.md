# Iterators

Liyana supports iterator-driven `for-in` loops and lazy adapter pipelines through `std.iterator`. The protocol is defined in `std/iterator.liy`. The compiler lowers `for` loops in `src/parser.rs` (`desugar_for_iter`, `desugar_for_range`) and checks them in `src/typecheck.rs`.

## Import

```liyana
import std.iterator;
```

A non-`std.*` module that contains a `for` loop over a collection or an iterator loads `std.iterator` automatically, so `for item in collection` works without an explicit import. Add the import when you call iterator APIs directly (`iter`, `map`, `filter`, `collect`, ...): without it, and without a `for` loop in the module, `v.iter()` is an unknown method (`E1228`).

## Iterator Protocol

`std.iterator` defines:

- `IterStep[T, S] { item: Option[T], iter: S }`: one step of an iterator, the next item (`None` at the end) and the state that continues the iteration
- `LazyIter[T, S] { state: S, next_fn: Fn(S) -> IterStep[T, S] }`: the iterator that `iter()` returns and that the adapters build
- `Iterator[State]`: a type that steps through items. It says with `type Item` what the items are, and has `fn next(self: State) -> IterStep[Self::Item, State]`
- `Iterable[Collection]`: a type that makes an iterator over its items. It has `type Item`, `type State` for the state of the iterator, and `fn iter(self: Collection) -> LazyIter[Self::Item, Self::State]`
- `LazyIterOps[IterType, Item, State]` for the adapter methods

Both traits have one type parameter and [associated types](./generics.md#associated-types), so they can be [bounds](#iterators-in-generic-functions). [Before](#from-the-former-traits), the types stood in the head of the `impl`.

Built-in implementations:

- `Iterable` and `Iterator` for `Vec[T]`, `Set[T]` and `Deque[T]` (items `T`) and for `Map[K, V]` (items `MapEntry[K, V]`, with fields `key` and `value`)
  - `iter()` of a `Map` or `Set` makes a list of the entries first, in the order of `map.entries` and `set.to_vec`. So a `for` loop does not use the map up, and its body can change the map: the loop goes on through the list. The state of the iterator is a `Vec`.
  - `next` of a `Map` or `Set` makes this list in each call. A function with the bound `Iterator` that gets a large map is therefore slow: give it `m.iter()`, or use the bound `Iterable`.
- `Iterator` for `LazyIter[T, S]`
- `Iterator` for `Range[Int]`, in `std.range`. A `for` loop also iterates a `Range` of any other integer type or of `Char` (see below); the compiler steps those ranges itself, since std declares no `next` for them.

## For-In Desugaring

`for value in a..b { ... }` and `for value in a..=b { ... }`, with the range written in the loop head, count directly from `a` to `b` and need no import. The bounds are integers of any type (`Int`, `Int8` to `Int128`, `UInt8` to `UInt128`, `ISize`, `USize`) or `Char`s, and `value` has the bounds' type. `..` excludes `b` and `..=` includes it; when `a` is past the end the body never runs. An inclusive range up to the type's maximum ends there without overflow (`for b in 0u8..=255u8` runs 256 times, `for c in '\u{10FFFE}'..='\u{10FFFF}'` twice). A `Char` range skips the surrogate code points U+D800 to U+DFFF, which are not `Char` values: after `'\u{D7FF}'` comes `'\u{E000}'`. Bounds of any other type cannot be counted (`for x in 0.5..2.5` is `E1311`, as for a range value).

```liyana
fn letters() -> Int {
    let mut count = 0;
    for c in 'a'..='z' {
        count += 1;
    }
    for b in 250u8..=255u8 {
        count += 1;
    }
    count
}
```

Every other `for value in source { ... }` lowers to a compiler-generated loop:

1. `let mut iter = aic_for_into_iter(source);`: when the source's type has a method `iter`, this calls `source.iter()`; otherwise, when the type has a method `next`, the source itself is the iterator state. An inherent method and the methods of `Iterable` and `Iterator` go before a method with the same name of another trait. An `impl` for all types with a bound (`impl[T: Steps] Iterator[T]`) counts too. A type with neither is not iterable (`E1228`). For a type parameter its bounds decide: `Iterable` or `Iterator`.
2. Each pass calls `let step = aic_for_next_iter(iter);`, which is `iter.next()`.
3. `step.item` is matched: on `None` the loop ends; on `Some(value)` the loop stores `step.iter` back into `iter` and runs the body with `value` bound.

`for _ in source { ... }` works the same way and binds no name. For a range in the loop head there is nothing to clean up. For any other source, the loop gives up its item right after `next` returns it, before the body runs, so `break`, `continue` and `return` in the body do not change when or how often that happens. An item with a resource handle or a `drop` method has one owner, so it moves out of the source and is cleaned up there. A shared item goes away with its last copy: the elements of a `Vec` stay in the vector until the loop ends. With `for x in source`, `x` owns its item: an item with a resource handle or a `drop` method is cleaned up at the end of each pass, unless the body moves it. The items that a `break` leaves behind are cleaned up with the source (see [Memory](./memory.md#ownership-of-resource-handles)).

A `Vec` of shared values needs no iterator state: the loop reads the items where they are, and a body that only reads them costs no count and no copy. An item that the body keeps is handed over or shared, see [Ownership of data](./memory.md#ownership-of-data).

So `for` works on collections (`iter`), on iterator states (`next`), and on `Range` values (`let r = 0..3; for i in r { .. }`, with `import std.range`). A `Range[Int]` uses std's `Iterator` impl; a `Range` of any other integer type or of `Char` is stepped by the compiler in the same way, as the loop head does it (`..` and `..=`, empty ranges, the type's maximum, the surrogate gap). The range can be stored in a variable, borrowed (`for c in &r`), passed to a function and returned from one:

```liyana
import std.range;

fn count_all(r: Range[Char]) -> Int {
    let mut n = 0;
    for c in r {
        n += 1;
    }
    n
}

fn high_bytes() -> Range[UInt8] {
    250u8..=255u8
}

fn demo() -> Int {
    let mut n = count_all('a'..'d');
    for b in high_bytes() {
        n += 1;
    }
    n
}
```

A `Range` whose elements cannot be counted is not iterable (`E1228`): `range.new_range(0.5, 2.5, false)` builds a `Range[Float64]`, and a generic `Range[T]` is not iterable either. When `next` returns a state of another type than the iterator (`fn next(self: Counter) -> IterStep[Int, Other]`), the loop reports `E1269` and names both types.

## Lazy Adapters

`LazyIterOps` adapters are lazy and chainable:

- `map`
- `filter`
- `take`
- `skip`
- `enumerate` (items `EnumeratedValue[T]`, fields `index` and `value`)
- `zip` (items `ZipPair[T, U]`, fields `left` and `right`)
- `chain`
- `collect` (materialize to `Vec`)

Example:

```liyana
import std.iterator;
import std.vec;

fn gt_two(x: Int) -> Bool { x > 2 }
fn double(x: Int) -> Int { x * 2 }

fn main() -> Int {
    let mut v: Vec[Int] = vec.new_vec();
    v = vec.push(v, 1);
    v = vec.push(v, 2);
    v = vec.push(v, 3);
    v = vec.push(v, 4);

    let out = v.iter().map(double).filter(gt_two).take(2).collect();

    let mut total = 0;
    for item in out {
        total = total + item;
    };
    total
}
```

Here `out` is `[4, 6]` and `main` returns `10`.

## Iterators in Generic Functions

`I: Iterator` and `C: Iterable` are bounds as any other one. `I::Item` is the type of the items, `where I::Item: Display` asks for a trait of them, and `I: Iterator[Item = Int]` accepts only iterators over `Int`:

```liyana
import std.io;
import std.iterator;
import std.option;
import std.range;
import std.traits;
import std.vec;

fn sum[I: Iterator[Item = Int]](numbers: I) -> Int {
    let mut total = 0;
    for number in numbers {
        total += number;
    }
    total
}

fn largest[I: Iterator](items: I) -> Option[I::Item] where I::Item: Ord {
    let mut best: Option[I::Item] = None;
    for item in items {
        best = match best {
            Some(other) if item < other => Some(other),
            _ => Some(item),
        };
    }
    best
}

fn find[I: Iterator](items: I, fits: Fn(I::Item) -> Bool) -> Option[I::Item] {
    for item in items {
        if fits(item) { return Some(item); }
    }
    None
}

fn tripled[C: Iterable[Item = Int]](numbers: C) -> Vec[Int] {
    numbers.iter().map(|n: Int| -> Int { n * 3 }).collect()
}

fn main() -> Int effects { io } capabilities { io } {
    let numbers = [4, 9, 2];
    println_int(sum(numbers)); // 15
    println_int(sum(numbers.iter().filter(|n| n > 3))); // 13
    println_int(sum(1..4)); // 6
    println_str(largest(["pear", "plum", "fig"]).unwrap_or("nothing")); // plum
    println_int(find(numbers, |n| n % 2 == 1).unwrap_or(0)); // 9
    println_int(sum(tripled(numbers))); // 45
    0
}
```

- `Vec`, `Set`, `Deque` and `Map` have both traits. `LazyIter`, the result of an adapter, has only `Iterator`, and so has `Range[Int]`. A function with `I: Iterator` therefore takes the most kinds of values. Ask for `C: Iterable` when the function uses the adapters.
- With both bounds, `for` starts with `iter`, as for a type that has both. When another bound has a method `next` or `iter` too, the loop takes the one of `std.iterator`.
- A loop over a type parameter without one of the bounds is `E1228`, and the help says which bound to add.
- `let step = items.next();` steps by hand: `step.item` is the item and `step.iter` the iterator for the rest.
- An iterator can hold another one: `struct Peeked[I: Iterator] { rest: I, next: Option[I::Item] }`. `examples/core/generic_iterators.liy` has a complete one.
- `Range[Int]` is the only range with `Iterator`. A loop can step other ranges, such as `0u8..=255u8`, but a generic function cannot take them.

## Custom Iterator Example

A custom type takes part in `for-in` when it implements `Iterator` (a `next` method) or `Iterable` (an `iter` method):

```liyana
import std.iterator;

struct Counter {
    current: Int,
    limit: Int,
}

impl Iterator[Counter] {
    type Item = Int;

    fn next(self: Counter) -> IterStep[Int, Counter] {
        if self.current < self.limit {
            IterStep {
                item: Some(self.current),
                iter: Counter {
                    current: self.current + 1,
                    limit: self.limit,
                },
            }
        } else {
            IterStep {
                item: None,
                iter: self,
            }
        }
    }
}

fn main() -> Int {
    let mut total = 0;
    let counter = Counter { current: 0, limit: 5 };
    for value in counter {
        total = total + value;
    };
    for value in (Counter { current: 0, limit: 3 }) {
        total = total + value;
    };
    total
}
```

`main` returns `13` (`0 + 1 + 2 + 3 + 4` and `0 + 1 + 2`). An inherent method works in a loop too, `impl Counter { fn next(self) -> IterStep[Int, Counter] { .. } }`, but a function with `I: Iterator` takes only types with the `impl` of the trait.

The adapters start with `iter`, so an own iterator has them when it implements `Iterable` too:

```liyana
import std.io;
import std.iterator;

struct Countdown {
    from: Int,
}

impl Iterator[Countdown] {
    type Item = Int;

    fn next(self: Countdown) -> IterStep[Int, Countdown] {
        if self.from <= 0 {
            IterStep { item: None, iter: self }
        } else {
            IterStep { item: Some(self.from), iter: Countdown { from: self.from - 1 } }
        }
    }
}

impl Iterable[Countdown] {
    type Item = Int;
    type State = Countdown;

    fn iter(self: Countdown) -> LazyIter[Int, Countdown] {
        LazyIter { state: self, next_fn: |rest: Countdown| -> IterStep[Int, Countdown] { rest.next() } }
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let start = Countdown { from: 4 };
    for n in start.iter().map(|n: Int| -> Int { n * 10 }).skip(2) {
        println_int(n); // 20, 10
    };
    0
}
```

A struct literal in the `for` head must be in parentheses, as in every [head](./syntax.md#expressions). The `{` after a name starts the loop body there. `liyana diag apply-fixes` adds the parentheses:

```liyana error=E1377
struct Counter {
    current: Int,
    limit: Int,
}

fn main() -> Int {
    let mut total = 0;
    for value in Counter { current: 0, limit: 5 } {
        total = total + value;
    };
    total
}
```

## From the Former Traits

Until the traits had associated types, the type of the items was a type argument, and the methods had two type parameters without a use:

```liyana error=E1345
import std.iterator;

struct Counter {
    current: Int,
}

impl Iterator[Counter, Int] {
    fn next[A, B](self: Counter) -> IterStep[Int, Counter] {
        IterStep { item: Some(self.current), iter: Counter { current: self.current + 1 } }
    }
}
```

This form is `E1345`. `liyana diag apply-fixes <file>` rewrites each such `impl` of `Iterator` and `Iterable`: the types go from the head into the block, and the type parameters of the method go away. The method itself does not change. By hand:

| Before | Now |
|---|---|
| `impl Iterator[Counter, Int] {` | `impl Iterator[Counter] {` and `type Item = Int;` |
| `impl[T] Iterable[Bag[T], T, Vec[T]] {` | `impl[T] Iterable[Bag[T]] {` and `type Item = T; type State = Vec[T];` |
| `fn next[A, B](self: Counter)` | `fn next(self: Counter)` |
| `fn iter[A, B](self: Bag[T])` | `fn iter(self: Bag[T])` |
| `trait Numbers[S]: Iterator[S, Int]` | `trait Numbers[S: Iterator[Item = Int]]` |
