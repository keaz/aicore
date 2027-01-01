# Pattern Matching Reference

See also: [Expressions](./expressions.md), [Types](./types.md), [Generics](./generics.md)

This page describes `match` patterns and coverage rules. The parser is `src/parser.rs` (`parse_match_expr`, `parse_pattern`), the type rules are in `src/typecheck.rs`, exhaustiveness and reachability are in `src/match_usefulness.rs`, and code generation is `src/codegen/generator_match.rs`.

## Grammar

```ebnf
match_expr      = "match" expr "{" match_arm ("," match_arm)* ","? "}" ;
match_arm       = pattern guard_clause? "=>" expr ;   (* the "," after an arm is optional when its body is a block *)
guard_clause    = "if" expr ;

pattern         = or_pattern ;
or_pattern      = pattern_atom ("|" pattern_atom)* ;
pattern_atom    = "_"
               | ident
               | ident "@" pattern_atom
               | literal_pattern
               | range_pattern
               | "true"
               | "false"
               | "(" ")"
               | "(" pattern ")"                    (* grouping *)
               | tuple_pattern
               | variant_pattern
               | constant                           (* `LIMIT`, `codes.LIMIT`, `Header::SIZE` *)
               | struct_pattern ;

literal_pattern = "-"? int | "-"? float | char | string ;
range_pattern   = range_bound "..=" range_bound    (* both ends included *)
               | range_bound ".." range_bound      (* end excluded *)
               | range_bound ".."                  (* from a value up *)
               | "..=" range_bound ;               (* up to a value *)
range_bound     = "-"? int | char | constant ;

tuple_pattern   = "(" pattern ("," pattern)+ ","? ")" ;
variant_pattern = variant_path "(" pattern ("," pattern)* ","? ")"
               | variant_path ;
variant_path    = (ident ".")* ident ("::" ident)? ;   (* `Red`, `Color::Red`, `a.util.Color::Red` *)
constant        = variant_path ;   (* alone, it starts with a capital letter *)
struct_pattern  = variant_path "{" (field_pattern ("," field_pattern)* ","?)? (".." ","?)? "}" ;
field_pattern   = ident (":" pattern)? ;   (* `x` alone binds the field to `x` *)
```

A whole example that `liyana check` and `liyana build` accept:

```liyana
enum Shape {
    Rect(Int, Int),
    Move { x: Int, y: Int },
    Empty,
}

fn describe(s: Shape) -> Int {
    match s {
        Rect(w, 0) | Rect(0, w) => w,
        Rect(w, h) => w * h,
        Shape::Move { x: 0, y } => y,
        Move { x, .. } => x,
        Empty => 0,
    }
}

fn bucket(level: UInt8) -> Int {
    match level {
        0 => 0,
        n @ 1..=9 => n as Int,
        10..=99 => 10,
        100.. => 100,
    }
}

fn main() -> Int {
    describe(Shape::Move { x: 1, y: 2 }) + bucket(42u8)
}
```

## Semantics and Rules

- Multi-field variants (`Rect(Int, Int)`) are built and matched with one argument per field: `Shape::Rect(2, 3)`, `Rect(w, h) =>`. Their payload is the tuple `(Int, Int)`, so `Rect((w, h))` means the same. Only the form with one argument per field converts each value to the type of its field: a `UInt8` in `Rect(small, 3)` widens, and a value becomes a `dyn` object.
- Struct-like variants (`Move { x: Int, y: Int }`) are built and matched like structs: `Shape::Move { x: 1, y: 2 }`, `Move { x, .. } =>`, `Shape::Move { x: 0, y } =>`. The fields live in a payload struct named `Enum__Variant` that the compiler generates. Diagnostics on a constructor name the variant (`missing field 'Shape::Move.y'`), but diagnostics on a struct pattern still name the payload struct (`unknown field 'Shape__Move.z' in struct pattern`). JSON serde (`std.json` `encode`/`decode_with`) encodes the payload as an object (`{"tag":1,"value":{"x":1,"y":2}}`).
- A struct pattern names every field or ends with `..`; a missing field is `E1245` (`non-exhaustive struct pattern`), and so is an unknown field. This holds in a destructuring `let` too.
- Arm bodies can be block expressions with statements: `Err(e) => { log(e); return 0; }`.
- Scrutinee expression is typed first; each arm pattern must be compatible with that scrutinee type.
- A pattern looks through a `Box`: a pattern for `T` matches a `Box[T]`, as the scrutinee or at any depth (`Cons(a, Cons(b, _))` for `Cons(Int, Box[List])`). A name or `_` stands for the box itself. See [`Box` and recursive types](./types.md#box-and-recursive-types).
- Exhaustiveness and reachability use the usefulness algorithm of Maranget ("Warnings for pattern matching") over the whole pattern, not only the top-level constructor. Nested payloads, tuples, struct fields, literals, wildcards, bindings, and or-patterns are all taken into account:
  - `Some(Red)` and `Some(Green)` are different arms, and a missing `Some(Blue)` is reported
  - `(Red, true)`, `(Green, _)`, `(Blue, _)` is missing `(Red, false)`
  - `Some(1)` followed by `Some(_)` is reachable
- Types with finitely many values: `Bool`, `()`, `Option[T]`, `Result[T, E]`, declared enums, tuples and structs of such types.
- An enum without variants (`enum Never { }`) has no values. `match never { }` without arms is complete, has any type that the context needs, and is the only `match` that can have no arms. In all other places such a value is matched by `_` or a name, so a `match` on a `Result[Int, Never]` needs an `Err` arm: `Err(never) => match never { }`. See [`enum_without_variants.liy`](../../examples/core/enum_without_variants.liy).
- Integer and `Char` patterns are value ranges over the type's values: a literal (`5`, `-3`, `'a'`) is a one-value range, and `lo..=hi`, `lo..hi`, `lo..` and `..=hi` cover the values between their bounds. Arms are split at every range boundary, so ranges that together cover the type are exhaustive (`0..=127 | 128..=255` for `UInt8`, `..=-1`, `0`, `1..` for any signed type, `'\0'..='\u{D7FF}' | '\u{E000}'..='\u{10FFFF}'` for `Char`), an arm inside earlier ranges is unreachable, and a missing value is reported as the uncovered range (`101..=199`; adjacent gaps are merged).
- Range pattern rules: bounds are integer literals (an optional `-`), char literals or [constants](#constants-as-patterns), both of the same kind (`E1310` otherwise, also for `..hi` without `=`, for `..=` without an end, and for float bounds). An integer range needs an integer scrutinee (`E1234`) and a char range needs a `Char` scrutinee (`E1245`). Each bound must fit the scrutinee type (`E1234`), over the type's whole range (`9223372036854775808..=18446744073709551615` on a `UInt64`, `-9223372036854775808` on an `Int`), and a range must contain a value (`E1309` for `5..=1` or `3..3`). Ranges over floats are not supported.
- Float literal patterns (`0.0`, `-1.5`) compare with `==` against `Float32`/`Float64` values (`E1245` for other scrutinees); NaN matches no literal. Floats are covered only by a `_` or binding arm.
- `name @ pattern` binds the whole matched value to `name` and also matches `pattern`, whose own bindings apply too: `x @ 1..=9 => x`, `whole @ Some(_) => whole`. In a plain `let`, `let pair @ (a, b) = expr;` binds `pair`, `a` and `b`.
- Types with infinitely many values and no ranges (`String`, floats, generic parameters) are covered only by a `_` or binding arm.
- Binding rules:
  - each variable name may be bound only once per pattern tree (`(a, a)` is `E1252`, in a `let` too)
  - bound variable types are derived from the scrutinee and variant payload structure
  - a binding is visible in its arm's guard and body only, and shadows an outer variable with the same name there; inside a closure it is a local of the closure, not a capture (also for `if let`, `while let` and `let ... else`)
- Or-pattern rules (`p1 | p2 | ...`):
  - each alternative must bind the same set of variable names (`E1271`)
  - each shared binding name must resolve to compatible types across alternatives (`E1272`)
- The `,` after an arm is optional when its body ends with the `}` of a block, an `if`, a `match`, a loop or an `unsafe` block. The next pattern can start with any token, also with `(`, `-` or `..=`: `(_, false) => { 1 } (true, true) => 2` has two arms. Without a pattern and its `=>` behind it, such a token continues the body: `_ => { f }(1)` calls `f`. `liyana fmt` writes the `,`.
- Guard rules:
  - guard expression must type-check as `Bool` (`E1270`)
  - guarded arms are typed, but they do not count toward exhaustiveness coverage
  - a guard can assign the matched variable or a part of it. The names of the arm, and the tests and names of the later arms, keep the value from before the guard. The variable has the new value.
  - for a matched value with a resource handle or a `drop` method, which has one owner and is not copied, such a guard is an error (`E1265`). Change it in the body of the arm, or compute the condition before the `match`. A number, a `Bool` or another plain part can be assigned. [`match_guard_assigns.liy`](../../examples/core/match_guard_assigns.liy) shows both.

  ```liyana
  import std.io;
  import std.string;

  fn main() -> Int effects { io } capabilities { io } {
      let mut best = Some(f"old {1}");
      match best {
          Some(x) if { best = Some("new"); string.len(x) > 9 } => println_str(x),
          Some(y) => println_str(y),       // prints "old 1"
          None => (),
      };
      0
  }
  ```

- A non-exhaustive match is an error that lists up to 8 witness patterns of values no unguarded arm matches. The suggested fix inserts one arm per listed witness, `<witness> => unreachable("unhandled pattern: <witness>")`, and adds `effects { panic }` to the function (`liyana diag apply-fixes` applies it):
  - `E1246` for `Bool`, `E1247` for `Option`, `E1248` for `Result`, `E1249` for declared enums
  - `E1290` for every other type (tuples, structs, integers, strings, chars)
  - when every missing value is a whole variant (`Blue`, `Some(_)`), the message names the variants (``missing variant `Some` ``); otherwise it shows the witness patterns (`Some(Blue)`, `(Red, false)`, `_`)

  ```liyana error=E1247
  enum Color { Red, Green, Blue }

  fn code(c: Option[Color]) -> Int {
      match c {
          Some(Red) => 1,
          Some(Green) => 2,
          None => 0,
      }
  }

  fn main() -> Int { code(None) }
  ```

  The error is ``non-exhaustive match: missing pattern `Some(Blue)` ``.
- An arm is unreachable (`E1251`) when every value it matches is already matched by an earlier unguarded arm.
- Tuple patterns destructure by position and use the same comma-based shape as tuple literals. A pattern with more or fewer parts than the tuple is `E1242`, also in `let`.
- Variant disambiguation at parse time:
  - identifier with payload syntax `Name(...)` is variant pattern
  - bare uppercase identifier is a variant without a payload or a constant, and never a new variable. An unknown name is an error (`E1245`), which names a constant with a similar name.
  - bare lowercase identifier is treated as variable-binding pattern
  - a qualified path is a variant (`Enum::Variant`, `Option::Some`, `Result::Err`) or a constant (`codes.LIMIT`, `Header::SIZE`). The enum of a variant must be the scrutinee's type (`E1245`).
- Code generation lowers every pattern the checker accepts, so `liyana check` and `liyana build` agree on the patterns of a match. Arm bodies agree too: an arm such as `None` or `Err(e)` that fixes only part of its type takes the type of the whole `match`, also when it is the tail of a block (`Some(t) => { let n = t.name; Some(Thing { name: n }) }`). A `let` without a type annotation needs no annotation for this.
- Pattern lowering details:
  - integer literals of every width and char literals compare with `icmp`; strings compare by content
  - enum variants test the tag; variant payloads, tuple elements, and struct fields are matched recursively to any depth (`Some(Some(Some(7)))`, `Rect((w, 0))`, `Pixel { lit: true, color: Red, level }`)
  - or-patterns, bindings at any depth, and guards are supported everywhere; a guard that fails falls through to the next arm
  - arms are tried in order; matches whose arms are all flat (bindings, wildcards, `true`/`false`, variants with a binding or wildcard payload) use a single tag switch
  - the checker proves exhaustiveness, so no arm matching is unreachable; if it ever happened at run time the program panics with `match_failure`

## Constants as Patterns

A constant stands for its value in a pattern, alone or at the ends of a range:

```liyana
const FOUND: Int = 200;
const FIRST_ERROR: Int = 400;
const LAST_ERROR: Int = FIRST_ERROR + 199;

fn name_of(status: Int) -> String {
    match status {
        FOUND => "found",
        FIRST_ERROR..=LAST_ERROR => "error",
        _ => "other",
    }
}

fn main() -> Int {
    if name_of(503) == "error" { 0 } else { 1 }
}
```

- **Which name is a constant.** A name alone that starts with a capital letter, and each path: `LIMIT`, `codes.LIMIT` for a module, `Header::SIZE` for a type. A variant of the matched type with the same name goes first. A name alone that starts with a small letter is always a new variable, which matches every value. When a constant has the same name, `liyana check` warns (`E1393`).
- **At the end of a range** there is no new variable, so a constant with a small letter works there too.
- **Which constants.** The type is an integer type, `Bool`, `Char` or `String`, and it is the type of the matched value. A constant does not widen: an `Int32` constant for an `Int` is `E1394`, and the fix compares the values in a guard. For a [refinement type](./types.md), the constant has this type or the one of the values inside. A float has no constant pattern, and a value with parts has none.
- **The value** counts for the check, as if the pattern had the literal: a missing value (`E1246`, `E1290`), an arm that is never reached (`E1251`, also for two constants with one value) and a range without a value (`E1309`).
- **Visibility** has the usual rules: a private constant of a type is `E2102`.
- **A type parameter.** `T::SIZE` is no pattern, because its value is another one for each type. Compare it in a guard: `n if n == T::SIZE => ..`.

[`constant_patterns.liy`](../../examples/core/constant_patterns.liy) is a runnable program, and [`constant_patterns_invalid.liy`](../../examples/core/constant_patterns_invalid.liy) shows the errors.
