# Tail Call Optimization

*For users of AICore.*

This runtime/compiler path enables automatic tail-call optimization (TCO) for eligible tail-position function calls.

## What Is Optimized

- Self recursion in tail position (for example `fib_tail(n - 1, b, a + b)` as the branch/function tail expression)
- Mutual recursion in tail position (for example `even` tail-calls `odd`, and `odd` tail-calls `even`)
- A branch of an `if` or an arm of a `match` whose value the function returns, with or without a block (for example `_ => count(n - 1, acc + 1)`)
- The right side of `&&` or `||` when the function returns the value of the whole expression (for example `n == 0 || is_odd(n - 1)`). The left side is no tail call
- All of these also after `return` (for example `return if n == 0 { acc } else { count(n - 1, acc + 1) };`)
- No source-level annotation is required

Current lowering strategy emits LLVM `musttail` when the caller/callee signatures match exactly.

A function with a large result, such as an enum with several payload types, passes the address for its result through the tail calls, because LLVM has no `musttail` for a result in memory. For `wasm32`, tail calls need an engine with the WebAssembly tail call feature.

## What Is Not Optimized

- Non-tail recursion (for example `1 + recurse(n - 1)`)
- Calls that are not in direct return position, also when they end a block inside an operand (for example `1 + match n { 0 => { a }, _ => { f(n - 1, a) } }`)
- Signature-mismatched calls
- Calls in a generic function, or in the default body of a trait method

## Agent-Friendly Rules

1. Put recursion in a true tail position (final expression in a branch, the right side of a final `&&` or `||`, or explicit `return f(...)`).
2. Keep mutual-recursive functions signature-compatible.
3. Expect normal recursion semantics for non-tail code paths.

## Example

See: `examples/core/tail_call_optimization.liy`

This example validates:

- 1,000,000-step tail-recursive Fibonacci (`fib_tail`) without stack overflow
- 1,000,000-step mutual recursion for `is_even` / `is_odd`
- A 1,000,000-step search with `&&` and `||` (`has_factor`)
- Deterministic success output `42`

## Verification Commands

```bash
cargo test --locked --test execution_tests exec_tail_call_ -- --nocapture
cargo run --quiet --bin liyana -- check examples/core/tail_call_optimization.liy
cargo run --quiet --bin liyana -- run examples/core/tail_call_optimization.liy
```
