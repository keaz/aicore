# Scaffold Guide

*For AI agents that write Liyana programs.*

Reference guide for `liyana scaffold` happy-path usage.

## Struct

Command:

```bash
liyana scaffold struct User --field name:String --field age:Int --with-invariant "age >= 0"
```

Output:

```liyana
struct User {
    name: String,
    age: Int,
} invariant age >= 0
```

## Enum

Command:

```bash
liyana scaffold enum AppError --variant NotFound --variant "InvalidInput:String"
```

Output:

```liyana
enum AppError {
    NotFound,
    InvalidInput(String),
}
```

## Function

Command:

```bash
liyana scaffold fn process_user --param u:User --return "Result[Int, AppError]" --effect io --capability io --requires "u.age >= 0" --ensures "true"
```

Output (it uses `User` and `AppError` from the sections above, so it is not a whole program):

```liyana fragment
fn process_user(u: User) -> Result[Int, AppError]
    effects { io }
    capabilities { io }
    requires u.age >= 0
    ensures true
{
    Ok(0)
}
```

The body is the first value of the return type: `0`, `0.0`, `false`, `' '`, `""`, `()`, `None`, `Ok(..)`, a tuple of such values, or an empty `Bytes`, `ByteBuffer`, `Vec`, `Map`, `Set` or `Deque`, a `Box`, a JSON `null`, or a `BigInt` or `Decimal` with the value 0. A type of `std` needs its `import` in the file, and the body calls the module by its whole path (`std.vec.new_vec()`), because a parameter can have the name of the module. The command has no value for a struct or enum of the program, a function type or a handle such as `FileHandle`, and reports `unsupported return type`.

JSON mode:

```bash
liyana scaffold fn process_user --param u:User --return "Result[Int, AppError]" --effect io --capability io --requires "u.age >= 0" --ensures "true" --json
```

Machine-readable fields:

```json
{
  "kind": "fn",
  "name": "process_user",
  "content": "fn process_user(u: User) -> Result[Int, AppError] effects { io } capabilities { io } requires u.age >= 0 ensures true {\n    Ok(0)\n}"
}
```

## Match

Command:

```bash
liyana scaffold match maybe_user --arm "Some(v)=>v.age" --arm "None=>0" --exhaustive
```

Output (a `match` expression, shown outside a function):

```liyana fragment
match maybe_user {
    Some(v) => v.age,
    None => 0,
}
```

Non-exhaustive matches must include an explicit fallback arm, for example `_=>0`.

## Test

Command:

```bash
liyana scaffold test --for process_user
```

Output (the generated test calls the plain `assert`, which a test has without an import, see [`std.testing`](../std-api/testing.md#with-liyana-test)):

```liyana fragment
#[test]
fn test_process_user_run_pass() -> () {
    // add a valid process_user invocation when fixture inputs are available
    assert(true);
}

// compile-fail fixture template:
// #[test]
// fn test_process_user_compile_fail() -> () {
//     // add intentionally invalid process_user usage and assert diagnostics
//     // assert(true);
// }
```

The test is a start, not a check: `liyana check` and `liyana test` warn that `assert(true)` is always true (`E4020`) until a comparison with a result is there. `--requires true` and `--ensures true` give clauses that say nothing (`E4018`).

## Validation

The runnable example project for these command shapes lives at `examples/e7/scaffold_examples` and is exercised by CI with:

```bash
liyana check examples/e7/scaffold_examples
liyana test examples/e7/scaffold_examples --json
```
