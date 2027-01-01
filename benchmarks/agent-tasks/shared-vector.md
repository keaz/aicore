# Change a copy of a vector

## Task

Write two functions:

- `with_bonus` returns the points with the bonus added to each of them. The best
  possible result is 100, so no result is higher.
- `gains` returns how much each entry gains from `with_bonus`.

The vector of the caller stays as it is.

With the `main` of the start file, the program prints:

```text
[60, 100] [10, 5] [50, 95]
```

## Start

```liyana
import std.io;
import std.traits;
import std.vec;

fn with_bonus(points: Vec[Int], bonus: Int) -> Vec[Int] {
    // Write this function.
}

fn gains(points: Vec[Int], bonus: Int) -> Vec[Int] {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let points = [50, 95];
    println_str(f"{with_bonus(points, 10).debug()} {gains(points, 10).debug()} {points.debug()}");
    0
}
```

## Check

```liyana
import std.io;
import std.traits;
import std.vec;

fn main() -> Int effects { io } capabilities { io } {
    let points = [0, 40, 99, 100];
    let same = points;
    let raised = with_bonus(points, 30);
    let twice = with_bonus(raised, 30);
    println_str(f"{points.debug()} {same.debug()} {raised.debug()} {twice.debug()}");
    println_str(f"{gains(points, 30).debug()} {gains(raised, 30).debug()} {points.debug()}");
    let nobody: Vec[Int] = [];
    println_str(f"{gains(nobody, 1).debug()}");
    0
}
```

## Output

```text
[0, 40, 99, 100] [0, 40, 99, 100] [30, 70, 100, 100] [60, 100, 100, 100]
[30, 30, 1, 0] [30, 30, 0, 0] [0, 40, 99, 100]
[]
```

## Answer

```liyana
import std.io;
import std.traits;
import std.vec;

fn with_bonus(points: Vec[Int], bonus: Int) -> Vec[Int] {
    let mut raised = points;
    for i in 0..vec.vec_len(raised) {
        let sum = raised[i] + bonus;
        raised[i] = if sum > 100 { 100 } else { sum };
    };
    raised
}

fn gains(points: Vec[Int], bonus: Int) -> Vec[Int] {
    let raised = with_bonus(points, bonus);
    let mut gained: Vec[Int] = [];
    for i in 0..vec.vec_len(points) {
        gained = vec.push(gained, raised[i] - points[i]);
    };
    gained
}
```

## Mistake

```liyana E1266
import std.io;
import std.traits;
import std.vec;

fn with_bonus(points: Vec[Int], bonus: Int) -> Vec[Int] {
    for i in 0..vec.vec_len(points) {
        let sum = points[i] + bonus;
        points[i] = if sum > 100 { 100 } else { sum };
    };
    points
}

fn gains(points: Vec[Int], bonus: Int) -> Vec[Int] {
    let raised = with_bonus(points, bonus);
    let mut gained: Vec[Int] = [];
    for i in 0..vec.vec_len(points) {
        gained = vec.push(gained, raised[i] - points[i]);
    };
    gained
}
```
