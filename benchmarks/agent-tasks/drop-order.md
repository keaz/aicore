# End a lease before the next step

## Task

A `Lease` closes itself. Write `transfer`:

1. Open a lease for `from` and use it with the text `read`.
2. Close this lease.
3. Open a lease for `to` and use it with the text `write`.
4. Close this lease too, and print `done`.

With the `main` of the start file, the program prints:

```text
open a
read a
close a
open b
write b
close b
done
```

## Start

```liyana
import std.io;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Lease { name: String }

impl Drop[Lease] {
    fn drop(self: Lease) -> () effects { io } capabilities { io } {
        println_str(f"close {self.name}");
    }
}

fn open(name: String) -> Lease effects { io } capabilities { io } {
    println_str(f"open {name}");
    Lease { name: name }
}

fn use_it(lease: Lease, what: String) -> () effects { io } capabilities { io } {
    println_str(f"{what} {lease.name}");
}

fn transfer(from: String, to: String) -> () effects { io } capabilities { io } {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    transfer("a", "b");
    0
}
```

## Check

```liyana
import std.io;

fn main() -> Int effects { io } capabilities { io } {
    transfer("x", "y");
    println_str("next");
    transfer("y", "x");
    0
}
```

## Output

```text
open x
read x
close x
open y
write y
close y
done
next
open y
read y
close y
open x
write x
close x
done
```

## Answer

```liyana
import std.io;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Lease { name: String }

impl Drop[Lease] {
    fn drop(self: Lease) -> () effects { io } capabilities { io } {
        println_str(f"close {self.name}");
    }
}

fn open(name: String) -> Lease effects { io } capabilities { io } {
    println_str(f"open {name}");
    Lease { name: name }
}

fn use_it(lease: Lease, what: String) -> () effects { io } capabilities { io } {
    println_str(f"{what} {lease.name}");
}

fn transfer(from: String, to: String) -> () effects { io } capabilities { io } {
    {
        let source = open(from);
        use_it(source, "read");
    };
    {
        let target = open(to);
        use_it(target, "write");
    };
    println_str("done");
}
```

## Mistake

```liyana wrong output
import std.io;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Lease { name: String }

impl Drop[Lease] {
    fn drop(self: Lease) -> () effects { io } capabilities { io } {
        println_str(f"close {self.name}");
    }
}

fn open(name: String) -> Lease effects { io } capabilities { io } {
    println_str(f"open {name}");
    Lease { name: name }
}

fn use_it(lease: Lease, what: String) -> () effects { io } capabilities { io } {
    println_str(f"{what} {lease.name}");
}

fn transfer(from: String, to: String) -> () effects { io } capabilities { io } {
    let source = open(from);
    use_it(source, "read");
    let _ = source;
    let target = open(to);
    use_it(target, "write");
    let _ = target;
    println_str("done");
}
```

```liyana E1374
import std.io;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Lease { name: String }

impl Drop[Lease] {
    fn drop(self: Lease) -> () effects { io } capabilities { io } {
        println_str(f"close {self.name}");
    }
}

fn open(name: String) -> Lease effects { io } capabilities { io } {
    println_str(f"open {name}");
    Lease { name: name }
}

fn use_it(lease: Lease, what: String) -> () effects { io } capabilities { io } {
    println_str(f"{what} {lease.name}");
}

fn transfer(from: String, to: String) -> () effects { io } capabilities { io } {
    let source = open(from);
    use_it(source, "read");
    source.drop();
    let target = open(to);
    use_it(target, "write");
    target.drop();
    println_str("done");
}
```
