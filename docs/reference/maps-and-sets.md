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

A value can be of any type that is data: numbers, texts, structs, enums, `Vec`, `Box`, recursive types, function values, `dyn` values and `()`. It can also have one owner: another `Map`, a `Set`, a file, a future, a type with a `drop` method, and every type with one of these in it. See [Values with one owner](#values-with-one-owner).

These types cannot be stored (`E1362`):

- A type with one owner as a key of a `Map` or a member of a `Set`.
- A reference (`Ref[T]`, `RefMut[T]`).
- A type with `#[must_end(..)]` as a value, because no check can follow which entries are still there. Keep such values in a `Vec`.

A generic function can use its type parameter as a key without a bound. Each call is then checked with its type, and the error is at the call.

## Values With One Owner

A map owns its values. For a value with one owner, `m[k]` and `map.get(m, k)` give a name for the value in the map, as `v[0]` does for a `Vec`:

```aic
import std.io;
import std.map;

fn main() -> Int effects { io } capabilities { io } {
    let mut calls: Map[String, Map[String, Int]] = map.new_map();
    calls = map.insert(calls, "main", map.new_map());
    // Changes the inner map in its place.
    map.insert(calls["main"], "parse", 3);
    // The same for a key that can be missing.
    calls = map.update(calls, "check", map.new_map(), |inner: Map[String, Int]| -> Map[String, Int] {
        map.insert(inner, "resolve", 5)
    });
    println_int(calls["main"]["parse"] + calls["check"]["resolve"]);
    0
}
```

- `insert` moves the value into the map. The value ends when its entry goes: with `insert` for the same key, `remove`, `clear`, or the end of the map. A `drop` method runs then, and the function that makes the change needs its effects.
- A name ends with each change of the map that owns the value, also when the change is for another key and nobody uses its result. A later use is `E1277`:

  ```aic,ignore
  let inner = calls["main"];
  map.remove(calls, "check");
  map.size(inner); // E1277
  ```

  A change of the inner map itself, such as `map.insert(inner, "parse", 4)`, does not end the name.
- Nothing else can keep the value: `[calls["main"]]` is `E1327`. A program that takes values out keeps each one in a `Vec`, as in `Map[String, Vec[Map[String, Int]]]`. The function of `update` then puts the list into a variable of the caller through a `RefMut`, and returns `[]`.
- `values` and `entries` copy the values, so they are `E1328` here. Go through `keys(m)` and read `m[k]`. A `for` loop over the map uses `entries`.
- When a second thread can reach the map, `m[k]` is an owner of its own, so the value stays there while the name is in use, also when the other thread removes the entry. The last owner ends the value.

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
| `update(m, k, first, change)` | Puts `change(v)` in the place of the value `v`, or `change(first)` for a new key. See [Change a value in its place](#change-a-value-in-its-place) | O(1) on average |
| `get(m, k)` | The value, or `None` | O(1) on average |
| `contains_key(m, k)` | Whether there is a value | O(1) on average |
| `remove(m, k)` | Takes the key and its value out | O(1) on average |
| `clear(m)` | Takes all entries out | O(n) |
| `size(m)` | The number of entries | O(1) |
| `keys(m)`, `values(m)`, `entries(m)` | A new `Vec` in the order of the map. `values` and `entries` need [values that have copies](#values-with-one-owner) | O(n log n) with `Ord`, O(n) without |
| `close_map(m)` | Ends the map before its owner does | O(n) |

`insert`, `update`, `remove` and `clear` change the map and return it: `m = map.insert(m, k, v);`. A function that does this with a map of its caller takes a `RefMut[Map[K, V]]` or returns the map, otherwise it is [`E1378`](./memory.md#changes-of-a-map-or-set-of-the-caller).

`for entry in m { .. }` goes through `entries(m)`, and `for item in s { .. }` through `set.to_vec(s)`. The list is made once, before the first turn, so the body can change the map or set: `m = map.remove(m, entry.key);`. The loop does not see the change.

The size counts live entries. A removed entry can leave space in the table until a later insertion rebuilds it. During a rebuild the old and new tables briefly occupy memory together. `clear` releases the table while keeping the map available.

A program that has no memory for a new entry [ends with a message](./memory.md#running-out-of-memory).

## Empty a map or set in order

A single `iterator.map_next(m)` or `iterator.set_next(s)` takes the first item and returns the remaining collection. Each call builds the whole list of remaining items. Emptying a collection of n items this way builds lists of n, n − 1, …, 1 items.

When each turn processes one item and removes only that item, take the list once. Remove each item before processing it to leave the same remaining collection at that point. For example, this loop visits the two keys in order and leaves the map empty.

```aic
import std.iterator;
import std.map;

fn total() -> Int {
    let mut counts: Map[Int, Int] = map.new_map();
    counts = map.insert(counts, 2, 9);
    counts = map.insert(counts, 1, 4);
    let mut sum = 0;
    for entry in map.entries(counts) {
        counts = map.remove(counts, entry.key);
        sum += entry.value;
    };
    sum
}
```

For a set, use `for item in set.to_vec(items)` with `items = set.discard(items, item);`. [The iterator example](../../examples/core/iterator_trait_pipeline.aic) shows both. To keep the collection intact, use ordinary iteration or `.iter()`.

A snapshot will miss entries added later. Keep individual steps when each turn must see those changes, or when retaining values until the snapshot ends would change when a resource closes. The [ownership report](../agent-tooling/ownership-report.md#loops-that-empty-a-map-or-set) suggests a change for simple loops over integers.

## Change A Value In Its Place

`map.update` gives the value to a function and puts the result into the same entry. For a key that is not in the map, the function gets `first`:

```aic
import std.io;
import std.map;
import std.string;
import std.vec;

fn main() -> Int effects { io } capabilities { io } {
    let mut by_length: Map[Int, Vec[String]] = map.new_map();
    for word in ["tea", "milk", "rum"] {
        by_length = map.update(by_length, word.len(), [], |words| vec.push(words, word));
    }
    println_int(by_length[3].len); // 2
    0
}
```

**When to use it.** The function is the only owner of the value, so it changes the value without a copy. After `get`, the value has two owners, the map and the program. Then `list[i] = x` copies the whole list, and `vec.push` copies it when it grows. With lists of 1,000 numbers, a program that changes one number at a time needs about a tenth of the time with `update`.

| The value | Better |
|---|---|
| a `Vec`, a `String`, or a struct, enum or tuple with one of them | `update` |
| a number, a `Bool` or a `Char` | `get` and `insert`, which are a little faster (3 % for a counter) |
| a `Vec` of functions or `dyn` values | no difference: a change copies such a list in both ways |

**What it promises.**

- The function runs once, and the map stores its result once. The map hashes the key once and searches for it once.
- The program makes `first` before the call, also when the map has the key and does not need it. `[]` and `""` cost nothing.
- As with `insert`, the key that is in the map stays, and the entry keeps its place in the [order](#order). A new entry comes in when the function has returned.
- Who got the value from the map before keeps it as it was.
- `update` has the [effects](./effects.md) of the function.

**While the function runs, the map does not have the key.**

- When the function panics, the key and its value are gone. All other entries stay.
- The function cannot capture the map itself (`E1277`), but it can reach the same map through a `RefMut`. It finds no entry for the key there. When it puts one in, the result of the function replaces it.

**A map that threads share** is a map in a `Mutex` or a `RwLock`, or one that a closure took to another thread. The map from `arc_get`, `read_lock` or `tl_get` belongs to the one who asked for it. Such a map keeps the entry until the function has returned, because another thread could look for it. So there, `update` does the same as `get` and `insert`:

- The change copies the value.
- A panic loses nothing.
- When another thread changes the entry in the meantime, that change is lost. Use a `Mutex` around the map, as with `get` and `insert`.

## Reading Costs

`m[key]` and `map.get(m, key)` read the value in the place where the map keeps it. Nothing is copied or counted, for a short and for a long value:

```aic
import std.map;
import std.vec;

struct Station { name: String, trains: Vec[Int] }

fn trains_at(all: Map[Int, Station], id: Int) -> Int {
    match map.get(all, id) {
        Some(station) => station.trains.len(), // the map stays the only owner
        None => 0,
    }
}

fn main() -> Int { trains_at(map.new_map(), 1) }
```

The compiler gives the value a second owner when it has to outlive its place in the map. That costs one count and copies nothing:

- The program keeps the value: it returns the value, or puts it into a list, a struct or a closure that leaves the scope.
- The map can change while a name for the value is still in use, as in `let old = m[key]; map.remove(m, key); show(old)`. The same holds for an argument and for the guard of a `match`: `show(m[key], map.size(map.clear(m)))` shows the value from before.
- A second thread can reach the map. Then each read makes an owner, because the other thread could remove the entry.
- The map can have another name, and a change through that name does not show here. So a read makes an owner when the map itself is a name for a value that something else keeps, as `row` in `let row = rows[0]; row[key]`. A read of `rows[0][key]` makes none. A change through such a name, or of a parameter, counts as a change of each map with the same type.
- A call can run a closure that captured a `RefMut` to such a map, as `f()` in `let old = m[key]; f(); show(old)`. The call counts as a change of the map when a closure of the program has a reference to a value with this type of map in it.

So a value from a map is always the value at the time of the read. No program can see where it is, except through speed.

## Memory

A map owns its keys and values.

- `insert` keeps the key and the value that it gets. If you need one of them later, the value gets a second owner, and `aic check --report-shares` shows the place. When the map has the key already, the new key is released.
- `get`, `keys`, `values` and `entries` return values that share their heap blocks with the map. A change of such a value never changes the map: `vec.push(v, x)` on a `Vec` from a map makes a new vector. Put it back with `insert`, or use `update`, which makes no copy: `map.update(m, k, [], |list| { let mut changed = list; changed[i] = x; changed })`.
- A replaced, removed or cleared entry is released at once. The rest goes with the map, at the end of its owner or with `close_map`.
- When a second thread can reach the map (an `Arc[Map[K, V]]`, a map in a closure for `spawn`), the storage of its keys and values is marked as shared between threads, see [Values that cross threads](./memory.md#values-that-cross-threads). Nothing is copied. This also happens after the program reads the field `handle` of a map.
- The map from `arc_get`, `read_lock` or `tl_get` has a handle of its own and shares its entries with the stored map. The first change of one of the two copies the list of the entries, which costs time and memory for each entry. The keys and values stay shared. A map with maps, functions or `dyn` values in it is copied at once.
- A change of such a map never reaches the stored one. When nothing reads the map after the change, `aic check` gives the warning `E6011`. Use a `Mutex`, the guard of `write_lock`, or `tl_set`.

## Examples

- [`examples/core/changed_maps.aic`](../../examples/core/changed_maps.aic): functions that change a map or set of their caller, and [`changed_maps_invalid.aic`](../../examples/core/changed_maps_invalid.aic): `E1378`
- [`examples/data/map_update.aic`](../../examples/data/map_update.aic): lists, texts and structs in a map that change in their place
- [`examples/data/generic_map_keys.aic`](../../examples/data/generic_map_keys.aic): struct and enum keys, `Vec`, closure and `dyn` values, and the order
- [`examples/data/read_values_in_a_map.aic`](../../examples/data/read_values_in_a_map.aic): reads that make no owner, and those that need one
- [`examples/data/maps_in_maps.aic`](../../examples/data/maps_in_maps.aic): maps, sets and values with a `drop` method in a map, and [`maps_in_maps_invalid.aic`](../../examples/data/maps_in_maps_invalid.aic): names that are used too late
- [`examples/data/generic_map_keys_invalid.aic`](../../examples/data/generic_map_keys_invalid.aic): the errors `E1361` and `E1362`
- [`examples/io/maps_between_threads.aic`](../../examples/io/maps_between_threads.aic): maps that go to another thread alone and inside of other values
- [`examples/core/map_string_workload.aic`](../../examples/core/map_string_workload.aic): a loop that replaces a value, to measure
