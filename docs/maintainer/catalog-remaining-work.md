# Diagnostic Catalog: Remaining Work

*For the maintainer of AICore.*

Hand-off notes from the catalog rewrite (`Give every diagnostic code a verified trigger and fix in
the catalog`). Read [`catalog.md`](../errors/catalog.md) and the "Diagnostic catalog contract" section of
[`implementation/tools.md`](implementation/tools.md#diagnostic-catalog-contract) first. Each item below is
independent; pick one, follow `AGENTS.md`, and remove the item from this file when it is done.

Run the catalog test after any compiler change:

```bash
cargo test --locked --test diagnostic_catalog_tests
```

## State at hand-off

- Done: one row per registered code (332 after Wave 1 item 1.1 of the execution plan), with a Mode
  column: 253 `check`, 3 `warn-unused`, 1 `build`, 1 `cli`, 19 `package`, 14 `selfhost`, 37 `internal`,
  3 `reserved`, 1 `retired`. Every runnable trigger reports its code and every fix is error-free
  (verified by `tests/diagnostic_catalog_tests.rs`, registered in `make test-unit`).
- Verification: the catalog test and the full `make ci` passed after the Wave 0 integration
  (all roadmap work up to #463 and #469 merged on `main`).
- Since #672 there is no mode `selfhost`: its codes are `retired`, except `E1060` and `E1071`
  (`internal`) and `E5200` (`cli`, from `liyanac`).

## 1. Check/build parity gaps (done)

Closed by #445: the ten former gaps are `internal` rows that name the checker code reporting them
first (`E1222`, `E1257`, `E1314` to `E1319`). Section numbers below are kept stable because the
execution plan cites them.

## 2. Generic mangling collision (done)

Closed by #499: instantiation mangling (`src/mangle.rs`) is injective and shared by the checker and
code generation; `E1255` is an `internal` backstop.

## 3. Codes of the first compiler in AICore (done)

That compiler used some codes with other meanings, and the catalog had a table for them (#467).
#672 removed the compiler and the table.

## 4. Package rows without a covering test (done)

Settled in Wave 2, item 2.5 (#467): `tests/e7_cli_tests.rs` has one `package_diagnostic_e21xx_*`
test per code (`E2101`, `E2106`, `E2108`, `E2110`, `E2111`, `E2113`, `E2115`, `E2125`), each checking
the code in the `--json` output and that the documented fix clears it; the rows cite them. Found on
the way and fixed in the rows: `E2101` needs the imported file at `src/app/util.liy`, not
`src/util.liy`; duplicate workspace member paths are merged, not reported; an empty spec list reaches
`E2110` only through the library (the CLI requires a spec). `liyana lock` now reports `E2125` as a
diagnostic with exit 1 instead of an internal error (exit 3). Not tested: the `E2111` read and write
failures while rewriting `[dependencies]`, which need a file-permission failure.

## 5. Unverified non-snippet claims (done)

Settled in Wave 2, item 2.5 (#467). The claims about the first compiler in AICore went away with it
(#672). One claim is left:

- `E5034`: probed; a `&mut self` method used as a value reports `E1303` first.

## 6. `liyana explain` text is still range-generic (done)

Settled in Wave 2, item 2.5 (#467): `liyana explain` builds each entry from the code's catalog row
(cause, wrong and right example or how the code is produced, fix strategy); see
"Explain command" in [`implementation/tools.md`](implementation/tools.md#explain-command-e7-t3).

## 7. Smaller compiler findings (done)

Settled in Wave 2, item 2.2 (#466):

- An unknown trait in a `dyn` type reports `E1228` with a "did you mean" hint instead of `E1212`.
- `dyn` object-safety violations have their own code, `E1370`, instead of `E1214`.
- `E1209`: the "callee path cannot be empty" branch stays as an internal backstop; `x(2)` on a
  non-function local reports `E1218` with "it is a local binding of type 'Int', not a function".
- `E1054`: the dead `expect ';'` branch after a marker trait's `;` was removed.
- `E1092` is reported once: a file with syntax errors no longer runs the type checker, so the
  parser's `E1092` is not repeated by `src/typecheck.rs` (or followed by `E1213`).
- `E1253` stays as documented: lowercase `null` is the keyword `KwNull`, reported by the parser
  as `E1051`; other casings are identifiers and report `E1253`.
