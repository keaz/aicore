# Move a map in one branch only

## Task

Write `add`. It puts the entry into the current map of the store. When this map
then has `limit` entries or more, it goes to the end of the archive, and the store
gets a new, empty current map. `add` returns the store.

With the `main` of the start file, the program prints:

```text
1 in the current map, 1 in the archive
```

## Start

```liyana
import std.io;
import std.map;
import std.vec;

struct Store { current: Map[String, Int], archive: Vec[Map[String, Int]] }

fn new_store() -> Store {
    Store { current: map.new_map(), archive: [] }
}

fn add(store: Store, key: String, value: Int, limit: Int) -> Store {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let store = add(add(add(new_store(), "a", 1, 2), "b", 2, 2), "c", 3, 2);
    println_str(f"{map.size(store.current)} in the current map, {vec.vec_len(store.archive)} in the archive");
    0
}
```

## Check

```liyana
import std.io;
import std.map;
import std.vec;

fn main() -> Int effects { io } capabilities { io } {
    let mut store = new_store();
    for i in 0..11 { store = add(store, f"key {i}", i, 3); };
    println_str(f"{map.size(store.current)} {vec.vec_len(store.archive)} {map.size(store.archive[2])}");
    store = add(store, "key 9", 5, 3);
    println_str(f"{map.size(store.current)} {vec.vec_len(store.archive)}");
    store = add(store, "last", 5, 1);
    println_str(f"{map.size(store.current)} {vec.vec_len(store.archive)} {map.size(store.archive[3])}");
    println_int(match map.get(store.archive[3], "key 9") { Some(n) => n, None => 0 });
    0
}
```

## Output

```text
2 3 3
2 3
0 4 3
5
```

## Answer

```liyana
import std.io;
import std.map;
import std.vec;

struct Store { current: Map[String, Int], archive: Vec[Map[String, Int]] }

fn new_store() -> Store {
    Store { current: map.new_map(), archive: [] }
}

fn add(store: Store, key: String, value: Int, limit: Int) -> Store {
    map.insert(store.current, key, value);
    if map.size(store.current) >= limit {
        Store { current: map.new_map(), archive: vec.push(store.archive, store.current) }
    } else {
        store
    }
}
```

## Mistake

```liyana E1277
import std.io;
import std.map;
import std.vec;

struct Store { current: Map[String, Int], archive: Vec[Map[String, Int]] }

fn new_store() -> Store {
    Store { current: map.new_map(), archive: [] }
}

fn add(store: Store, key: String, value: Int, limit: Int) -> Store {
    map.insert(store.current, key, value);
    let mut archive = store.archive;
    if map.size(store.current) >= limit {
        archive = vec.push(archive, store.current);
        map.clear(store.current);
    };
    Store { current: store.current, archive: archive }
}
```
