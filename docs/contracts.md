# Contracts (MVP)

Supported clauses:

- `requires <bool-expr>`
- `ensures <bool-expr>` (`result` and `old(e)` available)
- `invariant <bool-expr>` on structs and on `while` loops
- `decreases <int-expr>` on `while` loops and on recursive functions

`forall x in xs { .. }` and `exists x in xs { .. }` are `Bool` expressions for these clauses and for bodies.

A method of a trait can have `requires` and `ensures` too; each `impl` takes them over. [The reference](reference/contracts.md#contracts-of-trait-methods) has the rules.

Pipeline:

1. Parse and type-check contracts (`Bool` required).
2. Restricted static verifier proves/flags obligations over integer logic:
   - proven false => compile-time error
   - proven true => compile-time discharge note
   - unknown => emit residual-obligation note and keep runtime checks
3. Check the calls: one that always breaks a `requires` clause is a compile-time error. So is an `impl` that requires more than its trait.
4. With `aic check --solver`, ask the program `z3` about the clauses and calls that are still open. This removes no check.
5. Lower `requires`/`ensures` to runtime asserts:
   - `requires` runs once at function entry
   - `ensures` runs at each exit: the end of the body, each `return`, and each `?` that returns `None` or an error
6. Struct invariants are enforced on construction by rewriting struct literals through synthesized invariant-check helper constructors.
7. Loop invariants and measures: `aic check` proves what it can (`src/contracts/rounds.rs`), and the rest is checked in each pass and at each call.
8. Runtime assert failure calls `aic_rt_panic` with structured message text.

Diagnostics:

- `E4001`: statically false `requires`.
- `E4002`: statically false `ensures`, or a call that returns a value which breaks it.
- `E4003`: residual obligation kept for runtime check (note severity).
- `E4004`: statically false struct invariant.
- `E4005`: obligation discharged statically (note severity).
- `E4006`: a call that always breaks a `requires` clause.
- `E4026`, `E4027`, `E4028`: a function that fails when `aic check` runs it; see [the reference](reference/contracts.md#functions-that-fail-when-they-run).
- `E4007`, `E4008`, `E4009`: from `aic check --solver`; see [the reference](reference/contracts.md).
- `E4010`: a wrong use of `old`.
- `E4011`: a wrong or missing `decreases` clause.
- `E4012`: a loop `invariant` that is always false at one of its places.
- `E4013`: a measure that does not get smaller.
- `E4014`: a wrong condition of `forall` or `exists`.
- `E4015`: an `impl` that requires more than its trait. `E4016`: the same, but the compiler cannot decide it (note severity).
- `E4017`: a `requires` clause on `drop` of the trait `Drop`.
- `E4018`: a clause that no value breaks (warning).
- `E4019`: a test that checks nothing. `E4020`: an assertion that is always true (warnings).

Reference example:

- `examples/verify/range_proofs.aic` (mixed discharged and residual obligations)
- `examples/verify/checked_calls.aic`, `examples/verify/checked_calls_invalid.aic` (calls against `requires`)
- `examples/verify/std_clauses.aic`, `examples/verify/std_clauses_invalid.aic` (the clauses of functions of `std`)
- `examples/verify/trait_contracts.aic`, `examples/verify/trait_contracts_invalid.aic` (contracts of trait methods)
- `examples/verify/tried_calls.aic`, `examples/verify/tried_calls_invalid.aic` (functions that `aic check` runs)
- `examples/verify/solver_proofs.aic`, `examples/verify/solver_counterexamples.aic` (`aic check --solver`)
- `examples/verify/loops_and_recursion.aic`, `examples/verify/loops_and_recursion_invalid.aic` (loop invariants and measures)
- `examples/verify/old_and_quantifiers.aic`, `examples/verify/old_and_quantifiers_invalid.aic` (`old`, `forall`, `exists`)
