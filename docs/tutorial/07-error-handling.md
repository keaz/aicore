# 07 Error Handling

## Goal
Handle failures with `Result` and `Option`, and propagate errors with `?`.

## Syntax you need
- `Result[T, E]` models success (`Ok`) or failure (`Err`).
- `Option[T]` models presence (`Some`) or absence (`None`).
- `match` is the standard branching tool for both.
- Postfix `?` propagates `Err(e)` and unwraps `Ok(v)`. On an `Option`, it propagates `None` and unwraps `Some(v)`.

## Runnable snippet
```liyana
import std.io;

fn parse_positive(x: Int) -> Result[Int, Int] {
    if x >= 0 { Ok(x) } else { Err(0 - x) }
}

fn double_checked(x: Int) -> Result[Int, Int] {
    let n = parse_positive(x)?;
    if true { Ok(n * 2) } else { Err(0) }
}

fn render(v: Result[Int, Int]) -> Int {
    match v {
        Ok(value) => value,
        Err(err) => 0 - err,
    }
}

fn main() -> Int effects { io } capabilities { io } {
    print_int(render(double_checked(21)));
    0
}
```

## Run it
```bash
liyana run examples/core/result_propagation.liy
```

Expected output:
```text
42
```

## A value that can be absent
A list does not always have an even number. This is no error, there is only no value. So `first_even` returns an `Option`: `Some(n)` with the number, or `None`.

```liyana
import std.io;
import std.vec;

fn first_even(numbers: Vec[Int]) -> Option[Int] {
    for n in numbers {
        if n % 2 == 0 {
            return Some(n);
        }
    }
    None
}

fn half_of_first_even(numbers: Vec[Int]) -> Option[Int] {
    let n = first_even(numbers)?;
    Some(n / 2)
}

fn show(numbers: Vec[Int]) -> () effects { io } capabilities { io } {
    match half_of_first_even(numbers) {
        Some(half) => println_int(half),
        None => println_str("no even number"),
    }
}

fn main() -> Int effects { io } capabilities { io } {
    show([3, 8, 5]);
    show([3, 7, 5]);
    0
}
```

The first list has the even number 8, and its half is 4. In the second list, `first_even` returns `None`. Then `?` ends `half_of_first_even` at once, and this function returns `None` too:
```text
4
no even number
```

## What to remember
- `?` works on a `Result[...]` in a function that returns a compatible `Result[...]`, and on an `Option[...]` in a function that returns an `Option[...]`. There it returns `None` when there is no value.
- Use `Option` when a value can be absent, and `Result` when the caller needs to know what went wrong.
- Prefer small conversion functions plus `match` when mapping one error domain into another.
