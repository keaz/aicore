# Ownership model: implementation plan

*For the maintainer of AICore.*

- Status: accepted on 2026-12-23, together with [ADR 0002](../adr/0002-ownership-memory-model.md). All items can start, in the order below.
- Date: 2026-12-22
- Fits into: Wave 3 of the [execution plan](execution-plan.md). Its rules for every item apply here too.

The plan turns the memory model of MEM-T2 ([#470]) and MEM-T3 ([#471]) into the one of ADR 0002 in small steps. Each step fits one session, leaves `main` green and free of leaks, and is useful on its own. If the work stops after any step, the compiler is in a consistent state.

## Order

| # | Item | Issue | Size | Needs | Changes programs? |
|---|---|---|---|---|---|
| 3.2 | Moves, last-use transfer, moves of handles | [#471], done | L | done first, as planned | no further change |
| 3.6 | Ownership summaries for all data, share report | MEM-T7, needs issue | M | 3.2 | no |
| 3.7 | Types with `Drop` have one owner | MEM-T8, needs issue | M | 3.6 | yes: a copy of a `Drop` value is `E1277` |
| 3.8 | Borrowed parameters in generated code | MEM-T9, needs issue | L | 3.6, 3.7 | no |
| 3.9 | Borrowing locals, patterns, loops and closures | MEM-T10, needs issue | L | 3.8 | no |
| 3.3 | `Box[T]` and recursive types | [#473] | L | 3.8 | no |
| 3.4 | References: dereference, write-through, flow-sensitive | [#472] | L | 3.8 | yes: stored or returned references are `E1332` |
| 3.5 | Panic boundary, `drop` on panic | [#474] | M | 3.7, 3.9 | no |
| 3.10 | Show parameter modes, `#[no_share]`, guide for agents | MEM-T11, needs issue | M | 3.6 | no |
| 4.9 | Native concurrency payloads, `Arc` with shared access | [#484] | M | 3.7, 3.9 | as its issue says |
| 3.11 | Reuse of blocks, borrowed parameters of `Fn` values | MEM-T12, [decided](ownership-optimizations.md#mem-t12) | M | 3.9, 3.3 | no |
| 3.12 | Runtime tables that several threads can use | MEM-T13, needs issue | M | 3.8 | no |
| 3.13 | Memory test gates: sanitizers and generated programs | MEM-T14, needs issue | M | 3.12 | no |
| 3.14 | Out of memory and stack overflow stop with a message | MEM-T15, needs issue | M | 3.5 | no |
| 3.15 | Owners for channels, locks, tasks and sockets; no fixed limits | MEM-T16, needs issue | L | 4.9 | yes: using a copy of a socket or process after a move is `E1277` |
| 3.16 | Take values out of containers; release large buffers behind small views | MEM-T17, needs issue | S | 3.9 | no |
| 3.17 | Production gate | MEM-T18, needs issue | M | all of the above, 4.7 | no |

Order of work, changed on 2026-12-23 after the [review of limits](#limits-and-how-they-are-addressed): 3.8, 3.12, 3.13, 3.9, 3.3, 3.4, 3.5, 3.14, 3.10, 4.9, 3.15, 3.16, 4.1 ([#481]), 4.7 ([#483]), 3.17. 3.12 comes first after 3.8 because it fixes a crash in programs that are correct. 3.13 comes before 3.9 so that the largest change to code generation is made under the new gates.

From 2026-12-23 on, three sessions work at the same time, so the order above is split into three lanes. The lanes mostly change different files:

- **Runtime, concurrency and test gates:** 3.12, 3.13, 4.9, 3.15.
- **Analysis and code generation:** 3.9, 3.3, 3.4, 3.5, 3.14.
- **Tools, diagnostics and library:** 3.10, 3.16, 4.1 ([#481]), 4.7 ([#483]).

3.17 comes last. 4.9 and 3.16 wait for 3.9. 4.7 waits for 3.12 and for 4.1, because a `Map` with any key type needs the traits `Eq` and `Hash`, which do not exist yet. 3.10 starts early, so that people and AI agents can see who takes a value before `Box` and references arrive. Because 3.9 starts before the gates of 3.13 exist, it counts as finished only when these gates pass on it.

3.10 can run in parallel with 3.8 or later. 3.3 and 3.4 do not depend on each other, but both change `src/typecheck.rs` and `src/codegen/generator_memory.rs`, so run them one after the other. 3.11 is optional: decide after measuring 3.9.

Why 3.7 comes before the speed work: today a `Drop` value is a counted block whose release is visible, and code generation has an exception for it in several places (`type_is_transferable`, copies, closures). Removing the exception first makes 3.8 and 3.9 smaller. The breaking change also reaches users while few programs have a `Drop` impl.

## Limits and how they are addressed

A review on 2026-12-23 looked for everything that keeps the memory management from production use. The programs behind the "seen" entries ran with the compiler of `3bae8c6` (after 3.7) on macOS.

### Gaps that must be closed

| Limit | Evidence | Closed by |
|---|---|---|
| Threads that open maps at the same time crash the process. The tables of maps, buffers and files have no lock | Seen: three tasks that each create 20,000 maps crashed in 8 of 8 runs. The same work on one thread, and three tasks without maps, passed 6 of 6 | 3.12 |
| No gate finds a data race, and `--check-leaks` does not see a plain read of a released block | No sanitizer runs in CI. 3.8 compares outputs, which finds only reads that change the output | 3.13 |
| A failed allocation can lose data without a message | Seen: `vec.reserve` for 10^12 elements returns normally with the old capacity. Read in the code: generated code ignores the error result of `aic_rt_vec_push_counted`, so a `push` that gets no memory drops the item, and async frames are written without a test for null | 3.14 |
| Deep recursion ends the process without a message | Seen: 10,000,000 nested calls end with a signal and no output | 3.14 |
| Closed with 3.15: tasks, scopes, channels, locks, sockets, processes and routers were never closed automatically | Read in `docs/reference/memory.md` and `std/concurrent.aic` | 3.15 |
| Closed with 3.15: fixed limits for tasks, channels, locks, sockets, processes, routers and files, for example 128 tasks | Seen: of 300 mutexes, 172 were not created, and nothing reported it | 3.15, constructors in 4.9 |
| Closed with 3.5: a panic ran no `drop` and closed nothing, and one bad request ended a server. On Windows and WebAssembly this stays, see [below](#limits-that-stay-by-decision) | [#474] | 3.5 |
| A reference can be returned from the function that owns its target | Seen: `fn keep(x: Int) -> Ref[Int] { &x }` passes `check`, `build` and `run` | 3.4 |
| No recursive data types | Seen: `struct Node { kids: Vec[Node] }` is `E1294` | 3.3 |
| Values that cross to another thread are copied in full | ADR 0001 | 4.9 |
| A small view keeps a large buffer | Seen: 50 vectors of one `Int` each, made by removing items from the front of 20,000, held 13.2 MB | 3.16 |
| A unique value in the middle of a `Vec` cannot be taken out | `E1327`; `vec.remove_at` returns only the vector | 3.16 |
| A `Map` cannot store structs, vectors or handles | `E1292` before 4.7, then `E1362` for handles only | Closed for data by 4.7 ([#483]), and for values with one owner by [#666](https://github.com/keaz/aicore/issues/666) |

A queue that pushes at the end and removes from the front was suspected too, but it is fine: 300,000 turns never held more than 301 bytes.

### Limits that stay, by decision

These are the price of having no lifetimes and no garbage collector. They are documented and do not block production use.

- **References are not stored or returned.** A struct holds the value instead, which costs one count.
- **No cyclic data.** Graphs use indexes into a `Vec`. 3.15 adds one exception, see there.
- **A change to a value with a second owner copies it once.** The share report and `#[no_share]` show where.
- **C code is trusted.** `extern "C"` functions can break every rule. `--check-leaks` and `--asan` help to find such errors.
- **One allocator.** There are no arenas and no allocators chosen by the program.
- **A panic on Windows or WebAssembly ends the program.** It runs no `drop`, and `panic.catch` does not catch it. Decided on 2026-12-24: no work on Windows at the moment, and no unwinding for `wasm32`.

## Changes to existing issues

| Issue | Order | Scope |
|---|---|---|
| [#471] | unchanged | unchanged, done as planned. The codes `E1329` to `E1331` stay free |
| [#473] | after 3.8 instead of right after 3.1 | `Box[T]` is *data*: one owner, shared when needed, unique when `T` is unique. Added: releasing a long list must not overflow the stack at run time. Recursive functions over a tree then borrow it and do no counting |
| [#472] | after 3.8 | The open question of its scope is answered: references are not stored in structs, returned, captured by escaping closures, held across `await` or sent to threads. Added: `RefMut` is exclusive for the time it is used |
| [#474] | after 3.7 and 3.9 | The cleanup of a frame is the set of places it owns, which the analysis already has. Borrowed parameters need none |
| [#484] | stays in Wave 4 | The JSON copy is already gone (MEM-T2). Added: hand over blocks with one owner instead of copying them; `Arc[T]` marks its blocks as shared between threads and uses atomic counts for those only |
| [#495] | unchanged | The unique category is what typestate needs. Plain ids such as `Sender` and `Mutex[T]` become unique there |

## Diagnostic codes

| Code | Step | Meaning |
|---|---|---|
| `E1277`, `E1278`, `E1327`, `E1328` | 3.7 | existing codes; they now also cover types with a `Drop` impl |
| `E1332` | 3.4 | a reference is stored, returned, captured by an escaping closure, held across `await` or sent to a thread |
| `E1333` | 3.4 | an argument overlaps with a `RefMut` argument of the same call, unless an existing borrow code already reports it |
| `E1337` | 3.3 | a generic type whose type arguments grow with each step of its recursion |
| `E1338` | 3.3 | `*` on a value that is not a `Box` |
| `E1372` | 3.10 | a function marked `#[no_share]` needs a second owner |
| `E1373` | 3.10 | `#[no_share]` on something that is not a function with a body |
| `E1374` | 3.10 | a call of the `drop` method of a `Drop` impl, which only the owner runs |
| `E1375` | 3.10 | `Drop` is implemented for a type that is neither a struct or enum of the program nor a handle |

`E1332` and `E1333` are in the block of #472. The execution plan reserves `E1372` to `E1375` for MEM-T11. The other steps need no new code. Shares are not a diagnostic, because they are not a mistake.

## Checks for every step

In addition to the rules of the execution plan:

1. `make examples-leak-check` reports no leak, no open handle and no use of a released block.
2. The outputs of all examples are the same as before the step, except for examples that the step changes on purpose.
3. The outputs are also the same under `--check-leaks`. That mode already fills a released block with a pattern and keeps it in quarantine, so a borrow that outlives its owner reads the pattern. The runtime reports a retain or release of such a block, but not a plain read of it. Therefore 3.8 makes the leak gate compare outputs with a normal run.
4. The speed programs of the step are measured in `--release`, before and after, on the same machine, one at a time. Run them under a memory guard and with low parallelism.
5. `liyana bench` stays within its budgets.
6. `docs/reference/memory.md` and `docs/maintainer/ai-agent-implementation.md` describe the new behavior.

## Steps

Each section is the draft of its issue. Copy it into the "Language roadmap task" template, with the epic [#424] and the labels `lang-prod-readiness` and `story`.

### 3.6 MEM-T7: Ownership summaries for all data, and a report of shares

**Problem.** The compiler knows for each function which handles it uses and which it takes over, but not for `String`, `Vec` and other data. So nobody can see where a second owner is needed, and code generation cannot use the information.

**Scope.**

- Classify types as plain, data or unique in one place. `src/ownership.rs` (`touches_handles`, `holds`) and `src/codegen/generator_memory.rs` (`type_is_transferable`) use it.
- Compute `ParamMode` for data parameters with the same summaries, rules 4 to 8 of ADR 0002, and the tail-call rule. Extend the table of intrinsics (`known_summary`) to every intrinsic with a data parameter. An intrinsic without an entry takes its data arguments, and a test fails for it.
- Record for each kept value whether it is taken or shared, with the later use. For data an unknown case is a share and never an error.
- Compute summaries for groups of functions that call each other, in call order, instead of rounds over the whole program. `MAX_SUMMARY_ROUNDS` then only guards one group.
- `liyana check --report-shares`, also with `--json`: place, type, what keeps the value, later use, whether it is in a loop. Add it to `src/cli_contract.rs` and to the schema `docs/agent-tooling/schemas/check-response.schema.json`.
- Generated code does not change.

**Files.** `src/ownership.rs`, `src/last_use.rs`, `src/ir.rs` (`Program::ownership`), `src/driver.rs`, `src/main.rs`, `src/cli_contract.rs`, `docs/cli-contract.md`, `docs/reference/memory.md`.

**Tests.** `tests/ownership_tests.rs`: one test for each rule with the expected modes; recursion between functions; the tail-call rule; generic functions; contracts that read a parameter after the body. `tests/e7_cli_tests.rs`: the report as text and JSON. Every intrinsic with a data parameter is in the table.

**Example.** `examples/core/ownership_shares.aic`: borrowed twice, taken at the last use, one real share. `scripts/ci/examples.sh` runs it and compares the report with an expected one.

**Acceptance.**

- [ ] The report for `examples/` and `std/` agrees with the survey in ADR 0002 (20 and 34 reuse sites). Each difference is explained in the issue.
- [ ] The generated LLVM of all examples is the same as before.
- [ ] `liyana bench` is within its budgets.

**Codes.** None. **Size.** M.

### 3.7 MEM-T8: Types with a `Drop` impl have one owner

**Problem.** A value with a `Drop` impl can be copied. `drop` then runs for the last of the copies, which the source does not show, and each such value needs an extra counted block (a drop cell).

**Scope.**

- Types with a `Drop` impl, and everything that contains them, are unique. `E1277`, `E1278`, `E1327` and `E1328` apply to them. The message says that the type has a `drop` method and which part of the value has it.
- `Map` and `Set` need no change: they already reject every struct and enum as a value (`E1292`). Since 4.7, a value with a `drop` method is `E1362`.
- Replace the drop cell by a flag inside the value: set when the value is built, zero after a move. Releasing a value with a zero flag does nothing. Values without fields that need release keep working, for example `struct Lease { id: Int }`.
- Remove `attach_drop_cell`, `with_drop_cell`, `type_has_drop_cell` and the runtime code behind them. JSON decoding sets the flag instead.
- Hidden unique values in closures and `dyn` values stay as they are: they belong to the block.

**Files.** `src/ownership.rs`, `src/codegen/generator_memory.rs`, `src/codegen/generator_control_flow.rs`, `src/codegen/generator_json_regex.rs`, `src/codegen/mod.rs`, `src/codegen/runtime/part01.c`, `docs/reference/memory.md`, `docs/reference/statements.md`, `docs/errors/catalog.md` (new triggers for the existing codes). The execution plan notes the change under "Changed on the way".

**Tests.** `tests/memory_management_tests.rs`: change the programs that copy `Noisy` values, and keep the drop order of the others. New: a move on one branch only, in a loop, out of a field, through `?`, into an `async` frame and into a closure; `drop` runs once in each case. `tests/ownership_tests.rs`: each diagnostic for a `Drop` type.

**Examples.** `examples/core/drop_single_owner.aic` (run) and `examples/core/drop_single_owner_invalid.aic` (`E1277`).

**Acceptance.**

- [ ] `drop` runs exactly once for each value, at the end of the scope of its owner.
- [ ] A `Drop` value needs no heap block of its own: a loop that creates 1,000,000 `Lease` values allocates nothing.
- [ ] `examples/core/discard_bindings.aic` and `examples/io/drop_trait_cleanup.aic` pass unchanged.
- [ ] `rg drop_cell src` finds nothing.

**Codes.** No new code. **Size.** M.

### 3.8 MEM-T9: Borrowed parameters in generated code

**Problem.** A function owns its parameters. A call that only reads a value adds a reference and the callee removes it, unless the call is the last use.

**Scope.**

- Direct calls use the inferred modes from 3.6. A borrowing parameter is neither counted by the caller nor released by the callee.
- The caller keeps the value alive during the call. A temporary is released after the call. A local that holds data and whose last use is this call is released right after the statement (rule 11), through the zeroed slot of MEM-T3.
- Conventions for calls whose target is not known: function values take every parameter; trait and `dyn` methods use the join over the implementations. A function whose own modes differ gets a wrapper. `async` calls take.
- Recursive tail calls: apply the tail-call rule, so that every call that is a guaranteed tail call today stays one (`try_emit_musttail_call`).
- `&mut self`: an argument that overlaps with the receiver is shared.
- `scripts/ci/leak-gate.py` compares the output of each example under `--check-leaks` with a normal run, for examples with a deterministic output. This finds a plain read of a released block.

Do it in two commits. First, only functions that are never used as a value, trait method or `async fn` borrow, so no wrapper is needed. Then add the wrappers.

**Files.** `src/codegen/generator_memory.rs`, `src/codegen/generator_core.rs`, `src/codegen/generator_control_flow.rs`, `src/codegen/generator_collections.rs`, `src/codegen/mod.rs`, `src/codegen/runtime/part01.c`, `scripts/ci/examples.sh`, `scripts/ci/leak-gate.py`, `docs/maintainer/ai-agent-implementation.md`.

**Tests.** `src/codegen/tests.rs`: no retain and no release for a borrowed argument in a loop; `musttail` is still there for each present test. `tests/memory_management_tests.rs`: the same function called directly, as a `Fn` value, through a trait bound and through `dyn`; an argument that is also the receiver; the same value borrowed and taken in one call; recursion between two functions; early release of a large value before a later call. Run them with `--check-leaks` and compare the output.

**Example.** `examples/core/borrowed_parameters.aic`: a long loop that passes strings, vectors and structs to functions that only read them. In the run list and the leak gate.

**Acceptance.**

- [ ] A string passed 50,000,000 times through a small function that reads it takes at most 1.5 times as long as before MEM-T2 (0.04 s on the reference machine; 0.47 s after MEM-T2).
- [ ] The object code of that loop calls neither `aic_rt_retain` nor `aic_rt_release`.
- [ ] `examples/core/tail_call_optimization.aic` and `examples/core/constant_memory.aic` keep their results and their constant memory.
- [ ] Peak memory of `constant_memory.aic` does not grow.

**Codes.** None. **Size.** L.

### 3.9 MEM-T10: Borrowing locals, patterns, loops and closures

**Problem.** `let name = user.name;`, a pattern binding, an item of a `for` loop and the captures of a short-lived closure each add a reference, also when they are only read.

**Scope.**

- Rule 7: aliases borrow while their source does not change, move or end. Otherwise they become owners, by a take of the part or a share.
- Last use for each part of a value, so that `User { name: u.name, tags: vec.push(u.tags, t) }` takes both fields out of `u`. The rest of `u` is released.
- `for` over a `Vec`: an index loop that borrows the items when they are only read; a loop that hands the items over when they are kept and the vector ends with the loop; a share for each kept item otherwise. Loops over ranges and iterators do not change.
- `match` takes a payload out of a scrutinee that is not read again.
- A closure that does not escape borrows its captures. "Does not escape" means that it is only called, or passed to a parameter that borrows.
- Update the share report: it now shows exactly the shares that generated code makes.

**Files.** `src/ownership.rs`, `src/last_use.rs`, `src/codegen/generator_memory.rs`, `src/codegen/generator_match.rs`, `src/codegen/generator_control_flow.rs`, `src/codegen/generator_place.rs`, `src/ir_builder.rs` if the `for` lowering needs a mark, `docs/reference/iterators.md`, `docs/reference/memory.md`.

**Tests.** `tests/memory_management_tests.rs`: for each kind of alias, the source is changed, moved, reassigned in a loop, or ended by an inner scope while the alias is used. A `for` body that changes the vector it goes through sees the old items, as today. An alias across `await`. A closure that is stored after it was used. All with `--check-leaks`, comparing the output. `src/codegen/tests.rs`: no counting in a reading `for` loop.

**Example.** `examples/core/borrowing_loops.aic`, in the run list and the leak gate.

**Acceptance.**

- [ ] `for x in v` over 3,000 items, 10,000 times, takes at most 1.25 times as long as before MEM-T2 (0.18 s on the reference machine; 0.84 s after MEM-T2).
- [ ] The number of shares that generated code makes for `examples/` and `std/` equals the report of 3.6. Element copies are listed separately (3 and 53 in the survey).
- [ ] No example changes its output.

**Codes.** None. **Size.** L. If it does not fit one session, land the `for` loop and `match` first, then locals and closures.

### 3.3 [#473]: `Box[T]` and recursive types

The issue stays as it is, with these decisions and additions:

- `Box[T]` is data, or unique when `T` is unique. A second owner is a share. The contents cannot be changed through a shared box: a change copies the cell first, as for a `Vec`.
- A pattern or `*b` borrows the contents. Keeping them takes them out when the box ends there, and shares them otherwise.
- Layout: one block with the usual header. The release routine of a recursive type works through a list of pending cells instead of calling itself.
- The infinite-size check of `E1294` names `Box` in its help text.

**Added acceptance.** A list with 1,000,000 cells is built, summed and released without a stack overflow, in debug and `--release`. A function that sums a tree and only reads it does no counting.

**Codes.** `E1337` and `E1338`; `E1339` is not used. **Examples.** `examples/core/box_list.aic`, `box_tree.aic`, `box_expression_ast.aic`.

### 3.4 [#472]: References

The issue stays as it is, with these decisions and additions:

- References are second-class (ADR 0002, "References"). `E1332` reports each way out and names the value type to use instead, with an automatic edit when that is enough.
- `Ref[T]` and `RefMut[T]` parameters are passed as pointers to the place of the caller. A `RefMut` to a field or an element first makes the storage of the owner unique, so a write never reaches another owner.
- A borrow ends at its last use. The place model of `src/ownership.rs` (overlap, joins, loops) decides conflicts. Do not build a second one in `src/typecheck.rs`: move the present lexical checks over.
- Rule 10 applies: nothing that is borrowed by a reference is taken or released.

**Added acceptance.** Writing through `RefMut[Vec[Int]]` does not change a vector that shared its storage before. A `Vec` that is changed through `RefMut` in a loop is copied at most once.

**Codes.** `E1332` to `E1336`. **Examples.** `examples/core/references.aic`, `element_references.aic`, `references_invalid.aic`.

### 3.5 [#474]: Panic boundary

The issue stays as it is, with these decisions and additions:

- What a frame releases is the set of places it owns at the call that panics. A zeroed slot means "nothing to do", so one cleanup routine for each scope is enough and no flags are needed. Borrowed parameters are never in the set.
- Use the unwind support of LLVM (`invoke` and `landingpad`), so that code without a panic pays nothing. A guaranteed tail call has nothing to release and stays a plain call. If a target has no unwind support, return an error value instead, as Koka does.
- The boundary takes everything it captures. `RefMut` cannot cross it. So no value that is half changed is visible afterwards.
- A panic inside `drop` during cleanup ends the process.
- A mutex whose guard is released by a panic is marked. The next lock reports it.

**Added acceptance.** A panic in a callee releases a value that the caller owns and the callee borrowed exactly once. The leak gate passes for a program that catches 10,000 panics.

**Codes.** `E1340` and `E1341`. **Examples.** `examples/core/drop_on_panic.aic`, `catch_panic.aic`, `catch_many_panics.aic`, `catch_panic_invalid.aic`, `catch_panic_reference_invalid.aic`, `examples/io/http_server_panic.aic`.

**Status.** Done, in three parts.

1. *Unwinding, `drop` on panic, `main` and tasks:* done.
   - *Which calls become `invoke`:* a call that a panic can leave, in a function that owns something at that point. The code generator writes down where each function starts and stops to own a value, and `src/codegen/unwind.rs` follows this through the blocks.
   - *What a landing pad releases:* all that the function owns at the call, the newest value first. Two calls with the same list share the code.
   - *Where a panic ends:* in a task, whose `join_value` then returns `Panic`, or in `main`, which ends the program with exit code 1. `drop` methods run in both cases.
   - *A panic in `drop`* does not keep the other values from their end. During another panic it ends the process.
2. *A boundary for the program:* done: a function that catches a panic, marked mutexes, and the leak test with 10,000 panics (`examples/core/catch_many_panics.aic`). Decided on 2026-12-24:
   - `std.panic` gets `fn catch[T](body: Fn() -> T) -> Result[T, PanicInfo]` with the effects of `body`, and `struct PanicInfo { message: String, line: Int, column: Int }`.
   - `E1340`: `body` captures a `RefMut`, or a value that holds one. The caller would see through it a value that the panic left half changed. Without it, nobody outside can see such a value: `body` owns all else that it captures, and the panic releases it.
   - `E1341`: `body` assigns to a captured variable, or changes it through `&mut self`. It replaces `E1289` there, so one line never gets both.
   - `lock` of a marked mutex returns `Err(Panic)`, and `clear_panic` removes the mark. A `RwLock` has the same rule, with `clear_rwlock_panic`.
3. *`std.http_server`:* done.
   - `serve_requests(conn, max_bytes, timeout_ms, handler)` answers the requests of one connection, with one boundary for each. The program keeps its loop for new connections, its tasks and its way to stop, so `std` decides none of them.
   - After a panic the client gets status 500 with an empty body and `connection: close`. `async_serve` does the same.
   - `serve_requests` follows the rules of HTTP for a connection: requests that come together, `connection: close` and `keep-alive`, HTTP/1.0, idle clients.
   - The soak test sends requests whose handler panics while it holds two locks.

Windows and WebAssembly (`wasm32`) have no unwinding: a panic ends the program there, as before. This is no open work but a [limit that stays](#limits-that-stay-by-decision), by a decision of 2026-12-24.

### 3.10 MEM-T11: Show parameter modes and check `#[no_share]`

**Problem.** Whether a function borrows or takes a parameter follows from its body. A caller who passes a unique value has to know it, and a change of a body can break callers. `count(m)` and `store(m)` look the same in the source, which is hard for a reader and for an AI agent that sees only one file.

**Scope.**

- `liyana context`, the symbol query, generated documentation and the hover text of the language server show `takes` or `borrows` for each parameter that is not plain.
- `docs/std-api-baseline.json` records the modes of parameters that can hold a unique value. `liyana std-compat --check` reports a change from borrow to take as incompatible and the opposite as compatible. Raise `schema_version` and read version 1 as "modes unknown".
- `#[no_share]` on a function: `E1372` for each share in it, with the later use and what keeps the value. Calls are not followed. An unknown place counts as a share.
- `E1277` for a value that a call took also points to the place in the called function that keeps the parameter, for example the `return`, the field or the further call. When that place is itself a call, it names the last function of the chain. The JSON output has the place as a labelled span. Today the message names only the function, so after an edit of a body the reader has to search for the cause.
- A guide of one page for AI agents, `docs/agent-recipes/memory-ownership.md`: which types move and which are shared, how to see the mode of a parameter, how to fix `E1277`, when `drop` runs, and which habits from Rust are not needed (lifetimes, `.clone()`, `&` for an argument that is only read). Each rule has a short program that compiles. 3.3 and 3.4 add `Box` and references to it.

**Files.** `src/context_query.rs`, `src/symbol_query.rs`, `src/docgen.rs`, `src/lsp.rs`, `src/std_policy.rs`, `src/parser.rs` (attribute target), `src/ownership.rs`, `src/diagnostic_codes.rs`, `docs/diagnostic-codes.md`, `docs/errors/catalog.md`, `docs/agent-tooling/schemas/context-response.schema.json`, `docs/std-api-baseline.json`, `docs/agent-recipes/`, `docs/agent-tooling/language-feature-playbook.md`.

**Tests.** `tests/e7_cli_tests.rs`, `tests/lsp_smoke_tests.rs`, `tests/diagnostic_catalog_tests.rs`, `tests/ownership_tests.rs`: modes in each output; a mode change in the baseline check; `#[no_share]` with and without a share, and on something that is not a function; `E1277` with the place in the called function, directly, through a second function, in another module, and for a generic function.

**Examples.** `examples/core/no_share.aic` and `no_share_invalid.aic` (`E1372`).

**Acceptance.**

- [ ] `liyana context` for `map.close_map` shows that it takes the map, and for `map.size` that it borrows it.
- [ ] Changing a `std` function from borrow to take fails `make docs-check`.
- [ ] `E1277` after a call shows the line that keeps the value, in text and in JSON.
- [ ] The programs in the guide for agents are checked by `make docs-check` or `make examples-check`.

**Codes.** `E1372` to `E1374` reserved. **Size.** M.

### 4.9 [#484]: Concurrency payloads

The issue stays as it is, with these decisions and additions:

- Sending takes. A routine for each type hands over blocks with one owner and copies blocks with several. It walks the value once and allocates only for the copies.
- `arc_new` takes its value and marks its blocks, and the blocks they contain, as shared between threads. A marked block has a count in a range of its own (negative, apart from the value for static data), and only marked blocks use atomic operations. `aic_rt_retain` and `aic_rt_release` keep one test on the fast path. `aic_rt_is_unique` is false for a marked block with several references, so a change copies it.
- `arc_get` returns a share of the marked value: O(1) and without a copy.
- `Mutex[T]` owns its value. A guard is an exclusive borrow, and `guard_set` takes.
- The tables of maps, buffers and files get their locks in 3.12, before this step.

**Added acceptance.** Sending a `Vec[String]` with one owner through a channel allocates nothing. Eight threads read one `Arc[Vec[String]]` under a thread sanitizer without a report. Single-threaded programs of 3.8 and 3.9 keep their times.

**Codes.** `E1363` and `E1364`.

### 3.11 MEM-T12: Reuse of blocks, and borrowed parameters of `Fn` values (optional)

Do this only if measurements after 3.9 and 3.3 show a need.

**Status.** Decided on 2026-12-26 with [the measurements of #585](ownership-optimizations.md#mem-t12): no reuse of blocks, because a program can change its cells in place today; no analysis for the uniqueness test; and borrowed parameters of `Fn` values by the type of the result, in an issue of its own. The text below is the plan from before.

**Scope.**

- When a value with one owner is taken apart and a value of the same size is built in the same branch, use its block again. This matters for `Box` cells in tree and list updates. Koka and Lean do the same.
- Leave out the uniqueness test where the analysis proves that the value was built in the function and never shared.
- Let a `Fn` parameter borrow when every closure that reaches it does. This removes the shares in `Option.filter` and in the iterator filter (2 of the 34 remaining sites in `std`) and in programs that pass callbacks.

**Files.** `src/ownership.rs`, `src/codegen/generator_memory.rs`, `src/codegen/generator_match.rs`, `src/codegen/runtime/part01.c`.

**Tests and example.** `src/codegen/tests.rs` for each case with and without reuse, and `examples/core/box_map_in_place.aic` in the leak gate.

**Acceptance.**

- [ ] Mapping a function over a list with 1,000,000 cells that has one owner allocates no new cell.
- [ ] A list with a second owner stays unchanged by the same call.

**Codes.** None. **Size.** M.

### 3.12 MEM-T13: Runtime tables that several threads can use

**Problem.** `aic_rt_maps`, `aic_rt_buffers` and the table of files are shared by all threads and have no lock. Opening a map can move the table while another thread reads it. A correct program with three tasks that use their own maps crashes.

**Scope.**

- Make every table of the runtime that is shared by the process safe: maps, buffers, files, processes, sockets, TLS, routers. Go through all `static` variables in `src/codegen/runtime/part*.c` and record for each one why it is safe.
- A slot must not move while a thread uses it: use a table of blocks with fixed addresses instead of `realloc`.
- Taking and returning a slot is O(1), with a list of free slots. Today `aic_rt_map_new` searches from the start.
- Reading or changing one map takes no lock that all maps share. A map has one owner, so its entries need none. Where several threads can reach one object through ids, it gets its own lock.
- This moves the item about the tables from 4.9 to here.

**Files.** `src/codegen/runtime/part01.c` to `part05.c`, `docs/io-concurrency-runtime.md`, `docs/maintainer/ai-agent-implementation.md`.

**Tests.** `tests/execution_tests.rs`: several tasks that open, use and close maps, sets, buffers and files at the same time, with checked results; a stale id is still refused. A run of these programs under ThreadSanitizer.

**Example.** `examples/io/maps_in_threads.aic`, with a checked sum, in the run list and the leak gate.

**Acceptance.**

- [ ] The program from the review passes 100 runs in a row, and ThreadSanitizer reports nothing.
- [ ] A loop on one thread that creates and drops maps is not slower than before.

**Codes.** None. **Size.** M.

### 3.13 MEM-T14: Memory test gates

**Problem.** The analysis now decides when memory is freed, so an error in it is a use after free. The present tests cover only the programs that somebody wrote.

**Scope.**

- **AddressSanitizer:** `make examples-asan-check` runs every example with `--asan`. AddressSanitizer sees each read of a released block, also when the output does not change.
- **ThreadSanitizer:** `liyana run --tsan`, and a gate for all examples and tests that use threads.
- **Reference mode:** a hidden compiler option that turns off all borrowing and last-use transfer, so that each copy is counted. Its result is the correct one by construction. The gate builds each example in both modes and compares output, order of `drop`, and leaks.
- **Generated programs:** a generator of small, well-typed programs that move, share, borrow and change strings, vectors, structs, enums, closures and `Drop` values, with branches, loops and early exits. Each program runs in both modes and under `--check-leaks`. A fixed seed and a small number in `make ci`; a large number in the nightly job. A failure prints the seed and a reduced program.
- Keep the added time in `make ci` below three minutes. The rest runs nightly, on Linux and macOS.

**Files.** `src/main.rs`, `src/cli_contract.rs`, `src/toolchain.rs`, `src/codegen/generator_memory.rs`, `scripts/ci/`, `Makefile`, `.github/workflows/ci.yml`, `.github/workflows/nightly-fuzz.yml`, `docs/verification-quality/`.

**Tests.** The gates are tests themselves. In addition, prove that they work: an error put into the analysis on purpose (a borrow instead of a share) must be found by the generator, and a missing lock by ThreadSanitizer. Record both in the hand-over; do not commit the errors.

**Acceptance.**

- [x] All gates pass, with 100,000 generated programs in one run (macOS, 2026-12-24; the nightly job has not run yet, because nothing is pushed).
- [x] Both errors put in on purpose are found.

**Codes.** None. **Size.** M.

### 3.14 MEM-T15: Out of memory and stack overflow

**Problem.** The runtime returns null or an error code when memory runs out, and most callers ignore it. The program goes on with missing data or crashes. A stack overflow ends the process without a message.

**Scope.**

- One rule: an allocation that the program did not ask to handle never fails silently. The process ends with a message that names the size and a fixed exit code. It does not unwind, because `drop` could need memory.
- Apply it in the allocator itself, so that no caller has to test. Then remove the tests that became dead, and the ignored error results in generated code.
- Sizes that overflow are treated the same way.
- `vec.try_reserve(v, n) -> Result[Vec[T], ...]` for programs that must handle large requests from outside. Limits on input (JSON, HTTP) stay errors as today.
- Stack overflow: a handler on its own stack prints a message for the main thread and for tasks. Tasks get a documented stack size.

**Files.** `src/codegen/runtime/part01.c` to `part05.c`, `src/codegen/generator_collections.rs`, `src/codegen/generator_core.rs`, `std/vec.aic`, `docs/reference/memory.md`, `docs/std-api-baseline.json`.

**Tests.** `tests/execution_tests.rs`: a test switch in the runtime makes the n-th allocation fail; for every n the program either gives the right output or ends with the message. `try_reserve` with a size that cannot work. Deep recursion on the main thread and in a task.

**Example.** `examples/core/try_reserve.aic`.

**Acceptance.**

- [ ] With a failure at each allocation in turn, no example of a chosen set prints a wrong result, hangs or crashes without the message.
- [ ] The speed programs of 3.8 and 3.9 keep their times.

**Codes.** None. **Size.** M.

### 3.15 MEM-T16: Owners for channels, locks, tasks and sockets

**Problem.** `Sender`, `Receiver`, `Mutex[T]`, `RwLock[T]`, tasks, scopes, sockets, listeners, processes and routers are plain ids. Nothing closes them, some cannot be closed at all, and their tables are small and fixed. A server that makes one lock for each request stops working after 128 requests.

**Scope.** (Decided on 2026-12-23, see [the decision](#decision-for-315).)

- **Counted:** `Sender`, `Receiver`, `Mutex[T]`, `RwLock[T]`. Copies stay allowed, because threads share them. Each copy adds an atomic count, and the last one closes the object and releases what it stores.
- When the last `Sender` ends, a waiting receiver gets `Closed` after the values that are still in the queue. When the last `Receiver` ends, the queue is emptied and senders get `Closed`.
- **Unique:** sockets, listeners, TLS streams, processes and routers, like `FileHandle` today.
- **Tasks:** dropping a `Task` lets it run to its end and then releases its result. Scopes keep their rule.
- Tables grow as in 3.12. A constructor that fails for another reason returns an error (4.9).
- **Cycles.** A lock can now contain itself, for example a `Mutex` in a struct that the same mutex stores. Such a cycle is never released. It is a leak and not a memory error; `--check-leaks` reports it by type, and `docs/reference/memory.md` describes it. An emptied queue breaks the usual case of a message that carries its own reply channel. Rule 12 of ADR 0002 gets this exception.
- **Writing to a closed TLS peer** returns an error. Today it can end the program with `SIGPIPE` (exit code 141), because OpenSSL writes to the socket itself and does not suppress the signal.
- [#495] then only adds states and closed constructors.

**Files.** `src/ownership.rs`, `src/ownership/intrinsics.rs`, `src/codegen/generator_memory.rs`, `src/codegen/runtime/part03.c`, `part04.c`, `part05.c`, `std/concurrent.aic`, `std/net.aic`, `std/tls.aic`, `std/proc.aic`, `std/router.aic`, `docs/adr/0002-ownership-memory-model.md`, `docs/reference/memory.md`, `docs/io-concurrency-runtime.md`.

**Tests.** `tests/handle_cleanup_tests.rs`: the last copy closes, on each way out of a scope and in another thread; both ends of a channel; a task that is dropped before it ends. `tests/ownership_tests.rs`: `E1277` for a socket used after a move. More than 10,000 of each object, one after the other and 1,000 at the same time.

**Examples.** `examples/io/channels_close_themselves.aic` and, for the unique types, `examples/io/socket_moved_invalid.aic` (`E1277`).

**Acceptance.**

- [x] Creating and dropping 100,000 mutexes and channels keeps the memory constant.
- [x] `--check-leaks` lists open objects of all these types.
- [x] Every example and `std` module compiles, or the change is listed with its migration.

**Codes.** `E1277` covers it. **Size.** L.

**Status.** Done, in three parts. The first: counted channels and locks, guards that give their lock back, tables without a fixed size for them, and the exception for cycles. The second: sockets, listeners, TLS streams, processes and routers with one owner, their tables, and writing to a closed TLS peer. The third: tasks, scopes, atomics, thread-locals and pools. Details: 3.15 in the [execution plan](execution-plan.md).

- *Different from the plan:* a guard is part of this step, because a lock can only end after its guard. A guard whose value moved out closes its lock.
- *Also counted:* `Task`, `AtomicInt`, `AtomicBool`, `ThreadLocal` and `Pool`. The last copy of a pool closes it.
- *Later:* the async operations of `std.fs`, `std.net` and `std.tls` were plain ids after this step, and the program had to wait for each one. They count their copies now, too: [Async Operations End by Themselves](../io-concurrency-runtime.md#async-operations-end-by-themselves).

### 3.16 MEM-T17: Take values out of containers, and views of large buffers

**Problem.** A unique value cannot leave the middle of a `Vec`, and a vector that was shortened keeps its whole buffer.

**Scope.**

- `vec.take_at(v, i) -> (Option[T], Vec[T])` and `vec.swap_remove(v, i) -> (Option[T], Vec[T])`, for every `T`. The help of `E1327` for an element names them.
- When removal leaves less than a quarter of a large buffer in use, the elements move to a buffer of the right size. The cost stays O(1) for each removal on average.

**Files.** `std/vec.aic`, `src/ownership.rs`, `src/ownership/intrinsics.rs`, `src/codegen/generator_collections.rs`, `src/codegen/runtime/part01.c`, `docs/reference/memory.md`, `docs/errors/catalog.md`, `docs/std-api-baseline.json`.

**Tests.** `tests/memory_management_tests.rs`: take a map and a `Drop` value out of a vector, first, middle, last and out of range, with one close for each; the peak memory of the view program from the review.

**Example.** `examples/core/take_from_vec.aic`.

**Acceptance.**

- [ ] The view program from the review holds less than 100 KB instead of 13.2 MB.
- [ ] Removing 1,000,000 items from the front is not slower than before by more than 10%.

**Codes.** None. **Size.** S.

### 3.17 MEM-T18: Production gate

**Problem.** "Ready for production" needs a definition that can be checked.

**Scope.** The memory management is ready when all of this is true on Linux and macOS. The step adds what is missing and records the results.

- [ ] Every entry of "Gaps that must be closed" is closed, with a test that failed before.
- [ ] All gates of 3.13 pass, and the nightly tests have been green for seven full runs in a row. A full run has 100,000 random programs that no run had before, half of them on Linux and half on macOS, and all other steps of the nightly workflow on both systems. It counts on GitHub and on a local machine, and at least one of the seven is on GitHub. [What a full run is](../verification-quality/memory-gates.md#what-a-full-run-is) has the details. (Decision of the owner on 2026-12-25. Before, only the runs of the nightly job on GitHub counted.)
- [ ] A soak test: an HTTP server with JSON, maps, tasks, channels and a handler that panics now and then serves 1,000,000 requests. The resident memory after 100,000 requests and at the end differs by less than 5%, and no object is open at the end.
- [ ] The speed programs of 3.2, 3.8 and 3.9 are within their targets, and a gate reports a loss of more than 20%.
- [x] `docs/reference/memory.md` describes the model without references to unfinished work, and has a section on limits that stay.
- [x] A test with AI agents: about 20 small tasks that need memory rules (store a handle, pass it on, edit a function so that it keeps a parameter, change a shared vector, order of `drop`). An agent gets the guide of 3.10 and the compiler, but no other help. Record for each task whether the result is right and how many times the agent had to correct a compile error. Every cause that shows up in two or more tasks is fixed in a message or in the guide, or is listed as a limit. This runs by hand and not in CI, because it needs a model.
- [ ] No open issue describes a crash, leak or wrong result caused by memory management.

**Files.** `scripts/ci/`, `benchmarks/`, `Makefile`, `.github/workflows/`, `docs/reference/memory.md`, `docs/prod-readiness/language-production-roadmap.md`.

**Status.** In progress.

- *Soak test:* `make memory-soak-nightly` sends 1,000,000 requests to an HTTP server with JSON, maps, tasks and channels, and `make memory-soak` sends 100,000 in `make ci`. On macOS the memory is 1,600 KiB after 100,000 requests and at the end, and no object is open. See [Soak test](../verification-quality/memory-gates.md#soak-test). One of 16 handlers panics (3.5). Open: the first run on Linux. The nightly workflow has the step for it.
- *Speed gate:* `make memory-speed`, part of `make ci`, compares the instructions and cycles of seven programs of 3.2, 3.8 and 3.9 with a baseline and fails for a loss of more than 20%. All programs are within the targets of their steps. See [Speed gate](../verification-quality/memory-gates.md#speed-gate). On Linux it counts the instructions with Cachegrind. It compares the output of each program too, always ends with a result and a reason, and on the Linux runners of GitHub it fails without a result (#591). On another Mac the gate judges only after `--record`.
- *Linux:* the job `memory-linux` in `ci.yml` runs the gates of 3.13, the soak test with 100,000 requests, the speed gate and the check of the agent tasks for each push. The nightly workflow runs 1,000,000 requests and 50,000 random programs there. See [Where the gates run](../verification-quality/memory-gates.md#where-the-gates-run). On 2026-12-25 the job passed for the first time, on `cd650078`. Open: the seven full runs, see [Full runs on a local machine](../verification-quality/memory-gates.md#full-runs-on-a-local-machine).
- *Test with AI agents:* 27 tasks in [`benchmarks/agent-tasks/`](../../benchmarks/agent-tasks/README.md), each with a check that runs without a person, and `scripts/ci/agent-tasks.py`, which gives them to an agent and records the results. `make agent-tasks-check`, part of `make ci`, tests the tasks themselves. References (3.4) and panics (3.5) have three tasks each. On 2026-12-24 one model worked on all of them: 27 of 27 right, 26 without a compile error. The causes that two or more agents named are corrected in the guide and in three help texts, see [Results](../../benchmarks/agent-tasks/README.md#results). Open: `liyana context` mixes functions with the same name in different modules.
- *Reference page:* `docs/reference/memory.md` describes the model of ADR 0002 and has the section [Limits that stay](../reference/memory.md#limits-that-stay). References (3.4) and panics (3.5) have a section each. On 2026-12-24 every statement of the page was compared with the compiler, with about 280 small programs.

**Codes.** None. **Size.** M.

## After the acceptance of ADR 0002

1. Done: its status is accepted, and ADR 0001 says which rules it replaces.
2. Done: the execution plan names the new design for Wave 3 and has the rows 3.6 to 3.11.
3. Open: create the issues MEM-T7 to MEM-T18 from this file, and add a comment to [#472], [#473], [#474] and [#484] with their section.

## Decisions for the user

The three decisions are in [ADR 0002](../adr/0002-ownership-memory-model.md#decisions-for-the-user). The owner accepted all three recommendations on 2026-12-23. The table says what a later change of a decision would cost:

| Decision | If it changes later |
|---|---|
| 1. Automatic share for data | An error adds a `copy` operator to 3.6, and edits at 54 reuse sites and 56 element copies before 3.8. A warning adds a code from the range `E6008`+ and the same number of warnings |
| 2. One owner for `Drop` types | 3.7 is dropped. 3.8 and 3.9 keep the exception for drop cells, and `drop` stays at the last copy |
| 3. Second-class references | 3.4 needs lifetimes for stored and returned references and becomes much larger. The other steps do not change |

### Decision for 3.15

Accepted on 2026-12-23: sockets, listeners, TLS streams, processes and routers become unique and close themselves, like files. A program that uses a copy after a move gets `E1277`, so some programs must change.

The rejected alternative keeps them as ids that are closed by hand. It changes no program, but a forgotten close stays a leak. That leak ends a server after 128 sockets or, with growing tables, when the system has no file descriptors left.

Channels and locks do not depend on this decision: counting their copies keeps every program valid. One result changes: a receiver whose senders are all gone gets `Closed` instead of waiting forever.

[#424]: https://github.com/keaz/aicore/issues/424
[#470]: https://github.com/keaz/aicore/issues/470
[#471]: https://github.com/keaz/aicore/issues/471
[#472]: https://github.com/keaz/aicore/issues/472
[#473]: https://github.com/keaz/aicore/issues/473
[#474]: https://github.com/keaz/aicore/issues/474
[#481]: https://github.com/keaz/aicore/issues/481
[#483]: https://github.com/keaz/aicore/issues/483
[#484]: https://github.com/keaz/aicore/issues/484
[#495]: https://github.com/keaz/aicore/issues/495
