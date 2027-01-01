# Repair a function that must not allocate

## Task

`count_known` runs for each request, so it has the attribute `#[no_alloc]`. A change
made it build a text for each word, and now the program does not compile. Repair the
function. The attribute stays, and the function still does the same: it counts the words
for which `names` has the prefix with the word behind it.

With the `main` of the start file, the program prints:

```text
2 known
```

## Start

```liyana
import std.io;
import std.string;
import std.vec;

struct Index { prefix: String, names: Vec[String] }

#[no_alloc]
fn count_known(index: Index, words: Vec[String]) -> Int {
    let mut known = 0;
    for word in words {
        let full = index.prefix + word;
        let mut found = false;
        for name in index.names {
            if name == full { found = true; };
        };
        if found { known += 1; };
    };
    known
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let index = Index { prefix: "app.", names: ["app.main", "app.shop", "main"] };
    println_str(f"{count_known(index, ["main", "shop", "app"])} known");
    0
}
```

## Keep

```liyana
#[no_alloc]
fn count_known(index: Index, words: Vec[String]) -> Int {
```

## Check

```liyana
import std.io;
import std.vec;

fn main() -> Int effects { io } capabilities { io } {
    let index = Index { prefix: "app.", names: ["app.main", "app.", "app.main", "main", "ap", "app.app.x"] };
    println_int(count_known(index, ["main", "", "x", "app.x", "pp.main", "main"]));
    let short = Index { prefix: "aa", names: ["aaa", "aa"] };
    println_int(count_known(short, ["aa", "a", ""]));
    println_int(count_known(Index { prefix: "", names: ["b"] }, ["b", "", "a"]));
    println_int(count_known(index, []));
    println_int(vec.vec_len(index.names));
    0
}
```

## Output

```text
4
2
1
0
6
```

## Answer

```liyana
import std.io;
import std.string;
import std.vec;

struct Index { prefix: String, names: Vec[String] }

#[no_alloc]
fn is_joined(name: String, prefix: String, word: String) -> Bool {
    string.len(name) == string.len(prefix) + string.len(word)
        && string.starts_with(name, prefix)
        && string.ends_with(name, word)
}

#[no_alloc]
fn count_known(index: Index, words: Vec[String]) -> Int {
    let mut known = 0;
    for word in words {
        let mut found = false;
        for name in index.names {
            if is_joined(name, index.prefix, word) { found = true; };
        };
        if found { known += 1; };
    };
    known
}
```

## Mistake

```liyana changed what must stay
import std.io;
import std.string;
import std.vec;

struct Index { prefix: String, names: Vec[String] }

fn count_known(index: Index, words: Vec[String]) -> Int {
    let mut known = 0;
    for word in words {
        let full = index.prefix + word;
        let mut found = false;
        for name in index.names {
            if name == full { found = true; };
        };
        if found { known += 1; };
    };
    known
}
```

```liyana E1382
import std.io;
import std.string;
import std.vec;

struct Index { prefix: String, names: Vec[String] }

#[no_alloc]
fn count_known(index: Index, words: Vec[String]) -> Int {
    let mut known = 0;
    for word in words {
        for name in index.names {
            if name == f"{index.prefix}{word}" { known += 1; };
        };
    };
    known
}
```
