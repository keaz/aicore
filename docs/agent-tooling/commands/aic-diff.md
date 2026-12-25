# `aic diff --semantic` Agent Guide

Related docs:
- [Agent-First aic Command Playbook](../aic-command-playbook.md)
- [`docs/cli-contract.md`](../../cli-contract.md)
- [`src/semantic_diff.rs`](../../../src/semantic_diff.rs)

## What it does

`aic diff --semantic <old-file> <new-file>` compares the API of two AIC inputs and emits deterministic JSON: functions and methods, traits and `impl` blocks, constants, associated types and declared effects.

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
- `effects_changed`, `capabilities_changed`
- `requires_changed`
- `ensures_changed`
- `default_changed`: a method of a trait has a default body now, or no more
- `constant_added`, `constant_removed`, `constant_type_changed`, `constant_value_changed`
- `type_added`, `type_removed`, `type_changed`: an associated type
- `trait_added`, `trait_removed`, `supertraits_changed`
- `impl_added`, `impl_removed`: the `impl` of a trait, also a derived one
- `effect_added`, `effect_removed`, `effect_visibility_changed`

A change of a function or a method has its name in `changes[].function`, one of an effect in `effect`, and one of a constant, type, trait or `impl` in `item`:

| Name | Meaning |
|---|---|
| `Circle::area`, `Stack::push`, `Stack[Int]::total` | a method of `impl Circle`, `impl[T] Stack[T]` and `impl Stack[Int]` |
| `Shape::area` | the method in the trait `Shape` |
| `Shape[Circle]::area` | the one in `impl Shape[Circle]` |
| `Shape[Circle]`, `Describe[_]` | `impl Shape[Circle]` and `impl[T: Shape] Describe[T]`, whose type parameter is `_` |
| `LIMIT`, `Shape::SIDES`, `Circle::MAX` | a constant of the module, of a trait and of an `impl` |

An `impl` that is new or gone is one change, without its methods. `self`, `self: Self` and `self: Circle` are equal.

Contract-classification detail values:

- `new_precondition`, `removed_precondition`, `precondition_changed`
- `new_postcondition`, `removed_postcondition`, `postcondition_changed`

## Interpretation guide

- `function_removed`: breaking
- `params_changed` / `return_changed` / `generics_changed`: breaking
- `effects_changed`, `capabilities_changed`:
  - an added effect or capability is breaking, because the callers need it too
  - a removed one is non-breaking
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
