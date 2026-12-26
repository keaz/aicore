# Compatibility and Migration Policy

This policy defines what AICore treats as compatibility guarantees and how migrations are handled.

## Stability Domains

1. CLI contract (`aic contract --json`)
2. Canonical IR schema version (`schema_version`)
3. Diagnostic code namespace and semantics
4. Standard library API baseline (`docs/std-api-baseline.json`)
5. Release metadata formats (repro manifest, SBOM, provenance)
6. Support policy ([lts-policy.md](release/lts-policy.md), `docs/release/compatibility-matrix.json`)

## Compatibility Rules

### CLI

- Command removals/renames are breaking.
- Flag behavior changes are breaking if existing automation can change outcome.
- Breaking CLI changes require:
  - contract version bump
  - migration notes
  - compatibility tests updated

### IR

- `schema_version` increments on incompatible structural changes.
- `aic ir-migrate` must support migrating from previous public schema.
- `aic migrate` must provide deterministic dry-run/apply reports for known source + IR breakages.

### Diagnostics

- Diagnostic codes are stable machine identifiers.
- Existing codes cannot be repurposed.
- New codes must be registered in `diagnostic registry` and documented.

### Std API

- Removals and signature changes are breaking.
- Deprecate first; remove only in a planned window.
- `aic std-compat --check --baseline docs/std-api-baseline.json` is required in CI.

#### Unstable parts of `std`

A new part of `std` can have the mark `#[unstable]`. The guarantees of this document do not cover it: it can change or go away in each version, and nothing has to be deprecated first.

- The mark comes before a function, a method, a struct, an enum, a trait, a type or a constant of `std`. A method of an unstable type or trait is unstable too.
- `aic doc` and the editor show the mark.
- `docs/std-api-baseline.json` has `"unstable": true` for such a part. `aic std-compat --check` accepts each change of it.
- A part that loses the mark is stable from then on. A stable part cannot get the mark: this is a breaking change.
- No other package can use the mark. A package says with its version what can change.

## Migration Workflow

1. Propose breaking change with migration impact section.
2. Add/adjust migration tooling (`aic migrate`, `aic ir-migrate`, std compatibility checks, docs).
3. Add tests for old-to-new behavior.
4. Update docs and examples, and add a line to the section "Changes that break older programs" in [CHANGELOG.md](../CHANGELOG.md).
5. Pass `python3 scripts/release/release_ops.py policy` in CI.

## Policy Validation

Run:

```bash
python3 scripts/release/release_ops.py policy
aic migrate examples/ops/migration_v1_to_v2 --dry-run --json
```

The first command checks that the required documents and workflows are there, and that they agree about the supported versions.
