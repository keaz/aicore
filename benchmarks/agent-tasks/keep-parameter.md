# Let a function keep its parameter

## Task

`add_branch` only looks at the stock of the new branch. Change the program so
that the shop has the stocks of all branches:

- `Shop` gets a field `stocks: Vec[Map[String, Int]]`, and `add_branch` puts the
  stock into it. `new_shop` returns a shop without branches.
- `open_branch` still prints the same line, at the same time.
- Write `total`, which adds up the amounts of one item in all branches.

With the `main` of the start file, the program prints:

```text
north opens with 2 kinds
south opens with 2 kinds
2 branches, 20 apples
```

## Start

```liyana
import std.io;
import std.map;
import std.vec;

struct Shop { names: Vec[String], kinds: Int }

fn new_shop() -> Shop {
    Shop { names: [], kinds: 0 }
}

fn add_branch(shop: Shop, name: String, stock: Map[String, Int]) -> Shop {
    Shop { names: vec.push(shop.names, name), kinds: shop.kinds + map.size(stock) }
}

// Opens a branch with ten apples and prints how many kinds of goods it has.
fn open_branch(shop: Shop, name: String) -> Shop effects { io } capabilities { io } {
    let stock: Map[String, Int] = map.new_map();
    map.insert(stock, "apple", 10);
    map.insert(stock, name, 1);
    let bigger = add_branch(shop, name, stock);
    println_str(f"{name} opens with {map.size(stock)} kinds");
    bigger
}

fn total(shop: Shop, item: String) -> Int {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let shop = open_branch(open_branch(new_shop(), "north"), "south");
    let apples = total(shop, "apple");
    println_str(f"{vec.vec_len(shop.names)} branches, {apples} apples");
    0
}
```

## Check

```liyana
import std.io;
import std.map;
import std.vec;

fn main() -> Int effects { io } capabilities { io } {
    let mut shop = new_shop();
    println_int(total(shop, "apple"));
    for name in ["east", "west", "apple"] {
        shop = open_branch(shop, name);
    };
    let pears: Map[String, Int] = map.new_map();
    shop = add_branch(shop, "small", map.insert(pears, "pear", 7));
    for item in ["apple", "pear", "plum"] { println_int(total(shop, item)); };
    println_str(f"{vec.vec_len(shop.names)} {shop.kinds} {vec.vec_len(shop.stocks)}");
    0
}
```

## Output

```text
0
east opens with 2 kinds
west opens with 2 kinds
apple opens with 1 kinds
21
7
0
4 6 4
```

## Answer

```liyana
import std.io;
import std.map;
import std.vec;

struct Shop { names: Vec[String], kinds: Int, stocks: Vec[Map[String, Int]] }

fn new_shop() -> Shop {
    Shop { names: [], kinds: 0, stocks: [] }
}

fn add_branch(shop: Shop, name: String, stock: Map[String, Int]) -> Shop {
    Shop {
        names: vec.push(shop.names, name),
        kinds: shop.kinds + map.size(stock),
        stocks: vec.push(shop.stocks, stock),
    }
}

// Opens a branch with ten apples and prints how many kinds of goods it has.
fn open_branch(shop: Shop, name: String) -> Shop effects { io } capabilities { io } {
    let stock: Map[String, Int] = map.new_map();
    map.insert(stock, "apple", 10);
    map.insert(stock, name, 1);
    let kinds = map.size(stock);
    let bigger = add_branch(shop, name, stock);
    println_str(f"{name} opens with {kinds} kinds");
    bigger
}

fn total(shop: Shop, item: String) -> Int {
    let mut sum = 0;
    for i in 0..vec.vec_len(shop.stocks) {
        sum = sum + match map.get(shop.stocks[i], item) { Some(n) => n, None => 0 };
    };
    sum
}
```

## Mistake

```liyana E1277
import std.io;
import std.map;
import std.vec;

struct Shop { names: Vec[String], kinds: Int, stocks: Vec[Map[String, Int]] }

fn new_shop() -> Shop {
    Shop { names: [], kinds: 0, stocks: [] }
}

fn add_branch(shop: Shop, name: String, stock: Map[String, Int]) -> Shop {
    Shop {
        names: vec.push(shop.names, name),
        kinds: shop.kinds + map.size(stock),
        stocks: vec.push(shop.stocks, stock),
    }
}

// Opens a branch with ten apples and prints how many kinds of goods it has.
fn open_branch(shop: Shop, name: String) -> Shop effects { io } capabilities { io } {
    let stock: Map[String, Int] = map.new_map();
    map.insert(stock, "apple", 10);
    map.insert(stock, name, 1);
    let bigger = add_branch(shop, name, stock);
    println_str(f"{name} opens with {map.size(stock)} kinds");
    bigger
}

fn total(shop: Shop, item: String) -> Int {
    let mut sum = 0;
    for i in 0..vec.vec_len(shop.stocks) {
        sum = sum + match map.get(shop.stocks[i], item) { Some(n) => n, None => 0 };
    };
    sum
}
```

```liyana E1277
import std.io;
import std.map;
import std.vec;

struct Shop { names: Vec[String], kinds: Int, stocks: Vec[Map[String, Int]] }

fn new_shop() -> Shop {
    Shop { names: [], kinds: 0, stocks: [] }
}

fn add_branch(shop: Shop, name: String, stock: Map[String, Int]) -> Shop {
    Shop {
        names: vec.push(shop.names, name),
        kinds: shop.kinds + map.size(stock),
        stocks: vec.push(shop.stocks, stock),
    }
}

// Opens a branch with ten apples and prints how many kinds of goods it has.
fn open_branch(shop: Shop, name: String) -> Shop effects { io } capabilities { io } {
    let stock: Map[String, Int] = map.new_map();
    map.insert(stock, "apple", 10);
    map.insert(stock, name, 1);
    let kinds = map.size(stock);
    let bigger = add_branch(shop, name, stock);
    println_str(f"{name} opens with {kinds} kinds");
    bigger
}

fn total(shop: Shop, item: String) -> Int {
    let mut sum = 0;
    for stock in shop.stocks {
        sum = sum + match map.get(stock, item) { Some(n) => n, None => 0 };
    };
    sum
}
```
