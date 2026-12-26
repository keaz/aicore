# Std API Documentation

This page defines how AICore standard-library API documentation is generated and maintained.

## Source of truth

- `std/*.aic` (including `std/bytes.aic`): canonical API declarations.
- `src/std_policy.rs`: snapshot collector and compatibility comparator.
- `docs/std-api-baseline.json`: machine-readable baseline consumed by `aic std-compat`.

## Generation workflow

1. Update std modules under `std/`.
2. Regenerate snapshot:

```bash
AIC_STD_ROOT=$PWD/std cargo run --quiet --bin aic -- std-compat > docs/std-api-baseline.json
```

3. Validate compatibility against baseline:

```bash
AIC_STD_ROOT=$PWD/std cargo run --quiet --bin aic -- std-compat --check --baseline docs/std-api-baseline.json
```

4. If `--check` reports `E6002`, either:
- restore backward compatibility, or
- explicitly document a migration and intentionally update baseline in the same change.

The check treats removed/changed symbols as breaking and additive symbols as compatible. A function that takes a parameter it only borrowed before is breaking too: restore the borrow, or add a new function.

`aic std-compat` reads the std that programs use: `AIC_STD_ROOT`, else the shared one of an installed compiler (`$AIC_HOME/toolchains/<version>/std`), or the `std/` of the source folder for a compiler that runs from its build folder (`cargo run`). Point `AIC_STD_ROOT` at the `std/` of the repository that you check when the compiler comes from another folder, as `make docs-check` does.

## Std doc gate

`make std-doc-check` enforces `///` documentation in `std/*.aic` for:

- module headers (`module ...;`)
- `struct`, `enum`, and `trait` declarations
- enum variants
- `fn` and `intrinsic fn` declarations (including methods inside `impl`)

It also refuses placeholder text, which an old version of the gate wrote for a declaration without a comment, such as "`x` in `std.y`." or "Returns module-defined error variants when the operation fails."

`scripts/ci/std_doc_placeholders.json` has the number of such lines for each module that is not finished. The number must be exact, so it can only get smaller. After you replace placeholder text, write the new numbers:

```bash
python3 scripts/ci/std_doc_coverage.py --update
```

The command refuses a larger number. A module that is not in the file, and each new module, must have no placeholder text.

## Comments in std

- The first sentences say what the result is. Then name the edge cases that a caller can meet: an empty value, an index out of range, a missing file, a number that does not fit, and which error or value comes then.
- `## Example` has statements that check the result with `assert_eq` or `assert`. When a function needs something from outside, such as a server with a certificate, a `fn` that uses it is enough: the test compiles it. Leave out the import of the module itself, of `std.io` and of `std.testing`, and begin with each other import. A `fn`, `struct`, `enum`, `trait` or `impl` in it stands outside of the statements, as in a program.
- Do not repeat what the signature shows, such as the effects.
- An `intrinsic fn` needs one line, for example "The runtime part of `abs`."

`tests/std_doc_examples_tests.rs` runs the examples of the finished modules, and fails for a function or a method without an example. A method of a trait, a `pub(crate) fn`, an `intrinsic fn` and an `aic_*` function, which programs cannot call, need none. A module is finished when `std_doc_placeholders.json` does not name it. To finish one, replace all of its placeholder text, run `--update`, and add the module to `finished_modules!` in this test.

## `aic doc` generation contract

`aic doc <input> --output <dir>` creates `<dir>` when missing. With the default `--format all`, it emits:

- `index.html`: human-readable browsable API reference with client-side search.
- `index.md`: human-readable markdown API reference suitable for repository docs.
- `api.json`: machine-readable module/item payload (`schema_version = 1`).

Use these commands to validate module and std documentation generation behavior:

<!-- std-api:docgen:start -->
aic doc examples/e4/verified_abs.aic --output target/docs-contract/module-docs
aic doc std/fs.aic --output target/docs-contract/std-fs-docs
<!-- std-api:docgen:end -->

Each command above must produce the following files inside its output directory:

<!-- std-api:docgen-files:start -->
index.html
index.md
api.json
<!-- std-api:docgen-files:end -->

## Module coverage

Current baseline snapshot (`schema_version: 4`) covers these modules:

| Module |
|---|
| `std.buffer` |
| `std.bytes` |
| `std.char` |
| `std.concurrent` |
| `std.crypto` |
| `std.deque` |
| `std.env` |
| `std.fs` |
| `std.io` |
| `std.iterator` |
| `std.json` |
| `std.map` |
| [`std.math`](math.md) |
| `std.net` |
| `std.numeric` |
| `std.option` |
| `std.panic` |
| `std.path` |
| `std.proc` |
| `std.rand` |
| `std.regex` |
| `std.result` |
| `std.string` |
| `std.set` |
| `std.signal` |
| `std.tls` |
| `std.time` |
| `std.traits` |
| `std.vec` |

For exact symbol totals and kind distribution, query the baseline directly:

```bash
jq -r '.symbols | length' docs/std-api-baseline.json
jq -r '.symbols | group_by(.kind)[] | "\(.[0].kind): \(length)"' docs/std-api-baseline.json
```

## Signature policy

Documented signatures must match snapshot rendering rules from `src/std_policy.rs`:

- Functions: `name[generics](params) -> Ret effects { ... }`
- Constants: `NAME: Type`
- Type aliases: `Name[generics] = Type`
- Structs: `Name[generics] { field: Type, ... }`
- Enums: `Name[generics] { Variant, Variant(Type), ... }`
- Traits: `TraitName[generics];`
- Impls: `TraitName[TypeArgs];`

Rules:

- Keep parameter names and effect sets exactly as declared in std modules.
- Keep generic bounds in signatures when present.
- Do not normalize or alias module names in rendered signatures.

## Effects policy

Effects recorded in the std baseline currently include:

- `concurrency`
- `env`
- `fs`
- `io`
- `net`
- `proc`
- `rand`
- `time`

For each effectful API in docs:

- include the exact `effects { ... }` list,
- document required effect declarations at call sites,
- call out effect/capability diagnostics where relevant (`E2001-E2009`).

## Errors policy

For APIs returning `Result[T, E]`:

- document the error enum (`E`) and expected failure classes,
- separate deterministic validation failures from environment/runtime failures,
- include diagnostics users will most often see when misuse occurs (for example `E2001`, `E212x`, `E50xx`, `E6001`, `E6002`).

## Examples policy

Examples must stay concise and compile-intent aligned with AIC syntax.

Required structure for each std API page section:

1. one minimal success-path snippet,
2. one failure-path snippet (or usage note) that demonstrates error/effect constraints,
3. clear module-qualified names when ambiguity is possible.

Example style:

```aic
module demo.main;
import std.fs;

fn read_readme() -> Result[String, FsError] effects { fs } capabilities { fs } {
    fs.read_text("README.md")
}
```

Import the module, then call it by its last name segment (`fs.read_text`). The full path `std.fs.read_text` is not a valid call.

## Related docs

- `docs/std-api/option-result.md`: Option/Result combinators, `?`, and why there is no `unwrap` yet
- `docs/std-api/traits.md`: the core traits `Eq`, `Ord`, `Hash`, `Display`, `Debug` and `Clone`, and `IntoError` for `?`
- `docs/std-api/testing.md`: `std.testing` assertions and their failure report
- `docs/data-bytes.md`
- `docs/std-api/tls.md`
- `docs/std-api/machine-readable.md`
- `docs/std-compatibility.md`
- `docs/io-api-reference.md`
