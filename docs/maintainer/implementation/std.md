# Implementation Notes: Standard Library

*For the maintainer of Liyana.*

The modules of `std` and their documentation. The [index](../ai-agent-implementation.md) has the other parts.

## Standard library modules (E6-T1)

Current std set under `std/`:

- `io`, `fs`, `env`, `args`, `path`, `proc`, `net`, `time`, `rand`, `crypto`, `json`, `url`, `regex`, `concurrent`, `string`, `vec`, `option`, `result`, `testing`

Notes:

- Effects are declared on side-effecting std APIs.
- `std.time.now` is compatibility API and intentionally deprecated in policy metadata.
- `std.fs` public APIs delegate to runtime intrinsic wrappers (`aic_fs_*_intrinsic`) and should not be replaced with constant placeholders.
- A module that left `std` has a row in `REMOVED_MODULES` (`src/std_policy.rs`), which gives the help of `E2100`. The compiler names a package there and nowhere else. `an_import_of_a_module_that_left_std_names_its_successor` in `tests/installed_std_tests.rs` tests each row.
- Types without a JSON form (`E1319`): see [Derive](types.md#derive-trait-t6-482). A new type of `std` with a number goes into one of the lists of `tests/json_types_tests.rs`: it stands for a handle, or its number is only a number. A handle type has a field with the name `handle`, which the rule looks for.
- `json.decode_with` checks the `invariant` of each struct through `__aic_invariant_holds_<Struct>` (`src/contracts.rs`, `Generator::json_invariant_fn`). New code that builds a value from outside data has to do the same.
- The runtime functions for strings hand over a text with its length (`aic_rt_write_text_out`). `aic_rt_write_string_out` measures a C string, which ends at the first NUL byte, so it is only for texts that cannot have one.
- `bytes.compare_bytes` resolves a first-byte difference directly and finishes the comparison inline when either input is shorter than eight bytes. For larger inputs the existing `String.cmp` compares unsigned bytes up to the shorter length, including any zero bytes. The result is always −1, 0 or 1.
- `aic_rt_string_find_first_raw` and `aic_rt_string_find_last_raw` in `part02.c` retain the short loops for needles below 32 bytes. Longer searches filter on both ends and allow up to one input length of failed comparisons. Then a Two-Way search computes a critical cut and period and finishes in linear time with constant space. A last search keeps the latest match, including overlaps. The sanitizer tests in `tests/runtime/old_texts.c` compare every starting position against the simple loop. `tests/runtime/search_work.c` bounds the bytes requested from `memcmp` on repeated prefixes.
- `std.set` mutator/query APIs are `add`, `has`, and `discard`; `union`/`intersection`/`difference` preserve deterministic ordering via `to_vec`.
- `std.vec` capacity APIs are production-facing: `new_vec_with_capacity`, `reserve`, `try_reserve`, `shrink_to_fit`; runtime growth remains 2x and capacity behavior is exercised in `tests/execution_tests.rs` and `examples/core/vec_capacity.liy`.
- `std.deque` keeps the front in reverse order and the back in forward order. When a side is empty, `vec.take_at(other, 0)` usually takes a view. At 8,388,608 elements, twice the range of the packed offset, `split_deque_side` splits the full side in half. Moving from the end limits a split to linear work even when the offset would fill up many times on a drain. Reversing the other side would move a quadratic number of elements on an alternating drain. The runtime inlines the common first-element case for plain data. At the view offset limit, when a buffer can shrink or when an element needs cleanup, it uses the full removal path. On an owned extension, `aic_rt_vec_extend_owned` can move the live range over a skipped prefix. The prefix must have at least half as many slots as the live range and the new elements must fit. This pays for the move with preceding removals. Buffers with marks, elements beyond the view or observable release order keep the usual growth path.
- `vec.enumerate`, `vec.zip` and `vec.map_vec` make one reservation for a nonempty output using the normal growth rule. The exact-capacity constructor would change the capacity that programs see. `map_vec` keeps its callback before the first allocation, and a sparse filter still allocates for matches only. `benchmarks/memory/candidates/known_sizes.liy` separates output growth from building the input. See `tests/memory_count_tests.rs` for counts and `tests/out_of_memory_tests.rs` for failure order.
- In executable IR, the driver recognizes a resolved `std.vec.sort[Int]` call whose closure body consists solely of the two parameters in order with `<`. The source IR stays intact for diagnostics and agent queries. At 4,096 or more elements, `sort_ascending_int` returns ordered inputs immediately and uses the general sort for fewer than 32 descents. Otherwise it skips uniform bytes, flips the sign bit in the high byte and scatters each half stably. Pass parity selects the initial buffer so that the existing backwards merge can finish with half a vector of scratch space.
- The general `vec.sort` has no branch on the result of `less`: the result chooses an index. First groups of 4 with 5 comparisons, then a merge that takes elements from both ends of two neighbors. When both sides do not meet, `less` contradicts itself, and a merge from one side starts again, so no element is lost or there twice. A list in order costs one more comparison for each merge. `vec.count` adds 1 or 0 for the same reason.
- `std.crypto` provides runtime-backed primitives for MD5/SHA-256/HMAC/PBKDF2 plus hex/base64 encoding, secure random bytes, and constant-time byte comparison.
- `aic_rt_sha256_block` in `src/codegen/runtime/part01.c` has two versions: with the instructions of an Apple processor and as a loop. `AIC_RT_SHA256_PORTABLE` selects the loop, so a test on a Mac covers both. MD5 and SHA-256 are written from the text of RFC 1321 and FIPS 180-4. Do not put code of another project into the runtime, because it ends up in every built program. The crypto functions do not use OpenSSL, because a program without TLS does not need it.
- `std.crypto` runtime error mapping is stable (`InvalidInput`, `UnsupportedAlgorithm`, `Internal`) and exercised by positive + negative execution tests.
- `std.option` and `std.result` expose inherent enum methods:
  - `Option`: `is_some`, `is_none`, `unwrap_or`, `unwrap_or_else`, `map`, `map_or`, `and_then`, `or`, `or_else`, `filter`, `zip`, `ok_or`, `ok_or_else`
  - `Result`: `is_ok`, `is_err`, `ok`, `err`, `unwrap_or`, `unwrap_or_else`, `map`, `map_err`, `map_or`, `and_then`, `or_else`
  - `?` works on both (`check_option_try` / `gen_option_try` for Option); there is no panicking `unwrap`/`expect` until the `panic` effect (VERIFY-T2). See `docs/std-api/option-result.md` (SYNTAX-T6, #453).
  - method chains use standard static method dispatch (`value.map(...).and_then(...).unwrap_or(...)`)
- `Map` and `Set` take every key type with `Hash` and `Eq` (`E1361`, `E1362`); see [Generic Maps](types.md#generic-maps-trait-t7-483).
- `std.fs` now exposes production-facing APIs with typed failures:
  - `read_text`, `write_text`, `append_text`, `copy`, `move`, `delete`
  - `metadata`, `walk_dir`, `temp_file`, `temp_dir`
  - stable error enum `FsError` and metadata struct `FsMetadata`
- Filesystem API contract and examples:
  - `docs/io-filesystem.md`
  - `examples/io/fs_backup.liy`
  - `examples/io/fs_all_ops.liy`
- Process/env/path API contract and examples:
  - `docs/io-process-env-path.md`
  - `examples/io/process_pipeline.liy`
- Concurrency runtime contract and examples:
  - `docs/io-concurrency-runtime.md`
  - `examples/io/worker_pool.liy`
  - `examples/io/generic_channel_types.liy`
  - `examples/io/structured_concurrency.liy`
  - `examples/io/channel_slot_reuse.liy` (closed channels release their runtime slot; stale handles fail with `Closed`; see `docs/maintainer/channel-slot-reclamation.md`)
  - structured APIs: `try_scoped`, `try_scope_spawn`, `scope_join_all`, `timeout_task(Task, Int)`, `select2`, `select_any`
- Complete IO agent playbooks:
  - `docs/io-runtime/README.md`
  - `docs/io-runtime/net-time-rand.md`
  - `docs/io-runtime/error-model.md`
  - `docs/io-runtime/lifecycle-playbook.md`
- Issue #123 IO reference set:
  - `docs/io-api-reference.md`
  - `docs/io-cookbook.md`
  - `docs/agent-recipes/io.md`
  - `docs/io-migration.md`
  - `examples/io/interactive_greeter.liy`
  - `examples/io/file_processor.liy`
  - `examples/io/log_tee.liy`
  - `examples/io/env_config.liy`
  - `examples/io/subprocess_pipeline.liy`
- In `std.regex`, `find_all` uses a single runtime call (#718). Only the C runtime can keep the POSIX engine, the NUL-terminated string and the offsets together through the search. `aic_rt_regex_next` in `src/codegen/runtime/part05.c` also serves `captures`. The generator checks the field order of `RegexMatch`, supplies the element operations and takes over the result vector. The runtime adopts each group vector before the push, so a later search error can release all earlier matches. `tests/runtime/regex_scan.c` checks the two POSIX paths, a failure during a scan and the fallback without POSIX.
- Dynamic JSON (#719) uses the existing `Map[String, JsonValue]` reader and writer for many operations. The reader checks the final entry count against the map size so a repeated decoded key cannot disappear during insertion. The writer uses entries in key order. In `src/codegen/runtime/part05.c`, the individual object operations borrow the input until the result owns its bytes. `AicJsonObjectEntry.decoded_key` is the only key buffer they own. An ordered object needs only an adjacent key comparison to check uniqueness. `tests/json_types_tests.rs` compares the map and individual operations, and `tests/memory_count_tests.rs` bounds the number of allocations and copied bytes per field.
- Data/text/regex/datetime contracts and examples:
  - `docs/data-text/README.md`
  - `docs/data-text/cookbook.md`
  - `docs/data-regex.md`
  - `examples/data/log_parse_regex.liy`
  - `examples/data/config_json.liy`
  - `examples/data/serde_models.liy`
  - `examples/data/serde_negative_cases.liy`
  - `examples/data/json_checked_decoding.liy`
  - `examples/data/json_derive.liy`
  - `examples/data/json_derive_invalid.liy`
  - `examples/data/json_dynamic_fields.liy`
  - `examples/data/json_field_names.liy`
  - `examples/data/json_field_names_invalid.liy`
  - `examples/data/json_handles_invalid.liy`
  - `examples/data/address_parts.liy`
  - `examples/data/audit_timestamps.liy`
  - `examples/data/ingest_transform_emit.liy`
  - `examples/data/data_stack_negative_cases.liy`
- Crypto contract and example:
  - `docs/io-api-reference.md` (`std.crypto` section)
  - `docs/io-cookbook.md` (`Crypto Patterns`)
  - `examples/crypto/pg_scram_auth.liy`

## Enum method chaining example (Option/Result)

```liyana
import std.option;
import std.result;

fn add_one(x: Int) -> Int { x + 1 }
fn keep_even_option(x: Int) -> Option[Int] { if x % 2 == 0 { Some(x) } else { None() } }
fn keep_even_result(x: Int) -> Result[Int, Int] { if x % 2 == 0 { Ok(x) } else { Err(0 - x) } }

fn demo() -> Int {
    let opt = Some(41).map(add_one).and_then(keep_even_option).unwrap_or(0);
    let res = Ok(3).map(add_one).and_then(keep_even_result).unwrap_or(0);
    opt + res
}
```

## API doc command (E6-T4)

`src/docgen.rs` + CLI `liyana doc`:

- Emits deterministic docs to output directory (default `docs/api`).
- Produces:
  - `index.html`
  - `index.md`
  - `api.json`
- Includes signatures, effects, contracts, invariants, and deprecation metadata.

## Compatibility + deprecation policy (E6-T5)

`src/std_policy.rs`:

- Deprecated APIs declared in static policy table.
- Typecheck emits warning diagnostics for deprecated API usage.
  - `E6001` warning with replacement guidance.
- Modules that left `std`: `REMOVED_MODULES` has the package or a sentence for each. `resolve_import` in `src/package_loader.rs` takes the text and the help of `E2100` from it when no file has the module, so a project can still have a module with the old name. This table is the only place of the compiler that names a package.
- Functions and types that left a module that is still in `std`: `REMOVED_ITEMS` in `src/std_policy.rs` has a sentence for each. `src/typecheck/removed_items.rs` adds it as the help of `E1208`, `E1218`, `E1224` and `E1228`, for `name` with an import of the module and for `module.name`. `tests/installed_std_tests.rs` checks every row. Fields that left a type have rows in `REMOVED_FIELDS`, for `E1225` and `E1228`.
- The channel intrinsics (`aic_conc_channel_int_intrinsic`, `aic_conc_send_value_intrinsic`, `aic_conc_recv_value_intrinsic`, `aic_conc_close_channel_intrinsic`) take the id of a channel as an `Int`, so they do not own the channel. `Sender` and `Receiver` of `std.concurrent` do. The message itself goes into the channel, see [Values Between Threads](runtime.md#values-between-threads-trait-t8).
- Selection uses two private waits. `aic_conc_wait_pair_intrinsic` takes two channel ids. `aic_conc_wait_any_intrinsic` borrows a vector of receivers. Both keep the deadline of the caller and leave the payload in the channel for the next probe. See [Channel selection](runtime.md#values-between-threads-trait-t8).
- Compatibility baseline:
  - `docs/std-api-baseline.json`
- Policy lint command:
  - `liyana std-compat --check --baseline docs/std-api-baseline.json`
- Constants and type aliases have the kinds `const` and `type` since schema version 3. `StdApiSymbol::declaration` reads the internal names of older baselines.
- `visibility`, `crate_fields` and the methods are in the baseline since schema version 4. `resolver::effective_visibility` decides for `std`, where no modifier means public; `liyana diff --semantic` uses it too. `visibility_changes` compares two snapshots, and `CompatReport` has breaking and compatible ones.
- `unstable` is in the baseline since schema version 6. `compare_snapshots` leaves out the symbols that the baseline has as unstable, and `new_marks` finds the stable ones that get the mark.
- `src/unstable.rs` reports the uses of unstable parts (`E6010`) after the other checks, only for a program without errors. It asks the search of the editor (`lsp_names::Names::uses`) for each part, so a new way to name a declaration has to be known there. A program that loads no part with the mark pays nothing.
- `tests/internal_names_tests.rs` runs the tools on a project that imports all of `std` and looks for internal names in their output.

Diagnostics:

- `E6002`: std compatibility check failure (CLI policy lint output).

## Connectivity Binary Protocol Buffer (CONN-T5)

- Module surface:
  - `std/buffer.liy`
  - `BufferError` variants: `Underflow`, `Overflow`, `InvalidUtf8`, `InvalidInput`
  - Cursor APIs: `buf_position`, `buf_remaining`, `buf_seek`, `buf_reset`
  - Lifecycle APIs: `buf_close` and drop-safe cleanup of `ByteBuffer` resources
  - Builder APIs: `new_buffer` (fixed) and `new_growable_buffer(initial_capacity, max_capacity)` (bounded auto-grow)
  - Framing APIs: endian-aware read/write (`u8`, `i16/i32/i64`, `u16/u32/u64` BE/LE), `buf_read_cstring`, `buf_read_length_prefixed`, `buf_write_cstring`, `buf_write_string_prefixed`
  - Backfill APIs: `buf_patch_u16/u32/u64_be` and `buf_patch_u16/u32/u64_le` for cursor-safe offset patching
- Runtime ABI surface:
  - `aic_rt_buffer_new`
  - `aic_rt_buffer_new_growable`
  - `aic_rt_buffer_from_bytes`
  - `aic_rt_buffer_to_bytes`
  - `aic_rt_buffer_close`
  - `aic_rt_buffer_seek` / `aic_rt_buffer_reset`
  - `aic_rt_buffer_read_*` / `aic_rt_buffer_write_*`
- Deterministic failure semantics:
  - Read past available data => `Underflow`
  - Write past capacity => `Overflow`
  - Invalid UTF-8 C-string payload => `InvalidUtf8`
  - Invalid cursor/length/input => `InvalidInput`
- Verification:
  - `tests/execution_tests.rs`:
    - `exec_buffer_binary_protocol_roundtrip`
    - `exec_buffer_negative_paths_are_typed_and_deterministic`
    - `exec_buffer_growable_mode_and_explicit_close_are_deterministic`
  - `make verify-intrinsics`
- Example and CI integration:
  - `examples/data/binary_protocol.liy`
  - `scripts/ci/example-results.txt` has a line for the example, which the `check` and `run` gates read

## Char Type and std.char (ERGO-T3 #169)

- `Char` is a primitive Unicode scalar value lowered to LLVM `i32`.
- Lexer/parser accept single-quoted literals (for example `'a'`, `'😀'`, and escapes).
- `std/char.liy` exposes runtime-backed APIs:
  - `is_digit(c: Char) -> Bool`
  - `is_alpha(c: Char) -> Bool`
  - `is_whitespace(c: Char) -> Bool`
  - `char_to_int(c: Char) -> Int`
  - `int_to_char(n: Int) -> Option[Char]`
  - `chars(s: String) -> Vec[Char]`
  - `from_chars(cs: Vec[Char]) -> String`
- JSON serde support encodes `Char` as integer codepoints and rejects invalid scalar values on decode.
- Reference example: `examples/data/char_ops.liy` (with a line in `scripts/ci/example-results.txt`).


## Functions of `std.math` (CALC-T5, #527, #639)

- `math.name(x)` in `std/math.liy` calls the intrinsic `aic_math_name_intrinsic`, and this one calls `aic_rt_math_name` in `src/codegen/runtime/part02.c`. The functions that take and return only floats need no arm of their own: `gen_math_float_call` (`src/codegen/generator_string_math.rs`) makes the name for the runtime. A new one needs its name there, a declaration in `src/codegen/generator_core.rs`, two entries in `src/codegen/mod.rs`, the C function, the name of the function of the C library in `WITHOUT_MEMORY` of `src/cost/c_source.rs`, and `docs/std-api-baseline.json`.
- `min`, `max`, `min_float` and `max_float` are instructions of LLVM and no calls (#566). `min_float` and `max_float` use compares and selects: `llvm.minnum` becomes a call of `fmin` for WebAssembly, and it does not say which zero is the smaller one.
- `is_nan` and `is_infinite` are written in Liyana. The help of `E1230` for `%` with two floats names `math.rem`.
- Tests: `exec_math_float_functions_equal_the_ones_of_the_system` in `tests/execution_tests.rs` compares about 2,000 results with the ones of Rust, or of the C library for `asinh`, `acosh` and `atanh`, for NaN, the infinities, `-0.0` and the limits too. Page for users: `docs/std-api/math.md`. Example: `examples/data/math_functions.liy`.

## `vec.sort` (#571, #649, #707)

- `sort` is a merge sort in Liyana. `sort_fours` brings each 4 elements in order, and `sort_merge` merges each two neighbors of one width. Both read one list and write another, and the lists take turns. No branch depends on the result of `less`: the result chooses an index.
- Up to 512 elements, the second list has the size of the first one. A program sorts short lists often, and this way has the fewest steps.
- `sort_long` sorts more elements with room for half of them. It sorts each half in turns between the list and the room, so that the first half ends in the list and the second one in the room. The last merge fills the list from its end. It writes at `i + j`, so it never writes an element of the first half that it did not read yet. The number of steps of a half says whether it starts in the list or in the room; in one of the two cases, the second half is copied to the room first.
- A list that nothing else uses is changed in its own memory: `let mut items = v` moves it, and the check of the owner at the first write copies a list with another owner. So the caller's list never changes, also when `less` panics.
- A `less` that contradicts itself loses no element. The merge from both ends notices it, because one side then takes more than its share, and starts again from one end.
- Tests: `exec_vec_sort_*` in `tests/execution_tests.rs` (lengths 0 to 100 and around 512, 1,024 and 2,048, compared with a simple stable sort), `a_panic_in_the_comparison_of_a_*` in `tests/memory_management_tests.rs`, and `a_sort_asks_for_half_of_a_list_and_copies_only_a_list_in_use` in `tests/memory_count_tests.rs`. Measurements: [step H of the speed plan](../../prod-readiness/rust-speed-plan.md#the-next-steps).

## Std Essentials: Secure Random, Assertions (REL-T7, #498)

- `std.rand` gains `secure_bytes`, `secure_int` and `secure_range` (`Result[_, RandError]`, `effects { rand }`). Their intrinsics (`aic_rand_secure_*_intrinsic`) are bound in `INTRINSIC_BINDING_EXPECTATIONS` to `aic_rt_rand_secure_bytes` / `_int` / `_range`, lowered in `src/codegen/generator_io.rs` (`gen_rand_secure_*_call`, `wrap_rand_result`; error codes 1/2/3 map to `InvalidInput` / `Unavailable` / `Internal`). The runtime (`src/codegen/runtime/part01.c`) reads the OS generator through `aic_rt_os_random_fill`: `BCryptGenRandom` (Windows, linked with `-lbcrypt`), `getrandom` (Linux, `/dev/urandom` on `ENOSYS`), `getentropy` (macOS, FreeBSD, OpenBSD), `/dev/urandom` elsewhere. There is no PRNG fallback, and the test seeds do not apply. `aic_rt_crypto_fill_random` (behind `crypto.random_bytes`) now uses the same function; it used to fall back to the seeded PRNG, and always used it on Windows.
- `std.testing` (`std/testing.liy`) provides `assert`, `assert_eq`, `assert_ne`, the `_msg` forms and `fail`. `assert_eq[T: AssertValue]` prints both values; `AssertValue` is implemented for the integer and float types, `Bool`, `Char` and `String`. The report format is documented in `docs/std-api/testing.md`.
- Time limit of a test (`--timeout`): `src/test_program/run.rs` runs every program of `liyana test` and `liyana coverage`. Two threads read what the program writes, and the runner waits for the end of both outputs until the deadline; so it needs no polling for a program that ends in time. An attribute or property test keeps its text in the mock buffers of `runtime/part01.c`, where the runner cannot see it: `aic_rt_mock_stop_over_limit` ends the program at the same 64 MiB, with exit code 72 and a message, and the runner takes both together as the sign. `RunSettings` carries the limit and the recorder of `liyana coverage` to the three runners. Tests: `tests/test_time_limit_tests.rs`. Example: `examples/test/endless_loop.liy`.
- Test runners: `test_harness::parse_assertion_failure` reads the report from a failed test's output into `HarnessCase.assertion` (`liyana test --json`).
- Compiler fixes found on the way:
  - Trait-bound method calls (`v.show()` with `T: Show`) failed with `E1228` in any file with a `module` line: `find_trait_bound_method` looked the current function up by its `module::name` key in the bare-name map. It now uses `fn_sig_for_key` and `lookup_trait_info`.
  - `Char` receivers were missing from codegen's `method_receiver_type_name` (`E5012` for `impl Trait[Char]` methods).
  - `Ok(())` and any `()` payload built by `gen_variant_constructor` emitted a `void` slot that clang rejected; unit payloads now use the `i8 0` slot the other variant builders use.
  - A resource local (`Map`, `Set`, file handle, ...) moved into a returned struct or enum (`Holder { m: m }`, `Ok(Holder { m: m })`) was closed at function exit, so the caller got an empty map. Tail and `return` move-marking now runs when the returned type contains such a resource (`type_contains_explicit_drop`), not only when it is one.
  - Panics inside functions of other modules printed a line and column of the entry file. Now they name their own file (`src/codegen/panic_place.rs`).
- Tests: `tests/std_essentials_tests.rs`; unit tests for the report parser in `src/test_harness.rs`.
- Examples: `examples/crypto/secure_token.liy`, `examples/test/std_testing_asserts.liy`; `examples/e7/test_framework/tests.liy` now imports `std.testing` and passes `liyana check`.

## Comments and Examples of Std (#534)

- `scripts/ci/std_doc_coverage.py` (`make std-doc-check`) finds declarations of `std/*.liy` without a comment, and lines with placeholder text (`PLACEHOLDER_RE`). `scripts/ci/std_doc_placeholders.json` had the number of placeholder lines for each unfinished module. It is empty since #572, so every such line is an error. `--update` never adds one.
- When you add a function to `std`, write a real comment with its edge cases and an example. The gate refuses placeholder text, and a test fails without the example.
- `tests/std_doc_examples_tests.rs` runs each `## Example` of all modules, which `finished_modules!` lists, also those of the methods in an `impl` of a type. A method of a trait and a `pub(crate) fn` need no example. It puts the examples with the same imports into one program, and each of them prints when it begins and ends. So an example that panics, or that leaves early through `else { return }`, fails with its name. It also tests the gate.
- The rules for the text are in `docs/std-api/index.md` ("Comments in std").
