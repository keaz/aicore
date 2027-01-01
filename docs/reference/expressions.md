# Expressions Reference

See also: [Statements](./statements.md), [Pattern Matching](./pattern-matching.md), [Effects](./effects.md), [Memory](./memory.md)

This page covers expression grammar and typing/effect rules. The `liyana` CLI implements them in `src/parser.rs` (grammar and desugaring), `src/typecheck.rs` (typing) and `src/effects.rs` (effects), with code generation in `src/codegen/`.

## Grammar

```ebnf
expr           = range_expr ;
range_expr     = or_expr ((".." | "..=") or_expr)?
               | or_expr ".."                       (* slice index only *)
               | (".." | "..=") or_expr             (* slice index only *)
               | ".." ;                             (* slice index only *)
or_expr        = and_expr ("||" and_expr)* ;
and_expr       = bit_or_expr ("&&" bit_or_expr)* ;
bit_or_expr    = bit_xor_expr ("|" bit_xor_expr)* ;
bit_xor_expr   = bit_and_expr ("^" bit_and_expr)* ;
bit_and_expr   = eq_expr ("&" eq_expr)* ;
eq_expr        = cmp_expr (("==" | "!=") cmp_expr)* ;
cmp_expr       = shift_expr (("<" | "<=" | ">" | ">=") shift_expr)* ;
shift_expr     = add_expr (("<<" | ">>" | ">>>") add_expr)* ;
add_expr       = mul_expr (("+" | "-") mul_expr)* ;
mul_expr       = cast_expr (("*" | "/" | "%") cast_expr)* ;
cast_expr      = unary_expr ("as" type)* ;

unary_expr     = closure_expr
               | "&" "mut"? unary_expr
               | "await" unary_expr
               | "-" unary_expr
               | "!" unary_expr
               | "~" unary_expr
               | "*" unary_expr                      (* the value in a `Box` *)
               | postfix_expr ;

closure_expr   = ("|" closure_params? "|" | "||") ("->" type block | block | expr) ;
closure_params = closure_param ("," closure_param)* ","? ;
closure_param  = ident (":" type)? ;

postfix_expr   = primary_expr (type_args? call_suffix | field_suffix | index_suffix | try_suffix)* ;
type_args      = "::" "[" type ("," type)* "]" ;   (* explicit generic arguments: `id::[Int](x)` *)
index_suffix   = "[" expr "]" ;
call_suffix    = "(" arg_list? ")" ;
arg_list       = call_arg ("," call_arg)* ","? ;
call_arg       = ident ":" expr | expr ;
field_suffix   = "." ident | "." int ;
try_suffix     = "?" ;

primary_expr   = literal
               | path
               | struct_init
               | "(" expr ")"
               | "(" ")"
               | tuple_expr
               | list_literal
               | if_expr
               | labeled_loop
               | while_expr
               | quantifier
               | loop_expr
               | for_expr
               | break_expr
               | continue_expr
               | return_expr
               | match_expr
               | unsafe_block
               | block_expr ;

path           = (ident ".")* ident ("::" ident)* ;  (* `x`, `Color::Red`, `a.util.Id::new` *)
tuple_expr     = "(" expr "," (expr ("," expr)*)? ","? ")" ;   (* `(x,)` is a one-element tuple *)
list_literal   = "[" (expr ("," expr)* ","?)? "]" ;
if_expr        = "if" ("let" pattern "=")? expr block ("else" (block | if_expr))? ;
block_expr     = block ;
labeled_loop   = label ":" (while_expr | loop_expr | for_expr) ;
label          = "'" ident ;
while_expr     = "while" expr loop_clause* block
               | "while" "let" pattern "=" expr block ;
loop_clause    = "invariant" expr | "decreases" expr ;   (* at most one `decreases` *)
quantifier     = ("forall" | "exists") (ident | "_") "in" expr block ;
loop_expr      = "loop" block ;
for_expr       = "for" ident "in" expr block ;     (* no bare struct literal before a block, see below *)
break_expr     = "break" label? expr? ;
continue_expr  = "continue" label? ;
return_expr    = "return" expr? ;
match_expr     = "match" expr "{" match_arm ("," match_arm)* ","? "}" ;   (* the "," may be left out after an arm whose body is a block *)
match_arm      = pattern ("if" expr)? "=>" expr ;
unsafe_block   = "unsafe" block ;

struct_init    = path "{" (struct_field ("," struct_field)* ","?)? "}" ;   (* also `Enum::Variant { .. }` *)
struct_field   = ident ":" expr ;

literal        = int | float | string | template_string | char | "true" | "false" ;
template_string = ("f" | "$") '"' (text | "{" expr "}")* '"' ;   (* `f"{x}"`; see docs/grammar.ebnf *)
int            = (decimal_int | hex_int | binary_int | octal_int) int_suffix? ;
int_suffix     = "i8" | "i16" | "i32" | "i64" | "i128" | "u8" | "u16" | "u32" | "u64" | "u128" ;
decimal_int    = digit (digit | "_")* ;
hex_int        = ("0x" | "0X") (hexdigit | "_")+ ;   (* at least one digit *)
binary_int     = ("0b" | "0B") ("0" | "1" | "_")+ ;
octal_int      = ("0o" | "0O") ("0".."7" | "_")+ ;
```

## Semantics and Rules

- Binary operators are left-associative at each precedence tier.
- `*b` is the value in the `Box` `b` (`E1338` for any other type). It binds like the other prefix operators, so `*b.next` is `*(b.next)`, and a field of the contents is `(*b).next`. After a statement that ends in a block, a `*` on a new line starts the next statement. See [`Box` and recursive types](./types.md#box-and-recursive-types).
- In an expression that a block follows (an `if` or `while` condition, a `for` source, a `match`, `if let` or `while let` scrutinee), a struct literal must be in parentheses: `if (Flags {}).on { .. }`. In `if ready {}` the braces are the empty block. See [Syntax](./syntax.md#expressions).
- Strings:
  - `a + b` (and `s += t`) concatenates two `String` values; `+` with a String and another type is `E1230` (use interpolation). A text that grows in a loop with `s = s + t` or `s += t` [does not copy the old bytes each time](./memory.md#value-semantics-of-collections)
  - `<`, `<=`, `>`, `>=` order strings byte-wise, which for UTF-8 is Unicode code point order (`"apple" < "banana"`, `"é" > "z"`); `string.compare(a, b)` returns the same order as a negative, zero or positive `Int`
  - interpolation `f"{x}"` shows `String`, integer (every width, unsigned values in full), float, `Bool` and `Char` values; a struct or enum needs `impl Display` from `std.traits`, and a type without it is `E1204` (see [Core Traits](./core-traits.md))
  - the text of a float is the shortest one that reads back as the same number: `0.3`, `2.0`, `0.30000000000000004` for `0.1 + 0.2`. A `Float32` of `0.1` is `0.1`. Below 0.0001 and from 1e16 on it has an exponent: `1e-05`, `1e+16`. The others are `NaN`, `inf` and `-inf`. `float_to_string`, `print_float`, `.debug()` and JSON write the same text, and `std.string.parse_float` reads the text of each finite number back
  - an f-string has no format specifiers: `f"{x:.3}"` is an error (`E1001`), and its help has the call to write. `string.float_to_fixed(x, 3)` writes 3 digits after the point, `string.float_to_precision(x, 3)` writes 3 significant digits, and `string.float_to_exponent(x, 3)` always writes an exponent: `1.000e+01`. All round the exact value, and a tie goes to the even digit
  - the expression in an interpolation can have strings with quotes, chars and f-strings: `f"[{string.repeat("-", 3)}]"` (see [Syntax](./syntax.md#literals-and-comments))
  - interpolation needs no import: an f-string builds and runs whether or not the file imports `std.string` or `std.vec`, in any position (`let`, annotated or not, a tail, an argument, a closure body)
  - lengths and indexes: `string.len` and `string.byte_count` count bytes of the UTF-8 encoding; `substring`, `char_at`, `s[i]` and string slices count characters, whose total is `string.char_count`. A byte that is no UTF-8 counts as one character, and `char_at` and `s[i]` give `"\u{fffd}"` for it; a slice and `substring` keep the byte
- Arithmetic:
  - `+ - * /` require two operands of the same numeric type: the same integer type (width and signedness: `Int8 + Int16` is rejected), or the same float type (`E1230` otherwise)
  - `%` requires two operands of the same integer type, of any width (`E1230` for floats, whose remainder is [`math.rem`](../std-api/math.md))
  - Integer `+`, `-`, `*`, unary `-` and their compound forms panic with `integer_overflow{op:<add|sub|mul|neg>,type:<T>}: <T> <operation> overflows` when the result does not fit the type; literal-only operations that always overflow are `E1320`. `x.wrapping_add(y)`, `x.checked_add(y)` (`Option[T]`), `x.saturating_add(y)` and the `sub`/`mul`/`neg` (and `checked_div`/`checked_rem`) variants choose another policy (misuse is `E1321`). Details, the checks the compiler removes, and shifts: [Integer Arithmetic and Overflow](./integer-arithmetic.md).
  - Integer division and remainder are defined on every platform and for every integer width:
    - `/` truncates toward zero; `%` has the sign of the dividend (`-7 / 2 == -3`, `-7 % 2 == -1`)
    - a zero divisor panics with `division_by_zero{op:div,type:<T>}: integer division by zero` (`op:rem` and `integer remainder by zero` for `%`)
    - for signed types, `MIN / -1` panics with `integer_overflow{op:div,type:<T>}: <T> division overflows (<MIN> / -1)`; `MIN % -1` is `0`
    - the checks are skipped when the divisor is a non-zero literal (the overflow check also needs a literal other than `-1`), or a parameter that the function's `requires` proves non-zero (`b != 0`, `b > 0`, `b >= 1`, `b < 0`, ...) and that the body never rebinds or assigns. `requires b > 0` also rules out `-1`; `requires b != 0` keeps the overflow check.
  - Float division follows IEEE 754 (division by zero yields an infinity or NaN, no panic).
- Bitwise:
  - `& | ^` require two operands of the same integer type (any width) and produce that type; `Bool` and float operands are `E1230`.
  - `<< >> >>>` require two operands of the same integer type. An amount that is negative or not smaller than the number of bits panics with `shift_out_of_range{op:<shl|shr|ushr>,type:<T>}: <T> shift amount is not in 0..<bits>`, and is `E1320` when it is made of literals. `<<` discards the bits that it moves out. For an amount that starts again at 0, write `x << (n & 63)`. See [Shifts and bitwise operators](./integer-arithmetic.md#shifts-and-bitwise-operators).
  - `>>` is arithmetic right-shift, `>>>` is logical right-shift (`-16 >> 2` is `-4`, `-16 >>> 60` is `15`)
  - unary `~` requires an integer and produces the same type (`E1222` otherwise)
- Comparison operators (`< <= > >=`) require two operands of the same type (`E1232`) and return `Bool`. The type must be a float or have the core trait `Ord` (`E1355`).
- Equality operators (`== !=`) require two operands of the same type (`E1231`) and return `Bool`. The type must have the core trait `Eq` (`E1291`). Structs, enums, tuples, `Option` and `Vec` have it when all their parts have it.
- The operands of all six operators are only borrowed: `a == b` keeps both values usable, also when they have one owner. [Core Traits](./core-traits.md) lists which types have `Eq` and `Ord`.
- Logical operators (`&& ||`) require `Bool` operands (`E1233`). The right operand runs only when the left one does not decide the result: `a && b` does not run `b` when `a` is `false`, and `a || b` does not when `a` is `true`. So `i < v.len() && v[i] > 0` never reads past the end, and `n != 0 && total / n > 10` never divides by zero.
  - This holds everywhere: in conditions, guards, arguments, `requires` and `ensures`, and `const` values. In `a && b && c` the first `false` ends the whole chain.
  - The right operand is like a branch of an `if`. It can contain `?`, `return`, `break`, `await` and `panic(..)`, which then happen only when it runs. It can also be one that never produces a value: `i < v.len() || return None();`. A temporary in it is released when the operand ends, not at the end of the statement. A value with one owner that moves in it is `E1277` afterwards, because it may have moved. An assignment in it happens only on that path.
  - The checker looks at both operands: types, effects and capabilities do not depend on what runs.
  - To run both sides, give the right one a name first: `let saved = save(b); let ok = save(a) && saved;`.
  - The other binary operators always run both operands, from left to right.
- `await call(x)` waits for the result of an `async fn`, inside another `async fn`. It can stand wherever an expression can: `await a() + await b()`, an argument, a struct or list literal, `f"{await name()}"`. The parts of the expression that ran before it keep their values while the function waits.
- `if` requires a `Bool` condition (`E1219`) and both branches must have the same type (`E1220`). For integers of different types see [Integers of different types](types.md#integers-of-different-types), and for values that become a `dyn Trait` value see [Dyn trait objects](dyn-trait-objects.md).
  - A branch that fixes only part of its type (`if c { Err("bad") } else { Ok(1) }`, `None`, or the same in `match` arms) takes the rest from the other branches or from the expected type, in either order. This also holds for a branch or arm whose body is a block that ends in such a constructor (`Some(v) => { let y = v + 1; Ok(y) }`): the block's tail gets the type of the whole `if` or `match`.
- `while` requires a `Bool` condition (`E1273`). A `while` loop always has type `()`, so `break` with a value cannot leave it (`E1274`). Between the condition and the block, `invariant i` says what is always true there, and `decreases d` which number gets smaller, so the loop ends ([Loops](./contracts.md#loops)).
- `forall x in values { c }` is `true` when `c` is `true` for each value, and `exists x in values { c }` when it is for one of them. `values` is what a `for` loop accepts ([Quantifiers](./contracts.md#quantifiers)).
- `loop` and `break` are typed together: all breaks in one loop must agree on one break type (`E1274`). They give each other their types like the branches of an `if`.
- `continue` and `break` are valid only inside loops (`E1276`, `E1275`).
- Loop labels: `'name: while ...`, `'name: loop ...` and `'name: for ...` name a loop. `break 'name` leaves that loop and `continue 'name` starts its next iteration (the next element for `for`, the condition for `while`), from any depth of nested loops. `break 'name value` gives a labeled `loop` its value, and it is typed together with the loop's other breaks (`E1274` on a mismatch). `while` and `for` loops have type `()`, so a break with a value cannot target them (`E1274`). A label that no enclosing loop has is `E1307`; a nested loop may not reuse an enclosing loop's label (`E1308`); a label not followed by `while`, `loop` or `for`, or without its `:`, is `E1306`. Labels do not reach into closures (`E1275`/`E1276`). Without a label, `break` and `continue` apply to the innermost loop. `'a'` is still a character literal: a quote followed by a name and no closing quote is a label.
- `if let PATTERN = expr { ... } else { ... }` runs the first block with the pattern's bindings when it matches, otherwise the `else` block (optional, as for `if`; `else if` and `else if let` chain). `while let PATTERN = expr { ... }` repeats while the pattern matches; `break` and `continue` work as in `loop`. A pattern that always matches is reported (`E1251`). `liyana fmt` keeps the `if let` and `while let` forms.
- Indexing `base[index]` reads one element and panics with `index_out_of_bounds{op:index}` when it does not exist. It works on `Vec[T]` (`Int` index, element `T`), `Map[K, V]` (key `K`, value `V`; a missing key panics), `String` (`Int` character index, one-character `String`) and `Bytes` (`Int` byte index, `UInt8`). The operation comes from the type's std module, which must be imported (`E1304`). Use `vec.get`, `map.get`, `string.char_at` or `bytes.byte_at` for an `Option`/`Result` instead of a panic. Assignment `v[i] = x` is described in [Statements](./statements.md). `&v[i]` and `&mut v[i]` lend the element, and a `&mut self` method called on `v[i]` changes the element in the vector ([References](./memory.md#references)). There is no `Slice[T]` type (it is reported as unknown, `E1228`); use `Vec[T]`.
- Numeric casts `x as T` convert between numeric types only when every value of the source type is kept exactly: integer widening that keeps the sign (`Int8` to `Int16`, `UInt8` to `Int16`, `UInt32` to `UInt64`), integers of 16 bits or fewer to `Float32`, integers of 32 bits or fewer to `Float64`, and `Float32` to `Float64`. Every other pair, and any non-numeric type, is `E1305`, whose help names the method to use. `as` binds tighter than the binary operators and looser than the unary ones (`-x as Int64` is `(-x) as Int64`; `a * b as Int` is `a * (b as Int)`). `as` is a contextual keyword, so it is still usable as a name.
- Numeric conversion methods state what happens to values that do not fit. They exist on every integer and float type, with a target suffix `int`, `isize`, `usize`, `i8`..`i128`, `u8`..`u128`, `f32` or `f64`:
  - `x.checked_to_<int>()` returns `Option[T]`: `None` when the value does not fit, and for NaN and infinities.
  - `x.saturating_to_<int>()` clamps to the target range; NaN becomes `0`.
  - `x.wrapping_to_<int>()` (integers only) keeps the low bits in two's complement (`300.wrapping_to_u8()` is `44`, `(-1).wrapping_to_u8()` is `255`).
  - `x.to_f32()` / `x.to_f64()` round to the nearest float; `Float64` values beyond the `Float32` range become infinities, and NaN stays NaN.
  - A float converted to an integer truncates toward zero (`3.9.saturating_to_i8()` is `3`, `(-0.5).checked_to_u8()` is `Some(0)`).
  - Methods that do not exist for a target (`to_int`, `checked_to_f64`, `wrapping_to_` from or to a float) are `E1305`; an unknown suffix is an unknown method (`E1228`). `liyana fmt` writes casts and conversion methods back unchanged.
- Ranges: `a..b` (end excluded) and `a..=b` (end included) are `Range[T]` values of an integer or `Char` type (`E1311` otherwise), defined in `std.range` (which must be imported for a range value, `E1304`). A range binds looser than every other operator: `a + 1..b * 2` is `(a + 1)..(b * 2)`. `for i in a..b` and `for i in a..=b` with the range in the loop head count directly and need no import, over integers of any type or `Char`s (`for c in 'a'..='z'`): an inclusive range up to the type's maximum ends without overflow, and a `Char` range skips the surrogate gap (U+D800 to U+DFFF). `for i in r` iterates a `Range` value of any integer type or of `Char` (`Range[Char]`, `Range[UInt8]`, ...), also one passed to or returned from a function (see [Iterators](./iterators.md)). `std.range` provides `range_contains`, `range_len`, `range_is_empty` and the `Range` fields `start`, `end` and `inclusive`.
- Slicing: `v[a..b]`, `v[a..=b]`, `v[a..]`, `v[..b]`, `v[..=b]` and `v[..]` take a part of a `Vec`, a `String` (character indexes) or `Bytes`; a `Range[Int]` value works too (`v[r]`). Bounds outside `0..=len`, or a start after the end, panic with `index_out_of_bounds{op:index}`; `range.slice_vec` / `slice_string` / `slice_bytes` return an `Option` instead. Slicing needs `import std.range`. The open forms (`a..`, `..b`, `..`) are only allowed as slice indexes (`E1311`).
- List literals `[a, b, c]` build a `Vec` (needs `import std.vec`, `E1304`); `[]` needs a known element type (`let empty: Vec[Int] = [];`; `let v = [];` is `E1204`).
- Method syntax on std collections: when a `Vec`, `Map`, `Set`, `String`, `Bytes` or `Deque` value has no inherent method of that name, `value.f(args)` calls the std module function `f(value, args)`, or `<module>_f` (`v.len()` is `vec.vec_len(v)`, `v.push(x)` is `vec.push(v, x)`). The module must be imported.
- Enum variants as values: a unit variant is written bare (`Red`, `None`) or qualified (`Color::Red`, `Option::None`); a payload variant is called (`Color::Blue(3)`, `Option::Some(x)`, `Result::Ok(v)`). A bare name that more than one visible enum declares needs a typed context or a qualifier (`E2104`). The expected type goes first, then the module itself: its own enum, or its own tuple struct or unit struct, goes before an enum or a struct of another module with the same name (`struct Empty;` next to `ChannelError::Empty` of `std.concurrent`). Local bindings shadow variant names. The legacy `None()` spelling is accepted, and `liyana fmt` prints it as `None`.
- Block expressions (`{ stmts; tail }`) open a new scope; bindings declared inside end with the block. The block's value is its tail expression, or `()` without one: `let x = { let a = 1; a + 1 };`.
- `if cond { ... }` without `else` has type `()`: the branch's value must be `()`. To throw a value away, end it with `;`, and write `let _ = ..;` for a value that [must not be ignored](./statements.md#ignored-results). Otherwise `E1220` reports "`if` without `else` has type '()'".
- Expressions that end in a block (`if`, `match`, `while`, `loop`, `for`, `{ ... }`, `unsafe { ... }`) can be statements without a trailing `;`; `liyana fmt` writes them with the `;`.
- Diverging expressions: `return`, `break`, `continue`, `panic(...)`, a `loop` without `break`, and a block whose statements end with one of them never produce a value. `panic` needs `effects { panic }`, and a `loop` that never exits needs `effects { diverge }` (`E2001`, see [Effects](./effects.md)). Their type is the bottom type (written `!` in diagnostics), which is compatible with every type:
  - an `if` branch or `match` arm that diverges does not constrain the type of the other branches (`if x > 0 { x } else { return 0 }` has type `Int`)
  - `let v = match opt { Some(n) => n, None => return 0 };` binds `v: Int`
  - `if c { break v } else { continue }` is valid inside a loop
- `return expr` can appear anywhere an expression can, including match arms and block tails (`else { return -1 }`). It always exits the innermost enclosing function or closure and is checked against that return type.
- Inside a closure, `return` leaves the closure, and `break`/`continue` cannot target loops outside the closure (`E1275`/`E1276`).
- Closure types: `|x: Int| -> Int { .. }` states the return type; without `-> T` the body is a block (`|x| { .. }`) or a single expression (`|x| x + 1`) and the return type is the expected `Fn` type's return when the context gives one, otherwise the body's type (`return` values are checked against it, `E1205`). A parameter without a type takes it from the expected `Fn` type: a `let` annotation, a function parameter (also of a generic function, once the other arguments fix its type variables: `apply(20, |x| x * 2)`, also when the closure comes first), a struct field, or the enclosing function's return type, whose own type variables count as fixed inside its body (`fn compose[A, B, C](..) -> Fn(A) -> C { |x| g(f(x)) }`). Without any context the parameter needs a type (`E1280`).
- The effects of a closure come from its body and are a part of its type. They count where the closure is called ([Effects in function types](./effects.md#effects-in-function-types)).
- Any expression of type `Fn(..) -> R` can be called: `adder(1)(41)`, `fs[0](x)`, `(|x: Int| x + 1)(41)`. `s.f(x)` and `(s.f)(x)` call the function stored in field `f` when the struct has no method `f`.
- Closures capture the outer variables they use **by value, when the closure is created**. Later assignments to the outer variable are not seen by the closure (`let mut n = 1; let f = |d: Int| -> Int { n + d }; n = 5; f(0)` is `1`).
- Names a closure binds itself are its own locals, not captures: its parameters, its `let` and `for` bindings, and the bindings of patterns in its `match` arms, `if let`, `while let` and `let ... else` (nested, tuple, struct, or- and `@` patterns included). A pattern binding is visible in its arm's guard and body and shadows an outer variable with the same name there; that outer variable is not captured. A module-qualified call inside a closure (`map.get(m, k)`) calls the module function; only locals are captured.
- A closure cannot assign to a captured variable or borrow it with `&mut` (`E1289`): the change would only reach the closure's copy. It can change the value behind a captured `RefMut`, as long as the closure is only called and not kept (see [References](./memory.md#references)). In a closure for `panic.catch` the two are `E1341` and `E1340` ([Going on after a panic](./memory.md#going-on-after-a-panic)). Otherwise pass the value as a parameter and assign the result instead: `let inc = |v: Int| -> Int { v + 1 }; n = inc(n);`. Its own `let mut` bindings can be assigned normally; its parameters cannot change, like the parameters of a function (`E1266`). This applies equally to closures stored in struct fields, returned from functions, and nested inside other closures.
- `return` is not allowed in contract expressions or constant initializers (`E1279`).
- Function calls support:
  - direct function names
  - qualified module calls (`module.symbol(...)`)
  - first-class `Fn(...) -> ...` values
  - a non-generic function or impl method named as a value (`apply(double, 2)`, `apply(a.util.double, 2)`, `apply(C::get, c)`) becomes a `Fn(...) -> ...` value; a method's `self` receiver is its first parameter, so `C::get` with `fn get(self) -> Int` has type `Fn(C) -> Int`. Its effects are a part of the type: `Fn(Int) -> Int effects { io }` ([Effects in function types](./effects.md#effects-in-function-types)). Generic functions, functions with an effect variable (`E1282`) and `&mut self` methods (`E1303`: the receiver is passed by pointer, and an `Fn(C) -> R` value receives `C` by value) cannot be used as values
  - arguments may be positional (`f(1, 2)`) or named (`f(x: 1, y: 2)`)
  - when mixed, positional arguments must come first; otherwise `E1092` is reported
  - named arguments can be supplied in any order and are matched by parameter name
  - unknown named arguments report `E1213` and include nearest-name suggestions
- Method calls are parsed as postfix field access followed by `(...)` and resolve during type checking.
- Call resolution rejects ambiguous unqualified names when multiple modules export the same symbol (`E2104`; see [Modules](./modules.md)).
- Calls to `unsafe fn` or `extern` declarations require an explicit unsafe boundary (`unsafe fn` context or `unsafe { ... }`); a call without one is `E2122`. The same holds for such a function as a value (`let f = unsafe { raw };`), because the type of the value does not say it.
- `await` is valid only inside `async fn` (`E1256`) and requires `Async[T]` (`E1257`).
- Postfix `?` works on `Result[T, E]` (the enclosing function or closure returns a `Result`) and on `Option[T]` (it returns `Option[_]`); on `Err`/`None` it returns that value early. An error of another type than the function returns needs an `impl IntoError` that converts it (`E1262` otherwise; see [Error conversion](./core-traits.md#error-conversion)). Using `?` in a function or closure with another return type is `E1261`. See [Option and Result](../std-api/option-result.md).
- Struct literals set every field exactly once, except fields declared with a default (`port: Int = 80`), which may be left out: a missing field is `E1227`, a duplicate field `E1254`, an unknown field `E1225`. Every field is written `name: expr`; there is no shorthand `P { x }` and no `..base` update syntax.
- Field access requires a struct type (`E1229`) and a declared field (`E1228`).
- Tuple values use the same parentheses form as grouping expressions: `(x)` groups, `(x,)` is a one-element tuple, and two or more elements build a tuple.
- Tuple field access uses numeric indices (`.0`, `.1`, ...); an index past the last element is `E1228`.
- Match guards must have type `Bool` (`E1270`).
- Effectful calls contribute to effect usage; in contract contexts, any effectful call is rejected (`E2002`).

## Examples

A labeled `loop` with a value, a diverging `match` arm, and a closure that captures by value. `main` returns `0` (`5 + 0 + 1 - 6`):

```liyana
fn first_square_over(limit: Int) -> Int {
    let found = 'search: loop {
        for x in 0..100 {
            if x * x > limit {
                break 'search x;
            }
        }
        break 'search -1;
    };
    found
}

fn or_zero(opt: Option[Int]) -> Int {
    let v = match opt { Some(n) => n, None => return 0 };
    v + 1
}

fn main() -> Int {
    let mut n = 1;
    let add = |d: Int| -> Int { n + d };
    n = 5;
    // closures capture by value: add(0) is 1, not 5
    first_square_over(20) + or_zero(None) + add(0) - 6
}
```

A struct has `==` when all its fields have it. A function value has none:

```liyana error=E1291
struct Button { name: String, on_click: Fn(Int) -> Int }

fn same(a: Button, b: Button) -> Bool {
    a == b
}
```
