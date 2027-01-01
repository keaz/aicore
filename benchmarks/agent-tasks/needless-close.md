# Repair a program that does not compile

## Task

The program does not compile. Repair it, so that all functions still have the
same names, parameters and results. A caller of `share_of_best` can go on with
its map, and no map stays open.

With the `main` of the start file, the program prints:

```text
75 percent of 2 scores
```

## Start

```liyana
import std.io;
import std.map;
import std.vec;

fn largest(scores: Map[String, Int]) -> Int {
    let mut best = 0;
    for score in map.values(scores) {
        if score > best { best = score; };
    };
    map.close_map(scores);
    best
}

fn sum(scores: Map[String, Int]) -> Int {
    let mut total = 0;
    for score in map.values(scores) {
        total = total + score;
    };
    map.close_map(scores);
    total
}

// The best score in percent of all points.
fn share_of_best(scores: Map[String, Int]) -> Int {
    100 * largest(scores) / sum(scores)
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let scores: Map[String, Int] = map.new_map();
    map.insert(scores, "ada", 30);
    map.insert(scores, "bob", 10);
    println_str(f"{share_of_best(scores)} percent of {map.size(scores)} scores");
    0
}
```

## Check

```liyana
import std.io;
import std.map;

fn main() -> Int effects { io } capabilities { io } {
    let scores: Map[String, Int] = map.new_map();
    map.insert(scores, "a", 1);
    println_int(share_of_best(scores));
    map.insert(scores, "b", 3);
    println_str(f"{share_of_best(scores)} {largest(scores)} {sum(scores)} {map.size(scores)}");
    0
}
```

## Output

```text
100
75 3 4 2
```

## Answer

```liyana
import std.io;
import std.map;
import std.vec;

fn largest(scores: Map[String, Int]) -> Int {
    let mut best = 0;
    for score in map.values(scores) {
        if score > best { best = score; };
    };
    best
}

fn sum(scores: Map[String, Int]) -> Int {
    let mut total = 0;
    for score in map.values(scores) {
        total = total + score;
    };
    total
}

// The best score in percent of all points.
fn share_of_best(scores: Map[String, Int]) -> Int {
    100 * largest(scores) / sum(scores)
}
```

## Mistake

```liyana E1277
import std.io;
import std.map;
import std.vec;

fn largest(scores: Map[String, Int]) -> Int {
    let mut best = 0;
    for score in map.values(scores) {
        if score > best { best = score; };
    };
    best
}

fn sum(scores: Map[String, Int]) -> Int {
    let mut total = 0;
    for score in map.values(scores) {
        total = total + score;
    };
    map.close_map(scores);
    total
}

// The best score in percent of all points.
fn share_of_best(scores: Map[String, Int]) -> Int {
    100 * largest(scores) / sum(scores)
}
```
