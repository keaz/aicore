# Implementation Notes: Code Generator

*For the maintainer of Liyana.*

LLVM IR, layouts, artifacts and debug builds. The [index](../ai-agent-implementation.md) has the other parts.

## E5 Summary (LLVM Backend + Runtime ABI)

### Toolchain contract

In `src/codegen/`:

- `probe_toolchain()` inspects `clang --version`
- `MIN_SUPPORTED_LLVM_MAJOR = 14`
- optional pin `LIYANA_LLVM_PIN_MAJOR`
- deterministic actionable errors for missing/unsupported/mismatched toolchains

### ADT lowering and generics

- Struct: LLVM aggregate in field order
- Enum: `{ i32 tag, payload-slots... }`
- Built-in enum templates: `Option[T]`, `Result[T, E]`
- The generator indexes declarations and impl methods by the resolved symbol in the current typed program. It looks up an instance by that symbol and the concrete type arguments in declaration order. Spaces follow the same rule as in `mangle::component`. The index stays local to that program and its code generation options.
- Resolved hits use the instance directly. The name index shares its immutable instance records and keeps the mangled names in sorted order for emission. A call without a symbol still checks the possible definitions. Register an on-demand instance before generating its body so recursive calls find it.

### Runtime ABI and debug mapping

- `String` lowered as `{ i8*, i64, i64 }` (ptr-len-cap); its data is a counted block (see [Heap Memory](runtime.md#heap-memory-mem-t2-470))
- runtime panic ABI: `aic_rt_panic(ptr, len, cap, line, column, file)`
- an argument that a function of `std` cannot use is a `requires` clause of the function in `std/*.liy`, and not a check in C: so `liyana check` finds the call (`E4006`), and the check runs once. `tests/std_argument_tests.rs` needs a wrong call for each clause. A call of a function with a contract always goes to its body and never straight to the intrinsic (`Generator::call_must_reach_function`)
- string runtime intrinsics surface deterministic panic payloads for texts that are too large and for memory that is not there:
  - `AIC_RT_STRING_ERROR|api=<name>|code=<CODE>|detail=<detail>`
  - valid empty-string results are preserved and are no longer used as failure sentinels
- `liyana build --debug-info` emits debug metadata and source-mapped panic locations (`src/codegen/debug_info.rs`)
  - The generator writes comment lines with places (`Generator::note_place`, `FnCtx::set_place`): for each expression, statement and end of a block. `DebugInfo::attach` runs in `finish()`, removes them, and puts `!dbg` on each instruction. New code that pushes instructions to `fctx.lines` needs nothing for it.
  - LLVM drops the debug information of the whole module, with only a warning that `liyana build` does not show, when a call in a function with a `!DISubprogram` has no `!dbg`. A pass that adds calls after `finish()` has to give them one, as `unwind::push_cleanup` does.
  - The file of a function comes from `Resolution::module_files`. The spans of a function are offsets in the file of its module.
  - So a diagnostic of code generation needs the file of the function too. `Generator::with_file_of` sets `Generator::file` for the time that a function is generated. Generic instances are generated inside of the function that calls them, which can be in another file.
  - On macOS the build gives the program a UUID of its content after the link. `set_uuid_of_debug_symbols` writes the same one into the `.dSYM`.
  - Variables: `Generator::note_variable` writes a comment line after a name has its value, and `DebugInfo::attach` makes the call of `llvm.dbg.declare` from it. Code that gives a new kind of name a place needs this call. Only `--debug-info` sets `CodegenOptions::debug_variables`; the reports of costs and `--count-memory` use the lines alone.
  - `src/codegen/debug_types.rs` has the layout of each type as numbers. A change of `llvm_type` for a struct, `String` or `Vec` needs one there; the places in an enum come from `enum_layout.rs`. The test `debug_information_has_the_layout_of_clang` compares both. 128-bit integers have two layouts on x86-64, the second for clang before LLVM 18. WebAssembly has the second one before LLVM 20.
  - `debug_types::data_layout` writes a `target datalayout` in front of each module for `clang`. LLVM gives a place on the stack its alignment when it reads the module, and `clang` sets the layout of the target only after that. Without the line, a place for a 128-bit integer got an alignment of 8, and the optimizer used instructions for a multiple of 16. macOS and arm64 did not show it, x86-64 Linux stopped the program. `clang` replaces the line, so it only has what decides an alignment. The line comes from a table and not from a question to `clang`, which would cost each build the start of a program. `ClangInput::new` adds it for every way to `clang` and for `--emit-llvm`. Tests: `a_place_on_the_stack_has_the_alignment_of_the_target` compares the table with `clang` for each target, and `exec_wide_integers_in_a_syntax_tree_have_their_alignment` stops on x86-64 Linux without the line.
  - Debug records place each field in both layouts in LLVM order. The member consumes its offset immediately. Only the final size and alignment for each target stay with the concrete type node in the module. This includes the hidden drop flag and padding. Enums map their physical fields to the tag and payloads once per layout. The plain build makes no debug layout tables.
  - A debugger must never show a wrong value: `debug_info::without_partial_values` removes the places that the optimizer can make wrong.
  - `src/codegen/debug_printers.py` is one script for lldb and gdb. `debug_printers.rs` puts it into the `.dSYM` or into the section `.debug_gdb_scripts`. It knows a `String`, a `Vec` and an enum by the names of their members, so a new name in `debug_types.rs` needs one there.
  - `src/codegen/runtime/trace_lines.c` reads the lines for a stack trace (DWARF 5, Mach-O and ELF). It is code only with `AIC_RT_TRACE_LINES`. Everything that it reads can be wrong, so each read goes through `aic_rt_trace_number` and its kind. The hash of a path is the same as in `panic_place.rs`.
  - Tests: `tests/debug_info_tests.rs` reads the line table of a finished program. `tests/trace_lines_tests.rs` has the trace, also with cut and changed files. `tests/debugger_tests.rs` starts lldb or gdb, and `make debugger-check` runs it.
- `liyana build --opt-level <LEVEL>` accepts `0..3` (`O0..O3`)
- `liyana build --release` defaults optimization to `O2` unless overridden with `--opt-level`/`-O`
- `liyana run` and `liyana test` have the same two options (`LevelArgs` in `src/main.rs`, #543)
  - `OptimizationLevel::Debug` is the default: nobody chose a level. `compile_with_clang_artifact_with_options_and_runtime` replaces it by `-O0` or `-O1` before `clang` starts, and is the only place that does. The size counts after all passes on the text, with the limit of `parts::is_large`. `of_observed_program` gives `-O0` for a debugger and for builds with a check.
  - `reach::push_with_linkage` writes the line `; of the source` before each function that is no helper. `reach::keep_calls` looks for this line and gives the function `noinline` and `"disable-tail-calls"="true"`. So a new helper needs the linkage `internal` in the generator, and a function of the source must not have it.
  - `RunSettings::opt_level` gives the level to each test program, and `HarnessReport::opt_level` names it. The replay file has it too, and it is part of the id of the replay.
  - `tests/execution_tests.rs` compiles its programs at the level in `LIYANA_EXEC_TEST_OPT_LEVEL`, and without it at the level of a debug build. `make test-exec-levels` runs them at `-O0` and `-O1`. A new helper there has to use its `compile_with_clang`.
- `liyana run --propagate-exit-code` (#538): `run_program` in `src/main.rs` says whether the program ran (`RunEnd`), and `exit_code_of_run` makes the exit code of it. Each new way to fail before the program starts is a `RunEnd::NotStarted` or an `Err`, so that the line on the standard error tells it apart.
- Wave 5C net endpoint/port ABI guarantee:
  - runtime net intrinsics remain `addr: String`-based at the boundary
  - typed endpoint/port wrappers are additive source-level helpers
  - wrapper coercions (`Int`/`UInt16`, `String`/endpoint) are deterministic checked conversions and map invalid values to typed errors without changing runtime ABI layout

### Artifact modes

- `liyana build --artifact exe|obj|lib`
- `FrontendOutput::lowered_for` decides which functions C code can call: the `pub` functions of the entry package in a library, and in an executable those that the C code of its `[native]` table names (`CCode` in `src/codegen/c_callers.rs`). The linker for macOS does not see the calls of a shared library, so `flags_for_shared_libraries` tells it. They keep their plain name (`exported_names` in `src/codegen/generator_functions.rs`).

### Only the code that a program needs (`[SPEED-T1]`)

- `Generator::define_reached` (`src/codegen/generator_functions.rs`) keeps a list of the functions that the program can have. It writes a function when the text so far has its name behind an `@`. New code that puts a pointer to a function into a value or a global needs nothing for it. The comment lines of `unwind` write the `@` too.
- Look a function up by its symbol, and never expect that another function was generated before: the order follows the uses.
- `reach::push_with_linkage` gives the linkage `internal` in `finish()`. Passes before it see `define` without a linkage, and passes on the finished text see both forms.
- `reach::only_reached` runs last, before clang. It leaves out routines for memory that turned out to have no use.
- `CodegenOptions::functions` is `FunctionSet::All` for `liyana build --all-functions`, the tests that compare `liyana check` with `liyana build`, and the unit tests that read the text of a function. Then each function is visible, as if C code could call it. The option is part of the compiler and not of a package, because only the code generator can report its own errors.
- The compiler passes `-dead_strip` or `--gc-sections` to the linker (`CompileOptions::dead_code_flag`). A function of the C runtime that only the linker would keep, such as one for `dlsym`, needs `__attribute__((used, retain))`. There is none today.
- On Linux clang puts constants that end with a zero byte into one section, also with `-fdata-sections`, and GNU `ld` keeps or drops it as a whole. So give a table of characters in the C runtime its length without the zero byte: `static const char digits[64] = "..."`. Lengths of 4, 8, 16 and 32 bytes share a section too. The texts of messages have no such way, and about 5 KB of them are in each program.
- Tests: `tests/dead_code_tests.rs`

### WebAssembly target (`[INTEROP-T2]`)

- CLI target: `liyana build --target wasm32 <input.liy>`
- clang triple: `wasm32-unknown-unknown`
- output naming: default executable artifact uses `.wasm` extension
- current wasm constraints:
  - wasm target supports `--artifact exe` only
  - workspace builds with `--target wasm32` are rejected
  - `--static-link` is rejected for wasm target
- backend/linker behavior:
  - no runtime C shim or libc requirement (`-nostdlib`)
  - runtime/IO calls are left unresolved intentionally and bound as host imports (`--allow-undefined`)
  - exported functions include `main` and `aic_main`
  - the table of functions is exported as `__indirect_function_table`: some runtime calls get a function of the program (the release of a box, a vector or a map, `panic.catch`), and the host needs the table to call it
  - wasm entry wrapper removes argv/env initialization bridge so pure programs do not force `aic_rt_env_set_args` imports
- validation references:
  - `tests/e7_build_hermetic_tests.rs`
  - `examples/interop/wasm_hello_world.liy`
  - `scripts/ci/examples.sh` (node/wasmtime validation when available, byte/import fallback otherwise)

## Intrinsic declarations (AGX1-T1)

`src/lexer.rs`, `src/parser.rs`, `src/ir.rs`, `src/formatter.rs`, and `src/typecheck.rs` model intrinsic runtime bindings directly.

- Surface syntax: `intrinsic fn ... -> ... effects { ... };`
- Intrinsic declarations are signature-only; the parser rejects bodies and `requires` clauses with `E1093`. In `std` they can have `ensures` clauses ([rules](../../intrinsics-runtime-bindings.md#clauses-about-c-code)); elsewhere these are `E2121`.
- Canonical IR/JSON carries explicit metadata: `is_intrinsic` and `intrinsic_abi`.

Example source (standard-library code: user programs cannot call `aic_*` intrinsic symbols, rule `E2102`):

```liyana fragment
intrinsic fn aic_fs_exists_intrinsic(path: String) -> Bool effects { fs };

fn exists(path: String) -> Bool effects { fs } capabilities { fs } {
    aic_fs_exists_intrinsic(path)
}
```

Canonical IR/JSON excerpt:

```json
{
  "name": "aic_fs_exists_intrinsic",
  "is_intrinsic": true,
  "intrinsic_abi": "runtime"
}
```

Additional implementation guidance, troubleshooting, and runnable examples:

- `docs/intrinsics-runtime-bindings.md`
- `examples/core/intrinsic_declaration_demo.liy`
- `examples/core/intrinsic_declaration_invalid_body.liy`

## Intrinsic binding verifier (AGX1-T3)

`liyana verify-intrinsics [INPUT] --json` validates intrinsic declarations against backend lowering expectations before release.

- verifies runtime ABI metadata (`intrinsic_abi = runtime`)
- verifies every intrinsic has a known backend lowering: a runtime binding (`INTRINSIC_BINDING_EXPECTATIONS`) or a builtin lowering by name (`BUILTIN_INTRINSIC_LOWERINGS`)
- verifies runtime-binding declaration signatures against accepted backend shapes and runtime symbol mapping
- for `std`, every backend-lowered function is a signature-only `intrinsic fn` (no placeholder bodies); a missing lowering fails compilation with `E5020`

Deterministic JSON fields:

- `schema_version`, `input`, `files_scanned`, `intrinsic_declarations`, `verified_bindings`, `builtin_lowerings`, `issue_count`, `ok`
- `issues[]` with stable kinds: `parse_diagnostic`, `unsupported_abi`, `missing_lowering`, `signature_mismatch`, `missing_runtime_symbol`

Examples:

```bash
liyana verify-intrinsics std --json
liyana verify-intrinsics examples/verify/intrinsics/invalid_bindings.liy --json
make intrinsic-placeholder-guard
```

`make intrinsic-placeholder-guard` enforces that AGX1 runtime-bound std intrinsics remain declaration-only in policy modules (`std/concurrent.liy`, `std/net.liy`, `std/proc.liy`).

## Debug Builds on Apple arm64 (TRAIT-T5, #481)

clang gets `-fno-global-isel` at `-O0` (`CompileOptions::optimization_flags` in `src/codegen/mod.rs`). Without it, clang selects instructions with GlobalISel and falls back to another selector for a function that GlobalISel cannot handle, such as one with an `Int128` product. The two pass a `Bool` in a struct on the stack in different sizes, so a call between them gave the callee wrong values. The flag costs about 0.14 s for each debug build. `--release` builds were never affected.

A store of a whole argument is split into its fields when the argument is an aggregate with a field of less than 4 bytes (`src/codegen/generator_arguments.rs`, a pass over the finished functions). LLVM can use the place of an argument on the stack as the slot of the function, without a copy. It compares only the size of the slot with that of the first field on the stack. On Apple arm64 at `-O0`, `{ i1, i1, i1, i1 }` and the place of one `i1` have 4 bytes both, but the fields are 4 bytes apart there. So the function read `true false false false` for four times `true`. Results have no such problem. The test is `exec_small_fields_of_an_argument_on_the_stack_keep_their_values`.

Verification: `exec_bool_fields_on_the_stack_keep_their_place` in `tests/execution_tests.rs`.

## Connectivity Primitive: Bitwise Operators (CONN-T1)

- Language surface:
  - Binary: `&`, `|`, `^`, `<<`, `>>`, `>>>`
  - Unary: `~`
  - Compound assignment: `&=`, `|=`, `^=`, `<<=`, `>>=`, `>>>=` (arithmetic `+=` and friends: see [Compound Assignment](syntax.md#compound-assignment-syntax-t2-449))
  - Hex literals: `0x...` (`Int`)
- Type rules:
  - All bitwise/shift operators require `Int` operands and produce `Int`.
  - `>>` is arithmetic right shift; `>>>` is logical right shift.
  - Bool misuse diagnostics suggest `&&` / `||`.
- Implementation files:
  - `src/lexer.rs`
  - `src/parser.rs`
  - `src/typecheck.rs`
  - `src/codegen/`
- Verification:
  - `src/lexer.rs` parser/lexer unit tests include hex + bitwise token coverage.
  - `src/parser.rs` tests cover precedence and compound assignment desugaring.
  - `src/typecheck.rs` tests cover accepted `Int` paths and rejected `Bool` misuse.
  - `tests/execution_tests.rs` includes runtime validation of all operators.
- Example:
  - `examples/data/bitwise_protocol.liy`
