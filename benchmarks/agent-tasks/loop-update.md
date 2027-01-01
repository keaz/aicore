# Pass a map through a loop

## Task

Write `count_lines`. It returns how often each word is in the lines, and leaves
`add_one` as it is. `string.split(line, " ")` returns the words of a line as a
`Vec[String]`. An empty word does not count.

With the `main` of the start file, the program prints:

```text
2 words, red 3
```

## Start

```liyana
import std.io;
import std.map;
import std.string;
import std.vec;

// Counts one more word.
fn add_one(counts: Map[String, Int], word: String) -> Map[String, Int] {
    let before = match map.get(counts, word) { Some(n) => n, None => 0 };
    map.insert(counts, word, before + 1)
}

fn count_lines(lines: Vec[String]) -> Map[String, Int] {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let counts = count_lines(["red blue red", "red"]);
    let red = match map.get(counts, "red") { Some(n) => n, None => 0 };
    println_str(f"{map.size(counts)} words, red {red}");
    0
}
```

## Check

```liyana
import std.io;
import std.map;
import std.traits;

fn main() -> Int effects { io } capabilities { io } {
    println_str(count_lines(["b a", "", "c  a b a"]).debug());
    println_int(map.size(count_lines([])));
    0
}
```

## Output

```text
{"a": 3, "b": 2, "c": 1}
0
```

## Answer

```liyana
import std.io;
import std.map;
import std.string;
import std.vec;

// Counts one more word.
fn add_one(counts: Map[String, Int], word: String) -> Map[String, Int] {
    let before = match map.get(counts, word) { Some(n) => n, None => 0 };
    map.insert(counts, word, before + 1)
}

fn count_lines(lines: Vec[String]) -> Map[String, Int] {
    let mut counts: Map[String, Int] = map.new_map();
    for line in lines {
        for word in string.split(line, " ") {
            if !string.is_empty(word) {
                counts = add_one(counts, word);
            };
        };
    };
    counts
}
```

## Mistake

```liyana E1277
import std.io;
import std.map;
import std.string;
import std.vec;

// Counts one more word.
fn add_one(counts: Map[String, Int], word: String) -> Map[String, Int] {
    let before = match map.get(counts, word) { Some(n) => n, None => 0 };
    map.insert(counts, word, before + 1)
}

fn count_lines(lines: Vec[String]) -> Map[String, Int] {
    let counts: Map[String, Int] = map.new_map();
    for line in lines {
        for word in string.split(line, " ") {
            if !string.is_empty(word) {
                let next = add_one(counts, word);
            };
        };
    };
    counts
}
```
