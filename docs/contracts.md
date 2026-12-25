# Contracts (MVP)

Supported clauses:

- `requires <bool-expr>`
- `ensures <bool-expr>` (`result` available)
- `invariant <bool-expr>` on structs

Pipeline:

1. Parse and type-check contracts (`Bool` required).
2. Restricted static verifier proves/flags obligations over integer logic:
   - proven false => compile-time error
   - proven true => compile-time discharge note
   - unknown => emit residual-obligation note and keep runtime checks
3. Check the calls: one that always breaks a `requires` clause is a compile-time error.
4. With `aic check --solver`, ask the program `z3` about the clauses and calls that are still open. This removes no check.
5. Lower `requires`/`ensures` to runtime asserts:
   - `requires` runs once at function entry
   - `ensures` runs at each exit: the end of the body, each `return`, and each `?` that returns `None` or an error
6. Struct invariants are enforced on construction by rewriting struct literals through synthesized invariant-check helper constructors.
7. Runtime assert failure calls `aic_rt_panic` with structured message text.

Diagnostics:

- `E4001`: statically false `requires`.
- `E4002`: statically false `ensures`, or a call that returns a value which breaks it.
- `E4003`: residual obligation kept for runtime check (note severity).
- `E4004`: statically false struct invariant.
- `E4005`: obligation discharged statically (note severity).
- `E4006`: a call that always breaks a `requires` clause.
- `E4007`, `E4008`, `E4009`: from `aic check --solver`; see [the reference](reference/contracts.md).

Reference example:

- `examples/verify/range_proofs.aic` (mixed discharged and residual obligations)
- `examples/verify/checked_calls.aic`, `examples/verify/checked_calls_invalid.aic` (calls against `requires`)
- `examples/verify/solver_proofs.aic`, `examples/verify/solver_counterexamples.aic` (`aic check --solver`)
