# 08 Effects and Contracts

## Goal
Declare side effects explicitly and enforce behavior with contracts.

## Syntax you need
- Effects: `fn f() -> T effects { io, fs } capabilities { io, fs } { ... }`
- Preconditions: `requires <bool-expr>`
- Postconditions: `ensures <bool-expr>` (`result` is available in `ensures`)
- Struct invariants: `struct X { ... } invariant <bool-expr>`

## Runnable snippet (contracts)
```liyana
module examples.e4.verified_abs;
import std.io;

fn abs(x: Int) -> Int ensures result >= 0 {
    if x >= 0 { x } else { 0 - x }
}

fn main() -> Int effects { io } capabilities { io } {
    print_int(abs(-7));
    0
}
```

Run it:
```bash
liyana run examples/e4/verified_abs.liy
```

Expected output:
```text
7
```

## Runnable snippet (effect declarations)
```liyana
module examples.e4.effect_decl;
import std.io;

fn noisy() -> () effects { time, io, fs } capabilities { time, io, fs } {
    print_int(1);
    ()
}

fn main() -> Int effects { fs, io, time } capabilities { fs, io, time } {
    noisy();
    0
}
```

Run it:
```bash
liyana run examples/e4/effect_decl.liy
```

Expected output:
```text
1
```

## What to remember
- Functions are pure by default.
- The caller must declare all effects required by callees, including transitive paths.
- `capabilities { fs }` says that a function can use every file. A function that only works on a file it gets needs no such clause ([Capabilities](../reference/effects.md#capabilities)).
- Contracts are checked statically when possible and enforced at runtime when obligations remain.
