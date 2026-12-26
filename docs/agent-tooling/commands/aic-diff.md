# `aic diff --semantic` Agent Guide

Related docs:
- [Agent-First aic Command Playbook](../aic-command-playbook.md)
- [`docs/cli-contract.md`](../../cli-contract.md)
- [`src/semantic_diff.rs`](../../../src/semantic_diff.rs)

## What it does

`aic diff --semantic <old-file> <new-file>` compares the API of two AIC inputs and emits deterministic JSON: functions and methods, structs, enums and type aliases, traits and `impl` blocks, constants, associated types and declared effects.

Implementation source: [`src/semantic_diff.rs`](../../../src/semantic_diff.rs).

## When to use

Use semantic diff when an agent must gate refactors or API edits for compatibility impact.

High-value moments:

- pre-merge compatibility checks
- automated upgrade/migration validations
- contract/effect signature change audits

## Usage

```bash
aic diff --semantic old/main.aic new/main.aic
aic diff --semantic old/main.aic new/main.aic --fail-on-breaking
```

`--fail-on-breaking` exits non-zero when `summary.breaking > 0`.

## Output model

Top-level fields:

- `changes[]`
- `summary.breaking`
- `summary.non_breaking`

Common `changes[].kind` values:

- `function_added`
- `function_removed`
- `generics_changed`
- `params_changed`
- `return_changed`
- `changes_changed`: the function changes a `Map` or `Set` in other parameters than before
- `parameter_mode_changed`: the function takes a parameter that it borrowed before
- `share_added`: a value gets a second owner in the function, and did not before
- `effects_changed`, `capabilities_changed`
- `cost_contracts_changed`: a promise about costs, such as `#[no_alloc]`, is new or gone
- `requires_changed`
- `ensures_changed`
- `default_changed`: a method of a trait has a default body now, or no more
- `constant_added`, `constant_removed`, `constant_type_changed`, `constant_value_changed`
- `type_added`, `type_removed`, `type_changed`: an associated type
- `trait_added`, `trait_removed`, `supertraits_changed`
- `impl_added`, `impl_removed`: the `impl` of a trait, also a derived one
- `struct_added`, `struct_removed`, `shape_changed` (for example from a tuple struct to a newtype), `invariant_changed` (also the condition after `where` of a newtype or a refinement type)
- `field_added`, `field_removed`, `field_type_changed`, `field_default_changed`
- `enum_added`, `enum_removed`, `variant_added`, `variant_removed`, `variant_changed`
- `alias_added`, `alias_removed`, `alias_type_changed`
- `visibility_changed`: of a function, method, struct, enum, trait or field
- `effect_added`, `effect_removed`, `effect_visibility_changed`

A change of a function or a method has its name in `changes[].function`, one of an effect in `effect`, and one of a constant, type, field, variant, trait or `impl` in `item`:

| Name | Meaning |
|---|---|
| `Circle::area`, `Stack::push`, `Stack[Int]::total` | a method of `impl Circle`, `impl[T] Stack[T]` and `impl Stack[Int]` |
| `Shape::area` | the method in the trait `Shape` |
| `Shape[Circle]::area` | the one in `impl Shape[Circle]` |
| `Shape[Circle]`, `Describe[_]` | `impl Shape[Circle]` and `impl[T: Shape] Describe[T]`, whose type parameter is `_` |
| `LIMIT`, `Shape::SIDES`, `Circle::MAX` | a constant of the module, of a trait and of an `impl` |
| `Point`, `Point.x`, `Span.0` | a type, a field of a struct, and one of a tuple struct or a newtype |
| `Shape::Dot`, `Shape::Square.side` | a variant of an enum, and a field of `Square { side: Int }` |

An `impl` that is new or gone is one change, without its methods, and so is a struct or an enum, without its fields or variants. The order of the fields changes nothing. `self`, `self: Self` and `self: Circle` are equal.

### Ownership

No signature shows what a function does with its parameters, and which values it copies when they change. Two kinds of changes do:

- `parameter_mode_changed` has the parameter in `old` and `new`, in the form of `aic symbols --json`: `name`, `mode` (`borrows` or `takes`), `value` (`unique` for a value with one owner, `data`, or `generic` for a type parameter) and the flags `only_if_result_kept` and `uses_up`. See [the mode of a parameter](../../reference/memory.md#how-to-see-the-mode-of-a-parameter).
- `share_added` has the value in `new`, in the form of `aic check --report-shares --json`: `value`, `type`, `kept_by`, `reason` and `in_loop`, with the line and the column of the value (`at`) and of the next read (`later_use`) in the new file. With `in_loop: true` each turn of a loop makes the second owner, and a change of the value then copies it each time. See [ownership of data](../../reference/memory.md#ownership-of-data).

```json
{
  "kind": "share_added",
  "module": "examples.e7.semantic_diff",
  "function": "sum_and_raise",
  "breaking": false,
  "new": {
    "value": "'numbers'",
    "type": "Vec[Int]",
    "kept_by": { "kind": "call", "name": "raise" },
    "reason": "read_again",
    "in_loop": true,
    "at": { "line": 90, "column": 28 },
    "later_use": { "line": 91, "column": 16 }
  }
}
```

What gives no entry:

- a change of comments, of the layout, of the order of the functions, or of the name of a variable
- a share that is gone or has left a loop
- a parameter that the function borrows now and took before. This breaks the callers in one case: a value with [`#[must_end(..)]`](../../reference/memory.md#values-that-must-be-ended) that the function ended before. The callers have to end it now, and `aic check` tells them (`E2025`)
- a parameter with another type: `params_changed` says that the callers have to change
- the shares of a function that is new. `aic check --report-shares` lists them
- a version that does not compile. Its other changes are there

Contract-classification detail values:

- `new_precondition`, `removed_precondition`, `precondition_changed`
- `new_postcondition`, `removed_postcondition`, `postcondition_changed`

## Interpretation guide

- `function_removed`: breaking
- `params_changed` / `return_changed` / `generics_changed`: breaking
- `changes_changed`: breaking when `detail.added` has a parameter, because the signature is the same and the caller finds its map changed; non-breaking when there are only parameters in `detail.removed`
- `parameter_mode_changed`: breaking when the caller loses the value now and kept it before, because a use after the call is an error then. That is so for a value with one owner, for a type parameter, which can stand for such a value, and for a shared value that the function uses up, such as the `Sender` in `close_sender(tx)`. It is also breaking when only a call that keeps the result loses the value. Non-breaking for data: each caller compiles and gets the same result, but it can need a copy that it did not need before
- `share_added`: non-breaking, only the cost is new
- `effects_changed`, `capabilities_changed`:
  - an added effect or capability is breaking, because the callers need it too
  - a removed one is non-breaking
- `cost_contracts_changed`: breaking when `detail.removed` has a promise, because a caller with the same promise relies on it; non-breaking for a new one
- `requires_changed`:
  - adding/changing preconditions is breaking
  - removing preconditions is non-breaking
- `ensures_changed`:
  - adding postconditions is non-breaking
  - removing/changing postconditions is breaking
- `function_added`: non-breaking
- In a trait, a change counts for the callers and for the types with an `impl`:
  - a new method, constant or type is breaking, except with a default body or value: each `impl` needs it
  - `default_changed` is breaking when the default is gone
  - `effects_changed` and `capabilities_changed` are always breaking, because an `impl` cannot have more than the trait
  - `requires_changed` and `ensures_changed` are always breaking: an `impl` cannot require more than the trait, and it has to fulfill each `ensures` clause
- In an `impl` of a trait, a method or constant that is gone is non-breaking: the default of the trait takes its place
- `constant_value_changed`: non-breaking, except when the trait has no value any more
- `constant_type_changed`, `type_changed`, `supertraits_changed`: breaking
- `trait_removed`, `impl_removed`: breaking
- `trait_added`, `impl_added`: non-breaking
- `struct_removed`, `enum_removed`, `alias_removed`, `alias_type_changed`, `shape_changed`, `invariant_changed`: breaking, except for `same_values` below
- `invariant_changed`: `detail.classification` compares what the old and the new condition allow
  - `allows_less`: breaking for the code that makes values. An alias that gets a condition is this too
  - `allows_more`: breaking for the code that relies on the condition
  - `allows_others`: breaking for both
  - `same_values`: non-breaking, only the text is different
  - `condition_changed`: breaking, because the values are not known. They are known when the condition of a newtype or a refinement type compares `self`, a number, a `Char` or a `Bool`, with constants of the same file. Then a new value of such a constant is a change too
- `struct_added`, `enum_added`, `alias_added`: non-breaking
- `field_type_changed`, `field_removed`: breaking, except for a private field of a struct that other modules can name, because they cannot use the field
- `field_added`: breaking, because a pattern such as `Point { x, y }` needs the new field, and a literal too when it has no default value. Non-breaking when the old struct has a private field, because then no other module writes such a pattern or a literal
- `field_default_changed`: breaking when the default value is gone and other modules can write a literal
- `variant_added`, `variant_removed`, `variant_changed`: breaking, because a `match` names each variant
- `visibility_changed`: breaking when fewer modules can use the name. An item of `std` without a modifier counts as `pub`, as in the rest of the language

## Practical gate pattern

```bash
# baseline check
aic check old/main.aic --json
aic check new/main.aic --json

# compatibility gate
aic diff --semantic old/main.aic new/main.aic --fail-on-breaking
```

## Pre/post refactor snapshot workflow

```bash
cp src/main.aic before/main.aic

# apply automated or manual refactor
aic fmt src/main.aic --check
aic check src/main.aic --json

# compatibility decision
aic diff --semantic before/main.aic src/main.aic --fail-on-breaking
```

## Failure handling

Semantic diff can fail before comparison if parsing/import resolution fails.

If that happens:

1. Run `aic check <file> --json` on each side first.
2. Fix parse/type/import errors.
3. Re-run semantic diff.
