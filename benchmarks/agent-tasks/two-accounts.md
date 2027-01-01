# Change two elements of one list

## Task

Write `transfer`. It takes the amount out of the account `from` with `take`, and gives
it to the account `to` with `add`. When there is not enough money, nothing changes and
the result is `false`. `from` and `to` are indexes of `bank`, and they can be equal.
Leave `take` and `add` as they are.

With the `main` of the start file, the program prints:

```text
true ada 5 bob 5
false ada 5 bob 5
```

## Start

```liyana
import std.io;
import std.vec;

struct Account { name: String, money: Int, fees: Int }

// Takes money out. False, and no change, when there is not enough.
fn take(account: RefMut[Account], amount: Int) -> Bool {
    if account.money < amount + 1 { return false; };
    account.money -= amount + 1;
    account.fees += 1;
    true
}

fn add(account: RefMut[Account], amount: Int) -> () {
    account.money += amount;
}

fn transfer(bank: RefMut[Vec[Account]], from: Int, to: Int, amount: Int) -> Bool {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let mut bank = [
        Account { name: "ada", money: 10, fees: 0 },
        Account { name: "bob", money: 1, fees: 0 },
    ];
    for amount in [4, 40] {
        let done = transfer(&mut bank, 0, 1, amount);
        println_str(f"{done} ada {bank[0].money} bob {bank[1].money}");
    };
    0
}
```

## Check

```liyana
import std.io;
import std.vec;

fn main() -> Int effects { io } capabilities { io } {
    let mut bank: Vec[Account] = [];
    for name in ["x", "y", "z"] {
        bank = vec.push(bank, Account { name: name, money: 20, fees: 0 });
    };
    let before = bank;
    println_bool(transfer(&mut bank, 0, 2, 19));
    println_bool(transfer(&mut bank, 0, 2, 0));
    println_bool(transfer(&mut bank, 1, 1, 7));
    println_bool(transfer(&mut bank, 2, 1, 38));
    for account in bank { println_str(f"{account.name} {account.money} {account.fees}"); };
    println_int(before[0].money + before[1].money + before[2].money);
    0
}
```

## Output

```text
true
false
true
true
x 0 1
y 57 1
z 0 1
60
```

## Keep

```liyana
// Takes money out. False, and no change, when there is not enough.
fn take(account: RefMut[Account], amount: Int) -> Bool {
    if account.money < amount + 1 { return false; };
    account.money -= amount + 1;
    account.fees += 1;
    true
}

fn add(account: RefMut[Account], amount: Int) -> () {
    account.money += amount;
}
```

## Answer

```liyana
import std.io;
import std.vec;

struct Account { name: String, money: Int, fees: Int }

// Takes money out. False, and no change, when there is not enough.
fn take(account: RefMut[Account], amount: Int) -> Bool {
    if account.money < amount + 1 { return false; };
    account.money -= amount + 1;
    account.fees += 1;
    true
}

fn add(account: RefMut[Account], amount: Int) -> () {
    account.money += amount;
}

fn transfer(bank: RefMut[Vec[Account]], from: Int, to: Int, amount: Int) -> Bool {
    if !take(&mut bank[from], amount) { return false; };
    add(&mut bank[to], amount);
    true
}
```

## Mistake

```liyana E1263
import std.io;
import std.vec;

struct Account { name: String, money: Int, fees: Int }

// Takes money out. False, and no change, when there is not enough.
fn take(account: RefMut[Account], amount: Int) -> Bool {
    if account.money < amount + 1 { return false; };
    account.money -= amount + 1;
    account.fees += 1;
    true
}

fn add(account: RefMut[Account], amount: Int) -> () {
    account.money += amount;
}

fn transfer(bank: RefMut[Vec[Account]], from: Int, to: Int, amount: Int) -> Bool {
    let source = &mut bank[from];
    let target = &mut bank[to];
    if !take(source, amount) { return false; };
    add(target, amount);
    true
}
```

```liyana wrong output
import std.io;
import std.vec;

struct Account { name: String, money: Int, fees: Int }

// Takes money out. False, and no change, when there is not enough.
fn take(account: RefMut[Account], amount: Int) -> Bool {
    if account.money < amount + 1 { return false; };
    account.money -= amount + 1;
    account.fees += 1;
    true
}

fn add(account: RefMut[Account], amount: Int) -> () {
    account.money += amount;
}

fn transfer(bank: RefMut[Vec[Account]], from: Int, to: Int, amount: Int) -> Bool {
    let mut source = bank[from];
    let mut target = bank[to];
    if !take(&mut source, amount) { return false; };
    add(&mut target, amount);
    bank[from] = source;
    bank[to] = target;
    true
}
```
