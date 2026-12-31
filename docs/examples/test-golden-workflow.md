# `liyana test` snapshot workflow (`golden` fixtures)

`liyana test` supports a golden-file workflow for `golden/*.liy` cases.

## Update snapshots

Write or refresh `*.liy.golden` files from current formatter output:

```bash
cargo run --quiet --bin liyana -- test examples/e7/harness --mode golden --update-golden
```

## Check snapshots

Compare current formatter output against existing `*.liy.golden` files:

```bash
cargo run --quiet --bin liyana -- test examples/e7/harness --mode golden --check-golden
```

On mismatch, the harness exits non-zero and prints a diff-like block with:

- `--- expected`
- `+++ actual`
- line hunks (`@@ line N @@`, `- ...`, `+ ...`)

## Notes

- Default `liyana test` behavior is unchanged when neither flag is provided.
- `--update-golden` and `--check-golden` are mutually exclusive.
