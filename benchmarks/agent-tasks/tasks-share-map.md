# Let several tasks fill one map

## Task

Write `count_together`. It starts one task for each part. All tasks count their
words in one map, at the same time, and each task puts a word into this map as soon
as it has seen it. When all tasks are done, the result is this map, or a map with
the same entries.

- `try_spawn(|| -> Int { .. })` returns `Result[Task[Int], ConcurrencyError]`, and
  `join_value(task)` waits for the task and returns `Result[Int, ConcurrencyError]`.
- `try_new_mutex(value)` returns `Result[Mutex[T], ConcurrencyError]`. `lock(mutex)`
  waits and returns `Result[MutexGuard[T], ConcurrencyError]`. The value is in
  `guard.value`.

With the `main` of the start file, the program prints:

```text
red 2 of 2 words
```

## Start

```liyana
import std.concurrent;
import std.io;
import std.map;
import std.vec;

fn count_together(parts: Vec[Vec[String]]) -> Result[Map[String, Int], ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    match count_together([["red", "blue"], ["red"]]) {
        Ok(counts) => {
            let red = match map.get(counts, "red") { Some(n) => n, None => 0 };
            println_str(f"red {red} of {map.size(counts)} words");
        },
        Err(_) => println_str("error"),
    };
    0
}
```

## Check

```liyana
import std.concurrent;
import std.io;
import std.map;
import std.traits;
import std.vec;

fn show(parts: Vec[Vec[String]]) -> () effects { io, concurrency } capabilities { io, concurrency } {
    match count_together(parts) {
        Ok(counts) => println_str(counts.debug()),
        Err(_) => println_str("error"),
    };
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    show([]);
    let mut words: Vec[String] = [];
    for i in 0..500 { words = vec.append(words, ["a", "b", "a"]); };
    show([words, words, ["c"], words, words]);
    show([["x"], [], ["y"]]);
    0
}
```

## Output

```text
{}
{"a": 4000, "b": 2000, "c": 1}
{"x": 1, "y": 1}
```

## Answer

```liyana
import std.concurrent;
import std.io;
import std.map;
import std.vec;

fn count_part(counts: Mutex[Map[String, Int]], part: Vec[String]) -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    for word in part {
        let guard = lock(counts)?;
        let before = match map.get(guard.value, word) { Some(n) => n, None => 0 };
        map.insert(guard.value, word, before + 1);
    };
    Ok(vec.vec_len(part))
}

fn count_together(parts: Vec[Vec[String]]) -> Result[Map[String, Int], ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    let empty: Map[String, Int] = map.new_map();
    let counts = try_new_mutex(empty)?;
    let mut tasks: Vec[Task[Result[Int, ConcurrencyError]]] = [];
    for part in parts {
        tasks = vec.push(tasks, try_spawn(|| -> Result[Int, ConcurrencyError] { count_part(counts, part) })?);
    };
    for task in tasks { join_value(task)??; };
    let guard = lock(counts)?;
    Ok(guard.value)
}
```

## Mistake

```liyana E1277
import std.concurrent;
import std.io;
import std.map;
import std.vec;

fn count_part(counts: Map[String, Int], part: Vec[String]) -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    for word in part {
        let before = match map.get(counts, word) { Some(n) => n, None => 0 };
        map.insert(counts, word, before + 1);
    };
    Ok(vec.vec_len(part))
}

fn count_together(parts: Vec[Vec[String]]) -> Result[Map[String, Int], ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    let counts: Map[String, Int] = map.new_map();
    let mut tasks: Vec[Task[Result[Int, ConcurrencyError]]] = [];
    for part in parts {
        tasks = vec.push(tasks, try_spawn(|| -> Result[Int, ConcurrencyError] { count_part(counts, part) })?);
    };
    for task in tasks { join_value(task)??; };
    Ok(counts)
}
```
