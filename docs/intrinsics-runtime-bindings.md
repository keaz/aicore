# Intrinsic Runtime Bindings Guide

*For contributors to the compiler.*

This guide defines how to implement and verify runtime-bound standard-library APIs without placeholder behavior.

## Declaration Model

Use declaration-only intrinsics:

```liyana
intrinsic fn aic_fs_exists_intrinsic(path: String) -> Bool effects { fs };
```

Key rules:

- Intrinsics are signatures only; they never contain bodies.
- Public APIs should be thin wrappers delegating to intrinsics.
- Runtime behavior lives in codegen lowering + runtime symbols, not in `std/*.liy` intrinsic bodies.

## Runtime Linkage Expectations

Every `intrinsic fn` in `std` has exactly one backend lowering, of one of two kinds:

- **Runtime binding**: the call becomes one call to a C runtime symbol. The declaration must match an entry in `INTRINSIC_BINDING_EXPECTATIONS` (`src/codegen/mod.rs`): the runtime symbol mapping exists and is non-empty, and the declared signature matches the expected lowering signature.
- **Builtin lowering**: the code generator lowers the call by name with dedicated code (element sizes, struct layouts, handles), for example `aic_vec_push_intrinsic[T]`. The name must be listed in `BUILTIN_INTRINSIC_LOWERINGS` (`src/codegen/mod.rs`); a codegen unit test checks that the generator dispatches every listed name. Builtin intrinsics may be generic.

No std function that the backend lowers has a Liyana body: a declaration with a missing lowering, or with a signature its runtime binding does not expect, fails `liyana check` with `E1315` instead of running a placeholder body, and `liyana verify-intrinsics` reports it as `VI1002`/`VI1003`.

## Clauses about C code

In `std`, an intrinsic can have `ensures` clauses about its result:

```liyana fragment
intrinsic fn aic_vec_push_intrinsic[T](v: Vec[T], value: T) -> Vec[T]
    ensures vec_len(result) == vec_len(v) + 1;
```

- `liyana check --show-checks` uses them for its proofs, and `liyana check --solver` for its questions about operations. A normal check does not read them, and no program checks them, so they cost nothing.
- **The compiler believes them.** So each clause must be right for all arguments, also for an index outside of the list. Read the C function before you write one.
- `tests/std_clause_tests.rs` calls each intrinsic that has a clause with many arguments. It also puts a mistake into each comparison of each clause, and fails when no call finds the mistake. A new type of a parameter needs a line in the test.
- A clause works best in one of two forms. `vec_len(result) == ..` says what a length is, and `match result { Some(_) => .., None => .. }` says when each variant comes back.
- `liyana doc` shows the clauses at the intrinsic, and at the function that only calls it.

Two intrinsics have no clause, because they define what a clause can speak about: `aic_string_len_intrinsic` is the length of a text, and `aic_char_chars_intrinsic` is the list of its characters. A text has at most as many characters as bytes, and a clause cannot say this, because `std.string` imports `std.char`. So `src/contracts/rounds/lengths.rs` knows the two functions by name, together with this fact.

## Intrinsics outside of `std`

User modules may declare intrinsics too, under the same `E1315` rules, but only std modules may call them (`E2102`). An intrinsic has no `capabilities`. In `std` the author of the function that calls it writes the clause, or leaves it out when the function works only on a value of the caller; `tests/std_capabilities.txt` has the decision for each function. Only files under a std root may declare `module std.*;` (`E1314`).

Validate with:

```bash
liyana verify-intrinsics std --json
```

The report counts `verified_bindings` (runtime bindings) and `builtin_lowerings`; for `std` their sum equals `intrinsic_declarations` and `issue_count` is 0. The command exits non-zero when any issue is found, and `make verify-intrinsics` (part of `make ci`) runs it on `std`.

The verification set covers runtime-bound IO-adjacent modules such as `std.io`, `std.fs`, `std.env`, `std.proc`, `std.net`, and `std.tls`. Modules without an intrinsic, such as `std.option`, are not a part of it.

## PROD-T1 Acceptance Coverage

`[PROD-T1]` requires real runtime behavior for networking, crypto, and concurrency intrinsics.
These acceptance checks are wired into repository tests/examples:

- `tcp_connect("127.0.0.1:...")` opens a real loopback socket:
  - `tests/execution_tests.rs::exec_net_tcp_loopback_echo`
  - `tests/execution_tests.rs::exec_prod_t1_intrinsics_runtime_smoke`
- `sha256("hello")` returns the expected digest:
  - `tests/execution_tests.rs::exec_crypto_vectors_roundtrip_and_secure_compare_paths`
  - `tests/execution_tests.rs::exec_prod_t1_intrinsics_runtime_smoke`
- `try_spawn(|| -> Int { 42 })` runs on runtime-backed task execution:
  - `tests/execution_tests.rs::exec_concurrency_spawn_join_generic_closure_capture_is_stable`
  - `tests/execution_tests.rs::exec_prod_t1_intrinsics_runtime_smoke`
- Intrinsic binding completeness over the standard library:
  - `tests/e7_cli_tests.rs::verify_intrinsics_std_runtime_bindings_emit_stable_json`
  - `liyana verify-intrinsics std --json`

## Side-Effect Boundaries

Effect authority is carried by intrinsic signatures and wrapper APIs:

- Keep effects on the intrinsic declaration aligned with runtime behavior (`fs`, `net`, `proc`, `concurrency`, etc.).
- Wrapper functions must not hide additional side effects.
- If an API composes multiple effectful operations, expose those effects explicitly on the wrapper.

## Diagnostics and Guardrails

Common diagnostics:

- `E1093`: malformed intrinsic declaration (body, `requires` clause, or missing `;`).
- `E2121`: an `ensures` clause on an intrinsic outside of `std`, or capabilities on an intrinsic.
- `E1315`: intrinsic without a backend lowering, or with a signature its runtime binding does not expect.
- `E1314`: a file outside the std roots declares `module std.*;`. A folder of a project is no std root.
- `VI1001`: unsupported intrinsic ABI metadata.
- `VI1002`: missing backend lowering.
- `VI1003`: signature mismatch against backend expectation.
- `VI1004`: missing runtime symbol metadata.

CI policy guard for AGX1 runtime-bound modules:

```bash
make intrinsic-placeholder-guard
```

This rejects source-level body implementations for `aic_conc_*_intrinsic`, `aic_net_*_intrinsic`, and `aic_proc_*_intrinsic` in `std/` policy paths.

## Executable Examples

- Positive declaration example: `examples/core/intrinsic_declaration_demo.liy`
- Negative declaration example: `examples/core/intrinsic_declaration_invalid_body.liy`
- Migration wrapper example: `examples/core/intrinsic_std_wrapper_migration.liy`
- Verification fixtures:
  - `examples/verify/intrinsics/valid_bindings.liy`
  - `examples/verify/intrinsics/invalid_bindings.liy`
- PROD-T1 runtime smoke example:
  - `examples/io/prod_t1_intrinsics_runtime_smoke.liy`

<!-- docs-test:start -->
liyana check examples/core/intrinsic_declaration_demo.liy
! liyana check examples/core/intrinsic_declaration_invalid_body.liy
liyana verify-intrinsics examples/verify/intrinsics/valid_bindings.liy --json
! liyana verify-intrinsics examples/verify/intrinsics/invalid_bindings.liy --json
liyana verify-intrinsics std --json
liyana run examples/io/prod_t1_intrinsics_runtime_smoke.liy
<!-- docs-test:end -->
