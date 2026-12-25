# Std Compatibility And Deprecation Policy (E6)

This document defines how std APIs evolve without breaking consumers unexpectedly.

## Baseline

- Canonical snapshot: `docs/std-api-baseline.json`
- Check command:

```bash
aic std-compat --check --baseline docs/std-api-baseline.json
```

CI runs this check and fails when baseline symbols are removed or changed.

The snapshot also records what each function does with the parameters that can hold a value with one owner, such as a `Map` or a value of a generic type: `borrows`, `takes_if_result_kept` or `takes` (see [Memory](reference/memory.md#how-to-see-the-mode-of-a-parameter)). A change to the right in this list breaks callers, who get `E1277`, so the check fails. A change to the left is compatible. Parameters that can only hold data are not recorded: such a change costs a copy at most.

## Deprecation

Deprecated std APIs are declared in `src/std_policy.rs`.

Current warning:

- `E6001`: deprecated API usage warning with replacement guidance

Rule:

1. Introduce replacement API.
2. Keep old API available and mark deprecated.
3. Emit `E6001` warning with migration help.
4. Update docs/examples.
5. Only remove API in a planned compatibility window with baseline update.

## Breaking Changes

Policy lint failure:

- `E6002`: compatibility check detected removed/changed std API symbols, or a function that takes a parameter it only borrowed before.

To intentionally break compatibility, update:

- std API implementation
- deprecation/migration notes
- `docs/std-api-baseline.json`

and document rationale in the related issue/PR.

### Migration notes

| Change | What to do |
|---|---|
| Only `std` makes handles (#495). A literal such as `FileHandle { handle: 0 }`, a use of the field `handle`, a write to `Vec.len`, and a use of `Vec.ptr` or `Vec.cap` are `E2102`. `net.tcp_stream(number)` is gone, the payload functions of `std.concurrent` and the internal functions of `std.pool` are for `std` only, and `async_accept_submit` returns an `AsyncAcceptOp`, whose result is the `TcpStream`. | Run `aic diag apply-fixes` on the file, then see [Only `std` makes handles](io-migration.md#11-only-std-makes-handles). |
| `join`, `join_value`, `join_task`, `cancel_task`, `close_sender` and `close_receiver` use up the variable that they get, also through a helper function or in only one branch (#495). A second join of the same variable, or a `send` after the close, gets `E1277`. Such a call always failed at run time, except a join after `cancel_task`, which returned `Cancelled`. | Move the use before the call. To wait for the end of a cancelled task, or to look at the error of a closed channel, make a copy before the call and use the copy (`let ends = task;`). |
| A float prints as the shortest text that reads back: `0.3` and not `0.29999999999999999`, and a `Float32` of `0.1` as `0.1` (#526). From 1e16 on it has an exponent (`1e+16`). `print_float` writes `NaN` and `inf`, and not `nan.0` and `inf.0`. | Update golden files and hashes of texts. Old texts read back as the same numbers. |
| `parse_float` takes decimal numbers only (#526). `0x10`, `0x1p4` and a text that goes on after a zero byte are errors. Numbers close to zero, such as `4.9e-324`, are no error any more, and `1e-400` is `0.0`. | Read a hexadecimal number with a function of your own. |
| `Iterator[State, Item]` and `Iterable[Collection, Item, State]` have only their first type parameter, and the types `Item` and `State` in the block. `next` and `iter` have no type parameters (#478). A program that writes an own `impl` of one of them gets `E1345`. Calls, loops and adapters do not change. | Run `aic diag apply-fixes` on the file. [Iterators](reference/iterators.md#from-the-former-traits) shows both forms. |
| Property tests also try the edges of a type: the smallest and the largest integers, powers of two, `-0.0`, very large and very small floats, and characters outside ASCII. Before, an integer was from -100 to 100 and a text was ASCII. A property such as `add(a, b) == add(b, a)` can fail now, because the sum overflows. | This is a fault that the property did not find before. When the numbers of the program are smaller, take a smaller type for the parameter (`Int32`), or a type of your own with a generator that calls `gen.int_in(low, high)`. [Property tests](std-api/testing.md#property-tests) has an example. |
