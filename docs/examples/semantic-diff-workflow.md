# `liyana diff --semantic` workflow

Use semantic diff to compare API-level behavior changes between two Liyana files.

## 1) Run semantic diff

```bash
liyana diff --semantic examples/e7/semantic_diff_v1.liy examples/e7/semantic_diff_v2.liy
```

Output is deterministic JSON:

- `changes[]` entries with `kind`, `module`, `function`, `breaking`. A method is a function with a name such as `Circle::area`
- for a constant, a type, a field (`Label.size`), a variant (`Corner::Round`), a trait or an `impl`, `item` instead of `function`; [the guide of the command](../agent-tooling/commands/liyana-diff.md#output-model) has the kinds and what is breaking
- for the condition of a [newtype or a refinement type](../reference/types.md), the kind `invariant_changed` with `detail.classification`, which says what the new one allows. `Port` allows less in the second version of the example, and that is breaking. `Share` allows the same values with another text, and that is not
- for the [ownership](../agent-tooling/commands/liyana-diff.md#ownership), the kinds `parameter_mode_changed` and `share_added`. In the second version of the example `size` keeps its parameter, and `sum_and_raise` copies a vector in each turn of a loop (`new.in_loop`). Both versions return the same numbers, so neither change is breaking
- for a [declared effect](../reference/effects.md#declared-effects) that other modules can name, `effect` instead of `function`; the kinds are `effect_added`, `effect_removed` (breaking, also when it becomes private) and `effect_visibility_changed` (breaking when it is no longer `pub`)
- `summary.breaking`
- `summary.non_breaking`

## 2) Gate breaking changes in CI

```bash
liyana diff --semantic examples/e7/semantic_diff_v1.liy examples/e7/semantic_diff_v2.liy --fail-on-breaking
```

If any semantic breaking change is detected, the command exits non-zero.

