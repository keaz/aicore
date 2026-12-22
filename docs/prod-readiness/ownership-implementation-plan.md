# Ownership model: implementation plan

- Status: proposed, together with [ADR 0002](../adr/0002-ownership-memory-model.md). Start only when that record is accepted.
- Date: 2026-12-22
- Fits into: Wave 3 of the [execution plan](execution-plan.md). Its rules for every item apply here too.

The plan turns the memory model of MEM-T2 ([#470]) and MEM-T3 ([#471]) into the one of ADR 0002 in small steps. Each step fits one session, leaves `main` green and free of leaks, and is useful on its own. If the work stops after any step, the compiler is in a consistent state.

## Order

| # | Item | Issue | Size | Needs | Changes programs? |
|---|---|---|---|---|---|
| 3.2 | Moves, last-use transfer, moves of handles | [#471], in progress | L | done first, as planned | no further change |
| 3.6 | Ownership summaries for all data, share report | MEM-T7, needs issue | M | 3.2 | no |
| 3.7 | Types with `Drop` have one owner | MEM-T8, needs issue | M | 3.6 | yes: a copy of a `Drop` value is `E1277` |
| 3.8 | Borrowed parameters in generated code | MEM-T9, needs issue | L | 3.6, 3.7 | no |
| 3.9 | Borrowing locals, patterns, loops and closures | MEM-T10, needs issue | L | 3.8 | no |
| 3.3 | `Box[T]` and recursive types | [#473] | L | 3.8 | no |
| 3.4 | References: dereference, write-through, flow-sensitive | [#472] | L | 3.8 | yes: stored or returned references are `E1332` |
| 3.5 | Panic boundary, `drop` on panic | [#474] | M | 3.7, 3.9 | no |
| 3.10 | Show parameter modes, `#[no_share]` | MEM-T11, needs issue | S | 3.6 | no |
| 4.9 | Native concurrency payloads, `Arc` with shared access | [#484] | M | 3.7, 3.9 | as its issue says |
| 3.11 | Reuse of blocks, borrowed parameters of `Fn` values | MEM-T12, needs issue | M | 3.9, 3.3 | no |

Work through it in this order. 3.10 can run in parallel with 3.8 or later. 3.3 and 3.4 do not depend on each other, but both change `src/typecheck.rs` and `src/codegen/generator_memory.rs`, so run them one after the other. 3.11 is optional: decide after measuring 3.9.

Why 3.7 comes before the speed work: today a `Drop` value is a counted block whose release is visible, and code generation has an exception for it in several places (`type_is_transferable`, copies, closures). Removing the exception first makes 3.8 and 3.9 smaller. The breaking change also reaches users while few programs have a `Drop` impl.

## Changes to existing issues

| Issue | Order | Scope |
|---|---|---|
| [#471] | unchanged | unchanged. Finish it as planned. It does not need to use the free codes `E1329` to `E1331` |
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
| `E1372` | 3.10 | a function marked `#[no_share]` needs a second owner |

`E1332` and `E1333` are in the block of #472. `E1372` is the first unassigned code: add the row `E1372` to `E1374` for MEM-T11 to the table in the execution plan and shorten the unassigned range. The other steps need no new code. Shares are not a diagnostic, because they are not a mistake.

## Checks for every step

In addition to the rules of the execution plan:

1. `make examples-leak-check` reports no leak, no open handle and no use of a released block.
2. The outputs of all examples are the same as before the step, except for examples that the step changes on purpose.
3. The outputs are also the same under `--check-leaks`. That mode already fills a released block with a pattern and keeps it in quarantine, so a borrow that outlives its owner reads the pattern. The runtime reports a retain or release of such a block, but not a plain read of it. Therefore 3.8 makes the leak gate compare outputs with a normal run.
4. The speed programs of the step are measured in `--release`, before and after, on the same machine, one at a time. Run them under a memory guard and with low parallelism.
5. `aic bench` stays within its budgets.
6. `docs/reference/memory.md` and `docs/ai-agent-implementation.md` describe the new behavior.

## Steps

Each section is the draft of its issue. Copy it into the "Language roadmap task" template, with the epic [#424] and the labels `lang-prod-readiness` and `story`.

### 3.6 MEM-T7: Ownership summaries for all data, and a report of shares

**Problem.** The compiler knows for each function which handles it uses and which it takes over, but not for `String`, `Vec` and other data. So nobody can see where a second owner is needed, and code generation cannot use the information.

**Scope.**

- Classify types as plain, data or unique in one place. `src/ownership.rs` (`touches_handles`, `holds`) and `src/codegen/generator_memory.rs` (`type_is_transferable`) use it.
- Compute `ParamMode` for data parameters with the same summaries, rules 4 to 8 of ADR 0002, and the tail-call rule. Extend the table of intrinsics (`known_summary`) to every intrinsic with a data parameter. An intrinsic without an entry takes its data arguments, and a test fails for it.
- Record for each kept value whether it is taken or shared, with the later use. For data an unknown case is a share and never an error.
- Compute summaries for groups of functions that call each other, in call order, instead of rounds over the whole program. `MAX_SUMMARY_ROUNDS` then only guards one group.
- `aic check --report-shares`, also with `--json`: place, type, what keeps the value, later use, whether it is in a loop. Add it to `src/cli_contract.rs` and to the schema `docs/agent-tooling/schemas/check-response.schema.json`.
- Generated code does not change.

**Files.** `src/ownership.rs`, `src/last_use.rs`, `src/ir.rs` (`Program::ownership`), `src/driver.rs`, `src/main.rs`, `src/cli_contract.rs`, `docs/cli-contract.md`, `docs/reference/memory.md`.

**Tests.** `tests/ownership_tests.rs`: one test for each rule with the expected modes; recursion between functions; the tail-call rule; generic functions; contracts that read a parameter after the body. `tests/e7_cli_tests.rs`: the report as text and JSON. Every intrinsic with a data parameter is in the table.

**Example.** `examples/core/ownership_shares.aic`: borrowed twice, taken at the last use, one real share. `scripts/ci/examples.sh` runs it and compares the report with an expected one.

**Acceptance.**

- [ ] The report for `examples/` and `std/` agrees with the survey in ADR 0002 (20 and 34 reuse sites). Each difference is explained in the issue.
- [ ] The generated LLVM of all examples is the same as before.
- [ ] `aic bench` is within its budgets.

**Codes.** None. **Size.** M.

### 3.7 MEM-T8: Types with a `Drop` impl have one owner

**Problem.** A value with a `Drop` impl can be copied. `drop` then runs for the last of the copies, which the source does not show, and each such value needs an extra counted block (a drop cell).

**Scope.**

- Types with a `Drop` impl, and everything that contains them, are unique. `E1277`, `E1278`, `E1327` and `E1328` apply to them. The message says that the type has a `drop` method and which part of the value has it.
- `Map` and `Set` need no change: they already reject every struct and enum as a value (`E1292`).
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

**Files.** `src/codegen/generator_memory.rs`, `src/codegen/generator_core.rs`, `src/codegen/generator_control_flow.rs`, `src/codegen/generator_collections.rs`, `src/codegen/mod.rs`, `src/codegen/runtime/part01.c`, `scripts/ci/examples.sh`, `scripts/ci/leak-gate.py`, `docs/ai-agent-implementation.md`.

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

**Codes.** `E1337` to `E1339`. **Examples.** `examples/core/box_list.aic`, `box_tree.aic`, `box_expression_ast.aic`.

### 3.4 [#472]: References

The issue stays as it is, with these decisions and additions:

- References are second-class (ADR 0002, "References"). `E1332` reports each way out and names the value type to use instead, with an automatic edit when that is enough.
- `Ref[T]` and `RefMut[T]` parameters are passed as pointers to the place of the caller. A `RefMut` to a field or an element first makes the storage of the owner unique, so a write never reaches another owner.
- A borrow ends at its last use. The place model of `src/ownership.rs` (overlap, joins, loops) decides conflicts. Do not build a second one in `src/typecheck.rs`: move the present lexical checks over.
- Rule 10 applies: nothing that is borrowed by a reference is taken or released.

**Added acceptance.** Writing through `RefMut[Vec[Int]]` does not change a vector that shared its storage before. A `Vec` that is changed through `RefMut` in a loop is copied at most once.

**Codes.** `E1332` to `E1336`. **Examples.** `examples/core/references.aic`, `references_invalid.aic`.

### 3.5 [#474]: Panic boundary

The issue stays as it is, with these decisions and additions:

- What a frame releases is the set of places it owns at the call that panics. A zeroed slot means "nothing to do", so one cleanup routine for each scope is enough and no flags are needed. Borrowed parameters are never in the set.
- Use the unwind support of LLVM (`invoke` and `landingpad`), so that code without a panic pays nothing. A guaranteed tail call has nothing to release and stays a plain call. If a target has no unwind support, return an error value instead, as Koka does.
- The boundary takes everything it captures. `RefMut` cannot cross it. So no value that is half changed is visible afterwards.
- A panic inside `drop` during cleanup ends the process.
- A mutex whose guard is released by a panic is marked. The next lock reports it.

**Added acceptance.** A panic in a callee releases a value that the caller owns and the callee borrowed exactly once. The leak gate passes for a program that catches 10,000 panics.

**Codes.** `E1340` and `E1341`.

### 3.10 MEM-T11: Show parameter modes and check `#[no_share]`

**Problem.** Whether a function borrows or takes a parameter follows from its body. A caller who passes a unique value has to know it, and a change of a body can break callers.

**Scope.**

- `aic context`, the symbol query, generated documentation and the hover text of the language server show `takes` or `borrows` for each parameter that is not plain.
- `docs/std-api-baseline.json` records the modes of parameters that can hold a unique value. `aic std-compat --check` reports a change from borrow to take as incompatible and the opposite as compatible. Raise `schema_version` and read version 1 as "modes unknown".
- `#[no_share]` on a function: `E1372` for each share in it, with the later use and what keeps the value. Calls are not followed. An unknown place counts as a share.

**Files.** `src/context_query.rs`, `src/symbol_query.rs`, `src/docgen.rs`, `src/lsp.rs`, `src/std_policy.rs`, `src/parser.rs` (attribute target), `src/ownership.rs`, `src/diagnostic_codes.rs`, `docs/diagnostic-codes.md`, `docs/errors/catalog.md`, `docs/agent-tooling/schemas/context-response.schema.json`, `docs/std-api-baseline.json`.

**Tests.** `tests/e7_cli_tests.rs`, `tests/lsp_smoke_tests.rs`, `tests/diagnostic_catalog_tests.rs`, `tests/ownership_tests.rs`: modes in each output; a mode change in the baseline check; `#[no_share]` with and without a share, and on something that is not a function.

**Examples.** `examples/core/no_share.aic` and `no_share_invalid.aic` (`E1372`).

**Acceptance.**

- [ ] `aic context` for `map.close_map` shows that it takes the map, and for `map.size` that it borrows it.
- [ ] Changing a `std` function from borrow to take fails `make docs-check`.

**Codes.** `E1372` to `E1374` reserved. **Size.** S.

### 4.9 [#484]: Concurrency payloads

The issue stays as it is, with these decisions and additions:

- Sending takes. A routine for each type hands over blocks with one owner and copies blocks with several. It walks the value once and allocates only for the copies.
- `arc_new` takes its value and marks its blocks, and the blocks they contain, as shared between threads. A marked block has a count in a range of its own (negative, apart from the value for static data), and only marked blocks use atomic operations. `aic_rt_retain` and `aic_rt_release` keep one test on the fast path. `aic_rt_is_unique` is false for a marked block, so a change copies it.
- `arc_get` returns a share of the marked value: O(1) and without a copy.
- `Mutex[T]` owns its value. A guard is an exclusive borrow, and `guard_set` takes.
- The tables of maps, buffers and files need a lock (found in MEM-T2).

**Added acceptance.** Sending a `Vec[String]` with one owner through a channel allocates nothing. Eight threads read one `Arc[Vec[String]]` under a thread sanitizer without a report. Single-threaded programs of 3.8 and 3.9 keep their times.

**Codes.** `E1363` and `E1364`.

### 3.11 MEM-T12: Reuse of blocks, and borrowed parameters of `Fn` values (optional)

Do this only if measurements after 3.9 and 3.3 show a need.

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

## When ADR 0002 is accepted

1. Set its status to accepted, and add a line to ADR 0001 that says which rules it replaces.
2. In the execution plan, update the "Design" line of Wave 3, add rows 3.6 to 3.11 in the order above, and add the code row for MEM-T11.
3. Create the issues MEM-T7 to MEM-T12 from this file, and add a comment to [#472], [#473], [#474] and [#484] with their section.

## Decisions for the user

The three decisions are in [ADR 0002](../adr/0002-ownership-memory-model.md#decisions-for-the-user). They affect these steps:

| Decision | If the answer differs from the recommendation |
|---|---|
| 1. Automatic share for data | An error adds a `copy` operator to 3.6, and edits at 54 reuse sites and 56 element copies before 3.8. A warning adds a code from the range `E6008`+ and the same number of warnings |
| 2. One owner for `Drop` types | 3.7 is dropped. 3.8 and 3.9 keep the exception for drop cells, and `drop` stays at the last copy |
| 3. Second-class references | 3.4 needs lifetimes for stored and returned references and becomes much larger. The other steps do not change |

[#424]: https://github.com/keaz/aicore/issues/424
[#470]: https://github.com/keaz/aicore/issues/470
[#471]: https://github.com/keaz/aicore/issues/471
[#472]: https://github.com/keaz/aicore/issues/472
[#473]: https://github.com/keaz/aicore/issues/473
[#474]: https://github.com/keaz/aicore/issues/474
[#484]: https://github.com/keaz/aicore/issues/484
[#495]: https://github.com/keaz/aicore/issues/495
