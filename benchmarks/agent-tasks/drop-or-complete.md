# Finish a value, or let `drop` clean it up

## Task

An `Upload` that goes away prints `abort` and its name. Write `upload`, and change
`Upload` and its `drop` method where needed:

- `upload` makes an `Upload`, and prints `send` and the text of the part for each
  part.
- An empty part ends the upload with `Err("empty part")`. Then `abort` and the
  name are printed.
- After the last part, it prints `complete` and the name, then `ready`, and
  returns the number of parts. Then `abort` is not printed.

With the `main` of the start file, the program prints:

```text
send a
send b
complete photo
ready
2
```

## Start

```liyana
import std.io;
import std.string;
import std.vec;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Upload { name: String, parts: Int }

impl Drop[Upload] {
    fn drop(self: Upload) -> () effects { io } capabilities { io } {
        println_str(f"abort {self.name}");
    }
}

fn upload(name: String, parts: Vec[String]) -> Result[Int, String] effects { io } capabilities { io } {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    match upload("photo", ["a", "b"]) {
        Ok(count) => println_int(count),
        Err(text) => println_str(text),
    };
    0
}
```

## Check

```liyana
import std.io;

fn try_it(name: String, parts: Vec[String]) -> () effects { io } capabilities { io } {
    match upload(name, parts) {
        Ok(count) => println_int(count),
        Err(text) => println_str(text),
    };
}

fn main() -> Int effects { io } capabilities { io } {
    try_it("one", ["x", "", "y"]);
    try_it("two", []);
    try_it("three", ["z"]);
    0
}
```

## Output

```text
send x
abort one
empty part
complete two
ready
0
send z
complete three
ready
1
```

## Answer

```liyana
import std.io;
import std.string;
import std.vec;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Upload { name: String, complete: Bool }

impl Drop[Upload] {
    fn drop(self: Upload) -> () effects { io } capabilities { io } {
        if !self.complete {
            println_str(f"abort {self.name}");
        };
    }
}

fn upload(name: String, parts: Vec[String]) -> Result[Int, String] effects { io } capabilities { io } {
    let mut current = Upload { name: name, complete: false };
    for part in parts {
        if string.is_empty(part) {
            return Err("empty part");
        };
        println_str(f"send {part}");
    };
    println_str(f"complete {name}");
    current.complete = true;
    println_str("ready");
    Ok(vec.vec_len(parts))
}
```

## Mistake

```liyana wrong output
import std.io;
import std.string;
import std.vec;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Upload { name: String, complete: Bool }

impl Drop[Upload] {
    fn drop(self: Upload) -> () effects { io } capabilities { io } {
        println_str(f"abort {self.name}");
    }
}

fn upload(name: String, parts: Vec[String]) -> Result[Int, String] effects { io } capabilities { io } {
    let mut current = Upload { name: name, complete: false };
    for part in parts {
        if string.is_empty(part) {
            return Err("empty part");
        };
        println_str(f"send {part}");
    };
    println_str(f"complete {name}");
    current.complete = true;
    println_str("ready");
    Ok(vec.vec_len(parts))
}
```

```liyana E1374
import std.io;
import std.string;
import std.vec;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Upload { name: String, complete: Bool }

impl Drop[Upload] {
    fn drop(self: Upload) -> () effects { io } capabilities { io } {
        if !self.complete {
            println_str(f"abort {self.name}");
        };
    }
}

fn upload(name: String, parts: Vec[String]) -> Result[Int, String] effects { io } capabilities { io } {
    let mut current = Upload { name: name, complete: false };
    for part in parts {
        if string.is_empty(part) {
            current.drop();
            return Err("empty part");
        };
        println_str(f"send {part}");
    };
    println_str(f"complete {name}");
    current.complete = true;
    println_str("ready");
    Ok(vec.vec_len(parts))
}
```
