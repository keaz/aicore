# Statements Reference

See also: [Expressions](./expressions.md), [Memory](./memory.md), [Contracts](./contracts.md)

This page documents statement grammar and block-level typing rules. The `liyana` CLI implements them in `src/parser.rs` (grammar), `src/typecheck.rs` (typing) and `src/contracts.rs` (runtime assertion lowering).

## Grammar

```ebnf
block          = "{" stmt* tail_expr? "}" ;
tail_expr      = expr ;

stmt           = let_stmt | assign_stmt | return_stmt | expr_stmt | assert_stmt ;
let_stmt       = "let" "mut"? ident (":" type)? "=" expr ";"
               | "let" "_" (":" type)? "=" expr ";"
               | "let" let_pattern (":" type)? "=" expr ";"
               | "let" "mut"? pattern "=" expr "else" block ";" ;
let_pattern    = tuple_pattern | struct_pattern ;   (* irrefutable: bindings and `_` inside tuples and structs *)
assign_stmt    = place assign_op expr ";" ;
place          = "*" place | (ident | "(" place ")") place_step* ;   (* `*`: the value in a `Box` *)
place_step     = "." (ident | int_lit) | "[" expr "]" ;
assign_op      = "=" | "+=" | "-=" | "*=" | "/=" | "%="
               | "&=" | "|=" | "^=" | "<<=" | ">>=" | ">>>=" ;
return_stmt    = "return" expr? ";" ;
expr_stmt      = expr ";" ;   (* the ";" may be left out after an expression that ends in a block *)
assert_stmt    = "assert" "(" expr ")" ";" ;   (* IR/runtime form; not user surface syntax *)
```

## Semantics and Rules

- Blocks are expression-producing:
  - if a tail expression exists, the block type is the tail expression type
  - otherwise the block type is `()`
- `let` bindings:
  - are immutable by default
  - require `mut` for later reassignment
  - may include explicit type annotation; otherwise type is inferred from initializer
- Let inference failures that remain unresolved are rejected (`E1204`, for example `let v = [];`) and require explicit annotations.
- Destructuring `let` takes an irrefutable tuple or struct pattern, whose parts are bindings, `_` or nested tuple and struct patterns (`let (a, _) = t;`, `let Point { x, y: py, .. } = p;`, `let Meters(x) = m;` for a tuple struct or a [newtype](./types.md#newtypes)). The rules are the ones of a pattern in `match`: the struct name must match the value's type, and a struct pattern names every field or ends with `..` (`E1245`); a tuple pattern has one part for each element (`E1242`). A refutable pattern (a literal, an or-pattern, or a variant of an enum with more variants) is rejected (`E1110`); use `let ... else` or `if let`. `let mut (a, b) = t;` is not accepted (`E1031`).
- `let _ = expr;` evaluates `expr` and binds no name:
  - `_` cannot be read afterwards (`E1041`), so a block can hold any number of `let _`, and none is reported as an unused variable
  - an annotation checks the value as for a named `let` (`let _: Int = "a";` is `E1204`); a value whose type cannot be inferred needs one (`let _: Option[Int] = None;`, otherwise `E1204`)
  - `let mut _ = expr;` is `E1031`, with a fix that removes `mut`
  - it moves nothing: after `let _ = x;` the local `x` is still usable and is cleaned up at the end of its own scope, and a borrow (`let _ = &x;`) ends with the statement
  - a value that no local owns and that needs cleanup (a `Drop` impl, a resource handle, a future) is cleaned up at the end of the statement, where `let name = expr;` keeps it until the end of the scope. See [Memory](./memory.md#discarded-values) for the exact rule
- `for _ in items { ... }` runs the body once per item and binds no name, for every source that `for x in items` accepts. See [Iterators](./iterators.md) for when each item is cleaned up.
- `let PATTERN = expr else { ... };` binds the pattern's names when it matches; otherwise the `else` block runs and must diverge (`E1302`). With `let mut` every binding is mutable. It takes no type annotation (`E1031`).
- Assignment (`name = expr;`):
  - target must already exist in scope (`E1208`)
  - target must be mutable (`E1266`): a `let mut` binding. A parameter of a function or a closure, the name of a `for` loop, and a name that a pattern binds (`match`, `if let`, `while let`, a destructuring `let`) cannot change, and neither can a part of them. To change a copy, start with a new binding of the same name: `Some(n) => { let mut n = n; n += 1; n }`
  - assigned value type must match the target binding type (`E1269`)
- Place assignment updates part of a value: a struct field (`p.x = 1`), a nested field (`p.a.b = 1`), a tuple element (`t.0 = x`, `t.1.0 = x`), a `Vec` element (`v[i] = x`), the value in a `Box` (`*b = x`, `(*b).x = 1`), the value behind a `RefMut` (`*r = x`, `r.x = 1`, `r[i] = x`), or any mix (`items[i].qty = 4`):
  - the root binding must be `let mut`, `self` in a `&mut self` method, or a `RefMut` (`E1266` otherwise)
  - each step must exist on the value's type: fields on structs, numeric elements on tuples, `Int` indexes on `Vec` (`E1228`, `E1297`)
  - the assigned value must match the place's type (`E1269`)
  - no reference to the place may be used later (`E1265`), and the place must not be, for a value with a resource handle or a `drop` method, moved (`E1277`, see [Memory](./memory.md#ownership-of-resource-handles)); a closure cannot assign to a captured variable or a part of it (`E1289`), but through a captured `RefMut` it can
  - a write through a `Ref` is rejected (`E1298`): it only reads the value
  - an index is any expression, also a block, `if` or `match`: `v[{ let last = v.len() - 1; last }] = x;`
  - order: index expressions left to right, then the right-hand side, then the store
  - a write to a `Vec` element or into a `Box` copies the shared storage first, so other values that share it are unchanged (value semantics); an index outside `0..len` panics with `index_out_of_bounds{op:assign,type:Vec}`
  - after the store, every struct on the path that declares an `invariant` is checked again; a violation panics with `contract_violation{kind:invariant,owner:<Struct>}`. The fields that the invariant reads must not be moved out of the struct (`E1277`)
- Compound assignment (`place op= expr` for `+ - * / % & | ^ << >> >>>`) works on every place above, including `Vec` elements (`v[i] += 1`, `items[i].qty -= n`):
  - it stores `place op expr`, typed like the binary expression (`E1230` and related codes for unsupported operand types); the result must have the place's type (`E1269`)
  - order: index expressions left to right, then the right-hand side, then the place is read, combined and stored; an index is evaluated once
  - arithmetic follows the binary operators: division by zero panics, and fixed-width integer types keep their width (`b += 5u8`)
  - the root must be mutable and hold a value (`E1266`, `E1277`), as for plain assignment
  - `liyana fmt` keeps the compound spelling
- Methods with a `&mut self` receiver update the caller's value:
  - `value.method(...)` and `Type::method(value, ...)` pass the receiver's storage, so assignments to `self` or its fields inside the method are visible to the caller
  - the receiver must be a `let mut` binding, a `RefMut`, `self` in another `&mut self` method, or a part of one of these, also an element of a `Vec` as in `team[0].bump()` (`E1266`), and no reference to it may be used later (`E1263`); a temporary receiver (`make().bump()`) is allowed and its update is discarded
  - after the call, every struct around the receiver that declares an `invariant` is checked again, as after an assignment: `order.item.set_qty(0)` checks `order`
  - a closure cannot call a `&mut self` method on a captured variable (`E1289`)
  - a `&mut self` method cannot be used as a first-class function value (`let f = C::bump;` is `E1303`); methods with a `self` receiver can (`C::get` has type `Fn(C) -> Int`)
  - `&mut self` is not allowed on `async` methods (`E1299`) or on trait methods used through `dyn Trait` (`E1370`), and an impl must use the same receiver form as its trait (`E1108`)
  - `self` and `&self` receivers take the receiver by value; assigning to `self` there is rejected (`E1266`)
- Return statements are checked against the return type of the enclosing function or closure, at any nesting depth: inside `if`, `while`, `loop`, `for`, and `match` blocks. A nested block's expected value type never changes what `return` must produce.
- `return expr` directly before a block's closing `}` may omit the `;`; it is then the block's tail expression (see `return_expr` in [Expressions](./expressions.md)).
- Statements after a diverging statement (`return ...;`, `panic(...);`, `break;`, `continue;`) are unreachable, and a block that ends with one has the bottom type, so it satisfies any expected type.
- Expression statements evaluate side effects and discard values. An expression that ends in a block (`if`, `match`, `while`, `loop`, `for`, `{ ... }`, `unsafe { ... }`) needs no `;` when more statements follow; directly before the closing `}` it is the block's tail.
- <a id="ignored-results"></a>A statement that ignores a `Result` is an error (`E6009`), because nobody would see that the call failed. Only the type counts, so the rule also holds for a method, a function value, a variable (`r;`) and an `async` call without `await`. There are three ways to go on:

  | Code | Meaning |
  |---|---|
  | `fs.write_text(path, text)?;` | returns the error to the caller, in a function that returns a `Result` |
  | `match fs.write_text(path, text) { Ok(_) => .., Err(err) => .. }` | handles the error here |
  | `let _ = fs.write_text(path, text);` | ignores the error on purpose |

  A value that must be ended has its own error (`E2025`, see [Memory](./memory.md#values-that-must-be-ended)). An ignored `Option` of a call with effects is valid.
- A statement that only throws away a new value is an error too (`E6008`). `v.push(x);` changes nothing, because a `Vec` is a value and `push` returns the new one. `liyana diag apply-fixes` writes `v = v.push(x);`, when `v` is a variable that can change, or a field of one. For `out: RefMut[Vec[Int]]` it writes `*out = out.push(x);`, and for a field behind `&mut self` it writes `self.items = self.items.push(x);`.
- Both rules hold for the last value of a loop body too, and for the branches of an `if` or `match` whose value nothing uses. Write `let _ = f(x);` to throw a value away on purpose. There is no `E6008` when the call can do something else:
  - the function declares an effect, or is `async`, `unsafe` or `extern`;
  - a parameter is a `RefMut`, a function value, a `dyn` value, or has a type parameter with a bound that is no core trait;
  - a parameter is an object that changes in place, or contains one: `Map`, `Set`, `ByteBuffer`, a lock, a channel. So `map.insert(m, k, v);` is right as it is;
  - the result, or a value made for the call, has one owner, so its end closes a handle or runs a `drop` method.
- Runtime assertions are represented as `Stmt::Assert` in IR after contract lowering and must type-check as `Bool` (`E1206`). They are not user syntax: `assert(x)` in source is a call. The function is in [`std.testing`](../std-api/testing.md), and a test has a plain one without an import. Elsewhere the name is unknown (`E1218`).
- Missing statement semicolons are parser errors with deterministic autofix hints (insert `;`) for `let` (`E1033`), assignment (`E1062`), and `return` (`E1034`).
- Scope is lexical; nested blocks create nested binding scopes.

## Examples

Place assignment, compound assignment on a `Vec` element, a destructuring `let`, and `let ... else`. `main` returns `0` (`4 + 0 - 1 - 3`):

```liyana
import std.vec;

struct Item { qty: Int }

fn first_or(o: Option[Int]) -> Int {
    let Some(v) = o else { return -1; };
    v
}

fn main() -> Int {
    let mut items: Vec[Item] = [Item { qty: 1 }, Item { qty: 2 }];
    items[1].qty = 4;
    items[0].qty -= 1;
    let (a, _) = (items[1].qty, 0);
    a + items[0].qty + first_or(None) - 3
}
```

`let _` and `for _`. `main` returns `0`:

```liyana
fn next_id(last: Int) -> Int { last + 1 }

fn main() -> Int {
    let _ = next_id(1);
    let _: Int = next_id(2);
    let mut turns = 0;
    for _ in 0..3 {
        turns += 1;
    }
    turns - 3
}
```

`_` binds no name, so it cannot be mutable:

```liyana error=E1031
fn main() -> Int {
    let mut _ = 1;
    0
}
```

Assignment needs `let mut`:

```liyana error=E1266
fn main() -> Int {
    let total = 1;
    total = 2;
    total
}
```
