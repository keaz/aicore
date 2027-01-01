# Std API Machine-Readable Contract

This document defines the machine-readable contract for std API snapshots produced by:

```bash
cargo run --quiet --bin liyana -- std-compat
```

The command prints JSON matching `src/std_policy.rs` data structures.

## `liyana doc` outputs (human-readable + machine-readable)

`liyana doc <input> --output <dir>` emits both documentation formats from the same frontend/docgen pass:

- `<dir>/index.html`: human-readable browsable API reference.
- `<dir>/index.md`: human-readable rendered API reference.
- `<dir>/api.json`: machine-readable API index used by automation checks.

Example generation command:

```bash
liyana doc std/fs.liy --output target/docs-contract/std-fs-docs
```

## Snapshot schema

Top-level shape:

```json
{
  "schema_version": 4,
  "symbols": [
    {
      "module": "std.fs",
      "kind": "fn",
      "signature": "read_file(path: String) -> Result[String, FsError] effects { fs }"
    },
    {
      "module": "std.map",
      "kind": "fn",
      "signature": "close_map[K, V](m: Map[K, V]) -> ()",
      "modes": { "m": "takes" }
    },
    {
      "module": "std.fs",
      "kind": "struct",
      "signature": "FileHandle { handle: Int }",
      "crate_fields": ["handle"]
    }
  ]
}
```

Field contract:

- `schema_version` (`u32`): currently `6`. Version `1` has no `modes`; a baseline of this version is still accepted, and its modes count as unknown. Versions `1` and `2` have constants and type aliases as functions with internal names (`__aic_const__E`); `--check` compares them under their own names. Versions before `4` have no methods, no `visibility` and no `crate_fields`; with such a baseline the methods are additions, and the visibilities are not compared. Versions before `5` have no `changes`, and versions before `6` have no `unstable`: all their symbols count as stable.
- `symbols` (`array`): sorted and deduplicated list of exported std API symbols.
- `symbols[].module` (`string`): declared module path (for example `std.fs`).
- `symbols[].kind` (`string`): one of `fn`, `const`, `type`, `struct`, `enum`, `trait`, `impl`, `effect`. The signature of a constant is `E: Float`, and the one of a type alias `BufferCountU32 = UInt32`.
- `symbols[].signature` (`string`): normalized textual signature emitted by the snapshot renderer.
- `symbols[].modes` (`object`, optional): the mode of each parameter that can hold a value with one owner, by parameter name. In an `impl` the name is `method.parameter`.
  - `borrows`: the caller keeps the value.
  - `takes_if_result_kept`: the result contains the value, so the caller loses it when it keeps the result.
  - `takes`: the caller loses the value.
- `symbols[].visibility` (`string`, optional): `pub(crate)` when only `std` itself can use the symbol. Absent for a public symbol; an item of `std` without a modifier is public.
- `symbols[].crate_fields` (`array`, optional): the fields of a struct that are `pub(crate)`.
- `symbols[].changes` (`array`, optional): the parameters whose `Map` or `Set` changes for the caller, although the call does not lend them with `&mut`.
- `symbols[].unstable` (`bool`, optional): `true` for a part with [`#[unstable]`](../compatibility-migration-policy.md#unstable-parts-of-std). `--check` accepts each change of it, and refuses the mark on a symbol that the baseline has as stable.

A method of a trait, or of an `impl` without a trait, is a symbol of the kind `fn` with a name such as `Dir::read_text`.

## Determinism guarantees

Snapshot generation is deterministic for a given std tree:

- `.liy` files under `std/` are collected recursively and sorted by path.
- symbols are rendered from parsed AST items.
- rendered symbol list is globally sorted and deduplicated.

This enables stable CI comparisons and reproducible baseline updates.

## Compatibility semantics

`liyana std-compat --check --baseline <path>` compares:

- `baseline.symbols - current.symbols` => breaking changes
- `current.symbols - baseline.symbols` => additive changes
- the modes of symbols that are in both => breaking when a caller can lose a value that it kept before (`borrows` < `takes_if_result_kept` < `takes`), compatible in the other direction; not compared when one of the two has schema version `1`
- the visibility of symbols and fields that are in both => breaking when one becomes `pub(crate)`, compatible when it becomes public; not compared when one of the two is older than schema version `4`

Behavior:

- if breaking set is non-empty, or a change of a mode or a visibility is breaking, command exits with diagnostic error and reports `E6002`.
- otherwise, check passes and reports additive count.

## Consumer contract for automation

Recommended CI assertions:

1. baseline JSON parses into `StdApiSnapshot` shape.
2. `schema_version == 4`.
3. symbol tuples `(module, kind, signature)` are unique.
4. compatibility check reports no breaking symbols.

Example CI command:

```bash
cargo run --quiet --bin liyana -- std-compat --check --baseline docs/std-api-baseline.json
```

## Updating the baseline intentionally

When making intentional std API additions or planned compatibility changes:

1. update std declarations,
2. regenerate baseline JSON,
3. update docs and migration notes,
4. rerun compatibility check to ensure resulting baseline is internally consistent.

The modes come from the function bodies, so every `std` file has to compile when a snapshot is made.

## Notes on errors and examples

The JSON snapshot itself records signatures, not runtime behavior. Human-facing docs should pair each symbol with:

- effect requirements,
- error enum semantics for `Result` APIs,
- concise compile-intent examples aligned with Liyana syntax.
