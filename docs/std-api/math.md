# `std.math`

Functions and constants for numbers. All of them are free of effects. `Float` is `Float64`.

```liyana
import std.io;
import std.math;

fn main() -> Int effects { io } capabilities { io } {
    println_str(f"{math.log10(1000.0)}");      // 3.0
    println_str(f"{math.rem(-17.0, 5.0)}");    // -2.0
    println_str(f"{math.round_float(-2.5)}");  // -3.0
    0
}
```

| Functions | Meaning |
|---|---|
| `PI`, `E` | the nearest `Float` to each number |
| `abs(Int)`, `min`, `max` | for `Int` |
| `abs_float`, `min_float`, `max_float` | for `Float` |
| `pow(x, y)`, `sqrt(x)`, `cbrt(x)`, `hypot(x, y)` | powers, roots, and the length of a vector |
| `exp(x)`, `log(x)`, `log10(x)`, `log2(x)` | `E` to the power of `x`; the logarithms with the base `E`, 10 and 2 |
| `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2(y, x)` | angles are in radians |
| `sinh`, `cosh`, `tanh`, `asinh`, `acosh`, `atanh` | hyperbolic functions, and the ones that go back |
| `expm1(x)`, `log1p(x)` | `exp(x) - 1.0` and `log(1.0 + x)`, exact for an `x` close to zero too |
| `floor`, `ceil`, `round` | to an `Int` |
| `floor_float`, `ceil_float`, `round_float`, `trunc` | to a whole number that is still a `Float` |
| `rem(x, y)` | the remainder of `x / y`, exact, with the sign of `x` |
| `is_nan`, `is_infinite` | tests for the two kinds of special values |

## Limits

- **`floor`, `ceil` and `round` saturate.** A result that does not fit into an `Int` becomes the nearest `Int`, and a NaN becomes `0`: `math.floor(1e30)` is `9223372036854775807`. The versions with `_float`, and `trunc`, keep the number.
- `round` and `round_float` round a half away from zero: `math.round(2.5)` is `3`, and `math.round(-2.5)` is `-3`.
- **No function panics.** Outside of its domain a function gives a NaN: `sqrt(-1.0)`, `log(-1.0)`, `log1p(-2.0)`, `asin(2.0)`, `acosh(0.5)`, `atanh(2.0)`, `rem(1.0, 0.0)`. `log(0.0)` and `log1p(-1.0)` are negative infinity, and a result above the largest `Float` is infinity.
- `min_float` and `max_float` skip a NaN: `math.min_float(x, y)` is `y` when `x` is a NaN. `-0.0` is smaller than `0.0`.
- `exp(x)` is more exact than `pow(E, x)`, because `E` is rounded, and `log10(x)` is more exact than `log(x) / log(10.0)`.
- `log1p(1e-20)` is `1e-20`, but `log(1.0 + 1e-20)` is `0.0`, because `1.0 + 1e-20` is `1.0` as a `Float`. `expm1` helps in the same way with `exp(x) - 1.0`.
- The results come from the C library of the system. `rem`, `sqrt` and the functions that round are exact everywhere; the last digit of the others can differ between macOS and Linux.
- `%` is for integers. For two floats it is `E1230`, and the help names `math.rem`.

Example: `examples/data/math_functions.liy`.
