# Go on when one task panics

## Task

Write `ask_all`. It starts one task for each item, which calls `price_of`. When all
tasks are started, it waits for them. The result has one entry for each item, in the
order of `items`: `Some(price)`, or `None()` when `price_of` panicked in the task.
Leave `price_of` as it is.

- `try_spawn(|| -> Int { .. })` returns `Result[Task[Int], ConcurrencyError]`. You can
  expect that each task starts.
- `join_value(task)` waits for the task and returns `Result[Int, ConcurrencyError]`.

With the `main` of the start file, the program prints:

```text
pear 40
melon has no price
plum 7
```

## Start

```liyana
import std.concurrent;
import std.io;
import std.vec;

// The price of an item. An item that is not known is a panic.
fn price_of(item: String) -> Int effects { panic } {
    let known = ["apple", "pear", "plum"];
    let prices = [100, 40, 7];
    let mut at = 0;
    while known[at] != item { at = at + 1; };
    prices[at]
}

fn ask_all(items: Vec[String]) -> Vec[Option[Int]] effects { concurrency, panic } capabilities { concurrency } {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io, concurrency, panic } capabilities { io, concurrency } {
    let items = ["pear", "melon", "plum"];
    let answers = ask_all(items);
    for i in 0..vec.vec_len(answers) {
        match answers[i] {
            Some(price) => println_str(f"{items[i]} {price}"),
            None => println_str(f"{items[i]} has no price"),
        };
    };
    0
}
```

## Check

```liyana
import std.concurrent;
import std.io;
import std.vec;

fn show(items: Vec[String]) -> () effects { io, concurrency, panic } capabilities { io, concurrency } {
    let mut line = "";
    for answer in ask_all(items) {
        line = f"{line} {match answer { Some(price) => price, None => 0 }}";
    };
    println_str(f"{vec.vec_len(items)}:{line}");
}

fn main() -> Int effects { io, concurrency, panic } capabilities { io, concurrency } {
    show([]);
    show(["", "apple", "x", "apple", "plum"]);
    show(["y"]);
    show(["pear", "plum", "z"]);
    0
}
```

## Output

```text
0:
5: 0 100 0 100 7
1: 0
3: 40 7 0
```

## Keep

```liyana
// The price of an item. An item that is not known is a panic.
fn price_of(item: String) -> Int effects { panic } {
    let known = ["apple", "pear", "plum"];
    let prices = [100, 40, 7];
    let mut at = 0;
    while known[at] != item { at = at + 1; };
    prices[at]
}
```

## Answer

```liyana
import std.concurrent;
import std.io;
import std.vec;

// The price of an item. An item that is not known is a panic.
fn price_of(item: String) -> Int effects { panic } {
    let known = ["apple", "pear", "plum"];
    let prices = [100, 40, 7];
    let mut at = 0;
    while known[at] != item { at = at + 1; };
    prices[at]
}

fn ask_all(items: Vec[String]) -> Vec[Option[Int]] effects { concurrency, panic } capabilities { concurrency } {
    let mut tasks: Vec[Task[Int]] = [];
    for item in items {
        match try_spawn(|| -> Int { price_of(item) }) {
            Ok(task) => { tasks = vec.push(tasks, task); },
            Err(_) => (),
        };
    };
    let mut answers: Vec[Option[Int]] = [];
    for task in tasks {
        match join_value(task) {
            Ok(price) => { answers = vec.push(answers, Some(price)); },
            Err(_) => { answers = vec.push(answers, None()); },
        };
    };
    answers
}
```

## Mistake

```liyana wrong output
import std.concurrent;
import std.io;
import std.vec;

// The price of an item. An item that is not known is a panic.
fn price_of(item: String) -> Int effects { panic } {
    let known = ["apple", "pear", "plum"];
    let prices = [100, 40, 7];
    let mut at = 0;
    while known[at] != item { at = at + 1; };
    prices[at]
}

fn ask_all(items: Vec[String]) -> Vec[Option[Int]] effects { concurrency, panic } capabilities { concurrency } {
    let mut tasks: Vec[Task[Int]] = [];
    for item in items {
        match try_spawn(|| -> Int { price_of(item) }) {
            Ok(task) => { tasks = vec.push(tasks, task); },
            Err(_) => (),
        };
    };
    let mut answers: Vec[Option[Int]] = [];
    for task in tasks {
        match join_value(task) {
            Ok(price) => { answers = vec.push(answers, Some(price)); },
            Err(_) => { return answers; },
        };
    };
    answers
}
```

```liyana E1289
import std.concurrent;
import std.io;
import std.vec;

// The price of an item. An item that is not known is a panic.
fn price_of(item: String) -> Int effects { panic } {
    let known = ["apple", "pear", "plum"];
    let prices = [100, 40, 7];
    let mut at = 0;
    while known[at] != item { at = at + 1; };
    prices[at]
}

fn ask_all(items: Vec[String]) -> Vec[Option[Int]] effects { concurrency, panic } capabilities { concurrency } {
    let mut answers: Vec[Option[Int]] = [];
    for item in items {
        match try_spawn(|| -> Int { answers = vec.push(answers, Some(price_of(item))); 0 }) {
            Ok(task) => { join_value(task); },
            Err(_) => (),
        };
    };
    answers
}
```
