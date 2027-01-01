# Your First Project

*For users of Liyana.*

From an empty folder to a program with two modules, tests and a package, in about ten minutes. You need the program `liyana`: [install a download](release/verify-download.md) or [build it from the source](local-machine-setup.md). Check it first:

```bash
liyana --version
```

## 1. Make the project

```bash
liyana init calc
cd calc
liyana run
```

It prints `10`. The first command that needs the standard library writes it to `~/.liyana`, once for all your projects.

`liyana init` made these files:

| File | For |
|---|---|
| `liyana.toml` | The name of the package, its main file and its dependencies |
| `src/main.liy` | The program. It begins in `main` |
| `.gitignore` | The files that `liyana` can make again |
| `examples/`, `docs/`, `tests/` | Empty, for you |

## 2. Write a module

Make the file `src/price.liy`:

```liyana
module calc.price;

import std.testing;

/// The price of `count` pieces. From 10 pieces on, one is free.
pub fn total(count: Int, price: Int) -> Int requires count >= 0 && price >= 0 {
    if count >= 10 {
        (count - 1) * price
    } else {
        count * price
    }
}

#[test]
fn nine_pears_have_the_full_price() -> () {
    assert_eq(total(9, 40), 360);
}

#[test]
fn the_tenth_pear_is_free() -> () {
    assert_eq(total(10, 40), 360);
}
```

`requires` is a promise of the caller. When a caller breaks it, the program stops there and does not go on with a wrong price.

Replace the text of `src/main.liy`:

```liyana fragment
module calc.main;

import calc.price;
import std.io;

fn main() -> Int effects { io } capabilities { io } {
    println_str(f"3 pears cost {total(3, 40)} cents");
    0
}
```

`effects { io }` says that `main` writes to the outside. `total` does not say it, so it can only compute.

## 3. Run and test it

```bash
liyana run
liyana test
```

The first one prints `3 pears cost 120 cents`. The second one ends with

```text
ok [attribute-test] ./src/price.liy::nine_pears_have_the_full_price -> passed
ok [attribute-test] ./src/price.liy::the_tenth_pear_is_free -> passed
```

A note `E4003` says that the compiler does not know every caller of `total`, so the program checks `requires` when it runs. It is no error.

## 4. Read an error

Write `total(3, "40")` in `src/main.liy`, and look for errors without running the program:

```bash
liyana check
```

```text
error[E1214]: argument 2 to 'total' expected 'Int', found 'String'
```

Each error has a code, and the compiler can explain it:

```bash
liyana explain E1214
```

Change the text back to `total(3, 40)`.

## 5. Build the program

```bash
liyana fmt .
liyana build --release -o calc-app
./calc-app
```

`liyana fmt` gives all files the same layout. `calc-app` is a program for your system, and it does not need `liyana`.

## 6. Use a package

Add this to `liyana.toml`:

```toml
[dependencies]
args = { git = "https://github.com/keaz/aicore-args", tag = "v0.1.0" }
```

Then get it:

```bash
liyana lock
liyana check
```

`liyana lock` writes `liyana.lock` with the commit and the checksum of each package. Put this file into git too, so that everybody builds with the same ones. Now `import args;` works in your sources. [The page of the package](https://github.com/keaz/aicore-args) shows its functions.

## Next

- The language, step by step: [tutorial](tutorial/01-hello-world.md)
- Your editor: [setup for VS Code and others](ide-integration.md)
- Files, network, time: [IO cookbook](io-cookbook.md)
- Packages in detail: [package workflow](package-workflow.md)
