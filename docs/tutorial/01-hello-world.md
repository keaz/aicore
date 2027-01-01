# 01 Hello World

## Goal
Write and run a minimal Liyana program, and understand the entry point shape.

## Syntax you need
- `import std.io;` brings IO APIs like `print_int` into scope.
- `fn main() -> Int effects { io } capabilities { io } { ... }` is the executable entry function.
- Statements end with `;`.
- The last expression in a block is the return value when it has no trailing `;`.

## Runnable snippet
```liyana
import std.io;

fn main() -> Int effects { io } capabilities { io } {
    print_int(42);
    0
}
```

## Run it
```bash
liyana run examples/e5/hello_int.liy
```

Expected output:
```text
42
```

To write the program in a project of your own, see [Your First Project](../first-project.md).

## What to remember
- Liyana functions are pure by default.
- Any call to `std.io` requires both `effects { io }` and `capabilities { io }` on the caller.
