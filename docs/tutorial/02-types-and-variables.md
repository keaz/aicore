# 02 Types and Variables

## Goal
Use built-in types, type annotations, and mutable bindings.

## Syntax you need
- Built-in value types: `Int`, `Float`, `Bool`, `String`, and unit `()`.
- `let name = expr;` declares an immutable variable.
- `let mut name = expr;` declares a mutable variable.
- `let x: Type = expr;` adds an explicit type annotation.
- `f"{name} is {age} years old"` is a text with values in it. The `f` stands before the first quote.

## Runnable snippet
```liyana
import std.io;
import std.vec;

fn grow(v: Vec[Int]) -> Vec[Int] {
    vec.push(v, 2)
}

fn main() -> Int effects { io } capabilities { io } {
    let mut v: Vec[Int] = vec.new_vec();
    v = vec.push(v, 1);
    v = grow(v);
    print_int(vec_len(v));
    0
}
```

## Run it
```bash
liyana run examples/core/mut_vec.liy
```

Expected output:
```text
2
```

## Put values into a text
A text with an `f` in front can hold values. Write a name between braces, and its value takes this place. Between the braces can also be an expression, such as `degrees + 3`.

```liyana
import std.io;

fn main() -> Int effects { io } capabilities { io } {
    let city = "Oslo";
    let degrees = 18;
    println_str(f"{city} has {degrees} degrees");
    println_str(f"tomorrow: {degrees + 3}");

    let greeting = "Hello, " + city;
    println_str(greeting + "!");
    0
}
```

`println_str` prints a text and starts a new line. `+` joins two texts. The program prints:
```text
Oslo has 18 degrees
tomorrow: 21
Hello, Oslo!
```

## What to remember
- Reassignment needs `let mut`.
- Type inference works for many `let` bindings, but explicit types are useful for clarity.
- Without the `f`, the braces are normal characters: `"{city}"` prints `{city}`.
- `+` joins a text only with another text. To add a number to a text, use `f"..."`.
