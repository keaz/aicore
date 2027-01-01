# LLVM Backend Overview (E5)

*For contributors to the compiler.*

This document describes the current native backend contract implemented by the Rust code generator in `src/codegen/` (runtime C in `src/codegen/runtime/`).

## Backend Flow

1. Frontend pipeline produces typed IR (`run_frontend`).
2. Contract lowering inserts runtime assertions in a copy. The frontend keeps the checked IR for analyses.
3. The code generator takes that copy (`emit_llvm_from_lowered`), expands [template literals](maintainer/implementation/syntax.md#template-literals-ergo-t2-168) in place and emits LLVM IR. Functions without templates keep their existing bodies. The borrowing APIs (`emit_llvm` and `emit_llvm_with_options`) only need a separate copy when a template changes.
4. `clang` compiles the LLVM IR and the C runtime to objects, or [the build cache](cli-contract.md#the-build-cache) has them.
5. `clang` links the objects, or `ar` makes the library.

### Looking up objects

The compiler hashes the emitted LLVM text in memory. For each set of flags, `clang -###` needs a file name to show the commands it would run. An empty file is enough. Only a cache miss writes the LLVM text for compilation. Parts that the optimizer has already written to disk use their files. A build of a standalone object skips the C runtime.

A release object that includes the runtime also includes its key. The build preprocesses the runtime once, with the actual headers, target and options. If the program changes, the runtime lookup uses that same key. Every new build checks the headers and toolchain again. If a key cannot be computed, the compiler builds the object from source.

The linker still reads the libraries and any C inputs on every executable build. The object keys alone do not cover linker inputs, external debug files or the signature of an existing executable. A build recreates the output and runs the same debug and signing steps even when all the objects come from the cache.

To compare changed and unchanged release builds of `benchmarks/speed/orders.liy` with independent clean builds, run `python3 scripts/ci/edit-builds.py --input small --profile release --compare`.

### Names of types

The text of an LLVM type with more than 64 characters is there once, with a name such as `%type.95f8427f98116f16`. The name is a checksum of the text, so equal types have one name in each build. `src/codegen/type_names.rs` makes these names. `llvm_type` gives the name, and `type_names::text_of` gives the type behind it.

### Large programs in parts

A debug program with 1 MB (1,048,576 bytes) of LLVM IR or more is divided into parts, and `clang` compiles each one by itself. So a change of one function needs the work for one part, and [the build cache](cli-contract.md#the-build-cache) has the others. `src/codegen/parts.rs` does this with the finished text, as the last step before `clang`. The code of a smaller program never gets there.

- A function goes to a part by a checksum of its name. The number of parts is a power of two, about one for each 500 KB, and one more.
- The numbers of values and labels start again in each function.
- A helper function or a constant with a number in its name gets a checksum of its content instead: `aic_mem_release_17` becomes `aic_mem_release_c92478b0bc3518e4`. The number of a symbol, as in `aic_find__s3024`, becomes a checksum of the types of the function. A stack trace of such a program shows these names. All other names stay as they are.
- The lines that a panic names are not in the parts. The code has the distance to the first line of its function, and the last part has all first lines. So a comment at the top of a file changes only this small part.
- A function that another part calls has hidden visibility. The linker makes it local, so the program shows no more names than a program in one part.
- Texts, and functions with `alwaysinline`, are in each part that uses them.

While dividing a program, the compiler keeps declarations for callers in other parts. Each worker rewrites ordinary function bodies only for its current part, writes their debug references and metadata directly into that part and releases the temporary bodies. Inlined helpers remain available to every caller. The optimized path also releases the intermediate module before restoring the target and attributes of each part. These changes keep the partition keys, order and contents stable. `LIYANA_BUILD_JOBS` limits the `clang` workers. The compiler divides the module using its own worker threads.

**With `--debug-info`** each part also has the debug information of its functions (`src/codegen/debug_nodes.rs`), with numbers of its own. It has the lines of the source, so a new line changes each function behind it in the file. For this reason, about eight functions that follow each other go to a part together, and a new line changes few parts. A debugger and a stack trace show the same lines, variables and calls as for a program in one part, except for the names with a checksum. The script with which `gdb` shows values is in the part with `main`, because the linker drops the sections of a part that the program does not use.

**With `--release`, `-O2` and `-O3`** a division before the optimizer would make the program slower, because LLVM cannot put a function of another part into its caller. So LLVM first optimizes [the whole program with the C runtime](#optimization-across-the-c-runtime). Then `src/codegen/optimized_parts.rs` divides the result, and `clang` makes the machine code of each part. This is three quarters of the work for a large program. The optimizer can make a table with the distance to some texts, and then each part with this table gets a copy of the texts, because macOS has no distance to something in another object file. The 17 programs of `make program-speed` need the same number of instructions in parts as in one piece (0.01 % more on average).

A text with something that these files do not know stays in one part. The program is right then, and its build is slower. The event `codegen.objects` of the [telemetry](security-ops/telemetry.md) shows this: `parts` is 1 and `parts_wanted` is more. These programs always have one part: `-O1`, `--release` together with `--debug-info`, builds without [optimization across the C runtime](#optimization-across-the-c-runtime) such as those with an older `clang`, objects, libraries and WebAssembly.

The same limit decides the [level of a debug build](#optimization-levels-perf-t1): `parts::is_large` is the only place that knows it.

`LIYANA_BUILD_PARTS=<number>` gives every program this number of parts, and with more than one a debug program counts as a large one. `1` turns the division off. It is for tests: `make cached-builds` compares small programs in parts with whole ones, in debug and in release builds.

For a repeatable body edit, the measurement script changes the output of `--version` in a temporary copy of `compiler/liyanac/tools/liyanac/src/main.liy`. After timing the build, the script runs the resulting compiler with that option. The exact output must contain the new marker, with a successful exit, empty stderr and at least one rebuilt object. An all-hit body edit fails the measurement. An unchanged trial restores both edited files to their original contents.

```sh
LIYANA_BUILD_JOBS=4 python3 scripts/ci/edit-builds.py --liyana target/release/liyana \
  --input large --profile debug-info --edit unchanged --edit body --runs 3 \
  --compare --json target/body-edits.json
```

Set `LIYANA_BUILD_PARTS=1` for a whole-module control. With `--compare`, debug executables containing macOS debug maps are compared by code, data, strings and DWARF information including lines. The maps embed temporary object paths and timestamps. Other executables are compared byte for byte. Clean checks and marker executions are outside the measured build. The processor time includes subprocesses, and the JSON keeps individual samples for each build.

`python3 scripts/ci/edit-builds.py` measures builds after an edit, for a small and a large program and for each profile. It shows the time of each step, how many objects are new, the memory of the largest process and the size of the cache.

### Measuring a build

Use a release compiler to compare the same input with and without the optional work log.
The first command checks every edited executable against a clean build. The second
also runs a generated program after each change to check its result.

```sh
cargo build --locked --release --bin liyana
python3 scripts/ci/edit-builds.py --liyana target/release/liyana --input small --profile debug --compare --compiler-work --json target/edits.json
python3 scripts/ci/compiler_work.py --liyana target/release/liyana --sizes 4 8 16 --json target/series.json
```

For one command, set `LIYANA_COMPILER_WORK_PATH` to a fresh JSONL path before
`liyana check`, `liyana build` or `liyana run --profile`. The compiler appends version 1
events there. The regular telemetry, profile, performance budgets and agent replies
keep their existing formats. Timing with the work log enabled includes the cost of
recording it. Time release programs separately.

The summary gives the elapsed time on each thread and its CPU time, excluding
nested calls. For example, load excludes parsing, and lowering excludes contracts,
call planning and proof collection. Workers can run at the same time. Their total
elapsed time can exceed the duration of the build. Thread CPU excludes subprocesses
such as clang. Use the runner’s processor measurement for the whole process tree.
A missing phase or an unavailable CPU measurement is `null`. A measured zero is
`0`. See the [event fields and scaling check](maintainer/implementation/checks.md#compiler-work).

## Toolchain Strategy (E5-T1)

- Backend uses the system `clang` executable.
- Toolchain probing runs `clang --version` and parses LLVM major.
- Minimum supported LLVM major is `14` (`MIN_SUPPORTED_LLVM_MAJOR`).
- Optional reproducible pin: `LIYANA_LLVM_PIN_MAJOR=<major>`.

Failure behavior:

- Missing `clang`: actionable error indicating PATH setup.
- Unsupported major: explicit minimum version diagnostic.
- Pin mismatch: explicit expected/detected major diagnostic.

## Core ABI Layouts (E5-T2, E5-T4)

### Primitive mappings

- `Int` -> `i64`
- `ISize` -> `i64`
- `USize` -> `i64`
- `UInt` -> `i64` (alias of `USize`)
- `Int8` -> `i8`
- `Int16` -> `i16`
- `Int32` -> `i32`
- `Int64` -> `i64`
- `Int128` -> `i128`
- `UInt8` -> `i8`
- `UInt16` -> `i16`
- `UInt32` -> `i32`
- `UInt64` -> `i64`
- `UInt128` -> `i128`
- `Float32` -> `float`
- `Float64` -> `double`
- `Float` -> `double` (alias of `Float64`)
- `Bool` -> `i1`
- `()` -> `void`

Notes:

- `Int`, `Int64`, and `ISize` all lower to `i64` in LLVM, but remain distinct source-level integer kinds for type-checking/operator policy.
- `UInt` is canonicalized to `USize` in frontend/codegen typing, and both lower to `i64`.
- Unsigned primitives share the same LLVM bit-width as signed peers; signedness affects selected operations (`s*` vs `u*`, `ashr` vs `lshr`), not the raw storage width.
- `Float` is canonicalized to `Float64` and lowers to `double`; `Float32` remains distinct and lowers to `float`.

### Wave numeric primitive contract (`#317`, `#318`, `#319`)

- Current behavior:
  - Backend maps `Int128`/`UInt128` to `i128` and keeps deterministic signedness-aware op selection.
  - Backend maps `ISize`/`USize` to `i64` and treats `UInt` as an alias of `USize`.
  - Backend maps `Float32` to `float`, `Float64` to `double`, and canonicalizes `Float` to `Float64`.
- Target behavior:
  - Keep integer-family lowering deterministic across platforms: no backend-dependent rebinding of `ISize`/`USize`.
  - Keep `Int` mapped to `i64`; size-family support is additive and does not alter existing `Int` ABI.
  - Keep `Float` compatibility aliasing to `Float64` deterministic and preserve exact-kind float operator selection.

### Integer lowering policy (fixed-width)

- Fixed-width primitive identity is preserved in backend typing (`render_type`/`parse_type_repr`/`sig_matches_shape`).
- Integer ops lower with width-aware LLVM ops:
  - add/sub/mul: `add`/`sub`/`mul`
  - signed: `sdiv`/`srem`, signed comparisons (`slt`/`sle`/`sgt`/`sge`)
  - unsigned: `udiv`/`urem`, unsigned comparisons (`ult`/`ule`/`ugt`/`uge`)
  - shifts use arithmetic/logical behavior based on signedness (`ashr` vs `lshr`), after an unsigned comparison of the amount with the width that branches to a panic (LLVM has no result for an amount out of range). The comparison is left out when the amount is proved.
- `>>>` always lowers to logical right shift (`lshr`).

Wave 1 extension contract (`#317`):

- `Int128`/`UInt128` arithmetic, comparisons, and shifts follow the same width/signedness lowering rules as existing fixed-width primitives.
- Type-directed cast insertion rules (`sext`/`zext`/`trunc`) extend to 128-bit boundaries without adding implicit source-language coercions.
- `ISize`/`USize` follow the 64-bit signed/unsigned lowering path, and `UInt` resolves to `USize` before lowering.

### Integer coercion policy in codegen

- When typed values cross ABI/helper boundaries with different integer widths, codegen emits explicit casts:
  - widening signed: `sext`
  - widening unsigned: `zext`
  - narrowing: `trunc`
- This keeps source fixed-width behavior stable even when a runtime helper uses `i64` transport values.
- Example: typed `std.buffer` read/write/patch helpers cast between runtime `i64` slots and declared `Int16`/`UInt32`/etc payload types.

### Extern C ABI policy

- Extern wrappers use exact declared primitive widths at the LLVM boundary.
- Supported extern C scalar primitives in MVP type-checking include:
  - `Int`, `ISize`, `Int8`, `Int16`, `Int32`, `Int64`, `Int128`
  - `USize`/`UInt`, `UInt8`, `UInt16`, `UInt32`, `UInt64`, `UInt128`
  - `Float32`, `Float64`, `Float`, `Bool`, `Char`, `()`
- Supported extern C non-scalar value view in the current native target contract:
  - `String` parameters as `{ i8*, i64, i64 }`
- Extern declarations are still restricted to plain signatures (`extern "C" fn ... -> Ret effects { ... };`) without async/generics/capabilities. `requires` and `ensures` clauses can follow the effects (`src/contracts/foreign.rs`). The `effects` clause is mandatory (`E2010`) and only feeds effect analysis; it does not change lowering.

Wave numeric contract (`#317`, `#318`, `#319`, `#320`):

- `ISize`/`USize` extern surfaces lower as `i64` with signedness-aware op selection, and `UInt` canonicalizes to `USize`.
- `Float32` extern surfaces lower as `float`; `Float64` and `Float` lower as `double`.
- Explicit numeric conversions (`x as T` and the `checked_to_*` / `saturating_to_*` / `wrapping_to_*` / `to_f32` / `to_f64` methods) reach codegen as `$as:T` / `$convert:<mode>:T` builtin calls and are lowered in `src/codegen/generator_convert.rs`: `sext`/`zext`/`trunc`, a clamp in a wider integer for saturation, a range check plus `Option` wrapping for `checked`, `sitofp`/`uitofp`/`fpext`/`fptrunc`, and `llvm.fptosi.sat` / `llvm.fptoui.sat` for saturating float-to-integer. No implicit conversion paths are introduced.

### Runtime scalar ABI policy

- LLVM bridge types remain explicit (`i8/i16/i32/i64`) at function boundaries.
- Runtime C entrypoints representing scalar values should use fixed-width C types (`int8_t`/`uint8_t`/`int16_t`/`uint16_t`/`int32_t`/`uint32_t`/`int64_t`/`uint64_t`) rather than platform-dependent `long`/`int`.
- Float runtime/extern scalar boundaries should use `float` (`Float32`) and `double` (`Float64`/`Float`) in C signatures.
- Size/capacity/index runtime fields remain `i64`/`int64_t` in LLVM ABI and are range-checked in runtime helpers.

### String ABI (`ptr-len-cap`)

- Liyana `String` -> `{ i8*, i64, i64 }`
- extern `String` parameters reuse the same value layout on the current native target
- Runtime receives string values as scalar args: `(ptr, len, cap)`

Runtime helpers:

- `aic_rt_print_str(i8*, i64, i64)`

The length of a `String` or `Bytes` is the second part of the value, so reading it calls nothing. The function `@aic_mem_text_byte` in the module reads one byte, in the same way as the functions for `Vec` below.

### Vec ABI helpers

Runtime helper declarations are present for ptr-len-cap vectors:

- `aic_rt_vec_len(i8*, i64, i64)`
- `aic_rt_vec_cap(i8*, i64, i64)`

Reads, writes and `push` have a function in the module for each type of element: `@aic_mem_vec_read_N`, `@aic_mem_vec_own_N` (the address of an element for a write, after a check that the value is the only owner) and `@aic_mem_vec_push_N`. `@aic_mem_vec_marked_N` is `own` for a local list that remembers in a loop that it is the only owner (`src/codegen/owner_marks.rs`). When nothing in the loop can add an owner, only its first write asks. `@aic_mem_vec_marked_push_N` is the same for `list = list.push(x)` in a loop: with the mark, a push only looks whether there is room. LLVM puts them in the place of their calls. They call `aic_rt_vec_get`, `aic_rt_vec_element_mut` and `aic_rt_vec_push_counted` for the rest: more room, a copy because of a second owner, the end of an element with a `drop` method behind the value, and all of the work in a build that checks or counts memory use (`--check-leaks`, `--asan`, `--count-memory`) and on wasm. See `src/codegen/generator_element_access.rs`.

### Struct layout

Structs are lowered as positional LLVM aggregates in declared field order.

Example:

- `struct Pair { left: Int, right: Int }` -> `{ i64, i64 }`

### Enum / ADT layout

An enum has the number of its variant and one area shared by all payloads. The area fits the largest payload, rounded up to the strictest alignment of any variant. The number and its padding usually take up to 8 bytes, or up to 16 with a 128-bit integer.

- The number takes one byte, and two bytes for an enum with more than 256 variants.
- When only one type of payload exists, the area has that type. Otherwise the area has a word for each group of parts that overlap: the type of the parts when it is the same, and an integer of their size when not.
- The payload `()` and a variant without a payload need no place.
- An enum with a `drop` method has a field of 8 bytes for it at the end.

Some enums need no number. This is so for two variants when one has no payload and the other one a `Box`, a function value or a `dyn` value: the address in it is never zero, so zero is the other variant. `Option[Box[T]]` is as large as `Box[T]`, and `Option[Fn(Int) -> Int]` as a function value. The address can also be in a part of the payload, for example in `Node(Box[Tree], Int, Box[Tree])` or in a struct with such a field. Then the first address counts. An `Option` of such a payload keeps its number.

| Enum | In memory | Bytes |
|---|---|---|
| `enum Wrap[T] { Empty, Full(T) }` with `T=Pair` | `{ i8, { i64, i64 } }` | 24 |
| `enum Shape { Circle(Float), Square(Int), Named(String) }` | `{ i8, { i64, i64, i64 } }` | 32 |
| `enum Color { Red, Green, Blue }` | `{ i8 }` | 1 |
| `Option[Box[Pair]]` | `{ { i64 } }` | 8 |
| `enum Tree { Leaf, Node(Box[Tree], Box[Tree]) }` | `{ { { i64 }, { i64 } } }` | 16 |

**No C code may depend on this.** It can change with each version of the compiler. An `extern` function takes no enum ([`E2123`](diagnostic-codes.md)), and an exported function that takes or returns one is for code of the same compiler only. Give C code a number for the variant and the values as arguments of their own.

A payload containing `Int128` or `UInt128` shares the area even when the integer is inside another enum or a struct. For example, variants holding `(UInt128, String)`, `(UInt128, Int)`, `(UInt128, Bool)` and `(UInt128, Char)` together take 64 bytes on macOS arm64, including the tag. On x86-64 before LLVM 18 the alignment of the integer is 8 bytes and the same enum takes 48. On wasm32 before LLVM 20 the integer also has an alignment of 8 bytes. A reference sees the same layout as a standalone payload in either case. See [wide_enum.liy](../examples/types/wide_enum.liy).

The debugger script shows only the active variant. Without the script, GDB can also print the same bytes as fields of the other variants. The debug information names `Char` as an alias of `char32_t` so GDB reads one 32-bit value even when a different variant stores an integer there.

Built-in templates are included:

- `Option[T]` -> variants `None`, `Some(T)`
- `Result[T, E]` -> variants `Ok(T)`, `Err(E)`

Match lowering notes:

- Bool/enum `match` supports top-level or-pattern alternatives (`p1 | p2`).
- A guarded arm (`pattern if cond => ...`) tests its guard after its pattern, and goes on with the next arm when the guard is `false`.

## Generic Monomorphization (E5-T3)

- Frontend typecheck records deterministic generic instantiations in IR.
- Codegen builds per-function concrete instances from this metadata.
- Specialized symbols use stable mangled names (`aic_<instantiation-mangle>`). The mangle (`src/mangle.rs`, shared by the checker and code generation) is injective: in each component `_` becomes `__`, `[`, `]` and `,` become `_L`, `_R`, `_C`, any other non-alphanumeric character becomes `_x<hex>_`, spaces are dropped, and type arguments follow the name as `_S<component>`. So `f[B, Int]` is `fn_f_SB_SInt` and `f_B[Int]` is `fn_f__B_SInt`. Dyn wrappers and vtables use the same escaping (`aic_dynwrap_S<trait>_S<method>_S<type>`, `aic_dyn_vtable_S<trait>_S<type>`).
- Duplicate instantiations are deduplicated by mangled key.
- A function name that more than one module declares (a user `first[T]` next to std `first[T]`) gets the function's symbol in its mangled name (`fn_first_x23_<symbol>_SInt`, the escaped `first#<symbol>`, which no identifier can spell), so each function keeps its own instances. A call with a resolved callee symbol only matches instances of that function, and a call resolved to a non-generic function never matches a generic instance.
- Method calls (`m.read()`), `Type::method(...)` calls and std.json calls lowered as builtins (`json.encode`, `json.decode_with`, `json.schema`) take their signature, generic instance, `&mut self` receiver flag and LLVM name from the callee symbol as well, so two modules that each declare a `Meter` type with a `Meter::read` method each call their own. A call the checker resolved to a function in a user module never lowers as a std builtin, qualified or not (`codec.encode(p)` is not `json.encode`). Calls without a callee symbol fall back to the bare name: those that codegen synthesizes (`for` loops calling `Type::iter`/`Type::next`, struct invariant helpers), a std wrapper lowered to its intrinsic (`aic_json_serde_encode_intrinsic`, a unique std name), and a trait-bound method call in a generic body, which the checker resolves to the trait's method rather than the impl each instance calls.

## Artifact Modes (E5-T5)

CLI supports:

- `liyana build --artifact exe` (default)
- `liyana build --artifact obj`
- `liyana build --artifact lib`

Artifact behavior:

- `exe`: compiles module IR + runtime C and links executable.
- `obj`: emits module object only (no runtime object linked in).
- `lib`: archives module object + runtime object into static library.
- `obj` and `lib`: a module that can panic (integer overflow, division and bounds checks) gets a weak fallback `aic_rt_panic` that prints the panic line and exits with status 1, so a C program links the artifact without the runtime; a linked runtime's strong definition takes precedence. A module that copies or releases shared values (strings, closures, types with `Drop`) gets weak fallbacks of `aic_rt_retain`, `aic_rt_release`, `aic_rt_is_unique`, `aic_rt_heap_alloc`, `aic_rt_string_clone`, `aic_rt_box_release` and the other functions that a `Box` needs in the same way. They release a long list in a loop too. See `docs/reference/integer-arithmetic.md`.
- `exe` and `lib`: the runtime C has OpenSSL in it only when the module can open a TLS connection. `src/codegen/reach.rs` follows the names in the finished module, from `main` or from the functions after a line `; exported`.
- `obj` and `lib`: C code can call the [exported functions](#names-that-a-library-exports).
- `exe` + `--target wasm32`: emits standalone `.wasm` with host-import runtime bindings (no runtime C object linked).

## Only the code that a program needs (`[SPEED-T1]`)

A built program contains the functions that it uses, the functions that these use, and so on. This is the same for the code of the program, for `std`, for packages, for the C runtime and for static C libraries. So an `import` without a use adds nothing, and a generic function is there only for the types that the program reaches.

- The code generator starts with `main`, or with the exported functions of a library. In a program with [C code of its own](package-workflow.md#manifest-linkage), it also starts with the `pub` functions that this C code calls. It writes a function when the text so far names it: in a call, in a closure, in the table of a `dyn` or `Box` value, or in the routine that calls a `drop` method. LLVM never sees the other functions.
- All functions except `main` and the exported ones have the linkage `internal`. So LLVM can put a function into its only caller and leave it out.
- The linker leaves out the functions and data of the C runtime and of static C libraries that nothing uses (`-dead_strip` on macOS, `--gc-sections` on Linux). A program that prints a number is smaller than 100 KB. `wasm-ld` does the same for WebAssembly. A C function that a program finds by its name at run time (`dlsym`) has no use that the linker sees: mark it with `__attribute__((used, retain))`.
- `liyana check` and `liyana build` report the errors of the checker for all functions, also for those that nothing calls. The [errors of the code generator](diagnostic-codes.md) (`E5xxx`) are only for functions that the program reaches. `liyana build --all-functions` translates all functions and reports them all. Use it to test a compiler or a package, not for a program that you ship.

A [stack trace](debugging.md) of a debug build has a line for each call. With `--release` and with `-O1` to `-O3`, LLVM puts functions into their callers, and those have no line of their own in a trace.

### Names that a library exports

`liyana build --artifact lib` and `--artifact obj` export the `pub` functions of the package of the entry file. C code calls the function `name` as `aic_name`:

```liyana
fn squared(x: Int) -> Int { x * x }

pub fn area(side: Int) -> Int { squared(side) }
```

```c
long aic_area(long side);
```

The example `examples/e5/library_from_c.liy` has the commands for a C program that calls a library.

- Methods, generic functions, `pub(crate)` functions, and the functions of `std` and of other packages are not exported. Write a `pub` function that calls them.
- When two modules of the package have a `pub` function with the same name, the one of the entry module gets the name. C code cannot call the other one by a name that stays the same.
- The functions `aic_rt_*` belong to the compiler. They can change with each version.

## Optimization Levels (`[PERF-T1]`)

`liyana build`, `liyana run` and `liyana test` have the same options for the optimization level:

- `--opt-level <LEVEL>` where `<LEVEL>` is `0|1|2|3` or `O0|O1|O2|O3`
- short form: `-O0`, `-O1`, `-O2`, `-O3`
- `--release` defaults to `O2` unless explicitly overridden by `--opt-level`/`-O`

Without one of them it is a debug build, and `liyana` chooses the level:

| Debug build of | Level | Why |
|---|---|---|
| a program with less than 1 MB of LLVM IR, usually 600 to 2,000 lines | `-O1`, and each function stays a function of its own | In the middle of the 17 programs of `make program-speed`, it is five times as fast as with `-O0`. `clang` needs less than 0.1 s more, and up to 0.3 s near the limit. |
| a larger program | `-O0`, [in parts](#large-programs-in-parts) | `clang` needs several times as long with `-O1`: 140 s instead of 25 s for 44,000 lines. |
| a program with `--debug-info` | `-O0`, a large one [in parts](#large-programs-in-parts) | A debugger shows all variables. |
| a program with `--check-leaks`, `--asan`, `--tsan`, `--count-memory` or `LIYANA_CHECK_PROOFS=1` | `-O0` | An optimizer can remove the access or the check that such a build is about. |

- **A program that grows over the limit** gets `-O0` from then on. It does the same, but it can need several times as long, and its builds need less time. `-O1` or `-O0` on the command line gives each program this level.
- **Each function stays a function of its own.** The functions and closures of the source, of `std` and of packages get the attributes `noinline` and `"disable-tail-calls"="true"`, so a stack trace names the same functions as with `-O0`. `reach::keep_calls` sets them. The helpers that the compiler makes, such as the one that releases a value, still go into their callers. An `-O1` that you write does not set the attributes: that program is faster, and its traces are shorter.
- **Guaranteed [tail calls](runtime-performance/tail-call-optimization.md)** need no stack at each level. They are `musttail` calls, which the attribute does not change.
- **The first build** with a new `liyana` or `clang` compiles the C runtime at this level, which takes about 1.3 s longer than at `-O0`. Later builds get it from [the build cache](cli-contract.md#the-build-cache).
- **The stack.** A function usually needs less of it than with `-O0`. In eleven recursive programs on arm64 the calls went 1.4 to 8.5 times as deep.

### Optimization across the C runtime

With `--release`, `-O2` or `-O3`, LLVM sees the program and the C runtime together. It puts small functions of the runtime into their callers. The 17 programs of `make program-speed` need 4 % fewer instructions on average, and those that work with texts or with a `Map` whose values are lists need 11 to 14 % fewer.

1. `clang` compiles the C runtime to bitcode instead of an object. The build cache has it after the first build.
2. `clang` optimizes the program by itself. A program with 1 MB of LLVM IR or more goes to the next step at once, because this one takes a sixth of the time there.
3. `clang` adds the functions of the runtime that the program needs (`-mlink-builtin-bitcode`), optimizes again, and writes one object. For a large program it writes [several](#large-programs-in-parts). The linker does nothing special, so this works with each linker.

`clang` puts a function only into a caller with the same settings for the processor. On macOS, `clang` 23 tunes C code for a newer processor than a program in LLVM IR. So steps 1 and 3 have the option `-tune-cpu` with an empty value, and both texts have the same settings.

A build after a change starts `clang` once more for this, which takes 0.1 to 0.3 s for a small program and nothing for a large one. A build without a change takes the object from [the build cache](cli-contract.md#the-build-cache).

The runtime stays an object of its own in these cases:

- `-O0`, `-O1` and debug builds, and builds with a check such as `--asan`
- `clang` older than version 18
- C code of the program that calls a function `aic_rt_*`: the compiler looks for such names in the C files, objects and libraries of the project
- static libraries, Windows and WebAssembly

Examples:

```bash
# debug-oriented build
cargo run --quiet --bin liyana -- build examples/core/opt_levels_demo.liy -O0

# release-oriented default (O2)
cargo run --quiet --bin liyana -- build examples/core/opt_levels_demo.liy --release

# explicit max optimization
cargo run --quiet --bin liyana -- build examples/core/opt_levels_demo.liy --release -O3

# run a program, and tests, with the code of a release
cargo run --quiet --bin liyana -- run examples/core/opt_levels_demo.liy --release
cargo run --quiet --bin liyana -- test examples/test/edge_values.liy --release
```

Validation references:

- `tests/e7_cli_tests.rs` (flag propagation + release default)
- `tests/run_options_tests.rs` (the levels of `liyana build`, `liyana run` and `liyana test`, with and without an option)
- `make test-exec-levels` (all execution tests at `-O0` and at `-O1`; the CI job `execution-levels` runs it on Linux and macOS)
- `tests/execution_tests.rs` (semantic equivalence across O0..O3 + O2 vs O0 speed check)
- `examples/core/opt_levels_demo.liy`

## Cross-Compilation Targets (`--target`)

`liyana build` now accepts explicit target labels:

- `x86_64-linux` -> `x86_64-unknown-linux-gnu`
- `aarch64-linux` -> `aarch64-unknown-linux-gnu`
- `x86_64-macos` -> `x86_64-apple-darwin`
- `aarch64-macos` -> `arm64-apple-darwin`
- `x86_64-windows` -> `x86_64-pc-windows-msvc`
- `wasm32` -> `wasm32-unknown-unknown`

Examples:

```bash
# Explicit host target build
cargo run --quiet --bin liyana -- build examples/core/cross_compile_targets.liy --target aarch64-macos

# Build object/library artifacts for a non-host target
cargo run --quiet --bin liyana -- build examples/e5/object_link_main.liy --artifact obj --target x86_64-linux
cargo run --quiet --bin liyana -- build examples/e5/object_link_main.liy --artifact lib --target x86_64-linux

# Build WebAssembly module
cargo run --quiet --bin liyana -- build examples/interop/wasm_hello_world.liy --target wasm32
```

When `--target` is omitted, `liyana` uses the host build target.

CI verification for this surface runs:

- host executable smoke build with explicit `--target`
- cross-target object smoke builds for native target labels on each runner OS
- wasm example build + artifact validation (`.wasm` magic bytes, manifest target label, runtime import symbols)

## WebAssembly Runtime Strategy (`--target wasm32`)

`liyana build --target wasm32` uses a wasm-specific executable pipeline:

- clang target triple: `wasm32-unknown-unknown`
- linker flags: no entrypoint CRT startup (`--no-entry`)
- no libc/runtime C shim requirement (`-nostdlib`)
- exports: `main` and `aic_main`
- unresolved runtime symbols are intentionally kept and imported from host (`--allow-undefined`)

Current wasm constraints:

- supported artifact kind: `exe` only (`obj`/`lib` rejected for wasm target)
- workspace builds are rejected for wasm target
- `--static-link` is not supported on wasm target

Behavioral notes:

- pure programs (`fn main() -> Int { ... }`) compile to `.wasm` without `aic_rt_*` imports
- IO/runtime-backed programs import runtime symbols (for example `aic_rt_print_str`) from the embedding host
- `io.stdin_is_terminal()`, `io.stdout_is_terminal()` and `io.stderr_is_terminal()` import `aic_rt_io_is_terminal(stream: i64) -> i64`, with 0, 1 or 2 for the stream. WebAssembly has no terminal, so a host returns 0 unless it shows the stream in a terminal itself
- `concurrent.try_spawn_with_stack` returns `Err(Io)` for every size above zero and imports nothing for the thread: a program has one stack, and the build fixes its size
- `min`, `max`, `min_float` and `max_float` of `std.math` are instructions and need no import
- calls in tail position use the WebAssembly tail-call feature (`-mtail-call`), so the host needs an engine that supports it

## Static Link Mode (`--static-link`)

`liyana build --static-link` enables static linking for executable artifacts.

- Supported today: linux targets (`x86_64-linux`, `aarch64-linux`)
- Not supported: non-executable artifacts (`obj`, `lib`)

Example:

```bash
cargo run --quiet --bin liyana -- build examples/core/cross_compile_targets.liy --target x86_64-linux --static-link
```

## Panic ABI and Source Mapping (E5-T6)

Panic runtime signature:

- `aic_rt_panic(i8* ptr, i64 len, i64 cap, i64 line, i64 column, i8* file)`

The code generator computes the place from source spans. `file` is a C string, and `null`
when the place is not known (then `line` and `column` are 0). The message has the place in
front, for example:

- `Liyana panic at src/main.liy:4:11: <message>`
- `Liyana panic: <message>` without a place

The place is in the file of the function that panics. [Debugging](debugging.md) says which
path the message has, and which functions of `std` name the place of their call.

## Debug Metadata Mode (E5-T6)

Use `--debug-info` on `liyana build` to enable debug metadata emission and `clang -g` compilation.

Example:

```bash
cargo run --quiet --bin liyana -- build examples/e5/panic_line_map.liy --debug-info -o panic_dbg
```

When enabled, emitted IR includes:

- `!DICompileUnit` for the program
- `!DIFile` for each source file with code in the program, also those of `std`
- `!DISubprogram` for each function, method, closure and `async` function. The one of
  an `async` function belongs to its poll function.
- `!DILocation` on each instruction of these functions

- `!DILocalVariable` for each parameter and local variable that the source names, with a
  call of `llvm.dbg.declare` for its place, and `!DILexicalBlock` for the lines in which
  the source can name it
- nodes for the types of these variables
- `@aic_rt_trace_files`, which has the path to show for each source file. The runtime
  uses it for the lines in a [stack trace](debugging.md).

Functions that the compiler writes itself (releases, copies, thunks) have no
`!DISubprogram`. Only when such a function calls one that has one, and nothing calls it by
name, it gets one with the line 0: LLVM loses the lines of a function that becomes a part
of a function without one.

With an optimization level from 1 on, only variables that are one number or one address
keep a place. LLVM can remove a part of a larger value, and a debugger can then show 0 for
it. The others are declared without a value.

Default (without `--debug-info`) omits all of this. The program has the same bytes as
before these parts existed.

## Examples

- `examples/e5/hello_int.liy`
- `examples/e5/enum_match.liy`
- `examples/e5/generic_pair.liy`
- `examples/e5/string_len.liy`
- `examples/e5/object_link_main.liy`
- `examples/e5/library_from_c.liy` with the C program `examples/e5/library_from_c.c`
- `examples/e5/panic_line_map.liy`
- `examples/interop/wasm_hello_world.liy`
