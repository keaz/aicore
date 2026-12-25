# Unused warnings workflow (`--warn-unused`)

Use this workflow to produce deterministic, agent-readable unused-symbol warnings and apply safe autofixes. `aic check` always reports unused variables (`E6006`); the other warnings need `--warn-unused`.

## 1) Inspect warnings

```bash
aic check examples/e7/unused_warnings.aic --warn-unused --json
```

Expected warning codes in output:

- `E6004` unused import
- `E6005` unreachable/unused function
- `E6006` unused variable (also without the flag)

## 2) Preview safe fixes

```bash
aic diag apply-fixes examples/e7/unused_warnings.aic --warn-unused --dry-run --json
```

This emits deterministic edit plans without writing files.

## 3) Apply safe fixes

```bash
aic diag apply-fixes examples/e7/unused_warnings.aic --warn-unused --json
```

Safe unused-symbol autofixes currently include:

- removing unused imports
- prefixing unused variables with `_`; in a pattern and in `let P { x } = ..`, `P { x }` becomes `P { x: _x }`

The file has no errors after the fixes. Remove a function that is reported with `E6005` yourself, there is no fix for it.

## What counts as used

The warnings are about the entry file: the file on the command line, or the `main` file of the project in `aic.toml`. A program with errors has no unused warnings, because an error can hide a use.

- **Import.** Used when the file names something of the module (`make(1)`, `util.make(1)`, `a.util.Id`, `LIMIT`, `On`), calls a method that the module declares, or has an `impl` for one of its types or traits. An import that only some syntax needs is used too, for example `std.vec` for `[1, 2]` and `v[0]`: before the compiler reports an import, it checks that the program has no errors without it.
- **Function.** Used when code that can run names it, as a call or as a value. That is the code of `main`, of methods and of functions with an attribute such as `#[test]`, and what these use. Two functions that only call each other are both unused. In a file without `main`, or one that another module imports, `pub` functions count as used.
- **Variable.** Used when something reads it or assigns to it. A name that starts with `_`, `self`, and the parameters of a method without a body, of a method in the `impl` of a trait and of a default method have no warning. For a loop that only counts, write `for _ in 0..3`. The warning has no fix where another name breaks other code: a parameter with the label of an argument (`f(count: 1)`), and a variable in `A(n) | B(n)`.
