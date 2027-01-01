# Return a function that uses a map

## Task

Write two functions:

- `price_of` returns a function that gives the price of an item, and 0 for an
  item that is not in the map.
- `catalog` returns the number of items in the map, and the function of
  `price_of` for it.

With the `main` of the start file, the program prints:

```text
2 items, tea 3, soap 0
```

## Start

```liyana
import std.io;
import std.map;

fn price_of(prices: Map[String, Int]) -> Fn(String) -> Int {
    // Write this function.
}

fn catalog(prices: Map[String, Int]) -> (Int, Fn(String) -> Int) {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let prices: Map[String, Int] = map.new_map();
    map.insert(prices, "tea", 3);
    map.insert(prices, "milk", 2);
    let (count, price) = catalog(prices);
    let tea = price("tea");
    let soap = price("soap");
    println_str(f"{count} items, tea {tea}, soap {soap}");
    0
}
```

## Check

```liyana
import std.io;
import std.map;

fn numbered(count: Int) -> Map[String, Int] {
    let m: Map[String, Int] = map.new_map();
    for i in 0..count { map.insert(m, f"item {i}", i * 10); };
    m
}

fn main() -> Int effects { io } capabilities { io } {
    let price = price_of(numbered(3));
    println_int(price("item 2") + price("item 1") + price("item 7"));
    let mut total = 0;
    for i in 0..50 {
        let (count, find) = catalog(numbered(i));
        total = total + count + find("item 1");
    };
    println_int(total);
    0
}
```

## Output

```text
30
1705
```

## Answer

```liyana
import std.io;
import std.map;

fn price_of(prices: Map[String, Int]) -> Fn(String) -> Int {
    |item: String| -> Int {
        match map.get(prices, item) { Some(price) => price, None => 0 }
    }
}

fn catalog(prices: Map[String, Int]) -> (Int, Fn(String) -> Int) {
    let count = map.size(prices);
    (count, price_of(prices))
}
```

## Mistake

```liyana E1277
import std.io;
import std.map;

fn price_of(prices: Map[String, Int]) -> Fn(String) -> Int {
    |item: String| -> Int {
        match map.get(prices, item) { Some(price) => price, None => 0 }
    }
}

fn catalog(prices: Map[String, Int]) -> (Int, Fn(String) -> Int) {
    let find = price_of(prices);
    (map.size(prices), find)
}
```
