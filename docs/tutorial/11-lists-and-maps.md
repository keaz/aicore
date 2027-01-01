# 11 Lists and Maps

## Goal
Keep many values in a list (`Vec`), and find a value by its key in a map (`Map`).

## Syntax you need
- `[1, 2, 3]` makes a list. Its type is `Vec[Int]`.
- `v = vec.push(v, 4);` adds a value at the end.
- `v[0]` reads the first value. The program stops when the list has no value at this place.
- `let mut m: Map[String, Int] = map.new_map();` makes an empty map. The type says what the keys and the values are.
- `m = map.insert(m, "a", 1);` stores the value `1` under the key `"a"`. It replaces the old value of this key.
- `map.get(m, "a")` returns an `Option`: `Some(value)`, or `None` when the map does not have the key.
- `for n in v { ... }` goes through a list. `for entry in map.entries(m) { ... }` goes through a map, with `entry.key` and `entry.value`.

A list needs `import std.vec;`, and a map needs `import std.map;`.

## Runnable snippet
This program counts how often each word is in a text. `text.split(" ")` makes a list of the words, and `string.join` makes one text of a list. Both need `import std.string;`.

```liyana
import std.io;
import std.map;
import std.string;
import std.vec;

fn count_words(text: String) -> Map[String, Int] {
    let mut counts: Map[String, Int] = map.new_map();
    for word in text.split(" ") {
        let before = match map.get(counts, word) {
            Some(count) => count,
            None => 0,
        };
        counts = map.insert(counts, word, before + 1);
    }
    counts
}

fn main() -> Int effects { io } capabilities { io } {
    let mut lines = ["red blue red", "green blue"];
    lines = vec.push(lines, "red");
    println_str(f"first line: {lines[0]}");

    let counts = count_words(string.join(lines, " "));
    for entry in map.entries(counts) {
        println_str(f"{entry.key}: {entry.value}");
    }
    0
}
```

## Run it
Save the program as `words.liy`, and run it:
```bash
liyana run words.liy
```

Expected output:
```text
first line: red blue red
blue: 2
green: 1
red: 3
```

## What to remember
- `vec.push` returns a new list, and the old one does not change. Without `v =` in front, the compiler reports an error.
- `map.insert` changes the map itself, and returns it. With `m =` in front, both look the same.
- Read a map with `match`, because a key can be missing. Here, a missing word has the count `0`.
- `map.entries` goes from the smallest key to the largest, so the words are in the order of the alphabet.
- All functions have comments with examples in [`std/vec.liy`](../../std/vec.liy) and [`std/map.liy`](../../std/map.liy).

Next chapter: [12 Tests](12-tests.md)
