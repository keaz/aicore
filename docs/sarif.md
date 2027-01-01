# Diagnostics SARIF Export (E7)

*For users of Liyana.*

Liyana can export diagnostics as SARIF for code scanning workflows.

## Commands

```bash
liyana check <input> --sarif > diagnostics.sarif
liyana diag <input> --sarif > diagnostics.sarif
```

## Output guarantees

- SARIF version: `2.1.0`
- Rule IDs: compiler diagnostic code (`E####`)
- Result level: mapped from Liyana severity (`error`, `warning`, `note`)
- Location: file + range derived from diagnostic span offsets

## CI usage

GitHub Actions example:

```bash
cargo run --quiet --bin liyana -- check examples/e7/diag_errors.liy --sarif > diagnostics.sarif
```

Upload `diagnostics.sarif` using standard SARIF upload actions.
