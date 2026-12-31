# Contracts Proof Obligations

*For contributors to the compiler.*

This runbook documents the static verifier model in the Rust compiler (`src/contracts.rs`).

## Obligation Types

- `requires`: checked against parameter ranges at function entry.
- `ensures`: checked against all explicit returns and implicit tail return.
- `invariant`: checked on struct construction through synthesized helper constructors.
- calls: the arguments are checked against each `requires` clause of the called function.
- trait methods: the `requires` clauses of an `impl` are checked against those of the trait, and its body against the `ensures` clauses of the trait.

Diagnostics:

- `E4001`: statically false `requires`
- `E4002`: statically false `ensures`, or a call that returns a value which breaks it
- `E4003`: residual obligation kept for runtime assertion
- `E4004`: statically false `invariant`
- `E4005`: obligation discharged at compile time
- `E4006`: a call that always breaks a `requires` clause
- `E4015`: an `impl` that requires more than its trait
- `E4016`: an `impl` that perhaps requires more than its trait (note)
- `E4018`: a clause that is true for each value, so it says nothing (warning)

## Theorem Subset (Supported)

The static prover is intentionally small and deterministic. It supports:

- boolean literals and `!`, `&&`, `||`
- integer literals and range reasoning for variables
- integer comparisons: `==`, `!=`, `<`, `<=`, `>`, `>=`
- integer arithmetic in range form: unary `-`, binary `+`, `-`, `*`, `/`, `%`
- path-sensitive return analysis for `ensures` over `if`-based control flow

Anything outside this subset becomes `E4003` (residual runtime check), not an unsound proof.

## Failure Example and Fix

Failing proof (`E4002`):

```bash
liyana check examples/verify/qv_contract_proof_fail.liy --json
```

Fixed version:

```bash
liyana check examples/verify/qv_contract_proof_fixed.liy --json
liyana run examples/verify/qv_contract_proof_fixed.liy
```

## Authoring Guidance

- Prefer simple linear integer invariants (`>=`, `<=`, `+`, `-`).
- Keep postconditions local to one return expression when possible.
- Use helper functions to isolate complex arithmetic and expose simple contracts.
- If `E4003` appears repeatedly, simplify the contract or split logic so the prover sees tighter ranges.
