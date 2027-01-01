# Take a map out of a vector

## Task

Write `merge_first`. It takes the first map out of the vector, puts its entries
into the map that was second, and returns the vector without the first map. When
both maps have a key, the values are added. With fewer than two maps, the vector
stays as it is. `map.entries(m)` returns a vector of entries with the fields `key`
and `value`.

With the `main` of the start file, the program prints:

```text
2 maps, a 5
```

## Start

```liyana
import std.io;
import std.map;
import std.vec;

fn merge_first(maps: Vec[Map[String, Int]]) -> Vec[Map[String, Int]] {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn one(key: String, value: Int) -> Map[String, Int] {
    let m: Map[String, Int] = map.new_map();
    map.insert(m, key, value)
}

fn main() -> Int effects { io } capabilities { io } {
    let maps = merge_first([one("a", 2), one("a", 3), one("b", 1)]);
    let a = match map.get(maps[0], "a") { Some(n) => n, None => 0 };
    println_str(f"{vec.vec_len(maps)} maps, a {a}");
    0
}
```

## Check

```liyana
import std.io;
import std.map;
import std.vec;

fn numbered(from: Int, to: Int) -> Map[String, Int] {
    let m: Map[String, Int] = map.new_map();
    for i in from..to { map.insert(m, f"k{i}", i); };
    m
}

fn sum(m: Map[String, Int]) -> Int {
    vec.fold_vec(map.values(m), 0, |total: Int, value: Int| -> Int { total + value })
}

fn main() -> Int effects { io } capabilities { io } {
    let mut maps = [numbered(0, 3), numbered(2, 5), numbered(0, 1)];
    for _ in 0..4 {
        println_str(f"{vec.vec_len(maps)} {map.size(maps[0])} {sum(maps[0])}");
        maps = merge_first(maps);
    };
    println_int(vec.vec_len(merge_first([])));
    0
}
```

## Output

```text
3 3 3
2 5 12
1 5 12
1 5 12
0
```

## Answer

```liyana
import std.io;
import std.map;
import std.vec;

fn merge_first(maps: Vec[Map[String, Int]]) -> Vec[Map[String, Int]] {
    if vec.vec_len(maps) < 2 {
        maps
    } else {
        let (first, others) = vec.take_at(maps, 0);
        let mut rest = others;
        match first {
            Some(m) => add_all(m, &mut rest[0]),
            None => (),
        };
        rest
    }
}

fn add_all(from: Map[String, Int], to: RefMut[Map[String, Int]]) -> () {
    for entry in map.entries(from) {
        let before = match map.get(*to, entry.key) { Some(n) => n, None => 0 };
        map.insert(*to, entry.key, before + entry.value);
    };
}
```

## Mistake

```liyana E1327
import std.io;
import std.map;
import std.vec;

fn merge_first(maps: Vec[Map[String, Int]]) -> Vec[Map[String, Int]] {
    if vec.vec_len(maps) < 2 {
        maps
    } else {
        for entry in map.entries(maps[0]) {
            let before = match map.get(maps[1], entry.key) { Some(n) => n, None => 0 };
            map.insert(maps[1], entry.key, before + entry.value);
        };
        let mut rest: Vec[Map[String, Int]] = [];
        for i in 1..vec.vec_len(maps) { rest = vec.push(rest, maps[i]); };
        rest
    }
}
```
