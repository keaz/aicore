# Unused warnings workflow (`--warn-unused`)

Use this workflow to produce deterministic, agent-readable unused-symbol warnings and apply safe autofixes. `liyana check` always reports unused variables (`E6006`); the other warnings need `--warn-unused`.

## 1) Inspect warnings

```bash
liyana check examples/e7/unused_warnings.aic --warn-unused --json
```

Expected warning codes in output:

- `E6004` unused import
- `E6005` function, method, constant or type that no code can reach
- `E6006` unused variable (also without the flag)

A package has the warnings for all of its modules. In `examples/e7/unused_items`, all five are in the file that `main.aic` imports:

```bash
liyana check examples/e7/unused_items --warn-unused
```

## 2) Preview safe fixes

```bash
liyana diag apply-fixes examples/e7/unused_warnings.aic --warn-unused --dry-run --json
```

This emits deterministic edit plans without writing files.

## 3) Apply safe fixes

```bash
liyana diag apply-fixes examples/e7/unused_warnings.aic --warn-unused --json
```

Safe unused-symbol autofixes currently include:

- removing unused imports
- prefixing unused variables with `_`; in a pattern and in `let P { x } = ..`, `P { x }` becomes `P { x: _x }`

The file has no errors after the fixes. Remove an item that is reported with `E6005` yourself, there is no fix for it.

## Which files have warnings

- **Imports, functions, methods, constants and types:** all modules of the package. `liyana check <folder>` looks at each file under `src`, and `liyana check <file>` at the modules that the file imports, directly or through others. Modules of other packages and of `std` have no warnings.
- **Effects, capabilities and variables:** the entry file. This is the file on the command line, or the `main` file of the project in `liyana.toml`.

An item has one warning, also when several programs of the package contain it. A program with errors has no unused warnings, because an error can hide a use.

## What counts as used

- **Import.** Used when the file names something of the module (`make(1)`, `util.make(1)`, `a.util.Id`, `LIMIT`, `On`), calls a method that the module declares, or has an `impl` for one of its types or traits. An import that only some syntax needs is used too, for example `std.vec` for `[1, 2]` and `v[0]`: before the compiler reports an import, it checks that the program and the file have no errors without it.
- **Function.** Used when code that can run names it, as a call or as a value. That is the code of `main` and of functions with an attribute such as `#[test]`, and what these use. Two functions that only call each other are both unused.
- **Method.** Used like a function. The methods of an `impl` for a trait are used when the program uses the type and the trait. When a type is unused, its warning stands for its methods too.
- **Constant and type.** Used when code that can run names it. For a type this is also a signature, a field or a bound. The warning is for structs, enums, traits, aliases, newtypes and refinement types.
- **`pub`.** In a package with a `main` function, `pub` changes nothing: a `pub` item that the program cannot reach has a warning. A package without `main` is for other programs. There a `pub` item counts as used, and also a constant and an alias, which have no `pub`. A `pub(crate)` item does not.
- **Other files.** An item is also used when a file of the package that is not part of the check names it, for example a test in `tests/` or a file with an error, or a file of another package of the workspace. For these files, each equal name counts. In doubt, there is no warning.
- **A file without `liyana.toml`.** Its `pub` items, constants and aliases count as used when it has no `main` function or when another module imports it.
- **Variable.** Used when something reads it or assigns to it. A name that starts with `_`, `self`, and the parameters of a method without a body, of a method in the `impl` of a trait and of a default method have no warning. For a loop that only counts, write `for _ in 0..3`. The warning has no fix where another name breaks other code: a parameter with the label of an argument (`f(count: 1)`), and a variable in `A(n) | B(n)`.
