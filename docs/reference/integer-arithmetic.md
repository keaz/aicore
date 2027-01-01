# Integer Arithmetic and Overflow

See also: [Expressions](./expressions.md), [Types](./types.md), [Contracts](./contracts.md)

Integer arithmetic in Liyana never wraps silently. An operation whose exact
result does not fit its type stops the program with a structured panic, unless
the code asks for another overflow policy with a method. A
[shift](#shifts-and-bitwise-operators) by a negative amount, or by at least the
number of bits of the type, does the same.

The checks are generated in `src/codegen/generator_arith.rs`, the checks the
compiler removes are decided in `src/codegen/overflow_facts.rs`, and the
compile-time rules (`E1320`, `E1321`) are in `src/typecheck.rs`.

## Checked operators (the default)

`+`, `-`, `*` and unary `-` on every integer type (`Int`, `Int8`..`Int128`,
`ISize`, `UInt8`..`UInt128`, `USize`/`UInt`) trap when the result is outside the
type's range. The compound forms `+=`, `-=` and `*=` follow the same rule.

| Expression | Result |
| --- | --- |
| `9223372036854775807 + x` with `x: Int = 1` | panic `integer_overflow{op:add,type:Int}: Int addition overflows` |
| `a - b` with `a: UInt8 = 0`, `b: UInt8 = 1` | panic `integer_overflow{op:sub,type:UInt8}: UInt8 subtraction overflows` |
| `m * 2` with `m: Int32 = 2147483647` | panic `integer_overflow{op:mul,type:Int32}: Int32 multiplication overflows` |
| `-m` with `m: Int8 = -128` | panic `integer_overflow{op:neg,type:Int8}: Int8 negation overflows` |
| `n += 1` with `n: UInt16 = 65535` | panic `integer_overflow{op:add,type:UInt16}: UInt16 addition overflows` |

The panic message has the form
`integer_overflow{op:<add|sub|mul|neg>,type:<T>}: <T> <addition|subtraction|multiplication|negation> overflows`.
It is printed as `Liyana panic at <file>:<line>:<column>: <message>` on standard error,
and the process exits with a non-zero status. Division follows the same model:
`MIN / -1` panics with `integer_overflow{op:div,type:<T>}: <T> division
overflows (<MIN> / -1)`, and a zero divisor panics with
`division_by_zero{op:<div|rem>,type:<T>}: integer division by zero` (or
`integer remainder by zero` for `%`; see [Expressions](./expressions.md)).
`MIN % -1` does not panic: the result is `0`.

A negated integer literal is a constant, not a negation at run time: `-128i8`
is `Int8`'s minimum and does not trap, although `128i8` alone does not fit.

When every operand of `+`, `-`, `*` or `/` is an integer literal, `liyana check`
evaluates the operation, and a result that does not fit is the compile-time
error `E1320` (`let b: UInt8 = 200 + 100;`). The evaluation is exact on every
width, so a `UInt128` product above `Int128`'s maximum that fits `UInt128`
(range `0..=340282366920938463463374607431768211455`) is accepted. A `const`
initializer or struct field default that overflows is `E1317` instead. A
literal division by zero (`5 / 0`) is not caught by `liyana check`; it panics at
run time.

## Literal ranges

An integer literal can be any value of its type. Its type is its suffix's
type (`18446744073709551615u64`), else the type that its context gives it (see
[Number literals](./types.md#number-literals)), else
`Int`. So `UInt64`, `USize` and `UInt` literals go up to
`18446744073709551615`, and a negated literal reaches each signed minimum:
`-9223372036854775808` for `Int` and `Int64`, `-128i8`,
`-170141183460469231731687303715884105728` for `Int128`. Literal patterns
and range-pattern bounds follow the same rule
(`9223372036854775808..=18446744073709551615` on a `UInt64`).

```liyana
const U64_MAX: UInt64 = 18446744073709551615;

fn is_int_min(x: Int) -> Bool {
    match x {
        -9223372036854775808 => true,
        _ => false,
    }
}
```

A literal outside its type is the compile-time error `E1204` (`E1234` for a
pattern), with the type's range: `let x = 9223372036854775808;` (an `Int`),
`let y: UInt64 = 18446744073709551616;`, `9223372036854775808i64` (only
`-9223372036854775808i64` fits). A value above `UInt128`'s maximum is `E0004`.
`liyana check`, `liyana build`, `const` evaluation and `liyana fmt` use the same
exact value, for every type. One limit remains: the contract verifier reasons
in `Int`, so a `requires` or `ensures` clause with a literal outside `Int`'s
range stays a run-time check (`E4003` note).

## Explicit overflow policies

Each integer type has methods that name what happens on overflow. The operand
has the receiver's type (an unsuffixed literal takes it: `x.wrapping_add(1)`).

| Method | Result type | On overflow |
| --- | --- | --- |
| `x.wrapping_add(y)`, `wrapping_sub`, `wrapping_mul` | `T` | keeps the low bits (two's complement) |
| `x.wrapping_neg()` | `T` | `0 - x` modulo 2^bits (also on unsigned types) |
| `x.checked_add(y)`, `checked_sub`, `checked_mul` | `Option[T]` | `None` |
| `x.checked_div(y)`, `x.checked_rem(y)` | `Option[T]` | `None` for a zero divisor and for signed `MIN / -1` (also `MIN % -1`) |
| `x.checked_neg()` | `Option[T]` | `None` (on unsigned types, `None` unless `x` is `0`) |
| `x.saturating_add(y)`, `saturating_sub`, `saturating_mul` | `T` | clamps to `T`'s minimum or maximum |
| `x.saturating_neg()` | `T` | clamps (signed types only) |

```liyana
fn fnv1a_step(hash: UInt32, byte: UInt32) -> UInt32 {
    (hash ^ byte).wrapping_mul(16777619u32)
}

fn add_quantity(stock: UInt16, delivered: UInt16) -> Option[UInt16] {
    stock.checked_add(delivered)
}
```

The names match the conversion methods (`checked_to_u8`, `saturating_to_i32`,
`wrapping_to_u16`). Misuse is `E1321`: a float receiver (float arithmetic does
not overflow), an operand of another integer type, `wrapping_div` /
`wrapping_rem` / `saturating_div` / `saturating_rem` (use `checked_div` /
`checked_rem` or the operator), or `saturating_neg` on an unsigned type. A wrong
number of arguments is `E1213`.

```liyana error=E1320,E1321
fn main() -> Int {
    let b: UInt8 = 200 + 100;
    let small: Int8 = 5i8;
    let mixed = small.wrapping_add(1i16);
    0
}
```

## Checks the compiler removes

The compiler leaves out an overflow check when interval arithmetic proves that
the exact result fits the type, and the check of a shift when it proves that the
amount is allowed. It knows:

- integer literals;
- the range of each local's declared type (`UInt8` is `0..=255`);
- the range of an immutable `let` from its initializer (`let w = byte as Int` is
  `0..=255`);
- the bounds a function's `requires` clause puts on a parameter
  (`requires n >= 0 && n <= 1000`), when the parameter is never rebound or
  assigned in the body. The clause itself is evaluated with all checks;
- `%` and `/` by a literal, `&` with a non-negative operand, `>>` / `>>>` of a
  non-negative value by a literal, lossless `as` casts, and nested `+ - *`.

```liyana
fn area(w: Int, h: Int) -> Int requires w >= 0 && w <= 100000 && h >= 0 && h <= 100000 {
    w * h // no overflow check: the product is at most 10^10
}

fn bit(flags: UInt32, n: UInt32) -> Bool requires n < 32 {
    ((flags >> n) & 1) == 1 // no check of the shift: `n` is in 0..32
}
```

128-bit arithmetic always keeps its check. The check of a 128-bit shift goes away
like the others: `x << 3`, `x << (n & 127)`, or a bound in `requires`. In optimized builds (`-O1` and
above) LLVM removes further checks that its own range analysis proves.

`liyana check --show-checks` lists the operations that can still stop a program, and
what the compiler does not know about their values. It proves more than the list
above, for example from the conditions of `if` and `while`. For `+` and `-` with at
most 64 bits, a build leaves these checks out too
([which ones](./contracts.md#overflow-checks-that-a-build-leaves-out)). The program
keeps the other checks with such a proof: of `*`, of a negation, of 128-bit steps,
of divisions and of shifts.

## Cost

A check is one `llvm.{s,u}{add,sub,mul}.with.overflow` intrinsic, or one
comparison for a shift, and a branch to a cold panic block. For a counter in a
condition, such as `if found { count += 1; }`, the program adds 1 or 0 and has no
branch on the condition. `count + 0` never overflows, so the check stops the program
in the same cases. The REST runtime soak gate
(`scripts/ci/rest-runtime-soak-gate.py`, budgets in
`benchmarks/service_baseline/rest-runtime-soak-gate.v1.json`) runs with
checked arithmetic and must stay within its existing budgets; overflow checks
have no separate budget.

## Object and static library artifacts

An overflow check (like a division or bounds check) panics through the runtime
function `aic_rt_panic`. `liyana build --artifact obj` emits the module object
without the runtime, and the runtime object inside an `--artifact lib` archive
pulls in the whole runtime (TLS, sockets and their libraries). So that a C
program can link either artifact on its own, the compiler gives the module a
weak fallback `aic_rt_panic` whenever the module can panic. The fallback prints
the same `Liyana panic at <file>:<line>:<column>: <message>` line to standard error
with `write` (`_write` on Windows) and calls `exit(1)`. It runs no `drop`
method, because C code has no place where a panic ends:

```c
long aic_add(long x, long y);   /* pub fn add(x: Int, y: Int) -> Int { x + y } */
aic_add(INT64_MAX, 1);
/* stderr: Liyana panic at <file>:<line>:<column>: integer_overflow{op:add,type:Int}: Int addition overflows
   exit status: 1 */
```

When the full runtime is linked as well, its strong `aic_rt_panic` replaces
the fallback, which adds the `LIYANA_BACKTRACE` stack trace. Executables
(`--artifact exe`) always link the runtime and have no fallback.

A module that copies or releases shared values gets weak fallbacks of the
reference counting functions in the same way (see
[Memory](./memory.md)). Pass a `String` from C to an exported Liyana function
only when its data was allocated by `aic_rt_heap_alloc` or `aic_rt_string_clone`,
or is empty: the function owns its parameters and releases them, so the block
needs the runtime's header. A plain C string has none.

## Shifts and bitwise operators

`&`, `|`, `^` and `~` never panic.

`<<`, `>>` and `>>>` move the bits of the left value. `<<` discards the bits that
it moves out of the type, without a panic: `1 << 63` is `Int`'s minimum, and
`3u8 << 7` is `128`. `>>` keeps the sign, and `>>>` fills with zeros.

The amount has the type of the left value. It is allowed from 0 to the number of
bits minus 1, so in `0..64` for an `Int` and in `0..8` for a `UInt8`. Any other
amount panics, also in `<<=`, `>>=` and `>>>=`, and with and without
optimization:

| Expression | Result |
| --- | --- |
| `1 << n` with `n: Int = 64` | panic `shift_out_of_range{op:shl,type:Int}: Int shift amount is not in 0..64` |
| `x >> n` with `n: Int8 = -1` | panic `shift_out_of_range{op:shr,type:Int8}: Int8 shift amount is not in 0..8` |
| `x >>>= n` with `n: UInt128 = 128` | panic `shift_out_of_range{op:ushr,type:UInt128}: UInt128 shift amount is not in 0..128` |

When the amount is made of integer literals only and is not allowed, `liyana check`
reports it: `E1320`, or `E1317` in a `const` initializer and in the default of a
field.

```liyana error=E1320
fn high_bit(x: Int) -> Int {
    x >> 64
}
```

Some languages use only the low bits of the amount. Say this in the code when it
is what you want. It has no check:

```liyana
fn rotate_left(x: UInt64, n: UInt64) -> UInt64 {
    (x << (n & 63)) | (x >> ((64 - (n & 63)) & 63))
}
```

A `total` function needs an amount that the compiler proves, or it is
[`E2015`](./effects.md#total-functions).
