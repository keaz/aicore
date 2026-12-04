# Contracts Reference

See also: [Effects](./effects.md), [Statements](./statements.md), [Types](./types.md)

This page documents function/struct contracts as parsed (`src/parser.rs`), type-checked (`src/typecheck.rs`), statically verified (`verify_static` in `src/contracts.rs`), and lowered to runtime checks (`lower_runtime_asserts` in `src/contracts.rs`).

## Grammar

```ebnf
requires_clause   = "requires" expr ;
ensures_clause    = "ensures" expr ;
invariant_clause  = "invariant" expr ;

fn_decl           = ... "->" type where_clause? effects_clause? capabilities_clause?
                    (requires_clause | ensures_clause)* block ;
struct_decl       = "struct" ident ... "{" ... "}" invariant_clause? ;
```

Contract clauses come after the `effects` and `capabilities` clauses, in any order. A struct has at most one `invariant`.

## Example

```aic
struct Acct { bal: Int } invariant bal >= 0

impl Acct {
    fn withdraw(self, amt: Int) -> Acct requires amt > 0 && amt <= self.bal ensures result.bal == self.bal - amt {
        Acct { bal: self.bal - amt }
    }
}

fn main() -> Int {
    let a = Acct { bal: 10 };
    let b = a.withdraw(3);
    b.bal - 7
}
```

`a.withdraw(30)` would panic with `contract_violation{kind:requires,owner:Acct::withdraw}: requires failed in Acct::withdraw`.

## Semantics and Rules

- `requires` and `ensures` apply to non-extern functions, including methods in inherent `impl Type { ... }` blocks and trait impl blocks `impl Trait[Type] { ... }`.
- Method contracts are verified and lowered exactly like free-function contracts. Inside a method, `self` and the other parameters are in scope, and `ensures` sees `result`.
- Trait method signatures in `trait` blocks cannot declare contracts (`E1089`); put them on the impl methods.
- Known limitation: a function keeps only one `requires` and one `ensures`. When a clause kind repeats (`requires x > 0 requires x < 10`), only the last one is checked and the earlier ones are silently dropped. Combine conditions with `&&` (`requires x > 0 && x < 10`).
- Struct `invariant` applies to struct declarations. It is checked at runtime on every struct literal, and again after a place assignment changes a field of the struct (see [Statements](./statements.md)).
- Type rules:
  - `requires` must have type `Bool` (`E1200`)
  - `ensures` must have type `Bool` (`E1201`)
  - `invariant` must have type `Bool` (`E1203`)
- `ensures` expressions may reference synthetic `result` bound to the function return value type.
- Contracts run in pure mode; effectful calls in contract expressions are rejected (`E2002`), and so is `return` (`E1279`).
- Static contract verifier (`verify_static`) classifies obligations into:
  - statically false: compile-time error (`E4001`, `E4002`, `E4004`), for example `requires 1 > 2`
  - statically true: compile-time discharge note (`E4005`), for example `requires true`
  - unknown: residual runtime obligation note (`E4003`)
- Runtime lowering (`lower_runtime_asserts`) performs:
  - `requires`: inserted as entry assertions
  - `ensures`: inserted at explicit returns and implicit tail exits
  - struct invariant checks: struct literal rewrites through synthesized helper functions
- Lowered runtime contract failures use a deterministic panic message keyed by contract kind and owner: `contract_violation{kind:<requires|ensures|invariant>,owner:<owner>}: <kind> failed in <owner>`. The owner of a free function is its name; the owner of a method is `Type::method` (for example `contract_violation{kind:requires,owner:Acct::withdraw}`); the owner of an invariant is the struct name (`contract_violation{kind:invariant,owner:Acct}`).
- Struct literals inside methods go through the same invariant helpers as struct literals in free functions.
- Extern declarations cannot carry contracts (`E1066`).

## Diagnostic mapping

- `E4001`: statically false `requires`
- `E4002`: statically false `ensures`
- `E4003`: residual runtime obligation (note)
- `E4004`: statically false struct invariant
- `E4005`: statically discharged obligation (note)
