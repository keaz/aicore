# Repair a value after a panic

## Task

The stock is in a lock, because other tasks use it too. Write `sell_all`. It calls
`sell` for each count on the stock in the lock, and returns for how many of them
`sell` did not panic. After a sale that panicked, the stock has the same values as
before this sale, and the next sale goes on. At the end the caller can lock the stock
as usual. Leave `sell` as it is, and do not test the count in `sell_all`.

- `panic.catch(|| .. )` from `std.panic` runs a closure and returns `Ok(result)`, or
  `Err(info)` when it panicked.
- `lock(mutex)` returns `Result[MutexGuard[T], ConcurrencyError]`. The value is in
  `guard.value`, and the lock opens at the end of the guard.

With the `main` of the start file, the program prints:

```text
2 of 3 sales
3 apples, 7 sold
```

## Start

```liyana
import std.concurrent;
import std.io;
import std.panic;
import std.vec;

struct Stock { apples: Int, sold: Int }

// Sells apples. It panics when there are too few, after its first change.
fn sell(stock: RefMut[Stock], count: Int) -> () effects { panic } {
    stock.sold += count;
    if count > stock.apples { io.panic("too few apples"); };
    stock.apples -= count;
}

fn sell_all(stock: Mutex[Stock], counts: Vec[Int]) -> Int effects { concurrency, panic } capabilities { concurrency } {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io, concurrency, panic } capabilities { io, concurrency } {
    let Ok(stock) = try_new_mutex(Stock { apples: 10, sold: 0 }) else { return 1; };
    println_str(f"{sell_all(stock, [4, 20, 3])} of 3 sales");
    match lock(stock) {
        Ok(guard) => println_str(f"{guard.value.apples} apples, {guard.value.sold} sold"),
        Err(_) => println_str("the lock has an error"),
    };
    0
}
```

## Check

```liyana
import std.concurrent;
import std.io;
import std.vec;

fn show(stock: Mutex[Stock]) -> () effects { io, concurrency } capabilities { io, concurrency } {
    match lock(stock) {
        Ok(guard) => println_str(f"{guard.value.apples} apples, {guard.value.sold} sold"),
        Err(_) => println_str("the lock has an error"),
    };
}

fn main() -> Int effects { io, concurrency, panic } capabilities { io, concurrency } {
    let Ok(stock) = try_new_mutex(Stock { apples: 5, sold: 100 }) else { return 1; };
    println_int(sell_all(stock, []));
    show(stock);
    println_int(sell_all(stock, [6, 6, 5, 1]));
    show(stock);
    println_int(sell_all(stock, [0, 9]));
    show(stock);
    0
}
```

## Output

```text
0
5 apples, 100 sold
1
0 apples, 105 sold
1
0 apples, 105 sold
```

## Keep

```liyana
// Sells apples. It panics when there are too few, after its first change.
fn sell(stock: RefMut[Stock], count: Int) -> () effects { panic } {
    stock.sold += count;
    if count > stock.apples { io.panic("too few apples"); };
    stock.apples -= count;
}
```

## Answer

```liyana
import std.concurrent;
import std.io;
import std.panic;
import std.vec;

struct Stock { apples: Int, sold: Int }

// Sells apples. It panics when there are too few, after its first change.
fn sell(stock: RefMut[Stock], count: Int) -> () effects { panic } {
    stock.sold += count;
    if count > stock.apples { io.panic("too few apples"); };
    stock.apples -= count;
}

fn sell_all(stock: Mutex[Stock], counts: Vec[Int]) -> Int effects { concurrency, panic } capabilities { concurrency } {
    let mut good = 0;
    for count in counts {
        let before = match lock(stock) {
            Ok(guard) => guard.value,
            Err(_) => { return good; },
        };
        let result = panic.catch(|| -> Bool {
            match lock(stock) {
                Ok(found) => {
                    let mut guard = found;
                    sell(&mut guard.value, count);
                    true
                },
                Err(_) => false,
            }
        });
        match result {
            Ok(done) => if done { good = good + 1; },
            Err(_) => {
                let _ = clear_panic(stock);
                match lock(stock) {
                    Ok(found) => { let mut guard = found; guard.value = before; },
                    Err(_) => (),
                };
            },
        };
    };
    good
}
```

## Mistake

```liyana wrong output
import std.concurrent;
import std.io;
import std.panic;
import std.vec;

struct Stock { apples: Int, sold: Int }

// Sells apples. It panics when there are too few, after its first change.
fn sell(stock: RefMut[Stock], count: Int) -> () effects { panic } {
    stock.sold += count;
    if count > stock.apples { io.panic("too few apples"); };
    stock.apples -= count;
}

fn sell_all(stock: Mutex[Stock], counts: Vec[Int]) -> Int effects { concurrency, panic } capabilities { concurrency } {
    let mut good = 0;
    for count in counts {
        let before = match lock(stock) {
            Ok(guard) => guard.value,
            Err(_) => { return good; },
        };
        let result = panic.catch(|| -> Bool {
            match lock(stock) {
                Ok(found) => {
                    let mut guard = found;
                    sell(&mut guard.value, count);
                    true
                },
                Err(_) => false,
            }
        });
        match result {
            Ok(done) => if done { good = good + 1; },
            Err(_) => {
                match lock(stock) {
                    Ok(found) => { let mut guard = found; guard.value = before; },
                    Err(_) => (),
                };
            },
        };
    };
    good
}
```

```liyana wrong output
import std.concurrent;
import std.io;
import std.panic;
import std.vec;

struct Stock { apples: Int, sold: Int }

// Sells apples. It panics when there are too few, after its first change.
fn sell(stock: RefMut[Stock], count: Int) -> () effects { panic } {
    stock.sold += count;
    if count > stock.apples { io.panic("too few apples"); };
    stock.apples -= count;
}

fn sell_all(stock: Mutex[Stock], counts: Vec[Int]) -> Int effects { concurrency, panic } capabilities { concurrency } {
    let mut good = 0;
    for count in counts {
        let before = match lock(stock) {
            Ok(guard) => guard.value,
            Err(_) => { return good; },
        };
        let result = panic.catch(|| -> Bool {
            match lock(stock) {
                Ok(found) => {
                    let mut guard = found;
                    sell(&mut guard.value, count);
                    true
                },
                Err(_) => false,
            }
        });
        match result {
            Ok(done) => if done { good = good + 1; },
            Err(_) => {
                let _ = clear_panic(stock);
            },
        };
    };
    good
}
```

```liyana E1340
import std.concurrent;
import std.io;
import std.panic;
import std.vec;

struct Stock { apples: Int, sold: Int }

// Sells apples. It panics when there are too few, after its first change.
fn sell(stock: RefMut[Stock], count: Int) -> () effects { panic } {
    stock.sold += count;
    if count > stock.apples { io.panic("too few apples"); };
    stock.apples -= count;
}

fn sell_all(stock: Mutex[Stock], counts: Vec[Int]) -> Int effects { concurrency, panic } capabilities { concurrency } {
    let mut good = 0;
    for count in counts {
        match lock(stock) {
            Ok(found) => {
                let mut guard = found;
                let before = guard.value;
                let value = &mut guard.value;
                match panic.catch(|| sell(value, count)) {
                    Ok(_) => { good = good + 1; },
                    Err(_) => { guard.value = before; },
                };
            },
            Err(_) => (),
        };
    };
    good
}
```
