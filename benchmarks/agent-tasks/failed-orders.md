# Go on after an order that panics

## Task

Write `share_all`. It calls `share` for each order and adds up the results. An order
for which `share` panics adds nothing to `total`. It adds the line `ID: MESSAGE` to
`failed`, with the message of the panic, and the next order goes on as usual. Leave
`share` as it is, and do not test the order in `share_all`: only `share` knows which
orders make sense.

`panic.catch(|| .. )` from `std.panic` runs a closure. It returns `Ok(result)`, or
`Err(info)` with the message of the panic in `info.message`.

With the `main` of the start file, the program prints:

```text
14 for all, 1 failed
2: negative price -5
```

## Start

```liyana
import std.io;
import std.panic;
import std.vec;

struct Order { id: Int, price: Int, people: Int }
struct Report { total: Int, failed: Vec[String] }

// The price for one person. An order that makes no sense is a panic.
fn share(order: Order) -> Int effects { panic } {
    if order.price < 0 { io.panic(f"negative price {order.price}"); };
    order.price / order.people
}

fn share_all(orders: Vec[Order]) -> Report effects { panic } {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io, panic } capabilities { io } {
    let report = share_all([
        Order { id: 1, price: 30, people: 3 },
        Order { id: 2, price: 0 - 5, people: 1 },
        Order { id: 3, price: 8, people: 2 },
    ]);
    println_str(f"{report.total} for all, {vec.vec_len(report.failed)} failed");
    for line in report.failed { println_str(line); };
    0
}
```

## Check

```liyana
import std.io;
import std.vec;

fn main() -> Int effects { io, panic } capabilities { io } {
    let none = share_all([]);
    println_int(none.total + vec.vec_len(none.failed));
    let mut orders: Vec[Order] = [];
    for id in 0..6 {
        orders = vec.push(orders, Order { id: id, price: 30 - 10 * id, people: id % 3 });
    };
    let report = share_all(orders);
    println_int(report.total);
    for line in report.failed { println_str(line); };
    0
}
```

## Output

```text
0
25
0: division_by_zero{op:div,type:Int}: integer division by zero
3: division_by_zero{op:div,type:Int}: integer division by zero
4: negative price -10
5: negative price -20
```

## Keep

```liyana
// The price for one person. An order that makes no sense is a panic.
fn share(order: Order) -> Int effects { panic } {
    if order.price < 0 { io.panic(f"negative price {order.price}"); };
    order.price / order.people
}
```

## Answer

```liyana
import std.io;
import std.panic;
import std.vec;

struct Order { id: Int, price: Int, people: Int }
struct Report { total: Int, failed: Vec[String] }

// The price for one person. An order that makes no sense is a panic.
fn share(order: Order) -> Int effects { panic } {
    if order.price < 0 { io.panic(f"negative price {order.price}"); };
    order.price / order.people
}

fn share_all(orders: Vec[Order]) -> Report effects { panic } {
    let mut total = 0;
    let mut failed: Vec[String] = [];
    for order in orders {
        match panic.catch(|| share(order)) {
            Ok(price) => { total = total + price; },
            Err(info) => { failed = vec.push(failed, f"{order.id}: {info.message}"); },
        };
    };
    Report { total: total, failed: failed }
}
```

## Mistake

```liyana E1341
import std.io;
import std.panic;
import std.vec;

struct Order { id: Int, price: Int, people: Int }
struct Report { total: Int, failed: Vec[String] }

// The price for one person. An order that makes no sense is a panic.
fn share(order: Order) -> Int effects { panic } {
    if order.price < 0 { io.panic(f"negative price {order.price}"); };
    order.price / order.people
}

fn share_all(orders: Vec[Order]) -> Report effects { panic } {
    let mut total = 0;
    let mut failed: Vec[String] = [];
    for order in orders {
        match panic.catch(|| -> () { total = total + share(order); }) {
            Ok(_) => (),
            Err(info) => { failed = vec.push(failed, f"{order.id}: {info.message}"); },
        };
    };
    Report { total: total, failed: failed }
}
```

```liyana wrong output
import std.io;
import std.panic;
import std.vec;

struct Order { id: Int, price: Int, people: Int }
struct Report { total: Int, failed: Vec[String] }

// The price for one person. An order that makes no sense is a panic.
fn share(order: Order) -> Int effects { panic } {
    if order.price < 0 { io.panic(f"negative price {order.price}"); };
    order.price / order.people
}

fn share_all(orders: Vec[Order]) -> Report effects { panic } {
    let sum = || -> Int {
        let mut total = 0;
        for order in orders { total = total + share(order); };
        total
    };
    match panic.catch(sum) {
        Ok(total) => Report { total: total, failed: [] },
        Err(info) => Report { total: 0, failed: [info.message] },
    }
}
```
