# `liyana impact` blast-radius workflow

Use `liyana impact` to inspect who depends on a function and how risky a change is.

## Run from a file path

```bash
cargo run --quiet --bin liyana -- impact normalize examples/e7/impact_demo.liy
```

## Run from a package root

```bash
cargo run --quiet --bin liyana -- impact normalize
```

## JSON fields

- `function`: analyzed function (module-qualified when unambiguous)
- `direct_callers`: functions that call `function` directly
- `transitive_callers`: indirect callers reachable through call chains
- `affected_tests`: impacted tests (`#[test]`, `#[property]`, `test_*`/`*_test` or test modules), with
  the file for a test file without a `module` line (`tests/users_test.liy::eighteen_is_adult`)
- `affected_contracts`: impacted functions with `requires`/`ensures`, and struct invariants
  (`app.shapes.Money::invariant`)
- `callers_complete`: whether the lists hold every caller
- `unknown_callers`: why callers can be missing
- `blast_radius`: `small` | `medium` | `large` | `unknown`

When `affected_tests` is empty but callers exist, treat it as an untested impact zone.

## When callers are unknown

`callers_complete` is `false`, and `blast_radius` is never `small` or `medium`, when an affected
function

- is used as a value: the place that uses it is listed, later calls of the value are not,
- is a `drop` method: it runs where a value ends,
- is public in a package without a `main` function: other packages can call it,

or when a file of the package that names an affected function has errors.

## Example package

`examples/e7/agent_commands` has two modules and a test file:

```bash
cargo run --quiet --bin liyana -- impact adult examples/e7/agent_commands
```

