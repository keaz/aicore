# Migration v1 to v2 Demo

This directory contains intentionally legacy inputs used by `liyana migrate`.

## Contents

- `src/main.aic`: uses deprecated `std.time.now()` and legacy `null`, and has the old ending.
- `legacy_ir.json`: legacy IR JSON without `schema_version`.

## Dry-run report

```bash
liyana migrate examples/ops/migration_v1_to_v2 --dry-run --json
```

## Apply migration and write report

```bash
liyana migrate examples/ops/migration_v1_to_v2 --report target/ops/migration-report.json
```

The source is `src/main.liy` after this. `git checkout examples/ops/migration_v1_to_v2` brings the old one back, and `git clean` removes the new one.

## Verify migrated source

```bash
liyana check examples/ops/migration_v1_to_v2/src/main.liy
```
