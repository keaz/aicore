# Maps and Sets

See also: [Core Traits](./core-traits.md), [Memory](./memory.md), [Objects and Threads](../io-concurrency-runtime.md#objects-and-threads)

`std.map` has `Map[K, V]`, a hash map, and `std.set` has `Set[T]`, a set of values without duplicates. A `Set[T]` is a `Map[T, Int]` inside, so everything on this page about keys is true for its members too.

```aic
import std.io;
import std.map;
import std.traits;
import std.vec;

struct Place { row: Int, col: Int }

impl Hash[Place] {
    fn hash(self: Place) -> UInt64 { (self.row, self.col).hash() }
}

fn main() -> Int effects { io } capabilities { io } {
    let mut notes: Map[Place, Vec[String]] = map.new_map();
    notes = map.insert(notes, Place { row: 1, col: 2 }, ["first", "second"]);
    match map.get(notes, Place { row: 1, col: 2 }) {
        Some(texts) => print_int(vec.vec_len(texts)),
        None => print_int(0),
    };
    0
}
```

## Keys

A key type needs `Hash` and `Eq` (`E1361` otherwise).

- `Int` and the other integer types, `Bool`, `Char`, `String`, `Bytes` and `()` have both.
- `Option`, `Result`, tuples, `Vec`, `Deque` and `Box` have both when their parts have them.
- A struct or enum of the program has `Eq` when its parts have it. It needs a `#[derive(Hash)]`, which hashes all parts, or an `impl Hash`. See [Derive](./core-traits.md#derive).
- `Float` has no `Hash`, because NaN is not equal to itself. Use a rounded number or a text.

Equal keys must have equal hashes. If an `impl Eq` ignores a field, the `impl Hash` has to ignore it too. Many keys with the same hash are correct but slow.

`eq` and `cmp` of a key run while the map is locked. They must not use the map that they are called for. `hash` runs before.

### Keys from outside

A map that takes its keys from outside, such as the names of HTTP headers, is safe against keys that somebody chose to make it slow. Each process has a random seed for the hashes in its maps, so nobody can know which keys have the same hash.

| Key type | Protected |
| --- | --- |
| `String`, `Bytes`, integers, `Char` and `Bool` | yes |
| `Option`, `Result`, tuples, `Vec`, `Deque` and `Box` of these types | yes |
| a struct or enum with `#[derive(Hash)]` and parts of these types | yes |
| a type with an `impl Hash` of the program, also as a part of another key | no |

An `impl Hash` returns the hash that `hash()` has everywhere in the program, and that one is known. For keys from outside, use `#[derive(Hash)]`, or a tuple of the fields as the key instead of the struct.

The seed changes neither `hash()`, which gives the same value in every run, nor the order of a map.

## Values

A value can be of any type that is data: numbers, texts, structs, enums, `Vec`, `Box`, recursive types, function values, `dyn` values and `()`.

A type with one owner cannot be a key or a value (`E1362`). That is a resource handle (also a `Map` or `Set`), a future, a type with a `drop` method, and every type with one of these in it. `map.get` returns a copy of the value, and a value with one owner has no copies. Keep such values in a `Vec` and store the index of each value in the map:

```aic
import std.map;
import std.vec;

struct Tables { all: Vec[Map[Int, Int]], by_name: Map[String, Int] }

fn add(tables: Tables, name: String, table: Map[Int, Int]) -> Tables {
    let index = vec.vec_len(tables.all);
    Tables {
        all: vec.push(tables.all, table),
        by_name: map.insert(tables.by_name, name, index),
    }
}

fn main() -> Int {
    let mut tables = Tables { all: [], by_name: map.new_map() };
    tables = add(tables, "scores", map.new_map());
    map.size(tables.by_name) - 1
}
```

References (`Ref[T]`, `RefMut[T]`) cannot be stored either (`E1362`).

A generic function can use its type parameter as a key without a bound. Each call is then checked with its type, and the error is at the call.

## Order

`map.keys`, `map.values`, `map.entries`, `set.to_vec`, a `for` loop and `debug()` use one order:

| Key type | Order |
|---|---|
| has `Ord` | ascending keys |
| has no `Ord` | the order in which the keys came into the map |

- An `impl Ord` of the program decides the order of its type. Keys that `cmp` calls equal, but `==` does not, stay in the order in which they came.
- Without `Ord`, a new value for a key that is in the map keeps the place of the key. A key that was removed and comes back is the last one.
- The order never depends on the hashes or on addresses. The same calls give the same order in each run and on each platform, and a change of an `impl Hash` does not change it.
- `UInt64` keys are compared as unsigned numbers.

## Functions

| Function | What it does | Time |
|---|---|---|
| `new_map()` | An empty map | O(1) |
| `insert(m, k, v)` | Puts `v` under `k`. When the map has an equal key, that key stays and its old value goes | O(1) on average |
| `get(m, k)` | The value, or `None` | O(1) on average |
| `contains_key(m, k)` | Whether there is a value | O(1) on average |
| `remove(m, k)` | Takes the key and its value out | O(1) on average |
| `clear(m)` | Takes all entries out | O(n) |
| `size(m)` | The number of entries | O(1) |
| `keys(m)`, `values(m)`, `entries(m)` | A new `Vec` in the order of the map | O(n log n) with `Ord`, O(n) without |
| `close_map(m)` | Ends the map before its owner does | O(n) |

`insert`, `remove` and `clear` change the map and return it: `m = map.insert(m, k, v);`. A function that does this with a map of its caller takes a `RefMut[Map[K, V]]` or returns the map, otherwise it is [`E1378`](./memory.md#changes-of-a-map-or-set-of-the-caller).

`for entry in m { .. }` goes through `entries(m)`, and `for item in s { .. }` through `set.to_vec(s)`. The list is made once, before the first turn, so the body can change the map or set: `m = map.remove(m, entry.key);`. The loop does not see the change.

A program that has no memory for a new entry [ends with a message](./memory.md#running-out-of-memory).

## Memory

A map owns its keys and values.

- `insert` keeps the key and the value that it gets. If you need one of them later, the value gets a second owner, and `aic check --report-shares` shows the place. When the map has the key already, the new key is released.
- `get`, `keys`, `values` and `entries` return values that share their heap blocks with the map. A change of such a value never changes the map: `vec.push(v, x)` on a `Vec` from a map makes a new vector. Put it back with `insert`.
- To change one element of a long list in a map without a copy of the list, take the list out first: `get`, `remove`, `list[i] = x`, `insert`. After `get` alone the map still has the list, so the write copies all of it. The way with `remove` searches the key once more, and a key without `Ord` becomes the last one.
- A replaced, removed or cleared entry is released at once. The rest goes with the map, at the end of its owner or with `close_map`.
- When a second thread can reach the map (an `Arc[Map[K, V]]`, a map in a closure for `spawn`), the storage of its keys and values is marked as shared between threads, see [Values that cross threads](./memory.md#values-that-cross-threads). Nothing is copied. This also happens after the program reads the field `handle` of a map.

## Examples

- [`examples/core/changed_maps.aic`](../../examples/core/changed_maps.aic): functions that change a map or set of their caller, and [`changed_maps_invalid.aic`](../../examples/core/changed_maps_invalid.aic): `E1378`
- [`examples/data/generic_map_keys.aic`](../../examples/data/generic_map_keys.aic): struct and enum keys, `Vec`, closure and `dyn` values, and the order
- [`examples/data/generic_map_keys_invalid.aic`](../../examples/data/generic_map_keys_invalid.aic): the errors `E1361` and `E1362`
- [`examples/io/maps_between_threads.aic`](../../examples/io/maps_between_threads.aic): maps that go to another thread alone and inside of other values
- [`examples/core/map_string_workload.aic`](../../examples/core/map_string_workload.aic): a loop that replaces a value, to measure
