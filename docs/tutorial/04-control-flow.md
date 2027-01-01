# 04 Control Flow

## Goal
Use `if`, `match`, `while`, `loop`, `for`, `break`, and `continue`.

## Syntax you need
- `if cond { ... } else { ... }` is an expression.
- `match value { pattern => expr, ... }` requires exhaustive coverage.
- `while cond { ... };` repeats while true.
- `loop { ... }` repeats until `break`.
- `for n in 1..=4 { ... }` runs once for each number of a range: 1, 2, 3, and 4. `1..4` stops before 4.
- `for name in ["Ana", "Ben"] { ... }` runs once for each value of a list. A list needs `import std.vec;`.
- `break value` exits a loop with a value.
- `continue` skips to the next iteration.

## Runnable snippet
```liyana
import std.io;

fn main() -> Int effects { io } capabilities { io } {
    let mut n = 9;
    let mut acc = 0;
    while n > 0 {
        if n == 3 {
            n = n - 1;
            continue;
        } else {
            ()
        };
        acc = acc + n;
        n = n - 1;
    };
    let verified = loop {
        if acc == 42 {
            break 1
        } else {
            break 0
        }
    };
    print_int(acc * verified);
    0
}
```

## Run it
```bash
liyana run examples/core/loop_control.liy
```

Expected output:
```text
42
```

## A loop over a range and a list
Most loops go through numbers or through a list. A `for` loop does this without a counter that you change yourself.

```liyana
import std.io;
import std.vec;

fn main() -> Int effects { io } capabilities { io } {
    let mut sum = 0;
    for step in 1..=4 {
        sum = sum + step;
        println_int(sum);
    }

    for planet in ["Venus", "Earth", "Mars"] {
        println_str(planet);
    }
    0
}
```

The first loop prints the sum after each step. The second one prints each planet:
```text
1
3
6
10
Venus
Earth
Mars
```

## What to remember
- Guard conditions and `match` arms must type-check as expected (`Bool` guards, compatible arm types).
- Use `loop` when you need explicit `break` values.
- Use `for` for a range or a list, and `while` when only a condition says how often the loop runs.
- The name of a `for` loop, such as `step`, cannot change in the loop. A sum needs its own `let mut`.
- The `;` after the last `}` of a loop is optional.
