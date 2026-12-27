# Compatibility and Migration Policy

*For users of AICore.*

This policy defines what AICore treats as compatibility guarantees and how migrations are handled.

## Stability Domains

1. CLI contract (`aic contract --json`)
2. Canonical IR schema version (`schema_version`)
3. Diagnostic code namespace and semantics
4. Standard library API baseline (`docs/std-api-baseline.json`)
5. Release metadata formats (repro manifest, SBOM, provenance)
6. Support policy ([lts-policy.md](release/lts-policy.md), `docs/release/compatibility-matrix.json`)

## Versions Before 1.0

- A patch version (`0.1.0` to `0.1.1`) breaks no program. The exceptions are a wrong result and a security problem.
- A minor version (`0.1` to `0.2`) can break programs. Each such change has a line in `CHANGELOG.md` (before the release, in a file in `changes/`), and an error that says what to write now. `aic migrate` has a rule for it when a program can do the change safely.
- A function of `std` that goes away gives the warning `E6001`, with its replacement, in at least one minor version before.
- The same source never gets another meaning without a message. When a meaning has to change, the old form is an error for one minor version.

A package can write [`language = 1`](package-workflow.md#the-version-of-the-language) already. The rules from version 1.0, and the reasons, are in the [decision record](adr/0005-language-versions.md).

### How the promise is tested

`scripts/release/last_release.py` compares the checkout with the newest release. Before the first release it says that there is nothing to compare.

- `last_release.py removals` (in `make docs-check`): a function that is not in `docs/std-api-baseline.json` any more was in `DEPRECATED_APIS` of the last release. Each name that went away has its help in `REMOVED_ITEMS` or `REMOVED_MODULES` (`src/std_policy.rs`) and a line in a file in `changes/`. A patch version takes nothing away.
- `last_release.py examples` (`make last-release-check`, each night and before a release): this compiler checks and builds the examples of the last release. One that fails is in `scripts/release/expected-breaks.txt`, with the codes and with its line of `changes/`.
- `last_release.py packages` (in `make packages-check`, each night and before a release): the same for the packages, with their versions from the time of the last release.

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
- Each use is the error `E6010` until the package names the part in its `aic.toml`: `unstable = ["std.concurrent.select_any"]` in `[package]`. The error has the whole line. The name of a type or a trait is enough for its methods and variants, and the name of a module for all of its parts.
- The error is for packages with [`language = 1`](package-workflow.md#the-version-of-the-language), and from version 1.0 of `aic` for all programs. Each package has its own list: a package that uses an unstable part does not need a line in the packages of its users.
- A name in the list that is no unstable part of `std` is the warning `E2137`. So you see when a part gets stable.
- `docs/std-api-baseline.json` has `"unstable": true` for such a part. `aic std-compat --check` accepts each change of it.
- A part that loses the mark is stable from then on. A stable part cannot get the mark: this is a breaking change.
- No other package can use the mark. A package says with its version what can change.

## Migration Workflow

1. Propose breaking change with migration impact section.
2. Add/adjust migration tooling (`aic migrate`, `aic ir-migrate`, std compatibility checks, docs).
3. Add tests for old-to-new behavior.
4. Update docs and examples, and add a file to [changes](../changes/README.md) with a line that says what breaks and what to do.
5. Pass `python3 scripts/release/release_ops.py policy` in CI.

## Policy Validation

Run:

```bash
python3 scripts/release/release_ops.py policy
aic migrate examples/ops/migration_v1_to_v2 --dry-run --json
```

The first command checks that the required documents and workflows are there, and that they agree about the supported versions.
