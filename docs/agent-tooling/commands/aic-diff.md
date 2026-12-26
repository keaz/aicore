# `aic diff` Agent Guide

`aic diff` compares two versions of a program in one of two ways:

- `--semantic` compares two source files: what do they declare, and what breaks a caller? This is the first part of this guide.
- `--ownership` compares two saved reports: what does each function cost now, and did not before? See [Compare two ownership reports](#compare-two-ownership-reports).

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
- `cost_contracts_changed`: a promise about costs (`#[no_share]`, `#[no_alloc]`, `#[no_copy]` or `#[no_rc]`) is new or gone
- `requires_changed`
- `ensures_changed`
- `default_changed`: a method of a trait has a default body now, or no more
- `constant_added`, `constant_removed`, `constant_type_changed`, `constant_value_changed`
- `type_added`, `type_removed`, `type_changed`: an associated type
- `trait_added`, `trait_removed`, `supertraits_changed`
- `impl_added`, `impl_removed`: the `impl` of a trait, also a derived one
- `struct_added`, `struct_removed`, `shape_changed` (for example from a tuple struct to a newtype), `invariant_changed` (also the condition after `where` of a newtype or a refinement type)
- `field_added`, `field_removed`, `field_type_changed`, `field_default_changed`, `field_written_name_changed` (the name in [`#[name("..")]`](../../reference/json.md#names-of-fields), or without it the name of the field)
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
- `cost_contracts_changed`: breaking when `detail.removed` has a promise, because a caller with the same promise relies on it, and because the function can get slower now without an error; non-breaking for a new one. `aic diff --ownership` does not see this change: the costs can be the same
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
- `field_written_name_changed`: breaking, because data that the old program wrote does not fit any more. This counts for a private field, too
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

## Compare two ownership reports

`aic diff --ownership` compares two reports of [`aic check --report-ownership --json`](../ownership-report.md). It says which function costs more now, why, and where. It reads only the two files: it runs no program and compiles nothing.

```bash
aic check --report-ownership=full --json > before.json
# ... change the program ...
aic check --report-ownership=full --json > after.json
aic diff --ownership --before before.json --after after.json
aic diff --ownership --before before.json --after after.json --json
aic diff --ownership --before before.json --after after.json --fail-on-regression
```

Implementation source: [`src/cost/compare.rs`](../../../src/cost/compare.rs). The schema is [`ownership-diff.schema.json`](../schemas/ownership-diff.schema.json).

| Exit code | Meaning |
|---|---|
| `0` | The comparison is complete, also when a function is worse. |
| `1` | With `--fail-on-regression`: `summary.worse` is not `0`. |
| `2` | The two reports cannot be compared, or an option is wrong. Nothing was compared. |

### Which functions belong together

The comparison goes by the `key` of a function. The folder, the lines, the layout and the names of variables change nothing. `match` says how sure it is:

| `match` | Meaning |
|---|---|
| `key` | The module, the name and the types are equal. |
| `moved` | The name and the parameters are equal, and the module is another one. |
| `renamed` | The function has another name, but the same costs at its places as one function that is gone, in the same module. |
| `maybe_renamed` | Several functions fit, or only the parameters are equal and the costs are not. A person has to look, so the verdict is never `worse`. The new costs count for the functions that call it, and those are `worse`. |

A function with another name has the old one in `before_key`. A closure belongs to the function around it. When another closure comes before it, its number is another one, and that is no change. An instance with other types is another function: `first[Int]` is removed, and `first[String]` is added.

### Read the answer

`functions` has the functions with a difference or another name, the worst first. `summary` counts all functions.

| `verdict` | Meaning |
|---|---|
| `worse` | The function can do something that it did not do before, does it at one more place, or nobody knows the answer any more. |
| `review` | The reports cannot say it: the match is not sure, or one more part of the code is not known. |
| `better` | It does less. |
| `added`, `removed` | Only one report has the function. `answers` has its costs. This alone is neither better nor worse, but the functions that call it have its costs. |
| `equal` | Only the name is another one. |

`changes` has the most important one first, so the first one is the reason. `begins_in` is the function whose code explains it: the function itself, or one that it calls. The callers of a changed function come after it.

| `kind` | Meaning |
|---|---|
| `share_added` | A value gets a second owner: `kept_by`, the later read in `later_use`, and `in_loop`. With `old`, the same second owner was there before, and a loop makes it on every turn now. |
| `share_removed`, `share_left_loop` | The second owner is gone, or no turn of a loop makes one any more. |
| `parameter_mode_changed` | The function takes a parameter now and borrowed it before, or the other way round. |
| `operation_added`, `operation_removed` | The answer for a whole call: `old` and `new` are `absent`, `possible` or `unknown`. |
| `answer_lost`, `answer_gained` | An answer was `absent` and is `unknown` now, or the other way round. `reasons` says which code the compiler does not know. |
| `reason_added` | There is one more reason, and the answers were not known before either. |
| `place_added`, `place_removed`, `place_changed` | A place in the function itself does more or less than before: a copy, new memory, a count of owners or work for another thread. |
| `share_count_changed` | Only in the short form: the number of places with a second owner. |

- `operations` has what is new or gone. `free`, `check_unique` and `bookkeeping` alone are never a change: they come with the others.
- `way` has the calls to the place, in the report that has it.
- `in` is there when the place is in a function that only one report has. So it is no change to move code into a new function, and new costs in the new function count for its caller.
- `old` and `new` have the forms of the ownership report. `new.in_loop` is `true` for each new second owner in a loop.

```json
{
  "kind": "share_added",
  "verdict": "worse",
  "new": {
    "value": "'now'",
    "type": "Vec[Int]",
    "kept_by": { "kind": "call", "name": "raise" },
    "reason": "read_again",
    "in_loop": true,
    "at": { "line": 19, "column": 26 },
    "later_use": { "line": 20, "column": 16 },
    "site": "call:raise#1",
    "hints": ["move_later_use", "build_new"]
  },
  "way": {
    "steps": [
      {
        "function": "shop.main::total",
        "site": "call:raise#1",
        "at": { "file": "src/main.aic", "line": 19, "column": 26 },
        "in_loop": true
      }
    ]
  }
}
```

`same_source` is `true` when all files are equal, with `std`. Then the compiler makes the difference; `before.compiler_version` and `after.compiler_version` have the two versions.

### Reports that do not fit

With `ok: false` nothing was compared. `error.code` says why, and `summary` and `functions` are `null`, so that nobody reads the answer as "no change":

| `error.code` | What to do |
|---|---|
| `unreadable`, `not_a_report` | Make the report again. The second one is also for a file that has only a part of a report. |
| `failed_check` | The program had errors, so its report has no answers. `diagnostics` in the report has them. |
| `version_not_supported` | The report has another first number in `schema_version`. |
| `model_differs` | The two compilers count the costs in different ways. Make both reports with the same compiler. |
| `target_differs`, `profile_differs`, `form_differs`, `function_differs` | Use the same options for both reports. |
| `scope_differs` | The reports have no function in common, so they are about different programs. |

### Limits

- The reports say what is possible, and not how often it happens. A place that is new in a loop of 3 turns counts as much as one in a loop of 3 million.
- Two places that replace one with the same costs together are one place more, so the function is worse. A person decides whether this matters.
- A change of the code in a function does not say anything about its callers, as long as their answers are equal.
- When the last use of a generic function is gone, nobody knows its costs any more: `answer_lost` with the reason `no_instance`.
- The short form has no places, no ways and no `begins_in`. It finds a new operation and a new number of second owners, but not one more place with the same operation.

[`examples/e7/ownership_diff_v1.aic`](../../../examples/e7/ownership_diff_v1.aic) and [`ownership_diff_v2.aic`](../../../examples/e7/ownership_diff_v2.aic) are two versions of a program with the same result, and [`ownership_diff.txt`](../../../examples/e7/ownership_diff.txt) is the comparison.
