# Change a value of the caller

## Task

The program does not compile. `note` and `put` try to change the shelf of their
caller. Repair them, and write `put_all`, which puts the books on the same shelf, one
after the other, and returns how many of them had room. All three functions change
the shelf that the caller has, as `main` shows. They return the same types as now.

With the `main` of the start file, the program prints:

```text
2 of 3 books, 0 places left
put sand
put dune
no room for foam
1 book before
```

## Start

```liyana
import std.io;
import std.vec;

struct Shelf { books: Vec[String], free: Int, log: Vec[String] }

fn note(shelf: Shelf, line: String) -> () {
    shelf.log = vec.push(shelf.log, line);
}

// Puts a book on the shelf. False when there is no room.
fn put(shelf: Shelf, book: String) -> Bool {
    if shelf.free == 0 {
        note(shelf, f"no room for {book}");
        return false;
    };
    shelf.books = vec.push(shelf.books, book);
    shelf.free = shelf.free - 1;
    note(shelf, f"put {book}");
    true
}

fn put_all(shelf: Shelf, books: Vec[String]) -> Int {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let mut shelf = Shelf { books: ["wave"], free: 2, log: [] };
    let before = shelf;
    let count = put_all(&mut shelf, ["sand", "dune", "foam"]);
    println_str(f"{count} of 3 books, {shelf.free} places left");
    for line in shelf.log { println_str(line); };
    println_str(f"{vec.vec_len(before.books)} book before");
    0
}
```

## Check

```liyana
import std.io;
import std.vec;

struct Room { left: Shelf, right: Shelf }

fn main() -> Int effects { io } capabilities { io } {
    let empty = Shelf { books: [], free: 3, log: [] };
    let mut room = Room { left: empty, right: empty };
    println_int(put_all(&mut room.left, []));
    println_int(put_all(&mut room.left, ["a", "b"]));
    println_bool(put(&mut room.right, "c"));
    note(&mut room.right, "end");
    println_int(put_all(&mut room.left, ["d", "e", "f"]));
    for book in room.left.books { println_str(book); };
    for line in room.left.log { println_str(line); };
    for line in room.right.log { println_str(line); };
    println_int(room.left.free + 10 * room.right.free + 100 * empty.free);
    println_int(vec.vec_len(empty.books) + vec.vec_len(empty.log));
    0
}
```

## Output

```text
0
2
true
1
a
b
d
put a
put b
put d
no room for e
no room for f
put c
end
320
0
```

## Answer

```liyana
import std.io;
import std.vec;

struct Shelf { books: Vec[String], free: Int, log: Vec[String] }

fn note(shelf: RefMut[Shelf], line: String) -> () {
    shelf.log = vec.push(shelf.log, line);
}

// Puts a book on the shelf. False when there is no room.
fn put(shelf: RefMut[Shelf], book: String) -> Bool {
    if shelf.free == 0 {
        note(shelf, f"no room for {book}");
        return false;
    };
    shelf.books = vec.push(shelf.books, book);
    shelf.free = shelf.free - 1;
    note(shelf, f"put {book}");
    true
}

fn put_all(shelf: RefMut[Shelf], books: Vec[String]) -> Int {
    let mut count = 0;
    for book in books {
        if put(shelf, book) { count = count + 1; };
    };
    count
}
```

## Mistake

```liyana wrong output
import std.io;
import std.vec;

struct Shelf { books: Vec[String], free: Int, log: Vec[String] }

fn note(shelf: RefMut[Shelf], line: String) -> () {
    shelf.log = vec.push(shelf.log, line);
}

// Puts a book on the shelf. False when there is no room.
fn put(shelf: RefMut[Shelf], book: String) -> Bool {
    if shelf.free == 0 {
        note(shelf, f"no room for {book}");
        return false;
    };
    shelf.books = vec.push(shelf.books, book);
    shelf.free = shelf.free - 1;
    note(shelf, f"put {book}");
    true
}

fn put_all(shelf: RefMut[Shelf], books: Vec[String]) -> Int {
    let mut count = 0;
    let mut mine = *shelf;
    for book in books {
        if put(&mut mine, book) { count = count + 1; };
    };
    count
}
```

```liyana E1325
import std.io;
import std.vec;

struct Shelf { books: Vec[String], free: Int, log: Vec[String] }

fn note(shelf: &mut Shelf, line: String) -> () {
    shelf.log = vec.push(shelf.log, line);
}

// Puts a book on the shelf. False when there is no room.
fn put(shelf: &mut Shelf, book: String) -> Bool {
    if shelf.free == 0 {
        note(shelf, f"no room for {book}");
        return false;
    };
    shelf.books = vec.push(shelf.books, book);
    shelf.free = shelf.free - 1;
    note(shelf, f"put {book}");
    true
}

fn put_all(shelf: &mut Shelf, books: Vec[String]) -> Int {
    let mut count = 0;
    for book in books {
        if put(shelf, book) { count = count + 1; };
    };
    count
}
```
