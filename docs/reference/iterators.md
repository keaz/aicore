# Iterators

AICore supports iterator-driven `for-in` loops and lazy adapter pipelines through `std.iterator`. The protocol is defined in `std/iterator.aic`. The compiler lowers `for` loops in `src/parser.rs` (`desugar_for_iter`, `desugar_for_range`) and checks them in `src/typecheck.rs`.

## Import

```aic
import std.iterator;
```

A non-`std.*` module that contains a `for` loop over a collection or an iterator loads `std.iterator` automatically, so `for item in collection` works without an explicit import. Add the import when you call iterator APIs directly (`iter`, `map`, `filter`, `collect`, ...): without it, and without a `for` loop in the module, `v.iter()` is an unknown method (`E1228`).

## Iterator Protocol

`std.iterator` defines:

- `IterStep[T, S] { item: Option[T], iter: S }`: one step of an iterator, the next item (`None` at the end) and the state that continues the iteration
- `LazyIter[T, S] { state: S, next_fn: Fn(S) -> IterStep[T, S] }`: the iterator that `iter()` returns and that the adapters build
- `Iterator[State, Item]` with `next[A, B](self: State) -> IterStep[Item, State]`
- `Iterable[Collection, Item, State]` with `iter[A, B](self: Collection) -> LazyIter[Item, State]`
- `LazyIterOps[IterType, Item, State]` for the adapter methods

The trait methods `next` and `iter` declare two type parameters (`[A, B]`) that their signatures do not use. An impl of the trait must declare two as well, or the impl does not match the trait (`E1108`). They are no type parameters of the `impl`: an iterator for a generic type has both, `impl[T] Iterator[Stack[T], T] { fn next[A, B](self: Stack[T]) -> IterStep[T, Stack[T]] { .. } }`.

Built-in implementations:

- `Iterable` and `Iterator` for `Vec[T]`, `Set[T]` and `Deque[T]` (items `T`) and for `Map[K, V]` (items `MapEntry[K, V]`, with fields `key` and `value`)
- `Iterator` for `LazyIter[T, S]`
- `Iterator` for `Range[Int]`, in `std.range`. A `for` loop also iterates a `Range` of any other integer type or of `Char` (see below); the compiler steps those ranges itself, since std declares no `next` for them.

## For-In Desugaring

`for value in a..b { ... }` and `for value in a..=b { ... }`, with the range written in the loop head, count directly from `a` to `b` and need no import. The bounds are integers of any type (`Int`, `Int8` to `Int128`, `UInt8` to `UInt128`, `ISize`, `USize`) or `Char`s, and `value` has the bounds' type. `..` excludes `b` and `..=` includes it; when `a` is past the end the body never runs. An inclusive range up to the type's maximum ends there without overflow (`for b in 0u8..=255u8` runs 256 times, `for c in '\u{10FFFE}'..='\u{10FFFF}'` twice). A `Char` range skips the surrogate code points U+D800 to U+DFFF, which are not `Char` values: after `'\u{D7FF}'` comes `'\u{E000}'`. Bounds of any other type cannot be counted (`for x in 0.5..2.5` is `E1311`, as for a range value).

```aic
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

1. `let mut iter = aic_for_into_iter(source);`: when the source's type has a method `iter`, this calls `source.iter()`; otherwise, when the type has a method `next`, the source itself is the iterator state. An inherent method and the methods of `Iterable` and `Iterator` go before a method with the same name of another trait. A type with neither is not iterable (`E1228`).
2. Each pass calls `let step = aic_for_next_iter(iter);`, which is `iter.next()`.
3. `step.item` is matched: on `None` the loop ends; on `Some(value)` the loop stores `step.iter` back into `iter` and runs the body with `value` bound.

`for _ in source { ... }` works the same way and binds no name. For a range in the loop head there is nothing to clean up. For any other source, the loop gives up its item right after `next` returns it, before the body runs, so `break`, `continue` and `return` in the body do not change when or how often that happens. An item with a resource handle or a `drop` method has one owner, so it moves out of the source and is cleaned up there. A shared item goes away with its last copy: the elements of a `Vec` stay in the vector until the loop ends. With `for x in source`, `x` owns its item: an item with a resource handle or a `drop` method is cleaned up at the end of each pass, unless the body moves it. The items that a `break` leaves behind are cleaned up with the source (see [Memory](./memory.md#ownership-of-resource-handles)).

A `Vec` of shared values needs no iterator state: the loop reads the items where they are, and a body that only reads them costs no count and no copy. An item that the body keeps is handed over or shared, see [Ownership of data](./memory.md#ownership-of-data).

So `for` works on collections (`iter`), on iterator states (`next`), and on `Range` values (`let r = 0..3; for i in r { .. }`, with `import std.range`). A `Range[Int]` uses std's `Iterator` impl; a `Range` of any other integer type or of `Char` is stepped by the compiler in the same way, as the loop head does it (`..` and `..=`, empty ranges, the type's maximum, the surrogate gap). The range can be stored in a variable, borrowed (`for c in &r`), passed to a function and returned from one:

```aic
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

```aic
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

## Custom Iterator Example

A custom type takes part in `for-in` when it implements `Iterator` (a `next` method) or `Iterable` (an `iter` method):

```aic
import std.iterator;

struct Counter {
    current: Int,
    limit: Int,
}

impl Iterator[Counter, Int] {
    fn next[A, B](self: Counter) -> IterStep[Int, Counter] {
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

`main` returns `13` (`0 + 1 + 2 + 3 + 4` and `0 + 1 + 2`). An inherent method works the same way: `impl Counter { fn next(self) -> IterStep[Int, Counter] { .. } }` needs no type parameters.

A struct literal in the `for` head must be in parentheses, as in every [head](./syntax.md#expressions). The `{` after a name starts the loop body there. `aic diag apply-fixes` adds the parentheses:

```aic error=E1377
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
