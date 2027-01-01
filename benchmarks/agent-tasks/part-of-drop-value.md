# Get a map out of a value with a `drop` method

## Task

Write `rows_of`. It returns a map with all rows of the batch. The batch goes on
as before, and prints the right number of rows when it ends. A later change of the
new map does not change the batch. `map.entries(m)` returns a vector of entries
with the fields `key` and `value`.

With the `main` of the start file, the program prints:

```text
2 rows, a 7
small ends with 1 rows
```

## Start

```liyana
import std.io;
import std.map;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Batch { name: String, rows: Map[String, Int] }

impl Drop[Batch] {
    fn drop(self: Batch) -> () effects { io } capabilities { io } {
        println_str(f"{self.name} ends with {map.size(self.rows)} rows");
    }
}

fn new_batch(name: String) -> Batch {
    Batch { name: name, rows: map.new_map() }
}

fn rows_of(batch: Batch) -> Map[String, Int] {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let batch = new_batch("small");
    map.insert(batch.rows, "a", 7);
    let rows = rows_of(batch);
    map.insert(rows, "b", 8);
    let a = match map.get(rows, "a") { Some(n) => n, None => 0 };
    println_str(f"{map.size(rows)} rows, a {a}");
    0
}
```

## Check

```liyana
import std.io;
import std.map;

fn main() -> Int effects { io } capabilities { io } {
    for count in 0..4 {
        let batch = new_batch(f"batch {count}");
        for i in 0..count { map.insert(batch.rows, f"row {i}", i); };
        let rows = rows_of(batch);
        map.clear(rows_of(batch));
        map.insert(rows, "more", 1);
        println_int(map.size(rows));
    };
    0
}
```

## Output

```text
1
batch 0 ends with 0 rows
2
batch 1 ends with 1 rows
3
batch 2 ends with 2 rows
4
batch 3 ends with 3 rows
```

## Answer

```liyana
import std.io;
import std.map;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Batch { name: String, rows: Map[String, Int] }

impl Drop[Batch] {
    fn drop(self: Batch) -> () effects { io } capabilities { io } {
        println_str(f"{self.name} ends with {map.size(self.rows)} rows");
    }
}

fn new_batch(name: String) -> Batch {
    Batch { name: name, rows: map.new_map() }
}

fn rows_of(batch: Batch) -> Map[String, Int] {
    let rows: Map[String, Int] = map.new_map();
    for entry in map.entries(batch.rows) {
        map.insert(rows, entry.key, entry.value);
    };
    rows
}
```

## Mistake

```liyana E1327
import std.io;
import std.map;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Batch { name: String, rows: Map[String, Int] }

impl Drop[Batch] {
    fn drop(self: Batch) -> () effects { io } capabilities { io } {
        println_str(f"{self.name} ends with {map.size(self.rows)} rows");
    }
}

fn new_batch(name: String) -> Batch {
    Batch { name: name, rows: map.new_map() }
}

fn rows_of(batch: Batch) -> Map[String, Int] {
    batch.rows
}
```
