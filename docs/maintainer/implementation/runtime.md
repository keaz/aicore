# Implementation Notes: Runtime

*For the maintainer of AICore.*

The C runtime: memory, threads, handles, files and panics. The [index](../ai-agent-implementation.md) has the other parts.

## Heap Memory (MEM-T2, #470)

User-facing rules: `docs/reference/memory.md`. The module documentation of `src/codegen/generator_memory.rs` states the lowering rules next to the code.

**Blocks.** Every heap block of the runtime has a 16-byte header in front of its data (`AicRtBlock` in `src/codegen/runtime/part01.c`): the reference count, then one word that a `Vec` buffer uses for the number of initialized elements (`meta.committed`) and a type-erased box for its routines (`meta.ops`). A count of -1 marks static data: a string literal is emitted as `{ i64 -1, i64 0, [L x i8] }`, and retain and release ignore it. A count below -1 marks a block that several threads can see, see [Values Between Threads](#values-between-threads-trait-t8). Inside the runtime `malloc`, `calloc`, `realloc` and `free` are macros for counted blocks. Memory that libc or another library allocated must go back through `aic_rt_sys_free`.

**Enums (#568).** `src/codegen/enum_layout.rs` decides how an enum lies in memory. The generator does not see it: it writes an enum as `{ i32 number, payload of variant 0, payload of variant 1, ..., drop flag }`, and `share_payloads` translates each `extractvalue`, `insertvalue` and `getelementptr` with a field of an enum at the start of `finish()`. After that, `type_names::text_of` has the fields in memory.

- Make an enum only with `Generator::push_enum`. It sets the number first and then at most one payload.
- Ask for the number before you read or change a payload, also for a payload that would be empty. The payload of another variant has the same bytes.
- No code may take the address of the number. Load the enum, or store a whole one.
- Every enum has a name (`%type.<checksum>`), also a small one, because the translation finds enums by it. The checksum covers the whole layout, not only the fields: `Option[Int8]` and `Result[Int8, ()]` have the same fields and different places.
- An access has a line of its own, with two spaces in front. `translate` stops with an internal error when it cannot follow the path to a field of an enum.
- An enum such as `Option[Box[T]]` has no number: the address in its payload shows the variant. Only a place that a panic left empty has no address, so call `panic_if_empty_payload` before such a payload goes into an enum. When a condition decides whether there is a payload, choose each field with a `select` of its own (`payload_or_empty`): LLVM 18 does not look through a `select` of the whole value, and a loop then asks twice at each step if there is another element.
- `aic cost` and the cost model read the code with a field for each variant (`EnumStorage::FieldPerVariant`), because they follow the parts of a payload.
- A payload moves together with the enum around it (`path_of_fields` in `src/ownership.rs`), or out of the address that a pattern has in its own arm. So `take_from_place` never takes a part out of an enum, and `part_at` stops with an internal error when a path goes into one.

**Small blocks (#618).** `src/codegen/runtime/small_blocks.c` allocates blocks of up to 512 bytes with their header. Its first comment has the design: pages of 4 KB with blocks of one size, a pool of pages for each thread, a list for blocks that another thread ends, and chunks of pages that go back to the system.

- Only the macros for counted blocks use it (`aic_rt_small_*` in `aic_rt_block_try_alloc`, `_calloc`, `_realloc` and `aic_rt_block_free`). `aic_rt_sys_*`, the memory of the runtime for itself, stays with the system.
- The compiler passes `AIC_RT_SMALL_BLOCKS`, but not with `--system-allocator`. The self-host compiler does not pass it, because it uses the runtime without this file. `AIC_RT_HAS_SMALL_BLOCKS` is also not set with `--check-leaks` or a sanitizer, on Windows and on WebAssembly. Then the same names are macros for `aic_rt_sys_*`.
- About a page of another pool, a thread reads only `pool` and the size of the blocks, and only while it has a block of that page. Everything without a pool, and the list of pools, belongs to `aic_rt_pages_lock`. No code of a program runs while a thread has this lock.
- A thread keeps no block that it does not use next, because nobody else can reach the blocks in `borrowed`. A thread that looks for blocks of one size takes at most as many as a page has, and leaves the others in `sorted` of their own pool. So a block without a user is always in its page, in `returned` or in `sorted`, and a pool gets all of its blocks back.
- A child after `fork` runs no code that allocates before its `exec`, so no lock stays closed in it.
- `tests/runtime/small_blocks.c` tests it alone, also with ThreadSanitizer. `make memory-soak` and the normal builds of `make memory-fuzz` test it in programs.

**Two layers.** They are independent, and a value can need both.

- *Counted layer*: `String`, `Bytes`, `Vec`, closure environments and `dyn` boxes. `type_has_shared` is true for every type that holds one, and for every type of the resource layer.
- *Resource layer*: handles, futures, and user types with a `Drop` impl. They have one owner and are not counted. See [Handle Ownership and Last Use](ownership.md#handle-ownership-and-last-use-mem-t3-471).

**Ownership of values in generated code.**

- `gen_expr` returns a value that is valid until the innermost `DropScope` ends: borrowed from a place, or an owned temporary registered with `temp_value`.
- Whoever keeps a value takes it with `own_value`, which hands over a temporary, takes a value out of the place it moves from, or adds a reference. Use `own_operand` when every operand of the expression is already evaluated: it can also take the last use of a variable that another operand reads. Never call `own_value` on a new owned value that was not registered: it would add a second reference, which nobody releases.
- Code that runs conditionally or repeatedly is generated between `open_region` and `close_region`. Coerce the result to the slot's type before `close_region`.
- `MemCtx::empty_slots` has the locals whose value moved away on every path to this line; no code is written to release them. A region keeps the set from before it, and only slots that are in both sets are empty after it. A `match` arm with a guard has a third path, the one with a false guard, so `branch_on_guard` also takes the slots out that the guard filled. The arms are generated in the order of the text, because a false guard leads to a later arm: code must never be generated before a guard that leads to it.
- A call result is owned by the caller. A function owns the parameters that it takes and borrows the others, see [Borrowed Parameters](ownership.md#borrowed-parameters-mem-t9). Runtime functions and `extern "C"` functions borrow their arguments. `&mut self` is a pointer and is not counted.
- `operand_hazard` marks an operand that is followed by one that can assign to a local: it needs a reference of its own.
- In an `async fn`, temporaries live in frame slots that are zero unless they own a value, so dropping a suspended frame releases all of them. Clear the slot when the value is handed over.
- A poll function starts from its first line each time, so a register or stack slot from before an `await` is empty after it. Generate code as if there was no `await`: `keep_over_suspensions` (`src/codegen/async_keep.rs`) reads the finished text and moves the registers and slots that are needed again to the frame. It reads the type of a register from its instruction (`result_type`); an instruction that it does not know is `E5020`, so add a new kind there. Nobody releases these slots. A value that has to be released when a suspended future is dropped needs `alloc_binding_slot`: its type is in `spill_types`, which the drop function of the frame and `async_frame_ops` (another thread) read. `a_future_that_is_dropped_while_it_waits_releases_its_temporaries_once` drops a future at every place where it waits; add new forms of temporaries there.
- `gen_expr` returns `None` after an expression that leaves (`return`, `break`, a `match` whose arms all return), with `fctx.terminated` set. Pass the `None` on; do not write more lines or report an error.
- A scope ends with its temporaries (newest first), then its locals in reverse lexical order. One release per value covers both layers.

**Glue.** `memory_glue(kind, ty)` emits `@aic_mem_retain_N`, `@aic_mem_release_N`, `@aic_mem_share_N` and `@aic_mem_hand_over_N` once per type. `share` makes a second owner of a value, also of the handles in it. `hand_over` prepares a value in its slot for another thread. `elem_ops_operand` gives the runtime the four routines for `Vec` elements, and `box_ops_operand` those for a type-erased value (map values, channel payloads, mutex values, `Arc`, closures of threads), together with its size. `@aic_mem_retain` and `@aic_mem_release` change the count of a block in generated code (`push_inline_count`), so LLVM can remove a copy whose end it sees; the last release goes to the runtime. `count_in_runtime` sends every change there for `--check-leaks`, AddressSanitizer and wasm builds.

**Empty places.** Code that takes a value out of a place writes zero there, and a panic can end the function before the place gets its new value. `drop` methods and locks can read that place. So each read of the pointer in a `Box`, a closure or a `dyn` value goes through `panic_if_empty` (`src/codegen/generator_box.rs`), or `push_panic_if_empty` in a function that the compiler makes. A new kind of value whose zero cannot be read needs the same check.

**`Vec` buffers.** A buffer owns its first `committed` elements, whatever length the values that share it have. `committed` replaces the former frontier table: a value whose length equals it may write the next slot in place. An element that leads back to that buffer (a closure that captures the vector, a `dyn` value with it in a field, a struct with a `Vec` of its own type) would make the buffer keep itself alive, so `emit_hold` marks a buffer (`AIC_RT_VEC_HELD`, a bit of `committed`) before a heap block refers to it, for element types that can do this (`type_has_self_holder`): in `emit_owned_box`, in the `hold` routine of `AicRtElemOps`, for a place inside an element or a box, and for a value that goes through a reference, because the caller can have lent such a place. A shared buffer with the mark is copied before an append. Code that stores a value in a heap block in a new way must call `emit_hold` too. A front-removal view stores its offset in the upper bits of `cap` (`AIC_RT_VEC_CAP_MASK`), so the base buffer can be found for retain and release. `aic_rt_vec_element_mut` makes a buffer unique before an element is changed.

**Elements in generated code.** Use the functions of `src/codegen/generator_element_access.rs` for elements of a `Vec` and bytes of a text, and not the runtime directly: `read_vec_element`, `own_vec_element` (the address for a write; null when the index is out of bounds) and `vec_push_call`. Each makes one function for a type of element, `@aic_mem_vec_read_N`, `@aic_mem_vec_own_N` and `@aic_mem_vec_push_N`, which LLVM puts in the place of its call.

- A write in place asks `aic_mem_own` first. Storage with a second owner goes to a copy in the runtime, on one thread or on several. Elements that own something also need `committed` to be equal to the end of the value, because the runtime ends the elements behind it before a write.
- A buffer with the mark `AIC_RT_VEC_HELD` or `AIC_RT_VEC_GIVEN` in `committed` is never equal to its end, so the runtime makes each change of it and notes the slot for the next unlock. Keep this comparison without a mask: `threads_use_the_elements_that_changed_under_a_lock` ends in a crash when generated code leaves the marks out.
- A local list that a loop writes remembers the answer (`src/codegen/owner_marks.rs`, #622): it gets a mark in a stack slot `%owner.tN`, and its writes call `@aic_mem_vec_marked_N`. The pass runs over the finished text of a function and follows the value through registers and stack slots. The mark goes away at each store to the local, each call that gets the value or an address of it, and each store of the value outside of the stack. An instruction that the pass does not know means no mark. It relies on two rules. Only a function changes a count (`aic_mem_retain` and the glue), and no other generated code does. Only stack slots hold values that they do not own (`emit_borrowed_box`), and never a heap block.
- The first write of a loop asks, and LLVM moves this turn in front of the loop, so the others do not even look at the mark (#652). For this LLVM has to see that the mark is set after each write. A write has three ways: the short one, the question, and the call of the runtime. The pass sets the mark once more where they meet, behind the check of the index (`checked_label`). This store changes nothing, because each of the three ways has set the mark already. So a loop that writes nothing still asks nothing. Lists whose elements own something do not get the store, because the runtime can refuse the mark for them. A mark that goes away inside of the loop stays a question in the loop.
- With `count_in_runtime` the runtime checks each mark (`aic_rt_vec_element_marked`), and a wrong one ends the program with `wrong_owner_mark`. With `--count-every-copy` there are no marks, so each write asks.
- `push` needs the same for all types of element, and room. Element types with `type_has_self_holder` always go to the runtime, which marks buffers first.
- The functions change neither who owns the read value nor how a wrong index panics: the caller still makes the panic with its text and place, and shares the value.
- When the element owns nothing, the call of the runtime works on copies of the slots (`SlowCall`). Then no address of the `Vec` leaves the function, and LLVM keeps it in registers. Elements that own something can run a `drop` method that panics, so there the runtime changes the slots of the caller.
- `count_in_runtime` sends all of them to the runtime too. So `--check-leaks`, `--asan` and `--count-memory` do not run this code. The normal builds of `make memory-fuzz` and `tests/element_access_tests.rs` do.

**Adding a runtime function that takes or returns a shared value.**

1. Borrow the arguments. To keep one after the call, copy it or add a reference (`aic_rt_retain`, `aic_rt_vec_retain`, or the hand-over functions when another thread gets it).
2. Return new storage: allocate with `malloc` (the macro) or `aic_rt_string_clone`. Do not test for `NULL`: [the allocator ends the process](#running-out-of-memory-and-stack-mem-t15). Never return a pointer into an argument, a static buffer or memory from libc.
3. Set every out pointer to `NULL` first (`AIC_RT_CLEAR_OUT(out)`). On failure it must be `NULL` or a valid block, because the generated code releases it either way.
4. Mark an array that becomes a `Vec` with `aic_rt_vec_adopt(ptr, len)`.
5. In the lowering, register the result with `temp_value`, or build an `Option`/`Result` with `select_result` or `wrap_option_with_condition`, which take an owned payload. When the result can alias an argument or an element of a container, use `wrap_borrowed_option` or `share_value`. Release or register every out string that is not returned.
6. A table that stores typed values must release them with `aic_rt_box_release` when the entry is removed, replaced or closed. If nothing can close it, release it in `aic_rt_release_process_values`.
7. Run a program that uses the function, on its success and failure paths, with `--check-leaks`.

A handle of a runtime table is `(use << 32) | (index + 1)`, so a stale handle does not reach the object that took over its slot. See [Runtime Tables and Threads](#runtime-tables-and-threads-mem-t13).

**Checking runtime.** `aic run --check-leaks` compiles the runtime with `AIC_RT_CHECK_LEAKS=1`. It keeps a list of live blocks, holds freed blocks back for a while, and stops with `memory_error_detected` on a double release, a use after free or a write after free. `AIC_LEAK_TRACE=1` lists live blocks and `AIC_LEAK_STATS=1` prints allocations and peak use. `scripts/ci/leak-gate.py` (`make examples-leak-check`) runs every example this way; its `LEAK_ALLOWLIST` is empty and stays empty. The gate runs each program once more without the option and once in the reference build (`--count-every-copy`), and compares the output, which finds a plain read of a released block and a wrong borrow; `NOT_COMPARED` lists the programs whose output changes from run to run. At exit the runtime also names the resources that no owner closed (`open_handle_detected`), because an empty map holds no heap block; ids that went through `aic_rt_handle_detach` are left out.

**Counting runtime.** `aic run --count-memory` and `aic build --count-memory` compile the runtime with `AIC_RT_COUNT_MEMORY=1`. User-facing rules: [Counts of Memory Operations](../../reference/memory-counts.md).

- The counters, the report and all their helpers are one block in `part01.c`, before the allocator. The places that count are calls of `aic_rt_count` and its helpers, which are empty macros in every other build. So a normal runtime has no code, no data and no names of them (`a_built_program_writes_its_report_and_a_normal_one_has_no_counters`).
- `count_in_runtime` sends each `retain` and `release` of generated code to the runtime, as for `--check-leaks`. Generated code therefore counts nothing itself, and nothing is counted twice. The one operation that only generated code sees is the detach of a `Box`: `src/codegen/memory_counts.rs` adds a call of `aic_rt_count_detach` to `@aic_mem_box_own_*`.
- The names of the operations and their meanings are those of the cost model (epic #575). So memory that the runtime asks for with `aic_rt_sys_*` is an `allocate` too, and `bookkeeping` says how much of `allocate` that is. A new one needs a line in `AIC_RT_OPERATIONS`, in the schema and in the document.
- In a counting build, `memcpy` in the runtime is a macro that counts a `copy`, unless the size is a constant. Use `aic_rt_copy_value` for one element or the contents of a box: its size comes from the type, so it is no `copy`. A function that copies a part of any size in steps of a constant size, such as `aic_rt_copy_text`, calls `aic_rt_count_copy` itself.
- Code that gives a sole owner a larger block with `malloc` and `free` calls `aic_rt_count_as_reallocate(bytes, 0)`, so that this is a `reallocate` and not an `allocate`. When a release ends the old block, the second argument is 1 and the call comes before that release.
- **Places.** `CountedCode::llvm_ir` in `src/codegen/memory_counts.rs` takes the places from the debug information (`note_place`), so `CodegenOptions::debug_info` is on in a build that counts. Before a call it writes `call void @aic_rt_count_at(i32 N)`, once in each block of code and for each new place. `N` is the place in the table `@aic_count_places`; 0 is none. A function with a scope reads the place of its caller at its start and puts it back before each `ret` and `musttail call`. All other functions have no places, so their work belongs to the caller: the glue of a type, adapters, and the runtime.
- A panic skips the end of a function, so `aic_rt_catch_info` puts the place back. The thread of a task starts with the place that started it. Code that starts another thread for work of the program has to do the same.
- To give an operation a better place, call `note_place` in the generator. This also gives a debugger the better place.
- All threads add to the same atomic counters, one table for each place. The report exists from the start of the program with `interrupted`; the last `atexit` handler replaces it.
- **Growth of a vector.** `vector_growth` in the report has counters of its own (`AIC_RT_GROWTHS`), so no `aic_rt_count` depends on it. A function that adds elements or asks for room calls `aic_rt_growth_starts` before it asks for another buffer. `aic_rt_vec_try_resize` counts a `resize`, and `aic_rt_growth_moves` all other ways, at the place that knows whether the value has the only reference. `aic_rt_growth_reason` has the conditions of `aic_rt_vec_can_resize` in the same order: change both together. The address before and after `realloc` is compared and never written to the report. All of this, also the field `gets_elements` of `AicVecParts`, is only in the counting runtime. `make memory-counts` does not read it.
- `src/count_memory.rs` writes the description of the build into the program (`CountedBuild`), and tells the user of `aic run` when a report is not complete. The program gets the path of the report in `AIC_COUNT_MEMORY_OUTPUT` and removes the variable, because a program that it starts can count too.
- Test switch: `AIC_TEST_COUNT_OVERFLOW` starts each counter just below the largest number.
- Tests: `tests/memory_count_tests.rs`. They have the exact counts of small programs. When a change of the compiler or the runtime makes a program cheaper, correct the numbers there.

#### Limits for the memory of a test

`#[allocation_limit(N)]` compares `N` with a report of the counting runtime. User-facing rules: [Memory](../../reference/memory.md#allocation_limit).

- `src/allocation_limit.rs` has the attribute, the codes `E1387` to `E1389`, the sum of a report and the messages. `validate_allocation_limit` in `src/parser.rs` finds the wrong ones.
- `build_programs` in `src/attr_test_runner.rs` puts the tests with a limit into a program of their own, with `RunSettings::count_memory`. Each run writes its report into the folder of the program (`CaseProgram::memory_counts`). `with_limit` puts the result of the test and the limit together.
- Work of the runner must not count. What it adds to the text of the file has no scope in the debug information, captured output and mocked input use `aic_rt_sys_*`, and a test that returns a `Result` ends its count with `aic_rt_count_end` before the runner looks at the result.
- The places are those of the file on disk, although the runner changes its text (`src/codegen/debug_info.rs`).
- Tests: `tests/allocation_limit_tests.rs`. They have exact numbers, which must be the same on macOS and Linux.

**Library artifacts.** `add_library_memory_fallback` (`src/codegen/mod.rs`) gives `obj` and `lib` modules weak definitions of the counting functions they call, like the panic fallback. A failed allocation ends with the same message and exit code there. A change of the header must change `LIBRARY_MEMORY_FALLBACKS` too.

**Self-host.** The frozen compiler in `compiler/aic` links this runtime and never releases anything. The functions it calls keep their signature and still borrow their arguments (`aic_rt_vec_push`, `aic_rt_vec_get`, the `aic_rt_string_*` functions it uses).

Verification: `tests/memory_management_tests.rs`; `debug_runtime_detects_misuse_of_counted_blocks`, `lexical_drop_releases_strings_in_reverse_lexical_order` and `trait_drop_releases_are_lifo_and_drop_runs_for_the_owner` in `src/codegen/tests.rs`; `exec_object_artifact_with_shared_values_links_without_the_runtime` in `tests/execution_tests.rs`; `run_check_leaks_*` in `tests/e7_cli_tests.rs`; `make examples-leak-check`. Example: `examples/core/constant_memory.aic`.

## Memory Gates (MEM-T14)

What each gate finds, how to work with a failure, and the limits: [Memory gates](../../verification-quality/memory-gates.md).

- **Reference build.** `aic run --count-every-copy` (hidden) calls `Ownership::count_every_copy` before code generation. Parameters that are only used get the mode `Count` (the callee has a copy of its own), and `borrows_value` and `type_is_transferable` in the code generator refuse every borrow and every last use. Values that hold a channel or a lock are the exception, because a program can see when their last copy goes: they work as in the normal build. A new result of the analysis that saves a count has to be turned off for this build too, or no gate can find a mistake in it.
- **Sanitizers.** `RuntimeInstrumentationOptions` has `check_leaks`, `asan` and `tsan`. `add_function_attribute` gives every generated function the attribute that clang needs to instrument it. Functions that the generator writes in another form than a line that starts with `define ` would not be checked.
- **`aic run` and `aic test`** start a small shell for their programs (`src/program_guard.rs`). The shell waits for the end of a pipe that only `aic` holds, and stops the programs then, so a killed `aic` leaves no program behind. Start each program of a user with `Program::start`: the program tells the shell its process id before its first instruction.
- **Gate scripts.** `scripts/ci/example_programs.py` has what all gates share: which examples run, one scratch folder and one process group for each run, time limits, and the compiled runtime. `leak-gate.py`, `sanitizer-gate.py` and `memory-fuzz.py` use it. `memory-soak.py` runs one server program for a long time and compares its memory; the server is `benchmarks/memory/soak_server.aic`. `memory-speed.py` counts the instructions and cycles of the programs in `benchmarks/memory/speed/`, and `program-speed.py` those of the pairs of programs in `benchmarks/speed/`, one in AIC and one in Rust. `speed_gate.py` measures and compares for both, and `memory_speed_tests.py` and `program_speed_tests.py` have the tests. When you add or change such a program, change its text in `outputs` of `benchmarks/memory/speed.json` or `benchmarks/speed.json` too, and make new baselines. `memory-counts.py` compares the memory operations of these and of the programs in `benchmarks/memory/counts/` with `benchmarks/memory/counts.json`. A change of one of these programs, of the compiler, the runtime or `std` that changes the counts needs `make memory-counts-update` in the same commit, with the reason for each count that rose. `ownership-gate.py` compares the ownership reports of the same programs with `benchmarks/memory/ownership/`, and with `--against` also the modules of `std` with those of an older commit. A change that makes a function do more needs `make ownership-update` in the same commit. It reads the JSON of `aic diff --ownership`, so a new `kind` there needs a text in `MEANINGS` and a decision in `can_stop`. `gate_report.py` has what the gates with a reviewed file share: the result, the warning, the report and the older commit. `exemptions.py` reads the exceptions with an end date for both, and `cost-summary.py` makes one table of the reports of all four gates about cost. `agent-tasks.py` gives the tasks in `benchmarks/agent-tasks/` to an AI agent and judges the answers; a change of a memory rule can need a change of a task. A wrong answer, a broken task and a broken harness are different outcomes: before the script calls an answer wrong, the right answer of the task has to pass. `agent_task_record.py` has the format of `run.json` and `results.json`. Both can become public, so a new part of them needs an entry in `MANIFEST` or `TRIAL` that says which values fit, and `"unknown"` for what is not known. Raise `SCHEMA_VERSION` when the meaning of a part changes. `test_agent_tasks.py` tests all this with small scripts in the place of an agent. `agent-pairs.py` compares changes of whole projects in AICore and in Rust: `agent_pairs.py` reads the pairs in `benchmarks/agent-tasks/pairs/` and judges an answer, `agent_trial_tool.py` is the `./aic` and the `./cargo` of a trial, `agent_pairs_report.py` makes the page, `agent_runs.py` has what both scripts share, and `memory_limit.py` stops a program with too much memory in the same way on macOS and Linux. A change of the language or of `std` can need a change of the AICore side of a pair; then change the Rust side only if both still do the same. `AGENT` in `agent_task_record.py` and `MANIFEST` in `agent_pairs_report.py` say which values fit. After a change of the results or of the report, make the files in `benchmarks/agent-tasks/example/` again, or `test_agent_pairs.py` fails.

Verification: `runtime_compile_flags_include_the_thread_sanitizer`, `sanitizers_check_every_function_that_the_program_defines` and `borrowed_arguments_are_not_counted` in `src/codegen/tests.rs`; `a_program_ends_with_the_aic_run_that_started_it` and `run_refuses_two_sanitizers_at_once` in `tests/e7_cli_tests.rs`; the gates. Example: `examples/core/names_keep_their_value.aic`.

## Runtime Tables and Threads (MEM-T13)

User-facing rules and the lock order: [Objects and Threads](../../io-concurrency-runtime.md#objects-and-threads). The code is at the top of `src/codegen/runtime/part01.c` (`AicSlotHeader`, `AicSlotTable`).

**Slot table.** A table is a list of blocks with 64, 128, 256, ... slots. A block never moves and is never freed, so a pointer to a slot stays valid. Free slots are in a lock-free list, so taking and returning a slot is one step. The upper half of the list head counts the changes, which protects the compare-exchange from an old value. A handle is refused when the use counter in it is not that of the slot.

Pick one of two protocols for a new table:

| Protocol | For | Calls |
|---|---|---|
| One thread at a time | objects whose calls only work in memory: maps, buffers, payloads, `Arc` | `aic_rt_slot_lock`, `aic_rt_slot_unlock`, `aic_rt_slot_close_locked`. The user count in the state of the slot is the lock, so one compare-exchange checks the handle and takes it. |
| Counted users | objects whose calls can block: files, processes, sockets, TLS streams, async operations, tasks, channels, locks | `aic_rt_slot_enter`, `aic_rt_slot_leave`, `aic_rt_slot_close`. The check and the count are one atomic step. The last thread that leaves a closed slot releases the object and calls `aic_rt_slot_put`. An object that needs one, has a lock of its own. |

- Use the `AIC_RT_USE_...` macros (`AIC_RT_USE_MAP`, `AIC_RT_USE_SOCKET`, ...) where they exist: they leave the slot at every way out of the scope. Never keep a slot pointer after that.
- A slot that is not open belongs to one thread (the one that took it, has it as a spare slot, or left it last), which changes `state` with a plain load and store. Every other thread, also one with an old handle, changes `state` only with a compare-exchange from a value that is open for its handle. ThreadSanitizer does not find a mistake here, because all accesses are atomic. `stale_handles_do_not_disturb_a_slot_that_opens_at_the_same_time` (`src/codegen/tests.rs`) does.
- A slot lock is not recursive. While one is held, run no code that can close or open an object of the program: release the old value (`aic_rt_box_release`) after the unlock. Making a second owner of a value and handing it over with `AIC_RT_SHARE` are allowed, because they run no code of the program. `AIC_RT_SEND` can run a `drop` method. The `eq` and `cmp` of map keys run under the lock too: a key cannot hold a handle, so they do not reach the map.
- Do not wait for a socket, a process, a task or a timer with a lock.
- `AIC_RT_ID_TABLE_INIT` is for ids that `std` also gives out as `UInt32` (processes, tasks, channels, payloads, `Arc`): 12 bits for the slot and 18 for the use counter. A slot after the first 4,096 has the full handle with bit 61 (`AIC_RT_ID_LONG`) as its id, which does not fit into a `UInt32`. `aic_rt_id_of_handle` and `aic_rt_handle_of_id` convert. A stale id is recognized until its slot was used 262,144 times more.
- Every thread changes the free list of a table, so a change for each object would make threads wait for each other that share nothing. For maps, buffers and payloads, a thread has up to 32 free slots for itself (`AicSlotSpares`). The free list of such a table holds groups of 16, and one step moves a group. So a thread never walks through slots that another thread used last, which made channels with many senders and receivers slower than one step for each message. New slots come in groups of 16 too, so that neighbors belong to one thread. `threads_that_share_no_object_do_not_meet_at_the_free_slots` (`src/codegen/tests.rs`) counts the changes of the list. A table with a limit, such as `Arc`, cannot have spare slots, because they would count as used. A new kind of thread that runs AICore code has to call `aic_rt_conc_slots_thread_ends` at its end.
- The slots of channels and locks start at a line of the cache (`AIC_RT_CACHE_LINE`), because different threads write to neighbors all the time. A lock needs 256 bytes for that instead of 184, and a channel 384 instead of 264. In the slot of a channel, everything that each `send` and `recv` writes is in the first line: the state, the mutex, and the length and head of the queue. A `_Static_assert` keeps it so. In two lines, one sender and one receiver on two cores need three to five times as long when many messages are in flight.

**All variables of the runtime.** Every `static` variable that is not `const` is in this list. Add a new one here with its reason. *Once* means that `pthread_once` writes it before the first read.

| Variables | Why they are safe |
|---|---|
| `aic_rt_maps`, `aic_rt_buffers`, `aic_rt_fs_files`, `aic_rt_procs`, `aic_rt_conc_tasks`, `_channels`, `_mutexes`, `_rwlocks`, `_payloads`, `_arcs`, `_atomic_ints`, `_atomic_bools`, `aic_rt_conc_tls`, `aic_rt_net_sockets`, `aic_rt_net_async_ops`, `aic_rt_tls_streams`, `aic_rt_tls_async_ops` | Slot tables, atomics only. The slots follow a protocol above; the value of an atomic is atomic, and those of a thread-local belong to one thread each. |
| `aic_rt_map_spares`, `aic_rt_buffer_spares`, `aic_rt_conc_payload_spares`, `aic_rt_releases`, `aic_rt_vec_changes`, `aic_rt_walks`, `aic_rt_equals`, `aic_rt_exposed_maps`, `aic_rt_json_last_error_*`, `aic_rt_json_calls` | One for each thread (`_Thread_local`). |
| `aic_rt_argc`, `aic_rt_argv` | Written once by `main`, before any thread starts. |
| `aic_rt_signal_mask*`, `aic_rt_signal_registered` | Lock `aic_rt_signal_lock`. The only signal handler of the runtime does nothing: a program reads signals with `sigwait`. |
| The environment of the process (`getenv`, `setenv`, `environ`) | Lock `aic_rt_env_lock`. Use `aic_rt_env_read` or `aic_rt_env_copy`, not `getenv`. The lock is held for each `fork`. |
| `aic_rt_leak_head`, `_sequence`, `_live_bytes`, `_peak_bytes`, `_report_registered`, `aic_rt_quarantine*` | Lock `aic_rt_leak_lock`. |
| `aic_rt_leak_report_disabled` | Atomic. |
| `aic_rt_shared_owners`, `last_number` in `aic_rt_drop_flag_share` | Lock `aic_rt_shared_owner_lock`. `aic_rt_shared_owner_count` is atomic. |
| `aic_rt_mock_*` | Lock `aic_rt_mock_lock`. |
| `aic_rt_rand_state`, `aic_rt_tls_warned_insecure`, `aic_rt_fs_async_shutdown_requested` | Atomic. |
| `aic_rt_json_has_limits` | Atomic. It is 1 after the limits for JSON have their values. |
| `aic_rt_fs_file_table_limit`, `aic_rt_proc_table_limit`, `aic_rt_conc_*_limit`, `aic_rt_fs_async_op_limit`, `aic_rt_net_table_limit`, `aic_rt_net_async_*_limit`, `aic_rt_tls_*_limit`, `aic_rt_json_*_limit`, `aic_rt_tls_init_ok`, `aic_rt_net_winsock_ready` | Once. |
| `aic_rt_conc_scopes` | A slot table of ids. The list of tasks, `closed` and `error` of a scope have the lock of the scope; `cancelled` is atomic. |
| `aic_rt_conc_task_count`, `aic_rt_conc_thread_count`, `aic_rt_fs_async_count` | Atomic. |
| `aic_rt_conc_tl_key`, `aic_rt_conc_tl_key_error` | Once. |
| `aic_rt_net_async_queue`, `_queue_head`, `_queue_tail`, `_queue_len`, `aic_rt_net_async_workers`, `_workers_started`, `_worker_count`, `_shutdown_requested` | Lock `aic_rt_net_async_queue_mutex`. |
| The non-blocking mode of a socket (`nonblocking_users`, `nonblocking_before` in its slot) | Lock `aic_rt_net_nonblocking_mutex`. |
| Every `pthread_mutex_t`, `pthread_cond_t`, `pthread_once_t`, `atomic_flag` | Made for several threads. |

The reference counts of heap blocks and the way of a value between threads: [Values Between Threads](#values-between-threads-trait-t8).

Verification: `exec_tasks_use_maps_sets_buffers_and_files_at_the_same_time` and `exec_stale_ids_are_refused_after_their_slot_is_used_again` in `tests/execution_tests.rs`, and the example `examples/io/maps_in_threads.aic`.

## Values Between Threads (TRAIT-T8)

User-facing rules: [Values that cross threads](../../reference/memory.md#values-that-cross-threads). The code is in `src/codegen/runtime/part01.c`, section "Values that leave their thread", and in the `hand_over` functions of `src/codegen/generator_memory.rs`.

**Counts.** `AicRtBlock.count` has three ranges:

| Count | Meaning | Change |
|---|---|---|
| 1 and more | References of one thread | Plain load and store, in generated code |
| -1 (`AIC_RT_COUNT_STATIC`) | Static data, and boxes on the stack | Never |
| `INT64_MIN + references` (`AIC_RT_COUNT_SHARED`) | A block that several threads can see | Atomic, in the runtime |

- `push_inline_count` tests `count > 0` and changes it. All other cases take the slow path. The load and store are `unordered` atomics: they cost nothing, LLVM still removes pairs of them, and ThreadSanitizer knows that another thread can change the count of a marked block.
- A marked block with one reference has one owner again, and that owner has seen what all others did (`ACQUIRE`). `aic_rt_is_unique` and `aic_mem_is_unshared` only ask this. `aic_rt_own` and `aic_mem_own` ask it before a change, and give the block a plain count, because a marked block must not hold a plain one. Call these two only for a block that you own and that is in no block of somebody else. `take_from_cells` asks all boxes on the way to a value, so it uses the first two, from the outside in.
- The decrement of a marked count is `ACQ_REL`, not a release with a fence, because ThreadSanitizer does not know fences.

**One walk, several modes.** Every hand-over function takes the mode as its last argument (`HandOver` in the generator has the first two, and the locks of the runtime use the others):

- `AIC_RT_SEND` (0): one thread gets the value. A block with one owner goes as it is. A block with several owners gets a copy with references to the same parts, and the walk then goes on in the copy.
- `AIC_RT_SHARE` (1): several threads get the value. The walk marks each block. It stops at a block that is marked already, because everything in it is marked too.
- `AIC_RT_LOCK` (2): a guard ends (`aic_rt_conc_guard_end`). A block with one owner keeps its plain count, because the next guard changes it: `push(guard.value, x)` has two references for a moment, and with a shared count this would copy the buffer. Below a `Vec`, below a block with several owners, and from `AIC_RT_LOCK_DEPTH` on, the walk goes on as `AIC_RT_SHARE`.
- `AIC_RT_OWN` (3): a value came out of the table of payloads (`aic_rt_conc_value_move`). Its marked blocks without another owner get a plain count again, for example after a `read_lock`. It does not go into a `Vec`.

**An unlock looks only at what changed.** The elements of a `Vec` in a lock are marked, and the mark `AIC_RT_VEC_GIVEN` in `committed` says so. Its number counts the slots at the end that came later, and `aic_rt_vec_changes`, a list of 16 for each thread, has the other slots that changed. The next walk takes only these. Rules for code that changes a `Vec` buffer in place:

- New or removed elements at the end: `aic_rt_vec_set_committed`, never a plain write of `committed`.
- Another value in a slot, or an address in a slot for a later write: `aic_rt_vec_slot_changes`.
- Elements that move to other slots: `aic_rt_vec_forget_given` before it. The next walk then goes through all of them.
- A buffer that goes to another thread with `AIC_RT_SEND` loses the mark when the list has slots of it, because the list stays.

With `--check-leaks`, each walk also goes through the elements that it left out, with all they hold (`AIC_RT_EXPECT_SHARED`), and stops the program with `not_shared` when a block has a plain count. `threads_change_a_locked_value_in_turn` makes random changes of all kinds with it.

The walk ends early at static data. Below `AIC_RT_RELEASE_DEPTH` levels it uses a list instead of the C stack, so a long chain of values does not overflow it.

A block that the value holds more than once gets one copy (`aic_rt_walk_find_copy`). Without this, a value that joins two copies of itself again and again would need twice the memory for each step. The table has a box, or a `Vec` with elements that need a walk, under its address. The references to these blocks end after the walk (`aic_rt_walk_end`): the address stays taken until then, and no `drop` method runs during the walk. So `aic_rt_vec_hand_over` and `aic_rt_box_hand_over` may run `drop` methods before they return: call them without a slot lock in the mode `AIC_RT_SEND`.

| Function | Works on |
|---|---|
| `aic_rt_string_hand_over(slot, mode)` | the `String` in a slot |
| `aic_rt_vec_hand_over(slot, elem_size, ops, mode)` | the `Vec` in a slot |
| `aic_rt_box_hand_over(slot, mode)` | the block pointer in a slot: a `Box`, a closure environment or a `dyn` value |
| `aic_rt_box_contents_hand_over(block, mode)` | what a block holds, when the block itself stays with one owner |
| `aic_rt_map_expose(handle)` | the entries of a map, see [Generic Maps](types.md#generic-maps-trait-t7-483). Always `AIC_RT_SHARE`, because other handles can name the same map |
| `aic_rt_async_hand_over(frame)` | the frame of a future. Always `AIC_RT_SHARE`: a temporary in a frame can point into a block of another slot, so no block may move |

**Tables.** `AicConcValue` holds the value behind a lock (a payload) or an `Arc` in the slot itself (up to 64 bytes) or in a block. `aic_rt_conc_payload_store_value` and `aic_rt_conc_arc_new_value` take the value over, also when they fail: then they release it. `aic_rt_conc_payload_take_value` moves it out, and `aic_rt_conc_arc_get_value` makes a second owner. Nothing goes through JSON.

**Messages (#655).** A message goes from its sender into the queue of the channel, and from there to its receiver. So its value is copied once on each side, and no table is between them.

- `AicConcMessages` is the queue, a ring. All messages of a channel have one type, so the size and the operations are there once, and a place has only the bytes of the value. The ring starts without places and doubles when it is full, up to the capacity.
- A value above 64 bytes (`AIC_RT_CONC_VALUE_BYTES`) has a block of its own, and its place has the pointer. So nobody copies a large value while the channel is locked.
- `aic_rt_conc_send_value` owns the value, whatever the result is. It hands the value over before it locks the channel, because `AIC_RT_SEND` can copy blocks. A value that did not get in ends after the unlock, because its `drop` method can use the channel.
- `aic_rt_conc_recv_value` copies the value out under the lock. The rest of its work comes after the unlock.
- With the time 0 both do not wait, and return the statuses of `Full` and `Empty`. They read `len` and `closed` without the lock first, because a loop that polls would have the lock nearly all the time, and the other side would sleep for it. So these two fields are atomic, and only a thread with the lock changes them.
- When a channel ends, `aic_rt_conc_messages_left_drop` takes each message out of the ring before it runs `drop`. After a panic there, the way out ends the other ones.

**Channel selection (#731).** `select2` and `select_any` choose the probe order in `std.concurrent` and receive through the ordinary typed path. Once the probes find nothing, `aic_rt_conc_wait_pair` passes two ids on the stack and `aic_rt_conc_wait_any` borrows the contiguous handles of the receiver vector. The code generator checks the single-field layout.

- Each open channel has a list of interested selectors under its mutex. Registration checks the queue again under this lock, including queued values on closed channels. A send before registration is visible in the queue. A later send or close sets the selector's notification flag under its own mutex, even if the thread has yet to sleep.
- Each registration holds an entry in the channel slot until unlinking. Duplicates are separate links. A selector never holds its mutex while taking a channel lock. It unlinks all registrations before destroying its condition. Multiple readers can wake for one message, so each probes again and only a successful receive moves the payload.
- The deadline stays on the monotonic clock. Linux uses a condition with this clock. macOS and Windows take a relative time from it. AICore cancellation is cooperative. The POSIX wait also cleans up registrations if its host thread is cancelled.
- `tests/runtime/select_channels.c` arranges sends on both sides of registration and checks the lists on exit. `tests/runtime/channel_select_any.aic` checks the public results and cancellation. Replay the worker example with `AIC_CONC_STRESS_REPLAY='2717908993:0:select_many_receivers' cargo test --locked --test e8_concurrency_stress_tests -- --exact concurrency_stress_suite_is_replayable_and_within_budget`.

**Guards.** See [Channels and Locks](#channels-and-locks-mem-t16).

**A new way between threads** has to hand the value over before another thread can see it: use `emit_value_for_runtime` for a value and `gen_thread_entry` for a closure.

**A new type with storage** needs a case in `type_has_blocks`, `push_hand_over` and `push_share`.

Verification: `sending_*`, `an_arc_gives_its_value_to_threads_without_a_copy`, `a_change_of_a_shared_value_stays_in_its_thread`, `every_kind_of_value_can_cross_threads`, `threads_change_a_locked_value_in_turn`, `threads_take_values_out_of_boxes_that_they_share`, `a_value_that_left_a_lock_goes_into_another_one_after_a_change`, `an_unlock_costs_as_much_as_the_change`, `a_waiting_future_can_share_storage_with_another_thread` and `a_constructor_that_fails_returns_an_error_and_drops_its_value` in `tests/memory_management_tests.rs`; `a_lock_guard_gives_its_lock_back_once` in `tests/ownership_tests.rs`; `make test-tsan`; `make examples-tsan-check`. Examples: `examples/io/shared_values.aic`, `examples/io/lock_guard_invalid.aic`.

## Channels and Locks (MEM-T16)

User-facing rules: [Channels and Locks Close Themselves](../../io-concurrency-runtime.md#channels-and-locks-close-themselves). The code: `src/codegen/generator_shared_objects.rs`, `src/codegen/runtime/part03.c` and `part04.c`.

**Counted types.** `COUNTED_TYPES` in `src/ownership.rs` lists `Mutex`, `Receiver`, `RwLock`, `Sender` and the types of the [next section](#tasks-scopes-atomics-and-thread-locals-mem-t16). Their category is data, so the analysis allows copies. `is_counted_declared` checks the shape of the declaration, because a program can have a type with the same name; the generated code does the same in `counted_handle`.

- The value is the id. A copy calls `aic_rt_conc_{sender,receiver,mutex,rwlock}_retain`, and the end of a value calls `..._end` through `aic_rt_handle_release`. An alias (`HANDLE_ALIAS_BIT`) and id 0 do neither. The counts are atomics in the slot of the object, so an owner can go away on any thread.
- A struct literal is an alias, as for other handles, and so is a value whose field `handle` was written (`assign_at` in `generator_place.rs`). A type of the program with the name and shape of a std handle gets the same code, so this rule also keeps its values from ending an object of std. `std.concurrent` makes the owners: it creates an `IntChannel`, `IntMutex` or `IntRwLock` with one owner, `aic_conc_detach_intrinsic` makes the object counted with one owner of each kind, and `aic_conc_own_handle_intrinsic` turns the literal into that owner. So exactly one owner for each count, and only there.
- The last use of such a value hands it over when it is taken (`own_value`), so an element that leaves a `Vec` is not kept by the old `Vec`. A last use that only borrows does not end it (`borrowed_argument`): the channel or lock stays open to the end of the scope. The reference build of the memory gates does the same.
- A `Vec` that shares its buffer gets one of its own before an element with a channel or lock is removed (`aic_rt_vec_start_removal`, `AIC_RT_ELEM_LEAVES`). Otherwise the element would stay in the buffer for as long as the vector that no longer has it. Elements that are or hold a closure do not say what they captured, so there it can still happen.
- The runtime does not know whether the number in a lock is a payload id or a plain `Int`. `slot->counted` says so: only a counted object releases what it holds.
- `aic_rt_conc_channel_leave` and `aic_rt_conc_lock_leave` return the slot when the object is closed, its owners are gone and no thread is in it.
- The messages of a channel are released after its lock is free, because a `drop` method can use the same channel.
- **Who wakes whom (#619).** `AicConcSignal` is a condition with the number of threads that wait for it. A change of the slot calls `aic_rt_conc_wake_one` or `aic_rt_conc_wake_all`, which do nothing when nobody waits. An unlock of a mutex wakes one thread, and the next unlock wakes the next one. After a panic nobody takes the value, so nobody would wake the next one: then an unlock wakes all, as it does for an `RwLock`. A thread whose time is over looks at the slot once more, because the signal that came at the same moment was for it alone. `aic_rt_conc_wait` reads the clock before the first wait, so an operation that does not wait has no call for the time.

**Guards.** The field `guard_kind` of a `MutexGuard` has the type `GuardKind`, which the analysis treats as a type with one owner (`LOCK_RIGHT`). In generated code this enum has a hidden drop flag, the right to unlock:

| Flag | Meaning |
|---|---|
| 0 | Moved away or a second reference: the end does nothing. |
| 1 (`DROP_FLAG_SET`) | The end gives the value back and unlocks. `filled_guard` sets it for a new guard and for a new `value`. |
| -1 (`GUARD_EMPTY`) | The value moved out (`note_guards_emptied`): the end closes the lock. |
| above 1 | Shared with a second owner, as for other drop flags. |

`gen_guard_end_call` stores the value and calls `aic_rt_conc_guard_end`. `unlock_guard` is `aic_conc_guard_end_intrinsic`, which takes its argument. A plain `let g2 = g` in `std` would only be a second name, and the guard of the caller would end later.

**A new counted type** needs an entry in `COUNTED_TYPES`, in `counted_handle`, and in the leak report (`aic_rt_report_open_handles` in `part05.c`).

Verification: `each_value_of_a_channel_comes_once_and_ends_once`, `each_form_of_send_and_receive_has_its_result` and `a_panic_in_a_drop_leaves_no_value_of_a_channel_behind` in `tests/e8_concurrency_stress_tests.rs`; `exec_concurrency_everybody_who_waits_wakes_up` in `tests/execution_tests.rs`; `the_last_copy_closes_a_channel_or_a_lock`, `a_channel_closes_with_its_last_copy_in_another_thread` and `a_guard_gives_its_lock_back_on_every_way_out` in `tests/handle_cleanup_tests.rs`; `channels_and_locks_have_many_owners` in `tests/ownership_tests.rs`; `one_slot_serves_100_000_channels_and_locks`, `a_channel_that_holds_its_own_receiver_is_reported` and `a_lock_that_protects_itself_is_reported` in `tests/memory_management_tests.rs`. Examples: `examples/io/channels_close_themselves.aic`, `examples/io/many_senders_and_receivers.aic`.

## Tasks, Scopes, Atomics and Thread-Locals (MEM-T16)

User-facing rules: [Tasks, Atomics and Thread-Locals End by Themselves](../../io-concurrency-runtime.md#tasks-atomics-and-thread-locals-end-by-themselves). `Task`, `AtomicInt`, `AtomicBool` and `ThreadLocal` are in `COUNTED_TYPES`, so everything about counted types above holds for them.

- **Slots with a count.** Their slots start with an `AicOwnedSlot`: the slot header and the number of owners. `aic_rt_owner_added` and `aic_rt_owner_is_last` work for all of them.
- **The life of a task.** The comment of `AicConcTaskSlot` in `part03.c` has the rules. A task is *finished* when it has a result, *exited* when its thread runs no code of the program any more, *taken* when one thread has the duty to release the result and to end the thread, and *over* when that is done. The one that takes it is the first join, the last owner after the exit, or the thread itself. Nobody holds a lock while a result is released, because that can run a `drop` method.
- **Scopes.** A scope has a list of its tasks that are not over, and each of them has entered the slot of the scope. A join of the scope joins the first task in the list until the list is empty. A task without owners leaves its error in the scope. `scope_cancel` sets one flag, which the tasks read.
- **Thread-locals.** One key of the system holds an array for each thread, with the value at the index of the slot of its thread-local. Another thread cannot release these values, because the counts of heap blocks belong to one thread. So `aic_rt_conc_tl_end` releases only the value of the calling thread. A task releases its values in `aic_rt_conc_thread_values_end`, before a join returns.
- **Second names.** `extract_named_handle_from_value` removes the alias bit of a `Task` before its handle goes to the runtime. An intrinsic that takes the handles in a `Vec` has to remove `AIC_RT_HANDLE_ALIAS` itself. `aic_rt_conc_join_internal` refuses a join that starts after the last owner went away (`dropped`), whether the task is finished or not. A test for `finished` would make the answer depend on the speed of the computer. Only the join of a scope is an exception.
- **A cancelled TLS read.** The worker reads from the stream and stores the text while it holds the lock of the operation. So a cancel comes before the read, or it comes too late. The read does not block.

Verification: `a_task_without_an_owner_runs_to_its_end_and_releases_its_result`, `a_scope_waits_for_tasks_without_an_owner`, `atomics_and_thread_locals_close_with_their_last_owner`, `tl_get_without_a_thread_local_ends_the_program`, `there_is_no_fixed_number_of_tasks_scopes_atomics_and_locks`, `an_operation_of_std_fs_keeps_its_result_until_the_wait`, `the_leak_report_names_every_kind_of_object` and `a_cancelled_tls_read_leaves_the_data_in_the_stream` in `tests/handle_cleanup_tests.rs`. Example: `examples/io/tasks_end_by_themselves.aic`.

## Async Operations of `std.net`, `std.tls` and `std.fs`

User-facing rules: [Async Operations End by Themselves](../../io-concurrency-runtime.md#async-operations-end-by-themselves). The five types are in `COUNTED_TYPES`.

- **`std.fs`.** An operation is a task under another name: `concurrent.aic_conc_own_handle_intrinsic(AsyncFsTextOp { handle: concurrent.aic_conc_detach_intrinsic(task) })` moves the owner. `counted_handle` gives it the functions of `Task`.
- **`std.net` and `std.tls`.** Both use `AsyncIntOp` and `AsyncStringOp`, but have a table each. The id of `std.tls` has the mark `AIC_RT_TLS_OP_MARK` (bit 61), so `aic_rt_async_op_retain`, `aic_rt_async_op_end` and `aic_rt_async_poll_*` know the table. The use counter in the handles of both tables has one bit less (`AIC_RT_ASYNC_OP_TABLE_INIT`). Use `aic_rt_tls_op_id_at` to walk over the table of `std.tls`.
- **Counting.** The slot of an operation is free after the first wait, also while copies exist. So `owners` changes only while the slot is entered. The functions `aic_rt_owner_*` need a slot that stays as long as an owner exists; do not use them here.
- **The last copy** calls `aic_rt_net_async_abandon` or `aic_rt_tls_async_abandon`. They never wait for a worker. `abandoned` tells the one who finishes the operation, or who waits for it, to end the slot.
- **Bytes that go back.** `AicKeptBytes` holds them for a TCP or a TLS stream, sorted by their position. `aic_rt_net_read_now` and `aic_rt_tls_io` are the only functions that read from a stream: they take kept bytes first and count the position. A reader that takes too much gives the rest back with its position (`aic_rt_net_keep`). `read_mutex` of the socket, or `mutex` of the TLS stream, guards the store and the read together.

Verification: `a_forgotten_receive_gives_its_place_and_its_data_back`, `a_forgotten_accept_or_send_leaves_nothing_behind`, `a_forgotten_tls_operation_gives_its_place_and_its_data_back` and `the_last_copy_of_a_file_operation_ends_it` in `tests/handle_cleanup_tests.rs`; `a_future_that_is_dropped_while_it_waits_ends_its_network_operation` in `tests/memory_management_tests.rs`. Example: `examples/io/async_ops_end_themselves.aic`.

### Network worker readiness

One worker handles at most 512 active operations. Its `AicNetAsyncReactor` indexes them by descriptor and full socket handle, including the slot generation. A watcher combines the read and write interests of one socket. Its chain links the positions in `active_ops` in start order. The worker visits only the chains with a ready event, checks each operation under its mutex and compacts the remaining handles in order after dispatch. Kept bytes, close and deadlines are checked before and after the wait.

A watcher holds a socket reference through registration. If opening the poller or registering any socket fails, the worker closes the partial poller and keeps these references through `poll` or `select`. For `epoll` and `kqueue` it releases them before waiting. The worker reuses registrations only if every position in the kernel event list still names the same descriptor, generation and interests. It discards the poller on a change, a wait failure or before the worker goes idle. No watcher owns a socket across turns.

The `async_network_readiness_stays_with_its_socket` test drives cancellation between readiness and dispatch, immediate descriptor and slot reuse, duplicate readers, timeouts, concurrent close and shutdown. It forces both poller creation and registration failures. [The event loop example](../../../examples/io/async_net_event_loop.aic) submits a read and a write on one stream before waiting for either.

## Sockets and Processes (MEM-T16)

User-facing rules: [Ownership of resource handles](../../reference/memory.md#ownership-of-resource-handles) and the [migration table](../../io-migration.md#9-sockets-and-processes-have-one-owner). `TcpListener`, `TcpStream`, `UdpSocket` and `ProcHandle` are in `HANDLE_TYPES` (`src/ownership.rs`), like `FileHandle`.

- **Which name is a handle.** A type counts as a handle only when the module of `std` declares it. `own_handle_names` in the checker lists, for each module of the program, the names that mean a type of the program there, and `in_module_of` in the analysis uses that list. The generated code asks `handle_leaf`, which also needs exactly one field `handle: Int`. So a program can have its own `UdpSocket` or `Map`.
- **Making the owner.** The intrinsics take and return plain ids. A wrapper of `std` turns the id into an owner with `aic_net_own_handle_intrinsic` or `aic_proc_own_handle_intrinsic`, exactly once for each id. `net.async_finish_accept` does it for the result of an async accept. No function that a program can call does it.
- **Closed fields (`src/typecheck/std_fields.rs`).** The field `handle` of the handle types is `pub(crate)`, and the modules of `std` are one package, so the usual rule for visibility gives `E2102`. This file only makes the messages: `refuse_std_literal` for a literal, with the public functions that return the type and the fix `return 1` for an arm in `main`, `std_field_diagnostic` for a use of a field, `std_item_diagnostic` for a `pub(crate)` function, and `refuse_length_change` and `refuse_length_borrow` for `Vec.len`, which is public and read-only. A new type of `std` with a number of the runtime needs `pub(crate)`, an entry in `HANDLES` of `tests/json_types_tests.rs`, and one in `HANDLE_TYPES` or `COUNTED_TYPES`. Tests that need a stale or an unknown number use `tests/support/probe.aic`. A test that starts `aic` puts it into a folder and names that folder with `AIC_STD_ROOT`. A test in the process of the compiler gives its text to `run_frontend_with_sources`, for a file in the `std` of the source folder that no disk has. Verification: `tests/std_fields_tests.rs`, which reads the closed types from the sources of `std`. The help `how_to_share` names a recipe by its heading, and `the_help_says_how_to_share_a_connection` checks that the heading exists. Examples: `examples/verify/forged_handles_invalid.aic`, `examples/io/shared_listener.aic`, `examples/io/shared_connection.aic`.
- **What takes a socket.** `aic_net_tcp_close_intrinsic`, `aic_net_udp_close_intrinsic`, `aic_proc_wait_intrinsic`, `aic_proc_kill_intrinsic` and `aic_tls_connect_intrinsic` in `src/ownership/intrinsics.rs`. They get `x.handle`, and that takes `x`. The runtime closes the TCP socket when a TLS handshake fails.
- **`tcp_close` is generic** over the trait `TcpSocket`, because listeners and streams share it. A generic wrapper has no entry in `qualified_builtin_intrinsic`, so `net.tcp_close(x)` calls the wrapper. A generic function never takes the lowering of a function without type parameters that has its name (`gen_call_lowered`): `concurrent.arc_new(7)` and `concurrent.join(task)` call their wrappers too.
- **Close while another thread waits.** A close marks the slot as ended and shuts the socket down. The thread that waits looks at the slot at least every 50 ms (25 ms for TLS) and returns `ConnectionClosed`. The last thread that leaves the slot closes the descriptor, so no other socket can get its number before. `waited` in `AicProcSlot` gives the exit status to one `wait`, also when the handle is closed by then.
- **Reads and sends without `poll` (#619).** The first try of `tcp_recv` and `udp_recv_from`, and each one of an exact read, waits inside of the read of the system (`aic_rt_net_read_waiting`). `SO_RCVTIMEO` ends it after 50 ms, and then the loop with `poll` goes on, so a close and the time limit work as before. The option is not exact, so a call with less than 100 ms uses `poll` from the start. The thread does not hold `read_mutex` during the wait, because an async operation must be able to put bytes back. It sets `reading` instead, and `aic_rt_net_read_new` gives `EAGAIN` to everybody else: nobody knows the position of the next byte until that read is back. When bytes went back meanwhile, they come first, and the new ones go behind them. A send tries first and calls `poll` only when the buffer of the system is full. Test: `a_read_that_waits_keeps_the_limit_and_the_order_of_the_stream` in `tests/handle_cleanup_tests.rs`.
- **A closed handle and a wrong argument (#547).** `aic_rt_net_handle_error` gives 8 (`ConnectionClosed`) for a handle whose slot was in use once, and 6 (`InvalidInput`) for a socket of another kind and for a number that is no handle. `aic_rt_tls_handle_error` does it for TLS streams. A new function of the runtime that takes a socket returns one of them. `std.io` calls `aic_rt_io_tcp_error` before `map_net_err_to_io_code`, because `ConnectionClosed` is the end of the input there, and a copy from a closed stream must not look complete.
- **Exact reads (#547).** One call of the runtime does the complete read (`aic_rt_net_tcp_recv_exact`, `aic_rt_tls_recv_exact`), so that a failed one loses nothing. It puts every part that comes into the store for bytes that went back into the stream (`AicKeptBytes`), and `aic_rt_kept_take_exact` takes the bytes in one step when all of them are there. That happens under the lock of the reader, so the bytes of two readers do not mix. When the time is over, the read still takes what the system holds for the socket at that moment (`aic_rt_exact_is_late`), and no more, so a peer that sends without a pause cannot keep it going.
- **Connect (#547).** `aic_rt_net_connect_any` has one deadline for all addresses of a host. It starts the next address after `AIC_RT_NET_NEXT_ADDRESS_MS`, or at once after an error, and waits for all open tries with one `poll` (RFC 8305). With a full limit for each address, one IPv6 address in a network without IPv6 used up the time of the TLS handshake that comes after. Test: `a_silent_address_of_a_host_does_not_use_up_the_time_limit` in `src/codegen/tests.rs`.
- **TLS handshake (#547).** `aic_rt_tls_handshake` runs with a socket that does not block, and waits with `aic_rt_net_wait_open` until its deadline. `aic_rt_tls_connect_addr` has one deadline for the connection and the handshake. `aic_rt_tls_accept` makes a new one after the accept, so a client that comes at the end of the wait has time for its handshake. `aic_rt_tls_accept_stream` is the part after the accept: a server calls `tls_accept_stream` in a task of the connection, and a silent client does not stop the loop that accepts. `aic_rt_tls_connect_timeout` is the same for a client, and `aic_rt_tls_connect` calls it without a limit. All of them take the TCP handle over and close it after an error, so their intrinsics are in the list of `src/ownership/intrinsics.rs`.
- **The name of a TLS server.** `aic_rt_tls_connect_core` is the only place that makes a TLS client. With `verify_server`, it returns 10 (`ServerNameMissing`) when it gets no name, before it touches the connection, so no caller can forget the check: OpenSSL compares a name only when it has one, and accepts the certificate of every host otherwise. `aic_rt_tls_connect_addr` gives it the host of the address. `aic_rt_tls_set_server_name` sets the name for the check and for SNI; an IP address goes to `X509_VERIFY_PARAM_set1_ip_asc` and not to SNI. Tests: `exec_tls_accepts_only_a_certificate_for_the_host_of_the_connection` and `exec_tls_tells_the_server_the_name_that_the_client_wants`.
- **Processes without an owner** go to `aic_rt_proc_left`. Each spawn and each close reaps those that ended.
- **How a process starts (`part03.c`, "How std.proc starts processes", #558).** There is one way: `aic_rt_proc_start` takes stages, and each stage is a list of words with the program first. The functions with a command give it the stage `sh -c <command>`. No shell reads the words, so nothing has to be quoted. The parent prepares everything before the `fork` (words, places in `PATH`, environment, files without a name for input and outputs), because the child may call only functions that take no lock. The child moves its input and outputs to 0 to 2, moves the end of a pipe to 3 with close-on-exec, closes all other descriptors, unblocks all signals (`std.signal` blocks some), and calls `execve` for each place. When no `execve` works, it writes its `errno` to 3. The parent reads the pipe until its end, so it knows before it returns whether every program runs. Without this, a missing program would be a process with the status 127. Closing the others in the child is necessary: another thread can open a socket between the `fork` and any flag.
- **SIGPIPE.** OpenSSL writes to the socket itself. `aic_rt_net_no_sigpipe` sets `SO_NOSIGPIPE` where the system has it. Elsewhere `AIC_RT_TLS_NO_SIGPIPE` blocks the signal for the thread during the call and removes the one that the call made.
- **OpenSSL is only in programs that can open a TLS connection.** `reach::first_user_of` follows the names in the finished module and looks for the functions of `TLS_STREAM_MAKERS` (`src/codegen/mod.rs`). Names tell enough: a table of functions counts for all of them, so the answer is "needed" too often rather than too seldom. The other functions of `std.tls` are in many programs, because `ByteStream` calls them. They find no stream and never come to a call of OpenSSL, so each one looks for its stream before `#if !AIC_RT_TLS_OPENSSL`. A new function of the runtime that makes a stream belongs into the list; `the_functions_that_make_a_tls_stream_are_all_known` checks that. Tests: `only_a_program_that_makes_tls_connections_loads_openssl` and its neighbours in `tests/e7_cli_tests.rs`.
- **Tables** grow as for files. `poll` replaced `select`, which cannot use a descriptor above 1,023. The async operations of `std.net` keep their limits, because those give back pressure. A call that submits and waits ends in `async_finish_int` or `async_finish_string`, which cancel the operation after a timeout.

Verification: `sockets_and_processes_close_with_their_owner`, `a_process_runs_on_without_its_owner`, `a_waiting_operation_ends_when_the_owner_of_its_socket_goes_away`, `a_call_that_times_out_leaves_no_operation_behind`, `there_is_no_fixed_number_of_sockets_and_processes`, `a_tls_stream_ends_waits_and_reports_a_closed_peer`, `an_exact_read_of_a_tcp_stream_takes_everything_or_nothing`, `an_exact_read_of_a_tls_stream_takes_everything_or_nothing`, `exact_reads_of_several_tasks_do_not_mix`, `a_closed_handle_has_an_error_of_its_own`, `the_time_limit_of_tls_covers_the_handshake` and `a_silent_client_does_not_hold_a_tls_server` in `tests/handle_cleanup_tests.rs`; `sockets_and_processes_have_one_owner` in `tests/ownership_tests.rs`. Examples: `examples/io/sockets_close_themselves.aic`, `examples/io/shared_listener.aic`, `examples/io/exact_reads.aic`, `examples/io/socket_moved_invalid.aic`.

## Running Out of Memory and Stack (MEM-T15)

User-facing rules: "Running out of memory" and "Running out of stack" in `docs/reference/memory.md`.

- **The rule is in the allocator (`src/codegen/runtime/part01.c`).** `malloc`, `calloc` and `realloc` (the macros for counted blocks) and `aic_rt_sys_*` (the lists and tables of the runtime) never return `NULL`: `aic_rt_out_of_memory` writes a message and calls `_Exit(71)`. So do not test their results. The same function takes a size that cannot exist, as a count and a size.
- **Not a panic.** `aic_rt_stop` needs no memory, waits for no lock and runs no `drop` method. Do not send it through `aic_rt_panic`: a panic that a program can catch must not catch this.
- **`try` functions.** Only `aic_rt_try_malloc` and `aic_rt_sys_try_*` return `NULL`. Use them when the program gets the error, as in `aic_rt_vec_try_reserve`. The lowering returns its status and the vector as a tuple (`gen_vec_reserve_call`), and `vec.try_reserve` in `std/vec.aic` makes the `Result`.
- **Input.** A limit on input is still an error of the function that reads it. Test the size before the allocation.
- **Stack overflow.** `aic_rt_stack_overflow_watch` runs first in `main` (from `aic_rt_stack_ensure_min`) and installs a handler for `SIGSEGV` and `SIGBUS` on a stack of its own. `aic_rt_on_fault` takes the signal for an overflow when the address of the fault is near the stack pointer. All other faults end the process as before.
- **Threads.** Start a thread that runs code of the program with `aic_rt_task_thread_create`. It gives the thread 8 MiB, a guard of 1 MiB and the stack for the handler. The default of macOS is 512 KiB. For another size (`try_spawn_with_stack`) the guard and the stack of the handler come on top, so the task has the room that it asked for. The handler compares the fault with the stack pointer, so it needs no limits of a stack. Only for such a size is an error of `pthread_attr_setstacksize` an error of the call. On WebAssembly, `rewrite_wasm_entry_wrapper` puts a function into the module that returns `Io`, because no host can give a second stack. Threads that only run code of the runtime can use `pthread_create`.
- **Deep calls with ThreadSanitizer.** Its list of the open calls of a thread has room for 65,536, and it does not look for the end. The runtime has functions in front of `__tsan_func_entry` and `__tsan_func_exit` that leave out the calls below `AIC_RT_LISTED_CALLS`. A boundary for a panic keeps the number of the open calls, because `longjmp` leaves without their exits. On Linux the linker needs `--wrap` for both names (`src/codegen/mod.rs`); on macOS the names of the program come before those of the library.
- **Test switch.** In a `--check-leaks` build, `AIC_TEST_FAIL_ALLOCATION=n` makes the n-th allocation fail and prints a line that says so. An allocation that goes around the functions above is not counted, so do not call the C library directly.

- **What has to happen before the end.** `aic_rt_before_stop` is a pointer to a function, so that a program without open files does not contain the code for them. It has to be `volatile`: `clang -O2` makes a direct call out of a pointer that gets only one value. It is for the buffers of files, and it obeys the rules of a signal handler.

Verification: `tests/out_of_memory_tests.rs` and `tests/task_stack_tests.rs`. The first lets each allocation of two programs and seven examples fail in turn. Examples: `examples/core/try_reserve.aic`, `examples/core/deep_recursion.aic`.

## Writes to a File (SPEED-T8, #617)

User-facing rules: "When a write reaches the file" in `docs/io-filesystem.md`.

- **The buffer** is in the slot of the handle (`AicFsFileSlot` in `src/codegen/runtime/part01.c`), and not in the `FILE`. The C library cuts texts to fill its buffer, and macOS and Linux keep different things after an error. The lock of the `FILE` protects the buffer.
- **`aic_rt_fs_file_put`** (`part02.c`) takes a text over, and `aic_rt_fs_file_send` gives the buffer to the system. `sent` counts what the system has, so a second try writes nothing twice.
- **`aic_rt_fs_choose_way`** decides at the first write: only a regular file has a buffer.
- **The end of the program.** `aic_rt_fs_send_all` runs from `atexit`, and sets `aic_rt_fs_is_ending`, after which no text waits. It takes no lock of a pipe, because another thread could hold it for ever. `aic_rt_fs_send_before_stop` is for `aic_rt_stop`.
- **A new function that moves the position, or that reads and writes one handle,** has to call `aic_rt_fs_file_send` first.
- Functions that read characters hold the lock of the file (`aic_rt_file_lock`) and call `aic_rt_file_next`. `fgetc` takes the lock again for each character, which was half of the time of a program that reads lines.

Verification: `tests/file_buffer_tests.rs` (each end of a program, late errors, a pipe, two handles). Example: `examples/io/file_flush.aic` (prints 42).

## Stream copies and short input (MEM-T29, #730)

`std.io.stream_copy` keeps its loop in AICore so each iteration has a cancellation point. Each `aic_rt_io_copy_chunk` in `src/codegen/runtime/part02.c` borrows two numeric handles. It reads into a private 64 KiB array, releases the reader lock and slot, then writes the bytes. A zero count means the final flush succeeded. File writes still go through the handle buffer above. Only the runtime can use that slot, mirror the output to the active mock and check a short write without handing a string to the program.

A TCP reader keeps its timeout handling. It sends an explicit EOF to the same flush path. `aic_rt_io_write_standard` checks the write of a standard stream for both kinds of copy. For a TCP writer, `aic_rt_io_read_chunk` copies just the bytes read into an owned string. In `part01.c`, `aic_rt_read_stdin_line` holds the first 128 bytes of an interactive line on the stack. It allocates an independent result at the end of a short line and grows a longer line on the heap. No pointer to either stack array escapes.

`tests/stream_copy_tests.rs` checks lifetimes, allocation counts, real pipes, mocks, cancellation, partial writes and late errors. `benchmarks/memory/streams/copy.aic` separates redirected input, file copies and owned lines. Run each once with `--count-memory` for counts and separately with `--release` for latency.

## Panics and Unwinding (MEM-T6, #474)

User-facing rules: "Panics" in `docs/reference/memory.md`. Done: the unwinding, the boundaries of tasks and of `main`, `std.panic.catch`, and marked locks. Open: targets without unwinding.

- **How a panic travels (`src/codegen/runtime/part01.c`, "Panics").** `aic_rt_panic` writes the message. `aic_rt_unwind` then unwinds the stack of the thread to the closest `AicRtBoundary` with `_Unwind_ForcedUnwind`, and `aic_rt_catch(body, env)` returns 1 there. Without a boundary, for example when C calls a library artifact, the process ends at once. A second panic for a boundary that has one already ends the process too.
- **Boundaries.** `aic_rt_run_program` around `main` (`run_main_in_runtime` renames the `main` of the module), and the entry of each task in `part03.c`. The result of the task is `Panic` then.
- **`panic.catch` (`src/codegen/generator_panic.rs`).** The call of `aic_panic_catch_intrinsic` makes a record on the stack with the closure and room for the result, and a function that runs the closure and stores the result. `aic_rt_panic_catch` runs this function in a boundary and fills in `AicRtPanicInfo`. The caller owns the closure, and reads the result only after a run without a panic.
- **The place of a panic (`src/codegen/panic_place.rs`).** `Generator::panic_place` gives the last operands of `aic_rt_panic`: line, column and file. The file is `Generator::file`, which `with_file_of` sets for each function; `modules_of_invariants` adds the module of the functions that check an invariant, because the resolver does not know them. `shown_path` (`src/project_root.rs`) makes the path relative to the project, and puts the name of the package in front for a file of another one. The report of `--count-memory` uses it too. So no folder of the computer gets into the program. The functions of `std` with the effect `panic`, and the helpers of `aic test`, name the place of their call (`Callers`): the caller stores it in the thread-local `@aic_caller_place` right before the call, and the function takes it from there first. A call of a function value stores nothing, so there is no place then. Do not add a parameter for the place: a function value has the type of the function. Tests: `tests/panic_place_tests.rs`.
- **Marked locks (`part03.c`).** `lock_give_back` sets `has_panic` when a guard ends while its thread unwinds (`aic_rt_is_unwinding`). A guard that was taken during the unwinding (`is_from_cleanup`) sets nothing. `lock_wait` returns 5 for a marked lock.
- **`E1340` (`src/ownership/data.rs`).** `check_captured_references` knows the references in each closure value (`Captured`). A parameter of function type starts with a stand-in for the references of its caller (`Lent::InParam`). When such a value gets to `aic_panic_catch_intrinsic`, the parameter is added to `caught_params`, and the callers are analyzed again. So the error also comes when the closure goes through several functions. `E1341` is in `src/typecheck.rs`, with `E1289`: `catch_bodies` has the arguments of `panic.catch`.
- **What a function owns.** The generator writes comment lines into the text of a function: `note_owned_binding` for a slot of a scope, `note_owned_slot` for another stack slot, `note_owned_value` for a register, `note_disowned` when the function hands the value over or releases it. Functions without an `FnCtx` use `push_owned_value`, `push_owned_release` and `push_borrowing_call`. When you add code that holds a value in a register and then calls something that can panic, add these lines, or a panic leaks the value. Owning a value twice releases it twice. A slot that is zero owns nothing, so a move out of a slot needs no line. For a value that `note_owned_value` got, use `note_disowned_value`: it skips references, whose register is the name of the slot that they refer to. `note_disowned` with that name would leave the referenced value without an owner.
- **The pass (`src/codegen/unwind.rs`).** `add_cleanup` runs over the finished module, after all other passes on text. It follows the lines through the blocks, and a call that can panic becomes an `invoke` when the function owns something there. The landing pads share their blocks, so the size of the code depends on the number of owned places. A `musttail call` owns nothing and stays. `without_cleanup` only takes the comment lines out, for Windows and WebAssembly.
- **`async`.** A poll function owns nothing: its values are in the frame, and the owner of the future drops the frame. Store -1 as the state when an operation is over (`note_nothing_pending`), so that the drop of the frame does not end it again.
- **Functions of the runtime.** They are compiled with `-fexceptions`. One that runs code of the program (`drop`, `eq`, `cmp`, `clone`, a closure) can end in the middle. Put its data in order before the call, or give the rest of the work to a variable with `AIC_RT_ON_EXIT`. Then add the function to `RUNS_CODE` or `RUNS_OPERANDS` in `unwind.rs`, and one that calls `aic_rt_panic` to `PANICS`. All others get `nounwind`, so a missing name is undefined behaviour. The test `the_table_of_runtime_functions_is_complete` compares the lists with the C source.
- **Speed of a run without a panic.** A landing pad keeps the values that it needs alive, and a cleanup attribute costs instructions also when nothing panics. So hot functions of the runtime (`aic_rt_vec_push_counted`, `aic_rt_vec_element_mut`) return before the first cleanup variable when they run no code of the program, and generated code calls them only when it cannot do the work itself. A panic with a landing pad is `nomerge`, because LLVM would otherwise compute the operands of all panics before a loop. A closure that borrows what it captures is in `mem.literals`: nobody counts it, so it needs no release and no pad. `make memory-speed` and `make program-speed` show a loss.
- **Not a panic.** `aic_rt_stop` (no memory, no stack) and `exit` unwind nothing.

Verification: `tests/panic_cleanup_tests.rs`, `tests/panic_catch_tests.rs`, the tests in `src/codegen/unwind.rs`, and `scripts/ci/memory-fuzz.py --panics calls` and `--panics drops`, which are part of `make memory-fuzz`. Examples: `examples/core/drop_on_panic.aic`, `catch_panic.aic` and `catch_many_panics.aic`. `make memory-soak` sends requests whose handler panics while it holds two locks.

## Connectivity Runtime: Real TCP/UDP/DNS Intrinsics (CONN-T2)

- Runtime ABI surface (POSIX Linux/macOS):
  - `aic_rt_net_tcp_listen`
  - `aic_rt_net_tcp_local_addr`
  - `aic_rt_net_tcp_accept`
  - `aic_rt_net_tcp_connect`
  - `aic_rt_net_tcp_send`
  - `aic_rt_net_tcp_recv`
  - `aic_rt_net_tcp_close`
  - `aic_rt_net_udp_bind`
  - `aic_rt_net_udp_local_addr`
  - `aic_rt_net_udp_send_to`
  - `aic_rt_net_udp_recv_from`
  - `aic_rt_net_udp_close`
  - `aic_rt_net_dns_lookup`
  - `aic_rt_net_dns_lookup_all`
  - `aic_rt_net_dns_reverse`
- Error model:
  - `errno`/`getaddrinfo` mapping to `NetError` is deterministic and shared by sync/async paths.
  - Timeouts are explicit (`Timeout`), bind conflicts map to `AddressInUse`, and refused connects map to `Refused`.
- Verification:
  - `tests/execution_tests.rs` includes TCP loopback, UDP/DNS helpers, deterministic multi-address DNS lookup coverage, timeout/invalid-input diagnostics, and refused/address-in-use stability coverage.
  - async bridge tests validate `async_accept_submit`, `async_tcp_send_submit`, `async_tcp_recv_submit`, `async_wait_*`, and `async_shutdown`.
- Examples:
  - `examples/io/tcp_echo.aic`
  - `examples/io/tcp_echo_client.aic`
  - `examples/io/net_all_ops.aic`
