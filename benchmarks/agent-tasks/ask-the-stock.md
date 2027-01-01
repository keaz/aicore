# Ask a map without a change

## Task

Write `missing` and `order_total`.

- `missing` returns the names that have no entry in `prices`, in the order of `names`.
- `order_total` returns the sum of the prices of all `names`. A name without an entry
  costs the price `other`.

Both functions only answer a question: the map `prices` has the same entries after the
call. Use one helper function for the price of a name.

With the `main` of the start file, the program prints:

```text
19 pear
```

## Start

```liyana
import std.io;
import std.map;
import std.string;
import std.vec;

fn missing(prices: Map[String, Int], names: Vec[String]) -> Vec[String] {
    // Write this function.
}

fn order_total(prices: Map[String, Int], names: Vec[String], other: Int) -> Int {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let prices: Map[String, Int] = map.new_map();
    map.insert(prices, "fig", 4);
    map.insert(prices, "plum", 5);
    let names = ["fig", "pear", "plum"];
    let total = order_total(prices, names, 10);
    let without = string.join(missing(prices, names), ",");
    println_str(f"{total} {without}");
    0
}
```

## Check

```liyana
import std.io;
import std.map;
import std.string;
import std.vec;

fn main() -> Int effects { io } capabilities { io } {
    let prices: Map[String, Int] = map.new_map();
    println_int(order_total(prices, ["a", "b", "a"], 7));
    println_int(map.size(prices));
    map.insert(prices, "b", 0);
    println_int(order_total(prices, ["a", "b", "a"], 5));
    println_str(string.join(missing(prices, ["a", "b", "c", "a"]), ","));
    println_int(vec.vec_len(missing(prices, ["b", "b"])));
    println_int(map.size(prices));
    0
}
```

## Output

```text
21
0
10
a,c,a
0
1
```

## Answer

```liyana
import std.io;
import std.map;
import std.string;
import std.vec;

fn price(prices: Map[String, Int], name: String) -> Option[Int] {
    map.get(prices, name)
}

fn missing(prices: Map[String, Int], names: Vec[String]) -> Vec[String] {
    let mut found: Vec[String] = [];
    for name in names {
        match price(prices, name) { Some(_) => (), None => { found = vec.push(found, name); } };
    };
    found
}

fn order_total(prices: Map[String, Int], names: Vec[String], other: Int) -> Int {
    let mut total = 0;
    for name in names {
        total = total + match price(prices, name) { Some(n) => n, None => other };
    };
    total
}
```

## Mistake

```liyana E1378
import std.io;
import std.map;
import std.string;
import std.vec;

fn price(prices: Map[String, Int], name: String, other: Int) -> Int {
    match map.get(prices, name) {
        Some(n) => n,
        None => {
            map.insert(prices, name, other);
            other
        },
    }
}

fn missing(prices: Map[String, Int], names: Vec[String]) -> Vec[String] {
    vec.filter_vec(names, |name: String| -> Bool { !map.contains_key(prices, name) })
}

fn order_total(prices: Map[String, Int], names: Vec[String], other: Int) -> Int {
    let mut total = 0;
    for name in names { total = total + price(prices, name, other); };
    total
}
```
