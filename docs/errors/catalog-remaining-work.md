# Diagnostic Catalog: Remaining Work

Hand-off notes from the catalog rewrite (`Give every diagnostic code a verified trigger and fix in
the catalog`). Read [`catalog.md`](catalog.md) and the "Diagnostic catalog contract" section of
[`../ai-agent-implementation.md`](../ai-agent-implementation.md) first. Each item below is
independent; pick one, follow `AGENTS.md`, and remove the item from this file when it is done.

Run the catalog test after any compiler change:

```bash
cargo test --locked --test diagnostic_catalog_tests
```

## State at hand-off

- Done: one row per registered code (332 after Wave 1 item 1.1 of the execution plan), with a Mode
  column: 253 `check`, 3 `warn-unused`, 1 `build`, 1 `cli`, 19 `package`, 14 `selfhost`, 37 `internal`,
  3 `reserved`, 1 `retired`. Every runnable trigger reports its code and every fix is error-free
  (verified by `tests/diagnostic_catalog_tests.rs`, registered in `make test-unit`).
- Verification: the catalog test and the full `make ci` passed after the Wave 0 integration
  (all roadmap work up to #463 and #469 merged on `main`).

## 1. Check/build parity gaps (done)

Closed by #445: the ten former gaps are `internal` rows that name the checker code reporting them
first (`E1222`, `E1257`, `E1314` to `E1319`). Section numbers below are kept stable because the
execution plan cites them.

## 2. Generic mangling collision (done)

Closed by #499: instantiation mangling (`src/mangle.rs`) is injective and shared by the checker and
code generation; `E1255` is an `internal` backstop.

## 3. Self-host compiler reuses codes with other meanings

The "never reuse a code" policy is broken between the Rust compiler and `compiler/aic`:

- `compiler/aic/libs/ir` emits `E5001`-`E5004` and `E5010`-`E5013` with meanings unrelated to the
  Rust code generation codes of the same number (for example `E5001` = const initializer cannot be
  lowered to IR).
- `compiler/aic/libs/parser` emits `E1042` (`if` without `else`, `pub(` scope), `E1060` (invalid
  type-reference token) and `E1071` (missing `:` after a parameter name). The Rust parser no longer
  emits these, or never reaches them, with those meanings.

The catalog rows describe the Rust meaning where one exists. Decide whether to renumber the
self-host codes (the self-host compiler is frozen, see `docs/selfhost/scope-decision.md`) or to
document the self-host meanings as aliases.

## 4. Package rows without a covering test

These `package` rows name the command that produces the code, but no test asserts the code:
`E2101`, `E2106`, `E2108`, `E2110`, `E2111`, `E2113`, `E2115`. `E2125` reaches `aic lock` only as plain
`error[E2125]: ...` text, not a structured diagnostic. Add CLI or unit tests (see
`tests/e7_cli_tests.rs` and `src/package_registry.rs` tests for the pattern) and cite them in the rows.

## 5. Unverified non-snippet claims

- `E5101`, `E5102`, `E5104` (`selfhost`): the rows describe how the self-host backend produces them,
  but the self-host tools were not run. `E5103`, `E5105`, `E5205` need backend options or library
  calls that `aic_selfhost` never makes.
- `E5034` (`internal`): the claim that `E1303` pre-empts it comes from a code comment and was not
  probed; `E1282` and `E1283` were.
- `E1042` (`selfhost`): the `pub(` trigger in the row was read from the self-host parser source,
  not run.

## 6. `aic explain` text is still range-generic

`src/diagnostic_explain.rs` returns one title/summary per code range (for example every `E10xx`
gets "lexing/parsing front-end diagnostic"). The catalog now has a precise description per code;
consider generating `aic explain` summaries from it, or adding per-code text.

## 7. Smaller compiler findings (done)

Settled in Wave 2, item 2.2 (#466):

- An unknown trait in a `dyn` type reports `E1228` with a "did you mean" hint instead of `E1212`.
- `dyn` object-safety violations have their own code, `E1370`, instead of `E1214`.
- `E1209`: the "callee path cannot be empty" branch stays as an internal backstop; `x(2)` on a
  non-function local reports `E1218` with "it is a local binding of type 'Int', not a function".
- `E1054`: the dead `expect ';'` branch after a marker trait's `;` was removed.
- `E1092` is reported once: a file with syntax errors no longer runs the type checker, so the
  parser's `E1092` is not repeated by `src/typecheck.rs` (or followed by `E1213`).
- `E1253` stays as documented: lowercase `null` is the keyword `KwNull`, reported by the parser
  as `E1051`; other casings are identifiers and report `E1253`.
