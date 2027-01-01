# Syntax Reference

See also: [Types](./types.md), [Expressions](./expressions.md), [Statements](./statements.md), [Modules](./modules.md), [Full grammar](../grammar.ebnf)

This page describes the syntax that the `liyana` CLI accepts. The CLI reads source with the Rust lexer and parser in `src/lexer.rs` and `src/parser.rs`. They are the source of truth.

The complete grammar is [`docs/grammar.ebnf`](../grammar.ebnf), version `mvp-grammar-v8`. `tests/grammar_conformance_tests.rs` checks it against the parser in both directions: programs generated from the grammar must parse, and every example, golden and standard library program that the parser accepts must match the grammar. The header of the grammar file lists the few parser rules that EBNF cannot state.

## Grammar

### Lexical tokens

Keywords cannot be used as names:

```text
module import async extern intrinsic unsafe pub priv crate fn type const
struct enum trait impl dyn let mut return if else match for in while loop
break continue true false requires ensures where invariant effects
capabilities null await
```

`null` is reserved: the parser rejects it (`E1051`).

These names are contextual keywords. They are ordinary identifiers except in one place each:

- `total` directly before `fn` or `unsafe fn` marks a total function.
- `as` after an operand starts a cast.
- `Fn` before `(` in a type starts a function type.
- `decreases` between the clauses of a function or of a `while` loop starts a [measure](./contracts.md#loops).
- `forall` and `exists` before a name and `in` start a [quantifier](./contracts.md#quantifiers).
- `effect` before a name at the start of an item declares an [effect](./effects.md#declared-effects). In the type parameters of a function or method (`[T, effect E]`) it declares an [effect variable](./effects.md#effect-variables).
- An `effects` clause after a `Fn` type belongs to that type, except where the type is what a function returns: `fn f() -> Fn() -> Int effects { io }` gives the clause to `f`. Write `-> (Fn() -> Int effects { io })` to give it to the type.
- `self` without `: Type` as the first method parameter is the receiver. A `,` separates it from the next parameter, as between any two parameters: `fn plus(self, n: Int)`. A missing `,` is `E1024` with a fix that inserts it.

```ebnf
ident   = ascii_letter ident_char* | "_" ( ascii_letter | digit ) ident_char* ;
int     = int_digits int_suffix? ;   (* 42, 0xFF, 0b1010, 0o755, 1_000, 7u8 *)
float   = dec_digits "." dec_digits exponent? float_suffix?
        | dec_digits exponent float_suffix? ;
label   = "'" ( ascii_letter | "_" ) ident_char* ;   (* 'outer *)
```

A name cannot start with two underscores (`E0011`), because the compiler makes such names itself. The rule is for each name: of a variable, a function, a parameter, a field, a type, a variant, a constant, a module, an attribute and an effect. Each such name has one error in a file. It has no fix, because a new name must stand at each place.

```liyana error=E0011
fn main() -> Int {
    let __a = 1;
    __a
}
```

`_` alone stands for a value that needs no name. A name with one underscore at the start (`_a`), two underscores inside a name (`a__b`) and any [label](#expressions) are valid.

Strings, chars and templates are described under [Rules](#semantics-and-rules) below. Punctuation and operators:

```text
( ) { } [ ] , ; : :: . .. ..= @ # -> => ? _
+ - * / % ^ ~ ! & | && || == != < <= > >= << >> >>>
= += -= *= /= %= &= |= ^= <<= >>= >>>=
```

### Top-level grammar

This is an excerpt of `docs/grammar.ebnf`.

```ebnf
program        = module_decl? import_decl* item* ;
module_decl    = "module" module_path ";" ;
import_decl    = "import" module_path ";" ;
module_path    = ident ( "." ident )* ;

item           = attribute* ( visibility? function_item
                            | visibility? struct_decl
                            | visibility? newtype_decl
                            | visibility? enum_decl
                            | visibility? trait_decl
                            | visibility? impl_decl
                            | visibility? effect_decl
                            | "priv"? type_alias
                            | "priv"? const_decl ) ;
visibility     = "pub" | "pub" "(" "crate" ")" | "priv" ;
attribute      = "#" "[" ident attribute_args? "]" ;

function_item  = "total"? "unsafe"? function_decl
               | "async" function_decl
               | extern_decl
               | intrinsic_decl ;
function_decl  = "fn" ident signature effects_clause? capabilities_clause?
                 contract* block ;
signature      = fn_generics? "(" param_list? ")" "->" return_type
               | "[" fn_where_list "]" "(" param_list? ")" "->" return_type where_clause ;
extern_decl    = "extern" string "fn" ident "(" param_list? ")" "->" return_type
                 effects_clause contract* ";" ;
intrinsic_decl = "intrinsic" "fn" ident fn_generics? "(" param_list? ")" "->" return_type
                 effects_clause? capabilities_clause? ensures_clause* ";" ;

struct_decl    = "struct" ident generics? struct_body ;
newtype_decl   = "newtype" ident generics? "=" visibility? type type_condition? ";" ;
enum_decl      = "enum" ident generics? "{" ( variant ( "," variant )* ","? )? "}" ;
trait_decl     = "trait" ident generics? supertraits? ( ";" | "{" trait_member* "}" ) ;
supertraits    = ":" supertrait ( "+" supertrait )* ;
supertrait     = module_path type_args? ;
impl_decl      = "impl" impl_head ( ";" | "{" impl_member* "}" ) ;
impl_head      = generics? type_path type_args?
               | "[" generic_list "]" type_path type_args? where_clause ;
effect_decl    = "effect" ident ";" ;
type_alias     = "type" ident generics? "=" type type_condition? ";" ;
type_condition = "where" expr ;
const_decl     = "const" ident ":" type "=" expr ";" ;
```

### Expression precedence

From lowest to highest. All binary operators are left associative.

```text
lowest
  closure body, break value, return value   take everything to their right
  ..  ..=                                   range (at most one per expression)
  ||                                        logical or
  &&                                        logical and
  |                                         bitwise or
  ^                                         bitwise xor
  &                                         bitwise and
  ==  !=                                    equality
  <  <=  >  >=                              comparison
  <<  >>  >>>                               shift
  +  -                                      addition
  *  /  %                                   multiplication
  as                                        cast
  -  !  ~  &  &mut  await                   prefix
  call (..), f::[T](..), .field, .0, [index], ?   postfix
highest
```

## Semantics and Rules

### Parsing

- Parsing is deterministic. The parser recovers from errors at item, member and statement boundaries.
- Error recovery always terminates. Parsing work is bounded by a step budget proportional to the number of tokens. If the parser stops making progress, it reports `E1099`, which is a compiler bug.
- Code can be long without a limit, but it has a limit for its levels. A program with more is an error (`E1381`), and the compiler reads nothing after this place. No text makes the compiler crash.

  | What | The most levels |
  |---|---|
  | code: parentheses, calls, operators, `if`, `match`, closures, lists, patterns, templates | 2,000 |
  | blocks, each in the one before | 500 |
  | loops, each in the one before | 64 |
  | a type, such as `Vec[Option[Int]]` | 256, and 64 KiB when it is written out |

  Each part of a chain is a level: `a + b + c`, `a && b && c`, `a.f().g()` and `if .. else if .. else if ..`. Statements, elements of a list, arguments, arms of a `match`, alternatives of a pattern and items are beside each other, so any number of them is fine. For a chain that generated code would make longer than 2,000 parts, write a list and a loop.

### Modules and items

- `module` is optional in the entry file. A module loaded through an import must declare `module ...;` (`E2101`).
- `import` is explicit. Imports are not transitive: a module that your import imports is not visible (`E1208`).
- A qualified call names its module by the full path (`a.util.f()`) or by the last segment (`util.f()`). Types, traits and constants can have the same path in front (`a.util.Id`, `util.Id::new(1)`, `util.LIMIT`). When two imports end in the same segment (`import a.util; import b.util;`), use the full paths; the short alias is `E2104` where it is used (see [Modules](./modules.md)).
- An imported module exposes its `pub` symbols, and its `pub(crate)` symbols to modules of the same package (`E2102`).
- `pub`, `pub(crate)` and `priv` may come before functions, structs, newtypes, enums, traits, impls and effects. `pub` on a `type` declaration or a `const` is an error (`E1091`): other modules of the program see both without it.
- Struct fields take the same modifiers. In a tuple struct, `pub (` can also start a public field with a tuple type: `struct Span(pub (Int, Int), pub(crate) Int);`. A word other than `crate` before a type, as in `pub(crat) Int`, is a misspelt `pub(crate)` (`E1090`).
- `newtype UserId = Int;` declares a [type of its own](./types.md#newtypes) around a value of another type. `newtype Meters = pub Int;` makes the value visible to other modules. A missing `=` is `E1076` and a missing `;` is `E1077`. `newtype` is a keyword only before a name where an item starts.
- `type Port = Int where 1 <= self && self <= 65535;` declares a [refinement type](./types.md#refinement-types). `self` in the condition is the value. A `newtype` can have a condition too. Without `where`, a `type` declaration is another name for a type.
- `total fn` and `total unsafe fn` declare total functions and methods. `total` before `async`, `extern` or `intrinsic` is an error (`E1371`), and so is `total` on a trait method signature.
- `#[no_share]` before a function or method with a body makes a second owner of a value in it an error (`E1372`, see [Memory](./memory.md#no_share)). On anything else it is `E1373`.
- `#[no_alloc]`, `#[no_copy]` and `#[no_rc]` before a function or method with a body are promises that a call never asks for heap memory (`E1382`), never copies the contents of a value (`E1383`) and never changes how many owners a value has (`E1384`). They are checked together with everything that the function calls, and `E1385` says that a promise is not proven (see [Memory](./memory.md#no_alloc)). On anything else, with arguments or twice it is `E1386`.
- `#[no_panic]` before a function or method with a body is a promise that no panic leaves a call (`E1390`). It is checked in the same way, and `E1385` and `E1386` have the same meaning (see [Contracts](./contracts.md#a-function-that-never-panics)).
- `#[must_end(commit, rollback)]` before a struct or enum names the methods that end a value of it. A program that loses such a value is an error (`E2025`, see [Values that must be ended](./memory.md#values-that-must-be-ended)). A wrong list or place is `E2027`.
- `#[derive(Ord, Debug)]` before a struct or enum gives it [core traits](./core-traits.md#derive) by its parts. A wrong name or place is `E1358`.
- `#[name("userId")]` before a field of a struct, or of a variant with `{ .. }`, gives the field [another name in written data](./json.md#names-of-fields). Another argument is `E1396`, and two fields with one name are `E1395`.
- The other attributes are `#[test]`, `#[should_panic]` and `#[property]` for [`liyana test`](../examples/test-framework-workflow.md). A package cannot define an attribute. An attribute that would do nothing is `E1376`: another name (`#[tset]`), or an attribute of a test on something that `liyana test` cannot run, for example a method, or a `#[test]` function with parameters. A function with `#[test]` or `#[property]` needs no result type: `#[test] fn adds() { .. }`.
- `#[allocation_limit(80)]` next to `#[test]` is the largest number of bytes that the test may request (`E1388`, see [Memory](./memory.md#allocation_limit)). On anything else, with another argument or twice it is `E1387`.
- `#[may_panic(overflow, reason = "..")]` before a function or method with a body accepts its places of one kind that can stop the program, in a package with [`panic = "deny"`](./contracts.md#a-package-that-cannot-stop-by-mistake). Another form or place is `E4022`.
- `#[unstable]` marks a part of `std` that can change in each version (see [the compatibility policy](../compatibility-migration-policy.md#unstable-parts-of-std)). Only `std` can have it. In a program it is `E1376`.
- An `extern "C" fn` declaration is a signature that ends with `;`. It must declare its effects with `effects { ... }` (`E2010`); `effects { }` declares a pure C function. `requires` and `ensures` clauses can follow: the program checks them [at each call](./contracts.md#contracts-of-c-functions). Generics (`E1065`) and capabilities (`E1066`) are errors.
- An `intrinsic fn` declaration is a signature that ends with `;`. A body or a `requires` clause is an error (`E1093`). It may declare generic parameters and effects, and in `std` also `ensures` clauses ([rules](./contracts.md)). The type checker rejects capabilities on it (`E2121`), and its name must have a runtime lowering in the code generator (`E1315`); see `docs/intrinsics-runtime-bindings.md`.
- `effect db;` declares an effect of the program (see [Declared effects](./effects.md#declared-effects)). It has a name and nothing else: a body, type parameters, a list of other effects and two names in one line are `E2021`.
- `impl` declarations:
  - `impl Type { ... }` adds methods to a struct or an enum.
  - `impl Trait[Type];` and `impl Trait[Type] { ... }` implement a trait.
  - The two have one form, and the name after `impl` decides: a trait or a type. An unknown name is `E1103`.
  - `impl[T] Stack[T] { ... }`, `impl[T: Show] Show[Stack[T]] { ... }` and `impl[T] Show[Stack[T]] where T: Show { ... }` have type parameters: see [Generic implementations](./generics.md#generic-implementations).
  - `impl Trait for Type` is an error with a fix (`E1324`).
- A trait can name [supertraits](./generics.md#supertraits) after a colon: `trait Solid[T]: Shape + Convert[T, Int] { .. }`.
- A trait block holds methods, [constants](./generics.md#associated-constants) and [types](./generics.md#associated-types). A method ends with `;`, or has a [default body](./generics.md#default-method-bodies): `fn twice(self: T) -> Int { self.area() * 2 }`. It can have a [contract](./contracts.md#contracts-of-trait-methods) in both forms: `fn take(self: T, n: Int) -> Int requires n > 0;`. A constant can have a default value: `const LIMIT: Int = Self::SIZE * 8;`. An `impl` block holds methods with a body and constants with a value.
- An associated type is `type Item;` or `type Item: Display + Eq;` in a trait, and `type Item = Int;` in an `impl` of the trait. `T::Item` names it, and `T: Source[Item = Int]` is a bound that says what it is. A default type (`type Item = Int;` in a trait), type parameters (`type Item[U];`), `pub`, bounds in an `impl` and a type in an `impl` without a trait are `E1084`. The parser skips such a member and keeps parsing the file.
- The names in one parameter list or one list of generic parameters are different: `fn f(a: Int, a: Int)`, `fn f[T, T](..)` and `|a, a| ..` are `E1111`.
- Generic parameters and arguments use square brackets: `fn pick[T: Ord](a: T) -> T`, `Vec[Int]`. Angle brackets (`Vec<Int>`) are an error with a fix (`E1323`). A predicate in a `where` clause is for a generic parameter of the same declaration (`E1259`), `T: Ord`, or for an associated type of one, `T::Item: Ord`. The clause can stand at functions, methods, `impl` blocks, structs, enums and traits.
- Liyana has no macros. `name!(..)` is an error (`E1322`); the fix writes the function call or the f-string that does the same.

### Statements and blocks

- A block is a list of statements, optionally followed by a tail expression that gives the block its value.
- `let`, assignments and expression statements end with `;`. A missing `;` after `let` is `E1033` and after an assignment is `E1062`; both come with a fix.
- `return` needs a `;` unless it is the last thing in its block (`E1034`).
- Assignment is a statement, never an expression. The target is a name with optional projections: `p.x = 1;`, `t.0 = 1;`, `v[i] = 1;`. An index is any expression, also one with braces: `v[{ let last = v.len() - 1; last }] = 1;`. The operators are `=`, `+=`, `-=`, `*=`, `/=`, `%=`, `&=`, `|=`, `^=`, `<<=`, `>>=` and `>>>=`.
- `if`, `match`, `while`, `loop`, `for`, a block and an `unsafe` block are block-like. As a statement, a block-like expression needs no `;`. The parser continues an expression as far as it can, so if the next statement starts with `(`, `[`, `-`, `&` or `|`, end the block-like statement with `;`.
- `let` takes a name, or a pattern that matches every value: `let (a, b) = pair;`, `let Point { x, y: py, .. } = p;`, `let Meters(m) = length;`, `let whole @ (a, b) = pair;`. A pattern that may fail needs `else` with a block that does not finish normally: `let Some(v) = o else { return 0; };`. Without it, the pattern is an error (`E1110`).
- `let _ = value;` evaluates the value and binds no name, and `for _ in items` runs its body once per item. `_` is not a name: it cannot be read (`E1041`) or made mutable (`let mut _`, `E1031`). See [Statements](./statements.md) for when a discarded value is cleaned up.

### Expressions

- `if` is an expression. Without `else` it has type `()`; using such an `if` as a value of another type is an error (`E1220`).
- `while`, `loop`, `for`, `break`, `continue` and `return` are expressions. `loop` gives the value of `break value`.
- `if let PATTERN = value { .. } else { .. }` and `while let PATTERN = value { .. }` match one pattern.
- A loop label is written `'name:` before `while`, `loop` or `for` (`E1306` elsewhere). `break 'name` and `continue 'name` refer to it.
- `forall x in values { condition }` and `exists x in values { condition }` give a `Bool` ([Quantifiers](./contracts.md#quantifiers)). A `while` loop can have `invariant` and `decreases` clauses between its condition and its block ([Loops](./contracts.md#loops)).
- A block follows the *head* of an `if`, `while`, `for`, `match`, `if let` or `while let`, and a contract. The `{` after a name in a head starts that block: `if ready {}` tests `ready` and has an empty block, and `for i in items {}` has an empty body. Elsewhere, `ready {}` is an empty struct literal. An `if`, a `match`, a loop or an `unsafe` block can stand in a head, because a keyword starts it: `requires match x { None => true, Some(n) => n > 0 }`.
- A struct literal in a head must be in parentheses: `if p == (Point { x: 1, y: 2 }) { .. }`, `match (Flags {}) { .. }`. Inside other brackets, as in `if check(Flags {}) { .. }`, it needs none. `for tag in User { tags: [1] }.tags { .. }` is `E1377`, with a fix that adds the parentheses. The compiler still accepts `p == Point { x: 1, y: 2 }` in an `if` or `while` condition, a `match` scrutinee and a contract, and `liyana fmt` adds the parentheses.
- Before [#520](https://github.com/keaz/aicore/issues/520), `Flags {}` without parentheses was a struct literal in an `if` or `while` condition, a `match` scrutinee and a contract. Code such as `if Flags {}.on { .. }` is now a parse error: write `if (Flags {}).on { .. }`.
- `as` casts bind tighter than binary operators and looser than prefix operators: `-x as Int64` is `(-x) as Int64`. The name of a cast type cannot be followed by `<`, because `<` would start type arguments: write `(a as Int) < b`.
- A range is `a..b` or `a..=b`. Open ranges (`a..`, `..b`, `..=b`, `..`) are only valid as a slice index, as in `v[2..]` (`E1311`).
- A closure is `|x| expr`, `|x: Int| -> Int { .. }` or `|| expr`. A closure with a return type needs a block body (`E1074`). A body that starts with `{` is a block body.
- `|` has three meanings: it encloses closure parameters, it is bitwise or between operands, and it separates the alternatives of an or-pattern.
- Tuple types and tuple literals use parentheses with commas. A single parenthesized expression is grouping; `(x,)` is a one-element tuple.
- Tuple fields are read with numbers after `.`: `t.0`, `t.1`, and `t.0.1` for nested tuples.
- `f::[Int](x)` passes explicit type arguments to a call.
- Call arguments may be named: `connect(host: h, port: 80)`. Named arguments come after all positional ones (`E1092`).
- `[a, b, c]` is a list literal; it needs `import std.vec;`.

### Literals and comments

- String literals: `"..."` with escapes (`\n`, `\r`, `\t`, `\"`, `\'`, `\\`, `\0`, `\u{..}`); raw strings `r"C:\dir"` and `r#"say "hi""#` (any number of `#`, matched by the closing quote) have no escapes; multiline strings `"""..."""` may span lines and contain `"`, keep escapes, drop a line break right after the opening quotes, and when the closing quotes start their own line, remove that line's indentation from every line. An unterminated literal of any kind is `E0006`. `liyana fmt` writes literals back as written.
- Template strings `f"x = {x}"` and `$"x = {x}"` interpolate expressions. `{{`, `}}`, `\{` and `\}` are literal braces.
  - The code between `{` and `}` is an expression like any other. It can have strings, chars, block comments, braces and other f-strings (up to 50 inside of each other), and their quotes and braces end nothing: `f"[{string.repeat("-", 3)}]"`, `f"{if ok { "}" } else { f"<{x}>" }}"`.
  - Between the braces, a string or an f-string can also start and end with `\"`: `f"[{string.repeat(\"-\", 3)}]"` is the same program. Then `"` and `\\` cannot stand in it. Outside of the braces, `\"` is a quote of the text.
  - These forms are errors (`E1001`), and the help says what to write: a line break or a `//` comment between the braces, a raw or multiline string that starts with `\"`, `\\` in a string that starts with `\"`, and a `{` without its `}`. Bind the value with `let` first, and write its name between the braces.
- Line comments use `//` and run to end-of-line. Block comments are written `/* ... */`, may span lines and nest (`/* a /* b */ c */` is one comment); an unclosed block comment is `E0002`. `liyana fmt` keeps every comment: a block comment between statements or items stays where it is, and one inside an expression moves to its own line before that statement.
- Integer literals are decimal, hexadecimal (`0xFF`), binary (`0b1010`) or octal (`0o755`); `_` separates digits anywhere after the first digit or the prefix (`1_000_000`, `0b1010_0101`, `1_000_i64`, `1_000.5`). A digit that the base does not allow (`0b102`) or a prefix without digits (`0x_`) is `E0003`. A literal can be any value of its type (suffix, else expected type, else `Int`): `18446744073709551615` for `UInt64`/`USize`, `-9223372036854775808` for `Int`/`Int64`; a value outside it is `E1204`, and one above `UInt128`'s maximum is `E0004` (see [Integer Arithmetic](./integer-arithmetic.md#literal-ranges)). `liyana fmt` writes literals back as written.

### Syntax from other languages

The compiler knows common forms of Rust, C, Go, Python, TypeScript and similar languages. The error names the form of Liyana. Where one text fits all programs, `liyana diag apply-fixes` writes it:

| You write | Code | Write instead |
|---|---|---|
| `println!("x = {}", x)`, `format!(..)`, `vec![1, 2]` | `E1322` | `println_str(f"x = {x}")`, `f"..{x}.."`, `[1, 2]` |
| `fn f() { .. }` | `E1006` | `fn f() -> () { .. }`; a body with a value needs its type |
| `Option<Int>`, `Map<String, Vec<Int>>` | `E1323` | `Option[Int]`, `Map[String, Vec[Int]]` |
| `impl Show for Point { .. }` | `E1324` | `impl Show[Point] { .. }` |
| `var x = 1;`, `elif`, `x++;`, and the forms of the next table | `E1325` | `let mut x = 1;`, `else if`, `x += 1;` |
| `for (x in items) { .. }` | `E1326` | `for x in items { .. }` |

The other forms are `E1325` too. After the first error the parser goes on as if the form of Liyana were there, so one run shows the other errors of the file too.

| You write | Write instead |
|---|---|
| `x := 1;`, `const x = 1;` in a function, `int x = 1;` | `let x = 1;`, `let x: Int = 1;`, with `mut` when the variable changes |
| `let a, b = pair;` | `let (a, b) = pair;` |
| `for (let i = 0; i < n; i++) { .. }` | `for i in 0..n { .. }` |
| `for (const x of items)`, `foreach x in items` | `for x in items { .. }` |
| `for i in range(n)` | `for i in 0..n` |
| `for (i, x) in items` | `for item in items.enumerate()`, with `item.index` and `item.value` |
| `do { .. } while (a);` | `loop { ..; if !a { break; } }` |
| `if (a) f();`, `if a:` | `if a { f(); }` |
| `if a = 1 { .. }` | `if a == 1 { .. }` |
| `a === b`, `a !== b`, `a <> b` | `a == b`, `a != b` |
| `a and b`, `a or b`, `not a` | `a && b`, `a \|\| b`, `!a` |
| `0 < a < 3` | `0 < a && a < 3` |
| `a ? b : c`, `b if a else c` | `if a { b } else { c }` |
| `a ?? b` | `a.unwrap_or(b)` |
| `a?.b` | `a.map(\|it: T\| it.b)`; `a?` returns from the function |
| `x is None`, `x in items` | `x.is_none()`, `items.contains(x)` |
| `7 // 2`, `2 ** 3` | `7 / 2`; `math.pow(a, b)` for two `Float` values |
| `(x) => y`, `lambda x: y`, `move \|x\| y` | `\|x\| y` |
| `null`, `nil`, `True` | `None`, `true` |
| `'text'`, `` `a ${b}` `` | `"text"`, `f"a {b}"` |
| `switch x { case 1: .. }`, `case 1 =>`, `1 ->`, `else =>` | `match x { 1 => .., _ => .. }` |
| `1 => x = 2` in a `match` | `1 => { x = 2; }` |
| `P { a }`, `P { a = 1 }`, `new P(..)` | `P { a: a }`, `P { a: 1 }` |
| `try { .. } catch e { .. }`, `throw e;` | a `Result` with `?` or `match`; `panic("..")` for an error of the program |
| `go f();`, `defer f();` | `concurrent.try_spawn`; a type with a `drop` method |
| `# text` | `// text` |
| `def f()`, `func f()`, `function f()`, `export fn f()` | `fn f()`, `pub fn f()` |
| `class C`, `type C struct`, `interface I` | `struct C`, `trait I[T]` |
| `static X: Int = 1;` | `const X: Int = 1;` |
| `use std::io;`, `from std import io;`, `import std.io.{f};` | `import std.io;` |
| an `import` after the first item | the same line before the first item |
| `x: &T`, `x: &'a T`, `x: &mut T` | `x: Ref[T]`, `x: Ref[T]`, `x: RefMut[T]` |
| `fn f<'a, T>(..)` | `fn f[T](..)`; there are no lifetimes |
| `x: [T]`, `x: T[]`, `x: T?`, `x: (A) => B` | `x: Vec[T]`, `x: Option[T]`, `x: Fn(A) -> B` |
| `x: A \| B` | an `enum` with a variant for each type |
| `i32`, `str`, `HashMap[K, V]` | `Int32`, `String`, `Map[K, V]` |

```liyana error=E1325
fn count() -> Int {
    var x = 1;
    x
}
```
