# Tests Index

This directory groups the repository's executable checks by stable category rather than by count.

## Test families

- `unit_tests.rs` - parser, type checker, stdlib helpers, and low-level compiler behavior
- `golden_tests.rs` - formatting and snapshot stability
- `diagnostic_catalog_tests.rs` - every `docs/errors/catalog.md` trigger reports its code and every fix is clean
- `execution_tests.rs` - runtime and backend execution coverage
- `runtime_functions_tests.rs` - functions of the C runtime against the ones that they replaced, with random input (`tests/runtime/`)
- `e7_cli_tests.rs` and `suggest_contracts_cli_tests.rs` - CLI contract and workflow coverage
- `lsp_smoke_tests.rs` - LSP request/response smoke coverage
- `e8_*` - verification, fuzz, and performance gates
- `selfhost_parity_tests.rs` - self-hosting parity harness coverage
- `fuzz/` - regression corpus and fuzz seeds

## Start the compiler in a test

Write `mod support;` and `Command::new(support::aic())`. The function gives a copy of the compiler for this test program. On macOS each `cargo` command replaces `target/debug/aic`, so with `make -j ci` a test that starts that file sometimes does not find it. `repo_hygiene_tests` fails for a test file that uses the path of cargo.

## Compile a source in a test

Use the functions of `support::library`, for example `support::library::driver::run_frontend`, and not those of `aicore`. Each source that a test compiles is an input of the comparison of two compilers. After a new or changed source, run `make port-corpus TEST=<file without .rs>` (`TEST=lib` for the unit tests in `src/`) and commit `tests/port/`. Without that, `make ci` fails. [The plan of the port](../docs/selfhost/port-plan.md#the-corpus) explains it.

## Run the right slice

- `cargo test --locked --test unit_tests`
- `cargo test --locked --test golden_tests`
- `cargo test --locked --test diagnostic_catalog_tests`
- `cargo test --locked --test execution_tests` (same as `make test-exec`; runs in parallel, no `RUST_MIN_STACK` needed)
- `cargo test --locked --test e7_cli_tests`
- `cargo test --locked --test lsp_smoke_tests`
- `cargo test --locked --test selfhost_parity_tests`
- `cargo test --locked --test e8_conformance_tests`
- `make test-e7`
- `make test-e8`
- `make selfhost-parity`
- `make ci` for the full local gate

## Related docs

- Verification runbooks: [../docs/verification-quality/README.md](../docs/verification-quality/README.md)
