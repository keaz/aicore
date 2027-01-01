# Add up numbers that several tasks send

## Task

Write `sum_of`. It starts one task for each part, and each task sends all numbers
of its part through the same channel. `sum_of` receives the numbers until all tasks
are done, and returns their sum. It does not count the numbers in advance.

- `try_buffered_channel::[Int](8)` returns
  `Result[(Sender[Int], Receiver[Int]), ConcurrencyError]`.
- `try_spawn(|| -> Int { .. })` returns `Result[Task[Int], ConcurrencyError]`, and
  `join_value(task)` waits for the task and returns `Result[Int, ConcurrencyError]`.
- `send(sender, number)` returns `Result[Bool, ChannelError]`. `recv(receiver)`
  waits for a number and returns `Result[Int, ChannelError]`. It returns `Err(Closed)`
  when no number can come any more.

With the `main` of the start file, the program prints:

```text
10
```

## Start

```liyana
import std.concurrent;
import std.io;
import std.vec;

fn sum_of(parts: Vec[Vec[Int]]) -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    match sum_of([[1, 2], [3], [4]]) {
        Ok(sum) => println_int(sum),
        Err(_) => println_str("error"),
    };
    0
}
```

## Check

```liyana
import std.concurrent;
import std.io;
import std.vec;

fn show(parts: Vec[Vec[Int]]) -> () effects { io, concurrency } capabilities { io, concurrency } {
    match sum_of(parts) {
        Ok(sum) => println_int(sum),
        Err(_) => println_str("error"),
    };
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    show([]);
    show([[], []]);
    let many = vec.range(0, 1000);
    show([many, many, [1], many]);
    for i in 0..3 { show([[i], [i, i]]); };
    0
}
```

## Output

```text
0
0
1498501
0
3
6
```

## Answer

```liyana
import std.concurrent;
import std.io;
import std.vec;

fn send_all(out: Sender[Int], part: Vec[Int]) -> Int effects { concurrency } capabilities { concurrency } {
    let mut sent = 0;
    for number in part {
        sent = match send(out, number) { Ok(_) => sent + 1, Err(_) => sent };
    };
    sent
}

fn sum_of(parts: Vec[Vec[Int]]) -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    let mut tasks: Vec[Task[Int]] = [];
    let input = {
        let (out, input) = try_buffered_channel::[Int](8)?;
        for part in parts {
            tasks = vec.push(tasks, try_spawn(|| -> Int { send_all(out, part) })?);
        };
        input
    };
    let mut total = 0;
    loop {
        match recv(input) {
            Ok(number) => { total = total + number; },
            Err(_) => { break; },
        };
    };
    for task in tasks { join_value(task)?; };
    Ok(total)
}
```

## Mistake

```liyana does not end
import std.concurrent;
import std.io;
import std.vec;

fn send_all(out: Sender[Int], part: Vec[Int]) -> Int effects { concurrency } capabilities { concurrency } {
    let mut sent = 0;
    for number in part {
        sent = match send(out, number) { Ok(_) => sent + 1, Err(_) => sent };
    };
    sent
}

fn sum_of(parts: Vec[Vec[Int]]) -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    let mut tasks: Vec[Task[Int]] = [];
    let (out, input) = try_buffered_channel::[Int](8)?;
    for part in parts {
        tasks = vec.push(tasks, try_spawn(|| -> Int { send_all(out, part) })?);
    };
    let mut total = 0;
    loop {
        match recv(input) {
            Ok(number) => { total = total + number; },
            Err(_) => { break; },
        };
    };
    for task in tasks { join_value(task)?; };
    Ok(total)
}
```
