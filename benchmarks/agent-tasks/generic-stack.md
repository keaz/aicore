# Write a stack for every type

## Task

Write the functions of a stack. They work for every type of items, also for maps:

- `push` returns the stack with one more item on top.
- `pop` returns the item on top, or `None`, and the stack without it.
- `count` returns the number of items.

With the `main` of the start file, the program prints:

```text
top has 1 entries, 1 left
```

## Start

```liyana
import std.io;
import std.map;
import std.vec;

struct Stack[T] { items: Vec[T] }

fn new_stack[T]() -> Stack[T] {
    Stack { items: [] }
}

fn push[T](stack: Stack[T], item: T) -> Stack[T] {
    // Write this function.
}

fn pop[T](stack: Stack[T]) -> (Option[T], Stack[T]) {
    // Write this function.
}

fn count[T](stack: Stack[T]) -> Int {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn named(name: String) -> Map[String, Int] {
    let m: Map[String, Int] = map.new_map();
    map.insert(m, name, 1)
}

fn main() -> Int effects { io } capabilities { io } {
    let stack: Stack[Map[String, Int]] = push(push(new_stack(), map.new_map()), named("a"));
    let (top, rest) = pop(stack);
    let size = match top { Some(m) => map.size(m), None => 0 };
    println_str(f"top has {size} entries, {count(rest)} left");
    0
}
```

## Check

```liyana
import std.io;
import std.map;
import std.vec;

fn filled(size: Int) -> Map[Int, Int] {
    let m: Map[Int, Int] = map.new_map();
    for i in 0..size { map.insert(m, i, i); };
    m
}

fn main() -> Int effects { io } capabilities { io } {
    let mut maps: Stack[Map[Int, Int]] = new_stack();
    for i in 1..5 { maps = push(maps, filled(i)); };
    for _ in 0..5 {
        let (top, rest) = pop(maps);
        let size = match top { Some(m) => map.size(m), None => 0 };
        println_str(f"{size} {count(rest)}");
        maps = rest;
    };
    let words: Stack[String] = push(push(new_stack(), "a"), "b");
    let (word, fewer) = pop(words);
    let text = match word { Some(w) => w, None => "none" };
    println_str(f"{text} {count(words)} {count(fewer)}");
    0
}
```

## Output

```text
4 3
3 2
2 1
1 0
0 0
b 2 1
```

## Answer

```liyana
import std.io;
import std.map;
import std.vec;

struct Stack[T] { items: Vec[T] }

fn new_stack[T]() -> Stack[T] {
    Stack { items: [] }
}

fn push[T](stack: Stack[T], item: T) -> Stack[T] {
    Stack { items: vec.push(stack.items, item) }
}

fn pop[T](stack: Stack[T]) -> (Option[T], Stack[T]) {
    let top = vec.vec_len(stack.items) - 1;
    let (item, rest) = vec.take_at(stack.items, top);
    (item, Stack { items: rest })
}

fn count[T](stack: Stack[T]) -> Int {
    vec.vec_len(stack.items)
}
```

## Mistake

```liyana E1328
import std.io;
import std.map;
import std.vec;

struct Stack[T] { items: Vec[T] }

fn new_stack[T]() -> Stack[T] {
    Stack { items: [] }
}

fn push[T](stack: Stack[T], item: T) -> Stack[T] {
    Stack { items: vec.push(stack.items, item) }
}

fn pop[T](stack: Stack[T]) -> (Option[T], Stack[T]) {
    let (item, rest) = vec.take_at(stack.items, vec.vec_len(stack.items) - 1);
    (item, Stack { items: rest })
}

fn count[T](stack: Stack[T]) -> Int {
    vec.vec_len(stack.items)
}
```

```liyana E1328
import std.io;
import std.map;
import std.vec;

struct Stack[T] { items: Vec[T] }

fn new_stack[T]() -> Stack[T] {
    Stack { items: [] }
}

fn push[T](stack: Stack[T], item: T) -> Stack[T] {
    Stack { items: vec.push(stack.items, item) }
}

fn pop[T](stack: Stack[T]) -> (Option[T], Stack[T]) {
    (vec.last(stack.items), Stack { items: vec.pop(stack.items) })
}

fn count[T](stack: Stack[T]) -> Int {
    vec.vec_len(stack.items)
}
```
