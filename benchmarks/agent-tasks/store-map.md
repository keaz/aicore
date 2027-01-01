# Store a map in a struct

## Task

Write `make_report`. It counts the words with `count_words` and returns a
`Report` with the title and these counts. `different` is the number of different
words.

With the `main` of the start file, the program prints:

```text
names: 2 different, ada 2
```

## Start

```liyana
import std.io;
import std.map;
import std.vec;

struct Report { title: String, counts: Map[String, Int], different: Int }

fn count_words(words: Vec[String]) -> Map[String, Int] {
    let counts: Map[String, Int] = map.new_map();
    for word in words {
        let before = match map.get(counts, word) { Some(n) => n, None => 0 };
        map.insert(counts, word, before + 1);
    };
    counts
}

fn make_report(title: String, words: Vec[String]) -> Report {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let report = make_report("names", ["ada", "bob", "ada"]);
    let ada = match map.get(report.counts, "ada") { Some(n) => n, None => 0 };
    println_str(f"{report.title}: {report.different} different, ada {ada}");
    0
}
```

## Check

```liyana
import std.io;
import std.map;
import std.vec;

fn show(report: Report, word: String) -> () effects { io } capabilities { io } {
    let count = match map.get(report.counts, word) { Some(n) => n, None => 0 };
    println_str(f"{report.title} {report.different} {map.size(report.counts)} {word} {count}");
}

fn main() -> Int effects { io } capabilities { io } {
    let words = ["a", "b", "a", "c", "a"];
    let first = make_report("first", words);
    let second = make_report("second", vec.push(words, "d"));
    show(first, "a");
    show(second, "d");
    show(first, "d");
    show(make_report("empty", []), "a");
    0
}
```

## Output

```text
first 3 3 a 3
second 4 4 d 1
first 3 3 d 0
empty 0 0 a 0
```

## Answer

```liyana
import std.io;
import std.map;
import std.vec;

struct Report { title: String, counts: Map[String, Int], different: Int }

fn count_words(words: Vec[String]) -> Map[String, Int] {
    let counts: Map[String, Int] = map.new_map();
    for word in words {
        let before = match map.get(counts, word) { Some(n) => n, None => 0 };
        map.insert(counts, word, before + 1);
    };
    counts
}

fn make_report(title: String, words: Vec[String]) -> Report {
    let counts = count_words(words);
    let different = map.size(counts);
    Report { title: title, counts: counts, different: different }
}
```

## Mistake

```liyana E1277
import std.io;
import std.map;
import std.vec;

struct Report { title: String, counts: Map[String, Int], different: Int }

fn count_words(words: Vec[String]) -> Map[String, Int] {
    let counts: Map[String, Int] = map.new_map();
    for word in words {
        let before = match map.get(counts, word) { Some(n) => n, None => 0 };
        map.insert(counts, word, before + 1);
    };
    counts
}

fn make_report(title: String, words: Vec[String]) -> Report {
    let counts = count_words(words);
    Report { title: title, counts: counts, different: map.size(counts) }
}
```
