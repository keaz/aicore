# Migration Tooling (`aic migrate`)

`aic migrate` provides deterministic upgrade assistance across source and IR artifacts.

## Command modes

Dry-run JSON report:

```bash
aic migrate <path> --dry-run --json
```

Apply changes and write an artifact report:

```bash
aic migrate <path> --report target/ops/migration-report.json
```

## Current automated rules

- `MIG001` (low risk): replace deprecated `std.time.now(...)` calls with `std.time.now_ms(...)`.
- `MIG002` (high risk): replace legacy `null` with `None`.
- `MIG003` (medium risk): migrate legacy IR JSON to current `schema_version`.
- `MIG004` (medium risk): show the change of a `Map` or `Set` of the caller in the signature.

### Hidden changes of a `Map` or `Set` (`MIG004`)

A function that changes a `Map` or `Set` of its caller has to say so, otherwise it is `E1378` (see [Memory](../reference/memory.md#changes-of-a-map-or-set-of-the-caller)). The rule changes older programs so that they compile and do what they did before:

- the parameter becomes a `RefMut`, or `&mut self` in a method, also in the trait and in all of its `impl` blocks
- the body reads the parameter with `*` where it needs the whole value: `map.insert(*stock, name, 1)`
- each call lends the value: `deliver(&mut shop.stock, "pear")`
- the name at the call becomes a `let mut`; a parameter of the caller becomes a `RefMut` too, or gets a `let mut stock = stock;` when the caller returns it

The rule works on whole programs: every `main.aic` of the path, and each file that belongs to none. It checks each program with its edits before it writes them. It leaves a function as it is, with a warning that names the file, the line and the reason, when

- the argument at a call has no name, as in `drain(make_stock())`, or is a name of a pattern
- the function is used as a value, or gets the parameter from a closure
- the program has other errors

Read the edits before you commit them. A change that nobody meant is then in the signature, where a review can find it: a function such as `has_stock(&mut stock, name)` should not change anything.

Closures that change what they captured are not a part of this rule. `E2016` names the parameter that has to allow the effect `change`.

## Concurrency Migration (AGX3)

For legacy `std.concurrent` int-only APIs (`channel_int`, `send_int`, `recv_int`, etc.)
and for the constructors that return a zero handle on failure (`channel`, `spawn`, `arc_new`, etc.),
use deterministic deprecation diagnostics as the migration driver:

```bash
aic check <path> --json
```

Every deprecated call emits `E6001` with a machine-readable replacement hint, which can be scripted by agents to stage incremental rewrites to generic `Sender[T]` / `Receiver[T]` APIs and to the `try_` constructors.

## Compatibility strategy

- apply source and IR migrations before release branch cut
- keep migration operations deterministic (`--dry-run --json` reports are stable)
- combine migration checks with:
  - `aic release policy --check`
  - `aic release lts --check`
- treat high-risk edits as mandatory human review items

## Report schema

Reports contain:

- `schema_version`: migration report schema version
- `files_scanned`, `files_changed`, `edits_planned`
- `high_risk_edits` summary
- per-file edits with rule id, risk level, line/column, and before/after snippets

`high_risk_edits > 0` means manual review is required before release.

## Rollback plan

1. keep pre-migration commit/tag for rollback.
2. run dry-run report and store it as release evidence.
3. if post-migration checks fail, restore baseline commit.
4. re-apply only reviewed edits manually, then re-run `make ci`.
5. attach migration report and rollback notes to incident log.

## Example workflow

```bash
aic migrate examples/ops/migration_v1_to_v2 --dry-run --json
aic migrate examples/ops/migration_v1_to_v2 --report target/ops/migration-report.json
aic check examples/ops/migration_v1_to_v2/src/main.aic
```
