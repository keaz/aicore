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

The trait methods `next` and `iter` declare two type parameters (`[A, B]`) that their signatures do not use. An impl of the trait must declare two as well, or the impl does not match the trait (`E1108`).

Built-in implementations:

- `Iterable` and `Iterator` for `Vec[T]`, `Set[T]` and `Deque[T]` (items `T`) and for `Map[K, V]` (items `MapEntry[K, V]`, with fields `key` and `value`)
- `Iterator` for `LazyIter[T, S]`
- `Iterator` for `Range[Int]`, in `std.range`

## For-In Desugaring

`for value in a..b { ... }` and `for value in a..=b { ... }`, with the range written in the loop head, count directly from `a` to `b` and need no import. An inclusive range up to the type's maximum ends without overflow. A `Char` range in the loop head (`for c in 'a'..'z'`) is not supported yet: it is rejected with `E1230`.

Every other `for value in source { ... }` lowers to a compiler-generated loop:

1. `let mut iter = aic_for_into_iter(source);`: when the source's type has a method `iter`, this calls `source.iter()`; otherwise, when the type has a method `next`, the source itself is the iterator state. A type with neither is not iterable (`E1228`).
2. Each pass calls `let step = aic_for_next_iter(iter);`, which is `iter.next()`.
3. `step.item` is matched: on `None` the loop ends; on `Some(value)` the loop stores `step.iter` back into `iter` and runs the body with `value` bound.

So `for` works on collections (`iter`), on iterator states (`next`), and on `Range[Int]` values (`let r = 0..3; for i in r { .. }`, with `import std.range`). Range values of other element types are not iterable yet (`E1214`/`E1269`).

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

A struct literal in the `for` head must be in parentheses. Without them the parser reads its `{` as the start of the loop body:

```aic error=E1030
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
