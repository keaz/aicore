# AI Agent Implementation Guide (E4 + E5 + E6 + E7 + E8 + E9)

*For the maintainer of AICore.*

This document is implementation-oriented and intended for autonomous contributors working on compiler/runtime/package changes.

Wave 5 numeric adoption planning artifacts:

- `docs/maintainer/numeric-api-adoption-wave5.md`
- `docs/maintainer/numeric-api-adoption-wave5.json`

## Wave 5D Migration Markers (`#333`)

- Agent-facing Wave 5D example markers: `wave5_migration_buffer_u32`, `wave5_numeric_end_to_end`.
- Canonical verification snippet style should keep explicit test-suite selection (`--test`) to avoid command-shape drift.
- Numeric drift + command policy guard reference: `tests/unit_tests.rs` (`unit_wave5d_docs_examples_and_command_policy_markers_are_present`).
- Docs/examples CI wiring guard reference: `tests/agent_recipe_tests.rs` (`wave5d_numeric_docs_examples_and_ci_policy_are_consistent`).

```bash
cargo run --quiet --bin aic -- check examples/data/wave5_migration_buffer_u32.aic
cargo run --quiet --bin aic -- run examples/data/wave5_migration_buffer_u32.aic
cargo run --quiet --bin aic -- check examples/data/wave5_numeric_end_to_end.aic
cargo run --quiet --bin aic -- run examples/data/wave5_numeric_end_to_end.aic
cargo test --locked --test unit_tests unit_wave5d_docs_examples_and_command_policy_markers_are_present
cargo test --locked --test agent_recipe_tests wave5d_numeric_docs_examples_and_ci_policy_are_consistent
```

The rules of the language are in [the reference](../reference/syntax.md). For services, see [the guide for REST services](../agent-recipes/rest-services.md).

## Pipeline Touch Points

- Frontend orchestration: `src/driver.rs`
- Build cache: `src/build_cache.rs` keeps the objects (checksum, size, rights) and never fails. `src/codegen/objects.rs` starts `clang` and makes the key of an object: the text that `clang` reads, the output of `clang -###`, the files of the compiler, and the variables in `VARIABLES_OF_CLANG`. The path of the work folder must not come into an object, because the next build has another one. So a new option for `clang` needs nothing, but a new input that is in neither of these (a file, a variable) must go into the key and gets a row in `tests/build_cache_tests.rs`. A release build joins the program with the C runtime (`Source::joined`, [how](../llvm-backend.md#optimization-across-the-c-runtime)): the key of its object has the key of the runtime in it. Only the functions of the runtime that the LLVM IR names come in, so a function that LLVM calls by itself, such as `__muloti4`, needs `__attribute__((used))`. Never add a list of dependencies between functions or modules.
- Large debug programs: `src/codegen/parts.rs` divides the finished LLVM IR into modules ([design](../llvm-backend.md#large-programs-in-parts)). A build is fast after a small change only when the text of the other parts stays the same. So three things need care in the generator. A name with a number that counts through the program must be one that `number_in` finds. A runtime function that gets a line of the source must be in `PANICS`. A new kind of line in the module, such as metadata, needs a branch in `Module::read`, or large programs are not divided any more. Such a mistake makes builds slower and not wrong. The table in `a_changed_program_in_parts_is_the_one_of_a_clean_build` (`tests/build_cache_tests.rs`) shows it, and `make cached-builds` compares programs in parts with whole ones.
- Types in the code generator: `LType::Struct` and `LType::Enum` share their layout (`Rc`), and `llvm_type` can give a name instead of a text (`src/codegen/type_names.rs`). Do not read the text of a type without `type_names::text_of`. After `Rc::make_mut` on a layout, set `llvm` to its default, or the copy keeps the old LLVM type.
- Temporary folders: `src/work_dir.rs`. Never build a path from `std::env::temp_dir()` for a command; create a `WorkDir` and keep it as long as the files are used. Dropping it removes the folder. For the case that a signal ends `aic`, a small shell in a process group of its own waits for the end of a pipe that only `aic` holds, and removes the folder then (not on Windows). `tests/work_dir_tests.rs` counts the folders that are left after `run`, `build`, `test` and interrupted commands.
- Package loading and imports: `src/package_loader.rs`
- The programs that `aic check <folder>` checks for a package: `src/package_check.rs`. It calls the frontend for `main` and then for each file under `src` that no checked program has (`module_files`), files that others import last. `aic check`, `aic diag` and the daemon use it. Tests: `tests/check_package_tests.rs`
- Searches for `.aic` files in a folder: each one asks `is_hidden` in `src/package_workflow.rs` for each entry and skips a name that begins with a point, also `src/build.rs`, which embeds `std`. The path that the user named is not asked. `is_part_of_package` is the rule for what a package has (checksum, publish, install, git). Tests: `tests/hidden_files_tests.rs`
- Project root search for every path argument: `src/project_root.rs`
- Manifest/lock/checksum/cache: `src/package_workflow.rs`; packages from git: `src/package_git.rs`
- One name for each type: `src/type_names.rs` (see [Equal Type Names](#equal-type-names))
- Effects normalization + validation: `src/effects.rs`, `src/typecheck.rs`
- Type/effect checking + generic instantiation recording: `src/typecheck.rs`
- Contract static verification + runtime lowering: `src/contracts.rs`
- LLVM backend + runtime ABI: `src/codegen/`
- API doc generation: `src/docgen.rs`
- Std compatibility/deprecation policy: `src/std_policy.rs`
- SARIF diagnostics export: `src/sarif.rs`
- Diagnostic explain metadata: `src/diagnostic_explain.rs`
- LSP server: `src/lsp.rs`
- Built-in fixture harness: `src/test_harness.rs`
- Conformance suite runner: `src/conformance.rs`
- Fuzzing engine + corpus replay: `src/fuzzing.rs`
- Differential roundtrip engine: `src/differential.rs`
- Cross-target execution matrix runner: `src/execution_matrix.rs`
- Performance budget runner: `src/perf_gate.rs`
- CLI command surface: `src/main.rs`
- Compiler stack size: the front end and code generator recurse once per nested expression, and an unoptimized build needs about 64 KiB of stack per level of `Checker::check_expr_with_expected` (a 40-term `+` chain needs more than 2 MiB). Run the compiler through `driver::run_on_compiler_stack`, which uses a thread with `driver::COMPILER_THREAD_STACK_BYTES` (64 MiB). The CLI (`src/main.rs`) and the `run_frontend`/`emit_llvm_*` wrappers in `tests/execution_tests.rs` do this, so the execution tests need neither `RUST_MIN_STACK` nor `--test-threads=1`. New in-process test harnesses that compile large programs must do the same.
- Source formatter (`aic fmt`, LSP formatting): `src/formatter.rs`

## Source Formatter Trivia (`aic fmt`)

- `lexer::lex_with_comments` returns `Comment { text, span }` for every `//` and `/* */` comment; `lexer::lex` drops them, so the parser is unaffected.
- `formatter::format_source(source, file)` is the only entry point for formatting a file a person wrote. It prints from the IR and threads a `SourceContext` (source text, tokens, comment cursor) through the printer:
  - comments are flushed before each item, attribute, statement, block tail, struct field, enum variant, trait/impl method, match arm, item of a list, and closing `}`; a comment on the same line after an element is appended to that line;
  - comments inside a part that has no line of its own are flushed above the element or the list item around it (`first_nested_region` finds where the element's own comment slots start);
  - literal tokens are re-emitted from source by exact span (`0xFF`, escapes, template prefix); `self` receivers come from source tokens because the IR drops `&`/`&mut`;
  - lowered sugar is re-sugared: `for` (range and iterator protocol), `else if`, tuple `let` (`__tuple_let_N` temporaries), and the synthesized `Name::default` function for defaulted structs is skipped.
- Line breaks (`src/formatter/layout.rs`, `LINE_WIDTH = 100`): the printer writes the text of an element on one line and records marks at the places where a line can end: `Layout::open` and `close` around a group (a list or a chain), `Layout::line_break` and `last_break` between its parts. `Layout::finish` then breaks the groups that do not fit, from the outer to the inner ones, and adds the indentation. What was on several lines for another reason (a block, a kept list) breaks the groups around it, so a second run finds the same layout.
- Lists (`src/formatter/lists.rs`): each comma-separated list goes through `Printer::list`, with the brackets of the source, so that a comma after the last item or a comment between the items keeps the lines. A new form with a comma-separated list has to use it too, and a new chain or clause has to open a group.
- Parentheses: `Printer::operand` keeps written parentheses only where `is_clearer_in_parens` says so (`&&` in `||`, mixed bit operations).
- Files and folders (`src/format_files.rs`): `format_path` gives an `Outcome` for each file; the command in `src/main.rs` only prints them and picks the exit code.
- `format_source` re-parses its output and compares comment texts plus the span-free, canonicalized AST (`verify_formatted`). Any mismatch returns `FormatError::Verification`, and `aic fmt` exits `3` without writing.
- `formatter::format_program(&ir)` remains the trivia-free printer for generated code (synthesize, scaffold, differential, fuzzing).
- When adding syntax that the parser lowers, extend the printer to re-sugar it; `tests/formatter_tests.rs` formats every checked-in `.aic` file and fails on a guard trip, a changed comment, or a non-idempotent result.
- User guide: [`docs/agent-tooling/commands/aic-fmt.md`](../agent-tooling/commands/aic-fmt.md).

## Limits for Levels (`E1381`)

- The compiler calls itself for each level of a program, in every phase. So the limits are in one place, the parser: `src/parser/levels.rs` has `MOST_LEVELS`, `MOST_BLOCK_LEVELS`, `MOST_LOOP_LEVELS` and `MOST_TYPE_LEVELS`. No later phase needs a limit for the syntax tree.
- A parse function that can call itself runs in `nested`, `nested_type`, `nested_block` or `nested_loop`. A loop of the parser that puts what it has into a new node (operators, method calls, `else if`) calls `wrap_in_level` for it, because the tree gets higher without a call. A new form of the language needs one of them, and a row in `DEEP` in `tests/deep_code_tests.rs`.
- After the limit the parser reads the rest as the end of the file, and `E1381` is the only error.
- Threads that run the compiler have `COMPILER_THREAD_STACK_BYTES` (`src/driver.rs`). A level needs up to 190 KiB in a build without optimization. Start such a thread with `run_on_compiler_stack`.
- A type can be far larger than the program. `src/typecheck/type_size.rs` has the limit for types that the type checker makes. It stops the type checker, because each further step would make a larger one.
- Work that starts again for each level grows with a power of the depth. An analysis that searches for a state that does not change (`src/last_use.rs`, `src/ownership/data.rs`) has one search for a whole nest of loops, not one for each loop. A receiver of a method call is checked once (the field `receiver` in `src/typecheck.rs`).
- `aic ir --emit json` indents at most 100 levels (`src/json_text.rs`).

## Named Function Arguments (`[ERGO-T6]`)

- Parser contract: call sites support `name: value` in argument lists and carry labels via `arg_names: Vec<Option<String>>` on AST/IR call nodes.
- Typechecker contract (`src/typecheck.rs`):
  - validates named arguments against declared parameter names
  - enforces positional-then-named ordering (`E1092` on violations)
  - reports unknown/duplicate/missing named parameters with `E1213` and nearest-name suggestions
- Lowering contract: `src/driver.rs` applies `call_arg_orders` after typecheck so downstream passes/codegen receive parameter-order arguments.
- Current limitation: named arguments are rejected for method syntax and first-class `Fn(...)` values because parameter names are not preserved in those call paths.

```aic
fn connect(host: Int, port: Int, timeout_ms: Int, retry: Bool) -> Int {
    if retry { host + port + timeout_ms } else { 0 }
}

fn main() -> Int {
    connect(timeout_ms: 30, retry: true, host: 10, port: 2)
}
```

## Epic #62 proof-of-completion checklist (open)

Use this checklist to gate closure of epic `#62`. Keep epic status as In Progress until all items are complete with evidence.

- [ ] Protocol contract docs are current: `docs/agent-tooling/protocol-v1.md`
- [ ] Protocol schemas are current: `docs/agent-tooling/schemas/parse-response.schema.json`, `docs/agent-tooling/schemas/ast-response.schema.json`, `docs/agent-tooling/schemas/check-response.schema.json`, `docs/agent-tooling/schemas/build-response.schema.json`, `docs/agent-tooling/schemas/fix-response.schema.json`, `docs/agent-tooling/schemas/testgen-response.schema.json`, `docs/agent-tooling/schemas/session-response.schema.json`, `docs/agent-tooling/schemas/patch-response.schema.json`, `docs/agent-tooling/schemas/patch-request.schema.json`, `docs/agent-tooling/schemas/validate-call-response.schema.json`, `docs/agent-tooling/schemas/validate-type-response.schema.json`, `docs/agent-tooling/schemas/suggest-response.schema.json`, `docs/agent-tooling/schemas/context-response.schema.json`, `docs/agent-tooling/schemas/query-response.schema.json`, `docs/agent-tooling/schemas/symbols-response.schema.json`
- [ ] Incremental daemon docs are current: `docs/agent-tooling/incremental-daemon.md`
- [ ] LSP example reflects the implemented workflow: `examples/agent/lsp_workflow.json`
- [ ] Agent recipe docs are current and aligned: `docs/agent-recipes/`
- [ ] Test gate passes: `make test-e7`
- [ ] Relevant test files pass: `tests/agent_protocol_tests.rs`, `tests/agent_recipe_tests.rs`, `tests/lsp_smoke_tests.rs`, `tests/e7_cli_tests.rs`
- [ ] Epic closure evidence is posted: commit hash, `make test-e7` result, and touched docs/examples/tests

## E4 Summary (Effects + Contracts)

### Effects

- Canonical pass: `effects::normalize(program)` in `src/effects.rs`, after `type_names::separate` has checked the names
- Known taxonomy: `io`, `fs`, `net`, `time`, `rand`, `env`, `proc`, `concurrency`, plus the control effects `panic` and `diverge` (`effects::CONTROL_EFFECTS`, no capability; see "Panic, Divergence and Total Functions" below), plus the effects that a program declares (see "User-declared Effects" below)
- Diagnostics:
  - unknown effect: `E2003`
  - duplicate declaration: `E2004`
  - direct undeclared use: `E2001`
  - transitive missing effect path: `E2005`
  - `total` function rules: `E2012`-`E2015`

### Contracts

- Static verifier: `verify_static(program, file)` in `src/contracts.rs`
- Runtime lowering: `lower_runtime_asserts(program)`
- Guarantees:
  - `requires` checks at function entry
  - `ensures` checks at each exit: at the end of the body, at each `return` and at each `?` that returns
  - struct invariants via synthesized helper constructors (`__aic_invariant_ctor_*`)
- Exits: `lower_ensures_in_expr` writes the checks of `ensures` before each `return` and at the end. In a function with `ensures`, the type checker has already written each `?` as a `match` with a `return` (`src/typecheck/early_exit.rs`). `contracts/names.rs` first gives each local that hides a name of a clause a new name.

### Interval Verifier (VERIFY-T3, #489)

- Files under `src/contracts/`: `values.rs` (`IntRange`, `Outcomes`, `Value`: what is known about a value), `intervals.rs` (`Env`: what is known at a place; `Evaluation`: what an expression can give there; the proofs of clauses), `calls.rs` (the walk that finds broken calls), `text.rs` (a clause as text for messages).
- A proof (`E4005`) removes the check at run time, so `intervals.rs` must cover each value and each path. What it does not understand is an unknown value or a path that can be taken. `ProofState` and `EnsuresProof` say exactly what each verdict claims.
- `requires_checked_at_runtime` and `ensures_checked_at_runtime` prove clauses before the type checker has marked each `*r` too. So the environments for proofs do not narrow fields (`Env::narrows_fields`); only the walk over calls does, which runs after all passes.
- `contracts::check_calls` reports `E4006`. `Walk` follows a body in the order of the program. A fact is only about a name that nothing can write to, so it stays true in loops and after calls. `Env::split(cond, truth)` gives the places after a condition; `None` as the environment means that the program cannot get there.
- `#[should_panic]` functions can break contracts. `TestFile::runnable` keeps the attribute for them, so that the test runner compiles them too.
- `tests/contract_proof_tests.rs` compares each verdict about random functions and calls with real runs. Extend its generator when the verifier learns a new kind of expression. `tests/contract_call_tests.rs` has the calls with and without an error. Examples: `examples/verify/checked_calls.aic`, `examples/verify/checked_calls_invalid.aic`.

### Contract Language (VERIFY-T4, #490)

Language rules: `docs/reference/contracts.md`. The parser writes each construct as ordinary code with hidden names (`src/parser/clauses.rs`). So the type checker, the ownership passes and code generation need few special cases, and the printers find the construct again:

| Source | Tree | Found again by |
|---|---|---|
| `old(e)` | `{ let _$old_0 = e; _$old_0 }` | `contracts/old.rs`, `ast::old_value` |
| `forall x in xs { c }` | `{ let mut _$forall_0 = true; for x in xs { if c {} else { _$forall_0 = false; break } }; _$forall_0 }` | `src/quantifiers.rs` |
| `while c invariant i decreases d { b }` | `while { assert(i); c } { let _$decreases_0 = d; b }` | `src/loop_clauses.rs` |
| `decreases d` of a function | `let _$decreases_1 = d;` as the first statement of its body | `src/loop_clauses.rs` |

- A pass that writes or shows expressions must ask these modules first. `formatter.rs`, `docgen.rs`, `semantic_diff.rs`, `contracts/text.rs` and the semantic tokens in `lsp.rs` (`contract_word`) do. The four words are no tokens of the lexer; `CONTRACT_WORDS` in `lsp.rs` has them for completion.
- Type rules: `src/typecheck/old_values.rs`, `quantifiers.rs` and `loop_clauses.rs`. `check_functions_named_old` refuses a clause that a reader could take for a call of the program's own `old`.
- Run time, `lower_runtime_asserts`: `take_old_values` moves the hidden `let` of each `old` behind the `requires` checks. The `assert` of an invariant gets its message or goes away. `contracts/failed_elements.rs` lets a `forall` or `!exists` that decides that a clause is false panic at the wrong element, with a template literal that has the value; the text comes from `aic_debug_text_intrinsic`, as in property tests. The measure of a loop is compared with a local for the pass before.
- Recursion: the caller hands its measure to the function that it calls, through the thread-local `@aic_handed_measure` (`src/codegen/generator_measures.rs`), directly before the call instruction. The called function takes it with the builtin `$outer_measure` as its first step, which leaves -1, "nothing handed over". So a call from outside, a panic on the way and a function with other callers need no care. `ir::Program::measured_calls` has the calls that hand a measure over: those that lead back into the function and are not proved.
- Proofs: `contracts/linear.rs` combines linear facts about whole numbers. `contracts/rounds.rs` follows the ways through a function and answers a `Question` for each place. At the start of a loop it gives each changed name a new number. `contracts/measures.rs` asks the questions, reports `E4011` to `E4013` and the notes, and changes the program for the run-time checks. `contracts/operations.rs` asks about the operations of `total` functions: the type checker writes its `E2015` for them into `OpenCheck`, and `drop_proved` removes the ones that are proved. For a call with a `requires` clause, `Operation::Checked` has the node of the call, and the answer to `Question::Met` is yes when all clauses are true there and cannot panic. `answer_clauses` works out the clauses with the arguments as names. The check of the called function stays. For a new struct with an `invariant` and a value of a type with a condition, `Question::Made` is the same question (`rounds/conditions.rs`), and `aic build` leaves out the check when the answer is yes. A name from a pattern (`Some(x)`) has any value of its integer type: `check_pattern` records the type of the name in `integer_types`, by the node of the pattern. The name inside of `Port(x)` has a value that the condition allows, but not in an `|`.
- The list of the places that can stop a program, `aic check --show-checks`: `contracts/places.rs` finds the places and gives each one its questions, `examine_places` in `rounds.rs` answers them, and `src/checks.rs` writes the report. The walk is the same as for the other proofs, with one difference: `Walk::talk` is set. Then it answers all questions and notes for an open one which condition is missing and what it knows (`contracts/rounds/places.rs`). A new operation that can panic needs a place in `places.rs`, a question, and a `CheckOf::Place` where `src/codegen/` writes the check. `contracts/counters.rs` has the rule for counters, which is no proof.
- What only the list of places knows (`Walk::talk`): the lengths of lists, texts and bytes (#608). A normal check does without it. A value is a number in `Walk::atoms` with a type and with parts that never change, so a changed list is a new value. `rounds/types.rs` has the types of fields and variants with their type arguments, and `needs_memory`, which says for which elements a list has the limit of 2^56 elements: only those that always need a byte. `rounds/variants.rs` has what is in a value of an enum: a number for its variant, the value inside, and `promise`, which is a fact only where the value has this variant. `rounds/lengths.rs` has one rule for each intrinsic function of `std` that gives a list or a text. `Walk::is_small` lets the walk read a small function inside of its caller; other functions give what their `ensures` says. After a call, `after_checks` adds the `requires` clauses, and `was_inside` the conditions of an index. `Effort::focused` looks for a proof only in the facts that belong to it.
- **A rule in `rounds/lengths.rs` must be right for each argument**, also for an index outside of the list: read the C function in `src/codegen/runtime/`. The indexes of `s[i]` count characters, so they have a number of their own (`$characters`), which is also the length of `char.chars(s)` and so `string.char_count(s)`. In the runtime, only `aic_rt_string_char_width` decides where a character ends. Use it in each function that works with characters, so that they all count the same. `scripts/ci/proof_list_programs.py` makes random programs for the rules, and `tests/known_length_tests.rs` has a function for each kind of change that ends a fact.
- Also only for the list of places (#610): `rounds/loops.rs` finds limits of what a loop changes. `Changes::of_loop` collects the changed names and fields, and `Guesses` makes sums that could stay 0 or more, from the values before the loop and from the comparisons in it. `kept_limits` keeps a guess only when it is true before the loop and, after a pass that counts on the guesses that are left, true again; it repeats this until no guess goes. **A guess may be wrong, and the test of a pass may not leave out a way**: `continue`, `break` and the end of the body all count. `met` joins ways and keeps what is true on each one. `rounds/results.rs` has the limits of the results of operators, right for each integer type. A `Bool` result of a function with `ensures` makes two ways. `Walk::guarded` has the values of structs whose invariant the program checked in this function. A value stops being one when a loop or a method can store a whole other value in its place (`Changed::is_foreign`, `Changes::only_fields`).
- The invariant of a struct from other code (#610): `rounds/trust.rs` says for which structs the list can count on it. The rule looks at the types in the values of `drop` methods and not at calls, because a `drop` method can give a broken struct away. What it does not know counts as "can be broken". `OpenFunction::reliant` in `places.rs` asks again only about places that are open without these invariants, first with each struct alone, so a place names only what it needs. The answer is `State::WithInvariant` and not `State::Proved`: **a check may not go away because of it**, since a package does not see the programs that use it. **When you add a way to read a value after a panic, or to change a struct without the check, add an exception to `trust.rs`** and a program to `BROKEN` in `tests/invariant_proof_tests.rs`.
- A focused proof has `MAX_EFFORT_FOR_PLACES` steps for a function, 15 times `MAX_EFFORT`. Steps and no time, so the answer is the same on each machine. Facts are a shared list (`linear::Facts`) and locals are copied on a change, because a function with many ways copies them often. `scripts/ci/proof_limit_programs.py` makes the random programs for all of this, and `tests/loop_limit_proof_tests.rs` has a function for each change that must end a limit, and all operators at the ends of their types.
- `AIC_CHECK_PROOFS=1` tests the proofs in a run. `contracts/checked_proofs.rs` collects the proved places of the whole program, by file, span and `Check`. `lower_with_proofs` keeps all checks, and `CheckOf` in `codegen/checked_proofs.rs` says to which place a check belongs. A proved check that fails calls `aic_rt_checked_panic`, which ends the program. The check of a `requires` clause is in the called function, so the caller sets the thread-local `@aic_proved_call` before a proved call, and each function takes it at its start. Without the variable, the generated code has nothing of this. `tests/checked_proof_tests.rs` has one case for each kind of check, and `scripts/ci/proof_programs.py` makes random programs: add a statement there when the proofs learn something new, and plant a fault in the new code to see that the programs find it.
- Trait methods (next section but one): `contracts::inherit` copies a clause with its hidden names, and `old::rename_copy` gives each copied `old` a name of its own, because the names of the parser are only different in one file. For a call through a bound, `Scope::of_program` has the contract of the trait and never a default body. `contracts/operations.rs` runs before the copies exist, so it gives the methods the `requires` clauses of the trait with `requires_for_ranges` and `Scope::with`.
- A proof removes a check. So `rounds.rs` says "yes" only when the clause is true on each way and cannot panic itself (`can_panic`): numbers in `linear.rs` have no limits, and those of the program have.
- A value of a small integer type can be at a place for a larger one: `if c { n } else { m }` with `n: UInt8` and `m: Int` is an `Int`. So `rounds.rs` takes the type of an expression from `ir::Program::integer_types`, which the type checker fills, and never from the value.
- Each `Walk` has an `Effort` (`linear.rs`) that counts expressions and sums. At most `MAX_WAYS` ways leave an expression: `joined` keeps what they have in common. When half of the effort is used, one way leaves each expression, and the ways that wait for the same code become one (`next_way`). When all of it is used, nothing more is proved. After four times as much, the walk stops, and the function has no answer at all: the walk did not see each way to a question. The test `the_work_for_a_function_has_a_limit` has programs with many ways: add one when a new construct can lead to several ways.
- Tests: `tests/contract_language_tests.rs` has each construct at run time and in `aic check`. `tests/contract_loop_proof_tests.rs` compares the verdicts about random loops and recursive functions with real runs. Extend its generator when `rounds.rs` learns something new. `a_total_function_without_an_error_does_not_panic` does the same for `Question::Met` and the arithmetic of total functions. `random_after_loop` makes clauses that hold only on some ways out of a loop: after a `break`, neither the invariant nor the negated condition is known.

### Contract Solver (VERIFY-T3, #489)

- `contracts::trial::check_by_running` runs the functions of the package without effects (`E4026` to `E4028`, `aic check --show-panics`). `contracts::solver::evaluate` runs them, `contracts::solver::arguments` makes the arguments. Only `aic check` and `aic diag` call it. Rules for a change:
  - The evaluator stops with `Unknown` at everything that it does not know exactly. A new operation needs a group in `tests/evaluator_comparison_tests.rs`, which compares it with built programs in debug and release.
  - A limit is a number of steps and never a time. An operation that copies or compares a list or a text pays steps for its size.
  - A report must be right in all programs. When it is not sure, the function belongs into the list of `--show-panics`.
- `behavior_diff` (`aic diff --behavior`) compares the results of two versions. `behavior_diff::definitions` says which functions can do something else: it writes each definition as a text without places, comments and local names, and follows the references. When a new piece of syntax is missing there, a changed function counts as unchanged, so its `match` over the expressions has no `_`. `contracts::versions` calls both functions with the same arguments, and `contracts::solver::same` asks for the proof. Rules for a change:
  - "equal" needs two proofs: no accepted arguments with two different results, and none with which only one version returns. `walk::both` writes both functions over the same parameters. What the walk does not know is a free name of its own in each version, so it can only prevent a proof.
  - What only `z3` finds never changes the exit code.
- `review` (`aic review`, #593) compares a change with a commit. `package_git::checkout` copies both versions without a checkout, `review::pairs` finds the file of the base for a file of the candidate, and the checks in `src/review/` ask the other modules. Rules for a change:
  - A check that was requested and has no answer adds an item with `Found::unknown`. Never drop an error: the verdict would be `pass`.
  - `Found::proved` is for what the compiler or a run shows. Everything that a good change can have too is `Found::review` or a note.
  - Nothing in the candidate decides about its own check. The policy for the tests comes from the base, `Version::remove_answers` deletes the caches of a commit, and C code waits for `--accept`.
  - `review::regression` (`--bug-fix`, #594) runs the new tests on a copy of the base. `regression/parts.rs` decides which items belong to the tests. In doubt an item belongs to the program, and the base never gets it. Only `Found::open` makes an item without an answer that a person can accept; use it for a result of the base only.
  - A new `reason` needs a line in `docs/agent-tooling/commands/aic-review.md`, the enum in `review.schema.json`, and a case in `tests/review_tests.rs`.
  - `Diagnostic::clause` says who proved a clause and whether the program checks it. It is not in the JSON of `aic check`.
- `contracts::check_with_solver` runs only for `aic check --solver`, on a program without errors and only for the items of its own package. It never changes `lower_runtime_asserts`: a proof by the solver is a note.
- Files under `src/contracts/solver/`: `walk.rs` follows a function once and writes, for each open clause at each place, the condition under which the clause is not true (`Obligation`). `walk/values.rs` has the values: a struct is its parts, and an enum is the number of its variant and one payload for each variant. `terms.rs` builds these conditions, writes them as SMT-LIB text and reads the answers. `z3.rs` runs `z3 -smt2 -in`, one process for each question, and keeps the answers of a project in `.aic-cache/solver/`. The name of a file is the SHA-256 of the version and the question, which contains the limits; the file has the text that `z3` wrote, so a kept example goes through the evaluator too. `evaluate.rs` runs the function with the arguments of an example. `program.rs` answers what the type checker knows.
- Integers are mathematical integers with the limits of their type. Each operation adds the condition that its result fits, because the program panics otherwise and does not go on. `/` and `%` round to zero, unlike `div` and `mod` in SMT-LIB (`Terms::arithmetic`).
- What the walk does not know is a new free name with a text (`Terms::free`). That is right for a proof: the solver tries each value. An example counts only when no unknown value decides it (`Terms::is_known`) and `evaluate::first_broken` confirms it. So a mistake in the walk cannot make a correct program an error.
- A call first proves the `requires` clauses. Then `Walk::inline` walks the body when it is short and has no loop, closure or recursion; otherwise the result and a `&mut self` receiver are new free names. The `ensures` clauses are facts in both cases, because the program checks them. In a called function `is_inside_call` is true: it has its own questions about its code.
- The invariants of the arguments go only into the question for an example (`Questions::invariants`). They are no facts for a proof. The check of an invariant comes after the change, and a panic can leave a place empty. A `drop` method can get such a struct, and so can the code that opens a lock again with `clear_panic` (`a_panic_can_leave_a_struct_whose_invariant_is_false` in `tests/panic_catch_tests.rs`). A `drop` method can also give it to any other code, with a lock or a channel. `tests/invariant_proof_tests.rs` has the known ways, and those that the compiler refuses.
- `TypedProgram::type_of` gives `Type::Other` for a type with a `drop` method, for `RefMut`, `Box` and containers, and for a name that two modules declare. The walk knows nothing about such a value.
- The answers are the same everywhere: fixed seeds, a limit on steps instead of time (`rlimit`), and one accepted version of `z3`. No question depends on another one.
- `evaluate.rs` also tells what happens in a run: `observe_call` and `observe_struct` give the answers of the conditions, the comparisons with both sides, the ways through each `if` and `match`, and the end (`Observed`). `aic testgen` uses it (next section).
- When the walk learns a new kind of expression, `evaluate.rs` must learn it too, and the generator in `tests/contract_proof_tests.rs` (numbers) or `tests/contract_data_proof_tests.rs` (structs, enums and calls). Tests that start `z3` are ignored; `make solver-check` runs them.

### Contracts of Trait Methods (VERIFY-T5, #491)

- The parser stores the clauses of a trait method as it does for a function (`parse_contract_clauses`). `ir_builder::build_loaded` makes a generic function in the module of the trait for each trait method with a clause or a default body: `fn Tank::fill[T: Tank](self: T, liters: Int) -> Int requires .. ensures ..`. `Function::default_method` is `Body` for one with a default body and `Contract` for one that has only clauses and no code. So the type checker checks each clause once, with the names of its module. `DefaultMethod::is_function_of_trait` is true for both. A tool that lists functions leaves them out, and code generation never sees a `Contract` function.
- `contracts::inherit` (`src/contracts/inherit.rs`) runs after the type checker, on a program without errors. It copies the clauses into the methods of each `impl`: with the parameters, types, constants and associated types of the method, and with the functions that the checker found for the clause. So ownership, the verifiers, the solver, the overflow facts and code generation see one contract, and calls through a bound or a `dyn` table need no second check at run time.
  - A copy has new node ids, and `Copies` gives them the facts of the original (types, symbols, type arguments). A new table in `TypecheckOutput` with facts about nodes must be copied there too.
  - A parameter that hides a name of a clause (a constant, or `result`) gets a new name with `type_names::generated_name`, in the whole method. Messages and tools show the old one (`written`).
  - Code has places in one file per function. `use_places_of_methods` moves the clauses of a trait in another file to the head of the method, just before the checks are written.
- `Program::inherited_contracts` says for each method what came from the trait (`InheritedContract`). `weaker` is a function without code that requires what the trait does and ensures what the `impl` requires: the question of `E4015` and `E4016`, for the interval verifier and for the solver. `for_callers` is the contract of a method that the `impl` leaves out. A tool that shows or counts written clauses uses `Program::own_clauses`.
- `src/contracts/of_trait.rs` has the errors: `check_requires` (`E4015`, `E4016`), the `ensures` clauses of the trait (`E4002`, `E4003`, `E4005`, `E4008` with both places), and `check_total_methods` (`E2015`). `E4015` needs a proof of the interval verifier that some allowed value breaks the clause, or an example. `src/contracts/solver/search.rs` finds examples without `z3`: it runs the clauses with some simple values and the numbers next to the constants in them.
- `contracts::check_calls` and the solver look up the contract of a call by its symbol. The symbol of a call through a bound or on a `dyn` value is the trait method (`Program::trait_contracts`, `Program::dyn_calls`), so there the clauses of the trait count.
- `refuse_requires_of_drop` (`src/typecheck/trait_methods.rs`) reports `E4017`.
- A `requires` clause of an `impl` that is always true gets `E4005` and not `E4018` when the trait method requires something (`OfTrait::requires_something`), because it takes the place of the clause of the trait.
- `aic impact` counts an `impl` method as a caller of the functions in the clauses that it takes over (`calls_of_inherited_clauses`).
- Tests: `tests/trait_contract_tests.rs`. `the_verdicts_about_random_clauses_are_right` compares the verdicts about 300 random pairs of clauses with their values; extend its generator when a verifier learns more. Examples: `examples/verify/trait_contracts.aic`, `examples/verify/trait_contracts_invalid.aic`.

### Repeated Contract Clauses (CORR-T14, #504)

- `parse_function` (`src/parser.rs`) folds repeated `requires` (and `ensures`) clauses into one left-nested `&&` chain in source order (`conjoin_contract_clause`): `requires a requires b requires c` is stored as `(a && b) && c`. Every pass that reads `Function::requires` / `ensures` as one expression therefore sees all clauses, including facts extraction (`overflow_facts`, `divisor_facts`), effect and purity checks, and the agent tools.
- `ast::Function` and `ir::Function` carry `requires_clause_count` / `ensures_clause_count` (serialized only when greater than 1; `ir_builder` copies them). `Function::requires_clauses()` / `ensures_clauses()` (`ast::contract_clauses`, `ir::contract_clauses`) split the chain back into the written clauses by peeling `count - 1` right operands of the outermost `&&`. A stale count (a tool replaced the contract) stops at the end of the chain; splitting a top-level `&&` never changes the meaning.
- Per-clause users: the formatter prints one `requires`/`ensures` per clause; `typecheck` reports `E1200`/`E1201` per clause; `contracts::verify_function_contracts` proves and reports each clause; `contracts::lower_function_contracts` emits one runtime `Assert` per clause the prover cannot discharge (requires at entry, ensures at each exit, in source order), so the first false clause panics at its own span.
- `symbol_query`, which quotes the source, cannot slice one span for a folded contract, because the text between clauses holds the keyword; it quotes each clause and joins them with `ast::join_contract_clause_texts` (`(a) && (b)`).
- Tests: `tests/unit_tests.rs` (`unit_parse_keeps_every_repeated_contract_clause_in_source_order`, `unit_typecheck_checks_every_repeated_contract_clause_is_bool`, `unit_contract_static_checks_every_repeated_clause`, `unit_formatter_keeps_repeated_contract_clauses`, `unit_symbols_quote_repeated_contract_clauses_as_one_expression`), `src/contracts.rs` (`repeated_clauses_lower_to_one_assert_per_residual_clause`), `tests/execution_tests.rs` (`exec_repeated_requires_clauses_are_all_checked`, `exec_repeated_ensures_clauses_are_all_checked`, `exec_repeated_method_contract_clauses_are_all_checked`). Examples: `examples/core/repeated_contract_clauses.aic`, `examples/core/repeated_contract_clause_violation.aic`.

### Generated Tests (VERIFY-T12, #496)

- `src/testgen.rs` has the interface of `aic testgen` and makes the files (`Generator`). `target.rs` finds the target in the checked program, `search.rs` finds arguments, `strategies.rs` chooses the ones for a strategy and writes notes, and `render.rs` writes the text of the tests.
- The tests call the real program. A copy of the target would pass when somebody breaks the original, so nothing copies it.
- `Search` starts with one list of arguments and changes one integer, `Bool`, text or variant at a time. It runs each list with `evaluate::observe_call`. Two runs, for `n` and `n + 1`, tell how the difference between the sides of a comparison follows `n`, and so where the edge is. A text changes in the same way by its length, because the run knows `len`, `byte_count` and `is_empty` of `std.string`, `==` and patterns; the texts that the target compares with something are tried too. The next list to change is the one that the function almost accepts. The search ends after a fixed number of runs and steps, so the result is the same on each computer.
- Floats (`src/contracts/solver/floats.rs`) are values of a run only: `Value::Float` rounds and compares as the program does. The interval verifier, the prover and the solver's walk know no float, because a rounded sum is not exact and no comparison with NaN is true. Keep it that way: `no_clause_with_floats_is_proved` and `a_contract_with_floats_stays_a_check_at_run_time` check it. For the search, the difference of two floats is the number of floats between them (`Number::difference`), so the edge search is the same as for integers. A rounded sum does not follow its parts step by step, so `Search::close_in` then halves the way between two arguments with different answers.
- `the_tests_for_random_functions_with_floats_pass` compares the run of the compiler with the program. Extend its functions when the run learns another operation with floats.
- A `Goal` is what a test can show: an edge of a comparison, a way through an `if`, a loop or a `match`, a variant of an argument, a condition that is false. Only comparisons and ways in the body of the target itself count, and the ones of helper functions only in its conditions.
- The run of the compiler decides what a test expects. When it cannot run the target (I/O, `extern`), a note says that nobody tried the test. When the target breaks its own `ensures` clause, the test stays right and fails, and a note says so.
- `Generator::file` checks each file with the front end, first without the imports of the target's file. A private target does not work from another module, so its tests are functions for its own file (`module-tests`).
- `src/testgen/property.rs` has the strategy `property`. A property cannot refuse a value, so each part of `requires` that limits one parameter becomes the condition of a refinement type (`Condition::of` says whether such a type has ranges). Do not add a check in the body of the property for other clauses: the test could then pass without one call.
- The clauses that a method has from its trait can stand in another file, with other names for the parameters. `Target::has_text` tells whether the file of the target has the text of an expression; without it, `contracts::text` writes the clause.
- `tests/testgen_tests.rs` breaks each target of a table in several ways and expects a failing test for each. Add a target with mutants there when a strategy learns something new. The project `examples/verify/generated_tests` has the files that the command writes; a test compares them.

## E5 Summary (LLVM Backend + Runtime ABI)

### Toolchain contract

In `src/codegen/`:

- `probe_toolchain()` inspects `clang --version`
- `MIN_SUPPORTED_LLVM_MAJOR = 14`
- optional pin `AIC_LLVM_PIN_MAJOR`
- deterministic actionable errors for missing/unsupported/mismatched toolchains

### ADT lowering and generics

- Struct: LLVM aggregate in field order
- Enum: `{ i32 tag, payload-slots... }`
- Built-in enum templates: `Option[T]`, `Result[T, E]`
- Generic monomorphization emitted from frontend instantiation metadata with stable symbols

### Runtime ABI and debug mapping

- `String` lowered as `{ i8*, i64, i64 }` (ptr-len-cap); its data is a counted block (see [Heap Memory](#heap-memory-mem-t2-470))
- runtime panic ABI: `aic_rt_panic(ptr, len, cap, line, column, file)`
- an argument that a function of `std` cannot use is a `requires` clause of the function in `std/*.aic`, and not a check in C: so `aic check` finds the call (`E4006`), and the check runs once. `tests/std_argument_tests.rs` needs a wrong call for each clause. A call of a function with a contract always goes to its body and never straight to the intrinsic (`Generator::call_must_reach_function`)
- string runtime intrinsics surface deterministic panic payloads for texts that are too large and for memory that is not there:
  - `AIC_RT_STRING_ERROR|api=<name>|code=<CODE>|detail=<detail>`
  - valid empty-string results are preserved and are no longer used as failure sentinels
- `aic build --debug-info` emits debug metadata and source-mapped panic locations (`src/codegen/debug_info.rs`)
  - The generator writes comment lines with places (`Generator::note_place`, `FnCtx::set_place`): for each expression, statement and end of a block. `DebugInfo::attach` runs in `finish()`, removes them, and puts `!dbg` on each instruction. New code that pushes instructions to `fctx.lines` needs nothing for it.
  - LLVM drops the debug information of the whole module, with only a warning that `aic build` does not show, when a call in a function with a `!DISubprogram` has no `!dbg`. A pass that adds calls after `finish()` has to give them one, as `unwind::push_cleanup` does.
  - The file of a function comes from `Resolution::module_files`. The spans of a function are offsets in the file of its module.
  - So a diagnostic of code generation needs the file of the function too. `Generator::with_file_of` sets `Generator::file` for the time that a function is generated. Generic instances are generated inside of the function that calls them, which can be in another file.
  - On macOS the build gives the program a UUID of its content after the link. `set_uuid_of_debug_symbols` writes the same one into the `.dSYM`.
  - Variables: `Generator::note_variable` writes a comment line after a name has its value, and `DebugInfo::attach` makes the call of `llvm.dbg.declare` from it. Code that gives a new kind of name a place needs this call. Only `--debug-info` sets `CodegenOptions::debug_variables`; the reports of costs and `--count-memory` use the lines alone.
  - `src/codegen/debug_types.rs` has the layout of each type as numbers. A change of `llvm_type` for a struct, `String` or `Vec` needs one there; the places in an enum come from `enum_layout.rs`. The test `debug_information_has_the_layout_of_clang` compares both. 128-bit integers have two layouts on x86-64, the second for clang before LLVM 18.
  - A debugger must never show a wrong value: `debug_info::without_partial_values` removes the places that the optimizer can make wrong.
  - `src/codegen/debug_printers.py` is one script for lldb and gdb. `debug_printers.rs` puts it into the `.dSYM` or into the section `.debug_gdb_scripts`. It knows a `String`, a `Vec` and an enum by the names of their members, so a new name in `debug_types.rs` needs one there.
  - `src/codegen/runtime/trace_lines.c` reads the lines for a stack trace (DWARF 5, Mach-O and ELF). It is code only with `AIC_RT_TRACE_LINES`. Everything that it reads can be wrong, so each read goes through `aic_rt_trace_number` and its kind. The hash of a path is the same as in `panic_place.rs`.
  - Tests: `tests/debug_info_tests.rs` reads the line table of a finished program. `tests/trace_lines_tests.rs` has the trace, also with cut and changed files. `tests/debugger_tests.rs` starts lldb or gdb, and `make debugger-check` runs it.
- `aic build --opt-level <LEVEL>` accepts `0..3` (`O0..O3`)
- `aic build --release` defaults optimization to `O2` unless overridden with `--opt-level`/`-O`
- `aic run` and `aic test` have the same two options (`LevelArgs` in `src/main.rs`, #543)
  - `OptimizationLevel::Debug` is the default: nobody chose a level. `compile_with_clang_artifact_with_options_and_runtime` replaces it by `-O0` or `-O1` before `clang` starts, and is the only place that does. The size counts after all passes on the text, with the limit of `parts::is_large`. `of_observed_program` gives `-O0` for a debugger and for builds with a check.
  - `reach::push_with_linkage` writes the line `; of the source` before each function that is no helper. `reach::keep_calls` looks for this line and gives the function `noinline` and `"disable-tail-calls"="true"`. So a new helper needs the linkage `internal` in the generator, and a function of the source must not have it.
  - `RunSettings::opt_level` gives the level to each test program, and `HarnessReport::opt_level` names it. The replay file has it too, and it is part of the id of the replay.
  - `tests/execution_tests.rs` compiles its programs at the level in `AIC_EXEC_TEST_OPT_LEVEL`, and without it at the level of a debug build. `make test-exec-levels` runs them at `-O0` and `-O1`. A new helper there has to use its `compile_with_clang`.
- `aic run --propagate-exit-code` (#538): `run_program` in `src/main.rs` says whether the program ran (`RunEnd`), and `exit_code_of_run` makes the exit code of it. Each new way to fail before the program starts is a `RunEnd::NotStarted` or an `Err`, so that the line on the standard error tells it apart.
- Wave 5C net endpoint/port ABI guarantee:
  - runtime net intrinsics remain `addr: String`-based at the boundary
  - typed endpoint/port wrappers are additive source-level helpers
  - wrapper coercions (`Int`/`UInt16`, `String`/endpoint) are deterministic checked conversions and map invalid values to typed errors without changing runtime ABI layout

### Artifact modes

- `aic build --artifact exe|obj|lib`
- `FrontendOutput::lowered_for` decides which functions C code can call: the `pub` functions of the entry package in a library, and in an executable those that the C code of its `[native]` table names (`CCode` in `src/codegen/c_callers.rs`). The linker for macOS does not see the calls of a shared library, so `flags_for_shared_libraries` tells it. They keep their plain name (`exported_names` in `src/codegen/generator_functions.rs`).

### Only the code that a program needs (`[SPEED-T1]`)

- `Generator::define_reached` (`src/codegen/generator_functions.rs`) keeps a list of the functions that the program can have. It writes a function when the text so far has its name behind an `@`. New code that puts a pointer to a function into a value or a global needs nothing for it. The comment lines of `unwind` write the `@` too.
- Look a function up by its symbol, and never expect that another function was generated before: the order follows the uses.
- `reach::push_with_linkage` gives the linkage `internal` in `finish()`. Passes before it see `define` without a linkage, and passes on the finished text see both forms.
- `reach::only_reached` runs last, before clang. It leaves out routines for memory that turned out to have no use.
- `CodegenOptions::functions` is `FunctionSet::All` for `aic build --all-functions`, the tests that compare `aic check` with `aic build`, and the unit tests that read the text of a function. Then each function is visible, as if C code could call it. The option is part of the compiler and not of a package, because only the code generator can report its own errors.
- The compiler passes `-dead_strip` or `--gc-sections` to the linker (`CompileOptions::dead_code_flag`). A function of the C runtime that only the linker would keep, such as one for `dlsym`, needs `__attribute__((used, retain))`. There is none today.
- On Linux clang puts constants that end with a zero byte into one section, also with `-fdata-sections`, and GNU `ld` keeps or drops it as a whole. So give a table of characters in the C runtime its length without the zero byte: `static const char digits[64] = "..."`. Lengths of 4, 8, 16 and 32 bytes share a section too. The texts of messages have no such way, and about 5 KB of them are in each program.
- Tests: `tests/dead_code_tests.rs`

### WebAssembly target (`[INTEROP-T2]`)

- CLI target: `aic build --target wasm32 <input.aic>`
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
  - `examples/interop/wasm_hello_world.aic`
  - `scripts/ci/examples.sh` (node/wasmtime validation when available, byte/import fallback otherwise)

## E6 Summary (Std + Package Ecosystem)

### Standard library modules (E6-T1)

Current std set under `std/`:

- `io`, `fs`, `env`, `args`, `path`, `proc`, `net`, `time`, `rand`, `crypto`, `json`, `url`, `regex`, `concurrent`, `string`, `vec`, `option`, `result`, `testing`

Notes:

- Effects are declared on side-effecting std APIs.
- `std.time.now` is compatibility API and intentionally deprecated in policy metadata.
- `std.fs` public APIs delegate to runtime intrinsic wrappers (`aic_fs_*_intrinsic`) and should not be replaced with constant placeholders.
- A module that left `std` has a row in `REMOVED_MODULES` (`src/std_policy.rs`), which gives the help of `E2100`. The compiler names a package there and nowhere else. `an_import_of_a_module_that_left_std_names_its_successor` in `tests/installed_std_tests.rs` tests each row.
- Types without a JSON form (`E1319`): see [Derive](#derive-trait-t6-482). A new type of `std` with a number goes into one of the lists of `tests/json_types_tests.rs`: it stands for a handle, or its number is only a number. A handle type has a field with the name `handle`, which the rule looks for.
- `json.decode_with` checks the `invariant` of each struct through `__aic_invariant_holds_<Struct>` (`src/contracts.rs`, `Generator::json_invariant_fn`). New code that builds a value from outside data has to do the same.
- The runtime functions for strings hand over a text with its length (`aic_rt_write_text_out`). `aic_rt_write_string_out` measures a C string, which ends at the first NUL byte, so it is only for texts that cannot have one.
- `std.set` mutator/query APIs are `add`, `has`, and `discard`; `union`/`intersection`/`difference` preserve deterministic ordering via `to_vec`.
- `std.vec` capacity APIs are production-facing: `new_vec_with_capacity`, `reserve`, `try_reserve`, `shrink_to_fit`; runtime growth remains 2x and capacity behavior is exercised in `tests/execution_tests.rs` and `examples/core/vec_capacity.aic`.
- `std.crypto` provides runtime-backed primitives for MD5/SHA-256/HMAC/PBKDF2 plus hex/base64 encoding, secure random bytes, and constant-time byte comparison.
- `aic_rt_sha256_block` in `src/codegen/runtime/part01.c` has two versions: with the instructions of an Apple processor and as a loop. `AIC_RT_SHA256_PORTABLE` selects the loop, so a test on a Mac covers both. MD5 and SHA-256 are written from the text of RFC 1321 and FIPS 180-4. Do not put code of another project into the runtime, because it ends up in every built program. The crypto functions do not use OpenSSL, because a program without TLS does not need it.
- `std.crypto` runtime error mapping is stable (`InvalidInput`, `UnsupportedAlgorithm`, `Internal`) and exercised by positive + negative execution tests.
- `std.option` and `std.result` expose inherent enum methods:
  - `Option`: `is_some`, `is_none`, `unwrap_or`, `unwrap_or_else`, `map`, `map_or`, `and_then`, `or`, `or_else`, `filter`, `zip`, `ok_or`, `ok_or_else`
  - `Result`: `is_ok`, `is_err`, `ok`, `err`, `unwrap_or`, `unwrap_or_else`, `map`, `map_err`, `map_or`, `and_then`, `or_else`
  - `?` works on both (`check_option_try` / `gen_option_try` for Option); there is no panicking `unwrap`/`expect` until the `panic` effect (VERIFY-T2). See `docs/std-api/option-result.md` (SYNTAX-T6, #453).
  - method chains use standard static method dispatch (`value.map(...).and_then(...).unwrap_or(...)`)
- `Map` and `Set` take every key type with `Hash` and `Eq` (`E1361`, `E1362`); see [Generic Maps](#generic-maps-trait-t7-483).
- `std.fs` now exposes production-facing APIs with typed failures:
  - `read_text`, `write_text`, `append_text`, `copy`, `move`, `delete`
  - `metadata`, `walk_dir`, `temp_file`, `temp_dir`
  - stable error enum `FsError` and metadata struct `FsMetadata`
- Filesystem API contract and examples:
  - `docs/io-filesystem.md`
  - `examples/io/fs_backup.aic`
  - `examples/io/fs_all_ops.aic`
- Process/env/path API contract and examples:
  - `docs/io-process-env-path.md`
  - `examples/io/process_pipeline.aic`
- Concurrency runtime contract and examples:
  - `docs/io-concurrency-runtime.md`
  - `examples/io/worker_pool.aic`
  - `examples/io/generic_channel_types.aic`
  - `examples/io/structured_concurrency.aic`
  - `examples/io/channel_slot_reuse.aic` (closed channels release their runtime slot; stale handles fail with `Closed`; see `docs/maintainer/channel-slot-reclamation.md`)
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
  - `examples/io/interactive_greeter.aic`
  - `examples/io/file_processor.aic`
  - `examples/io/log_tee.aic`
  - `examples/io/env_config.aic`
  - `examples/io/subprocess_pipeline.aic`
- Data/text/regex/datetime contracts and examples:
  - `docs/data-text/README.md`
  - `docs/data-text/cookbook.md`
  - `docs/data-regex.md`
  - `examples/data/log_parse_regex.aic`
  - `examples/data/config_json.aic`
  - `examples/data/serde_models.aic`
  - `examples/data/serde_negative_cases.aic`
  - `examples/data/json_checked_decoding.aic`
  - `examples/data/json_derive.aic`
  - `examples/data/json_derive_invalid.aic`
  - `examples/data/json_field_names.aic`
  - `examples/data/json_field_names_invalid.aic`
  - `examples/data/json_handles_invalid.aic`
  - `examples/data/address_parts.aic`
  - `examples/data/audit_timestamps.aic`
  - `examples/data/ingest_transform_emit.aic`
  - `examples/data/data_stack_negative_cases.aic`
- Crypto contract and example:
  - `docs/io-api-reference.md` (`std.crypto` section)
  - `docs/io-cookbook.md` (`Crypto Patterns`)
  - `examples/crypto/pg_scram_auth.aic`

### Enum method chaining example (Option/Result)

```aic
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

### Manifest + lockfile workflow (E6-T2)

`src/package_workflow.rs`:

- `src/package_workflow/manifest.rs` parses `aic.toml` and `aic.workspace.toml`. `lines` is the only reader of their text; it knows strings and comments, and gives the position of each part. Add a new key to `SECTIONS` there: a key that is not in it gets the warning `E2129`.
- An error that the user has to fix in one of these files or in the lockfile is a `DiagnosticError` in the `anyhow::Error`. `load_entry_with_sources` makes a load result of it, so `--json` and the language server have it. `main` prints it for the other commands and ends with exit code 1. Every other error is an `internal error` with exit code 3.
- Generates deterministic `aic.lock` via `aic lock`.
- `src/package_workflow/walk.rs` goes from the project to all of its packages. It finds two versions of one package (`E2132`), for folders too, and keeps the way to each package. `Purpose::Lock` may ask repositories for tags; `Purpose::Use` takes the commits from `aic.lock`.
- `src/package_git.rs` has the cache of the packages from git (`<AIC_HOME>/packages/git/<commit>`). It writes into a scratch folder and renames it at the end, so an entry is always complete. `checksum` in the entry finds a damaged one, which is fetched again.
- `src/package_git/repository.rs` is the only place that runs `git`. Every call goes through `Repository::git`, which allows only the transports `https`, `ssh` and `file`, and turns off hooks and questions. Put `--` before an address. There is no checkout: `aic` reads the objects and writes the files itself. `src/package_git/address.rs` checks addresses, tags and commits before `git` gets them, also those of `aic.lock`.
- Lockfile entries include dependency name, resolved path, checksum, resolved version (when available), and source provenance (when available).
- Build/check/run consume lockfile through package loader when present.
- `aic pkg install` changes the manifest with `with_dependencies` in `src/package_registry.rs`: only the values of the installed packages, at their positions. Do not write a path of this computer into `aic.toml` or `aic.lock`; `source_provenance` has the name of the registry (`ResolvedRegistry::portable_name`).

Diagnostics:

- `E2132`-`E2134`: two versions of a package, a tag that moved, a repository that gives no package.
- `E2106`: lockfile drift (`aic.toml` vs `aic.lock`).
- `E2128`: a line of `aic.toml` that cannot be used; `E2129`: a warning for an unknown key or section; `E2130`: `aic = "..."` in `[package]` does not have this version of `aic`.
- `E2135`-`E2137`: `language = 1` and `unstable = [..]` in `[package]`. `src/language.rs` has the newest number, and `is_promised` says if the rules of version 1.0 hold. It takes the version of `aic`, so tests check both sides (`parse_manifest_for`). No part of the compiler asks for the number: add this with the second one ([ADR 0005](../adr/0005-language-versions.md)).
- `E2107`: a dependency without its folder. `Walk` in `src/package_workflow/walk.rs` collects these errors in `LockedPackages::problems`; `aic lock` stops at the first one, and the other commands go on with the packages that are there.
- `E2131`: the input of a command is not there. `load` in `src/package_loader.rs` reports it for a program; `input_of` in `src/main.rs` names the commands that check their path with `check_input` first. The daemon has `file_not_found` for it.

### Native dependency bridge (PKG-T3)

`src/package_workflow.rs`, `src/typecheck.rs`, `src/codegen/`, `src/main.rs`, and `src/driver.rs` now form the FFI bridge pipeline.

- Frontend syntax:
  - `extern "C" fn ... -> Ret effects { ... };` (the effects clause is mandatory; `effects { }` declares a pure C function)
  - `unsafe fn ...`
  - expression `unsafe { ... }`
- Typechecker/diagnostic contract:
  - `E2120`: missing/unsupported extern ABI
  - `E2010`: extern declaration has no `effects { ... }` clause (VERIFY-T7, #488)
  - `E2121`: extern signature must be plain (no async/generics/capabilities)
  - extern effects join normal effect analysis: callers get `E2001`/`E2005` for undeclared effects and `E2009` for missing capabilities, and an effectful extern call inside a contract reports `E2002`
  - `E2122`: calling `extern` or `unsafe fn` requires an explicit unsafe boundary
  - `E2123`: unsupported C-ABI signature type (MVP support: `Int`, `Int8`, `Int16`, `Int32`, `Int64`, `UInt8`, `UInt16`, `UInt32`, `UInt64`, `Bool`, `Float`, `Char`, `()`)
- Backend contract:
  - clauses of extern functions (#614): `contracts/foreign.rs` makes the `extern` function a normal function with the checks, which calls the raw declaration `__aic_c_<symbol>_<name>`. So calls by name, from other modules and through function values all reach the checks. No proof removes them: `prove_ensures` answers `Unknown` for an extern function. `rounds.rs` and the solver use `ensures` as a fact after the call. `panic_place.rs` gives a failed check the place of the caller
  - extern declarations lower to wrapper functions + raw native symbol declarations
  - backend emits `E5024` for unsupported extern ABI/lowering mismatches
- Manifest native linkage:
  - `aic.toml` `[native]` fields: `libs`, `search_paths` (or `search`), `objects`
  - CLI build/run resolves relative paths from project root and passes `-L`, `-l`, and object paths to the linker

Implementation and test references:

- `tests/unit_tests.rs` (ABI/unsafe diagnostics)
- `tests/e7_cli_tests.rs` (`build_links_native_c_library_from_manifest_native_section`)
- `examples/pkg/ffi_zlib.aic`


### Intrinsic declarations (AGX1-T1)

`src/lexer.rs`, `src/parser.rs`, `src/ir.rs`, `src/formatter.rs`, and `src/typecheck.rs` model intrinsic runtime bindings directly.

- Surface syntax: `intrinsic fn ... -> ... effects { ... };`
- Intrinsic declarations are signature-only; parser rejects bodies/contracts/generics with `E1093`.
- Canonical IR/JSON carries explicit metadata: `is_intrinsic` and `intrinsic_abi`.

Example source (standard-library code: user programs cannot call `aic_*` intrinsic symbols, rule `E2102`):

```aic fragment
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
- `examples/core/intrinsic_declaration_demo.aic`
- `examples/core/intrinsic_declaration_invalid_body.aic`

### Intrinsic binding verifier (AGX1-T3)

`aic verify-intrinsics [INPUT] --json` validates intrinsic declarations against backend lowering expectations before release.

- verifies runtime ABI metadata (`intrinsic_abi = runtime`)
- verifies every intrinsic has a known backend lowering: a runtime binding (`INTRINSIC_BINDING_EXPECTATIONS`) or a builtin lowering by name (`BUILTIN_INTRINSIC_LOWERINGS`)
- verifies runtime-binding declaration signatures against accepted backend shapes and runtime symbol mapping
- for `std`, every backend-lowered function is a signature-only `intrinsic fn` (no placeholder bodies); a missing lowering fails compilation with `E5020`

Deterministic JSON fields:

- `schema_version`, `input`, `files_scanned`, `intrinsic_declarations`, `verified_bindings`, `builtin_lowerings`, `issue_count`, `ok`
- `issues[]` with stable kinds: `parse_diagnostic`, `unsupported_abi`, `missing_lowering`, `signature_mismatch`, `missing_runtime_symbol`

Examples:

```bash
aic verify-intrinsics std --json
aic verify-intrinsics examples/verify/intrinsics/invalid_bindings.aic --json
make intrinsic-placeholder-guard
```

`make intrinsic-placeholder-guard` enforces that AGX1 runtime-bound std intrinsics remain declaration-only in policy modules (`std/concurrent.aic`, `std/net.aic`, `std/proc.aic`).

### Registry provenance and trust policy (PKG-T4)

`src/package_registry.rs` extends package install security with signature metadata and trust-policy gating.

- Registry release metadata now supports optional:
  - `signature`
  - `signature_alg`
  - `signature_key_id`
- Publish signing:
  - if `AIC_PKG_SIGNING_KEY` is set, publish emits deterministic HMAC-SHA256 signatures over `package/version/checksum`.
  - key id uses `AIC_PKG_SIGNING_KEY_ID` (default `default`).
- Install trust policy:
  - policy config is per registry entry (`aic.registry.json -> registries.<alias>.trust`).
  - supports:
    - `default`: `allow` or `deny`
    - `allow`: package patterns (`prefix*` or exact)
    - `deny`: package patterns (`prefix*` or exact)
    - `require_signed`: global signature requirement
    - `require_signed_for`: package-pattern signature requirement
    - `trusted_keys`: `key_id -> env var name` mapping for verification keys
- Security diagnostics:
  - `E2119`: trust policy denied install.
  - `E2124`: signature verification or trusted-key configuration failure.
- Auditability:
  - `InstallResult` JSON now includes `audit` records (`decision`, reason, checksum/signature verification, key id).

Implementation and test references:

- `src/package_registry.rs`
- `tests/e7_cli_tests.rs` (`pkg_trust_policy_enforces_signatures_and_emits_audit_records`)
- `examples/pkg/policy_enforced_project/`

### Monorepo workspace support (PKG-T5)

`src/package_workflow.rs` now models workspace package graphs, shared lockfiles, and deterministic build ordering.

- Workspace root manifest:
  - `aic.workspace.toml` with `[workspace].members = [ ... ]`
- Deterministic graph/order:
  - workspace package dependencies are inferred from member manifests
  - build order is topological with lexical tie-breaks for determinism
- Shared lockfile:
  - `aic lock` on a workspace root (or a member package) writes one shared `aic.lock` at workspace root
  - lockfile includes per-member dependency path metadata for scoped resolution
- Workspace diagnostics:
  - `E2125`: invalid workspace manifest/member metadata
  - `E2126`: workspace package dependency cycle
  - `E2127`: a loaded module comes from a `std` that is not the one of the compiler. It is an error for the shared `std` and a warning for the other places (`OtherStd::is_error`). `src/build.rs` puts the files of `std/` into the binary (`STD_FILES` in `src/toolchain.rs`) and the path of the build folder (`AIC_BUILD_FOLDER`). `Places` in `src/toolchain.rs` has the folders in their order, and none of them belongs to a project. The rest of the compiler tells `std` by the name of a module, so `is_under_std_root` in the loader is the only guard: every other file with `module std.*;` is `E1314`. `check_std` also warns about a file of the project or of a package with the name of a module of `std`. The order of the folders is this: a compiler outside of its build folder is an installed one, which uses the shared `std` and writes it when it is missing. A compiler in a build folder of `cargo` never uses the shared one: when its source folder is gone (`Places::lost`), an import of `std` fails with the reason. `aic setup` replaces it, and `check_std` in `src/package_loader.rs` compares the files. A copy of the compiler outside of the build folder counts as installed, so a gate that runs one sets `AIC_STD_ROOT`; a test for the installed compiler sets `AIC_HOME` to a temporary folder
- CLI integration:
  - `aic check <workspace-root>` runs all members in deterministic order
  - `aic build <workspace-root>` emits artifacts to `target/workspace/<package>/`
  - the workspace build makes each library anew and prints `up-to-date` when the file is already the same. It has no key of its own: the build cache makes this fast, and `ZERO_AR_DATE` keeps the time out of the library

Implementation and test references:

- `src/package_workflow.rs`
- `src/main.rs`
- `tests/e7_cli_tests.rs` (`workspace_check_and_build_execute_in_deterministic_order`, `workspace_cycle_is_reported_as_diagnostic`, `workspace_build_is_incremental_for_unchanged_members`)
- `examples/pkg/workspace_demo/`

### Agent-grade package ecosystem documentation (PKG-T6)

`docs/package-ecosystem/` now provides end-to-end machine-first runbooks for PKG-T1..PKG-T5.

- `README.md`:
  - capability map and deterministic contract summary
  - canonical runnable examples list
- `publish-consume.md`:
  - public publish/search/install flow
  - private registry scopes/auth/mirror flow
  - expected deterministic failure codes (`E2114`, `E2117`, `E2118`)
- `workspaces-and-locks.md`:
  - workspace manifest model
  - shared lockfile semantics and offline behavior
  - workspace diagnostics (`E2126`, `E2108`, `E2109`)
- `ffi-and-supply-chain.md`:
  - extern/native linking safety rules and diagnostics
  - trust/signature verification workflow (`E2119`, `E2124`)
- `failure-playbooks.md`:
  - resolver conflict, auth/config, provenance, lock/cache incident response steps

Validation hooks:

- `Makefile` `docs-check` now requires the package ecosystem doc set files.
- `tests/e7_cli_tests.rs` + `scripts/ci/examples.sh` exercise the documented package examples and flows.

### Checksum verification + offline cache (E6-T3)

`src/package_workflow.rs`:

- Computes deterministic package checksum from `aic.toml` + `.aic` files.
- Verifies dependency checksums before compilation.
- Maintains `.aic-cache/` copies for offline builds.
- `is_part_of_package` says which entries of a package folder count. The checksum, `aic pkg publish`, `aic pkg install` and the cache all ask it, because the checksum of a copy has to be the checksum of the source. `aic coverage`, `aic checkpoint` and `aic migrate` ask it too. A command that reads all sources of a project calls `collect_project_sources`, which asks it for each entry: `aic test`, `aic symbols`, `aic context`, `aic synthesize` and the language server do. Add a new folder of `aic` there, and do not write a second list. A file that `aic build` wrote does not count either: `is_build_output` finds its copy in `.aic/artifacts/` by the hash of the content.
- Supports offline mode via CLI flag `--offline` on check/build/run/ir/diag.

Diagnostics:

- `E2107`: dependency checksum/source mismatch.
- `E2108`: missing offline lock/cache prerequisites.
- `E2109`: corrupted offline cache entry.

### API doc command (E6-T4)

`src/docgen.rs` + CLI `aic doc`:

- Emits deterministic docs to output directory (default `docs/api`).
- Produces:
  - `index.html`
  - `index.md`
  - `api.json`
- Includes signatures, effects, contracts, invariants, and deprecation metadata.

### Compatibility + deprecation policy (E6-T5)

`src/std_policy.rs`:

- Deprecated APIs declared in static policy table.
- Typecheck emits warning diagnostics for deprecated API usage.
  - `E6001` warning with replacement guidance.
- Modules that left `std`: `REMOVED_MODULES` has the package or a sentence for each. `resolve_import` in `src/package_loader.rs` takes the text and the help of `E2100` from it when no file has the module, so a project can still have a module with the old name. This table is the only place of the compiler that names a package.
- Functions and types that left a module that is still in `std`: `REMOVED_ITEMS` in `src/std_policy.rs` has a sentence for each. `src/typecheck/removed_items.rs` adds it as the help of `E1208`, `E1218`, `E1224` and `E1228`, for `name` with an import of the module and for `module.name`. `tests/installed_std_tests.rs` checks every row. Fields that left a type have rows in `REMOVED_FIELDS`, for `E1225` and `E1228`.
- The channel intrinsics (`aic_conc_channel_int_intrinsic`, `aic_conc_send_int_intrinsic`, `aic_conc_recv_int_intrinsic`, ...) take the id of a channel as an `Int`, so they own nothing. `Sender` and `Receiver` of `std.concurrent` own the channel, and the messages of a channel are the ids of payload slots.
- Compatibility baseline:
  - `docs/std-api-baseline.json`
- Policy lint command:
  - `aic std-compat --check --baseline docs/std-api-baseline.json`
- Constants and type aliases have the kinds `const` and `type` since schema version 3. `StdApiSymbol::declaration` reads the internal names of older baselines.
- `visibility`, `crate_fields` and the methods are in the baseline since schema version 4. `resolver::effective_visibility` decides for `std`, where no modifier means public; `aic diff --semantic` uses it too. `visibility_changes` compares two snapshots, and `CompatReport` has breaking and compatible ones.
- `unstable` is in the baseline since schema version 6. `compare_snapshots` leaves out the symbols that the baseline has as unstable, and `new_marks` finds the stable ones that get the mark.
- `src/unstable.rs` reports the uses of unstable parts (`E6010`) after the other checks, only for a program without errors. It asks the search of the editor (`lsp_names::Names::uses`) for each part, so a new way to name a declaration has to be known there. A program that loads no part with the mark pays nothing.
- `tests/internal_names_tests.rs` runs the tools on a project that imports all of `std` and looks for internal names in their output.

Diagnostics:

- `E6002`: std compatibility check failure (CLI policy lint output).

## E7 Summary (CLI + Diagnostics + IDE Tooling)

### CLI contract and deterministic exits (E7-T1)

- Command/flag/exit contract metadata: `src/cli_contract.rs`
- CLI contract command: `aic contract --json [--accept-version <v1,v2,...>]`
- Scaffold usage guide with exact command/output pairs: `docs/agent-tooling/scaffold-guide.md`
- Patch authoring guide: `docs/agent-tooling/patch-authoring.md`
- Agent protocol schemas:
  - `docs/agent-tooling/schemas/parse-response.schema.json`
  - `docs/agent-tooling/schemas/ast-response.schema.json`
- `docs/agent-tooling/schemas/check-response.schema.json`
- `docs/agent-tooling/schemas/ownership-report.schema.json`
- `docs/agent-tooling/schemas/checks-report.schema.json`
- `docs/agent-tooling/schemas/ownership-diff.schema.json`
- `docs/agent-tooling/schemas/behavior-diff.schema.json`
- `docs/agent-tooling/schemas/review.schema.json`
- `docs/agent-tooling/schemas/build-response.schema.json`
- `docs/agent-tooling/schemas/fix-response.schema.json`
- `docs/agent-tooling/schemas/testgen-response.schema.json`
- `docs/agent-tooling/schemas/session-response.schema.json`
- `docs/agent-tooling/schemas/patch-response.schema.json`, `docs/agent-tooling/schemas/patch-response-1.1.schema.json`
- `docs/agent-tooling/schemas/patch-request.schema.json`, `docs/agent-tooling/schemas/patch-request-1.1.schema.json`
- `docs/agent-tooling/schemas/validate-call-response.schema.json`
- `docs/agent-tooling/schemas/validate-type-response.schema.json`
- `docs/agent-tooling/schemas/suggest-response.schema.json`
- `docs/agent-tooling/schemas/context-response.schema.json`, `docs/agent-tooling/schemas/context-response-1.1.schema.json`, `docs/agent-tooling/schemas/context-response-1.2.schema.json`
- `docs/agent-tooling/schemas/query-response.schema.json`, `docs/agent-tooling/schemas/query-response-1.2.schema.json`
- `docs/agent-tooling/schemas/symbols-response.schema.json`
- Protocol guide:
  - `docs/agent-tooling/protocol-v1.md`
- Protocol fixtures:
  - `examples/agent/protocol_parse.json`
  - `examples/agent/protocol_ast.md`
- `examples/agent/protocol_check.json`
- `examples/agent/protocol_ownership.json`
- `examples/agent/protocol_checks.json`
- `examples/agent/protocol_behavior_diff.json`
- `examples/agent/protocol_review.json`
- `examples/agent/protocol_build.json`
- `examples/agent/protocol_fix.json`
- `examples/agent/protocol_testgen.json`
- `examples/agent/protocol_session.json`
- `examples/agent/protocol_patch.json`, `protocol_patch_receipt.json`, `protocol_patch_stale.json`
- `examples/agent/protocol_validate_call.json`
- `examples/agent/protocol_query.json`
- `examples/agent/protocol_query_ownership.json`
- `examples/agent/protocol_symbols.json`
- `examples/agent/protocol_validate_type.json`
- `examples/agent/protocol_suggest.json`
- Autofix engine:
  - planner/applicator in `src/diag_fixes.rs`
  - command: `aic diag apply-fixes <path> [--dry-run] [--json] [--offline]`
  - numbers of two types (#545, `src/typecheck/number_types.rs`): `help_with_operands` takes the last `E1230`, `E1231` or `E1232` and adds `(a as Int)` for the operand whose type converts exactly (`NumericKind::converts_exactly_to`), unless the result would then not fit its place, the left operand of a shift would get more bits, or another fix edits a part of the operand. `note_wrong_argument` collects the arguments that are a variable with the wrong integer type; `fix_types_of_locals` runs at the end of the function and gives the `let` the type of the parameter when all uses of the variable are such arguments and `literal_has_type` can check the value again with that type.
  - response counts (DIAG-T2, #465): `collect_safe_fix_plan` tracks which diagnostic each candidate edit came from, so `FixPlan::skipped` lists the errors and warnings left unfixed (`no-fix`, `unsafe-fix`, `guess`, `conflict`). `apply_safe_fixes` reports `applied_count`/`skipped_count`/`skipped` and sets `ok: false` on a conflict or when the input has errors and no edit applies.
  - missing-import fixes: `Checker::import_fix`/`with_missing_import_fix` attach `import <module>;` to `E1300`, `E1301`, `E1304`, `E1313` and `E2102` (unambiguous cases only).
  - non-exhaustive match fixes: `Checker::missing_match_arms_fix` builds the arm edit from `match_usefulness::render_pattern` (witnesses with open range bounds at the domain ends). The match span is queued in `pending_match_arm_fixes`; at the end of `check_function` a function without `panic` records `match_arm_panic_sites`, and `add_match_arm_effect_fixes` (after `check_transitive_effects`) walks the call graph's callers, adds one `panic` effect-declaration fix per function to the match diagnostic, and rewrites every other `effects { .. }` fix on the same clause to that edit, so `diag_fixes` deduplicates them. `effect_declaration_fix` inserts before `capabilities`/`requires`/`ensures`, or right after the return type.
  - `unreachable(msg)` builtin: `typecheck::UNREACHABLE_BUILTIN`, signature `(String) -> !` with `effects { panic }` and no import; codegen lowers it like `panic` (`generator_core::gen_call`).
  - names (#552): `src/typecheck/unknown_names.rs` reports each unknown name. It asks `src/std_names.rs` first, which reads the functions of the built-in `std` (`functions_of`) and has the tables of other languages (`NAMES`, `BY_TYPE`, `TYPES`, `MODULES`, `METHODS`). A test checks that each target exists and is not deprecated, so a renamed function of `std` needs its row changed. The tables have names of languages and their standard libraries only, never of another library or a product. `closest_name` in `src/suggest.rs` (edit distance, limit 1/2/3 by name length, ties broken by name) comes last. A fix is `Confidence::Certain` only when the table says that the function does the same and a trial of the call (`errors_of`) has no error; a similar name is always `Confidence::Guess`.
  - a `let` whose initializer has the bare type `<?>` after an earlier error no longer adds `E1204`; the original error is the only report.
- Parse recovery for mistakes carried over from other languages (`src/parser.rs`): `name!(..)` macro calls (`E1322`, `src/parser/macros.rs`: the function or f-string with the same meaning), `Option<Int>` type arguments (`E1323`, `>>`/`>>>` split through `Parser::pending_angle_closes`), `impl Trait for Type` (`E1324`, parsed as `impl Trait[Type]`), `var`/`elif`/`x++` (`E1325`, tokens rewritten so parsing continues), `for (x in xs)` (`E1326`), `P -> body` match arms (`E1044`) and `fn f(): Int` (`E1006`). Each carries a fix that `aic diag apply-fixes` applies; `tests/golden/diagnostics/*.aic` pins message, position and fix and checks that the fixed source parses.
  - other forms (#552, `src/parser/foreign_forms.rs`): `parse` runs the parser, looks at the first syntax error with the functions in `FORMS`, writes the tokens of AICore in place of the form and parses again, up to `MOST_FORMS` times. A form is a function `fn(&View, usize, &str) -> Option<Found>` with the place and the code of the error. `Found::new` gives the parts for the parser and a certain fix, `guess_if` and `without_fix` weaken it. Correct files take no extra time: nothing runs without an error. `'text'` and backticks are read in `src/lexer/foreign_text.rs`; `a ** b`, `x?.name` and `0 < a < 3` parse in another way and get their help in `src/typecheck/foreign_operators.rs`.
  - `tests/other_languages_tests.rs` has a row for each name and form: the text in the program after `apply-fixes`, which then has to pass the check, or the text of the help. Add a row with each new form.
- A file with lexer, parser or package errors is not type checked: `driver::run_frontend` reports only the loading diagnostics, so cascades of a syntax error (`E1202` for a body cut short, `E1208` for `format` in `format!`) never appear. Missing-`;` errors (`E1033`, `E1062`) point at the end of the statement, where the `;` belongs.
- Effect suggestion engine:
  - analyzer in `src/suggest_effects.rs`
  - command: `aic suggest-effects <path> [--offline]`
- Contract suggestion engine:
  - `src/suggest_contracts.rs` builds the clauses and compiles the program with them; `src/suggest_contracts/refusals.rs` finds the conditions for `requires`
  - `refusals::needed` walks only over code that runs in each call and stops where the function can return a result. Keep this rule: a clause must never refuse an argument that had a result before. `a_function_with_a_suggested_precondition_accepts_each_good_argument` in `tests/suggest_contracts_cli_tests.rs` adds each clause and runs the program
- Exit code mapping:
  - `0`: success
  - `1`: diagnostic/runtime failure
  - `2`: command-line usage error
  - `3`: internal/tooling failure
- Contract doc: `docs/cli-contract.md`

### SARIF export (E7-T2)

- SARIF emitter: `diagnostics_to_sarif(diags, tool_name, tool_version)` in `src/sarif.rs`
- CLI support:
  - `aic check --sarif`
  - `aic diag --sarif`
- SARIF docs:
  - `docs/sarif.md`

### Explain command (E7-T3)

- Explanation engine: `src/diagnostic_explain.rs`, built per code from the catalog (DIAG-T4, #467).
  `src/diagnostic_catalog.rs` embeds `docs/errors/catalog.md` with `include_str!` and parses it once
  (`catalog_row`, `selfhost_meaning`); `tests/diagnostic_catalog_tests.rs` uses the same parser.
- Each entry: `title` (subsystem from the code range plus how the code is produced), `summary` (the
  row's description: the cause), `mode`, `wrong_example`/`right_example` (the trigger and fix
  programs of runnable rows), `produced_by` (the trigger prose of other rows), `selfhost_meaning`
  (from the catalog's "Self-host meanings of shared codes" table), `remediation` (fix strategy) and
  `spec_refs`. The fix strategy for runnable rows is the token diff from the wrong to the right
  example (`diff_hunks`, at most three edits, else "rewrite the code the way the right example
  does"), a pointer to `aic diag apply-fixes` when `diag_fixes::applies_fixes_for(code)`, and the
  command that confirms the fix; other rows use the catalog's fix cell.
- Commands:
  - `aic explain E####`
  - `aic explain E#### --json`
- Coverage guarantee:
  - `registry_explain_coverage()` and `every_registered_code_has_a_unique_entry` (no two non-reserved
    codes share a cause) in `src/diagnostic_explain.rs`; `explain_entries_match_the_catalog_rows` in
    `tests/diagnostic_catalog_tests.rs` checks every entry against its row.
- Editing a catalog row changes `aic explain` after a rebuild; no other file holds per-code text.

### Diagnostic catalog contract

`docs/errors/catalog.md` has exactly one row per code in `REGISTERED_DIAGNOSTIC_CODES`:

```text
| `E1234` | Mode | Description | Trigger | Fix |
```

- Runnable modes hold single-file programs (one line, `|` written as `\|`):
  - `check`: `aic check` reports the code for the trigger. This includes `E6006`, which `unused_analysis::unused_variables` adds after the front end in `aic check`, `aic diag`, the daemon and the language server.
  - `warn-unused`: only `aic check --warn-unused` reports it (unused-analysis warnings). `src/unused_analysis.rs` finds the uses through `src/type_names.rs` and the calls that the checker resolved, and an import is reported only when the program compiles without it.
  - `build`: the trigger passes the checker and code generation reports the code.
  - The fix must not report the code and must have no error diagnostics at all.
- Described modes are not run; their trigger/fix cells say how the code is produced and resolved:
  `cli` (a CLI command), `package` (manifest, lockfile, registry or workspace fixture),
  `selfhost` (self-host tools under `compiler/aic`), `internal` (defensive backstop the checker
  always pre-empts; the row names the code users see instead), `reserved` (never emitted),
  `retired` (no longer emitted).
- `tests/diagnostic_catalog_tests.rs` (run by `make test-unit`) parses the table, runs every runnable
  trigger and fix through `driver::run_frontend` (plus `unused_analysis` for `check` and `warn-unused`, plus
  `codegen` for `build`), and fails when:
  - a registered code has no row, a row names an unregistered code, or a code has two rows;
  - a row is malformed (wrong cell count, unknown mode, trigger/fix not one code span);
  - two rows share a trigger program, or two non-`reserved` rows share a description (the placeholder
    pattern this test replaced);
  - a trigger does not report its code, or a fix reports it or any error.
- `E5040` (a program with TLS and no OpenSSL) comes from `compile_with_clang_artifact_with_options_and_runtime` as a `DiagnosticError` (`src/diagnostics.rs`)., the type that errors of `aic.toml` have too. The daemon puts it into `diagnostics`. Use it for each error that the user has to fix and that a step after the check finds.
- `E5037` and `E5039` are the only `build` rows. `E5039` (an executable without `main`) comes from
  `FrontendOutput::build_diagnostics`, which each command that makes an executable asks before code
  generation. `Resolution::entry_main` is the `main` that starts the program; code generation gives it
  the name `aic_main`, also when an imported module has a `main`. The check/build parity policy
  (`docs/diagnostic-codes.md`) allows no other codegen error after a clean `aic check`. Every other `E5xxx` row is `internal` and names
  the checker code that reports its programs first. A new `build` row is a parity bug to fix, not to
  document.
- Const initializers and struct field defaults: the checker and code generation share the evaluator
  in `src/const_eval.rs` (exact `i128` integers that take the declared integer type). The checker runs
  it after all items are checked (`Checker::evaluate_compile_time_values`) and reports `E1316`/`E1317`;
  codegen's reports (`E5002`, `E5006`, `E5007`, `E5023`) are backstops. Extend the evaluator, not one
  side, when you add a compile-time operator.
- When you add a diagnostic code: register it, add its row with a verified trigger and fix, and update
  the `(N codes)` count in the catalog introduction.

### LSP support and IDE integration (E7-T4)

- Server entrypoint: `aic lsp` (`src/lsp.rs`)
- Implemented methods:
  - `initialize`, `shutdown`
  - `textDocument/didOpen`, `textDocument/didChange`, `textDocument/didSave`
  - `textDocument/hover`, `textDocument/definition`, `textDocument/formatting`
  - `textDocument/references`, `textDocument/signatureHelp`
  - `textDocument/completion`, `textDocument/rename`
  - `textDocument/codeAction`, `textDocument/semanticTokens/full`
- What a name means (`src/lsp_names.rs`):
  - `Names::meaning` finds the declaration behind one word for hover and definition, and `Names::rename` finds all uses of a declaration. Both walk the syntax tree of the compiled program with its scopes. `src/type_names.rs` gives types, traits, functions and constants by the rule of the compiler, the checker gives the method behind a call and the struct of a field.
  - A name without a clear meaning is `Meaning::Unclear`. A rename has edits only when no such name can stand for the renamed declaration. Keep it like that when you add syntax: visit the new names in `Walk`, or they stop every rename that they could belong to.
  - A project has programs for several entry files (tests, examples). `rename` compiles as many of them as it needs to cover the files that contain the word.
  - `Names::uses` (`src/lsp/references.rs`) finds the uses with the same search as a rename, `meanings_in`. It leaves unclear names out, because an answer with most uses helps more than none. It has no limit for the number of programs: it drops the loaded ones after `MAX_PROGRAMS`. `other_name` knows the second names of `std` (`v.len()` is `vec_len`), by the rule of `check_std_method_call`.
  - The text of open files comes from the editor (`run_frontend_with_sources`).
- Help for arguments (`src/lsp/arguments.rs`): `call_at` finds the call around the cursor in the tokens, because the program of an unfinished call does not parse. `completed` writes the same text with an empty call, `f()`, and an end for the statement. Then `Names::meaning` tells which function it is. The checker records the function of a call before it compares the number of the arguments, and this has to stay so.
- Diagnostics (`publish_diagnostics`): one notification for the file, and one for each manifest or lockfile with diagnostics. `LspServer::manifests` remembers these files, so that a corrected one gets an empty list. Quick fixes and contract hints use the same program (`program_of`).
- Doc comment pipeline (`[DOC-T2]`):
  - symbol indexing extracts contiguous `///` blocks above declarations
  - hover renders fenced `aic` signatures and markdown docs
  - completion emits summary in `detail` and full markdown in `documentation`
  - coverage includes functions, structs, enums, traits, and enum variants
- Diagnostics parity:
  - LSP diagnostics are built from frontend diagnostics and filtered by file.
  - JSON diagnostic transports may include optional `reasoning` metadata for supported high-frequency codes; absence is the stable fallback for unsupported families.
- Autofix integration:
  - code actions are emitted from diagnostic `suggested_fixes` with deterministic quick-fix edits
  - missing effect declaration diagnostics (`E2001`, `E2005`) carry deterministic effect-clause edits
- IDE docs:
  - `docs/ide-integration.md`
- Sample workspace:
  - `examples/e7/lsp_project/`
  - `examples/agent/lsp_workspace/`
  - `examples/vscode/doc_hover_completion_showcase.aic`

### Debug adapter bridge (VSCODE-T9)

- CLI bridge command: `aic debug dap`
  - resolves backend in order: `--adapter`, `AIC_DEBUG_ADAPTER`, `lldb-dap`, `lldb-vscode`
  - forwards stdio directly to backend for DAP launch/step/breakpoint/variables/stack operations
- VSCode extension integration:
  - debug type contribution: `aic`
  - command: `aic.debug.createLaunchJson`
  - launch resolution auto-builds `.aic` targets with `aic build --debug-info`
  - optional `breakOnContractViolation` injects startup breakpoint at `aic_rt_panic`
- Example:
  - `examples/vscode/debugger_launch_demo.aic`

### One program for the tests of a file (PG-T3, #541)

- `test_suite::build` compiles one program for the cases of a file. The attribute runner and the property runner each call it, because a property needs more imports. `main` compares the number of the test with that of each case and runs the statements of this case (`Case::call`). The C function `case_of_test_runner` gives the number: a constructor reads `AIC_TEST_CASE` and removes it, so the test does not see it.
- One process for each test. Never run two tests in one process: a panic ends it, and the mocks, the environment and the seed are state of the process.
- An error in a test must not reach the other tests. An error at a test function, or at its case in `main`, belongs to this test, and `Builder::build` tries the program again without the function. Its lines stay, so the other lines keep their numbers. A test that calls a function that is left out gets an error too, and shows that of the called test. An error at another place is the result of each test. For this, the compiler has to report the misuse of a generic function at the call and not in its body; it does (`E1291`, `E1361`).
- `test_suite::run_files` gives the programs and their runs to `test_jobs::run_all`. The runs of a program come before the next program, so that its folder goes away soon. `--jobs` (`RunSettings::jobs`) is the limit for both kinds of jobs, and for the fixtures.
- `aic coverage` uses the same programs. Some runs of a program can write the list of called functions at the same time, so `TestProgram::output` reads only whole lines.
- Tests: `src/test_suite.rs`, `src/test_jobs.rs`, `tests/test_programs_tests.rs`. Example: `examples/test/one_process_for_each_test.aic`.

### Built-in fixture harness (E7-T5)

- Harness modules:
  - `src/test_harness.rs`
  - `src/attr_test_runner.rs`
  - `src/property_test_runner.rs`
  - `src/test_suite.rs` and `src/test_jobs.rs`; see [One program for the tests of a file](#one-program-for-the-tests-of-a-file-pg-t3-541)
- Command:
  - `aic test [path] --mode all|run-pass|compile-fail|golden [--filter <pattern>] [--seed <n>] [--replay <id|artifact>] [--timeout <seconds>] [--jobs <n>] [--json]`
- Fixture categories discovered by directory segment:
  - `run-pass`
  - `compile-fail`
  - `golden`
- Attribute-based test discovery (mode `all`):
  - `#[test]` marks runnable tests
  - `#[should_panic]` marks expected-failure tests
  - `#[allocation_limit(N)]` limits the bytes that a `#[test]` requests, see [Limits for the memory of a test](#limits-for-the-memory-of-a-test)
  - helper assertions available in test files: `assert(...)`, `assert_eq(...)`, `assert_ne(...)`
- Property-based test discovery (mode `all`):
  - `#[property]` runs with default deterministic iterations
  - `#[property(iterations = N)]` overrides iteration count per property
  - a parameter can have every type with the trait `Arbitrary` of `std.testing`, also a derived one; see [Property tests](#arbitrary-and-property-tests)
  - failing runs report seed + counterexample and perform shrinking for smaller repro inputs
- Effect mocking support (mode `all`):
  - `std.io` exposes `MockReader` / `MockWriter` helpers (`mock_reader_from_lines`, `install_mock_reader`, `mock_writer_take`)
  - runtime IO calls are interceptable in tests via mock APIs and deterministic env controls
  - attribute/property test subprocesses default to deterministic/isolated IO via `AIC_TEST_NO_REAL_IO=1` and `AIC_TEST_IO_CAPTURE=1` (overridable by caller env)
  - when `AIC_TEST_NO_REAL_IO=1`, accidental real `fs`/`net`/`proc` calls are rejected with structured `sandbox_policy_violation` diagnostics
- Replay metadata and deterministic rerun:
  - failing `aic test --json` runs emit `replay` metadata (`replay_id`, artifact path, seed/time/mock/trace context)
  - replay artifacts persist under `.aic-cache/test/replay/` of the project, at most 20 (`remove_old_replay_files` in `src/main.rs`)
  - `aic test --replay <id|artifact>` replays with captured deterministic context
- CI/automation output:
  - JSON mode emits machine-readable report to stdout
  - each run persists `test_results.json` in `.aic-cache/test/` of the project, or in `--output-dir`; `report_for_file` gives it paths from the root of the project
- Sample fixtures:
  - `examples/e7/harness/`
  - `examples/e7/test_framework/`
  - `examples/e7/property_framework/`
  - `examples/test/mock_io.aic`
  - `examples/test/replay_failure.aic`
  - `examples/test/mock_isolation_violation.aic`
  - `examples/test/derived_generators.aic`
  - `examples/test/edge_values.aic`
  - `examples/test/condition_values.aic`

### Deterministic incremental daemon (AG-T4)

- Server entrypoint: `aic daemon` (`src/daemon.rs`)
- Transport: line-delimited JSON-RPC 2.0 over stdio.
- Implemented methods:
  - `check`
  - `build`
  - `stats`
  - `shutdown`
- Cache strategy:
  - frontend cache keyed by canonical input + `offline` + content fingerprint
  - build cache keyed by canonical input + output + artifact + `debug_info` + content fingerprint
- Invalidation:
  - fingerprints include package checksum + resolved dependency checksums + dependency-context markers
  - dependency edits force deterministic cache misses
- Determinism verification:
  - build responses include `output_sha256`
  - warm/cold parity tests compare artifact digests
- Docs:
  - `docs/agent-tooling/incremental-daemon.md`
- Example:
  - `examples/agent/incremental_demo/`

### Agent cookbook and task recipes (AG-T5)

- Recipe docs:
  - `docs/agent-recipes/README.md`
  - `docs/agent-recipes/feature-loop.md`
  - `docs/agent-recipes/bugfix-loop.md`
  - `docs/agent-recipes/refactor-loop.md`
  - `docs/agent-recipes/diagnostics-loop.md`
  - `docs/agent-recipes/memory-ownership.md`
- Coverage:
  - feature delivery loop
  - bugfix/autofix loop
  - deterministic refactor loop
  - diagnostics triage loop
- Recipe quality gates:
  - each recipe includes protocol fixture references and fallback behavior
  - docs-as-tests execute command blocks between recipe markers
- Validation tests:
  - `tests/agent_recipe_tests.rs`
  - `make test-e7` includes recipe docs-as-tests execution

### Agent-grade tooling documentation (AG-T6)

- Tooling index:
  - `docs/agent-tooling/README.md`
- Versioned protocol reference:
  - `docs/agent-tooling/protocol-v1.md`
- Positive fixtures:
  - `examples/agent/protocol_parse.json`
  - `examples/agent/protocol_check.json`
  - `examples/agent/protocol_build.json`
  - `examples/agent/protocol_fix.json`
  - `examples/agent/protocol_validate_call.json`
  - `examples/agent/protocol_validate_type.json`
  - `examples/agent/protocol_suggest.json`
- Negative fixtures:
  - `examples/agent/protocol_parse_error.json`
  - `examples/agent/protocol_build_error.json`
  - `examples/agent/protocol_fix_conflict.json`
- LSP request/response workflow examples:
  - `examples/agent/lsp_workflow.json`
- Validation gates:
  - `tests/agent_protocol_tests.rs` validates schemas, fixtures, and docs references
  - `make test-e7` includes agent protocol + recipe docs-as-tests suites

## E8 Summary (Verification + Fuzzing + Performance Gates)

### Conformance suites (E8-T1)

- Conformance catalog (expected behavior source of truth):
  - `examples/e8/conformance_pack/catalog.json`
- Categories:
  - `syntax`
  - `typing`
  - `diagnostics`
  - `codegen`
- Runner API:
  - `load_catalog(path)` and `run_catalog(root, catalog)` in `src/conformance.rs`
- Test:
  - `tests/e8_conformance_tests.rs`

### Lexer/parser/typechecker fuzzing (E8-T2)

- Engine:
  - `src/fuzzing.rs`
- Targets:
  - `FuzzTarget::Lexer`
  - `FuzzTarget::Parser`
  - `FuzzTarget::Typecheck`
- Seed corpus:
  - `tests/fuzz/corpus/*`
- Regression replay corpus:
  - `tests/fuzz/regressions/*`
- Nightly stress gate:
  - ignored test in `tests/e8_fuzz_tests.rs`
  - workflow `.github/workflows/nightly-fuzz.yml`

### Differential roundtrip validation (E8-T3)

- Engine:
  - `src/differential.rs`
- Flow:
  - parse -> IR build -> format -> parse -> IR build -> semantic snapshot compare
- Report includes first divergence line when mismatch exists.
- Tests:
  - `tests/e8_differential_tests.rs`
- Reference file:
  - `examples/e8/roundtrip_random_seed.aic`

### Execution matrix across targets (E8-T4)

- Matrix definition:
  - `examples/e8/execution-matrix.json`
- Runner:
  - `run_host_matrix(root, matrix)` in `src/execution_matrix.rs`
- Modes:
  - `debug`
  - `release`
- CI:
  - dedicated `execution-matrix` job in `.github/workflows/ci.yml` (Linux + macOS).
- Platform policy:
  - Windows target is explicitly marked build-only (`execute=false`) with a documented note.

### Performance budgets (E8-T5)

- Budget policy:
  - `benchmarks/service_baseline/budget.v1.json`
- Target baselines:
  - `benchmarks/service_baseline/baselines.v1.json`
- Dataset stability lock:
  - `benchmarks/service_baseline/dataset-fingerprint.txt`
- Runner:
  - `run_perf_gate(...)` and `build_trend_report(...)` in `src/perf_gate.rs`
- Report artifact:
  - `target/e8/perf-report.json`
  - `target/e8/perf-report-<target>.json`
  - `target/e8/perf-trend-<target>.json`
- CI:
  - `make test-e8` in Linux full validation job.
  - per-target perf gate run in `execution-matrix` job (Linux + macOS) with perf artifacts uploaded.

### Deterministic concurrency stress/replay (AGX3-T3)

- Plan:
  - `examples/e8/concurrency-stress-plan.json`
- Gate:
  - `tests/e8_concurrency_stress_tests.rs`
- Coverage:
  - `examples/io/worker_pool.aic`
  - `examples/io/structured_concurrency.aic`
  - `examples/io/generic_channel_types.aic`
  - `examples/io/many_senders_and_receivers.aic`
- Artifacts:
  - `target/e8/concurrency-stress-report.json`
  - `target/e8/concurrency-stress-schedule.json`
  - `target/e8/concurrency-stress-replay.txt`
- Replay control:
  - `AIC_CONC_STRESS_REPLAY=<seed>:<round>:<case_id>`

### Verification-quality runbooks (QV-T6)

Agent-grade docs for all QV gates:

- `docs/verification-quality/README.md`
- `docs/verification-quality/contracts-proof-obligations.md`
- `docs/verification-quality/effect-protocols.md`
- `docs/agent-recipes/capabilities.md`
- `docs/verification-quality/fuzz-differential-runbook.md`
- `docs/verification-quality/concurrency-stress-replay.md`
- `docs/verification-quality/perf-sla-playbook.md`
- `docs/verification-quality/incident-reproduction.md`

Verifier-focused examples:

- `examples/verify/qv_contract_proof_fail.aic`
- `examples/verify/qv_contract_proof_fixed.aic`
- `examples/verify/capability_protocol_ok.aic`
- `examples/verify/capability_missing_invalid.aic`
- `examples/verify/fs_protocol_ok.aic`
- `examples/verify/fs_protocol_invalid.aic`
- `examples/verify/file_protocol.aic`
- `examples/verify/file_protocol_invalid.aic`
- `examples/verify/net_proc_protocol_ok.aic`
- `examples/verify/net_proc_protocol_invalid.aic`

## E9 Summary (Release Security + Operations)

### Reproducibility pipeline (E9-T1)

- Script: `scripts/release/release_ops.py` (`manifest`, `verify-manifest`). The release of `aic` is no part of `aic`.
- Local CI: `make repro-check`

### Release automation (E9-T2)

- Workflow:
  - `.github/workflows/release.yml`
- CI integration:
  - `.github/workflows/ci.yml` includes E9 checks in Linux full validation.
- Local preflight:
  - `make release-preflight`

### SBOM, checksums and attestations (E9-T3)

- Script: `scripts/release/release_ops.py sbom`
- Files of a release: `scripts/release/release_files.py` (`pack`, `sums`, `notes`)
- Licenses of the linked Rust packages: `scripts/release/third_party_licenses.py`. An unknown license or a missing text is an error, see `docs/release/matrix.md`.
- Check like a user: `scripts/release/check_download.sh`. The release workflow runs it before it publishes, and `tests/release_files_tests.rs` runs it with changed files.
- The commands of `docs/release/verify-download.md` and of the script are the same. A test compares them, so change both.

### Security audit and threat model (E9-T4)

- Threat model:
  - `docs/security-threat-model.md`
- Gate: `make security-audit` (`scripts/release/release_ops.py security-audit`). `src/main.rs` forbids `unsafe` code. `src/lib.rs` denies it, and `UNSAFE_PLACES` in the script counts the three places with `#[allow(unsafe_code)]`.

### Sandboxed resource limits (E9-T5)

- Runtime limits module:
  - `src/sandbox.rs`
- CLI:
  - `aic run ... --sandbox none|ci|strict`
- Linux implementation:
  - `prlimit` wrapper in `run_with_limits(...)`
- Permissions in the runtime (`part01.c`):
  - `aic_rt_sandbox()` has the settings. `aic_rt_env_set_args` calls it before the program starts, and it reads the environment only then. Do not read `AIC_SANDBOX_*` or `AIC_TEST_NO_REAL_IO` in another place, because the program can change its environment.
  - `aic_rt_sandbox_keeps(name)` says which variables nobody may change. Each function that changes the environment, or takes variables for a child, asks it.
- C code: `SandboxPolicy::errors_for_c_code` gives `E5041` for each `extern` function and for `[native]`, when the policy denies something. `build_file` in `src/main.rs` and `run_profiled` in `src/profile.rs` call it before they generate code. A new way to run a program with a policy must call it too.

### Compatibility and migration policy (E9-T6)

- Policy doc:
  - `docs/compatibility-migration-policy.md`
- Migration runbook:
  - `docs/security-ops/migration.md`
- Support policy:
  - `docs/release/lts-policy.md`
  - `docs/release/compatibility-matrix.json`
- OPS runbooks:
  - `docs/security-ops/README.md`
  - `docs/security-ops/release-runbook.md`
  - `docs/security-ops/sandbox-operations.md`
  - `docs/security-ops/telemetry.md`
  - `docs/security-ops/migration.md`
  - `docs/security-ops/incident-response.md`
- CLI:
  - `aic migrate <path> --dry-run --json`
  - `aic migrate <path> --report <file>`
- Check: `scripts/release/release_ops.py policy`
  - `BRANCH_FIELDS` has the kinds of promises that `docs/release/compatibility-matrix.json` can make, so a promise such as a number of days needs a change of the script. `docs/release/lts-policy.md` has to name each branch and each system of that file.
- `src/selfhost_mode.rs` has the check that `aic build` makes before it uses the self-host compiler.

## Impl Methods as Function Values (#445 parity)

- Language surface: `C::get` names an impl method (inherent or trait impl) as a value. The `self` receiver is the first parameter, so `fn get(self) -> Int` gives `Fn(C) -> Int`; `fn scaled(&self, k: Int) -> Int` gives `Fn(C, Int) -> Int`.
- Checker (`src/typecheck.rs`, `ExprKind::Var` value path): the same rules as named functions apply: a generic function is no value (`E1282`), and the effects of the function are in the type of the value.
- Codegen (`src/codegen/generator_core.rs`): `resolve_function_value_symbol` considers impl methods as well as top-level functions, skipping generic ones; `ensure_fn_value_adapter` builds the usual env-ignoring adapter that forwards to the method's LLVM symbol.
- `&mut self` methods (SYNTAX-T1, #448) take the receiver by pointer, so they are rejected as values (`E1303`) and skipped by `resolve_function_value_symbol`. A `&mut self` method value that reaches codegen without the checker reports `E5034` instead of getting a by-value adapter.
- Verification: `src/typecheck.rs` tests `method_values_take_the_receiver_as_first_parameter` (types, and `E1303` for arguments, struct fields and trait impl methods) and `mutable_self_receivers_are_checked`, `src/codegen/tests.rs` tests `impl_methods_lower_as_function_values` and `mutable_receiver_methods_are_not_lowered_as_function_values`, `tests/execution_tests.rs` test `exec_first_class_fn_value_from_impl_method`, the parity gate `tests/check_build_parity_tests.rs`, and `examples/core/method_values.aic`.

## Symbol-Keyed Call Lowering (CORR-T13, #502)

- Every `ir::ExprKind::Call`, including a method call (`m.read()`, callee `FieldAccess`), carries the checker's callee symbol (`Checker::call_symbols`, attached in `src/driver.rs`).
- Codegen (`src/codegen/generator_core.rs`) passes that symbol to `gen_method_call`, `gen_named_function_call_with_receiver`, `gen_mutable_receiver_method_call` / `gen_mutable_receiver_function_call` (`src/codegen/generator_place.rs`) and, through `gen_json_builtin_call`, to `resolve_call_sig_for_types`. `callee_symbol` keeps the symbol only when it is a function declared under the name being called; `callee_sig`, `callee_llvm_name` and `has_mutable_receiver` then read `fn_sigs_by_symbol`, `fn_llvm_names` and `mutable_receiver_symbols`, and generic instances are filtered by symbol. Without a symbol these helpers use the bare name; each such call site has a comment saying why no symbol exists (`for` desugaring, invariant helpers, a std wrapper lowered to its intrinsic, trait-bound calls in generic bodies).
- `gen_call` never lowers a call that the checker resolved to a user-module function as a std builtin, also when the call is qualified (`codec.encode(p)`).
- Verification: `tests/execution_tests.rs` tests `exec_same_named_methods_of_same_named_types_in_two_modules_reach_their_own_module` (failed with `E5014`/`E5012` before), `exec_same_named_methods_on_different_types_reach_their_own_type` and `exec_user_module_functions_named_like_std_json_generics_run_the_user_function` (failed with `E5014` before; with one instantiation it silently ran `json.encode`).

## Place Assignment and `&mut self` (SYNTAX-T1, #448)

- Language surface: `p.x = v`, `p.a.b = v`, `t.0 = v`, `t.1.0 = v`, `v[i] = x`, `items[i].qty = x`, and `self.n = v` / `self = v` in `&mut self` methods. Rules and diagnostics are in `docs/reference/statements.md`.
- Data model:
  - `ast::Stmt::Assign` / `ir::Stmt::Assign` carry `path: Vec<PlaceProjection>` after the root `target`.
  - The IR builder binds each index expression to a hidden `$place_index<N>` local (`ir_builder::PLACE_INDEX_BINDING_PREFIX`) emitted just before the assignment; `ir::PlaceProjection::Index` names that binding. The formatter prints the expression back inside the brackets.
  - `Param.mutable_receiver` marks a `&mut self` receiver; the resolver copies it to `FunctionInfo.mutable_receiver`.
- Checker (`src/typecheck.rs`): `place_type` types the path (`E1297`, `E1298`); `check_mutability` (`src/typecheck/mutability.rs`) checks the root, and the ownership pass borrows and moves; `mutable_receiver_calls` records `&mut self` calls so `check_mutable_receiver_call` and the closure capture check can validate the receiver.
- Codegen (`src/codegen/generator_place.rs`): a place assignment rebuilds each level (`insertvalue` for structs and tuples, `aic_rt_vec_set` for `Vec`), re-runs invariant helpers, and stores the new root. A `&mut self` function takes its receiver as `T*`; callers pass the receiver's storage address (`place_address`) or spill a temporary.
- Invariants around a receiver: `call_on_place` runs the invariant helpers of the structs around the receiver after the call, from the inside out (`ir::fields_around`), while a scope owns the result. The other passes know of this read: `Lowering::call` in `src/last_use.rs` (by the names of the fields, since it has no types), `with_invariant` in `src/ownership/data.rs`, `read_by_invariants` in `src/ownership.rs` (`E1277`, also for an assignment), and `check_total_receiver` in `src/typecheck.rs` (`E2015`).
- Verification: `tests/execution_tests.rs` (`exec_place_assignment_*`, `exec_mutable_self_methods_update_the_callers_value`, `exec_field_assignment_rechecks_struct_invariants`, `exec_mutable_self_calls_recheck_the_invariants_around_the_receiver`, `exec_vec_index_assignment_out_of_bounds_panics`), `tests/panic_cleanup_tests.rs` (`a_method_that_breaks_an_invariant_around_its_receiver_panics`), `tests/ownership_tests.rs` (`an_invariant_that_is_checked_again_reads_its_fields`), `src/typecheck.rs` tests (`place_assignment_targets_are_type_checked`, `mutable_self_receivers_are_checked`, `trait_impl_receiver_mode_must_match`), `src/parser.rs` tests, and `examples/core/place_assignment.aic`.

## Memory Model Decision (MEM-T1, #469)

- The memory model is hybrid reference counting: [ADR 0001](../adr/0001-memory-model.md). Shared values (`String`, `Bytes`, `Vec`, closures, `Box[T]`, and aggregates containing them) are copied in O(1), changed copy-on-write, and freed when their last copy is gone; last uses transfer ownership without count updates; resource handles stay single-owner with moves and explicit close.
- Work in MEM-T2 to MEM-T6 and TRAIT-T8 follows the "Consequences for the follow-up issues" section of the ADR; do not introduce Rust-style move errors for shared values.

## Heap Memory (MEM-T2, #470)

User-facing rules: `docs/reference/memory.md`. The module documentation of `src/codegen/generator_memory.rs` states the lowering rules next to the code.

**Blocks.** Every heap block of the runtime has a 16-byte header in front of its data (`AicRtBlock` in `src/codegen/runtime/part01.c`): the reference count, then one word that a `Vec` buffer uses for the number of initialized elements (`meta.committed`) and a type-erased box for its routines (`meta.ops`). A count of -1 marks static data: a string literal is emitted as `{ i64 -1, i64 0, [L x i8] }`, and retain and release ignore it. A count below -1 marks a block that several threads can see, see [Values Between Threads](#values-between-threads-trait-t8). Inside the runtime `malloc`, `calloc`, `realloc` and `free` are macros for counted blocks. Memory that libc or another library allocated must go back through `aic_rt_sys_free`.

**Enums (#568).** `src/codegen/enum_layout.rs` decides how an enum lies in memory. The generator does not see it: it writes an enum as `{ i32 number, payload of variant 0, payload of variant 1, ..., drop flag }`, and `share_payloads` translates each `extractvalue`, `insertvalue` and `getelementptr` with a field of an enum at the start of `finish()`. After that, `type_names::text_of` has the fields in memory.

- Make an enum only with `Generator::push_enum`. It sets the number first and then at most one payload.
- Ask for the number before you read or change a payload, also for a payload that would be empty. The payload of another variant has the same bytes.
- No code may take the address of the number. Load the enum, or store a whole one.
- Every enum has a name (`%type.<checksum>`), also a small one, because the translation finds enums by it. The checksum covers the whole layout, not only the fields: `Option[Int8]` and `Result[Int8, ()]` have the same fields and different places.
- An access has a line of its own, with two spaces in front. `translate` stops with an internal error when it cannot follow the path to a field of an enum.
- `aic cost` and the cost model read the code with a field for each variant (`EnumStorage::FieldPerVariant`), because they follow the parts of a payload.
- A payload moves together with the enum around it (`path_of_fields` in `src/ownership.rs`), or out of the address that a pattern has in its own arm. So `take_from_place` never takes a part out of an enum, and `part_at` stops with an internal error when a path goes into one.

**Small blocks (#618).** `src/codegen/runtime/small_blocks.c` allocates blocks of up to 512 bytes with their header. Its first comment has the design: pages of 4 KB with blocks of one size, a pool of pages for each thread, a list for blocks that another thread ends, and chunks of pages that go back to the system.

- Only the macros for counted blocks use it (`aic_rt_small_*` in `aic_rt_block_try_alloc`, `_calloc`, `_realloc` and `aic_rt_block_free`). `aic_rt_sys_*`, the memory of the runtime for itself, stays with the system.
- The compiler passes `AIC_RT_SMALL_BLOCKS`, but not with `--system-allocator`. The self-host compiler does not pass it, because it uses the runtime without this file. `AIC_RT_HAS_SMALL_BLOCKS` is also not set with `--check-leaks` or a sanitizer, on Windows and on WebAssembly. Then the same names are macros for `aic_rt_sys_*`.
- About a page of another pool, a thread reads only `pool` and the size of the blocks, and only while it has a block of that page. Everything without a pool, and the list of pools, belongs to `aic_rt_pages_lock`. No code of a program runs while a thread has this lock.
- A child after `fork` runs no code that allocates before its `exec`, so no lock stays closed in it.
- `tests/runtime/small_blocks.c` tests it alone, also with ThreadSanitizer. `make memory-soak` and the normal builds of `make memory-fuzz` test it in programs.

**Two layers.** They are independent, and a value can need both.

- *Counted layer*: `String`, `Bytes`, `Vec`, closure environments and `dyn` boxes. `type_has_shared` is true for every type that holds one, and for every type of the resource layer.
- *Resource layer*: handles, futures, and user types with a `Drop` impl. They have one owner and are not counted. See [Handle Ownership and Last Use](#handle-ownership-and-last-use-mem-t3-471).

**Ownership of values in generated code.**

- `gen_expr` returns a value that is valid until the innermost `DropScope` ends: borrowed from a place, or an owned temporary registered with `temp_value`.
- Whoever keeps a value takes it with `own_value`, which hands over a temporary, takes a value out of the place it moves from, or adds a reference. Use `own_operand` when every operand of the expression is already evaluated: it can also take the last use of a variable that another operand reads. Never call `own_value` on a new owned value that was not registered: it would add a second reference, which nobody releases.
- Code that runs conditionally or repeatedly is generated between `open_region` and `close_region`. Coerce the result to the slot's type before `close_region`.
- `MemCtx::empty_slots` has the locals whose value moved away on every path to this line; no code is written to release them. A region keeps the set from before it, and only slots that are in both sets are empty after it. A `match` arm with a guard has a third path, the one with a false guard, so `branch_on_guard` also takes the slots out that the guard filled. The arms are generated in the order of the text, because a false guard leads to a later arm: code must never be generated before a guard that leads to it.
- A call result is owned by the caller. A function owns the parameters that it takes and borrows the others, see [Borrowed Parameters](#borrowed-parameters-mem-t9). Runtime functions and `extern "C"` functions borrow their arguments. `&mut self` is a pointer and is not counted.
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

**Counting runtime.** `aic run --count-memory` and `aic build --count-memory` compile the runtime with `AIC_RT_COUNT_MEMORY=1`. User-facing rules: [Counts of Memory Operations](../reference/memory-counts.md).

- The counters, the report and all their helpers are one block in `part01.c`, before the allocator. The places that count are calls of `aic_rt_count` and its helpers, which are empty macros in every other build. So a normal runtime has no code, no data and no names of them (`a_built_program_writes_its_report_and_a_normal_one_has_no_counters`).
- `count_in_runtime` sends each `retain` and `release` of generated code to the runtime, as for `--check-leaks`. Generated code therefore counts nothing itself, and nothing is counted twice. The one operation that only generated code sees is the detach of a `Box`: `src/codegen/memory_counts.rs` adds a call of `aic_rt_count_detach` to `@aic_mem_box_own_*`.
- The names of the operations and their meanings are those of the cost model (epic #575). So memory that the runtime asks for with `aic_rt_sys_*` is an `allocate` too, and `bookkeeping` says how much of `allocate` that is. A new one needs a line in `AIC_RT_OPERATIONS`, in the schema and in the document.
- In a counting build, `memcpy` in the runtime is a macro that counts a `copy`, unless the size is a constant. Use `aic_rt_copy_value` for one element or the contents of a box: its size comes from the type, so it is no `copy`. A function that copies a part of any size in steps of a constant size, such as `aic_rt_copy_text`, calls `aic_rt_count_copy` itself.
- Code that gives a sole owner a larger block with `malloc` and `free` calls `aic_rt_count_as_reallocate(bytes, 0)`, so that this is a `reallocate` and not an `allocate`. When a release ends the old block, the second argument is 1 and the call comes before that release.
- **Places.** `CountedCode::llvm_ir` in `src/codegen/memory_counts.rs` takes the places from the debug information (`note_place`), so `CodegenOptions::debug_info` is on in a build that counts. Before a call it writes `call void @aic_rt_count_at(i32 N)`, once in each block of code and for each new place. `N` is the place in the table `@aic_count_places`; 0 is none. A function with a scope reads the place of its caller at its start and puts it back before each `ret` and `musttail call`. All other functions have no places, so their work belongs to the caller: the glue of a type, adapters, and the runtime.
- A panic skips the end of a function, so `aic_rt_catch_info` puts the place back. The thread of a task starts with the place that started it. Code that starts another thread for work of the program has to do the same.
- To give an operation a better place, call `note_place` in the generator. This also gives a debugger the better place.
- All threads add to the same atomic counters, one table for each place. The report exists from the start of the program with `interrupted`; the last `atexit` handler replaces it.
- `src/count_memory.rs` writes the description of the build into the program (`CountedBuild`), and tells the user of `aic run` when a report is not complete. The program gets the path of the report in `AIC_COUNT_MEMORY_OUTPUT` and removes the variable, because a program that it starts can count too.
- Test switch: `AIC_TEST_COUNT_OVERFLOW` starts each counter just below the largest number.
- Tests: `tests/memory_count_tests.rs`. They have the exact counts of small programs. When a change of the compiler or the runtime makes a program cheaper, correct the numbers there.

#### Limits for the memory of a test

`#[allocation_limit(N)]` compares `N` with a report of the counting runtime. User-facing rules: [Memory](../reference/memory.md#allocation_limit).

- `src/allocation_limit.rs` has the attribute, the codes `E1387` to `E1389`, the sum of a report and the messages. `validate_allocation_limit` in `src/parser.rs` finds the wrong ones.
- `build_programs` in `src/attr_test_runner.rs` puts the tests with a limit into a program of their own, with `RunSettings::count_memory`. Each run writes its report into the folder of the program (`CaseProgram::memory_counts`). `with_limit` puts the result of the test and the limit together.
- Work of the runner must not count. What it adds to the text of the file has no scope in the debug information, captured output and mocked input use `aic_rt_sys_*`, and a test that returns a `Result` ends its count with `aic_rt_count_end` before the runner looks at the result.
- The places are those of the file on disk, although the runner changes its text (`src/codegen/debug_info.rs`).
- Tests: `tests/allocation_limit_tests.rs`. They have exact numbers, which must be the same on macOS and Linux.

**Library artifacts.** `add_library_memory_fallback` (`src/codegen/mod.rs`) gives `obj` and `lib` modules weak definitions of the counting functions they call, like the panic fallback. A failed allocation ends with the same message and exit code there. A change of the header must change `LIBRARY_MEMORY_FALLBACKS` too.

**Self-host.** The frozen compiler in `compiler/aic` links this runtime and never releases anything. The functions it calls keep their signature and still borrow their arguments (`aic_rt_vec_push`, `aic_rt_vec_get`, the `aic_rt_string_*` functions it uses).

Verification: `tests/memory_management_tests.rs`; `debug_runtime_detects_misuse_of_counted_blocks`, `lexical_drop_releases_strings_in_reverse_lexical_order` and `trait_drop_releases_are_lifo_and_drop_runs_for_the_owner` in `src/codegen/tests.rs`; `exec_object_artifact_with_shared_values_links_without_the_runtime` in `tests/execution_tests.rs`; `run_check_leaks_*` in `tests/e7_cli_tests.rs`; `make examples-leak-check`. Example: `examples/core/constant_memory.aic`.

## Memory Gates (MEM-T14)

What each gate finds, how to work with a failure, and the limits: [Memory gates](../verification-quality/memory-gates.md).

- **Reference build.** `aic run --count-every-copy` (hidden) calls `Ownership::count_every_copy` before code generation. Parameters that are only used get the mode `Count` (the callee has a copy of its own), and `borrows_value` and `type_is_transferable` in the code generator refuse every borrow and every last use. Values that hold a channel or a lock are the exception, because a program can see when their last copy goes: they work as in the normal build. A new result of the analysis that saves a count has to be turned off for this build too, or no gate can find a mistake in it.
- **Sanitizers.** `RuntimeInstrumentationOptions` has `check_leaks`, `asan` and `tsan`. `add_function_attribute` gives every generated function the attribute that clang needs to instrument it. Functions that the generator writes in another form than a line that starts with `define ` would not be checked.
- **`aic run` and `aic test`** start a small shell for their programs (`src/program_guard.rs`). The shell waits for the end of a pipe that only `aic` holds, and stops the programs then, so a killed `aic` leaves no program behind. Start each program of a user with `Program::start`: the program tells the shell its process id before its first instruction.
- **Gate scripts.** `scripts/ci/example_programs.py` has what all gates share: which examples run, one scratch folder and one process group for each run, time limits, and the compiled runtime. `leak-gate.py`, `sanitizer-gate.py` and `memory-fuzz.py` use it. `memory-soak.py` runs one server program for a long time and compares its memory; the server is `benchmarks/memory/soak_server.aic`. `memory-speed.py` counts the instructions and cycles of the programs in `benchmarks/memory/speed/`, and `program-speed.py` those of the pairs of programs in `benchmarks/speed/`, one in AIC and one in Rust. `speed_gate.py` measures and compares for both, and `memory_speed_tests.py` and `program_speed_tests.py` have the tests. When you add or change such a program, change its text in `outputs` of `benchmarks/memory/speed.json` or `benchmarks/speed.json` too, and make new baselines. `memory-counts.py` compares the memory operations of these and of the programs in `benchmarks/memory/counts/` with `benchmarks/memory/counts.json`. A change of one of these programs, of the compiler, the runtime or `std` that changes the counts needs `make memory-counts-update` in the same commit, with the reason for each count that rose. `ownership-gate.py` compares the ownership reports of the same programs with `benchmarks/memory/ownership/`, and with `--against` also the modules of `std` with those of an older commit. A change that makes a function do more needs `make ownership-update` in the same commit. It reads the JSON of `aic diff --ownership`, so a new `kind` there needs a text in `MEANINGS` and a decision in `can_stop`. `gate_report.py` has what the gates with a reviewed file share: the result, the warning, the report and the older commit. `exemptions.py` reads the exceptions with an end date for both, and `cost-summary.py` makes one table of the reports of all four gates about cost. `agent-tasks.py` gives the tasks in `benchmarks/agent-tasks/` to an AI agent and judges the answers; a change of a memory rule can need a change of a task. A wrong answer, a broken task and a broken harness are different outcomes: before the script calls an answer wrong, the right answer of the task has to pass. `agent_task_record.py` has the format of `run.json` and `results.json`. Both can become public, so a new part of them needs an entry in `MANIFEST` or `TRIAL` that says which values fit, and `"unknown"` for what is not known. Raise `SCHEMA_VERSION` when the meaning of a part changes. `test_agent_tasks.py` tests all this with small scripts in the place of an agent. `agent-pairs.py` compares changes of whole projects in AICore and in Rust: `agent_pairs.py` reads the pairs in `benchmarks/agent-tasks/pairs/` and judges an answer, `agent_trial_tool.py` is the `./aic` and the `./cargo` of a trial, `agent_pairs_report.py` makes the page, `agent_runs.py` has what both scripts share, and `memory_limit.py` stops a program with too much memory in the same way on macOS and Linux. A change of the language or of `std` can need a change of the AICore side of a pair; then change the Rust side only if both still do the same. `AGENT` in `agent_task_record.py` and `MANIFEST` in `agent_pairs_report.py` say which values fit. After a change of the results or of the report, make the files in `benchmarks/agent-tasks/example/` again, or `test_agent_pairs.py` fails.

Verification: `runtime_compile_flags_include_the_thread_sanitizer`, `sanitizers_check_every_function_that_the_program_defines` and `borrowed_arguments_are_not_counted` in `src/codegen/tests.rs`; `a_program_ends_with_the_aic_run_that_started_it` and `run_refuses_two_sanitizers_at_once` in `tests/e7_cli_tests.rs`; the gates. Example: `examples/core/names_keep_their_value.aic`.

## Runtime Tables and Threads (MEM-T13)

User-facing rules and the lock order: [Objects and Threads](../io-concurrency-runtime.md#objects-and-threads). The code is at the top of `src/codegen/runtime/part01.c` (`AicSlotHeader`, `AicSlotTable`).

**Slot table.** A table is a list of blocks with 64, 128, 256, ... slots. A block never moves and is never freed, so a pointer to a slot stays valid. Free slots are in a lock-free list, so taking and returning a slot is one step. The upper half of the list head counts the changes, which protects the compare-exchange from an old value. A handle is refused when the use counter in it is not that of the slot.

Pick one of two protocols for a new table:

| Protocol | For | Calls |
|---|---|---|
| One thread at a time | objects whose calls only work in memory: maps, buffers, payloads, `Arc` | `aic_rt_slot_lock`, `aic_rt_slot_unlock`, `aic_rt_slot_close_locked`. The user count in the state of the slot is the lock, so one compare-exchange checks the handle and takes it. |
| Counted users | objects whose calls can block: files, processes, sockets, TLS streams, async operations, tasks, channels, locks | `aic_rt_slot_enter`, `aic_rt_slot_leave`, `aic_rt_slot_close`. The check and the count are one atomic step. The last thread that leaves a closed slot releases the object and calls `aic_rt_slot_put`. An object that needs one, has a lock of its own. |

- Use the `AIC_RT_USE_...` macros (`AIC_RT_USE_MAP`, `AIC_RT_USE_SOCKET`, ...) where they exist: they leave the slot at every way out of the scope. Never keep a slot pointer after that.
- A slot that is not open belongs to one thread (the one that took it, keeps it, or left it last), which changes `state` with a plain load and store. Every other thread, also one with an old handle, changes `state` only with a compare-exchange from a value that is open for its handle. ThreadSanitizer does not find a mistake here, because all accesses are atomic. `stale_handles_do_not_disturb_a_slot_that_opens_at_the_same_time` (`src/codegen/tests.rs`) does.
- A slot lock is not recursive. While one is held, run no code that can close or open an object of the program: release the old value (`aic_rt_box_release`) after the unlock. Making a second owner of a value and handing it over with `AIC_RT_SHARE` are allowed, because they run no code of the program. `AIC_RT_SEND` can run a `drop` method. The `eq` and `cmp` of map keys run under the lock too: a key cannot hold a handle, so they do not reach the map.
- Do not wait for a socket, a process, a task or a timer with a lock.
- `AIC_RT_ID_TABLE_INIT` is for ids that `std` also gives out as `UInt32` (processes, tasks, channels, payloads, `Arc`): 12 bits for the slot and 18 for the use counter. A slot after the first 4,096 has the full handle with bit 61 (`AIC_RT_ID_LONG`) as its id, which does not fit into a `UInt32`. `aic_rt_id_of_handle` and `aic_rt_handle_of_id` convert. A stale id is recognized until its slot was used 262,144 times more.
- Each thread keeps one map slot and one buffer slot for itself (`aic_rt_slot_take_kept`), so a loop that creates and drops maps does not touch the shared list. A new kind of thread that runs AICore code has to call `aic_rt_slots_thread_ends` at its end.

**All variables of the runtime.** Every `static` variable that is not `const` is in this list. Add a new one here with its reason. *Once* means that `pthread_once` writes it before the first read.

| Variables | Why they are safe |
|---|---|
| `aic_rt_maps`, `aic_rt_buffers`, `aic_rt_fs_files`, `aic_rt_procs`, `aic_rt_conc_tasks`, `_channels`, `_mutexes`, `_rwlocks`, `_payloads`, `_arcs`, `_atomic_ints`, `_atomic_bools`, `aic_rt_conc_tls`, `aic_rt_net_sockets`, `aic_rt_net_async_ops`, `aic_rt_tls_streams`, `aic_rt_tls_async_ops` | Slot tables, atomics only. The slots follow a protocol above; the value of an atomic is atomic, and those of a thread-local belong to one thread each. |
| `aic_rt_map_kept`, `aic_rt_buffer_kept`, `aic_rt_releases`, `aic_rt_vec_changes`, `aic_rt_walks`, `aic_rt_equals`, `aic_rt_exposed_maps`, `aic_rt_json_last_error_*`, `aic_rt_json_calls` | One for each thread (`_Thread_local`). |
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

User-facing rules: [Values that cross threads](../reference/memory.md#values-that-cross-threads). The code is in `src/codegen/runtime/part01.c`, section "Values that leave their thread", and in the `hand_over` functions of `src/codegen/generator_memory.rs`.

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
| `aic_rt_map_expose(handle)` | the entries of a map, see [Generic Maps](#generic-maps-trait-t7-483). Always `AIC_RT_SHARE`, because other handles can name the same map |
| `aic_rt_async_hand_over(frame)` | the frame of a future. Always `AIC_RT_SHARE`: a temporary in a frame can point into a block of another slot, so no block may move |

**Tables.** `AicConcValue` holds a value of a payload or an `Arc` in the slot itself (up to 64 bytes) or in a block. `aic_rt_conc_payload_store_value` and `aic_rt_conc_arc_new_value` take the value over, also when they fail: then they release it. `aic_rt_conc_payload_take_value` moves it out, and `aic_rt_conc_arc_get_value` makes a second owner. Nothing goes through JSON.

**Guards.** See [Channels and Locks](#channels-and-locks-mem-t16).

**A new way between threads** has to hand the value over before another thread can see it: use `emit_value_for_runtime` for a value and `gen_thread_entry` for a closure.

**A new type with storage** needs a case in `type_has_blocks`, `push_hand_over` and `push_share`.

Verification: `sending_*`, `an_arc_gives_its_value_to_threads_without_a_copy`, `a_change_of_a_shared_value_stays_in_its_thread`, `every_kind_of_value_can_cross_threads`, `threads_change_a_locked_value_in_turn`, `threads_take_values_out_of_boxes_that_they_share`, `a_value_that_left_a_lock_goes_into_another_one_after_a_change`, `an_unlock_costs_as_much_as_the_change`, `a_waiting_future_can_share_storage_with_another_thread` and `a_constructor_that_fails_returns_an_error_and_drops_its_value` in `tests/memory_management_tests.rs`; `a_lock_guard_gives_its_lock_back_once` in `tests/ownership_tests.rs`; `make test-tsan`; `make examples-tsan-check`. Examples: `examples/io/shared_values.aic`, `examples/io/lock_guard_invalid.aic`.

## Channels and Locks (MEM-T16)

User-facing rules: [Channels and Locks Close Themselves](../io-concurrency-runtime.md#channels-and-locks-close-themselves). The code: `src/codegen/generator_shared_objects.rs`, `src/codegen/runtime/part03.c` and `part04.c`.

**Counted types.** `COUNTED_TYPES` in `src/ownership.rs` lists `Mutex`, `Receiver`, `RwLock`, `Sender` and the types of the [next section](#tasks-scopes-atomics-and-thread-locals-mem-t16). Their category is data, so the analysis allows copies. `is_counted_declared` checks the shape of the declaration, because a program can have a type with the same name; the generated code does the same in `counted_handle`.

- The value is the id. A copy calls `aic_rt_conc_{sender,receiver,mutex,rwlock}_retain`, and the end of a value calls `..._end` through `aic_rt_handle_release`. An alias (`HANDLE_ALIAS_BIT`) and id 0 do neither. The counts are atomics in the slot of the object, so an owner can go away on any thread.
- A struct literal is an alias, as for other handles, and so is a value whose field `handle` was written (`assign_at` in `generator_place.rs`). A type of the program with the name and shape of a std handle gets the same code, so this rule also keeps its values from ending an object of std. `std.concurrent` makes the owners: it creates an `IntChannel`, `IntMutex` or `IntRwLock` with one owner, `aic_conc_detach_intrinsic` makes the object counted with one owner of each kind, and `aic_conc_own_handle_intrinsic` turns the literal into that owner. So exactly one owner for each count, and only there.
- The last use of such a value hands it over when it is taken (`own_value`), so an element that leaves a `Vec` is not kept by the old `Vec`. A last use that only borrows does not end it (`borrowed_argument`): the channel or lock stays open to the end of the scope. The reference build of the memory gates does the same.
- A `Vec` that shares its buffer gets one of its own before an element with a channel or lock is removed (`aic_rt_vec_start_removal`, `AIC_RT_ELEM_LEAVES`). Otherwise the element would stay in the buffer for as long as the vector that no longer has it. Elements that are or hold a closure do not say what they captured, so there it can still happen.
- The runtime does not know whether the number in a queue or lock is a payload id or a plain `Int`. `slot->counted` says so: only a counted object releases what it holds.
- `aic_rt_conc_channel_leave` and `aic_rt_conc_lock_leave` return the slot when the object is closed, its owners are gone and no thread is in it.
- The payloads of a queue are released after the lock of the channel is free, because a `drop` method can use the same channel.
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

Verification: `exec_concurrency_everybody_who_waits_wakes_up` in `tests/execution_tests.rs`; `the_last_copy_closes_a_channel_or_a_lock`, `a_channel_closes_with_its_last_copy_in_another_thread` and `a_guard_gives_its_lock_back_on_every_way_out` in `tests/handle_cleanup_tests.rs`; `channels_and_locks_have_many_owners` in `tests/ownership_tests.rs`; `one_slot_serves_100_000_channels_and_locks`, `a_channel_that_holds_its_own_receiver_is_reported` and `a_lock_that_protects_itself_is_reported` in `tests/memory_management_tests.rs`. Examples: `examples/io/channels_close_themselves.aic`, `examples/io/many_senders_and_receivers.aic`.

## Tasks, Scopes, Atomics and Thread-Locals (MEM-T16)

User-facing rules: [Tasks, Atomics and Thread-Locals End by Themselves](../io-concurrency-runtime.md#tasks-atomics-and-thread-locals-end-by-themselves). `Task`, `AtomicInt`, `AtomicBool` and `ThreadLocal` are in `COUNTED_TYPES`, so everything about counted types above holds for them.

- **Slots with a count.** Their slots start with an `AicOwnedSlot`: the slot header and the number of owners. `aic_rt_owner_added` and `aic_rt_owner_is_last` work for all of them.
- **The life of a task.** The comment of `AicConcTaskSlot` in `part03.c` has the rules. A task is *finished* when it has a result, *exited* when its thread runs no code of the program any more, *taken* when one thread has the duty to release the result and to end the thread, and *over* when that is done. The one that takes it is the first join, the last owner after the exit, or the thread itself. Nobody holds a lock while a result is released, because that can run a `drop` method.
- **Scopes.** A scope has a list of its tasks that are not over, and each of them has entered the slot of the scope. A join of the scope joins the first task in the list until the list is empty. A task without owners leaves its error in the scope. `scope_cancel` sets one flag, which the tasks read.
- **Thread-locals.** One key of the system holds an array for each thread, with the value at the index of the slot of its thread-local. Another thread cannot release these values, because the counts of heap blocks belong to one thread. So `aic_rt_conc_tl_end` releases only the value of the calling thread. A task releases its values in `aic_rt_conc_thread_values_end`, before a join returns.
- **Second names.** `extract_named_handle_from_value` removes the alias bit of a `Task` before its handle goes to the runtime. An intrinsic that takes the handles in a `Vec` has to remove `AIC_RT_HANDLE_ALIAS` itself. `aic_rt_conc_join_internal` refuses a join that starts after the last owner went away (`dropped`), whether the task is finished or not. A test for `finished` would make the answer depend on the speed of the computer. Only the join of a scope is an exception.
- **A cancelled TLS read.** The worker reads from the stream and stores the text while it holds the lock of the operation. So a cancel comes before the read, or it comes too late. The read does not block.

Verification: `a_task_without_an_owner_runs_to_its_end_and_releases_its_result`, `a_scope_waits_for_tasks_without_an_owner`, `atomics_and_thread_locals_close_with_their_last_owner`, `tl_get_without_a_thread_local_ends_the_program`, `there_is_no_fixed_number_of_tasks_scopes_atomics_and_locks`, `an_operation_of_std_fs_keeps_its_result_until_the_wait`, `the_leak_report_names_every_kind_of_object` and `a_cancelled_tls_read_leaves_the_data_in_the_stream` in `tests/handle_cleanup_tests.rs`. Example: `examples/io/tasks_end_by_themselves.aic`.

## Async Operations of `std.net`, `std.tls` and `std.fs`

User-facing rules: [Async Operations End by Themselves](../io-concurrency-runtime.md#async-operations-end-by-themselves). The five types are in `COUNTED_TYPES`.

- **`std.fs`.** An operation is a task under another name: `concurrent.aic_conc_own_handle_intrinsic(AsyncFsTextOp { handle: concurrent.aic_conc_detach_intrinsic(task) })` moves the owner. `counted_handle` gives it the functions of `Task`.
- **`std.net` and `std.tls`.** Both use `AsyncIntOp` and `AsyncStringOp`, but have a table each. The id of `std.tls` has the mark `AIC_RT_TLS_OP_MARK` (bit 61), so `aic_rt_async_op_retain`, `aic_rt_async_op_end` and `aic_rt_async_poll_*` know the table. The use counter in the handles of both tables has one bit less (`AIC_RT_ASYNC_OP_TABLE_INIT`). Use `aic_rt_tls_op_id_at` to walk over the table of `std.tls`.
- **Counting.** The slot of an operation is free after the first wait, also while copies exist. So `owners` changes only while the slot is entered. The functions `aic_rt_owner_*` need a slot that stays as long as an owner exists; do not use them here.
- **The last copy** calls `aic_rt_net_async_abandon` or `aic_rt_tls_async_abandon`. They never wait for a worker. `abandoned` tells the one who finishes the operation, or who waits for it, to end the slot.
- **Bytes that go back.** `AicKeptBytes` holds them for a TCP or a TLS stream, sorted by their position. `aic_rt_net_read_now` and `aic_rt_tls_io` are the only functions that read from a stream: they take kept bytes first and count the position. A reader that takes too much gives the rest back with its position (`aic_rt_net_keep`). `read_mutex` of the socket, or `mutex` of the TLS stream, guards the store and the read together.

Verification: `a_forgotten_receive_gives_its_place_and_its_data_back`, `a_forgotten_accept_or_send_leaves_nothing_behind`, `a_forgotten_tls_operation_gives_its_place_and_its_data_back` and `the_last_copy_of_a_file_operation_ends_it` in `tests/handle_cleanup_tests.rs`; `a_future_that_is_dropped_while_it_waits_ends_its_network_operation` in `tests/memory_management_tests.rs`. Example: `examples/io/async_ops_end_themselves.aic`.

## Sockets and Processes (MEM-T16)

User-facing rules: [Ownership of resource handles](../reference/memory.md#ownership-of-resource-handles) and the [migration table](../io-migration.md#9-sockets-and-processes-have-one-owner). `TcpListener`, `TcpStream`, `UdpSocket` and `ProcHandle` are in `HANDLE_TYPES` (`src/ownership.rs`), like `FileHandle`.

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

## Handle Ownership and Last Use (MEM-T3, #471)

User-facing rules: "Ownership of resource handles" in `docs/reference/memory.md`. Two passes over the IR decide, and the code generator only follows them.

**Ownership pass (`src/ownership.rs`).** Runs in the driver after type checking, on the final IR and with the checker's resolved type of every expression, so a binding needs no written type. Values that are not unique (no handle, future or `Drop` type in any part, `Analysis::holds`) are skipped.

- State per local: the parts that moved, as field paths, with the span and the callee of the move. Branches are joined by union; loop bodies run until the state at the loop head is stable. `Walker::heads` keeps that state, and the loop starts with it in the next round of a loop around it. Without it, each level of nested loops doubles the work. Diagnostics: `E1277`, `E1278`, `E1327`, `E1328`. When the value is unique because of a `drop` method, `unique_error` puts the reason in the label of the first span (`drop_reason`: the type, or the path to the part that has it).
- `Analysis::has_drop` compares type arguments, because an impl exists for one concrete type (`impl Drop[Named[Int]]`). A type parameter in the arguments matches everything.
- The result of a call can have an argument inside, as in `check(x)?`. `part_of` applies the steps of a path only where the type of the place has them.
- Every function gets a summary (`FnOwnership`), computed to a fixpoint over the call graph: `params` (`Use` or `Take`), `returned` (the result is, or contains, a part of a parameter), `viewed` (the result refers to a value that the parameter keeps, like `vec.get`), `changed` (see below), and the type parameters it copies. `known_summary` lists the intrinsics. **Add an entry there for every intrinsic with a parameter that is not plain** (see [Ownership of Data](#ownership-of-data-mem-t7)); without one, handles count as only used and data as taken, and a test fails.
- **Shared values that a call uses up (`src/ownership/used_up.rs`, VERIFY-T10, #495).** `Sender`, `Receiver` and `Task` do not move, but `close_sender`, `close_receiver`, the joins and `cancel_task` end the variable that they get. `uses_argument_up` lists the four intrinsics behind them, and `FnOwnership::uses_up` carries the parts of each parameter through the call graph. `State::used_up` is separate from `moved`, because the code generator must not see a move: the value keeps its count and its release. Reading a value around the part is allowed, and an element of a `Vec` is left out. `E2006` and its table of functions in the type checker are gone; for a handle with one owner the move into the closing call says the same.
- **Changes that an owner would not see (`src/ownership/lost_changes.rs`).** Every exclusive access goes through `Walker::access` in `loans.rs`, which calls `note_change`. In a variable that holds a value of a parameter (`State::carried`), a change goes to `changed_params`, and `keep_changed_params` decides at the end of the function: the parameter is in `returned`, or the function takes it. `FnOwnership::changed` has the parameter in both cases, and carries the fact to callers that pass a parameter on. For a returned one, `move_into_result` moves the argument also when nothing keeps the result. In a variable that is a name for a kept value (`State::views`), a change is `E1327`. `refuse_change_in_box` looks at the methods of a trait where a value turns into a `dyn` value, and `box_of_result` gives the result of a `dyn` method that returns `self` to the box. `is_part_changed` compares types, because `carried` does not say where in the variable the value is: a change of a part beside it, or a new value for all of it, does not count. Handles do not count either (`changeable_parts`). `note_rebuilt_guard` covers `guard_set`, which changes nothing in place: a new `MutexGuard` with the `guard_kind` of a parameter is a change, because the end of the guard stores the value next to it.
- **Values that must be ended (`src/ownership/must_end.rs`, VERIFY-T10, #495).** `#[must_end(commit, rollback)]` makes a type unique (`Analysis::holds`), but not for the code generator: `holds_handle` leaves the attribute out, and `moves` gets no entry for such a value. So the attribute changes no generated code.
  - `Protocol` has the list of a type and the methods with their `impl` heads; `endings_of` gives those of one instance, so `Conn[Closed]` can have none. The summary of a listed method takes `self` whatever its body does (`KeptHow::Ends`).
  - `State::owed` maps each place that must be ended to where it got its value. A place is one *unit*: a value of a marked type, or a `Vec`, `Option` payload or type parameter that can hold one. `duties_of` splits a type into its units. `Flow::owes` carries the units of a value without a name. Taking a place hands its units over (`hand_over`), and a branch joins by union, so a unit that one path still has is owed.
  - Each way out calls `lose_scopes` with an `Exit`, which also says how to word the error. `in_flight` holds the operands that a call or literal has taken already, for a later operand with a `?`. `narrow_duties` drops the units that an arm shows to be absent (`None`), and `end_loop_over` the iterator of a `for` loop after its last item.
  - `solve_duties` runs after the summaries, only when the program has a marked type and no type error. It finds the type parameters whose values a generic function loses (`lost_type_params`), and a call with such an argument is `E2026`. `refuse_function_value` reports a function in `value_symbols` that does not own a parameter; so `touches_duties` also follows a function that only names one. `owned_params` counts all implementations of a trait method together, and `leave_to_methods` keeps the error at the `impl` that does not end the value. **An intrinsic that drops an element of its argument belongs into `loses_element`.**
  - States (`Conn[Open]`) need no rule of their own: an `impl` for one instance has the methods of the state, and `endings_of` gives its duty. `src/typecheck/states.rs` words the `E1214` for a receiver whose type differs only in its type arguments. `next_states` lists the inherent methods with `self` and what they return, and `way_between` searches at most three of them for a wanted state. `code_to_end` goes on to the end the same way (`c.open().close();`), as long as a listed method returns a value with a duty (`is_final`). `check_states_end` refuses a list from which no way leads to an end (`E2027`); it says nothing about a type that can be without a value, such as `Option` or `Vec`.
  - The checker's part is `src/typecheck/must_end.rs` (`E2027`), and refusals in `derives.rs` (`E1360`) and `map_elements.rs` (`E1362`). Verification: `tests/must_end_tests.rs`.
- Results for the code generator, in `ir::Program::ownership`: the summaries by function symbol, and `moves`, which maps an expression that names a place to the parts that move out of it (for a closure, the variables that move in). An expression without an entry leaves its value in place. `contracts::lower_runtime_asserts` adds the entries of the expressions it creates.

**Moves in generated code (`src/codegen/generator_memory.rs`).** A handle needs no drop flag, because a zero id owns nothing. A type with a `Drop` impl has one in the value, see below.

- `ValuePlace` remembers, per register, the local and the field path a value was read from. `own_value` uses it: when the pass recorded a move there, it loads the handle from the place and stores zero in it. Releasing a zeroed value does nothing, so a value that moved on one branch is closed on the others without extra code.
- Every other copy of a value with a handle is an *alias*: bit 62 of the id (`HANDLE_ALIAS_BIT`) is set, a future loses its drop function and a user `Drop` value its drop flag. Releasing an alias closes nothing and runs no `drop`; it only gives back the references to shared fields. `emit_handle_id` removes the bit before an id goes to the runtime or to user code.
- So a handle is closed at most once even if the analysis is imprecise; a missing move entry shows up as an open handle or a use after close, not as a double close.
- **Drop flag.** A user type with a `Drop` impl has a hidden last field of type `i64` (`layout.drop_flag`, `drop_flag_index`). `set_drop_flag` sets it to 1 when a value is built, also by the JSON decoder; everything that builds such a value has to call it. It is 0 in a moved value, in an alias, and in the value that `drop` receives. The release glue (`push_owner_drop`) calls `drop` when the flag is set, and `drop` then owns the fields; with a flag of 0 it only releases the fields. A handle type with a `Drop` impl needs no flag, because its id says who owns it.
- A second owner of a value shares the duty to run `drop`: `push_share_drop_flags` calls `aic_rt_drop_flag_share` on the flags of the source before the copy, which gives both the same number above 1. The release glue asks `aic_rt_drop_flag_ends` for such a number, and the last one runs `drop`.
- `aic_vec_take_intrinsic(v, i)` moves an element out of a `Vec`; `vec.take_at`, iterators and deques use it. `aic_vec_swap_remove_intrinsic` is the same for `vec.swap_remove`. `aic_conc_own_handle_intrinsic`, `aic_net_own_handle_intrinsic`, `aic_proc_own_handle_intrinsic` and `aic_tls_own_handle_intrinsic` turn a literal around a raw id (`Arc { handle: id }`, an alias) into the owner. `aic_conc_detach_intrinsic` takes a channel or lock from its unique owner and makes it counted, see [Channels and Locks](#channels-and-locks-mem-t16).
- A second owner of a value registers itself in the runtime (`aic_rt_handle_share`), and the last owner closes the resource.

**Last use (`src/last_use.rs`).** The pass runs when the generator starts, after contracts became assertions. It turns each function into a tree of steps in evaluation order and walks it backward with the places that are still read later. It knows names and control flow only, no types.

- `own_value` hands over a value at its last use by the same `take_place` that moves a handle. The slot is then empty, and `note_moved` skips its release where every path took the value.
- `type_is_transferable` leaves out what has a visible release: a unique value, which moves only where the ownership pass says so, a closure and a `dyn` value. This keeps the documented `drop` order. The hidden locals of a `for` loop may hand over closures, because the loop releases them at the same point either way.
- `LastUse::after_operands` marks a use such as the first `v` in `append(v, v)`: only `own_operand` may take it.
- A reference or a closure in an argument looks into its places until the call starts, after such a take. So `Lowering::operands` ends with a use of these places: in `f(b, &b.name)` nothing takes `b`, and the parameter gets its own share.
- A `match` on a last use gives its parts to the bindings only when no arm has a guard or a nested pattern (`binds_after_tests`): otherwise an arm that fails could have taken a part already.
- `LiveParts` has one form for each set of parts. A loop is walked until its state stays the same, so two forms for the same set can make the compiler run for ever.
- When you add an expression kind to the IR, add it to `Lowering::expr` in evaluation order. An operand that is read later but missing there would be released too early; `--check-leaks` reports that as `use_after_free`.

Counts of empty values are skipped in generated code (`push_unless_null`), so that the optimizer can drop the release of a value that was handed over. `take_first_uncounted` does the work of `aic_rt_vec_take_at` inline for the first element of a `Vec` whose elements are not counted, which is every turn of `for x in v`.

Verification: `tests/ownership_tests.rs` (every move path with its diagnostic, for handles and for types with a `drop` method, and shared values that are never reported), `tests/handle_cleanup_tests.rs` (what is closed, how often and in which order, under `--check-leaks`), the tests in `src/last_use.rs` (sources with their last uses marked), and `make examples-leak-check`. Examples: `examples/core/handle_ownership.aic`, `examples/core/drop_single_owner.aic`, and the `_invalid` file next to each.

## Ownership of Data (MEM-T7)

User-facing rules: "Ownership of data" in `docs/reference/memory.md`. The rules come from [ADR 0002](../adr/0002-ownership-memory-model.md). The report comes from `aic check --report-shares`, through `FrontendOutput::share_report`. Generated code uses the modes of the parameters, see [Borrowed Parameters](#borrowed-parameters-mem-t9). `aic check` without the flag does not run the analysis; the checker also records the types of plain expressions (`TypecheckOutput::plain_expr_types`).

- **Type categories (`ownership::category_of_name`).** Plain, data or unique, by the name of a type that no declaration explains. This is the only list: the handle pass (`Analysis::holds`), the data analysis (`DataAnalysis::category`) and the code generator (`leaf_category` in `src/codegen/generator_memory.rs`) all use it. Types with a `drop` method are unique; `Analysis::has_drop` decides that before the names do.
- **Data analysis (`src/ownership/data.rs`).** `analyze_data` turns a function into `Step`s in evaluation order (`Lowering`), then walks them backward with the places that are read later (`Liveness`). A value that something keeps is taken when no later step reads it; otherwise it is a share. A binding or closure starts as a borrow of the place it comes from. When that place changes or moves while the binding is in use, the binding goes into `Owners` and the function is turned into steps again.
- **Modes.** `solve` computes the `ParamMode`s, callees first, by call group (`Analysis::call_order`, the strongly connected components of the call graph). A mode only changes from `Use` to `Take`, and then the callers that read it are analyzed again.
- **Unknown means share or take.** A callee that cannot be found takes everything, and an unknown type is data. Keep it this way: later steps free memory by these answers, so a wrong borrow is a use after free.
- **Intrinsics (`src/ownership/intrinsics.rs`).** `known_summary` says what an intrinsic keeps; `BORROWING` lists the ones that keep nothing. An argument is kept when the code generator stores it (`own_value`) or gives it to another thread. The unit tests compare the table with the declarations in `std/`.
- **Results.** `ir::Program::ownership.data`: `params`, the modes by function, and `kept`, every value that something keeps, with the share or `None` when it is handed over. `src/ownership/report.rs` turns the shares into the text and JSON report.
- When you add an expression kind to the IR, add it to `Lowering::eval` in evaluation order, as in `src/last_use.rs`.

Verification: the tests from `a_parameter_is_borrowed_unless_the_body_keeps_it` on in `tests/ownership_tests.rs` (one for each rule), `check_report_shares_*` in `tests/e7_cli_tests.rs`, and `examples/core/ownership_shares.aic`, whose report `make examples-check` compares with `examples/core/ownership_shares.report.txt`.

## Cost Model (COST-T1, COST-T2, COST-T3, COST-T4)

The operations that a program costs, their places and the answers "absent", "possible" and "unknown" are in [ADR 0004](../adr/0004-cost-model.md). `aicore::cost::analyze` (`src/cost.rs`) gives the answers for each function, together with everything that it calls. The front end asks for them only when the program has a promise such as `#[no_alloc]`, and `aic check --report-ownership` shows them.

- **`src/cost/llvm.rs`** reads the text for LLVM: the functions, their blocks with calls, and the debug information. A place is the line and the byte column of `!dbg`.
- **`src/cost/runtime.rs`** has what each function of the runtime can do. `src/build.rs` writes this table, so `aic` reads no C source.
- **`src/cost/c_source.rs`** reads the C source for the build script and the tests; it is no module of the compiler. `PRIMITIVES` names the functions in which an operation happens; all others get what they call. When you add a function that changes the count of a block or of a handle, `the_tables_for_the_runtime_are_up_to_date` fails until a table has it. A function that allocates for the runtime itself goes into `BOOKKEEPING`, and counts as `allocate` too. A new function of the C library is `unknown` until `WITHOUT_MEMORY` has it: add it there only when it never asks for heap memory on macOS and on Linux. A call through a pointer is `unknown`, except for the names in `FOLLOWED`; a new name there also needs an entry in the tables of `calls.rs`.
- **`src/cost/values.rs`** follows the address of a function back to the code that made it: through structs, local variables, the frame of an `async fn` and the results of functions. What it cannot follow is open, and then all functions with this type count. That is right, but it says too much, so look here when generated code hands a function over in a new way.
- **`src/cost/calls.rs`** says what each call can run, and which functions in its parameters a function calls (`Callback`).
- **`src/cost/releases.rs`** counts how many releases a call can run inside each other. When this can be more than `AIC_RT_RELEASE_DEPTH`, or when nobody knows the routine, the call gets an `allocate` for the list of the runtime. A change of this list in `part01.c` makes `the_tables_for_the_runtime_are_up_to_date` fail: `RELIES_ON` has the lines that the count needs. The code in a block with the label `PUT_OFF_LABEL` runs only when the list is in use, so it does not count.
- **`src/cost/events.rs`** joins them. `Trace::read` gives an event for each call in the code of a source function, with the costs of the helpers that the compiler wrote (`aic_mem_*`, `aic_json_*`, ...). A new kind of generated function without a place needs an origin in `synthetic_origin`, or `Trace::problems` lists it.
- **`src/cost/summary.rs`** has the costs over all calls: `Summaries::answer` with the witness, and `costs` with all operations and reasons. A function has two parts there: what a caller with known arguments runs, and the function with each value that its parameters can have.
- **`src/cost/contracts.rs`** checks the promises. `CONTRACTS` has one row for each attribute: its name, its code and the operations that it forbids. The parser, the front end, the documents and `aic diff --semantic` read this table, so a new promise is a new row, an entry in `ATTRIBUTE_COMPLETIONS` of `src/lsp.rs`, and its documents. `check` reports each place of the function (`Summaries::places`) with the way to the operation: first the places that can do it, then those that nobody knows (`E1385`).
  - *Which build.* `run_frontend_with_tests` judges the program (`Settings::of_program`), so `aic check`, the editor and each build have the same errors. `FrontendOutput::build_diagnostics` judges again for an object file, a library and `wasm32`. A command that makes one of them has to call it.
  - *Which code.* `CodegenOutput::instances` has the function and the types for each symbol. A generic function without an instance gives a warning, and only in a check with the tests: a build leaves them out, and so it can have no code for a function that only they use.
  - *Which text.* The places come from the debug information. `emit_llvm_of_sources` makes it for the text in the editor, which the file does not have yet.
- **`src/cost/report.rs`** builds the report for `aic check --report-ownership`, and [its guide](../agent-tooling/ownership-report.md) explains the fields. `names.rs` finds the function of the source for each function of the generated code, by the symbol in `CodegenOutput::instances`. The functions for the invariants and the closures have no symbol of the source: the names in the debug information find them. `sites.rs` puts the events at one place together, and `places.rs` names the place after the expression there. The keys of functions and sites must not depend on a line or on a folder: `tests/ownership_report_tests.rs` compares reports of moved lines and of two folders. After a change of the fields, change `docs/agent-tooling/schemas/ownership-report.schema.json` and `SCHEMA_VERSION`; after one of the operations, the reasons or their meaning, `MODEL_VERSION`.
- **`src/list_room.rs`** finds the loops that fill a list, for `lists` in the report. `Finder::lists_of` walks through one function and knows for each local variable its first value, whether something used it, and how many loops are around it. A loop counts only when `totality::range_for_loop` knows it. `Count` is about the loop alone, and the reasons are also about the list and the end of the range. A wrong "exact" gives wrong advice, so a new form of an expression has to end in a reason until somebody proves it. `FILLED` in `tests/ownership_report_tests.rs` has a row for each rule, and puts each suggestion into the program.
- **`src/cost/compare.rs`** compares two saved reports for `aic diff --ownership`, and [its guide](../agent-tooling/commands/aic-diff.md#compare-two-ownership-reports) explains the answer. It never reads a program. `read.rs` reads a report and refuses what does not fit: a new field that the comparison needs has to make an old report `not_a_report` or raise the first number, and never count as "nothing". `pairs.rs` matches the functions, from the surest rule to a guess (`is_guess`), which is never `worse`. `places.rs` compares the places by their work, with the code of the functions that only one report has in the place of the call. `changes.rs` has the kinds of changes, in the order of importance. `is_judged` in `contracts.rs` decides which operations count: those that a promise can forbid. `loses_more_than`, `costs_more_than` and `pair_shares` in `src/ownership/` also belong to `aic diff --semantic`. After a change of the output, change `docs/agent-tooling/schemas/ownership-diff.schema.json`, whose rules for each kind the tests check, and `SCHEMA_VERSION` in `compare.rs`.
- **`src/cost/evidence.rs`** gives the costs of one declaration to `aic context --ownership`, `aic query --ownership` and the hover text. It chooses from the report and has no facts of its own: a new field of the report does not appear there by itself. `EvidenceIndex` finds a declaration by its file and position (`Declaration`), and `SHOWN` is the largest number of entries. `contracts::promises` reads the states of the promises from the diagnostics of the same check. A new field raises the version of the protocol (`OWNERSHIP_PROTOCOL_VERSION`), and answers without the flag must stay equal to the last byte. Tests: `tests/ownership_evidence_tests.rs`.
- **`Sites`** (`tests/cost_model/trace.rs`) has the expressions, statements and blocks of the program. An operation at a place without one of them is an error.

`tests/cost_contracts_tests.rs` tests the promises. `tests/cost_calls_tests.rs` tests the costs over calls. It also checks the comments "Asks for memory" in `examples/core/costs_of_calls/`.

When a change of the generated code is on purpose, write the expected files again with `AIC_BLESS=1 cargo test --test cost_model_tests` and read the difference: a new `allocate`, `copy` or `retain` is a cost for each program. The numbers of the ADR come from `cargo test --test cost_model_tests -- --ignored --nocapture`.

## Borrowed Parameters (MEM-T9)

A direct call passes a borrowed argument without a count, and the callee does not release it. The rule that keeps this safe: caller and callee read the same modes, `ir::Program::ownership.calls`, and a function without an entry takes everything.

- **Modes (`src/ownership/calls.rs`).** `FrontendOutput::lowered_for` computes them for every program that goes to the code generator, with the solver of the data analysis. They differ from the modes of the report in these points: an `async fn`, a `drop` method and a function that C can call (`obj` and `lib` artifacts, except `std`) take everything; a guaranteed tail call takes what does not outlive the frame. Code that calls `lower_runtime_asserts` directly gets no modes, so everything takes.
- **Callee.** `bind_borrowed_slot` puts the parameter into `MemCtx::borrowed_slots`. Nothing is released, moved or handed over through such a slot. Whoever keeps the value adds a reference (`own_value`), and a part that moves out of it is copied (`moved_parts`). So a mode that says `Use` for a value that the body keeps costs a count, not a crash.
- **Caller.** All direct calls go through `call_operands`. `borrowed_argument` passes a temporary or a value from a place as it is. It adds a reference, released at the end of the statement, when the value can disappear during the call: another argument of the same call takes it, the receiver of a `&mut self` method overlaps it, or its place is unknown. The last use of a local moves the value into a temporary, which releases it after the statement.
- **Calls with an unknown target.** For a function value the type decides, and three places have to agree, or a value ends twice: the call (`gen_fn_value_call`), the body of a closure (`emit_closure_helper`) and the adapter of a named function (`ensure_fn_value_adapter`). All three ask `Generator::callback_borrows`: a parameter with storage is borrowed when the result has none, and handed over otherwise. A value whose end a program can see (unique, or with a channel, lock, closure or `dyn` value in it) is always handed over. The adapter adds an owner for a function that takes what the caller lends, and releases what the function borrows of what the caller hands over. The analysis has the same rule in `DataAnalysis::lends`. A generic function has one plan for all of its instances, so there a type parameter counts as visible as soon as one instance binds it to such a type (`visible_ends`). The build that counts every copy hands everything over. A call of a `dyn` method uses the join of the modes of all implementations (`DynTraitMethodInfo::modes`), and the wrapper in the vtable releases what its own implementation only borrows. The box keeps its value during the call, so the wrapper retains `self` only for a method that takes it. A call through a trait bound is a direct call of the instance.
- **Tail calls.** `try_emit_musttail_call` can release nothing after the call. It passes a borrowed argument only when it `outlives_frame`: a literal, or a part of a borrowed parameter, also under the name that a pattern or a `let` borrows. The rule in `src/ownership/data.rs` must not allow more than the one in the generator, because the call is no guaranteed tail call then.

Verification: `borrowed_arguments_are_not_counted` in `src/codegen/tests.rs`; the tests from `every_kind_of_call_agrees_with_the_function_on_who_owns_an_argument` to `a_borrowed_argument_is_released_after_its_last_use` in `tests/memory_management_tests.rs`, `a_function_value_borrows_what_its_result_cannot_hold` there and in `tests/memory_count_tests.rs`, and `a_function_value_takes_what_a_program_can_see_ending` in `tests/handle_cleanup_tests.rs`; `make examples-leak-check`. Example: `examples/core/borrowed_parameters.aic`.

## Borrowed Names (MEM-T10)

A `let`, a name in a pattern, the item of a `for` loop, a branch value and a closure can stand for a value that something else owns. Nothing is counted for them.

- **Facts (`ownership::Borrows`).** The solver of the data analysis records where generated code can borrow, by symbol or node: `lets`, `patterns`, `branches`, `elements`, `closures`, and a `LoopMode` for each loop over a `Vec`. They are in `ir::Program::ownership.borrows`, next to the modes of the calls. A program without them (`lower_runtime_asserts` called directly) borrows nowhere.
- **Second opinion (`src/last_use.rs`).** The pass sees the final IR. It follows each borrowing name to the places it stands for, so a use of the name is a use of the owner. When the owner changes while the name is in use, the pass drops the fact, and the name owns its value. The generator reads the facts through `LastUses::borrows`, never directly.
- **Third check (`src/codegen/generator_borrow.rs`).** `borrow_as_local` borrows only when `owners_of` finds the owner of the register and `outlive_scope` says that every owner outlives the name. Otherwise the name gets a reference of its own. So a wrong fact costs a count.
- **Aliases.** `MemCtx::aliases` maps the slot of a borrowing name to its `Alias`: the places of its owners, and whether the last use may take the value out of the only one (`can_take`). Nothing is released through such a slot. A temporary that parts are read from gets a slot (`store_temporary`), so that it is an owner like any other.
- **Patterns with a guard.** A name that has to own its value borrows it until the guard holds, because the next arms can still look at the value. The functions that bind a pattern return these names (`GuardedName`), and the arm passes them to `own_guarded_names` after its guard. They are not in `MemCtx`: a guard can contain another `match`.
- **Guards that change the matched value.** The `match` then works on a value of its own (`Borrows::matches`, found by `eval_match` with `are_changed`), and all three parts have to follow that value, not the variable: `match_arms` in `src/last_use.rs` declares a hidden local for it, and the names of the arms refer to this local. A value with one owner is never copied, so `refuse_changed_by_guard` in `src/ownership.rs` reports such a guard as `E1265`.
- **Operands that a later operand changes.** `eval_operands` compares the places that a value looks at, and the captures of a closure, with what the later operands assign. The value, or the closure, then owns its data. `Lowering::operands` in `src/last_use.rs` does the same check with a hidden local for the closure.
- **Values that a `let` takes apart.** `bind_let_local` stores the value in a slot that is released at the end of the statement (`MemCtx::destructured`), so `outlive_scope` lets no name borrow from it.
- **State in `MemCtx`.** Each entry has the slot or the register it is about as its key. Do not add a list or a flag for "the current" expression there, unless the code that sets it also restores it, as for `operand_hazard`. A copy can have the register of its original, so `temp_value` removes the register from `places` and `borrowed`: a guard can change the original while the copy is in use.
- **Loops over a `Vec`.** `LoopMode::Borrow` and `Own` step a view (`gen_vec_loop_start`, `gen_vec_loop_step`): the item is loaded from the buffer and stays there. `HandOver` uses the iterator and `aic_vec_take_intrinsic`: each item moves out of the iterator, which costs a check for one owner, and a count when there are two. An item that is kept is a reason for `HandOver` only when the loop can go on after that (`Liveness::keep` asks whether the step `NEXT` of the iterator is still read); a loop that leaves with its item shares this one item. Vectors of values with one owner, and other sources, always use the iterator.
- **Closures.** The environment of a borrowing closure is a block in the frame with the count -1 (`emit_borrowed_box`), which the runtime ignores. The body of every closure borrows its data captures from the environment, because a capture cannot be assigned. In an `async fn` the block is in the frame of the future.
- **Branches.** `BranchValue` joins the values of `if` and `match`. It stays borrowed when each path gives a borrowed value; otherwise each path owns its value.
- **The report shows these shares.** `scope_end` marks a value that the generator never hands over because it can hold a `drop` method (`type_is_transferable`). Element copies of `vec.get` and similar intrinsics are made in the body of the `std` function and are not in the report of the caller unless the caller keeps the element. A generic function is reported once, for a type parameter that is data.
- `for` loops are lowered to `if true { ... } else { () }`. `last_use` walks the dead branch without counting its reads (`Step::Unreached`); otherwise the hidden iterator would never have a last use.

Verification: `a_for_loop_that_only_reads_does_not_count` in `src/codegen/tests.rs`; the tests from `a_name_keeps_its_value_when_the_source_changes` on in `tests/memory_management_tests.rs`; the marks in `src/last_use.rs`. Example: `examples/core/borrowing_loops.aic`.

## `match`

- **Two lowerings (`src/codegen/generator_match.rs`).** `gen_match_cases` takes a `match` on a `Bool` or an enum whose patterns are flat (`match_needs_general_lowering`): it jumps on the value or the tag. `gen_match_general` tests the arms one after the other. Tuples with flat patterns have `gen_match_tuple`.
- **The code of an arm exists once.** Many variants can use one arm: `other => ..`, `_ => ..`, or `A(x) | B(x) => ..`. The body can contain another `match`, so a copy for each variant would multiply. The cases of an arm jump to the same label. When its guard is false, `push_case_jump` sends each case to its own next arm, with a second `switch` only when these differ.
- **Names.** An arm for one variant, and one that names the whole value, binds with `bind_pattern_value`. The alternatives of `A(x) | B(x)` store into one slot (`gen_pattern_test`), and `bind_tested_names` declares it.
- The code of a function with a large enum, struct or tuple still grows with the number of fields, because values are passed and moved as a whole: about 12 KB without `--release` for `match v { V0(t) => t, other => rest(other) }` with 70 variants that hold a `String`. Copies and releases are calls of one function for each type (`memory_glue`).

Verification: `an_arm_for_many_variants_is_generated_once` in `tests/check_build_parity_tests.rs`, `a_function_that_binds_a_large_enum_adds_little_code` in `tests/execution_tests.rs` and `variants_that_share_an_arm_keep_their_own_values` in `tests/memory_management_tests.rs`.

## `&&` and `||`

The right operand runs only when the left one does not decide the result ([Expressions](../reference/expressions.md)). Every pass treats it like a branch of an `if`:

- **Code generation.** `gen_logical` (`src/codegen/generator_control_flow.rs`) makes the branch and keeps the result in a stack slot. The right operand has a region of its own (`open_region`, `close_region`), so its temporaries end there. A `phi` would need the label of the block that ends the operand, and `current_label` is not kept up to date by every expression (an `await` for example). LLVM turns the slot into a `phi` in `--release`. The left operand is no operand hazard: only its `Bool` is left when the right one runs.
- **Ownership.** `src/ownership.rs` joins the states of both paths, `src/ownership/data.rs` does the same, and `src/last_use.rs` has a `Step::Choice`. A value with one owner that moves in the right operand gets a drop flag.
- **Checker.** The borrow check uses a copy of its state for the right operand. A right operand of type `!` is allowed.
- **Constants.** `eval_expr` in `src/const_eval.rs` ignores a division by zero, an overflow or a shift out of range in a right operand that does not run. Everything else in it is still an error.
- **Facts from `requires`.** The checks that a `requires` clause makes unnecessary are left out in the body only. The clause itself is generated without them, because its left side runs before its right side holds.
- **Tail calls.** When the function returns the value of the whole expression, a call in the right operand is a tail call: `ok(v[i]) && all(v, i + 1)`. `gen_logical` hands `FnCtx::tail_return_mode` on to the right operand only, and `src/ownership/data.rs` evaluates it with the need of the result, so that the parameters of such a function get the same modes as with `if`. `gen_return` sets the mode too, so `return a || f(x)` and `return if ...` are equal to the same tail expression.

Verification: `exec_logical_operators_run_the_right_side_only_when_it_decides`, `exec_the_right_side_of_a_logical_operator_can_leave_or_wait`, `exec_a_requires_clause_does_not_use_its_right_side_early` and `exec_tail_call_after_and_or_or_handles_one_million_steps` in `tests/execution_tests.rs`, `the_right_side_of_a_logical_operator_is_a_path_of_its_own` and `a_tail_call_after_and_or_or_releases_the_values_of_its_caller` in `tests/memory_management_tests.rs`. Example: `examples/core/short_circuit.aic`.

## `Box` and Recursive Types (MEM-T5)

User-facing rules: "`Box` and recursive types" in `docs/reference/types.md`, "`Box`" in `docs/reference/memory.md`, and the guide `docs/agent-recipes/memory-ownership.md`.

- **Representation.** `Box[T]` is the struct of `std/box.aic` with one hidden field, `BOX_CELL_FIELD`: the address of a counted block with the value. Its header has the routines of the type (`AicRtBoxOps`), as for a map value. A user type with the name `Box` in another module is an ordinary struct: use `box_contents` (type checker) and `is_box_type` (generator), not the name.
- **`*b`** is `ExprKind::FieldAccess` with the field `DEREF_FIELD` (`"*"`), and a step of the same name in an assignment. So every analysis that follows places sees the contents of a box as a part of it. Code that treats the callee `a.f` as a method call has to exclude this field.
- **Finite types.** `find_infinite_types` in the type checker looks at all declarations once: an edge through `Box`, `Vec`, a function type or a `dyn` type is no containment. The same pass refuses types that grow (`E1337`), because code generation makes one layout per type. A walk over a type needs a set of the types it is in, or has to stop at a `Box`, a `Vec` and a function type.
- **Routines call each other by name.** `memory_glue` and `box_ops_operand` enter the name into `memory_ops_globals` before they generate the body, so a recursive type refers to its own routine.
- **Pending releases (`aic_rt_releases` in `part01.c`).** The first `AIC_RT_RELEASE_DEPTH` levels release inside each other. A block below that is put on a list of the thread, and the outermost release drains it. A `Box` with one owner whose contents are not `ordered` ends in `aic_rt_box_end`, without the general way for shared values: nothing in it can panic or has to wait, so only the depth counts. `ordered` in the operations says that the type can run a `drop`; what one item adds is then reversed, so the order stays first field, first element. A value with a `drop` method behind pending work waits in a box of its own (`push_deferral`). `aic_rt_release_suspend` and `aic_rt_release_resume` stand around the call of a `drop` method, so what its body releases is gone before the body goes on. The method gets the address of the value and can take parts out; the caller releases the rest.
- **The way to another thread (`aic_rt_walks`).** The same with a list of values to walk through, and a table for blocks that the value holds more than once. See [Values Between Threads](#values-between-threads-trait-t8).
- **Patterns.** The type checker replaces the scrutinee type by the contents of the box (`box_pattern`), also for exhaustiveness. The generator loads the contents as a borrowed value whose owner is the box. A part that is kept leaves the cell when the box has one owner and ends there: `take_from_cells` in `src/codegen/generator_box.rs` leaves zeros behind for the release of the cell. A change goes through `own_cell`, which copies a shared cell first.
- **Changes in a box.** A change of any part of a box can give the box another cell, and the old cell ends with its last owner. So a name that looks into the old cell is lost, not only one for the changed part. `ast::copied_storage` is the part of a path whose storage a change can replace: the path up to its first box. `src/ownership/data.rs` and `src/last_use.rs` treat a change as a change of that storage.
- **JSON.** A box is written and read as its contents. See the JSON points of [Derive](#derive-trait-t6-482).
- **Tail calls.** A function with a large result returns it through a pointer when it takes part in a tail call (`src/codegen/generator_tail_call.rs`): LLVM has no `musttail` for a result in memory, and how many registers there are depends on the target.
- **`==` at any depth (`aic_rt_equals` in `part01.c`).** A type is *recursive* when it contains itself without an `impl Eq` on the way (`contains_recursive_type` in `generator_traits.rs`). For a `Box`, `Vec` or `Deque` with such a type the comparison function calls `aic_rt_eq_step`. It runs `@<name>.run` at once in the first `AIC_RT_RELEASE_DEPTH` levels. A comparison below that is put on a list, counts as equal for now, and runs from the outermost call. The list copies the two values and no counts, because the operands of the outermost comparison stay alive. Every `==` of the program goes through `push_whole_eq`, which starts a list of its own (`aic_rt_eq_suspend`), because it can be in an `impl Eq` that another comparison calls. A comparison of temporaries that end before the outermost one has to use it too.
- **Objects without the runtime.** The weak `aic_rt_box_release` in `LIBRARY_MEMORY_FALLBACKS` has its own loop with the same order, and `aic_rt_eq_step` one for comparisons.

Verification: the tests from `a_box_owns_one_value` on in `tests/memory_management_tests.rs`, the cases with `Box` in `tests/ownership_tests.rs` and `tests/check_build_parity_tests.rs`. Examples: `examples/core/box_list.aic`, `box_tree.aic`, `box_expression_ast.aic`.

## References (#472)

User-facing rules: "References" in `docs/reference/memory.md`. The rules come from [ADR 0002](../adr/0002-ownership-memory-model.md).

- **Representation.** `Ref[T]` and `RefMut[T]` are `LType::Ref`, a `T*`. `*r` is `ExprKind::FieldAccess` with the field `REFERENCE_FIELD` (`"*&"`), which is always the first step of a place; `DEREF_FIELD` (`"*"`) is the step into a box. `ast::is_dereference` covers both. The parser writes `*` for both, and the type checker knows which one it is.
- **Looking through a reference.** `check_through_reference` (`src/typecheck/references.rs`) records an expression that is used through a reference (`r.x`, `r[0]`, `r.len()`, `match r`, `for x in r`), and the driver writes the dereference into the IR (`apply_dereferences`, `apply_reference_assignments`). So every later pass sees explicit dereferences only. Use this function where a new expression form should look through a reference.
- **Ways out (`E1332`).** The type checker refuses a type with a reference inside it, in each place where a type is written or inferred. The ownership passes find what no type shows: `check_kept_closures` (`src/ownership/data.rs`) a closure with a reference that something keeps, and `Access::Await` in `src/ownership/loans.rs` a reference that is used after an `await`.
- **Which places can change (`src/typecheck/mutability.rs`).** Whether a binding can be assigned, lent with `&mut` or used as a `&mut self` receiver (`E1266`, `E1267`), `E1335` for a part of a struct with an `invariant`, and `E2102` for the length of a `Vec` (`refuse_length_borrow`). Each name in scope has an `Origin` (a `let`, a parameter, or a pattern), which selects the help text; the names of an arm and of a closure go into a copy of the bindings, so they hide outer names. `check_contract_changes` runs the same pass over each contract clause with `Origin::OutsideContract` for the names around it: every change of them, and every use of a `RefMut` other than reading its value, is `E2002`. It knows nothing about borrows.
- **Conflicts (`src/ownership/loans.rs`).** The only borrow check. A reference has loans: the places that it can refer to. An access that does not go together with a loan marks the reference as broken, and the error comes at its next use (`E1263`, `E1264`, `E1265`, `E1278`, `E1334`). So a borrow ends at the last use, on every path, without a pass of its own. A new kind of access needs a variant of `Access`.
- **Arguments.** `hold_loans` and `use_held` treat the references of a call as used when the call starts. `&mut place` as an argument only reserves the place, so later arguments can read it. `refuse_overlap` reports a value that stays in a place that the call can change (`E1333`): the callee borrows it without a count.
- **Data analysis and last uses.** A reference stands for its places in `src/ownership/data.rs` and `src/last_use.rs`, as a borrowed name does. The use of a `RefMut` is a change of these places, also in a closure that captured it, so no name borrows from them over that use. The borrow check knows more: `eval_closure` looks at the body first, `access` collects the captured references through which the body changes something (`changes_behind`), and `capture_reference` lends the place of the others as for a `Ref`. Nothing behind a reference is taken (`ShareReason::Caller`), except in a statement that fills the place again, see the next two points.
- **`*m = change(*m)` (`src/ownership.rs`).** `eval_assign` puts the assigned place on the list `refilled` while it evaluates the new value. `is_refilled` lets a value with one owner move out of that place, or out of a part of it, and `move_place` records the move in `moves` as for a local. `check_refilled` reports a `return`, `?`, `break` or `continue` that leaves the statement while the place is empty (`E1327`), and `check_new_target` a reference that gets another place in that time. `eval_reference` refuses to pass the reference on in that time. In generated code, `reference_slots` tells `moved_parts` that a recorded move out of a borrowed slot is one of these, so the slot gets zero, which a panic can release.
- **`v[i] = change(v[i])` and `*r = change(*r)` for data (`src/ownership/data/refill.rs`).** `eval_assign` describes the assigned place in `refilling`, and `eval` marks the values that name the same place. `find_refilled` walks the steps of the assigned value backwards and accepts a kept value when nothing needs the place between there and the end of the statement. All elements of one vector count as one place there, so a read of another element refuses it. Accepted reads are in `Borrows::refilled`, by node. In generated code, `gen_refilled` (`src/codegen/generator_refill.rs`) reads the value where it is, and `own_value_at` calls `take_refilled`, which leaves zero there. A `drop` method and the code after `clear_panic` can read that zero after a panic, so `push_emptied` keeps the parts of a type with a condition: checks are left out because of the condition. **Use it for each new way to empty a place that belongs to other code.** It compares the indexes with those of the assigned place first, so an error in the analysis of an index costs a copy and gives no wrong value. The last uses in `src/last_use.rs` do not know these places. A type parameter counts as data here, so `refilled_place` looks at the concrete type: a value with one owner goes the way of the point above.
- **Texts that grow (`src/codegen/generator_text.rs`).** `+` borrows both operands for the ownership passes: no report, no mode of a parameter and no `#[no_share]` check knows more about it. The left operand can still give its storage to the result. `gen_text_add` asks `take_if_last` after both operands have their values, so a `?` in the right one leaves the variable as it is. A temporary, the last use of a local or a field, and a refilled place (the point above) are taken, and `aic_rt_string_append` writes into them; every other left operand goes through `aic_rt_string_concat`. The data analysis marks the left operand with `Operand::Grow`, and only the search for refilled places looks at it: a `Keep` with `grows` is no second owner. `t += x` changes the slot of the place (`PlaceChange::Append` in `generator_place.rs`), and an f-string whose template begins with `{0}` goes through `gen_template_append`. In the runtime, `aic_rt_string_room` decides: a block with one owner in one thread keeps its bytes when they fit, and otherwise gets room for twice as many. A literal and a shared block get storage of the exact size, and so does the first `+` of `t + a + b`, because the second one follows at once. Only here is `cap` larger than `len`; the block has `cap + 1` bytes and a zero byte after the text. The new storage exists before the old one goes, so `t + t` is right and out of memory leaves nothing half done.
- **Generated code (`src/codegen/generator_reference.rs`).** `gen_borrow` returns the address of a place. For `&mut` it goes through `place_address`, which makes the storage around the place unique with the test that every other change uses. The value behind a reference is a `Local` with `indirect` set: its slot holds the address. `belong_to_caller` keeps such a slot out of every take and release.
- **Late addresses.** `&mut (*b).x` as an argument can move the contents of the box into a cell of their own. A later argument may still copy `b`, so `gen_argument` only names the register, and `finish_borrows` computes the address when all arguments are there. `&(*b).x` is late too: the `&mut` of another argument can copy the box, so `finish_borrows` starts with the places that the call can change. Every loop that generates the arguments of a call has to use both.
- **Changes in a box.** A `&mut` to a part of a box is a change of all that the box holds (`ast::copied_storage`, see [`Box`](#box-and-recursive-types-mem-t5)), also for `src/ownership/loans.rs`. A `RefMut` keeps its address, because the cell has had one owner since the borrow (`Loan::is_operand` and `Broken::in_storage` in `loans.rs`).
- **Elements of a `Vec`.** The type checker turns `v[i]` into a call of `vec.get`; `ir::element_read` and `ir::place_of_read` get the place back. The driver keeps the index expression where the program needs the place: under `&` and `&mut`, and as the receiver of a `&mut self` method (`element_places` in `src/driver.rs`). `ir::element_access`, `ir::place_indexes` and `ir::vector_around` read this form. In `src/ownership.rs` an element is the step `ast::ELEMENT_STEP`, which stands for every element; `src/ownership/data.rs` and `src/last_use.rs` use the place of the whole vector. `copied_storage` gives the vector for a path that goes on to an element. In generated code, `gen_place_indexes` evaluates the indexes from left to right, and `place_address` computes the address: for a change through `aic_rt_vec_element_mut`, which makes the vector unique. An argument has a late address, as one in a box has, but its indexes are checked at once. A receiver is checked again at the call, because an argument can shrink the vector (`v[1].change({ v = []; 0 })`). `finish_receiver` tells the panic code about the arguments that the method takes over by then. A mistake here gives a wrong value and no memory error, in every build mode, so the random programs compare the other owner of a vector before and after the change (`change_element` in `scripts/ci/memory_programs.py`).
- **Order in the driver.** `apply_expr_rewrites` runs before `apply_reference_assignments` and `apply_dereferences`. A rewrite (`[a, b]`, `v[i]`, a method of `std`) brings a copy of the code inside of it.
- **Tail calls.** `reference_outlives_frame` refuses `musttail` when an argument refers to the frame of the caller.
- **`--count-every-copy`.** The reference build uses the last uses only for values with a channel or a lock. It uses `LastUses::mutable_references` for every value: they decide about correctness, not about speed.

Verification: `tests/reference_tests.rs` (each way out, borrows on every path, overlapping arguments; and programs that run under `--check-leaks`), the cases with references in `tests/ownership_tests.rs`, `tests/unit_tests.rs`, `src/last_use.rs` and `src/typecheck.rs`. Examples: `examples/core/references.aic`, `examples/core/references_invalid.aic`.

## Modes in the Tools (MEM-T11)

User-facing rules: "How to see the mode of a parameter" and "`#[no_share]`" in `docs/reference/memory.md`, and the guide `docs/agent-recipes/memory-ownership.md`.

- **Modes (`src/ownership/modes.rs`).** `parameter_modes` combines the two analyses. For a parameter that can hold a unique value the mode comes from the summaries of the handle pass, the ones that decide about `E1277`. For data it comes from `analyze_data`, so it describes the body, not what generated code does (`calls.rs`). A trait method has the join of its implementations in the program, and none without an implementation. It must only run on a program without errors: `FrontendOutput::parameter_modes` returns `None` otherwise.
- **Index (`src/parameter_modes.rs`).** The tools find functions by syntax. `ModeIndex` connects such a function with its modes by file, start position and name, and compiles files that the entry file does not reach, at most `MAX_PROGRAMS`. `aic context`, `aic query`, `aic symbols` and the hover text ask only for the functions they show.
- **Baseline (`src/std_policy.rs`).** `ApiMode` is ordered by what a caller loses; `mode_changes` compares two snapshots of schema version 2. Only parameters that can hold a unique value are recorded, because a change of the others breaks no caller.
- **`#[no_share]` (`src/ownership/no_share.rs`).** `check_no_share` runs in the front end after `ownership::check`, only when a function has the attribute and the program has no error. It turns each share of `analyze_data` in these functions into an `E1372`. The parser reports the attribute in a wrong place (`E1373`).
- **Calls of `drop` (`src/typecheck.rs`).** `refuse_direct_drop` reports `E1374` where the type checker knows the target: a resolved method or path call, a function value, a method of a type parameter with a `Drop` bound, and a method of a `dyn` value. The calls that generated code makes are not in the IR, so they are never reported. The check returns before effects are checked, so no other error asks for `effects { io }`.
- **Types that can have a `drop` method (`src/typecheck.rs`).** `check_drop_target` reports `E1375`. `handle_can_have_drop` in `src/ownership.rs` names the handles that can have one.
- **List literals in `E1277`, `E1372` and the share report.** The type checker turns `[a, b]` into calls of `vec.vec_of` and `vec.push`. `is_list_literal` in `src/ownership.rs` recognises them by their spans, and `MovedHow::List` and `Keeper::List` say "the list" in place of these names.
- **Names of a value with one owner.** `lose_names` in `src/ownership.rs` ends the names and views that refer to a place which can have another value now. Every change has to call it: an assignment (`eval_assign`, also into an element), a `&mut self` receiver (`eval_operands`) and a `RefMut` that a call gets (`use_held`). A closure is held like an argument, so its captured references count as used when the call runs.
- **Place in the called function.** While `solve_summaries` works out that a function takes a parameter, it records the first place that keeps it (`KeptAt`). A place that is a call names the function called next. The first place is never replaced, so a chain of places has no cycle, also not for functions that call each other. `notes_of_taker` adds the first and the last place of the chain to the `E1277`. Spans keep the file of their function, so tools must use the first span of a diagnostic for its position and file.

Verification: `a_lost_value_shows_where_the_called_function_keeps_it`, `no_share_refuses_every_second_owner`, `only_the_owner_runs_drop` and `drop_is_only_for_types_that_run_it` in `tests/ownership_tests.rs`; `tools_show_which_parameters_a_function_takes`, `a_lost_value_names_the_file_of_the_called_function_in_text_and_json` and `std_compat_reports_a_parameter_that_is_taken_now` in `tests/e7_cli_tests.rs`; `lsp_hover_shows_which_parameters_a_function_takes` in `tests/lsp_smoke_tests.rs`. Examples: `examples/core/no_share.aic`, `examples/core/no_share_invalid.aic`, `examples/core/moved_by_call_invalid.aic`, `examples/core/explicit_drop_invalid.aic`.

## Values out of a Vec, and Room Given Back (MEM-T17)

User-facing rules: "Taking values out of a `Vec`" and the notes on buffers in "Value semantics of collections" in `docs/reference/memory.md`.

- **Taking.** `gen_vec_take_call` (`src/codegen/generator_collections.rs`) serves both intrinsics. The runtime copies the element's bytes out and zeroes the slot, which then holds nothing. When another value shares the buffer, the element gets a reference of its own. `aic_rt_vec_swap_remove` handles the last element and an index out of range through `aic_rt_vec_take_at`.
- **Giving room back (`src/codegen/runtime/part01.c`).** Every removal ends in `aic_rt_vec_store_removed`. Skipped slots before the first element count as part of the buffer. Only the sole owner moves its elements: with a second owner, the buffer would stay anyway, and each removal from the same old value would copy again. The new buffer has twice the length, which is as far from growth as from the next move. A removal ignores a failed allocation and keeps the old buffer.
- **Growing (#595).** `aic_rt_vec_move_to` is the one place where a sole owner gets a larger buffer, and `aic_rt_vec_try_reserve` the one that can fail. Both ask `aic_rt_vec_can_resize` and then call `aic_rt_vec_try_resize`, which uses `realloc`. The whole word `committed` has to be equal to the length. This leaves out skipped elements, removed elements behind the value, and the mark `GIVEN`: the list `aic_rt_vec_changes` has the address of such a buffer. The mark `HELD` would do no harm. The question for the only owner comes first, and an answer of an earlier call is not enough.
- **Addresses in a buffer that grows.** Nothing else may have one: a slice or a copy has a reference to the buffer, and `E1264` refuses a change of a vector while a `Ref` or a `RefMut` to an element is used later. `push` and `insert` get the address of the new element from generated code, which always copies it to the stack first. In a `--check-leaks` build each such growth moves the buffer, whatever its size, so a wrong address is found there.
- **Loops and borrowed names.** A `for` loop or a name that reads the buffer without a reference of its own (`LoopMode::Borrow`, `ElementRead`) exists only when the code does not change the vector meanwhile. When it does, the loop or the name holds a reference, so the vector is not the sole owner and nothing moves.
- **Loop steps.** `vec_next` in `std/iterator.aic` calls the intrinsic with the literal index 0. For elements that are not counted, `take_first_uncounted` steps without a call and gives no room back, because the vector ends with the loop.
- **Help of `E1327`.** `report_kept` in `src/ownership.rs` names the two functions when the owner of the value is a `Vec`.

Verification: the tests from `a_value_leaves_a_vector_and_ends_once` on in `tests/memory_management_tests.rs`, for growth `a_growing_vector_leaves_its_old_buffer_to_others` and `a_large_growing_vector_does_not_need_a_second_buffer`; `the_help_for_an_element_names_the_functions_that_take_it` in `tests/ownership_tests.rs`. Example: `examples/core/take_from_vec.aic`.

## Running Out of Memory and Stack (MEM-T15)

User-facing rules: "Running out of memory" and "Running out of stack" in `docs/reference/memory.md`.

- **The rule is in the allocator (`src/codegen/runtime/part01.c`).** `malloc`, `calloc` and `realloc` (the macros for counted blocks) and `aic_rt_sys_*` (the lists and tables of the runtime) never return `NULL`: `aic_rt_out_of_memory` writes a message and calls `_Exit(71)`. So do not test their results. The same function takes a size that cannot exist, as a count and a size.
- **Not a panic.** `aic_rt_stop` needs no memory, waits for no lock and runs no `drop` method. Do not send it through `aic_rt_panic`: a panic that a program can catch must not catch this.
- **`try` functions.** Only `aic_rt_try_malloc` and `aic_rt_sys_try_*` return `NULL`. Use them when the program gets the error, as in `aic_rt_vec_try_reserve`. The lowering returns its status and the vector as a tuple (`gen_vec_reserve_call`), and `vec.try_reserve` in `std/vec.aic` makes the `Result`.
- **Input.** A limit on input is still an error of the function that reads it. Test the size before the allocation.
- **Stack overflow.** `aic_rt_stack_overflow_watch` runs first in `main` (from `aic_rt_stack_ensure_min`) and installs a handler for `SIGSEGV` and `SIGBUS` on a stack of its own. `aic_rt_on_fault` takes the signal for an overflow when the address of the fault is near the stack pointer. All other faults end the process as before.
- **Threads.** Start a thread that runs code of the program with `aic_rt_task_thread_create`. It gives the thread 8 MiB, a guard of 1 MiB and the stack for the handler. The default of macOS is 512 KiB. Threads that only run code of the runtime can use `pthread_create`.
- **Test switch.** In a `--check-leaks` build, `AIC_TEST_FAIL_ALLOCATION=n` makes the n-th allocation fail and prints a line that says so. An allocation that goes around the functions above is not counted, so do not call the C library directly.

- **What has to happen before the end.** `aic_rt_before_stop` is a pointer to a function, so that a program without open files does not contain the code for them. It has to be `volatile`: `clang -O2` makes a direct call out of a pointer that gets only one value. It is for the buffers of files, and it obeys the rules of a signal handler.

Verification: `tests/out_of_memory_tests.rs`. It lets each allocation of two programs and seven examples fail in turn. Example: `examples/core/try_reserve.aic`.

## Writes to a File (SPEED-T8, #617)

User-facing rules: "When a write reaches the file" in `docs/io-filesystem.md`.

- **The buffer** is in the slot of the handle (`AicFsFileSlot` in `src/codegen/runtime/part01.c`), and not in the `FILE`. The C library cuts texts to fill its buffer, and macOS and Linux keep different things after an error. The lock of the `FILE` protects the buffer.
- **`aic_rt_fs_file_put`** (`part02.c`) takes a text over, and `aic_rt_fs_file_send` gives the buffer to the system. `sent` counts what the system has, so a second try writes nothing twice.
- **`aic_rt_fs_choose_way`** decides at the first write: only a regular file has a buffer.
- **The end of the program.** `aic_rt_fs_send_all` runs from `atexit`, and sets `aic_rt_fs_is_ending`, after which no text waits. It takes no lock of a pipe, because another thread could hold it for ever. `aic_rt_fs_send_before_stop` is for `aic_rt_stop`.
- **A new function that moves the position, or that reads and writes one handle,** has to call `aic_rt_fs_file_send` first.

Verification: `tests/file_buffer_tests.rs` (each end of a program, late errors, a pipe, two handles). Example: `examples/io/file_flush.aic` (prints 42).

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

## Type Aliases in the IR (TRAIT-T5, #481)

- **Why.** The passes after the IR builder find a type by its name, without its module. An alias `A` of the program therefore changed the meaning of a type parameter `A` in `std` (`E1212` in `std/concurrent.aic`) and of a struct with that name in another module.
- **Where (`src/alias_scope.rs`).** `ir_builder::build_loaded` knows the module and the type parameters of each item. `AliasScope::expand` replaces an alias by its target when the name is also a type parameter or a declared type anywhere in the program. Other aliases keep their name, so messages and generated documentation can show it. A replaced alias stays in the IR under a hidden name, so the checker still checks its target.
- **Trait impls.** In an `impl` of a trait every alias is replaced, because a method is stored under the name of its type. Two impls for one type, one through an alias, are `E1105`.
- **What stays.** A cyclic alias (`E1318`) and a use with the wrong number of arguments (`E1250`) keep the name, so the checker reports them. `ir_builder::build` never replaces an alias; the formatter and the source tools use it.

Verification: `an_impl_for_an_alias_is_one_for_its_type` and `an_alias_keeps_its_meaning_out_of_other_modules` in `tests/check_build_parity_tests.rs`; `drop_is_only_for_types_that_run_it` in `tests/ownership_tests.rs`; `a_drop_method_of_an_alias_runs_for_the_type` in `tests/handle_cleanup_tests.rs`.

## Trait Objects Inside New Containers (TRAIT-T5, #481)

- **Checker (`src/typecheck.rs`).** `dyn_bindings_from_result` binds the type parameters that the expected type of a call makes a trait object before the arguments are checked. Otherwise the first argument would bind them (`[Dog { .. }, Cat { .. }]` was `E1214`). `becomes_trait_object` does the same for `Some`, `Ok`, `Err` and tuple elements. `type_argument_compatible` accepts a trait object only for the same trait object: a `Vec[Dog]` for a `Vec[dyn Speak]` passed the check and was `E5007` in code generation.
- **Code generation.** `dyn_params_of_generic_call` finds the parameters whose type the expected result decides, so the arguments are converted before the instance is chosen. `gen_vec_of_call` and `gen_vec_push_call` do this for the list intrinsics, `trait_object_field_value` for struct fields and tuple elements. `uses_dyn` skips the work in programs without trait objects.

Verification: `values_become_trait_objects_inside_new_containers` in `tests/check_build_parity_tests.rs`; `examples/core/dyn_trait_objects.aic`.

## Debug Builds on Apple arm64 (TRAIT-T5, #481)

clang gets `-fno-global-isel` at `-O0` (`CompileOptions::optimization_flags` in `src/codegen/mod.rs`). Without it, clang selects instructions with GlobalISel and falls back to another selector for a function that GlobalISel cannot handle, such as one with an `Int128` product. The two pass a `Bool` in a struct on the stack in different sizes, so a call between them gave the callee wrong values. The flag costs about 0.14 s for each debug build. `--release` builds were never affected.

A store of a whole argument is split into its fields when the argument is an aggregate with a field of less than 4 bytes (`src/codegen/generator_arguments.rs`, a pass over the finished functions). LLVM can use the place of an argument on the stack as the slot of the function, without a copy. It compares only the size of the slot with that of the first field on the stack. On Apple arm64 at `-O0`, `{ i1, i1, i1, i1 }` and the place of one `i1` have 4 bytes both, but the fields are 4 bytes apart there. So the function read `true false false false` for four times `true`. Results have no such problem. The test is `exec_small_fields_of_an_argument_on_the_stack_keep_their_values`.

Verification: `exec_bool_fields_on_the_stack_keep_their_place` in `tests/execution_tests.rs`.

## Core Traits (TRAIT-T5, #481)

User-facing rules and their reasons: `docs/reference/core-traits.md`.

- **Rules (`src/core_traits.rs`).** `built_in` says which types of the language and of `std` have a trait and which parts must have it too. The checker and the code generator use the same table. There is no `impl` for these types in `std`, because the operators must work without an import. A trait is a core trait only when `std.traits` declares it.
- **Checker (`src/typecheck/core_traits.rs`).** `core_trait_failure` returns why a type lacks a trait, with the first part that has none. The operators (`check_core_operands`), interpolation (`show_as_text`), method calls (`check_core_method_call`) and bounds (`core_bound_failure`) all ask it. A method call or interpolation whose function depends on the type becomes a builtin (`$cmp`, `$hash`, `$display`, `$debug`, `$clone`) through `expr_rewrites`. Names with `$` only read their arguments, so the ownership analysis sees a borrow.
- **Generic functions.** `==` on a type parameter needs no bound. `use_core_trait` records the parameter in `core_params`, and `check_generic_core_bindings` checks every call with its type, through other generic functions too (`E1291` at the call, unless a bound of the function asks for `Eq`: `traits_asked_at` in `src/typecheck/projections.rs` knows the bounds of type parameters and of associated types, and their check reports `E1258`). `EQ_INTRINSICS` does the same for `vec.contains` and `vec.index_of`.
- **Impls.** `check_core_impl_target` reports `E1356`. `Analysis::check_core_impls` in `src/ownership.rs` reports `E1357` for a method that takes a value with one owner.
- **Code generation (`src/codegen/generator_traits.rs`).** Numbers, `Bool`, `Char` and strings are compared inline. Every other type gets one internal function for each trait (`core_fn`: `aic_eq_N`, `aic_cmp_N`, ...), made at the first use and kept in `core_fns`. Its name is stored before its body is made, so a type that contains itself calls its own function. A program that compares nothing gets none of them. The functions borrow: a method of the program that takes data gets a reference of its own first (`push_core_method`).
- **Hash.** `push_hash_mix` mixes 64-bit words with fixed constants. Integers are widened first, so the result does not depend on the platform. Lists add their length, enums their variant.
- **Text.** `debug` writes into one buffer of the runtime (`aic_rt_text_*` in `src/codegen/runtime/part03.c`), so the time grows with the length of the text.
- **Vector search.** `vec.contains` and `vec.index_of` call a function for each element type (`vec_index_fn`) that compares with `Eq`.
- **`const`.** `src/const_eval.rs` evaluates the operators on literals, with `false < true`.

Verification: `tests/core_traits_tests.rs`; `equality_needs_eq_in_every_part` and `generic_equality_is_checked_per_instantiation` in `src/typecheck.rs`; `core_functions_exist_only_when_used` in `src/codegen/tests.rs`. Examples: `examples/core/core_traits.aic` and `examples/core/core_traits_invalid.aic`.

## Derive (TRAIT-T6, #482)

User-facing rules: `docs/reference/core-traits.md#derive` and `docs/reference/json.md`.

- **No hidden `impl`.** A derive makes no code of its own. A derived type has the trait by its parts, by the rule that tuples, `Option` and `==` on a struct already use. So `core_gap` (checker) and `has_trait` (code generator) each ask `Derives::has`, and nothing else in the compiler has to know the attribute: ownership, `total`, leak checks and the seeded hash of maps work as for a tuple.
- **`src/derive.rs`** reads the attribute. `Derives::of(&ir::Program)` collects the derived types once for the checker, and `CoreImpls` carries the result to the code generator. The payload `Move { x: Int }` of a derived enum is a hidden struct `Enum__Move`, which counts as derived too. The loader has given types with equal names unique ones before, so the name is enough as a key. Programs without a derive do no work here.
- **Parser.** `validate_derives` reports `E1358`. It knows only names, so a trait of the program with the name `Ord` does not change what `#[derive(Ord)]` means.
- **Checker (`src/typecheck/derives.rs`).** `check_struct_derives` and `check_enum_derives` run once for each declaration without another error, in this order: `E1351` (an `impl` of the trait for any instance of the type), `E1360` (`derive_refusal`), `E1359` with all parts that have no trait. `part_gap` sets `trusts_derives`: a part whose type has a derive with an error of its own counts as good, so one wrong field gives one error, and a type parameter counts as good. The use of the type is checked by `core_gap` with its type arguments.
- **Text (`src/codegen/generator_derives.rs`).** `push_debug_struct` and `push_debug_enum` write the names of the source (`type_names::written`), not the unique ones. `Line(A, B)` and `One(T)` with a tuple for `T` have the same layout; only the declaration (`visible_enum_template`) says whether to write `Line(1, 2)` or `One((1, 2))`. The derived `Display` of an enum is a function of its own (`text_fn` with `CoreTrait::Display`), and that of a struct shows its only field.
- **JSON.** `Serialize` and `Deserialize` are core traits of the module `std.json` (`CoreTrait::is_json`, `CoreTrait::module`). `Deserialize` has no receiver: `T::from_json(v)` becomes a call of `aic_json_from_value::[T](v)` (`CoreTrait::maker`, `rewrite_maker_call`), and `member_by_rule` (`src/typecheck/associated.rs`) finds a function of a core trait that a type has without an `impl`.
- **Two questions, one rule.** `core_gap` answers both. The traits ask whether each part has the trait. `encode`, `decode_with` and `schema` set `CoreNeeds::by_form`, so a struct or enum counts by its parts without a derive (`src/typecheck/json_types.rs`, `E1319`). `json_refusal` has the reasons that both share: keys of a map, `Set` and `Deque`, handles, functions, and an `impl` of only one of the two traits.
- **Private parts.** `hidden_from_json` refuses a type by its parts when the module of the call does not see the type or one of its fields (`E1319`). `GenericCallSite::module` is the module that decides the type. A derive or an `impl` is the consent of the module of the type. Types of `std` have no private fields for the checker (`resolver::effective_visibility`).
- **Code (`src/codegen/generator_json_write.rs`, `generator_json_read.rs`, `generator_json_schema.rs`).** One function per type writes into one text buffer, or reads the next value of a text into a slot. The functions return a code in the order of `JsonError`, and `HAS_ERROR` (8) means that the slot `%error` has the value. Each function has one exit, `finish:`, which releases what it owns, so everything that `cleanup` reads must be set before the first step that can fail. The slot starts as zeros and is a value at each moment. `arm_drop_flags_fn` sets the drop flags after the last step, so `drop` never runs for a value that the program did not get. A new variant of `JsonError` needs a code in `src/codegen/runtime/part05.c`.
- **Two ways to read (#571, `src/codegen/runtime/json_read.c`).** `@aic_json_decode_N` first reads a text that nobody has checked, in one pass: the functions of the runtime check the text while they read, and give the fields in the order of the text. For each text that is wrong, and for some rare right ones, they return `AIC_RT_JSON_READ_AGAIN` (9). Nobody knows the reason then: the value is released, `aic_rt_json_document` checks the whole text, and the same generated functions read it again, now with the fields in the order of the type. So the first way never makes an error that a program sees, and it must never take a text that the second one refuses. A type with code of the program in it (`reads_with_program_code`: an `impl Deserialize`, an invariant) only has the second way. Without that, the code would run for values of a text that is no JSON, and twice. A new kind of value needs both ways in its function of the runtime, and a place in `one_pass_finds_the_same_values_and_errors` in `tests/json_types_tests.rs`.
- **Path of an error (#570, `src/codegen/generator_json_path.rs`).** Nothing makes a path while there is no error. `push_json_part` wraps the code for one field, item or entry: a jump to `finish` in it goes first to a block of its own, which calls `@aic_json_error_in`. This function makes a value from the code, if it is not one yet, and puts the name of the part in front of the path (`aic_rt_json_path` in `src/codegen/runtime/json_path.c`). So the innermost function names its part first. `aic_rt_json_path` decides how a name is written and cut. Code for a new kind of part needs the wrapper, or its errors lose a step of the path. The path is the first `String` of each variant of `JsonError` that has a value.
- **Names of fields.** `src/field_names.rs` reads `#[name("..")]`, the parser checks it (`validate_field_name`, `check_written_names`), and `Generator::json_fields` gives the names in the order of the text. The attribute says nothing about JSON, so another written form has to use the same function.
- **Depth.** `aic_rt_json_enter` counts the functions of types that contain themselves and of types with an `impl`, which protects the stack. The exact limit is that of the validator of the text.

Verification: `tests/field_name_tests.rs` (names of fields, paths of errors), `tests/json_types_tests.rs` (the form of each type in both directions, depth, `drop`, panics), `tests/derive_tests.rs` (compares each derived trait with a hand-written one for all pairs of a list of values), `a_derive_is_a_list_of_known_traits_before_a_struct_or_enum` in `src/parser.rs`, `a_derived_hash_has_the_seed_of_the_maps` in `src/codegen/tests.rs`. Examples: `examples/core/derive.aic`, `examples/core/derive_invalid.aic`, `examples/data/json_derive.aic` and `examples/data/json_derive_invalid.aic`.

### `Arbitrary` and property tests

User-facing rules: `docs/std-api/testing.md#property-tests`.

- **The program makes the values.** A `Gen` hands out choices, which are numbers (`UInt64`), and records them. `Arbitrary` turns them into a value. `aic test` (`src/property_test_runner.rs`) knows no types: it only sends a seed or a list of choices (`AIC_PROP_SOURCE`, read by `gen_from_text`). The generated `main` calls `testing.Arbitrary::arbitrary::[T](&mut gen)` for each parameter.
- **`Arbitrary` is a core trait** of the module `std.testing` without a receiver. `T::arbitrary(gen)` becomes `aic_arbitrary_value::[T](gen)`, whose intrinsic the code generator fills in for each type (`src/codegen/generator_arbitrary.rs`). The functions `aic_arbitrary_*` of `std/testing.aic` make numbers, texts and lists; the generated ones only put structs, tuples, enums and boxes together. An `impl` of the program goes first (`core_impl`).
- **0 is the simplest choice.** Everything depends on this rule. After the end of a list, and after 2000 random choices, every choice is 0. So variant 0 has to end: `steps_to_make` sorts the variants by the number of enums that a value needs at least, and `can_be_made` (`src/typecheck/derives.rs`) refuses a type without such a value (`E1360`). In a value of a recursive type, `Gen.depth` makes lists shorter, and from depth 5 on only the variants with the fewest steps are left. `is_a_level` says which types count: the enums of the program and not their payloads, boxes and `Option`s.
- **Shrinking.** After a failure the program runs once more with `AIC_PROP_VALUES`. It prints its choices and the texts of the values (`property_choices`, `property_value`), and does not call the property. `aic_rt_test_report` writes them, because the test isolation drops all other output. `Shrinker` then deletes blocks of choices and does a binary search for each number. When that finds nothing more, it sets blocks to 0, for numbers that have to change together. `MAX_SHRINK_RUNS` (2000) limits the runs of the property; too low a limit gives a longer counterexample for some seeds. A list counts only when the generators work with it, and the choices that the program printed replace it, because a shorter list can lead to other parts.
- **The report.** The property runs once more with the shrunk choices, so that `failure` belongs to `shrunk`. `without_backtrace` removes the lines of `aic_rt_print_backtrace`, and `HarnessCase.assertion` comes from the whole standard error. When a value shows only its type, `PropertyBinary::debug_hint` checks the program again with a function that calls `debug()` on that type: the help of the error is the hint, so it names the part without `Debug`.
- **Parameters.** `check_property_params` (`src/typecheck/core_traits.rs`) reports a parameter without `Arbitrary` in each check (`E1258`), not only when `aic test` calls the generator. A parameter that has an error already gets no second one.
- **Edge values.** Only the random source prefers edges (`aic_gen_edge`, `aic_gen_is_rare`); a choice does not say that its number is one. The choice of a number is its distance from the simplest number, so the binary search of the shrinker goes from the largest `Int` to `100000`. A range with numbers on both sides of the simplest one has a choice for the side before it. With one choice for both, the search would try 2^62 as a simpler number than -3. `aic_arbitrary_wide` splits a distance of 128 bits into `shift`, `number` and `rest`: with the shift 0 the search goes on in the small numbers. The choices of `aic_arbitrary_float` above 2^53 are the largest and the smallest numbers.
- **A new generator in `std`** must ask `aic_gen_int_in`, `aic_gen_pick` or `aic_gen_one_more` for each decision. `aic_gen_pick` is for ways that are all the same, because `aic_gen_int_in` prefers the ends. A list asks "one more item?" before each item and not for its length first, so that deleting two choices next to each other deletes one item.
- **Contracts of `std`.** `Gen::int_in` and `Gen::pick` are the first functions of `std` with `requires`. `verify_static_with_context` leaves out the notes `E4003` and `E4005` for modules of `std`, which would come with each program that imports `std.testing`.

Verification: the unit tests in `src/property_test_runner.rs` (the shrinker without a program, properties with all kinds of types), `tests/arbitrary_tests.rs` (values, order, depth, `drop`, panics, errors). Examples: `examples/test/derived_generators.aic`, `examples/test/edge_values.aic` and `examples/test/derived_generators_invalid.aic`.

## Generic Maps (TRAIT-T7, #483)

User-facing rules: `docs/reference/maps-and-sets.md`.

- **One map in the runtime.** `src/codegen/runtime/part02.c`, "Maps", stores the entries of every `Map[K, V]` in one array with the layout of `MapEntry[K, V]`, in the order in which the keys came. A second array has the hashes; the hash 0 marks a removed entry. A map with more than 8 places has an index with open addressing. Read the comment there before you change the map.
- **Descriptor.** `map_type_operand` (`src/codegen/generator_map.rs`) makes one constant `AicRtMapType` for each map type: sizes, the `AicRtElemOps` of keys and values, and the functions `eq` and `cmp`. The runtime compares `Int`, `UInt64` and `String` keys itself (`key_kind`). `cmp` is null when the key has no `Ord`; the order of arrival is used then. `aic_rt_map_strings` in the runtime is the descriptor of `Map[String, String]`, because all programs share this type.
- **Hash.** The caller computes the hash with `push_map_hash` before the call, so an `impl Hash` never runs under the lock of the map. `eq` and `cmp` do. The hash is not the one of `hash()`: it has a random seed of the process (`aic_rt_map_seeds`, `HashUse::Map`), so that nobody can choose keys with the same hash. A `String` has SipHash-1-3 in `aic_rt_map_text_hash`, because a seed that is mixed into a finished hash does not separate texts that have the same one (`chosen_texts_cannot_make_a_map_slow`). The seed must not become visible: no order and no output may depend on a hash of a map. A function of the runtime that makes a map must call `aic_rt_map_new`, which sets the seeds.
- **Ownership.** `aic_rt_map_insert` takes the key and the value over (`known_summary` in `src/ownership/intrinsics.rs`), and `aic_rt_map_get` returns an owned value. Everything that leaves a map is released after the unlock, because the release of a closure can close another map. The runtime calls `hold` for a value that it stores, so a `Vec` of closures cannot become a part of itself (see "Vec value semantics" in `part01.c`).
- **Threads.** `aic_rt_map_expose` marks a map as `shared` before a second thread can get it, and gives the blocks of its entries shared counts (`hand_over` with `AIC_RT_SHARE`). An entry that comes later is marked on its way in. So values go in and out without a copy; a value from a shared map also owns its handles. The `hand_over` function of a map calls `aic_rt_map_expose` in both modes, and so does the code that reads the field `handle` (`is_map_handle` in `generator_memory.rs`). A map inside of an entry waits in `aic_rt_exposed_maps`, so no second lock is taken.
- **Recursive values.** `==` of keys and values goes through `push_whole_eq`, because the entries go away after the comparison.
- **Checker (`src/typecheck/map_elements.rs`).** `map_element_failure` returns `E1361` or `E1362`. `check_generic_map_bindings` starts at `aic_map_new_intrinsic` and checks the calls of all generic functions that lead to it.

Verification: `tests/generic_map_tests.rs`; `examples/io/maps_between_threads.aic` fails in the leak, address and thread gates when a map reaches a thread without `aic_rt_map_expose`. Examples: `examples/data/generic_map_keys.aic`, `examples/data/generic_map_keys_invalid.aic`.

## String Ergonomics (SYNTAX-T12, #463)

- Language surface: `String + String`, string ordering, raw (`r"..."`, `r#"..."#`) and multiline (`"""..."""`) literals, interpolation of numbers, `Bool` and `Char`; `std.string` gains `byte_count`, `char_count` and `compare` (`byte_len`/`concat` would clash with `std.bytes` names in modules that import both). Rules: `docs/reference/expressions.md`, `docs/reference/syntax.md`.
- Lexer: `lex_raw_string` (`raw_string_hashes`) and `lex_multiline_string` (`dedent_multiline`) produce ordinary `String` tokens.
- Checker: `check_binary` types `String + String` as `String` and accepts string ordering. An interpolation argument of a scalar type is wrapped in the `$display` builtin (`ast::DISPLAY_BUILTIN`, recorded in `expr_rewrites`).
- Codegen/runtime: `gen_string_concat` calls `aic_rt_string_concat` (explicit lengths, so embedded NUL bytes survive); ordering compares the result of `aic_rt_string_compare`; `gen_display` widens integers to `i128` for `aic_rt_string_i128_to_string` (signed or unsigned) and uses `aic_rt_string_float_to_string`, `aic_rt_string_bool_to_string` and `aic_rt_string_from_char` (UTF-8).
- Text of floats (#526): `aic_rt_float_text` in `src/codegen/runtime/part01.c` is the only place that writes one. It tries 15, 16 and 17 digits (6 to 9 for a `Float32`, and from 1 for numbers close to zero) until the text reads back. The generator widens a `Float32` to `double` and passes `is_single`. A `Float32` text also reads back through `parse_float(..)` and `.to_f32()`, which round twice. At a power of two the closest text can fail where the next one above is right. Verification: `exec_floats_have_the_shortest_text_that_reads_back`, `exec_the_text_of_each_finite_float_reads_back` and `exec_parse_float_takes_decimal_numbers`; `examples/data/float_text.aic`.
- Floats with a chosen number of digits (#532): `string.float_to_fixed` and `string.float_to_precision` share `gen_string_float_digits_call` and `aic_rt_float_with_digits` in `part03.c`. `printf` rounds, with at most 1074 decimals or 767 digits, and the runtime writes the point and the zeros, so the text does not depend on the locale and a large count needs no large buffer in the C library. A count that is too small and a text without memory end in `aic_rt_string_runtime_panic`. F-strings have no format specifiers: `format_specifier_help` in `src/parser.rs` writes the call for `{x:.3}`. Verification: `exec_floats_with_a_number_of_digits_agree_with_printf`, `exec_floats_have_a_chosen_number_of_digits`, `exec_a_wrong_number_of_digits_panics` and `a_format_specifier_names_the_function_to_call`; `examples/data/float_digits.aic`.
- User types: interpolation uses the core trait `Display`; see "Core Traits" below (TRAIT-T5, #481).
- Verification: `exec_string_concatenation_ordering_literals_and_interpolation`, `string_concatenation_ordering_and_interpolation_are_checked`, `unit_typecheck_orders_strings_and_rejects_mixed_comparisons`, `unit_template_literal_shows_scalars_and_rejects_other_values`, `lexes_raw_and_multiline_strings`, formatter test `raw_and_multiline_strings_round_trip`, golden `case37_strings.aic`, `examples/core/string_ergonomics.aic`.

## Tuple Structs and Unit Structs (SYNTAX-T16, #462)

- Language surface: `struct Meters(Int);`, `struct Origin;`, construction `Meters(5)` / `Origin`, `.0` access, patterns `Meters(x)` / `Origin`, `self.0` in invariants. Rules: `docs/reference/types.md`.
- AST/IR: `StructDef.shape: StructShape { Named, Tuple, Unit }` (omitted from JSON when `Named`); tuple fields are named `0`, `1`, ... (`parse_tuple_or_unit_struct`). `resolver::StructInfo.shape` carries it to the checker.
- Checker: `check_tuple_struct_ctor` checks `Meters(5)` as the struct literal `Meters { 0: 5 }` and records it in `expr_rewrites`; a unit struct name used as a value becomes `Origin {}`. `tuple_struct_pattern` turns `Meters(x)` / `Origin` patterns into struct patterns (`pattern_rewrites`), also for exhaustiveness, and takes apart the `Pair((a, b))` form the parser produces for multi-field patterns.
- Invariants: `ir::resolve_invariant_self` rewrites `self.f` to the field name; the checker applies it to a copy, the driver applies it to the IR before contract lowering. `ir::visit_expr_mut` is the expression-level walker it uses.
- Formatter: `struct_def` prints the tuple and unit forms.
- `let Meters(x) = m;`: see [Newtypes](#newtypes-and-tuple-structs-as-values-494).
- Verification: `exec_tuple_and_unit_structs`, `exec_tuple_struct_invariant_is_enforced`, `tuple_and_unit_structs_are_checked`, `parses_tuple_and_unit_structs`, formatter test `tuple_and_unit_structs_round_trip`, golden `case36_tuple_structs.aic`, `examples/core/tuple_structs.aic`.

## Newtypes and Tuple Structs as Values (#494)

- Language surface: `newtype UserId = Int;`, `newtype Id[T] = pub T;`, `let UserId(n) = id;`, `const HTTP: Port = Port(80);`. Rules: `docs/reference/types.md#newtypes`.
- Parser: `src/parser/newtypes.rs`. `newtype` is an identifier that `at_newtype_declaration` compares, only before another one at the start of an item. The declaration is a `StructDef` with the shape `StructShape::Newtype` and the field `0`. `StructShape::has_constructor` is true for it and for `Tuple`: use this question, and not a comparison with `Tuple`, for everything that both have.
- What differs from `struct UserId(Int);` is the text of the declaration (`struct_text`, formatter, docs, symbols) and the JSON form. `newtype_contents` in `src/codegen/generator_json_write.rs` gives the type in it, and the read and schema generators use it too. `push_json_invariant` keeps a value with a false invariant out.
- Compile-time values: `src/typecheck/struct_values.rs`. The checker notes each constructor call in a constant, a field default and an invariant (`record_constructor`), and each invariant (`record_invariant`). After all items are checked, the evaluator asks `Checker::look_up_constant` for the call; `evaluate_constructor` fits the fields to their types and computes the invariant with the fields as names (`0`, `1`). The value goes into `constant_values`, and the backend builds a new struct from it at each use (`struct_from_const`) without a check of the invariant. A call in an invariant can need the same invariant again: `MAX_DEPTH` ends this with an error.
- `constants_in` also follows the invariants, so a cycle through one is `E1316` or `E1347`.
- The solver does not look at the functions of constants, because the checker has computed them.
- Errors: `Checker::newtype_help` adds the way from a value to a newtype or back to each type mismatch, and `with_numbers_in` to an operator with a newtype. A newtype whose value is private in the module that is checked gets no such help.
- Verification: `tests/newtype_tests.rs`, parser tests `a_let_with_a_tuple_struct_is_a_match_with_one_arm` and `newtype_is_a_name_except_before_a_name`, formatter test `newtypes_and_their_patterns_round_trip`, rename test `a_rename_covers_newtypes_and_their_patterns`, `examples/verify/newtypes.aic` and `newtypes_invalid.aic`.

## Refinement Types (#494)

- Language surface: `type Port = Int where 1 <= self && self <= 65535;`, `newtype Percent = Int where ..;`, `Port(n)`, `Port::try_new(n)`. Rules: `docs/reference/types.md#refinement-types`.
- Form in the compiler: a `StructDef` with the shape `StructShape::Refined`, one public field `0` and the condition as its `invariant`. `parse_type_item` in `src/parser/newtypes.rs` makes it when a `where` follows, and without one it makes the function `__aic_type_alias__Name` as before. `ir::resolve_invariant_self` turns `self` into the name of the field. So the constructor, its check at run time (`__aic_invariant_ctor_Port`), JSON and constants are those of newtypes.
- Reading the value: `src/typecheck/refinements.rs`. The checker notes in `Refinements::reads` each expression whose `Port` becomes an `Int`: at a place with an expected type (`widened_type`), as an operand (`operand_type`), as the scrutinee of a `match`, and at the end of a branch (`widen_paths`). `apply_refinement_reads` in `src/driver.rs` then writes the access `port.0` there, before all other passes. **A new place that takes a value of a certain type has to call one of these functions**, or the check rejects a `Port` there. `ir::value_read_as_base` recognizes the access by its span, for texts: a message says `port`, not `port.0`.
- `types_compatible("Int", "Port")` is false on purpose. An answer of true without a note in `reads` would pass a struct where the backend wants an `i64`.
- No other way makes or changes a value. `E1368` in `src/typecheck/mutability.rs` refuses each write to the field of a type with one value and a condition. `E1202`, `E1214`, `E1216` and `E1269` refuse a base value. Type arguments are invariant, `as` converts numbers only, and a `Port` is no type of an `extern fn` (`E2123`). When you add a feature that makes values, such as a new kind of literal, a derive or a function of `std` that reads bytes, it must run the constructor or refuse these types.
- `Port::try_new`: `src/ir_builder/try_new.rs` adds the function to the IR. It has the span of the type, so `is_generated_try_new` finds it and the formatter leaves it out. When the condition has an error, the checker does not look at the function, because it would find the same error again. The resolver reports an own `try_new` (`E1369`).
- `E4006` and `E4007`: `Walk::make` in `src/contracts/calls.rs` takes `Port(n)` as a call of a function that has the condition as its clause (`Callee::Type`).
- Core traits: `Derives::of` gives a `Refined` struct each of them, and `core_gap_of` asks the base.
- Tools: `aic symbols`, `aic query`, `aic context` and `aic doc` show the declaration as the program writes it. They have the kinds `type` and `const` for aliases and constants.
- **Facts for the verifiers.** `src/condition_ranges.rs` computes the ranges that a condition with comparisons allows (`ir::Program.allowed_values`, one entry for each type). A fact belongs to a read, not to a name: `Refinements::note_owner` notes the type behind each read of the value inside, and `ir::Program.allowed_at` has the ranges for the node of the read. So a changed local or an `Int` that was a `Port` has none, and the condition itself, which reads the plain field, never proves itself. A pass that copies expressions has to copy `allowed_at` too (`copy_facts` in `src/contracts/inherit.rs`).
  - The interval verifier takes them through `TypeNames::allowed_at`. The type checker passes maps without them, so what it says about `total` functions is only a first answer: it notes `OpenCheck`s (`src/totality.rs`), and `drop_proved` in `src/contracts/operations.rs` removes the errors that the finished program proves. `OpenSubject::Made` is a value with a clause (`Question::Made`), and `OpenSubject::Requires` a call (`Question::Met`).
  - The path walk has them in `src/contracts/rounds/conditions.rs`. `Question::Made` asks about the clause at each literal of a struct with an `invariant` and each `Port(n)`. `proved_values` collects the proved ones, and `lower_runtime_asserts` leaves out their checks (`Constructors` in `src/contracts/constructors.rs`). A literal inside a clause always keeps its check.
  - The backend uses `allowed_at` for the guards of `/`, `%`, `+`, `-`, `*` (`divisor_facts.rs`, `overflow_facts.rs`).
  - The solver gives a free name of such a type its ranges (`Terms::free_in`), and assumes the whole condition of a parameter. The invariant of a struct with fields stays no fact there.
  - A wrong fact removes a check and gives wrong values without an error. `tests/contract_condition_proof_tests.rs` compares random functions with copies that have only `Int`. **After a change of these places, run it with other seeds too.**
- `Port::try_new` is `total` when `never_panics` in `try_new.rs` says so by the text of the condition.
- Property tests: `Checker::has_known_ranges` decides whether a type has `Arbitrary`, and `src/codegen/generator_arbitrary.rs` calls `aic_arbitrary_int_in`, `.._wide_in` or `.._float_in` of `std/testing.aic` with the range. `aic testgen` finds the edges by running conditions as it does for clauses (`Search::type_with_condition`). `aic diff --semantic` compares conditions in `src/semantic_diff/named_types.rs`.
- Verification: `tests/newtype_tests/refinements.rs`, `tests/newtype_tests/facts.rs`, `tests/contract_condition_proof_tests.rs`, parser test `a_type_with_a_condition_is_a_type_of_its_own`, formatter test `types_with_a_condition_round_trip`, rename test `a_rename_covers_types_with_a_condition`, `examples/verify/refinement_types.aic`, `refinement_types_invalid.aic` and `refinement_values_invalid.aic`.

## Explicit Generic Type Arguments (SYNTAX-T15, #461)

- Language surface: `callee::[T, U](args)` for functions (also module-qualified), inherent methods and enum variant constructors including `Some`/`Ok`/`Err`. Rules: `docs/reference/generics.md`.
- Parser: `parse_postfix` reads `::[..]` and attaches it to the following call (`ExprKind::Call.type_args`, also in the IR as `TypeId`s, omitted from JSON when empty); an identifier path stops at `::[`. E1312 for an empty list or no call.
- Checker: `Checker::explicit_type_args` turns them into initial generic bindings for the function path, user enum variant constructors and the builtin `Some`/`Ok`/`Err`; inherent method calls pass them on to the `Type::method` call they become. Other method paths report E1312. The call's result type goes into `expr_type_hints`, which is how code generation picks the instance (`make::[Int]()` has no argument to infer from).
- `Checker::record_generic_argument_hints` records the type of each argument of a generic call that says less than its parameter (`Stop(..)` for a `Request[T]`). A `T` in this type is the one of the caller, also when the callee has a type parameter with the same name: an open parameter of the callee is `<?>` there.
- Formatter: prints `::[..]` after the callee.
- Verification: `exec_explicit_type_arguments_select_instances`, `explicit_type_arguments_bind_generics`, `parses_explicit_type_arguments_on_calls`, formatter test `explicit_type_arguments_round_trip`, golden `case35_type_arguments.aic`, `examples/core/explicit_type_arguments.aic`.

## Closure Inference and Callee Expressions (SYNTAX-T14, #460)

- Language surface: `|x| x + 1`, `|x| { .. }` (return type inferred), parameter types from the expected `Fn` type (including generic calls and the enclosing function's own type variables), calls on any `Fn`-typed expression, and calls of `Fn`-typed struct fields. Rules: `docs/reference/expressions.md`.
- Parser/AST: `ExprKind::Closure.ret_type` is `Option<TypeExpr>`; an expression body becomes a block with that tail. The IR keeps a `TypeId`; an omitted return type lowers to the hole type `<?>`.
- Checker: the closure arm takes the expected return when it is fixed (`Checker::is_fixed_type`, which accepts the current function's generics recorded in `current_function_generics`), otherwise infers it from the body and re-checks a body with `return` against it. Every closure's parameter and return types are recorded in `TypecheckOutput::closure_signatures`; `driver::apply_closure_signatures` writes them into closures that omit them. `check_field_closure_call` turns `s.f(x)` into a call of `{ s.f }` (`expr_rewrites`) when `f` is an `Fn` field and no method exists.
- Codegen: closure capture analysis now captures an outer `Fn` value used as a callee (`|x| g(f(x))` inside a generic function failed with `E5012 unknown function 'f'`). Names seen only as callees are marked (`CALLEE_CAPTURE_MARK`); `gen_closure_value` captures them when they are locals and otherwise leaves them to normal call resolution (generic and std functions are not in `fn_sigs` when the closure is generated).
- Formatter: closures without `-> T` print as `|x| expr` or `|x| { .. }` (parenthesized as an operand), and `Fn` types print in source form `Fn(A, B) -> R effects { io }` instead of the internal `Fn[A, B, effects[R, ~io]]`.
- Verification: `exec_closures_infer_types_and_call_any_callee`, `closure_return_and_parameter_types_are_inferred`, `parses_closures_with_and_without_return_annotations`, formatter test `closures_without_return_annotations_round_trip`, golden `case34_closures.aic`, `examples/core/closure_inference.aic`.

### Pattern Bindings and Module Calls Inside Closures (PARITY-T5, #506)

- Codegen decides what a closure captures with `collect_closure_capture_names` (`src/codegen/generator_core.rs`), which walks the body with `collect_closure_captures_block` / `collect_closure_captures_expr` (`src/codegen/mod.rs`) and a stack of scopes of names the closure itself binds. Any other name it reads is a capture, and `gen_closure_value` reports `E5031` when that name is no local where the closure is created. `known_functions` holds the names that stand for functions and are not captured; a name that is a local where the closure is created is taken out of it, because a local wins over a function of the same name. Before, a closure that called a captured `Fn` value named like a function built and called the function. The other way round, a call that the checker resolved to a function (`ir::names_function`) uses no local with its name: the code generator, `free_variables` in `src/ownership.rs` and `src/last_use.rs` skip the callee. Before, the closure took such a local when it had a `drop` method (`E1277`).
- The `Match` arm pushes one scope per arm with the names its pattern binds (`divisor_facts::collect_bound_names_in_pattern`, now `pub(crate)`: variables, `name @` bindings, and names inside variant, tuple, struct and or-patterns) around the guard and the body. `if let`, `while let` and `let ... else` are desugared to `match` by the parser, so they are covered too. Before, `|| match o { Some(g) => g, None => 0 }` captured `g` (`E5031`, then `E5012` for the closure's callers), and an arm binding named like an outer local captured that outer local.
- The `Call` arm marks the root of every callee path with `CALLEE_CAPTURE_MARK`, not only one-segment callees. The root of `map.get(m, k)` is a module, so it is captured only when a local of that name exists; before, `map` was a plain capture and the closure failed with `E5031`.
- The typecheck capture walker (`collect_captured_mutations_in_expr`, used for `E1289`) and the codegen walkers `divisor_facts::collect_bound_names_in_expr` already handled pattern bindings. `mark_moved_resource_locals_in_expr` and `collect_async_locals_in_expr` do not compute captures.
- Verification: `codegen::tests::closure_pattern_bindings_are_not_captures` (capture sets, including shadowing), `tests/execution_tests.rs` (`exec_closure_match_and_if_let_bindings_build_and_run`, `exec_closure_nested_patterns_and_guards_bind_closure_locals`, `exec_closure_pattern_binding_shadows_outer_local`, `exec_closure_spawn_named_inline_match_and_lock`), `tests/check_build_parity_tests.rs` (`closure_pattern_bindings_and_module_calls_build`, `closure_pattern_bindings_stay_in_their_arm`), `examples/core/closure_pattern_bindings.aic`.

## Block Comments, Binary/Octal Literals and Digit Separators (SYNTAX-T13, #459)

- Lexer: `lex_block_comment` records nested `/* */` comments in the comment list that `lex_with_comments` returns, so `aic fmt` keeps them like line comments (E0002 when unclosed). `lex_number` reads a radix prefix (`0x`, `0b`, `0o`) and `lex_digit_run` digits with `_` separators (E0003 for a digit outside the base or no digits). Tokens keep the source text in `raw_text`.
- `lexer::parse_int_literal_text` turns that text into its value (`u128`) for every radix and separator; the token keeps that exact value (see SYNTAX-T17 below).
- Verification: `lexes_binary_octal_literals_and_digit_separators`, `lexes_nested_block_comments_as_comments`, formatter test `block_comments_and_new_literals_round_trip`, `exec_binary_octal_and_separated_literals`, `examples/core/number_literals.aic`.

## Integer Literals Above `Int64::MAX` (SYNTAX-T17, #516)

- Values are exact from the lexer on. `IntLiteralToken::value` is the `u128` value of the digits; `push_int_literal` reports `E0004` only above `UInt128`'s maximum (with a help line naming it). Before, every value above `i64::MAX` without an `i128`/`u128` suffix was `E0004`, and the wide ones were stored truncated to `i64` with only the raw text exact.
- AST/IR: `ExprKind::Int(u128, meta)` holds the literal's exact magnitude (a `-` before it stays a `Unary` negation). `PatternKind::Int` and `RangeBound::Int` hold an `ast::IntPatternValue` (sign and `u128` magnitude, `-` folded in, `Ord`, `Display`, `to_i128`, `to_i128_wrapping`), so every value from `Int128`'s minimum to `UInt128`'s maximum fits. Serde writes a JSON number when the value fits `i64`/`u64` (unchanged IR for older programs) and a decimal string otherwise (`ast::int_literal_value_serde`, `IntPatternValue`'s own impls), so `serde_json::Value` round trips keep it exact. Synthesized literals (`make_int_expr`, `Int(0, None)`) are non-negative.
- Checker: `check_int_literal_expr` and `check_negated_int_literal_expr` go through `check_integer_literal`, which types the literal (suffix, else expected integer type, else `Int`) and reports `E1204` with the type's range in every case, including `Int` with no expected type (`let x = 9223372036854775808;`). Patterns use `integer_pattern_literal_value` for `E1234`; `check_range_pattern` orders bounds with `IntPatternValue`'s `Ord` (`E1309`); usefulness encodes with `to_i128_wrapping` (`UInt128`'s upper half as `encode_pattern_int` expects).
- Code generation prints the exact value (`i64 18446744073709551615`; LLVM reads it as its bits); `negated_int_literal_repr` and the pattern `icmp` constants use it too. The raw-text helper `parse_raw_int_literal_magnitude` is gone.
- `const_eval`: a constant holds an `ast::IntPatternValue` too (named `ExactInt` there), and `src/const_eval/exact_int.rs` has its arithmetic, so `UInt128` constants above `Int128`'s maximum are exact. Bitwise operators and shifts work on the 128 bits in two's complement and cut the result to the type (`from_bits`). `-literal` is evaluated by `eval_negated_literal`, so `-9223372036854775808` and `Int128`'s minimum are constants. Test `exec_uint128_constants_are_exact`.
- Other consumers that reason in `i64` take only literals that fit: `contracts::int_literal_i64` (verifier ranges and constants; `-9223372036854775808` included, wider literals keep their run-time check), `synthesize::literal_value`, `testgen::int_literal`, the repl (`eval_repl_expr`, which also evaluates `-literal` as a constant). `divisor_facts::plain_int_literal` uses `i128::try_from`. Integer attribute arguments must fit `Int` (`Parser::attribute_int_value`, `E0004`).
- The runtime gets a `UInt64` as the bits of an `int64_t`, so a function that takes one must not refuse negative numbers. `aic_rt_buffer_put_64_be` and `_le` in `src/codegen/runtime/part02.c` write both `Int64` and `UInt64` (test `exec_buffer_u64_codecs_take_every_value`).
- Verification: lexer `lexes_literals_above_int64_max_with_their_exact_value`, `reports_out_of_range_u128_literal_deterministically`; parser `literals_above_int64_max_keep_their_exact_value`, `attribute_integer_arguments_must_fit_int`; `ast::tests` (`IntPatternValue` order and serde); `const_eval::tests::negated_literals_reach_each_signed_minimum`; typecheck `literals_above_int64_max_fit_unsigned_64_bit_types_and_int64_minimum`, `literals_outside_their_type_are_e1204_and_e1234`, `range_patterns_above_int64_max_order_exactly`; `tests/check_build_parity_tests.rs` (`integer_literals_above_int64_max_check_and_build_alike`); `tests/execution_tests.rs` (`exec_integer_literals_above_int64_max_print_their_exact_values`, `exec_contract_with_literal_above_int64_max_is_checked_at_run_time`); `examples/core/integer_literal_limits.aic`, `examples/core/integer_literal_limits_invalid.aic` (`E1204`).

## Types of Number Literals

- The rule is in `docs/reference/types.md` (Number literals): the expected type, then a value beside the literal, then `Int` or `Float64`.
- `ir::Expr::has_untyped_number` says whether the type of a value depends on a literal without a suffix (`3`, `~(1 + 2)`, `Some(3)`, `[1, 2]`, an `if` with literals in both branches). When one side of a construct is such a value and the other is not, the checker checks the other side first and passes its type on. `src/typecheck/number_literals.rs` has the helpers. The places are: operands, bounds of a range, elements of a list, arguments of a generic call (`argument_order`), fields and payloads of a generic type, branches and arms.
- `check_generic_parts` (`src/typecheck/generic_parts.rs`) checks the parts of a struct literal or a variant in this order, and then again each part whose type stayed open, as a generic call does with its arguments. So `Node { kids: [], item: 1.5 }` needs no annotation.
- `context_from` checks an expression only to know its type and drops the findings. The caller checks it again.
- The checker builds a list literal from calls of `vec.vec_of` and `vec.push`. `Checker::list_calls` has their nodes, because their expected type binds the type parameter before the elements are checked. In other calls the arguments come first.
- `check_integer_literal` and `check_float_literal_expr` record the type of a literal in `expr_type_hints`, except for `Int` and `Float64`. Code generation takes this type for `ExprKind::Int` and `ExprKind::Float`, also when the surrounding code expects another one. A new construct needs no rule of its own in code generation.
- `const_eval::eval_expr` uses the same test (`ir::left_takes_type_of_right`).
- Paths with different integer types, and paths that become a `dyn` value: `converted_type_of_paths` (`src/typecheck/branch_types.rs`) chooses the type of an `if`, `match` or `loop`. The type is recorded for the expression, and code generation converts the value at the end of each path (`widen_path_value`, `store_match_arm_value`). Where a `dyn` value is expected, code generation takes the recorded type, not the expected one: `Int` and `Int8` paths first become an `Int` when `Int8` has no `impl`. A loop collects its breaks in `LoopContext::breaks` and compares them at its end.
- Tests: `tests/number_literal_tests.rs`. Examples: `examples/core/number_literal_types.aic` and `examples/core/number_literal_out_of_range_invalid.aic` (`E1204`), `examples/core/branch_integer_types.aic`.

## Unused Results (`E6008`, `E6009`)

- `src/typecheck/unused_results.rs` runs after the check of each function body, so it has the types and the functions that the calls mean (`call_symbols`). A default method that an `impl` inherits is not checked again.
- `Finder` walks the body and knows for each expression whether something uses its value (`Fate`). A call that does nothing else is `E6008`. Each other expression whose type is a `Result`, or an `Async` of one, is `E6009`; effects do not matter. A value with a part that must be ended (`#[must_end(..)]`) has `E2025` alone.
- `Ok(..)` and `Err(..)` as a statement or as the end of an unused branch are `E6009` too, but no call fails there. `unused_constructor` gives them a text and helps of their own.
- For `E6008` the declaration of the function decides (`can_act`), not the types at the call: a function can do nothing with a value of an unbounded type parameter. A new type of the runtime that changes in place belongs in `HANDLE_TYPES` or `COUNTED_TYPES` of `src/ownership.rs`; then calls with it give no error.
- `E6008` says nothing about calls of trait methods through a bound or a `dyn` value, and nothing about function values. A `Result` of such a call is `E6009`.
- The help and the fix of `E6008` need to know whether the first value can change. So the finder runs before the check of mutability and registers these values in `Checker::unchanged_values`. The walk in `src/typecheck/mutability.rs` meets each call and records a `Change`: assign, declare first (with the text to write), captured by a closure, or unknown. The errors are reported after both.
- A fix is offered only for `Change::Assign`, for a place without an index. It inserts `place = ` before a statement, and it replaces the last expression of a block with an assignment and a `;`.
- Code that a tool writes must not ignore a `Result`: `aic testgen`, `aic synthesize` and the self-host driver write `let _ = ..;`.
- Tests: `tests/unused_result_tests.rs`. Examples: `examples/core/unused_result.aic` and `examples/core/unused_result_invalid.aic`.

## Ranges, Range Patterns and `@` Bindings (SYNTAX-T11, #458)

- Language surface: range values `a..b` / `a..=b` (`std.range::Range[T]`), slices `v[a..b]` (and the open forms), range patterns `lo..=hi` / `lo..hi` / `lo..` / `..=hi`, negative and float literal patterns, `name @ pattern`. Rules: `docs/reference/expressions.md`, `docs/reference/pattern-matching.md`.
- Lexer: `..=` (`DotDotEq`) and `@` (`At`).
- Parser: `parse_range` sits above `||` and produces builtin calls (`ast::RANGE_BUILTIN`, `RANGE_INCLUSIVE_BUILTIN`, `RANGE_FROM_BUILTIN`, `RANGE_TO_BUILTIN`, `RANGE_TO_INCLUSIVE_BUILTIN`, `RANGE_FULL_BUILTIN`). `for i in a..b` / `a..=b` is detected with `split_range_call` and desugared by `desugar_for_range` (the inclusive form adds a `done` flag so it never computes `end + 1`); the formatter's `extract_range_for` recognizes both shapes. Patterns gain `PatternKind::Float`, `Range { start, end, inclusive }` (`ast::RangeBound`) and `Binding { name, pattern }`; a top-level `@` in a plain `let` binds the whole value, then destructures it.
- Checker: `check_range_value` rewrites `a..b` to `range.new_range(a, b, false)`; `slice_lookup` rewrites `v[range]` to `range.slice_vec(v, start, end, inclusive)` (or `slice_*_by` for a `Range` value) and `finish_index_lookup` wraps it in the panicking match that indexing uses. `check_range_pattern` validates bounds (E1234/E1245/E1309).
- Exhaustiveness: integer and `Char` patterns are `match_usefulness::Ctor::Range(lo, hi)` over `PatternTypes::int_domain`; columns are split at range boundaries (`range_boundaries`, `split_range`, `domain_pieces`), missing ranges are merged. `UInt128` values use an order-preserving `i128` encoding (`encode_pattern_int`).
- Codegen: `gen_pattern_test` emits signed/unsigned `icmp` range checks, `fcmp oeq` for floats and stores `@` bindings before testing the inner pattern; the tuple fast path never sees these patterns (`pattern_is_flat` is false).
- Std: `std/range.aic` (`Range`, `new_range`, `range_contains`, `range_len`, `range_is_empty`, `range_next`, the `Iterator` impl for `Range[Int]`, `slice_bounds`, `slice_vec`/`slice_string`/`slice_bytes` and their `_by` forms). The std API baseline is regenerated with `AIC_STD_ROOT=$PWD/std aic std-compat`.
- Verification: `exec_range_negative_float_and_binding_patterns`, `exec_range_values_iteration_and_slices`, `exec_out_of_range_slices_panic`, `range_patterns_are_checked_and_split_for_exhaustiveness`, `open_ranges_and_non_integer_ranges_are_rejected_as_values`, `parses_range_float_negative_and_binding_patterns`, `parses_range_expressions_with_lowest_precedence`, `lexes_range_operators_and_at`, formatter test `ranges_and_new_patterns_round_trip`, golden `case33_ranges_and_patterns.aic`, `examples/core/ranges_and_patterns.aic`.

### `Char` and Fixed-Width Integer Ranges in `for` (SYNTAX-T19, #518)

- Before #518, `desugar_for_range` stepped the hidden counter with `cur = cur + 1`, so `for c in 'a'..'c'` was `E1230` (`Char + Int`). A `Range` value went through `aic_for_into_iter` / `aic_for_next_iter`, which find `Range::next` by name; std declares it only for `Range[Int]`, so a `Range[Char]` or `Range[UInt8]` value was `E1214` on `Range::next` plus `E1269` on the hidden `aic_for_iter_0`.
- Parser: the step is `cur = $for_range_step(cur)` (`ast::FOR_RANGE_STEP_BUILTIN`), with the span of the range `a..b`. `totality::range_for_loop` (`counter_step`) and the formatter's `extract_range_for` (`is_range_step_expr`) recognize that shape. The total-function overflow exemption for the old `+` node (`TotalContext::exempt_nodes`, `RangeForLoop::increment`) is gone, since the step is no longer an addition; `classify_total_call` accepts `$` builtins as before.
- Checker: `check_for_range_step` types the step as the counter's type when it is an integer or `Char`, else `E1311` (`range bounds must be integers or chars, found 'Float64'`) at the range. `range_iteration` sorts a `Range[E]`: `E` = `Int` (or not yet known) keeps std's `Range::next`; another integer type or `Char` is `RangeIteration::Native` (`check_for_into_iter_call` returns the range as the iterator state, also behind `&r`, which now holds for `Range[Int]` too (before, `for i in &r` was `E1214`); and `check_for_next_iter_call` types the step `IterStep[E, Range[E]]` when the hidden iterator local is such a range); any other `E` (`Float64`, a type parameter) is `E1228` naming the element type. The `iter = step.iter` assignment of a `for` over an iterator (target prefix `FOR_ITER_BINDING_PREFIX`) reports `E1269` with the iterator's and the returned state's types instead of the hidden name. A `for` source that already failed (`<?>`) adds no `E1228`, and a `match` on a failed scrutinee only binds its arms' names (no `E1245`/`E1251` cascades).
- Code generation: `gen_for_range_step_call` emits `add <ty> cur, 1` (`gen_range_successor`); for `Char` it then selects U+E000 when the sum is U+D800. `gen_for_next_iter_call` sends a `Range[E]` with `native_range_element` (an integer type other than `Int`, or `Char`) to `gen_native_range_next`, which builds the `IterStep` the way std's `range_next` does: `empty` is `start > end` (inclusive) or `start >= end` (exclusive), with `icmp u*` for unsigned types and `Char` and `icmp s*` otherwise; the item is `Some(start)` unless empty; the next range keeps `start` and clears `inclusive` at the last value of an inclusive range (so the value after the type's maximum is never stored), keeps itself when empty, and starts at the successor otherwise. `aic_for_into_iter` needs no change (the range is its own state).
- Not changed: an unsuffixed literal bound does not take an expected element type (`let r: Range[UInt8] = 0..3;` is `E1204`, like `let v: Vec[UInt8] = [1, 2];`), and `for b in 0..n` with `n: UInt8` compares an `Int` counter with a `UInt8` end (`E1232`); write `0u8..n`.
- Verification: typecheck `for_loops_count_char_and_fixed_width_integer_ranges`, `range_values_of_char_and_fixed_width_integers_are_iterable`, `iterator_state_mismatch_names_the_iterator_types`, `range_for_loops_terminate_but_other_loops_do_not` (a total `Char` loop); `totality::tests::range_for_loops_are_recognized`; formatter `ranges_and_new_patterns_round_trip`; `tests/check_build_parity_tests.rs` (`char_and_fixed_width_integer_ranges_check_and_build_alike`); `tests/execution_tests.rs` (`exec_char_and_fixed_width_integer_ranges_drive_for`, printing the visited values). Examples: `examples/core/char_and_byte_ranges.aic` (prints 42 last), `examples/core/char_and_byte_ranges_invalid.aic` (`E1311`, `E1228`).

### `_` as a Discard in `let` and `for` (SYNTAX-T20, #519)

- Rule: `let _ = expr;` binds no name and moves no local. A value no local owns is cleaned up at the end of the statement; a value that may still belong to a local that `expr` names stays with that local. The user-facing rule is in `docs/reference/memory.md` (Discarded values). `let _` never makes a local `E1277`.
- Parser: `_` is `TokenKind::Underscore`, not an identifier. `parse_let_stmt` and `parse_for_expr` record it as the binding name `ast::DISCARD_BINDING` (`"_"`), which no expression can refer to. `let mut _` is `E1031` (`report_mutable_discard`, fix removes `mut `) and keeps parsing as `let _`. `for _ in a..b` keeps the range desugaring with `let _ = cur`, so `totality::range_for_loop` and the formatter recognize it as before. `for _ in items` binds the item to a hidden `aic_for_item_N` and starts the body with `$for_discard_item(item, iter)` (`ast::FOR_DISCARD_ITEM_BUILTIN`), after `iter = step.iter`; the formatter's `extract_iter_for` prints it back as `_` (`is_for_discard_item`).
- Checker: `check_block` records the type of a `_` symbol (async frames and code generation need it) but adds nothing to the scope. A value whose type later uses would have to fix goes through `finish_pending_discard` and is `E1204` with its own message (not when the value is a local, which reports itself). `check_borrow_block` checks uses of moved locals in the initializer, releases its borrows at once and records no move.
- Code generation: the initializer is generated in its own `DropScope`, whose temporaries are released at the end of the statement. Nothing keeps the value, so a value that `expr` names stays in its place, and a result that may still belong to a local is an alias or a second reference (see [Handle Ownership and Last Use](#handle-ownership-and-last-use-mem-t3-471)). `collect_async_locals_in_block` reserves no frame slot for `_`, and `$for_discard_item` releases the item before the body.
- REPL: `let _ = expr` evaluates and shows the value without defining a name.
- Verification: parser `underscore_discards_in_let_and_for`, `misplaced_underscores_report_one_error`; formatter `discards_round_trip`; `underscore_discards_check_and_build_alike` in `tests/check_build_parity_tests.rs`; the grammar conformance suite; drop order in `tests/execution_tests.rs` (`exec_let_underscore_drops_a_new_value_at_the_end_of_the_statement`, `exec_let_underscore_drops_once_on_every_branch`, `exec_for_underscore_discards_each_item_before_the_body`, `exec_let_underscore_with_handles_and_futures`); `repl_let_underscore_binds_nothing` in `tests/e7_cli_tests.rs`. Examples: `examples/core/discard_bindings.aic`, `examples/core/discard_bindings_invalid.aic`.

### Heads, Assignment Indexes, `pub (..)` Fields and the Receiver Comma (SYNTAX-T21, #520)

- Parser state: `Parser::braces` (`BraceContext`) says what a `{` means in the expression being parsed. It replaces the two flags `disallow_struct_literal` and `disallow_block_expr`.
  - `Operand`: block expressions and struct literals. `parse_nested_expr` (parentheses, brackets, call arguments, struct literal fields, `match` guards and arm bodies) and `parse_block` switch back to it, so everything inside brackets or a block in a head parses as usual.
  - `BeforeBlock` (`parse_expr_before_block`: `if`/`while` conditions, `match` scrutinees, contracts): `{` starts the following block, also in `name {}`. `name { field: .. }` cannot be a block and is still read as a literal, although the grammar and the formatter use parentheses.
  - `BeforeBlockOnly` (`parse_expr_without_struct_literals`: `for`, `if let` and `while let` heads): `{` always starts the block.
  - `Invariant` (invariant of a struct with named fields): no block follows, so `name {}` stays a literal.
  - `at_struct_literal_body` decides for a path that a `{` follows. A program that wrote `if Flags {}.on { .. }` or `match Flags {} { .. }` no longer parses; it needs `(Flags {})`. Where the braces can only be a literal, `at_struct_literal_without_parentheses` reports `E1377` with a fix, and the parser goes on with the literal.
- Assignment: `at_assignment_stmt_start` skips each index with `after_bracket_pair`, which matches `(`, `[` and `{` and stops at a `;` outside a block. `ir_builder` already binds every index to a hidden `let` before the right-hand side, so a block in an index runs once, also for `op=`.
- Tuple fields: `parse_tuple_field_visibility` reads `pub (` as `pub` plus a parenthesized type, unless the parentheses start with `crate`, or hold only words and a type follows them (`pub(crat) Int`, `E1090`).
- Parameters: `param_separator` runs after every parameter and receiver. When the next parameter follows without `,`, it reports `E1024` with a fix (on the `apply-fixes` list in `src/diag_fixes.rs`) and goes on as if the `,` were there.
- Formatter: `Printer::head` prints conditions, scrutinees, contracts and named-field struct invariants with `in_head` set; `needs_parens_in_head` then puts struct literals, blocks, closures and valueless `break`/`return` in parentheses. `block`, `nested` and `parenthesized` clear the flag. `ContractPrinter` prints the clauses of `aic suggest-contracts` in the same way.
- Verification: parser `missing_comma_after_a_receiver_is_one_error_with_a_fix`, `pub_tuple_fields_take_parenthesized_types`, `assignment_indexes_may_contain_braces`, `empty_braces_after_a_head_are_its_block`, `struct_literals_in_and_around_heads`; formatter `heads_with_empty_blocks_and_struct_literals_round_trip`, `braces_in_assignment_indexes_round_trip`; the grammar conformance suite (rules for these forms are no longer skipped); `closed_parser_gaps_check_and_build_alike` in `tests/check_build_parity_tests.rs`; `exec_braces_in_assignment_indexes_and_empty_head_blocks` in `tests/execution_tests.rs`. Examples: `examples/core/heads_indexes_and_pub_fields.aic` (prints 42), `examples/core/receiver_missing_comma_invalid.aic` (`E1024`).

## Loop Labels (SYNTAX-T10, #457)

- Language surface: `'name: while|loop|for`, `break 'name [value]`, `continue 'name`. Rules: `docs/reference/expressions.md`.
- Lexer: a quote followed by a name and no closing quote is `TokenKind::Label(name)`; `'a'` stays a `Char`.
- AST/IR: `While`, `Loop`, `Break` and `Continue` carry `label: Option<String>` (omitted from JSON when absent). `parse_labeled_loop` parses the loop and `set_loop_label` puts the label on the loop node, including the `loop` inside the `if true { ..; loop { .. } }` a `for` desugars to. Passes that rebuild expressions (`ir_builder`, `contracts.rs`, `template_lowering.rs`) copy the label.
- Checker: `LoopContext.label`; `loop_target` resolves the frame a `break`/`continue` targets (E1307), `check_new_loop_label` rejects reused labels (E1308). A labeled break with a value types the target loop.
- Codegen: `LoopFrame.source_label`; `loop_frame_index` picks the frame, and the break/continue runs drops down to that frame's scope depth before branching.
- Formatter: prints `'name: ` before `while`, `while let`, `loop` and `for` (`for_loop_label`), and the label after `break`/`continue`.
- Verification: `exec_labeled_break_and_continue_target_outer_loops`, `loop_labels_are_resolved_and_typed`, `parses_loop_labels_on_while_loop_and_for`, `lexes_loop_labels_apart_from_char_literals`, formatter test `loop_labels_round_trip`, golden `case32_loop_labels.aic`, `examples/core/loop_labels.aic`.

## Numeric Casts and Conversion Methods (SYNTAX-T9, #456)

- Language surface: `x as T` (lossless numeric conversions only) and `checked_to_<t>()` (`Option[T]`), `saturating_to_<t>()`, `wrapping_to_<t>()`, `to_f32()`, `to_f64()` on every integer and float type. Rules: `docs/reference/expressions.md`.
- Parser: `parse_cast` sits between `parse_factor` and `parse_unary` (`as` is contextual) and produces the builtin call `$as:<Type>(x)` (`ast::CAST_BUILTIN_PREFIX`); the formatter prints it back as `x as T`.
- Checker: `check_cast` accepts a pair only when `NumericKind::converts_exactly_to` holds, otherwise `E1305` with a help naming the method. `check_numeric_conversion_method` handles the methods (receiver types are normalized, so aliases such as `type Port = UInt16` work) and records `$convert:<mode>:<Target>(x)` in `expr_rewrites`; `checked` types as `Option[Target]`.
- Codegen: `src/codegen/generator_convert.rs` (`gen_numeric_conversion`); `gen_call` dispatches both prefixes first. LLVM intrinsics it needs are declared through `Generator::llvm_intrinsic_decls`.
- Node ids: checker rewrites carry synthetic node ids counting down from `u32::MAX`, and std now contains such rewrites in every program. Passes that allocate fresh ids after checking (`contracts.rs`, `template_lowering.rs`) start above the largest parsed id via `ir::NodeId::allocation_id`, which counts ids at or above `NodeId::SYNTHETIC_FLOOR` as 0.
- Std: the counting/bit loops that converted between `Int` and fixed-width integers in `std.buffer`, `std.concurrent`, `std.env`, `std.net`, `std.proc`, `std.tls` and `std.url` now use `as` and the conversion methods; signatures are unchanged.
- Verification: `exec_integer_conversions_match_two_complement_semantics` and `exec_float_conversions_round_truncate_and_saturate` (generated matrices checked against a Rust reference, including MIN/MAX, NaN and infinities), `numeric_casts_and_conversion_methods_are_checked`, `parses_casts_between_unary_and_binary_operators`, formatter test `casts_round_trip`, golden `case31_numeric_casts.aic`, `examples/core/numeric_conversions.aic`.

## Checked Integer Arithmetic (VERIFY-T1, #486)

- Language surface: integer `+`, `-`, `*`, unary `-` and `+=`/`-=`/`*=` trap on overflow on every width; `wrapping_{add,sub,mul,neg}`, `checked_{add,sub,mul,div,rem,neg}` (`Option[T]`) and `saturating_{add,sub,mul,neg}` methods choose another policy. Rules: `docs/reference/integer-arithmetic.md`.
- Panic contract: `integer_overflow{op:<add|sub|mul|neg>,type:<T>}: <T> <addition|subtraction|multiplication|negation> overflows` through `emit_static_panic`, the same path as `division_by_zero` and `integer_overflow{op:div,..}`.
- Checker: `check_integer_arithmetic_method` (next to `check_numeric_conversion_method`) checks the operand with the receiver type as the expected type and records `$arith:<method>:<T>(x[, y])` (`ast::ARITH_BUILTIN_PREFIX`) in `expr_rewrites`; misuse is `E1321`, arity `E1213`. On an error it still returns the method's result type so the error does not cascade. `check_constant_arithmetic_overflow` reports `E1320` when both operands of `+ - * /` are literal-only expressions (`is_integer_literal_expr`) and `const_eval::literal_binary_overflow` reports `Overflows`; it is skipped while `in_compile_time_expr` (const initializers and field defaults keep `E1317`). `literal_binary_overflow` evaluates exactly per kind (`i128` for signed, `u128` for unsigned, so `UInt128` values above `i128::MAX` fit), checks every nested operation against the kind, and treats `-literal` as a constant; `IntKind::range_text` prints `UInt128`'s true maximum in `E1320`/`E1317` messages.
- Codegen: `src/codegen/generator_arith.rs`. `emit_trapping_int_op` lowers `+ - *` and negation (`0 - x`) to `llvm.{s,u}{add,sub,mul}.with.overflow.iN` plus a branch to an `int_overflow` panic block; `gen_binary` and the unary `Neg` arm call it, and `gen_place_assign` reaches it through `gen_binary` for compound assignment. `gen_arith_method_call` lowers the methods (`llvm.{s,u}{add,sub}.sat` for saturating `+`/`-`; `with.overflow` plus `select` for saturating `*`; a guarded divisor for `checked_div`/`checked_rem`). Intrinsic declarations go through `llvm_intrinsic_decls`. A negated integer literal (`-128i8`) is emitted as a constant by `negated_int_literal_repr`, not as a checked `0 - 128`.
- Library artifacts: `add_library_panic_fallback` (`src/codegen/mod.rs`) adds a weak `aic_rt_panic` (written in IR, using only `write`/`_write` and `exit`) to `obj`/`lib` modules that call it, so a C harness links `x + y` without the runtime; the runtime's strong definition wins when linked.
- Check removal: `src/codegen/overflow_facts.rs` computes value ranges (`expr_range`) from literals, local types, `requires` bounds on parameters (`requires_range_facts`, which reuses `divisor_facts::enforced_requires` and drops rebound parameters) and immutable `let` initializers (`FnCtx::local_ranges`, keyed by the binding's slot so shadowing cannot leak a range). When `proves_binary` / `proves_negation` hold, the operation is emitted as `add nsw`/`nuw` without a check. 128-bit operations are never proven.
- `contracts.rs` constant folding (`eval_const`) uses checked `i64` operations, so an overflowing or dividing-by-zero contract expression is "not constant" instead of a compiler panic.
- Std/examples audit: std has no arithmetic that relies on wrapping; the `exec_o2_outperforms_o0_on_deterministic_workload` LCG workload and the `tests/e7_cli_tests.rs` build-opt fixture now use `wrapping_mul`/`wrapping_add`; `examples/core/opt_levels_demo.aic` (a hash mix) reduces its state with `% 1000003` instead, because it is in the self-host parity manifest and the frozen self-host compiler has no overflow methods. Self-host compiler: not required (frozen, see `docs/selfhost/scope-decision.md`).
- Shifts: `<<`, `>>`, `>>>` and their compound forms panic with `shift_out_of_range{op:<shl|shr|ushr>,type:<T>}: <T> shift amount is not in 0..<bits>` when the amount is negative or not smaller than the bit width. `emit_shift_guard` in `generator_arith.rs` writes one `icmp uge` and a branch. `overflow_facts::proves_shift_amount` leaves it out, and `Checker::check_total_shift` (`E2015`) uses the same function; types with 128 bits have a walk of their own there (`wide_range`), because their limits do not fit a `Range`. For `E2015` the prover answers `Question::Fits` of a shift too (`Walk::is_shift_amount` in `contracts/rounds.rs`), and after a shift the walk knows the limits of the amount. `check_constant_shift` reports `E1320` when the amount is literal arithmetic (`const_eval::wrong_literal_shift`). The REPL gives the same texts as errors. Tests: `every_width_panics_for_a_shift_out_of_range` and the others in `tests/shift_tests.rs`, codegen test `shift_checks_are_skipped_only_when_the_amount_is_proved`, checker tests `shifts_by_a_wrong_constant_amount_are_rejected` and `total_functions_reject_shifts_with_an_unproved_amount`.
- Verification: codegen tests `integer_arithmetic_uses_overflow_intrinsics_on_every_width` and `overflow_checks_are_skipped_only_when_ranges_prove_them_safe`; `overflow_facts` unit tests; checker tests `integer_arithmetic_methods_are_checked` and `constant_arithmetic_that_always_overflows_is_rejected`; execution tests `exec_integer_overflow_traps_for_every_width_and_operator` (13 widths × `+ - *`, compound forms, signed negation and `MIN * -1`, one binary run per case), `exec_integer_arithmetic_at_the_bounds_does_not_trap`, `exec_wrapping_checked_and_saturating_methods_for_every_width`, `exec_library_artifacts_report_overflow_panics_without_the_runtime`; checker test `constant_arithmetic_is_exact_at_the_128_and_64_bit_edges`; codegen tests `negated_literals_at_the_minimum_are_constants`, `library_artifacts_get_a_weak_panic_fallback`; examples `examples/core/checked_arithmetic.aic` (run, prints 42), `examples/core/integer_overflow_trap.aic` (run_fail), `examples/core/constant_overflow_invalid.aic` (check_fail).

## Panic, Divergence and Total Functions (VERIFY-T2, #487)

- Language surface and rules: `docs/reference/effects.md` ("Panic and divergence", "Total functions").
- Effects: `effects::KNOWN_EFFECTS` gains `panic` and `diverge`; `CONTROL_EFFECTS` / `is_control_effect` mark them. `src/typecheck/capabilities.rs` never asks for them (`is_authority`), and `capabilities { panic }` is `E2007` with a help line. `std.io.panic`, its intrinsic `aic_io_panic_intrinsic` and the checker's builtin `panic` signature carry `effects { panic }` (no capability; `docs/std-api-baseline.json` updated). The attribute and property test harnesses add `panic` to test functions (`effects::add_effect_to_signature`), their `main`, and the assertion helpers.
- `diverge` inference: the `Loop` arm, and `While` with a literal `true` condition, call `totality::loop_never_exits` (no `break` that leaves the loop, no `return`, no `?`; nested-loop breaks and closure bodies are skipped). `note_diverging_loop` adds `diverge` to `ExprContext::effects_used` and reports `E2001` at the loop; the function-level `E2001` adds the fix.
- Syntax: `total` is contextual (`Parser::at_total_modifier`, `parse_total_modifier`): before `fn` / `unsafe fn` at item level and in impl blocks it sets `ast::Function::is_total` / `ir::Function::is_total` (serde default `false`, skipped when false); before `async`, `extern`, `intrinsic`, or in a trait block it is `E1371` with a removal fix. The formatter prints `total `.
- Checker state: `Checker::total_fns` (symbol → `TotalFnFacts { is_total, runtime_requires }`, from `collect_total_fn_facts`), `invariant_structs`, and `total: Option<TotalContext>` while a total body is checked (set in `check_function` by `begin_total_function`, restored after the body). `TotalContext` holds the function's `requires` range and divisor facts (`overflow_facts::range_facts_from_requires`, `divisor_facts::divisor_facts_from_requires`, now `pub(crate)` and shared with codegen), `exempt_nodes`, `classified_calls` and `closure_depth`. `total_active()` is false inside closure bodies; contract expressions are never checked for totality.
- Call classification (default deny): `check_expr_with_expected` is a thin wrapper around `check_expr_with_expected_inner` that tracks closure depth and, in a total body, classifies every `Call` node after it is checked (`classify_total_call`) and checks `StructInit` invariants. Calls resolved to a `FnSig` are classified first in `check_total_callee`: a callee with a control effect is `E2012`, a total callee records a `totality::TotalCallEdge` (plus an open `E2015` when its `requires` stays a run-time check, `contracts::requires_checked_at_runtime`), anything else `E2013`. The wrapper accepts `$`-builtins (casts, `$convert:`, `$arith:`, ranges, list literals), enum variant and struct constructors, and the integer conversion/arithmetic methods (`accept_total_call` in `check_method_call`); `$index`/`$index_panic` are `E2015`; any other unclassified call (closures, function values, trait-bound, `dyn` and closure-field calls) is `E2013`. Synthetic call nodes (`NodeId::SYNTHETIC_FLOOR` and above) are skipped because they stand for an operation classified at its own node. In a total body the call-site, function-level and transitive missing-effect checks skip control effects so `E2012` is the only report.
- Termination: `While` without a measure is `E2014`, and `contracts/measures.rs` reports the measures and invariants of `total` functions that it cannot prove; `Loop` is accepted only when `totality::range_for_loop` recognizes the `for i in a..b` / `a..=b` desugaring and the body never assigns the hidden `aic_for_range_*` bindings (its step is `cur = $for_range_step(cur)`, a builtin call that cannot overflow, since it only runs while `cur < end`); `is_iterator_for_loop` gives the `for x in items` message. `check_total_recursion` (end of `run`) reports the first call per total function that closes a cycle of `TotalCallEdge`s (`totality::recursive_edges`, BFS path for the message).
- Traps (`E2015`): `check_total_arithmetic` proves `+ - *` with `overflow_facts::expr_range` (locals' declared types via `total_operand_range`, parameter `requires` ranges) and `/ %` with `divisor_fact` (zero, and `MIN / -1` for signed types unless the dividend's range excludes the minimum); `check_total_negation`, `check_total_assignment` (`op=` and element assignment), `ensures` that `contracts::ensures_checked_at_runtime` keeps, struct inits with an `invariant`, and `Stmt::Assert`. These ranges say nothing about mutable bindings and call results. `contracts::operations::drop_proved` looks again at each of these errors about arithmetic, calls with a `requires` clause and new structs with an `invariant`, with the conditions on the way and the values of mutable bindings (see "Contract Language" above). `report_total_check` makes the errors about calls and structs. An operator or a `?` that runs a function with a `requires` clause has no call node in the program, so its error stays.
- Std: closure-free `Option`/`Result` methods are `total fn` (`unwrap_or`, `is_some`, `is_none`, `ok_or`, `or`, `zip`, `is_ok`, `is_err`, `ok`, `err`); everything backed by an intrinsic stays non-total.
- Not included: `unwrap`/`expect` (they need caller-location panics). A proof by the solver (VERIFY-T3 #489) does not count for `total`, because it removes no check. Self-host compiler: not required (frozen, see `docs/selfhost/scope-decision.md`).
- Verification: `typecheck::total_function_tests` (8 tests), `totality::tests`, `effects::tests::control_effects_are_known_effects_but_not_capabilities` and `add_effect_to_signature_inserts_once`, parser tests `parses_total_functions_and_methods` and `reports_total_on_declarations_that_cannot_be_total`, formatter test `total_modifier_round_trips`, execution test `exec_total_functions_and_control_effects_run`, catalog rows `E1371`, `E2012`-`E2015`, examples `examples/core/total_functions.aic` (run, prints 42) and `examples/core/total_functions_invalid.aic` (check fails with `E2012,E2013,E2014,E2015`).

## User-declared Effects (VERIFY-T8, #493)

- Language surface and rules: `docs/reference/effects.md` ("Declared effects"). `effect db;` is `Item::Effect(EffectDef)` in the AST and the IR. `Item::functions()` gives the functions of every kind of item, for a pass that needs all effect clauses.
- Parser (`src/parser/effects.rs`): `effect` is a word only before a name at the start of an item. A wrong form is `E2021`. A name in a clause can have a path, and the clause keeps it as one string (`"storage.db"`).
- Names: `src/type_names/effects.rs` resolves the names of every clause, in functions, methods, trait methods and `extern` functions, together with those of types (`Group::Effects`). It reports `E2003`, `E2004`, `E2007`, `E2008`, `E2022`, `E2023`, `E2102` and `E2104`. After it an effect has one canonical name in `front.ir`: `db`, or `separate_name(db, module)` when several modules declare it. `front.ast` keeps what the file has. So a comparison of effects is a comparison of strings, and no later pass looks at modules.
- `effects::normalize` then drops names that nothing declares, sorts (`effects::order`: the name, then the module) and removes duplicates. The checker needs no other change, because effects were sets of strings before.
- Never print a canonical name: `Diagnostic` and `type_names::shown` turn it into `billing.db`. Text that goes into a file has to be right for that file: `EffectIndex::names_in` (`src/effect_names.rs`) gives the short name or a path, and the imports that are missing. The fixes of `E2001`, `E2005` and `E2009` (`src/typecheck/effect_names.rs`) and `aic suggest-effects` use it. `import_fix` (`src/import_fix.rs`) is the edit that adds an import.
- `src/effect_docs.rs` finds the declarations, with their `///` text, behind the effects of a function. Hover, `aic context` and `aic doc` use it.
- Tools: `src/lsp/effects.rs` (completion between the braces of a clause, hover), `src/lsp_names.rs` (rename and definition), `src/unused_analysis.rs` (`E2024`; an import that only an effect needs is used), `src/semantic_diff.rs` (`effect_added`, `effect_removed`, `effect_visibility_changed`), `src/testgen.rs` (copies the declaration into the generated module), `effects::every_effect_clause` (the functions around a test get the effects of the test).
- Verification: `tests/user_effects_tests.rs`, the unit tests in `src/effects.rs`, `src/effect_names.rs`, `src/lsp/effects.rs` and `src/semantic_diff.rs`, `a_rename_of_an_effect_covers_every_clause` (`src/lsp_names.rs`), `lsp_knows_declared_effects` (`tests/lsp_smoke_tests.rs`), catalog rows `E2021`-`E2024`, and the project `examples/core/user_effects/` (prints 42 last; `main_invalid.aic` shows the errors).

## Effects in Function Types (VERIFY-T6, #492)

- Language surface and rules: `docs/reference/effects.md` ("Effects in function types"). A `Fn` type can end with `effects { io }`, and a function can have effect variables, `[T, effect E]`.
- AST: `TypeKind::WithEffects { result, effects }` is only the result of a `Fn` type, and only when it has effects. `Function.effect_variables` has the variables. The clause belongs to the function in `fn f() -> Fn(Int) -> Int effects { io }`, and to the type in `fn f() -> (Fn(Int) -> Int effects { io })`.
- Type strings (`src/fn_effects.rs`): `Fn[Int, effects[Int, ~fs, ~io]]`, sorted, and without `effects[..]` when the type is pure. So equal types are equal strings. `~<?>` stands for effects that are not known yet. A pass that builds or reads function types uses `result_with`, `split_result` and `map_effects`, and never the letters.
- Names: `src/type_names/effects.rs` resolves them, as in a clause. An effect variable gets a name of its own for each function (`fn_effects::variable`), so the variables of two functions are never equal. The other errors here: `E2019` (a variable at a wrong place), `E2020` (a variable that no parameter type and no bound has).
- Checker: `src/typecheck/fn_effects.rs`. `EffectVariables` notes what each argument needs (`learn`) and finds the least set (`values`). A value can have fewer effects than its place allows (`Place::Value`); inside of a type they have to be equal (`Place::Inside`). `src/typecheck/effect_mismatch.rs` writes `E2016` with its help and its fix for each kind of place. `E2017` is a variable with two values. `learn_from_items` does the same for `S: Source[Item = Fn() -> Int effects { E }]`, where the type `S` says what `E` is.
- An effect counts where a value is called, not where it is made. So a function that only hands a closure on is pure.
- After the check the effects are erased: `TypecheckOutput`, the keys of `impl` blocks and `ir.types` have plain function types, and code generation needs no change. Two `impl` blocks that differ only in effects are the same (`E1351`). `types_with_effects` keeps the whole types for tools.
- `std`: a function that calls its argument has an effect variable. `panic.catch`, tasks and `serve_requests` take `Fn() -> T effects { panic, E }` and have only `E`, because the panic does not leave them.
- Associated types (`src/projection.rs`, `src/associated_types.rs`): the text `SourceǃItem[S]` can stand in `effects[..]` and can have a function type with effects as its argument. A walk through a `TypeExpr` goes into `WithEffects` too (`inner_types`), and `with_names` skips the word after `~`. After the check, `Projections::erase_effects` takes the effects out for code generation.
- Never print the type string: `Diagnostic` turns it into source form, and other output uses `fn_effects::in_source_form`. The same holds for the name of an effect variable: `type_names::shown`.
- Tools: `ir::Program::types_with_effects` has the types as the program writes them, for `aic doc` (`src/docgen.rs`). `aic suggest-effects` counts the calls of function values and of `drop` methods, and an effect variable is no capability there. `aic validate-call` reports `E2016` with the same help as the checker (`push_type_mismatch_at`). `aic synthesize` and `aic testgen` refuse a parameter with a function type, because they cannot make up a function. `src/lsp/effects.rs` and `src/lsp_names.rs` have the hover, the completion, the definition and the rename of effect variables. A changed effect in a function type of a public function is a breaking change for `aic diff --semantic`, as any other changed type.
- Verification: `tests/function_effects_tests.rs`, catalog rows `E2016`, `E2017`, `E2019` and `E2020`, `examples/core/effect_polymorphism.aic` (prints 42 last) and `examples/core/effect_polymorphism_invalid.aic`.

## Hidden Changes of a `Map` or `Set` (#549)

User-facing rules: "Changes of a `Map` or `Set` of the caller" in `docs/reference/memory.md`, and "The effect `change`" in `docs/reference/effects.md`.

**The search (`src/ownership/changes.rs`).** It runs at the end of `ownership::check`, after the summaries.

- Two tables in `src/ownership/intrinsics.rs` start it: `CHANGING_TYPES` names the types, and `CHANGING` the intrinsics that change their first argument (insert, remove and clear of a map). To follow `ByteBuffer` too, add its name there. Nothing else knows the names.
- `Search::solve` finds for each function its `Flows`: the parts of the parameters that it changes, the function values in parameters that it calls, and the parts of parameters in its result. It repeats over the call graph until nothing is new, callees first.
- `ChangeWalker` (`changes/walk.rs`) follows the values of one function. A `Value` is a set of `Origin`s, "the part `at` of this value is the part `path` of that parameter". An assignment ends the old origins, so `n = map.new_map();` makes `n` an own map. A value that has no origin is new.
- Each round of a loop can only add origins. `heads` keeps the last state at the head of each loop, and the variables of a body have the same numbers in each round. Without both, each level of nested loops doubles the work: the test `the_work_for_a_function_has_a_limit` has 60 of them.
- `is_shown` decides about a change: a `RefMut` or `&mut self` on the way, a result with the value, or a parameter that the function takes over (`FnOwnership::takes`). The default body of a trait method gets the error once, in the trait.
- `FnOwnership::changes` keeps the result for the tools. `ParameterMode::changes` (`modes.rs`) shows it in `aic context`, `aic query`, `aic symbols`, `aic doc` and the hover text. The baseline of `std` has it since schema version 5 (`new_changes` in `src/std_policy.rs`), and `aic diff --semantic` has the kind `changes_changed`.

**Contracts.** In a clause, every name from outside has the origin `Source::OutsideOfClause`. A change of one is `E2002`, also when the result has the map. The clauses of `requires`, `ensures`, loop `invariant` and `decreases`, and the invariants of structs (`report_invariants`) are covered.

**The effect `change` (`src/typecheck/change_effect.rs`).** The type of a closure has to say `change` before the ownership pass runs, but only that pass can find it. So a program in which a closure captures a variable that can change is searched after the first check (`ownership::changing_closures`). When the search finds a closure, the program is checked again with the set of these closures. The check of a call can give one more closure the effect, so this repeats until the set stays as it is. A program without such a closure is checked once.

- `effects::CHANGE` is a control effect as `panic` is, but `E1379` keeps it out of the clauses of functions. A call of a value with `change` asks nothing of the named function around it.
- `src/typecheck/effect_mismatch.rs` adds the help that names the captured variable.

**The repair (`changes/repair.rs`).** `lend_changed_parameters` plans the edits for a whole program: the types of the parameters, `*p` in the bodies, `&mut` at the calls, `let mut` at the names. The declarations of a trait method and all of its implementations are one group (`group_of`): all of them change, or none. What has no place to lend is an `Obstacle`, and then the group stays as it is.

- `E1378` has a fix with the edits in the function itself. It is not in `SAFE_FIX_CODES`, because the change can be the mistake. The language server offers the edits of one fix as one action.
- `MIG004` (`src/migration/hidden_changes.rs`) finds the programs in the path, plans over all of them, and checks each one with its edits. When an edit makes a new error, it tries the groups one by one and leaves the ones that fail.

Verification: `tests/map_change_tests.rs`, catalog rows `E1378` and `E1379`, the unit test in `src/std_policy.rs`, `examples/core/changed_maps.aic` (prints 42) and `examples/core/changed_maps_invalid.aic`. The agent tasks `ask-the-stock` and `cache-for-caller` ask for this rule.

## Effects of `drop` Methods (VERIFY-T6, #492)

- Rules: `docs/reference/effects.md` ("Effects of `drop` methods"). A function needs the effects of every written `drop` that can run in it without a panic.
- Order in the driver: check, ownership analysis, then `typecheck::drop_effects::add_drop_effects`. It does nothing in a program whose `drop` methods have no effects (`ownership::has_drop_with_effects`).
- Finding the places: `src/ownership/drop_effects.rs` walks each function with the moves and the summaries of the ownership analysis. `Value` says whether an expression is a new value, a place, or nothing that can end. `Facts` says which `drop` methods and which type parameters a type can have inside, and `remains` leaves out the parts that moved. A change to what the ownership analysis moves, takes over or returns changes the effects too.
- Early exits: `hold` keeps the finished operands of a call or a literal, and `release` ends that. A `?`, `return`, `break` or `continue` in a later operand lets them go (`Ending::EarlyExit`).
- Generic functions: `Ends` has what a function lets go of its type parameters, and a call fills them in (`end_in_call`). `finished` are iterators without a next item, which can be empty (`ends_empty`). `in_methods` are values that only the implementation with a certain `self` type lets go.
- Calls through a trait: the moves of the caller are those of all implementations together, so `left_by` adds what the implementations leave that do not take the argument.
- Contracts: `src/ownership/drop_effects/contracts.rs` walks the clauses with the same code (`in_contract`) and reports `E2002` at once, because no clause of effects allows it. A clause moves nothing, so there are no `moves` for its nodes and a parameter in `[a, b]` stays with its owner. The conditions and measures of loops are in the body, see `src/loop_clauses.rs`. `contract_ends` and `invariant_ends` are the `Ends` of the clauses of generic functions and structs.
- Counting: when each function, closure and function value declares the effects of its places (`DropEffects::are_declared`), the first check stays, and `FirstCheck::add_calls_of` adds the calls of the `drop` methods to it. Otherwise the places go into a second check, because the effects of a closure change its type. This check repeats the result of the first one for each function where nothing changes (`FirstCheck`, `repeat_first_check`). That works only while a function depends on others by their signatures alone, so a program with errors or type holes is checked in full. New state that `check_function` leaves for a later step has to go into `FirstCheck`.
- Speed: `TypesWithDrops` leaves out each function whose types name no type with such a `drop` method, and the body of a loop is walked again only while its state changes (`Walked`). A loop inside of another one starts with the state that it had at its end (`heads`), and `new_root` gives a variable the same number in each walk. A type can also come from an explicit type argument (`call_type_args`).
- Two paths: `Owned::join` keeps what is gone on one path when the variable owns a value on that path only. On the other path it has nothing to let go. So `let mut g = l; if c { g = make(); v = vec.push(v, g); };` needs no effect.
- Errors: `E2001` for a function (`report_drop`), a help line of `E2016` for a closure or a function value (`explain_drops`), `E2018` for a `dyn` value (`check_boxed`), `E2012` for a `total` function.
- Circles: `src/ownership/drop_effects/circles.rs` (`check_drop_circles`) runs in a program without errors that has a `drop` method and, outside of `std`, a `total` function or a `decreases` clause. It does the same search for all written `drop` methods. The search then also has `hidden`: what the end of a `dyn` value or of a closure can run. The calls by name and the ends of values make one graph. A circle through the end of a value is `E2014` in a `total` function and `E4011` with a measure on it, and a `drop` method without `total` is `E2013` in a `total` function. The checker finds the circles of calls alone (`totality::recursive_edges`), and `contracts/measures.rs` compares the measures there. Test: `a_circle_through_a_drop_method_is_found` in `tests/drop_effects_tests.rs`.
- Limits: a function that lets a closure or a `dyn` value go without a call to it needs no effect, and the value `None` of a parameter counts as a full one (`o.unwrap_or(make())`).
- Verification: `tests/drop_effects_tests.rs` (one of the tests compares with a run), catalog row `E2018`, `examples/core/drop_effects.aic` (prints 42 last) and `examples/core/drop_effects_invalid.aic`.

## Capabilities (VERIFY-T11, #497)

- Rules: `docs/reference/effects.md` ("Capabilities"). Decision: `docs/adr/0003-capabilities.md`. A function needs a capability when it uses a function that has it. The declared effects of a function alone ask for nothing.
- Checker: `src/typecheck/capabilities.rs`. While a body is checked, `use_capabilities`, `use_capabilities_of` and `use_capabilities_of_drop` note each use by the symbol of the current function (`capability_uses`): a call, the name of a function as a value, a method through a bound or a `dyn` value, a core trait method, and the end of a value. A closure counts for the function that writes it. A new way to call a function has to note its use there, beside `use_effects`.
- `check_capabilities` runs after all bodies. `Needs` has what each function needs, and carries a missing name on to the callers, so one run shows all errors. `way_to` finds the call path of the message.
- `Declaration::needed_by` says what a use needs: the clause of the function, or the effects of an `extern` function and an intrinsic. A function of `std` may use an intrinsic without the clause. The author decides there, and `tests/std_capabilities.txt` has the decision for each function of `std`. Run `AIC_BLESS=1 cargo test --test capability_tests` after a change and read the difference.
- Helpers of `std` without a clause that would give a program a right, such as `time.own_deadline`, are `pub(crate)`. `std` is a package of its own for that (`module_in_current_package`), so a program gets `E2102`.
- Errors: `E2009`, and `E1108` for an `impl` with more than its trait (`report_more_than_trait`). The fix writes the clause of the function and the one of the trait method. The clause of the trait has what all `impl` blocks need, so the edits of several errors are equal.
- `drop` methods: `are_declared` in `src/typecheck/drop_effects.rs` looks at the clauses too. When they are complete, `add_calls_of` adds the capabilities to the first check.
- `TypecheckOutput::capability_usage` has what each function outside of `std` needs, with the call path. `aic suggest-effects` and the warning `E2030` (`unused_capabilities` in `src/unused_analysis.rs`) read it.
- Other readers of the clause: `aic diff --semantic` has the kind `capabilities_changed` (`src/semantic_diff.rs`), and `aic std-compat` compares the clauses of `std` (`src/std_policy.rs`). `aic synthesize` copies the clause of the spec and adds none.
- `Dir` and `ReadDir`: types and methods in `std/fs.aic`, calls in `src/codegen/generator_fs_dir.rs` (one table), runtime at the end of `src/codegen/runtime/part03.c`. A value is a `FileHandle` whose `FILE*` is the open directory. Every name goes through `aic_rt_dir_openat` or `aic_rt_dir_has`. A new operation must use them too, and `mkdirat`, `unlinkat` and such only with the last part of a name in a directory from `aic_rt_dir_open_parent`.
- `scratch_dir`: the slot of the handle has the `AicScratchDir`, and `aic_rt_fs_file_leave` removes the directory when the last user leaves. `in_scratch` marks the handles below it, which `aic test` allows (`aic_rt_fs_file_refused`).
- Verification of directories: `tests/dir_tests.rs` (each name with each operation, links and directories that another process changes at the same time, ways to forge a value, the end of a scratch directory), `examples/io/scoped_directory.aic` (prints 42) and `examples/io/scoped_directory_invalid.aic`.
- Verification: `tests/capability_tests.rs` (the rule, ways around it, the fixes, the list of `std`), catalog row `E2030`, `examples/core/capability_clause.aic` (prints 42) and `examples/core/capability_clause_invalid.aic`.

## Indexing, List Literals and Std Method Syntax (SYNTAX-T8, #455)

- Language surface: `v[i]`, `m[k]`, `s[i]`, `b[i]`, `[a, b, c]`, and `value.f(args)` on std collections. Rules: `docs/reference/expressions.md`.
- Parser: `base[index]` → `$index(base, index)` and `[a, b]` → `$vec_literal(a, b)` (`ast::INDEX_BUILTIN`, `VEC_LITERAL_BUILTIN`), so every `Call` walker already handles them; the formatter prints them back.
- Checker: `check_index_expr`, `check_vec_literal` and `check_std_method_call` type-check an equivalent std expression built from synthetic nodes (`match vec.get(v, i) { Some(x) => x, None => $index_panic() }`, `vec.push(vec.vec_of(a), b)`, `vec.vec_len(v)`) and record it in `TypecheckOutput::expr_rewrites`; the driver (`apply_expr_rewrites`) substitutes them before codegen, so codegen only adds `$index_panic` (`ast::INDEX_PANIC_BUILTIN`, a structured `index_out_of_bounds` panic).
- Verification: `exec_index_expressions_list_literals_and_std_methods`, `exec_index_out_of_bounds_and_missing_key_panic`, `index_expressions_require_indexable_types_and_imports`, `parses_index_expressions_and_list_literals`, formatter test `index_expressions_and_list_literals_round_trip`, golden `case30_indexing.aic`, `examples/core/indexing.aic`.

## Multi-field and Struct-like Enum Variants (SYNTAX-T4, #454)

- Language surface: `Rect(Int, Int)` and `Move { x: Int, y: Int }` variants, constructed as `Shape::Rect(2, 3)` / `Shape::Move { x: 1, y: 2 }` and matched as `Rect(w, h)` / `Move { x, .. }`. Rules: `docs/reference/pattern-matching.md`.
- Data model (no new IR): a multi-field variant's payload is the tuple of its fields; the parser rewrites `V(a, b)` patterns to `V((a, b))`, and the checker and codegen (`gen_variant_constructor`) accept one argument per tuple element. `type_in_payload` (`src/typecheck/generic_parts.rs`) gives each argument the type of its field: an integer that widens becomes a cast for code generation (`cast_to_integer`). For an enum with a `dyn` field the checker records the type of the whole value. A struct-like variant's fields become the hidden struct `Enum__Variant` (`ast::struct_variant_payload_name`, generic over the enum's parameters) that the parser emits after the enum (`Parser::pending_items`).
- Checker: `struct_variant_for` resolves `Variant { .. }` literals and `struct_variant_pattern` resolves `Variant { .. }` patterns against the payload struct; both are recorded (`TypecheckOutput::variant_struct_inits`, `pattern_rewrites`) and the driver (`apply_struct_variants`) rewrites them to `Variant(Enum__Variant { .. })` before codegen. `user_struct_name` shows `Shape::Move` in field diagnostics; `match_usefulness::render_variant` prints witnesses as `Rect(_, _)` and `Move { .. }`.
- Formatter: prints the variants back in source form and skips the payload structs.
- Verification: `exec_multi_field_and_struct_like_variants` (including nested patterns, generics and JSON round trip), `multi_field_and_struct_like_variants_are_checked`, `parses_multi_field_and_struct_like_variants`, golden `case29_variant_fields.aic`, `examples/core/variant_fields.aic`.

## `if let`, `while let`, `let ... else` and Destructuring `let` (SYNTAX-T5, #452)

- Language surface and rules: `docs/reference/expressions.md`, `docs/reference/statements.md`.
- Parser desugaring (no new IR): `if let P = e {A} else {B}` → `match e { P => {A}, _$if_let_else => {B} }`; `while let P = e {A}` → `loop { match e { P => {A}, _$while_let_end => break } }`; `let P = e else {B};` → a match whose catch-all arm binds `_$let_else` (one binding: `let x = match ..`; several: a `_$let_else_value_N` temporary plus projections); struct patterns in `let` → a `__struct_let_N__Struct` temporary plus field projections. The marker names are `ast::IF_LET_ELSE_BINDING`, `WHILE_LET_END_BINDING`, `LET_ELSE_BINDING` and `LET_ELSE_TMP_PREFIX` (`_$` cannot be written in source, and the leading `_` keeps unused-variable analysis quiet).
- Checker: `desugared_arm_kind` recognizes the marker arms to require a diverging let-else block (`E1302`) and to explain an always-matching pattern (`E1251`) or a missing `else` (`E1220`); `let_pattern_fits` checks the pattern of a destructuring `let` with `check_pattern`, as a `match` arm (`E1242`, `E1245`). The parser keeps that pattern on the `let` of the first temporary (`Stmt::Let::pattern`), because the projections after it show neither a left out field nor one that is `_`. The parser rejects a literal or an or-pattern in a plain `let` (`E1110`).
- A plain `let` with a `V(x)` in it: the parser does not know whether `V` is the one form of a struct or one of several variants, so it makes a `match` with one arm (`Parser::expand_let_match`), and `Checker::report_missing_match_patterns` reports `E1110`. The span of the arm is the one of the whole statement, by which `ast::is_let_match` knows the `match`. The matched value is `{ let _$let_whole = e; _$let_whole }` (`ast::LET_WHOLE_BINDING`): the block takes the value, so the parts without a name are released with the statement, as for `let P { a, .. } = e;`.
- `ast::let_match_pattern` gives the pattern of such a `let` and of a `let ... else`, for renames (`src/lsp_names.rs`) and unused variables (`src/unused_analysis.rs`).
- Formatter: `if_let_parts`, `while_let_parts`, `let_else_group` and the generalized `tuple_let_group` print the sugar back from IR (with or without source text).
- Verification: `exec_if_let_while_let_let_else_and_struct_destructuring`, `pattern_lets_are_checked`, parser tests `desugars_if_let_while_let_and_let_else` and `destructures_structs_in_let_and_rejects_refutable_patterns`, formatter test `pattern_lets_keep_their_sugar`, golden `case28_pattern_lets.aic`, `examples/core/pattern_lets.aic`.

## Bare and Qualified Unit Variants (SYNTAX-T7, #451)

- Language surface: unit variants as values (`Red`, `Color::Red`, `None`, `Option::None`), qualified constructor calls (`Color::Blue(3)`, `Option::Some(x)`, `Result::Ok(v)`), and qualified patterns (`Color::Red =>`, `Option::Some(x) =>`).
- Checker: `unit_variant_callee` resolves a value name the scope does not bind; the `Var` is checked as a zero-argument constructor call and recorded in `TypecheckOutput::variant_callees`. Qualified calls filter `find_variants` by enum (`split_variant_path`); `builtin_variant_constructor` maps `Option::`/`Result::` names to the builtins. Qualified patterns must name the scrutinee's enum (`E1245`).
- Driver: `apply_variant_callees` (using `ir::visit_exprs_mut`) rewrites those `Var`s into constructor calls before codegen; `gen_variant_constructor` filters candidates by the qualifier.
- Formatter: prints `None()` as `None`, and its verifier treats the two as the same program.
- Verification: `exec_bare_and_qualified_unit_variants`, `bare_and_qualified_unit_variants_resolve`, `parses_qualified_variant_patterns_and_values`, golden `case27_unit_variants.aic`, `examples/core/unit_variants.aic`, and the README examples.

## Block Expressions and `if` Without `else` (SYNTAX-T3, #450)

- Language surface: `{ stmts; tail }` as an expression, `if cond { ... }` without `else`, block bodies in match arms (the arm comma is then optional), and block-like statements without `;`. Rules: `docs/reference/expressions.md`, `docs/reference/statements.md`.
- Data model: `ast::ExprKind::Block` / `ir::ExprKind::Block { block }`; every walker that visits `UnsafeBlock` visits `Block` the same way, without the unsafe context. `if` without `else` is an `If` whose else block is empty and zero-width (`else_block.span.start == else_block.span.end`); the checker uses that to explain `E1220`, and `aic fmt` omits the `else`.
- Parser: `parse_primary` accepts `{`; `is_block_like` decides when a statement may omit `;` and a match arm its comma.
- Verification: `tests/execution_tests.rs` (`exec_block_expressions_and_if_without_else`), `src/parser.rs` and `src/typecheck.rs` unit tests, golden `tests/golden/case26_block_expressions.aic`, `examples/core/block_expressions.aic`, and `examples/io/signal_shutdown.aic` in `make examples-check`.

## Compound Assignment (SYNTAX-T2, #449)

- Language surface: `+=`, `-=`, `*=`, `/=`, `%=` alongside the bitwise `&=`, `|=`, `^=`, `<<=`, `>>=`, `>>>=`, on any assignment place (`x`, `p.a.b`, `t.0`, `v[i]`, `items[i].qty`).
- Data model: the parser no longer desugars compound assignment. `ast::Stmt::Assign.op` / `ir::Stmt::Assign.op` hold the operator and `expr` is the right operand, so `aic fmt` prints the compound form and indexed places need no expression for the element read.
- Checker: the stored value is typed with `check_binary(op, place, rhs)`; a compound assignment reads the root, so it is checked for use after move.
- Codegen (`gen_place_assign` in `src/codegen/generator_place.rs`): evaluates the right-hand side, reads the place (`read_place`, which panics on an out-of-range `Vec` index), applies `gen_binary`, and rebuilds the place.
- Verification: `tests/execution_tests.rs` (`exec_compound_assignment_*`), `src/typecheck.rs` (`compound_assignment_is_type_checked`), `src/parser.rs` (`parses_every_compound_assignment_operator`), golden `tests/golden/case25_place_assignment.aic`, REPL test in `tests/e7_cli_tests.rs`.

## Connectivity Primitive: Bitwise Operators (CONN-T1)

- Language surface:
  - Binary: `&`, `|`, `^`, `<<`, `>>`, `>>>`
  - Unary: `~`
  - Compound assignment: `&=`, `|=`, `^=`, `<<=`, `>>=`, `>>>=` (arithmetic `+=` and friends: see SYNTAX-T2 below)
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
  - `examples/data/bitwise_protocol.aic`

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

## Connectivity Binary Protocol Buffer (CONN-T5)

- Module surface:
  - `std/buffer.aic`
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
  - `examples/data/binary_protocol.aic`
  - `scripts/ci/examples.sh` includes the example in both `check` and `run` gates

## Verification Gate Blocking (EPIC-QV #63)

- Required gate command:
  - `make test-e8`
- Release-blocking chain:
  - `.github/workflows/release.yml` `release-preflight` runs `make ci`.
  - `make ci` runs `check`.
  - `check` includes `test-e8`.
- Continuous fuzz validation:
  - `.github/workflows/nightly-fuzz.yml` runs `make test-e8-nightly-fuzz`.
- Evidence artifacts:
  - `target/e8/perf-report.json`
  - `target/e8/perf-report-*.json`
  - `target/e8/perf-trend-*.json`
  - `target/e8/nightly-fuzz-report.json`
- Verification examples:
  - `examples/verify/qv_contract_proof_fail.aic`
  - `examples/verify/qv_contract_proof_fixed.aic`
  - `examples/verify/file_protocol.aic`
  - `examples/verify/file_protocol_invalid.aic`

## Operations Gate Blocking (EPIC-OPS #64)

- Release preflight workflow:
  - `.github/workflows/release.yml` runs `release-preflight` before build/publish.
  - `release-preflight` runs `make ci` + policy/LTS/security checks.
- Security workflow:
  - `.github/workflows/security.yml` runs `make security-audit`, policy/LTS checks, and `make repro-check`.
- Primary OPS commands:
  - `make test-e9`
  - `make security-audit`
  - `make repro-check`
  - `make release-preflight`
- OPS examples:
  - `examples/ops/migration_v1_to_v2/`
  - `examples/ops/observability_demo/`
  - `examples/ops/sandbox_profiles/`

## Struct Default Fields (ERGO-T5 #171)

- Parser/IR support `field: Type = expr` in struct declarations.
- Typechecker enforces compile-time-evaluable defaults and validates default type compatibility.
- Struct literals may omit fields that define defaults; non-default fields remain required.
- Builder synthesizes `TypeName::default()` for structs where all fields declare defaults.
- LLVM codegen materializes omitted fields from evaluated default expressions.
- Example: `examples/core/struct_defaults.aic`.

## Char Type and std.char (ERGO-T3 #169)

- `Char` is a primitive Unicode scalar value lowered to LLVM `i32`.
- Lexer/parser accept single-quoted literals (for example `'a'`, `'😀'`, and escapes).
- `std/char.aic` exposes runtime-backed APIs:
  - `is_digit(c: Char) -> Bool`
  - `is_alpha(c: Char) -> Bool`
  - `is_whitespace(c: Char) -> Bool`
  - `char_to_int(c: Char) -> Int`
  - `int_to_char(n: Int) -> Option[Char]`
  - `chars(s: String) -> Vec[Char]`
  - `from_chars(cs: Vec[Char]) -> String`
- JSON serde support encodes `Char` as integer codepoints and rejects invalid scalar values on decode.
- Reference example: `examples/data/char_ops.aic` (wired into `scripts/ci/examples.sh` check/run sets).


## Visibility Modifiers and Access Control (ERGO-T1 #167)

- Parser/AST/IR support `pub`, `pub(crate)`, and `priv` on `fn`, `struct`, `enum`, `trait`, and `impl`, plus field-level visibility on structs.
- Default visibility is private, so cross-module access now requires explicit `pub` or `pub(crate)`.
- Resolver stores per-module visibility metadata and exports only non-private symbols for imported-module lookup.
- Typechecker rejects cross-module access to private symbols and emits `E2102` with actionable `pub` guidance.
- User-authored direct intrinsic calls (`aic_*`) are rejected as private runtime implementation details; compiler-generated intrinsic lowering paths remain valid.
- Reference example: `examples/core/visibility_modifiers_demo` (wired into `scripts/ci/examples.sh` check/run sets).

### `pub(crate)` Package Boundary (CORR-T15, #505)

- `package_loader` assigns every loaded non-std module to a package: `PackageLoadResult::module_packages` (module name -> package name). `package_names` collects the project root and every dependency root (`DependencyContext` roots and source roots), deepest first, and `Loader::package_for_file` picks the deepest root that contains the file. Packages are named by `[package] name` (directory name without `aic.toml`; `name (path)` when two roots share a name). A project without `aic.toml` is one package. Std modules are not listed, so they stay exempt.
- `driver` passes the map to `resolver::resolve_with_package_context`, which stores it in `Resolution::module_packages` (empty for programs not loaded as a package, so `typecheck::check` on one program sees one package).
- `typecheck`: `visibility_allows_cross_module_access(owner_module, visibility)` allows `pub` everywhere and `pub(crate)` only when `module_in_current_package(owner_module)`; `function_is_accessible_from_current` and `field_is_accessible_from_current` use it, so every existing lookup (`visible_struct_candidates`, `visible_enum_candidates`, `find_variants`, call resolution, field access) hides a `pub(crate)` item of another package. `crate_item_outside_package` detects that case and `crate_boundary_diagnostic` builds the `E2102` message (``<kind> '<module>.<item>' is `pub(crate)` in package '<owner>' and not accessible from package '<current>'``).
- Where a hidden item would otherwise surface as "unknown": `report_crate_hidden_type` before `E1228`/`E1224` (type names, struct literals), `report_crate_hidden_variant` before `E1208`/`E1218` and in variant patterns, `report_crate_hidden_trait` for generic bounds, trait `impl` headers, `dyn` types and trait-impl method calls (`Checker::impl_method_traits`). Calls that resolve through the program-wide signature (methods `value.m()`, `Type::m(value)`) check the target's module by symbol (`function_module_by_symbol`).
- Private items of another module use the same functions. The new ones are in `src/typecheck/hidden_items.rs`: `hidden_item_diagnostic` writes the message for both cases. `report_hidden_method` checks a method where it is called or used as a value: an own method by its modifier, a method of a trait `impl` by the trait. `report_hidden_type_of_value` covers a value of a hidden type that a public function returns (field access, assignment to a field, struct pattern), so it searches all modules and not only the imported ones.
- Tests: `tests/unit_tests.rs` (`unit_pub_crate_items_work_inside_their_package`, `unit_pub_crate_items_report_e2102_from_other_packages`, `unit_pub_crate_boundary_keeps_same_named_items_of_the_using_package`, `unit_pub_crate_without_manifest_spans_every_project_module`, `unit_private_items_report_e2102_from_other_modules`, `unit_private_items_do_not_stop_public_uses`), `src/package_loader.rs` (`maps_each_loaded_module_to_its_package`, `project_without_manifest_is_one_package`). Example: `examples/core/pub_crate_boundary/` (`app` runs and prints 42; `app_invalid` fails with `E2102`).

### Imports That Share a Last Segment (SYNTAX-T18, #517)

- Before #517, `resolver::resolve_with_package_context` reported `E2104` (`ambiguous import alias 'util': multiple imports share this tail segment`) at the program span for every alias in `ambiguous_import_aliases`, so `import a.util; import b.util;` failed `aic check` even when every call used the full path or nothing was used. The resolver no longer reports it; `alias_maps_for_imports` still drops a shared alias from `import_aliases` / `module_import_aliases` and records it in `ambiguous_import_aliases` / `module_ambiguous_import_aliases` (per module).
- `typecheck`: `resolve_qualifier_module` tries the last-segment alias only when `alias_is_ambiguous` is false, then the full path, so `a.util` and `b.util` resolve and a one-segment qualifier that is itself an imported module (`import util;` next to `import a.util;`) names that module. `is_module_qualified_callee` also treats a shared alias (not shadowed by a local) as a module qualifier, so `util.one()` reaches the qualified-call branch of `check_expr`, which reports `E2104` through `ambiguous_module_alias_diagnostic` when `ambiguous_alias_modules` (the current module's imports ending in the alias) is not empty. The help names the one module that declares the called function and adds a `SuggestedFix` replacing the alias with that module's path; otherwise it lists the full paths. The `FieldAccess` branch reports the same `E2104` for a shared alias used as a value (`util.one`).
- Code generation needed no change: `is_module_qualified_callee` in `src/codegen/generator_core.rs` matches full paths against `program.imports`, and `gen_call` follows the checker's `symbol`, so same-named functions (`a.util.same()`, `b.util.same()`, also `std.vec` next to a user `app.vec`) reach their own module. Effects and capabilities follow the call's own module.
- Not changed: module-qualified function values (`let f = a.util.one;`, also `util.one` with a single import) are still `E1208`.
- Tests: `src/resolver.rs` (`imports_sharing_a_last_segment_are_not_a_diagnostic`, `shared_last_segment_is_tracked_per_module`); `tests/unit_tests.rs` (`unit_imports_sharing_a_last_segment_resolve_by_full_path`, `unit_shared_import_alias_reports_e2104_where_used`, `unit_shared_import_alias_is_reported_in_the_module_that_uses_it`); `tests/check_build_parity_tests.rs` (`imports_sharing_a_last_segment_build_through_full_paths`); `tests/execution_tests.rs` (`exec_imports_sharing_a_last_segment_call_each_module_by_full_path`). Example: `examples/core/shared_import_tails/` (runs and prints 42; `main_invalid.aic` fails with `E2104`).

### Equal Type Names

- The IR, the checker, the ownership passes and the code generator find a type by its short name. Two modules can declare the same name, and a program can declare a name that the compiler knows (`Task`, `FileHandle`, `Box`). Before `src/type_names.rs`, one of them stood for the other in some passes: a struct with a `drop` method could lose it, and a value could be read with the layout of another type.
- `type_names::separate` runs in `src/driver.rs` before the IR builder. It gives each type, trait and constant of the program that shares its name with another module, and each type with a name that the compiler knows, a name of its own, and replaces the name everywhere it is written. Types of `std` keep their names. It returns `None` when nothing has to change, so such a program has the same IR as before. `FrontendOutput::ast` always keeps the names of the source.
- A path such as `a.util.Id` is one name with dots in the AST (`TypeKind::Named`, `StructInit`, patterns, bounds, `Var("a.util.Id::new")`). The pass finds the module as a call does and puts the name of the declaration there, so no later pass sees a path. A declaration that a path names always gets a name of its own (`Names::wanted`, a second run of the pass), so that a type parameter or a variable with the same name cannot stand for it. `util.LIMIT` and `util.Meters(5)` are field accesses in the AST; `Names::value_of_module` finds them. The path of a function as a value (`let f = a.util.add;`) stays: `Checker::type_of_module_member` (`src/typecheck/module_values.rs`) checks it, `value_symbols` has the function, and the expression becomes `Var("a.util.add")`, which no local name can hide. A path that names nothing stays, and `Checker::unknown_in_module` reports it.
- The new name is the old one, then the module between letters that the lexer does not accept (`U+01C0`, `U+01C1` for a dot, `U+01C2`). These are letters, so text that is split into words keeps the name in one piece: use `char::is_alphanumeric` and not the ASCII functions where a type is split. The module part is empty when no other loaded type has the name. In LLVM, `mangle` writes `$` for each of the letters.
- Nobody should see these letters. `Diagnostic` replaces them in messages, labels, helps and fixes. A tool that prints names from the IR has to call `shown` (`a.util.Id`), `shown_in` (the types of one module without it) or `written` (`Id`) itself. `tests/type_name_tests.rs` searches the output of the tools.
- A name of a tuple struct or a unit struct can also be one of a variant (`Meters(5)`, `Origin`). The pass leaves it, and `Checker::struct_meant_by` finds the type.
- When the compiler starts to know another type of `std` by its name, add the name to `KNOWN_TYPES`, or to `HANDLE_TYPES` or `COUNTED_TYPES` in `src/ownership.rs`. A test compares the lists with the source of the compiler.
- `Name::default()`, which the IR builder adds for a struct whose fields all have a default, comes after all items of the program. `ir_builder::add_modules_of_default_functions` adds the modules of these functions, because the module of an item is found by its index.
- Tests: `tests/type_name_tests.rs`. Example: `examples/core/equal_type_names/` (`main_invalid.aic` fails with `E2104`).

### Relative Entry Paths and the Project Root (REL-T10, #521)

- `src/project_root.rs` holds the only search for `aic.toml`. `find_project_root(path)` returns the nearest directory at or above a file or directory that holds the manifest, or the path's own directory; `find_manifest_root` returns `None` instead. Do not walk `Path::parent` for this elsewhere: `Path::parent` turns `src` into an empty path and stops, and turns `../..` into `..`.
- Before #521 the loader, driver, CLI, daemon, language server, symbol index and both test runners each had a copy of that walk. A relative path stopped at the working directory, so `aic check main.aic` inside `src/` found no project. For `src/main.aic` the root was found as an empty path, which cannot be opened: the project index was empty (`E2100`), the workspace manifest was not found, and an unchanged `aic.lock` was reported as drift (`E2106`).
- Order: the path as written (made relative to the working directory, `..` followed as the file system does), then the real path with symlinks resolved. The written path comes first so that an absolute path through a symlink finds the same project as before #521.
- The result keeps the written form (`..` for `main.aic` inside `src/`), so no absolute path enters JSON output or linker arguments. It is empty for `src/main.aic`; open it through `project_dir`, which maps an empty root to `.`.
- Message paths: `package_workflow::message_path` prints real paths, except for an empty root, where files of the project are printed relative to it (`aic.lock`, `aic.toml:2`, `deps/util`). This keeps the path form each invocation had before. The one change is `E2108` without a lockfile for `src/main.aic`, which printed an empty file name and now prints `.`.
- `aic lock` keeps a directory that holds `aic.workspace.toml` as its root, also when the workspace lies inside another project.
- Tests: `src/project_root.rs`; `tests/e7_cli_tests.rs` (`every_entry_path_form_finds_the_project_root`, `commands_with_an_entry_path_find_the_project_root_from_any_directory`, `relative_entry_paths_keep_the_path_form_of_diagnostics`, `entry_paths_outside_a_project_and_missing_entries_are_unchanged`, `workspace_members_are_found_from_a_subdirectory`, `symlinked_entry_paths_use_the_written_path_before_the_real_one`, `daemon_tracks_project_files_for_a_relative_entry_path`).
- Example: `examples/core/relative_entry_paths/`. `scripts/ci/examples.sh` checks and runs it from the project directory, `src/` and `lib/` (`expect_relative_entry_paths`).

## Template Literals (ERGO-T2 #168)

- Lexer accepts prefixed template strings: `f"..."` and `$"..."`.
- Parser supports interpolation segments with nested expressions: `{expr}`.
- `src/lexer/templates.rs` finds the end of an f-string and the ends of its expressions (#525). `Scan` is the only code that knows this rule. The lexer uses it for the end of the token, `Parser::parse_template_literal` for each `}` (`end_of_expression`), rename for the names in the expressions (`tokens_in_template`), and `tests/grammar_conformance_tests.rs` for the expressions of the corpus (`template_expressions`). It keeps a list of open parts (text or code) and does not recurse. A string, char, raw or multiline string, comment, label or nested f-string in the code is skipped as a whole.
- In an expression, `\"` can start and end a string or an f-string. `lex_template_expression` is the lexer with this rule; `lex` reports `\"` as `E0001`. So a pass that lexes the text between the braces must use `lex_template_expression`. The text of the token starts at `template_text_start`, because the quotes of a nested f-string can have two characters.
- The scan reports a form without support as `E1001` with its own help. After most of them it still finds the end of the f-string, and the token becomes an empty string: the code behind it gets no error. When the scan cannot find the end, the first quote of the line that is not `\"` ends the f-string. Without such a quote it is `E0006`.
- The text scanners of `aic synthesize` (`find_spec_body_start`, `find_matching_brace`, `strip_line_comment`) and of the fix for a missing effect (`Checker::own_text`) use the lexer, so a quote or a brace in a char, a string or an f-string does not end a clause.
- Verification for #525: `lexer::templates::tests`, formatter test `f_strings_with_quotes_in_their_expressions_round_trip`, rename test `a_rename_of_a_variable_stays_in_its_scope`, `synthesize::tests::a_bracket_in_a_literal_or_in_a_comment_ends_no_spec`, `exec_fstring_expressions_have_quotes_and_braces_of_their_own`, `examples/core/fstring_expressions.aic`.
- Escaped braces are supported via either `{{`/`}}` or `\{`/`\}`.
- Parser/IR preserve template literals as explicit expression nodes.
- A dedicated template-lowering compiler phase (`src/template_lowering.rs`, run by `codegen::emit_llvm_with_resolution_and_options`) rewrites each interpolated template literal to `$template_format(template, arg0, arg1, ...)` (`ast::TEMPLATE_FORMAT_BUILTIN`), keeping the literal's node id. A literal without interpolations becomes a plain string.
- Typechecking accepts `String`, integer, float, `Bool` and `Char` values; it wraps each non-`String` one in `$display` (`ast::DISPLAY_BUILTIN`, an `expr_rewrites` entry), so every `$template_format` argument after the template is a `String`. A type of the program needs an `impl Display`; other types are `E1204`.
- Reference example: `examples/data/template_literals.aic` (wired into `scripts/ci/examples.sh` check/run sets).

### f-strings Without `std.string` (PARITY-T6, #507)

- Before #507 the lowering produced `aic_string_format_intrinsic(template, aic_vec_push_intrinsic(aic_vec_of_intrinsic(a0), a1))`. Code generation lowers those calls only when the declaring std modules are loaded: without `std.vec`, `gen_vec_of_call` could not name `Vec[String]` (`parse_type_repr` returns `None` with no diagnostic), and without `std.string`, `sig_matches_shape` failed for `format` (`E5012`). A file that imported neither (or only `std.vec`) passed `aic check`, and then an unannotated `let g = f"..."` lost its binding (`E5001` at the next use), while a tail or annotated `let` built and silently produced an empty string.
- Now `gen_call` (`src/codegen/generator_core.rs`) sends `$template_format` to `gen_template_format_call` (`src/codegen/generator_string_math.rs`). It lowers the template and each argument (`String`, else `E5011` as an internal backstop), stores the arguments in a `[N x { i8*, i64, i64 }]` array and calls `aic_rt_string_format` with it (the C side reads it as `AicString[N]`, like a `Vec[String]` buffer). It needs no std declaration. The array and the out slots come from `alloc_entry_slot_llvm` (new; `alloc_entry_slot` delegates to it), so they live in the entry block and an f-string in a loop does not grow the stack.
- The `let` arm of `gen_block_with_expected_tail` reports `E5038` at the `let` when its initializer returns no value, did not diverge (`fctx.terminated`) and added no diagnostic. Before, that case dropped the binding or stored a default value with nothing reported. `E5038` is an internal backstop: no checked program reaches it.
- Unchanged: the placeholder text (`{0}`, `{1}`) and `aic_rt_string_format`, so output is the same as before for files that imported `std.string`.
- A literal brace is doubled in the `template` of a `TemplateLiteral`, as in the source: `f"{{0}}-{a}"` has the template `{{0}}-{0}`. `ast::template_texts` splits a template into its literal texts; the renderers and the lowering use it. The runtime function has no such rule, because `string.format` shares it: a literal `{` in front of a digit goes to it as one more argument (`$template_format("{1}0}-{0}", a, "{")`). Before, the literal `{0}` was replaced by the first argument. Tests: `template_lowering::tests::literal_braces_do_not_become_placeholders`, `exec_fstrings_keep_literal_braces_with_digits`.
- Verification: `template_lowering::tests` (`lowers_template_literal_to_template_format_builtin`, `lowers_template_literals_in_let_initializers_and_closures`), `codegen::tests` (`template_literal_lowers_without_std_string_or_vec`, `let_whose_initializer_fails_silently_reports_e5038_at_the_let`, `let_whose_initializer_reports_its_own_error_gets_no_e5038`), `tests/execution_tests.rs` (`exec_fstring_forms_build_and_run_without_std_string`, `exec_fstring_let_builds_as_object_artifact_without_std_string`: no imports and only `import std.vec;`, exe and obj), `tests/check_build_parity_tests.rs` (`fstrings_build_whatever_the_file_imports`, `fstrings_still_reject_values_they_cannot_show`), `examples/core/fstring_without_imports.aic`.

### Skeletons With a Value of Each Type (CALC-T2, #524)

- `src/default_values.rs` has the first value of each type of the language and of `std`: `default_value(ty, of_program)`. The names and kinds of the number types come from `const_eval::NumKind`, so a new number type needs no entry. `STD_VALUES` lists the types of `std`, their module and the call. `aic scaffold` (`src/scaffold.rs`) parses the return type and uses it with no types of the program. `aic synthesize` (`src/synthesize.rs`) passes `value_of_project_type`, which knows structs of each form, enums, refinement types and aliases.
- `TypeIndex::integer_at` finds the integer type that a `requires` bound compares. `build_generated_tests` drops a bound whose values do not fit into it.
- `foreign_primitive_type_name` gives the name for `I32` or `U8`: the old table accepted these, although the compiler does not know them.
- Tests: `tests/skeleton_tests.rs` reads the primitive types from `docs/reference/types.md`, so a type that is added there is tested too. Example: `examples/e7/spec_first`.

### Contracts in `aic synthesize` (CALC-T7, #529)

- The function artifact always has both clauses of the spec as they are written. Only the self-contained tests can lose a part of them.
- `src/synthesize/clauses.rs` decides what the tests keep. `Facts` evaluates an expression with the first values of the parameters and gives `None` for each name and form that a file with only the function and its types does not have. `keep` splits a clause at `&&` and leaves out what is not `Some(true)`.
- `Bodies` has the possible bodies: the other side of `result == e`, the bound of `result >= e`, a value from the literals that `result` and its fields are compared with, and the first value of the type. `best` takes the one that fulfills the most parts.
- `positive_overrides` takes a value that fulfills all bounds of one parameter (`x > 3 && x != 4` gives 5), also for the `invariant` of a struct.
- Tests: `the_function_keeps_its_contract_and_the_tests_what_they_can_check` in `tests/skeleton_tests.rs`.

### Spec Tests That Call the Project (CALC-T8, #530)

- `src/synthesize/project.rs` writes the tests that import the function of the project. `function_of` finds the function by its name, and by its signature when several files have the name. `tests` gives the file or the reason why there is none. `attr_test_runner::check_test_file` checks each file before it is used, so an import or a private name that does not work gives the self-contained form and not a broken file.
- The file has imports for the modules of the function and of the types in the signature. When the front end reports an error, `tests` tries again with the imports of the file of the function, because a clause can use them.
- The values are those of the self-contained tests when they fulfill all of `requires` (`cases_of_bounds`). For other clauses `searched_cases` checks a function with the same `requires` clause and gives it to `testgen::contract_arguments`, the search of `aic testgen`.
- `testgen::emit` writes a file for `--emit-dir` of both commands.
- Generated files have the modules `generated.testgen.*` and `generated.synthesize.*`. `is_generated_module` leaves them out of the type index.
- Tests: `the_tests_of_a_spec_call_the_function_of_the_project` and `a_written_function_is_not_replaced` in `tests/skeleton_tests.rs`. Example: `examples/e7/spec_first`.

### Functions of `std.math` (CALC-T5, #527)

- `math.name(x)` in `std/math.aic` calls the intrinsic `aic_math_name_intrinsic`, and this one calls `aic_rt_math_name` in `src/codegen/runtime/part02.c`. The functions that take and return only floats need no arm of their own: `gen_math_float_call` (`src/codegen/generator_string_math.rs`) makes the name for the runtime. A new one needs its name there, a declaration in `src/codegen/generator_core.rs`, two entries in `src/codegen/mod.rs`, the C function, and `docs/std-api-baseline.json`.
- `min`, `max`, `min_float` and `max_float` are instructions of LLVM and no calls (#566). `min_float` and `max_float` use compares and selects: `llvm.minnum` becomes a call of `fmin` for WebAssembly, and it does not say which zero is the smaller one.
- `is_nan` and `is_infinite` are written in AICore. The help of `E1230` for `%` with two floats names `math.rem`.
- Tests: `exec_math_float_functions_equal_the_ones_of_the_system` in `tests/execution_tests.rs` compares about 1,000 results with the ones of Rust, for NaN, the infinities, `-0.0` and the limits too. Page for users: `docs/std-api/math.md`. Example: `examples/data/math_functions.aic`.

### Integer Width in Type Arguments (PARITY-T7, #508)

- Before #508, `types_compatible_with_dyn` and the free `type_compatible` (`src/typecheck.rs`) compared type arguments with the same lossless widening rule as values, so `Vec[UInt8]` passed `aic check` where `Vec[Int]` was expected, and code generation, which compares lowered types exactly, failed (`E5014` for an argument, `E5007` for a `let` or assignment, `E5004` for a field, `E5035` for a closure result). Generic inference (`infer_generic_bindings`) also merged two integer bindings of one parameter with `merge_types`, which gave a hole (`<?>`): `both(ints, bytes)` and `pick(n, small)` passed the checker and failed with `E5012` (no instance).
- Type arguments are now invariant in their integer width: `type_argument_compatible` (method and free function) requires `integer_kinds_match_exact` for two integer arguments and recurses otherwise. Lossless widening stays for values. The `Option[`/`Result[`/`Async[` shortcut that accepted any pair once either side held a hole is gone; a hole still matches any argument, and the other arguments are compared (`Result[Vec[UInt8], <?>]` from `Ok(bytes)` is not a `Result[Vec[Int], String]`).
- `infer_generic_bindings` delegates to `infer_generic_bindings_at`, which knows whether it is inside a type argument. The first binding of a parameter wins. A later integer of another width is accepted only at a value position (`b: T`) and only when it widens losslessly into the binding; the binding stays (no `merge_types` hole). Inside a type argument the width must match. Code generation's on-demand instantiation (`collect_on_demand_instance_candidate`) binds in the same order, and now also accepts an argument that widens losslessly into its parameter (`integer_value_widens_losslessly`, `src/codegen/mod.rs`); the call site already converts it with `coerce_value_to_expected`.
- Constructors take the context's type argument when the payload widens into it. `Some`, `Ok` and `Err` check the payload against the expected `Option`/`Result` argument (`expected_builtin_payload`, also inside `Async`) and `builtin_constructor_payload_type` returns the expected argument when the payload is a narrower integer, so `let o: Option[Int] = Some(small)` is `Option[Int]` and `Some(7)` under `Option[UInt8]` is `Option[UInt8]`. User enum constructors bind from the expected type first (`enum_constructor_contextual_bindings`) and fall back to the payload's own type when it does not fit, so the context reports the mismatch as before. Code generation already lowered these constructors with the expected type.
- Struct literals: `gen_struct_init` (`src/codegen/generator_control_flow.rs`) converts an integer field value that widens losslessly into its field type (`widen_integer_field_value`) instead of reporting `E5004`, and binds a generic struct's parameters in the literal's field order, like the checker, so `Pair { b: big, a: small }` is `Pair[Int]` in both. Tuple elements are type arguments and are not converted: `take((small, 3))` for `(Int, Int)` is `E1214`.
- Diagnostics: `push_type_mismatch` adds a help line to `E1202`, `E1204`, `E1214` (call and method arguments), `E1226`, `E1269` and `E1281` when `type_argument_width_mismatch` finds that the two types differ only in the integer width of type arguments. No new diagnostic codes.
- Tests: `typecheck::type_argument_width_tests` (one test per position, the help line, scalar and constructor widening, inference order), `tests/check_build_parity_tests.rs` (`integer_width_in_type_arguments_fails_check`, `integer_values_widen_where_the_type_argument_is_fixed`), `tests/execution_tests.rs` (`exec_integer_values_widen_into_fixed_type_arguments`). Examples: `examples/core/integer_width_type_arguments.aic` (runs, prints 42) and `examples/core/integer_width_type_arguments_invalid.aic` (`E1202`, `E1204`, `E1214`, `E1226`).

### Literal and Narrow Integer Arguments to Builtin Lowerings (PARITY-T8, #509)

- Before #509, a std call that code generation lowers directly (a `gen_*_builtin_call` lowering, reached through the std wrapper's name or `qualified_builtin_intrinsic`) generated each argument with `gen_expr`, that is with no expected type, and then compared its type exactly with the parameter. The checker types an unsuffixed literal from the parameter (`check_int_literal_expr`), so `buffer.buf_write_u8(buf, 1)` passed `aic check` and failed `aic build` with `E5011` (`aic_buffer_write_u8_intrinsic expects UInt8 value`), as did `-2`, `1 + 2` and `(1)` for any fixed-width writer and the `buf_patch_*` values. A narrower integer the checker widens into the parameter failed the same way in every builtin family: `print_int(small)`, `string.repeat(s, n)`, `vec.get(v, idx)` and `buffer.new_buffer(cap)` with a `UInt8`/`UInt16` value. A user function's argument was lowered with the parameter type and `coerce_value_to_expected`, so it built.
- `gen_call` (`src/codegen/generator_core.rs`) now records the numeric parameter type of each argument (`record_builtin_call_arg_types`) in `Generator::builtin_call_arg_types`, keyed by the argument's node, for the duration of the call, unless the checker resolved the call to a user function. The parameter types come from the callee's signature (`fn_sigs_by_symbol`, or `fn_sig(name)` for an unresolved call) or, for a generic std function, from `generic_fn_numeric_params`: the parameters spelled as a numeric primitive (`index: Int` in `vec.get[T]`), collected in `collect_function_sig_item`. A resolved generic callee never falls back to another function's signature by bare name.
- `gen_expr_with_expected`, called without an expected type for a recorded node, removes the entry and calls `gen_builtin_call_arg`: the parameter type is the expected type unless the checker recorded the argument's own type (`expr_type_hints`), as for a user call, and an integer that widens losslessly into the parameter (`integer_value_widens_losslessly`) is converted. Any other value is returned unchanged, so each builtin still reports a real mismatch. Floats are not widened, because the checker does not widen `Float32` to `Float` either.
- Unary `-` passes a signed integer or float expected type to its operand, so `-2` under `Int16` is an `Int16` constant (`negated_int_literal_repr` keeps `-32768` exact) instead of a truncated `Int`. `~` does not: the checker types `~0` as `Int` whatever the context.
- The checker is unchanged: a literal out of the parameter's range is `E1204` and an `Int` value for a fixed-width parameter is `E1214`, as before. The other std functions with a fixed-width parameter (`bytes.find_byte`, `env.exit`, `net.tcp_set_keepalive_*_u32`) run as std code, because their signatures do not match a builtin lowering (`sig_matches_shape` expects `Int`), and already built. No new diagnostic codes.
- Tests: `tests/execution_tests.rs` (`exec_untyped_literals_reach_fixed_width_buffer_writers`, `exec_untyped_literals_reach_buffer_patch_writers`, `exec_narrow_integers_widen_into_builtin_parameters`, `exec_untyped_literals_reach_fixed_width_std_wrappers`), `tests/check_build_parity_tests.rs` (`literals_and_narrow_integers_at_builtin_calls_build`, `literals_out_of_range_for_builtin_parameters_fail_check`). Example: `examples/data/buffer_untyped_literals.aic` (runs, prints 42).

### `()` Values in Slots (PARITY-T9, #510)

- Before #510, `llvm_type(&LType::Unit)` (`src/codegen/mod.rs`) is `void`, and code generation used it for every position. LLVM allows `void` only as a function result, so a `()` local (`alloca void`), parameter (`void %arg0`), struct field or tuple element (`{ void, i64 }`, `insertvalue ... void`), closure parameter, function-value signature (`i64 (i8*, void)*`), `Vec[()]` element (`getelementptr void`), match binding, `break ()` result slot, `dyn` box of a `()` value and extern C parameter passed `aic check`, emitted no codegen diagnostic and then failed in clang. `Option[()]` and `Result[(), E]` already built because an enum payload slot of type `()` was an `i8`.
- A `()` slot is now an `i8` that always holds 0, the same as an enum's `()` payload. Three helpers in `src/codegen/mod.rs` carry the rule: `llvm_slot_type(ty)` (`i8` for `()`, otherwise `llvm_type`), `slot_default_value(ty)` (`0` for `()`) and `slot_repr(value, ty)` / `slot_operand(value, ty)` (the operand that stores or passes `value`; a `()` value has no register, so it is `0`). `llvm_type` uses `llvm_slot_type` for struct fields and enum payloads, so every aggregate that contains `()` (user structs, tuples, generic instances, closure environments, async frames) has an `i8` there.
- A struct without fields has one such `i8`, also as the only part of another struct or tuple. A type of size 0 (`{}` in LLVM) must not reach a container: the runtime does nothing with a `Vec` whose elements have no size.
- Function results keep `void`: `llvm_type` is unchanged for `()` itself, and every `define`/`call`/`ret` site still checks `== LType::Unit`. A `()` value stays `Value { ty: Unit, repr: None }` in the generator. Reading a `()` local (`ExprKind::Var`), a `()` field (`gen_field_access`) or a `()` match-pattern field (`extract_field`) returns that value without a `load` or `extractvalue`; writing one (`let`, assignment, field assignment in `rebuild_place`, pattern bindings, closure captures) stores `i8 0`.
- Sites that use the slot helpers: `let` and assignment in `gen_block_with_expected_tail`; parameters in `gen_function_with_signature`, the async entry, `emit_closure_helper`, the function-value adapter and `emit_dyn_wrapper_if_needed`; arguments in `gen_call`'s user paths, `gen_named_function_call_with_receiver`, the self-tail-call path, `gen_fn_value_call` and dyn method calls; function-pointer types in `build_fn_value_from_symbol`, `gen_fn_value_call` and `dyn_wrapper_function_type`; struct and tuple literals (`gen_struct_init`, `gen_tuple_init`); `alloc_entry_slot`; `Vec` element paths in `generator_collections.rs` and `generator_place.rs` (`vec_elem_size` is 1 for `()`); the JSON struct decoder (`json_decode_struct`, `build_struct_value`); and `coerce_value_to_dyn_trait`, which used to reject a `()` value with `E5014` (a trait can be implemented for `()`).
- `gen_break` allocates no loop result slot for `break ()`: the loop's value is `()`.
- Extern C functions: a `()` parameter carries no data. The wrapper takes it as `i8 %argN`, and the raw C declaration and call leave it out, so `extern "C" fn abs(u: (), x: Int32) -> Int32` calls `abs(int32_t)`. The checker already listed `()` as a valid extern parameter type (`is_c_abi_compatible_extern_param_type`).
- The checker was unchanged: `() == ()` stayed `E1291` (it is `true` since TRAIT-T5, #481) and `Map[K, ()]` stayed `E1292` (it works since TRAIT-T7, #483). No new diagnostic codes.
- `tests/check_build_parity_tests.rs` now also fails the whole-repository gate (`every_source_that_passes_check_also_lowers_in_codegen`) when a module uses `void` as a value type (`void_value_uses`), because clang rejects those modules after codegen reported no error.
- Tests: `tests/execution_tests.rs` (`exec_unit_values_from_the_issue_build_and_run`, `exec_unit_values_in_locals_parameters_fields_and_tuple_elements`, `exec_unit_values_in_closures_function_values_dyn_and_async`, `exec_unit_as_a_type_argument_of_generic_code`, `exec_unit_struct_fields_round_trip_through_json`, `exec_unit_parameters_of_extern_c_functions_are_not_passed`), `tests/check_build_parity_tests.rs` (`void_value_uses_finds_only_value_positions`, `unit_values_in_locals_parameters_fields_and_tuples_lower_without_void_values`, `unit_type_arguments_lower_without_void_values`, `unit_values_keep_their_check_errors`), `src/codegen/tests.rs` (`unit_slots_are_one_byte_and_unit_results_stay_void`, `unit_locals_parameters_fields_and_tuples_use_i8_slots`). Example: `examples/core/unit_values.aic` (runs, prints 42).

### Type Arguments on Types That Take None (PARITY-T10, #511)

- Before #511, `check_generic_arity` (`src/typecheck.rs`) took the expected count from a visible struct or enum or from `generic_arity` (`Option`, `Result`, `Async`, `Ref`, `RefMut`, user structs, enums and aliases). A primitive and a generic parameter are in neither, so `Int[Bool]`, `Float64[Bool]`, `String[Int]` and `T[Int]` had no expected count and passed `aic check`. `aic build` then failed with `E5019` (`unsupported type 'Int[Bool]' in codegen MVP`) and `E5012`, or built when the type was never lowered (an unused struct field, alias or const, a generic function never instantiated).
- `check_generic_arity` now expects 0 type arguments for a generic parameter in scope (checked first, because the parameter shadows other types of its name; this covers `Self` in trait signatures) and, after the struct, enum and `generic_arity` lookups, for a builtin that takes none (`is_non_generic_builtin_type`: `Int`, the fixed-width integers, `ISize`, `USize`, `UInt`, `Float32`, `Float64`, `Float`, `Bool`, `Char`, `String`). The diagnostic keeps the `E1250` message format (`generic arity mismatch for 'Int': expected 0, found 1`, which `diagnostic_reasoning` parses) and, when 0 are expected, the help line ``'Int' takes no type arguments; write `Int` ``.
- Every type position already called `check_generic_arity` (parameters, returns, fields, enum payloads, `let` annotations, aliases, consts, closure signatures, trait and impl method signatures, impl trait arguments, explicit call type arguments) except the `as` target. `check_cast` now runs it on a target with type arguments, at the target's span (the parser puts it on the callee of `$as:Type`), and returns `<?>` when it reports an error.
- Unchanged: the checker still compares the declared type as written, so `let s: String[Int] = "a";` also reports `E1204`, like other arity errors (`Option[Int, Int]`). `Int[]` (empty brackets) has 0 type arguments and is accepted, as `S[]` was. No new diagnostic codes; code generation is unchanged.
- Tests: `typecheck::non_generic_type_argument_tests` (every primitive in parameters, returns, fields, `let` annotations and aliases; nested, const, enum, trait, impl, closure, cast and explicit call positions; generic parameters; message, help and span; valid generic code), `tests/check_build_parity_tests.rs` (`type_arguments_on_non_generic_types_fail_check`, `generic_types_next_to_non_generic_ones_still_build`). Examples: `examples/core/non_generic_type_arguments_invalid.aic` (`E1250` only) and `examples/core/type_argument_arity.aic` (runs, prints 42).

### `?` Error Types Must Match Exactly (PARITY-T11, #512)

- Before #512, the `ExprKind::Try` arm of `check_expr` (`src/typecheck.rs`) compared the operand's error type with the enclosing function's error type using `types_compatible`, which widens integers losslessly at the top level and coerces a concrete type to a `dyn` trait it implements. `gen_try` (`src/codegen/generator_control_flow.rs`) returns the operand's `Err` payload unchanged and requires the two lowered error types to be equal, so `?` on a `Result[Int, Int8]` in a function returning `Result[Int, Int]` (also `Int64` for `Int`, `Square` for `dyn Shape`) passed `aic check` and failed `aic build` with `E5022`, followed by `E5001` for every use of the `let` it initialized.
- The check now calls `try_error_types_match`, which normalizes both types (aliases, `Float` as `Float64`) and compares them with the free `types_match_exactly`: equal, or equal up to holes (`<?>`), the spelling of a numeric type and the module qualification of a `dyn` trait, at every level of type arguments. Integers must be the same kind (`integer_kinds_match_exact`), so neither widening nor narrowing passes; a `dyn` trait matches only a `dyn` trait of the same name. A mismatch is still `E1262`. When both error types are integers the help line names the conversion: `` `.map_err(|e: Int8| -> Int { e as Int })?` ``; other mismatches keep the general help, which now mentions `map_err`.
- What still converts: `map_err` before `?`, and `Err(e)` returned from a `match`, whose payload widens into the function's fixed error type (PARITY-T7, #508). Conversion through `?` with `impl IntoError` came with TRAIT-T9 (#485, see [below](#error-conversion-in--trait-t9-485)). Code generation is unchanged. No new diagnostic codes.
- Tests: `typecheck::try_error_type_tests` (the issue program; every widening and narrowing integer pair and `Float32` for `Float64`; nested type arguments and tuples; a generic function, a generic error type argument, a generic struct method and two type parameters; closures; `dyn`; identical, aliased and generic error types; `Err(e)` widening; the help line), `tests/check_build_parity_tests.rs` (`try_error_types_that_only_widen_fail_check`, `try_with_identical_or_converted_error_types_builds`). Examples: `examples/core/try_error_types.aic` (runs, prints 42) and `examples/core/try_error_type_widening_invalid.aic` (`E1262` only).

### Contracts and tests that say nothing (`E4018`, `E4019`, `E4020`)

- `EnsuresProof::SaysNothing` (`src/contracts/intervals.rs`) is a clause that is true for each value of the type of the result, with all arguments or with those that `requires` allows. `EnsuresProof::True` needs the body. Both are proofs, so ask `is_proved()` when it is about the check at run time. A `requires` clause or an `invariant` has no body, so there each `ProofState::True` is `E4018` (`empty_clause_warning`).
- `src/contracts/weak_tests.rs` has the checks of tests. `contracts::check_tests` runs in the driver after the type checker accepted the program, and skips `std`.
  - `Search` looks for assertions (`E4020`). An assertion is a function with one of the names of `Assertion::of_name` and the effect `panic`. `const_eval` decides about literals, and the interval verifier (`Env::verdict`) about the rest. `Env` knows only the types of the names, never their values: `let x = 4; assert_eq(x, 4)` is no finding. A construct that binds names must hide the older ones in `Search`, or a name gets the limits of another one. `Search::add_ways` drops the findings in an arm or branch when another one of the same expression can fail: with an assertion that is not always true, with `unreachable`, or with a call for which `Graph::function_can_fail` is true.
  - `Graph` decides whether a test can fail (`E4019`). It goes over `call_graph` and `indirect_uses` and looks for something that ends the program: an intrinsic function with `panic`, the assertion that a test gets (`ir::Stmt::Assert`), a clause, C code, or a function of the compiler itself. The declared effects do not count, because each test has `panic`. A call through a trait reaches each method with that name.
  - In doubt there is no warning. Add a new way to fail to `Graph::checks_something`.
- `aic test` first checks the file with the rules of `aic check` (`Builder::attempt`). `Builder::warnings` (`src/test_suite.rs`) takes the three codes (`is_about_weak_checks`) from this check, without those in tests that do not run. `RunSettings::add_warnings` collects them, and `HarnessReport::warnings` has each one once.
- `TestFunction::call` gives a `Result` of a test to `testing.test_result`, which fails for `Err`. `returns_result` comes from the tokens, also through an alias in the same file.
- Tests: `tests/weak_tests_tests.rs`, `a_clause_that_no_result_breaks_says_nothing`. Example: `examples/verify/says_nothing.aic`.

### Attributes and the Test Runner

- An attribute that nothing reads is `E1376` (`report_unknown_attribute` and `validate_test_attributes` in `src/parser.rs`). `known_attributes` has the names: `TEST_ATTRIBUTES`, `NO_SHARE`, `MUST_END` and `DERIVE`. A new attribute has to be there and in `ATTRIBUTE_COMPLETIONS` (`src/lsp.rs`); a unit test compares the two. The compiler has no attribute of a library, and a package cannot define one. The attributes of a web framework, `src/web_annotations.rs` and `aic web-gen` were removed with #553 (only the self-host parser reports `E1096` and `E1097`). `#[unstable]` is not in `known_attributes`, because only `std` can have it: `validate_unstable` and `validate_unstable_members` in `src/parser.rs` check its place, `src/unstable.rs` has its texts, and `std_policy.rs` writes it into the baseline (`tests/unstable_std_tests.rs`). `derive` has its own checks (see [Derive](#derive-trait-t6-482)). Before, `#[tset]` did nothing without a message.
- `aic test` finds its tests in the tokens of a file (`TestFile`, `src/test_functions.rs`), for `#[test]` and for `#[property]`. It does not use the syntax tree, so the tests of a file with a syntax error fail with that error and do not disappear. `TestFile::runnable` changes the text of the file for the run: it removes the attributes of the tests and those with `E1376`, adds their effects, the assertions and the imports, and renames its `main`. All of it goes by the places of tokens, so a line break, a comment or a string cannot change what runs.
- A panic has the position in the file of the user. `TestFile::runnable` returns an `EditedSource` (`src/codegen/edited_source.rs`), which knows where each piece of the text comes from, and `emit_llvm_of_edited_source` uses it, and the path of that file, for all positions, also for the `PanicInfo` of `std.panic`. The added assertions name the place of their call, as the ones of `std.testing` do (see **The place of a panic** at `panic.catch`). Tests: `a_position_does_not_depend_on_what_the_runner_adds`, `a_failed_assertion_has_the_position_of_its_call`, `positions_are_the_ones_of_the_original`.
- Each line of a test file keeps its number in the program that `TestFile` makes, because an error of the checker in that program has a position too. So imports go on the line of the `module`, or before the first line, and removed attributes become spaces. The assertions of a file without `import std.testing` are functions at its end with the same names, unless the file or an import has its own.
- `aic test` has the rules of `aic check` (#544). `Builder::attempt` (`src/test_suite.rs`) first runs the frontend on `TestFile::checkable`, which is the text of the user without the tests that have an error, with `Tests::OfEntry`: the tests of other modules fail in their own file. Only when it has no errors, the builder makes the program for the run, which has more imports and gives the assertions to all functions. Both texts take the place of the file (`run_frontend_on_text`), so they import the same modules, and `Builder::move_to_file` gives each error its place in the file. A `#[test]` that nothing can call (`TestFile::not_callable`) is out from the start.
- `check_args_of_unknown` (`src/typecheck/unknown_names.rs`) checks the arguments of a call whose function or method is unknown, and leaves out "cannot infer", which the parameters could answer. Before, an unknown `assert` hid a wrong comparison in its argument.
- Before, both runners read the file line by line. They did not run `#[test] fn a() ..` on one line, `#[test]` before `pub(crate) fn`, before another attribute or before a block comment, and reported nothing. A one-line test with a block or a struct literal in its body did not compile, because the effects went before the last `{` of the line.
- The other commands do not use `TestFile`. `src/program_tests.rs` changes the loaded program in `run_frontend_passes` (`src/driver.rs`). `run_frontend_without_tests`, for every command that compiles, takes the tests out before the IR is built (`leave_out`). Every other front end keeps them and gives them the effects and the plain assertions (`Additions`). An added assertion is a function in the module of the test with a name that no source can have (`separate_name(name, "")`), and only the calls in the tests are renamed to it. So another function that calls `assert` is still `E1218`, as in the build. `FrontendOutput::ast` does not have these functions; the IR has them behind the items of the program. A tool that shows a clause of a test takes it from the syntax tree (`unused_capabilities`).
- A test that another function names stays as it is in all commands. `free_paths` (`src/contracts/names.rs`) finds the names with their scopes, so a local variable with the name of a test is no use of it.
- `aic test` looks at the modules that a file imports from the project before it adds an assertion (`TestFile::of_file`, `imported_assertions`). Before, its own `assert` hid the one of the project, and a call with other arguments was an error in `aic test` only.
- A file with `E1376` has the failed case `<file>::<attributes>` (`attribute_errors`). `--filter` keeps it when the text of the file has the filter in it.
- Tests: `attributes_that_do_nothing_are_errors` (`src/parser.rs`), `a_test_runs_wherever_its_line_breaks_are` and `a_file_with_an_unknown_attribute_has_a_failed_case` (`src/attr_test_runner.rs`). Example: `examples/core/unknown_attributes_invalid.aic`. For tests in a program: `tests/programs_with_tests_tests.rs` and `examples/test/program_with_tests.aic`.

### Which Instance a Generic Call Runs

- The checker decides the type arguments of a call and writes them to `TypecheckOutput::call_type_args` by the node of the call; the driver copies them to `ir::Program::call_type_args`. Inside of a generic function they can name its type parameters. `resolve_generic_instance` (`src/codegen/generator_core.rs`) takes the arguments of the call that is lowered now (the top of `Generator::call_type_args`), puts the types of the active instance in, and finds or creates the instance by its mangled name (`instance_with_type_args`).
- Before, code generation looked for the instance whose parameters have the types of the values. For `fn reads[A, B](a: A, text: String) -> Bool` the types of the values do not say what `B` is, so a call took the only instance that existed, the type of a parameter `B` of the caller, or `Int`, without an error; with two instances it was `E5014`.
- A call without type arguments gets an instance only when the types of the values and of the result say what each type parameter is (`collect_on_demand_instance_candidate`): a method through a trait bound, the generated constructor of a struct with an invariant, and a call whose type only the other arms of a `match` complete. Otherwise it is `E5012` ("internal error: no type arguments for the call of ..."). That there is one instance only is no answer.
- `src/type_params.rs` says when a type parameter is a placeholder: no bound, and no name of it in the signature, the contract or the body. Only a placeholder is bound to `Int` without being asked for. The checker reports every other parameter that a call leaves open (`E1212`, or `E1204` for a name of a pattern), so the type that code generation gives to an open argument of a constructor cannot change a result.
- `matched_type_from_arms` (`src/typecheck.rs`) completes the open type of a matched value after its arms are checked. It binds each open part to a name (`Result[Int, __Open0]`), checks the patterns against that type, and compares what the names of a pattern have there with their types after the arm. The value is then checked again (`check_with_completed_type`). A name that an arm uses and that stays open is an entry of `open_calls` with the code `E1204`, because a later check of the whole `match` with an expected type can still fix it (`let Some(v) = blank() else { .. };`).
- `record_instantiation` no longer records a call whose type arguments name type parameters of the enclosing function: such an instance (`reads[U, Int]`) is not real, and code generation makes the real ones on demand.
- Lowering a contract to run-time checks copies its expressions. A copy has the types of its original: `IdAlloc::copied_nodes` (`src/contracts.rs`) carries `expr_type_hints`, `call_type_args` and `value_symbols` over.
- Tests: `tests/generic_instance_tests.rs` (all under `aic run --check-leaks`: the forms of a call, instances with `drop` and with a handle, matched values that the arms complete, and the internal error in place of a guess) and `type_parameters_that_only_the_call_can_name_have_to_be_written` (`tests/check_build_parity_tests.rs`). Example: `examples/core/written_type_arguments.aic`.

### Which Method or Function a Call Runs

- A method is a function with the name `Type::method`, so two traits with a method `show` give a type two functions with one name. Before, the checker took the first one of the program, and code generation looked for the name again: a call through the bound `T: ShowB` ran the method of `ShowA` without an error.
- `choose_method` (`src/typecheck/trait_methods.rs`) chooses among the `impl` blocks (`Checker::impl_methods`) by the type of the receiver, the traits that the module sees, and whether a `for` loop asks. `chosen_methods` hands the module and the name of the method from `check_method_call` to the check of the call as a call of a function; the module and the name are the key of `module_functions`. Several methods are `E2104`.
- A call through a bound gets the symbol of the method of the trait (`call_symbols`). `ir::Program::trait_method_impls` has the methods of the `impl` blocks for each method of a trait (`MethodImpls`), by the `impl_type_key` of all type parameters of the trait, or by the shape of a generic type. `called_method` (`src/codegen/generator_core.rs`) uses it with the types that an instance gives the receiver and the other type parameters. A missing entry is `E5012` ("internal error: no method for the call of ..."); there is no search by name. A bound of a core trait keeps its own way (`rewrite_core_call`).
- `check_bound_call_args` (`src/typecheck/bound_calls.rs`) checks the arguments of a call through a bound and finds the type parameters of the method as a call of a function does: from the arguments, then from the expected type, and then from the open arguments, which it checks again. Before, a type parameter of the method was `<?>`, so `p.choose(1, 2) + 3` was `E1230`, a wrong argument was no error, and code generation had to guess the instance from the values. `CallTypeArgs::of_method` hands the types to `type_args_of_impl_method` (`src/codegen/generator_core.rs`), which puts them after the type arguments that the `impl` fixes. `check_generic_bounds` reports `E1258` for both kinds of calls. Tests: `tests/trait_method_tests.rs`.
- `without_self` (`src/self_type.rs`) puts the type of the `impl` in place of `Self` before a method becomes IR, so no later pass knows the word. Before, only the types in the signature were replaced, and `Self` in a body was `E1228` or `E1224`. The formatter needs the word: it uses `ir_builder::build_as_written`. With `build`, `aic fmt` refused every file with `other: Self` or `-> Self` in an `impl` (`formatter self-check failed`).
- `separate_methods` (`src/ir_builder/method_names.rs`) gives a method of a trait a generated name (`type_names::generated_name`) when its module has a function with the name `Type::method`. So a function name stays unique in a module, and the later passes need no other key. An inherent method keeps its name, because `choose_inherent` finds it by the name. Before, only inherited methods got such a name, and two written ones were `E1100`. Two inherent methods with one name, and one method twice in an `impl`, still are.
- `check_impl_signatures` (`src/typecheck/impl_signatures.rs`) compares the methods of an `impl` with those of the trait (`E1108`). It is in the checker because only the checker knows the target of an alias: the resolver compared the texts, so `-> Num` against `-> Int` and `[U]` against `[W]` were errors.
- `more_effects` in the same file allows fewer effects in an `impl` than in the trait. A call that knows the type uses the effects of the function of the `impl`; a call through a bound or `dyn` gets those of the trait from `TraitInfo::methods`, so no other pass had to change.
- The calls that a `for` loop makes have a symbol too. `aic_for_into_iter` without one means that the value is its own iterator. A call of a method without a symbol is a call on a `dyn` value.
- `ir::Program::value_symbols` has the function that a name used as a value means. `drop_impl_methods` has the symbol of the `drop` method, not its name. `recursive_call_targets`, which decides the guaranteed tail calls, has symbols: by name, a tail call of `odd` in one module jumped to the `odd` of another.
- Tests: `tests/equal_names_tests.rs`. Example: `examples/core/equal_method_names/`.

### Default Bodies of Trait Methods (TRAIT-T1, #477)

- The parser keeps the body in the trait method (`ast::Function::is_default`). `ir_builder::build`, which the formatter and other tools for one file use, does the same (`ir::DefaultMethod::WithBody`).
- `ir_builder::build_loaded` makes the program for the checker. `separate_default_bodies` (`src/ir_builder/default_methods.rs`) moves each default body to a function at the end of the items, in the module of the trait (`add_modules_of_default_functions`). For `trait Shape[T] { fn twice(self: T) -> Int { self.area() * 2 } }` that is `fn Shape::twice[T: Shape](self: T) -> Int`. So the body is checked once, with the names of its module, and its instances, effects, ownership and diagnostics are those of a generic function. `Self` becomes the first type parameter; a trait without type parameters gets one.
- Each `impl` that leaves the method out gets a method that calls this function: `fn Circle::twice(self: Circle) -> Int { Shape::twice::[Circle](self) }`. Calls, `dyn` tables, function values and `trait_method_impls` need no rule of their own.
- `Function::default_method` says what a function is: `Declared` (in the trait), `Body` or `Inherited`. A tool that lists functions leaves out what nobody wrote: `declared_functions` (`src/test_program.rs`) for the coverage, `src/docgen.rs`, and `src/api_conformance.rs`. A new tool that walks over the IR has to do that too. The syntax tree has only what is written.
- A generated function that needs a name of its own gets one with `type_names::generated_name`. The mark is in the part before `::` (`Shapeǀǁǁ1ǂ::twice`), so the method is still what follows the last `::`. Everything that is shown goes through `written` or `shown_in`, which remove the mark. An inherited method has the plain name `Circle::twice`, except when the module has a function with that name: an inherent method, or the method of another trait.
- An inherited method is checked with `Checker::inherited_from`, the trait. The bound of the trait on its own parameter then holds, because this `impl` gives it. The bounds that the trait declares do not: they are `E1258` at the `impl`. The errors of a type with one owner (`E1328`) come from the call in the inherited method, so they are at the `impl` too, with the place in the body.
- In a default body a method of the trait on `self` is a call through the bound (`find_trait_bound_methods`), also for a trait with several type parameters, which is no bound elsewhere (`E1259`).
- `refuse_default_drop` (`src/typecheck/trait_methods.rs`) reports `E1342`. `src/typecheck/drop_shape.rs` reports it for another form of the method, and warns about `drop` in an inherent `impl`. A contract stays with the default body, so the function above checks it.
- Tests: `tests/default_method_tests.rs` (each kind of receiver, `dyn`, generic traits and types, modules, one owner compared with written bodies, `async`, the errors, coverage and documentation). Examples: `examples/core/trait_default_methods.aic` and `examples/core/trait_default_methods_invalid.aic`.

### Supertraits (TRAIT-T3, #479)

- `ast::Supertrait` is a trait name with its type arguments. The parser reads the clause (`Parser::parse_supertraits`), `src/type_names.rs` renames it, and the resolver puts it into `TraitInfo::supertraits` together with the bounds of the trait's first type parameter, which mean the same.
- `src/typecheck/supertraits.rs` has the rules. `TraitRef` (`src/ir.rs`) is a trait with all its type arguments, the type itself first, also for a trait without type parameters (`Self`). `supertraits_of` gives all supertraits of one, the nearest first and each once. It stops at a cycle.
- The checker puts the supertraits of a bound into scope with the bound (`with_supertraits`), so `type_params_in_scope` answers `T: Shape` for a `T: Solid`. This also covers the core traits and `Send`. A place that reads the declared bounds of a signature (`generic_bounds`) has to use `traits_of_param` to see the supertraits.
- `trait_methods_named` finds the methods of a name for a bound and for a `dyn` value. It drops the ones that a sub-trait hides. `only_offer` (`src/typecheck/trait_methods.rs`) does the same for the `impl` blocks of a type.
- A bound has no place for more type arguments, but a supertrait does (`Convert[T, Int]`). The checker writes the arguments after the first one to `call_type_args` of the call, and `called_method` (`src/codegen/generator_core.rs`) finds the `impl` with them.
- `check_impl_supertraits` reports what an `impl` lacks: `E1349` for a supertrait and `E1258` for the bound of another type parameter. The calls in inherited methods therefore check no bounds. `report_hidden_trait` is the only check of the visibility of a trait (`E2102`): for bounds, supertraits, `impl` headers and `dyn`.
- `ir::Program::dyn_supertraits` has the supertraits of each trait that `dyn` can have. A vtable (`ensure_dyn_trait_info`) has the methods of the trait, those of its supertraits in the order of `supertraits_of`, and then a pointer to the vtable of each supertrait that `dyn` can have. `method_index` leads a name to the nearest trait. `gen_dyn_upcast` (`src/codegen/generator_dyn.rs`) turns a `dyn Solid` into a `dyn Shape`: the box stays, and the vtable pointer comes from the table.
- `dyn_method_function` finds the function of a method for a concrete type with `trait_method_impls`. A type of the language has `Display`, `Debug` and `Hash` without an `impl`; for it, the table uses the functions `aic_trait_object_*` of `std.traits`.
- Tests: `tests/supertrait_tests.rs` (bounds over several levels, two paths, hidden methods, `dyn` values, conversions with `drop`, core and marker traits, type arguments, modules, generic types, `async`, the errors, the formatter). Examples: `examples/core/supertraits.aic` and `examples/core/supertraits_invalid.aic`.

### Generic `impl` Blocks (TRAIT-T4, #480)

- `ast::ImplDef::generics` has the type parameters of `impl[T: Show] ..`; a `where` clause adds its bounds there. Each method in the IR has them before its own (`Builder::lower_impl_method`), so a method stays a generic function like others. `ir::own_generics` gives the ones that the method declares itself. The formatter uses `ir_builder::build_as_written`, where the methods have only those.
- `impl[T] Show[Stack[T]]` and `impl[T] Stack[T]` have one form. `src/impl_heads.rs` decides by the name: in a file as far as its own types tell (`decide_in_file`, at the end of the parser), and for a loaded program before the names get their modules (`decide`). `ImplDef::is_inherent` has the result.
- `src/typecheck/impl_match.rs` answers all questions about heads. A head is a pattern, `ImplHead`, whose type parameters are open types (`Type::Var`), and `Vars::unify` compares two of them. `has_trait` is the only answer to "does this type have this trait": it takes the `impl` blocks with their bounds, the bounds in scope, and the rules of `Send`, `Sync` and the core traits. `Holds::Maybe` stands for a type with open parts. A question that comes up again while it is open is `No`, or `Yes` for the rules about the parts of a type, so a cycle of conditions gives no type the trait.
- `find_overlaps` compares each pair of heads of a trait, and of a type within one module. Both bounds have to be possible in the common part for an overlap (`E1351`). For the other pairs it records which block is out there (`ImplTable::is_out`). Code generation needs that: it does not know the bounds, and `MethodImpls::find_with_types` can find two heads for a type of an accepted program.
- `src/typecheck/impl_checks.rs` has the errors of a head: `E1351`, `E1352` and `E1353`. After `E1352` the missing names are in scope for the rest of the block, so nothing else reports them.
- `choose_method` (`src/typecheck/trait_methods.rs`) first takes the inherent methods whose head fits. Among them the bounds choose. When none holds, the choice stays and the call reports `E1258`; `MethodChoice::hides` is the trait for the help. A method of an `impl[T] Trait[T]` is in the table under `::method`, because it has no type name, and only a call on a value finds it.
- `separate_methods` (`src/ir_builder/method_names.rs`) also gives `total` of `impl Stack[String]` a generated name next to the one of `impl Stack[Int]`. The method of a block for all types has the name of the trait in front.
- `types_of_impl` says what the type parameters of a block are for a type. Code generation uses it for `dyn` tables, for `drop` (`DropMethods`, `src/codegen/mod.rs`) and for the core traits (`CoreImpls::find`). The `drop` method of a generic block is an instance for each type that has values.
- `has_core_trait` (`src/codegen/generator_traits.rs`) is the only place where code generation compares bounds. It decides whether a `Map` keeps its keys in order. `Send` and `Sync` count as true there.
- A written `Send` or `Sync` bound needs the bound at a type parameter: `fn a[U](x: U) { need(x) }` for `fn need[T: Send](x: T)` is `E1258`.
- An `impl` of a trait whose method has type parameters writes them at the method, and those of the block at the block.
- Tools: `src/lsp_names.rs` has the type parameters of a block for hover and rename, and refuses a new name that a method of a block for all types has. The outline, `aic doc`, `aic symbols` and `aic context` show them. `aic std-compat` shows them only when one has a bound, because the baseline has the blocks of `std` without them.
- Tests: `tests/generic_impl_tests.rs` (methods, bounds, objects, supertraits, core traits, maps, `drop`, overlaps, headers, modules, endless types, tools) and `lsp_knows_the_type_parameters_of_an_impl` (`tests/lsp_smoke_tests.rs`). Examples: `examples/core/generic_impls.aic` and `examples/core/generic_impls_invalid.aic`.

### Error Conversion in `?` (TRAIT-T9, #485)

- `src/typecheck/early_exit.rs` has all of it. The `Try` arm of `check_expr` still checks the operand and gives the expression the type of its value. When the error types differ, `check_error_conversion` looks for the `impl IntoError` for exactly the two types (`impl_for` in `impl_match.rs`), or for a bound that promises it (`promised_method` in `supertraits.rs`). Otherwise it reports `E1262`.
- The checker replaces the expression by `match operand { Ok(v) => v, Err(e) => return Err(converted) }` in `TypecheckOutput::expr_rewrites`, like the index `v[i]`. So ownership, `ensures`, leak checks, code generation, `aic impact` and `aic context` need no rule of their own. The names `$try_value` and `$try_error` cannot be written in a program. The `match` is checked with the name `$try_operand` in the place of the operand, because the operand is checked already.
- The two types choose the method, and not a method lookup: `chosen_methods` binds the call to the method of the `impl`, and `chosen_bounds` to the method of the bound. An inherent `into_error` or a second target does not matter.
- `complete_tried_type` keeps the type that it knows when the error types differ. So `let v: Vec[Int] = load()?` completes the value also with a conversion. A type with an open part never converts: `?` unifies it with the error type of the function.
- All generated nodes have the span of the `?` expression. `Checker::describe` in `src/ownership.rs` names the place that a generated binding stands for, as `data.rs` did already. `src/lsp_names.rs` skips synthetic nodes, because only the outermost node has the type of the expression.
- A total function needs a total method (`check_total_conversion`). The generated call has a synthetic node, which the usual check of calls skips.
- **`ensures`.** Contract lowering checks `ensures` at each `return`. In a function with `ensures` (`ExprContext::checks_ensures`), every `?` becomes the explicit form, also with equal error types and on an `Option`. Before, the early exit skipped the clauses.
- `check_error_impl_types` reports `E1365`. `std` has no `impl IntoError`.
- Tests: `tests/error_conversion_tests.rs` and `lsp_finds_a_field_behind_a_converting_try` (`tests/lsp_smoke_tests.rs`). Examples: `examples/core/error_conversion.aic` (prints 42 last) and `examples/core/error_conversion_invalid.aic` (`E1262`, `E1365`).

### Associated Constants and Paths by a Type (TRAIT-T2, #478, part 1)

- A constant of a trait or an `impl` is an `ast::Function` with `is_const`: no parameters, the type as its result, and the value as its body. So generic blocks, default values (`src/ir_builder/default_methods.rs`), modules and symbols work as for methods. A use without parentheses is an `ir::ExprKind::Call` with `is_path`. The parser makes one only for `Stack::SIZE::[Int]`; for the other paths the checker does it (`check_constant_path`).
- `src/typecheck/associated.rs` says what a path by a type names (`member_of_type`): `T::SIZE` through a bound, `Self::SIZE` and `Header::SIZE` through the `impl` blocks, `Packet::SIZE::[Header]` through the trait. The result is the function of an `impl`, or the item of the trait while the type is open. In an `impl` for a type with type arguments, `src/self_type.rs` writes `Self::SIZE` as `Stack[T]::SIZE`, a form that the source cannot have; `split_type_path` reads it.
- An item of a trait that has no `self` gives code generation no receiver. `ir::CallTypeArgs::own` has the type instead, and `called_trait_item` (`src/codegen/generator_core.rs`) finds the `impl` with it once `T` is known.
- `src/typecheck/constants.rs` checks and computes the values. `evaluate_constants` runs after all functions are checked, and `record_constant_values` fills `ir::Program::constant_values`, by the node of each use whose type is known. Code generation writes these as literals in the values of module constants and fields, and the checks of contracts (`src/contracts/calls.rs`, `src/contracts/solver/`) read them. A use with an open type calls the function of the constant, where arithmetic has its overflow checks.
- `find_constant_cycle` follows the constants of a value with their types, also through default values and through blocks with type parameters (`E1347`). A way that makes larger types without end stops after 16 steps and is `E1293`.
- `impl_items_for` (`src/typecheck/trait_methods.rs`) lists the blocks that have an item for a type. Two are an error whose help has the full form of each path.
- Tools: a constant is a `const` in `aic fmt`, `aic doc`, `aic symbols` and `aic context`, and has the kind "constant" in the language server. Hover, definition and rename follow `T::SIZE` to the trait. `aic coverage` and `aic metrics` leave constants out.
- Tests: `tests/associated_items_tests.rs`. Examples: `examples/core/associated_constants.aic` and `examples/core/associated_constants_invalid.aic`.

### Associated Types (TRAIT-T2, #478, part 2)

- In the syntax tree, `T::Item` is `TypeKind::Named` with the name `::Item` and the type `T` as its one argument; `ast::associated_type` takes it apart. A bound for an associated type (`where T::Item: Show`, `T: Source[Item = Int]`) is an `ast::ItemBound` of the type parameter with which its path starts.
- `src/associated_types.rs` runs after `type_names::separate` and before the IR builder. It finds the trait that has the type and replaces the path by a name that no source can have: `SourceǃItem[T]`, with all type arguments of the trait (`src/projection.rs`). So `T::Item` and `Source[T]::Item` are one type, and code that replaces type parameters in the text of a type needs no change. `projection::shown` turns the name back in every message. The driver restores the written paths in the tree afterwards, and keeps the trait of each path for the tools (`FrontendOutput::traits_of_paths`).
- The pass resolves `Self::Item` in a trait and in an `impl`, applies aliases that lead to an associated type, and gives a type parameter a name of its own when a type has the same one. It reports `E1346`, `E1347` for two traits, `E1345` and `E1084` for an `impl` without a trait.
- `src/typecheck/projections.rs` has the checks. `normalize_type` replaces `SourceǃItem[Counter]` by the type of the `impl`, so two types are equal when their normal forms are. With an open `T` the text stays and is like a type parameter; `bounds_in_scope` has its bounds, from the trait and from `where`. `enter_item_bounds` makes `T::Item` equal to `Int` inside of a function with `T: Source[Item = Int]`. At a call, `infer_from_items` takes type arguments from such bounds, and `check_item_bounds` checks them (`E1258`, `E1348`). `report_endless_types` finds types that need themselves (`E1347`).
- `Projections::find` picks the `impl` by its header, as `impl_match` does. When code generation gives a function its types, `Projections::known` replaces the names, so no name of an associated type reaches the LLVM code. The ownership pass handles an open associated type as a type parameter.
- Tools: an associated type has the kind "associated type" in the language server, and hover, definition and rename follow `T::Item` to the trait. `aic fmt`, `aic doc`, `aic symbols`, `aic context` and the signatures of `aic std-compat` show it, with the `where` clauses.
- Tests: `tests/associated_types_tests.rs` and `a_rename_covers_associated_types` (`src/lsp_names.rs`). Examples: `examples/core/associated_types.aic`, `examples/core/associated_type_owners.aic` and `examples/core/associated_types_invalid.aic`.

### The Iterator Protocol (TRAIT-T2, #478, part 3)

- `Iterator[State]` and `Iterable[Collection]` (`std/iterator.aic`) have the types `Item` and `State`. Their methods have no type parameters. An iterator with type `I` can be used in a function with `I: Iterator`; the compiler has no rule of its own for that beyond the loops.
- `src/package_loader.rs` loads `std.iterator` for each program with a `for` loop. `COLLECTIONS` names the modules that it imports only for its functions and `impl` blocks about maps, sets and deques. The loader leaves these parts and imports out, unless the program can see the difference: a file outside of `std` imports `std.iterator` or one of the modules, or has one of the names in its text, or something else loads one of the modules. A new part of `std.iterator` about one of these types must have the type as a parameter or in the head of its `impl`, so that `is_about_collections` finds it. Test: `a_loop_loads_maps_sets_and_deques_only_for_a_program_that_can_use_them`.
- `src/typecheck/for_loops.rs` decides what a loop calls first: `iter`, or nothing when the value is the iterator. For a type parameter or an associated type the bounds decide. When several bounds have the method, `choose_iteration` records the one of `std.iterator` in `chosen_bounds`. `loop_start` also finds an `impl` for all types with a bound. Code generation trusts the answer: `gen_iterator_of` calls the method whose symbol the checker recorded, and otherwise takes the value itself.
- A loop in a generic function calls `next` in each pass, also for a `Vec`. The loop in place of `src/ownership/data.rs` is for a source that is a `Vec` in the source text.
- `src/associated_types/former_iterators.rs` knows the traits as they were before, `impl Iterator[Counter, Int] { fn next[A, B](../..) }`. It runs first in `associated_types::resolve`, reports one `E1345` for each such block with one edit, and changes the block in the tree to the new form. So the later passes check its body and say nothing about its old parts. The driver puts the written block back for the tools. The help of `E1350` has the new form for a supertrait `Iterator[S, Int]`.
- The adapters of `LazyIterOps` keep a closure in a `LazyIter`. Its type is `Fn(S) -> IterStep[T, S]`, so an adapter hides the type of the closure that it gets. And the `next` of an `impl` cannot have more effects than the one of the trait, which has none. So with effects in `Fn` types (#492), an adapter for closures with effects would need effect variables on types and on the trait. A function that runs the closure at once needs them only on itself.
- Tests: `tests/iterator_protocol_tests.rs`. Examples: `examples/core/generic_iterators.aic` and `examples/core/generic_iterators_invalid.aic`.
- `aic diff --semantic` compares methods, traits, `impl` blocks, constants and associated types too, in `src/semantic_diff/members.rs`. A method is a function there, with a name such as `Circle::area` or `Shape[Circle]::area`, and its `Place` says whether it is in a trait or in an `impl` of one: that decides what is breaking. The other items are in `Declarations::items`. A block that is new or gone is one change, without its members. Type parameters in the name of a block are `_`, so another name for one is no change of the block. `src/semantic_diff/types.rs` compares structs, enums and type aliases in `Declarations::types`; `src/semantic_diff/conditions.rs` compares the values that the conditions of newtypes and refinement types allow (`invariant_changed`); `join_struct_variants` gives the fields of `Circle { r: Int }`, which the parser puts into a hidden struct, back to the variant. A field counts for the callers as far as they can use it. Example: `examples/e7/semantic_diff_v1.aic` and `semantic_diff_v2.aic`.
- Ownership in `aic diff --semantic` (`src/semantic_diff/ownership.rs`): `Declarations::add_ownership` compiles each version once, for the modes (`ModeIndex`) and the share report. Both meet the parsed functions by file and position. `mode_changes` compares parameters with equal text in the signature, and `Loss` says what the caller loses: a data parameter never, unless the function uses it up. `new_shares` compares two lists without positions. It first pairs equal shares and then those that differ only in the name of a local or that have left a loop, so a renamed variable is no new share. A version with errors has `None` and gives no entry. A new field of `ShareEntry` that says what a share costs belongs into `share_value`, too. Tests: `tests/semantic_diff_cli_tests.rs`.

### `let` Typed by a Later Use (PARITY-T12, #513)

- Before #513, `check_block` (`src/typecheck.rs`) recorded an unannotated `let` in `let_binding_types` with its initializer's type (`Vec[<?>]` for `vec.new_vec()`) and kept that binding in its scope map. A later use where a concrete type is expected (`refine_variable_with_expected`, or the generic-call argument path) replaced the scope entry with the complete type (`Vec[Int]`), so `aic check` passed, but nothing reached code generation: the driver writes `let_binding_types` into the IR only for async functions and `_` annotations, and the initializer's generic call had recorded no instance. `aic build` failed with `E5012` (`unknown function 'aic_vec_new_intrinsic'`, or the user function's name) and `E5001` for every use of the binding.
- `complete_value_type` does the same for the operand of `?` and the value of a `match`, which code generation lowers without an expected type: `complete_tried_type` and `complete_matched_type` complete the type from the context, `check_again` checks the value with it, and the type goes to `expr_type_hints`. A generic call that is still open is kept in `open_calls` by node; checking it again with a complete type, or a hint for the expression whose value it makes (`close_open_calls`), removes it. `report_open_calls` reports the rest as `E1212` at the end, unless an error at the same place says it already. Before, code generation failed with `E5012` or took the instance of another call.
- `check_block` now keeps a `PendingLet` for each unannotated `let` whose initializer type has holes: its symbol, initializer, what the first check reported (`init_diagnostics`, `init_holes`) and, in `hidden`, what each name a later `let` of the block rebinds meant at this `let`. The binding is settled by `finish_pending_let` when a `let` of the same name hides it (`hide_name_from_pending_lets`) or at the end of the block (latest first). If the binding's type is now complete, the initializer is checked again with it as the expected type, exactly like an annotation, in the scope it had (`hidden` restored). That records the generic instances, `expr_type_hints` and closure signatures code generation needs, and may complete a binding the initializer uses (`let a = None; let b = a;`). An initializer whose first check reported an error keeps it and is not checked again, so a later use never stands in for an annotation inside it (`let inc = |x| -> Int { x + 1 };` stays `E1280`, `let t = Leaf;` for a user generic enum stays `E1212`, an inner unannotated `let` stays `E1204`). Otherwise the warnings and typed holes of the first check are withdrawn (`withdraw_findings`), the calls of a `total fn` are classified again, and repeats are dropped (`drop_repeated_findings`). The type goes into `let_binding_types` and the symbol into the new `TypecheckOutput::let_types_from_later_use`; `apply_let_binding_types` (`src/driver.rs`) writes it into the IR `let` in any function, so code generation lowers the initializer as that type. A type that is still incomplete is `E1204` as before; an initializer incompatible with the fixed type is `E1204` (`has type '...' from a later use`).
- At the end of a block, a binding of an enclosing block that this block completed (and did not rebind) is copied to the enclosing scope, so a use in an `if`, `while`, `loop`, `for` or `{ }` body counts. Closure bodies and `match` arms are checked with a copy of the bindings, so their uses do not. Before, a binding hidden by a new `let` of the same name was checked against the new binding's type at the end of the block and passed; it is now `E1204` when nothing typed it before it was hidden. Code generation is unchanged. No new diagnostic codes.
- Not changed: a type parameter of the enclosing function never completes a binding (`contains_symbolic_generic_type` in the refinement paths), so `let v = vec.new_vec(); vec.push(v, x)` with `x: T` is `E1204`.
- Tests: `typecheck::let_later_use_tests` (the recorded type and generic instance; `Option`, `Result`, user generic functions and structs; annotated `let` and tail uses; loop and `if` bodies; conflicting branches; chains; shadowing; no repeated hole warnings; `E1204` for no use, hidden before use, closure, `match` arm and generic parameter; initializers wrong on their own keep `E1204`, `E1280` and `E1212`; `E1214` for conflicting uses), `tests/check_build_parity_tests.rs` (`lets_typed_by_a_later_use_build`, `lets_no_later_use_types_still_fail_check`), `tests/execution_tests.rs` (`exec_lets_typed_by_a_later_use_build_and_run`, `exec_lets_typed_in_loops_shadows_and_chains_run`). Examples: `examples/core/let_typed_by_later_use.aic` (runs, prints 42) and `examples/core/let_typed_by_later_use_invalid.aic` (`E1204` only).

### Bound Trait Methods With Any Type Parameter Name (TRAIT-T10, #514)

- Before #514, `find_trait_bound_method` (`src/typecheck.rs`) bound `Self` and a one-parameter trait's own type parameter to the receiver type, but the caller in `check_method_call` passed only the method's own generics to `substitute_type_vars`, which replaces only the names in that set. The trait's parameter therefore stayed as written: `self: T` of `trait Show[T]` read as `T`, so `fn s[X: Show](y: X) -> Int { y.show() }` was `E1214` (`receiver for 'Show::show' expected 'T', found 'X'`). It worked only when the function's parameter was also called `T`, and one function could not call a method on two parameters bounded by the same trait.
- `find_trait_bound_method` now also returns the trait's generic parameter names, and `check_method_call` substitutes the method's generics, the trait's generics and `Self` at once. Every occurrence of the trait's parameter in the method's parameters and result (`other: T`, `-> T`, `-> Option[T]`, `f: Fn(T) -> U`) is the bounded type parameter. The substitution is simultaneous, so a function parameter that happens to share the trait parameter's name but has another bound (`fn f[A: Combine, T: Size]`) is not confused with it. A trait with another number of parameters cannot be a bound (`E1259`); its parameters are now unbound and read as holes, so a call of its method adds no `E1214`/`E1202` after the `E1259`.
- Covered: several parameters and several bounds (`A: Combine + Size`), `where` clauses (folded into the function's bounds), bounded method parameters of inherent `impl` methods (also on generic structs), bare `self` and `Self` in trait signatures, closures and loops in the generic body, and files with a `module` line. A method on no bound of the parameter is still `E1228`. Code generation is unchanged: it instantiates the generic function and resolves the method on the concrete type. No new diagnostic codes.
- Not changed by #514: passing a bounded type parameter on to another bounded generic function (`fn outer[T: Show](y: T) -> Int { inner(y) }` with `fn inner[T: Show]`) was `E1258` (`type 'T' does not satisfy trait bound`) for any parameter name, because `trait_is_implemented_for` looks only at `impl` blocks. #515 fixed it (next section).
- Tests: `typecheck::trait_bound_method_tests` (the issue program with `X` and `T`; `where`, bare `self`, `Self`; two parameters with one trait, two bounds on one parameter, a function `T` with another bound; the trait parameter in parameters, results, `Option` and `Fn`; inherent and generic-struct `impl` methods; `E1214`, `E1202`, `E1204` with substituted types; `E1228` for methods on no bound; no cascade after `E1259`), `tests/check_build_parity_tests.rs` (`bound_trait_methods_build_whatever_the_parameter_is_called`), `tests/execution_tests.rs` (`exec_bound_trait_methods_run_whatever_the_parameter_is_called`). Example: `examples/core/bound_trait_methods.aic` (runs, prints 42).

### Bounds on Struct and Enum Generic Parameters (TRAIT-T11, #515)

- Before #515, the resolver kept only the names of struct and enum generic parameters (`StructInfo::generics`, `EnumInfo::generics`), so a bound written on one (`struct S[T: Show]`) was parsed and ignored: `struct S[T: Nope]` and `S { v: 1 }` without `impl Show[Int]` passed `aic check`. Separately, the bound check at a call (`trait_is_implemented_for`) looked only at `impl` blocks, so a bounded type parameter did not satisfy a bound: `fn outer[T: Show](y: T) -> Int { inner(y) }` with `fn inner[T: Show]` was `E1258`.
- `StructInfo` and `EnumInfo` (`src/resolver.rs`) now carry `generic_bounds`, one list per parameter. In `src/typecheck.rs`, the `E1259` check of function bounds moved into `check_generic_param_bounds`, which `run` also calls for struct and enum declarations and `check_type_alias_item` for type alias parameters (unknown trait, or a trait whose arity is not 1; `pub(crate)` traits of another package stay `E2102`).
- The checker tracks the bounds of the type parameters in scope (`type_param_bounds_in_scope`, set with `type_params_in_scope` by `enter_type_params`): a function's or method's own bounds (inline and `where`, which the parser folds into the parameter), a struct's or enum's own bounds, in a trait signature `Self` and the trait's own parameter bound by that trait plus the method's own bounds, and in an `impl` header the union of the bounds its methods declare for each name. `type_satisfies_trait_bound` answers a bound: `Send`/`Sync` by the marker rules as before, a type parameter in scope by its own bounds, and any other type by `trait_is_implemented_for`. Both call-site bound checks (`check_expr` calls and `preflight_validate_call`) use it, and their help for a type parameter says ``add the bound to 'T' (`T: Show`)``.
- Written types: every former caller of `check_generic_arity` now calls `check_written_type`, which runs the arity check and, if it added no error (no cascade after `E1228`, `E1250` or `E1313`), `check_type_bounds`. That walks the alias-expanded type and calls `check_type_argument_bounds` for each struct or enum it applies, nested ones included (`Option[Holder[Bool]]`, tuples, `Fn` types). It is skipped when no struct or enum in the program declares a bound (`has_bounded_type_decls`). A generic parameter in scope shadows a struct or enum of its name. Bounds whose trait is unknown or has the wrong arity are skipped (already `E1259` at the declaration).
- Literals and constructors: the struct literal path (which also handles tuple-struct constructors and `Enum::Variant { .. }` payloads) and the enum constructor path call `check_type_argument_bounds` with the inferred type arguments. `args_not_fixed_by_expected` replaces by `<?>` each argument that the expected type already fixed to the same type, because that type was written elsewhere and checked there (an annotation, a signature, a field) or came from an earlier value, so `let h: Holder[Bool] = Holder { v: false };` is one `E1258`.
- Not implied: a type parameter applied to a bounded type needs the bound itself (`fn wrap[U](x: U) -> Holder[U]` is `E1258`), as in Rust. Codegen is unchanged: it monomorphizes the concrete instances, which now satisfy the bounds. No new diagnostic codes; `E1258` messages for a struct or enum name it (`type 'Bool' does not satisfy trait bound 'T: Show' of struct 'Holder'`).
- Tests: `typecheck::struct_enum_bound_tests` (the three issue programs; tuple structs and multi-bounds; arity-2 bound traits with no cascade; literals, tuple-struct and enum constructors, explicit variant type arguments, nested literals; written types in parameters, returns, `Option`, tuples, `Fn`, fields, payloads, aliases, `let`, closures and `impl` headers; one report for an annotated literal; satisfied bounds; type parameters satisfying bounds through inline, `where`, struct, `impl` method and trait bounds; unbounded or differently bounded parameters; bounded parameters passed to bounded functions; no `E1258` after `E1228`/`E1250`), `tests/check_build_parity_tests.rs` (`bounded_struct_and_enum_parameters_agree_between_check_and_build`), `tests/execution_tests.rs` (`exec_bounded_struct_and_enum_parameters_run`). Examples: `examples/core/bounded_type_parameters.aic` (runs, prints 42) and `examples/core/bounded_type_parameters_invalid.aic` (`E1258` only).

## Constants as Patterns (#569)

- Parser: a bare name with a capital letter and each path stay `PatternKind::Variant` without arguments. A path before or after `..`/`..=` is `ast::RangeBound::Const { name, span }` (`parse_pattern_path`).
- Names: `type_names::constant_in_pattern` gives a constant the separate name that it has when two modules declare one. Variables hide no constant in a pattern.
- Checker: `src/typecheck/constant_patterns.rs`. The values of constants are known only after all bodies are checked (`evaluate_compile_time_values`), so the check has two steps. `check_constant_pattern` and `check_constant_bounds` check the type and note the constant. `check_match_later` notes a `match` with a constant in an arm. `finish_constant_patterns` then puts a literal for each constant into `pattern_rewrites` and compares the arms with these literals (`E1251`, `E1290` and the others). A `match` without a constant has only the first step, as before.
- Later passes and code generation see only literals. A `Const` bound that reaches code generation is an error of the compiler.
- Tests: `tests/constant_pattern_tests.rs`. Examples: `examples/core/constant_patterns.aic` and `examples/core/constant_patterns_invalid.aic`.

## Validation Inventory

### Tests

- Library/unit tests in:
  - `src/package_workflow.rs`
  - `src/docgen.rs`
  - `src/std_policy.rs`
  - `src/fuzzing.rs`
  - `src/differential.rs`
  - `src/execution_matrix.rs`
  - `src/perf_gate.rs`
  - `tests/unit_tests.rs`
  - `tests/diagnostic_catalog_tests.rs` (every catalog trigger/fix program)
- Runtime/execution tests in:
  - `tests/execution_tests.rs`
  - `tests/e8_matrix_tests.rs`
  - `tests/e8_conformance_tests.rs`
  - `tests/e8_fuzz_tests.rs`
  - `tests/e8_differential_tests.rs`
  - `tests/e8_perf_tests.rs`
  - `tests/e9_release_ops_tests.rs`

### Examples

- `examples/e6/std_smoke.aic`
- `examples/e6/pkg_app/`
- `examples/e6/deps_checksum.aic`
- `examples/e6/doc_sample.aic`
- `examples/e6/deprecated_api_use.aic`
- `examples/e7/cli_smoke.aic`
- `examples/e7/diag_errors.aic`
- `examples/e7/explain_trigger.aic`
- `examples/e7/suggest_effects_demo.aic`
- `examples/e7/lsp_project/`
- `examples/e7/harness/`
- `examples/e8/conformance_pack/`
- `examples/e8/roundtrip_random_seed.aic`
- `examples/e8/matrix_program.aic`
- `examples/e8/large_project_bench/`
- `examples/e9/sandbox_smoke.aic`
- `examples/data/bitwise_protocol.aic`
- `examples/data/char_ops.aic`
- `examples/data/template_literals.aic`
- `examples/io/tcp_echo_client.aic`

Examples are integrated into `scripts/ci/examples.sh`. The script writes all
scratch output (including captured stdout/stderr of each example) under its
per-run `ARTIFACT_DIR` (`mktemp -d`, removed by an `EXIT` trap); use
`"$EXAMPLE_OUT"`, `"$EXAMPLE_ERR"`, or a path under `"$ARTIFACT_DIR"` for new
checks, never a fixed `/tmp/...` path, so concurrent runs from different
worktrees stay isolated.

The `expect_...` functions run their check with `in_parallel`, next to the
others: a process group with its own `TMPDIR`, `EXAMPLE_OUT` and `EXAMPLE_ERR`.
`finish_jobs` waits for them and fails when one failed. A command that changes
an example folder, or reads what another check wrote, comes after
`finish_jobs`. Bash 3.2 does not stop at a `[[ ... ]]` that is false, so a check
uses `if` and `exit 1`.

## Std Essentials: Secure Random, Assertions (REL-T7, #498)

- `std.rand` gains `secure_bytes`, `secure_int` and `secure_range` (`Result[_, RandError]`, `effects { rand }`). Their intrinsics (`aic_rand_secure_*_intrinsic`) are bound in `INTRINSIC_BINDING_EXPECTATIONS` to `aic_rt_rand_secure_bytes` / `_int` / `_range`, lowered in `src/codegen/generator_io.rs` (`gen_rand_secure_*_call`, `wrap_rand_result`; error codes 1/2/3 map to `InvalidInput` / `Unavailable` / `Internal`). The runtime (`src/codegen/runtime/part01.c`) reads the OS generator through `aic_rt_os_random_fill`: `BCryptGenRandom` (Windows, linked with `-lbcrypt`), `getrandom` (Linux, `/dev/urandom` on `ENOSYS`), `getentropy` (macOS, FreeBSD, OpenBSD), `/dev/urandom` elsewhere. There is no PRNG fallback, and the test seeds do not apply. `aic_rt_crypto_fill_random` (behind `crypto.random_bytes`) now uses the same function; it used to fall back to the seeded PRNG, and always used it on Windows.
- `std.testing` (`std/testing.aic`) provides `assert`, `assert_eq`, `assert_ne`, the `_msg` forms and `fail`. `assert_eq[T: AssertValue]` prints both values; `AssertValue` is implemented for the integer and float types, `Bool`, `Char` and `String`. The report format is documented in `docs/std-api/testing.md`.
- Time limit of a test (`--timeout`): `src/test_program/run.rs` runs every program of `aic test` and `aic coverage`. Two threads read what the program writes, and the runner waits for the end of both outputs until the deadline; so it needs no polling for a program that ends in time. An attribute or property test keeps its text in the mock buffers of `runtime/part01.c`, where the runner cannot see it: `aic_rt_mock_stop_over_limit` ends the program at the same 64 MiB, with exit code 72 and a message, and the runner takes both together as the sign. `RunSettings` carries the limit and the recorder of `aic coverage` to the three runners. Tests: `tests/test_time_limit_tests.rs`. Example: `examples/test/endless_loop.aic`.
- Test runners: `test_harness::parse_assertion_failure` reads the report from a failed test's output into `HarnessCase.assertion` (`aic test --json`).
- Compiler fixes found on the way:
  - Trait-bound method calls (`v.show()` with `T: Show`) failed with `E1228` in any file with a `module` line: `find_trait_bound_method` looked the current function up by its `module::name` key in the bare-name map. It now uses `fn_sig_for_key` and `lookup_trait_info`.
  - `Char` receivers were missing from codegen's `method_receiver_type_name` (`E5012` for `impl Trait[Char]` methods).
  - `Ok(())` and any `()` payload built by `gen_variant_constructor` emitted a `void` slot that clang rejected; unit payloads now use the `i8 0` slot the other variant builders use.
  - A resource local (`Map`, `Set`, file handle, ...) moved into a returned struct or enum (`Holder { m: m }`, `Ok(Holder { m: m })`) was closed at function exit, so the caller got an empty map. Tail and `return` move-marking now runs when the returned type contains such a resource (`type_contains_explicit_drop`), not only when it is one.
  - Panics inside functions of other modules printed a line and column of the entry file. Now they name their own file (`src/codegen/panic_place.rs`).
- Tests: `tests/std_essentials_tests.rs`; unit tests for the report parser in `src/test_harness.rs`.
- Examples: `examples/crypto/secure_token.aic`, `examples/test/std_testing_asserts.aic`; `examples/e7/test_framework/tests.aic` now imports `std.testing` and passes `aic check`.

## Docs Match the Implementation (REL-T2, #475)

- Doc code blocks: `tests/doc_code_blocks_tests.rs` takes every Markdown file that git tracks (`git ls-files`, so a developer's untracked notes never fail `make ci`; outside a git checkout it walks the directory tree instead), skips hidden directories, `target`, `graphify-out` and `node_modules`, and compiles each fenced block whose info string starts with `aic`. `aic` blocks must pass `aic check` and `aic build --artifact obj --all-functions`; `aic fragment` blocks are skipped on purpose; `aic error=E1234,E5678` blocks must fail `aic check` with each listed code. Any other word after `aic` fails the test. It runs the CLI binary (`CARGO_BIN_EXE_aic`) on up to 8 threads in a temporary directory, and `make docs-check` (part of `make ci`) runs it. `AIC_DOC_TEST_FILTER=<path substring>` limits it to some files. Author rules: `docs/contributing.md`, "Code blocks in docs".
- When you change behaviour that a doc example shows, the doc test fails until the example is updated. Prefer a whole program over `fragment`; use `error=` for wrong examples so the code they show stays the code the compiler reports.
- Links: `tests/doc_links_tests.rs`, also run by `make docs-check`, checks each link to a file or a heading of this repository in the pages of its list `PAGES`, and that `Cargo.toml`, the README, `COPYRIGHT.md` and the editor extension name the same license.
- Grammar: `docs/grammar.ebnf` (`mvp-grammar-v8`, `GRAMMAR_VERSION` in `src/main.rs`) is checked by `tests/grammar_conformance_tests.rs`, also run by `make docs-check`: the EBNF file must be well formed (no undefined, duplicate or unreachable rules); every lexer keyword and `TokenKind` must appear in it (contextual keywords are listed in the test); 2000 programs generated from it with a fixed seed must parse with no error, and every alternative must be generated at least once; an Earley recognizer must accept every file under `examples/`, `tests/golden/` and `std/` that the parser accepts. Restrictions that EBNF cannot state are listed in the grammar header (rules L1 to L5). A parser change that adds syntax fails this test until the grammar has it.
- Memory: `docs/reference/memory.md` "What is freed today" is the source for what is and is not freed (heap data is not freed until MEM-T2, #470). Update it in the same change as any MEM item.
- README status: the `## Status` matrix in `README.md` lists each area as Works, Partial, Not yet or Frozen with the open roadmap items. Update the row when a roadmap item lands.
- `AICore_Analysis.md` and `REST_Microservice_Issues.md` moved to `docs/archive/` with an "out of date" banner; their code blocks are `aic fragment`.

## Patch Operations (#531)

- `src/patch_protocol.rs` has the document, its operations and `PatchedProject`: the project with the texts that are not written yet. `src/patch_protocol/edits.rs` plans the edits of one operation in the text of one file. `src/patch_protocol/write.rs` writes all files or none.
- `PatchedProject::apply` runs the operations one after the other on texts in memory. A document with a conflict leaves the project as it was. `aic session merge` applies the documents of its plan to one `PatchedProject`, so it copies nothing.
- The type check runs the frontend with these texts (`run_frontend_with_sources`) on the project in its place, so a dependency such as `../util` is found. The package loader finds a file that has a text and is not on the disk (`has_file` and `index_root` in `src/package_loader.rs`). The check runs once, after the last operation: the main program, then each changed file that no checked program uses. When there is an error, `find_errors` looks at the texts after each operation, from the last one back, for the operation that brought it.
- `Tails` in `edits.rs` keeps the order of the document. It has the end of what earlier operations put after each anchor, and it follows the edits of every operation.
- `parser::parse_with_item_ranges` gives the range of each item with its attributes, its `pub` and its `;`. `Item::span` leaves these out. Use it when text goes before or after an item.
- To add an operation: a variant of `PatchOperation` with its `target`, a function in `edits.rs`, an arm in `plan_operation` and in `Progress::claim`, its symbols in `touched_symbols_for_document` (`src/session.rs`), the schema `patch-request.schema.json`, and `patch-authoring.md`.
- Versions of the protocol (#588): `CLI_JSON_PROTOCOL_DEFAULT_VERSION` in `src/cli_contract.rs` is the version of an answer without `--protocol`, and it stays `1.0` for older clients. `parse_protocol_flag` reads the flag, and `NEWER_SCHEMAS` has the schema file of each later version. A new field of an answer needs a new version with a schema file of its own when the schema of the old one has `additionalProperties: false`.
- Receipts (#588, `src/patch_protocol/receipt.rs`): `receipt_of` collects what the last document depended on: the texts in `PatchedProject::files`, the files that the type checks read (`PatchedProject::checked`), `package_files`, and all sources when an operation searches its symbol. An apply compares three times: `check_document` before the planning, so that the answer names the changed files and not an operation that does not fit any more; `check_same` after it, which finds a file that the receipt does not have; and `check_files` in `write_files`, when only the renames are left. A new thing that decides an edit has to go into the receipt. `StagedWrite::replace` looks at the text of a file once more after it moved the file away.
- Text that goes into a file gets its indentation from `indent_lines`, which leaves the lines inside a string as they are.
- Tests: `src/patch_protocol/tests.rs` (`with_fault` makes a write fail at a chosen step, or changes a file at this moment), `patch_command_*` in `tests/e7_cli_tests.rs`, and `a_merge_sees_the_files_and_items_that_documents_add` in `src/session.rs`. Example: `examples/e7/patch_protocol/patches/new_file_patch.json`.

## Pages of `aic context` (#589)

- `src/context_query.rs` makes the whole report. `src/context_query/pages.rs` cuts it: `Cutter::cut` gets each section after the sorting and gives the page, its counts and the cursor of the next page. The parameter modes come after that, for the functions of the page only.
- A cursor is `<section>.<offset>.<query>.<state>`. `query` is a digest of the entry file, the target and the depth. `state` is a digest of the version of `aic`, of `revision`, and of the entries of the section in their order. The entries are in it because a file can change between the analysis and `revision_of`. A new option that changes the entries has to go into `query`.
- `CallGraph::reach` finds what a list of functions leaves out: functions one call farther than the depth, and modules that the symbol index of the project does not have.
- `ContextReport` always has the pages, and the text output shows them. `without_pages` gives the answer of version 1.0.

## Comments and Examples of Std (#534)

- `scripts/ci/std_doc_coverage.py` (`make std-doc-check`) finds declarations of `std/*.aic` without a comment, and lines with placeholder text (`PLACEHOLDER_RE`). `scripts/ci/std_doc_placeholders.json` had the number of placeholder lines for each unfinished module. It is empty since #572, so every such line is an error. `--update` never adds one.
- When you add a function to `std`, write a real comment with its edge cases and an example. The gate refuses placeholder text, and a test fails without the example.
- `tests/std_doc_examples_tests.rs` runs each `## Example` of all modules, which `finished_modules!` lists, also those of the methods in an `impl` of a type. A method of a trait and a `pub(crate) fn` need no example. It puts the examples with the same imports into one program, and each of them prints when it begins and ends. So an example that panics, or that leaves early through `else { return }`, fails with its name. It also tests the gate.
- The rules for the text are in `docs/std-api/index.md` ("Comments in std").

## `if` / `match` Branch Types for Codegen (E5016 / E5007)

- Codegen lowers the branches of an `if` or `match` one at a time and stores each into a result slot. A branch such as `None`, `Err(e)` or `Ok("x")` gets its full type only from a sibling branch, so without an expected type it lowered to an incomplete type (`Option[<?>]`) and codegen reported `E5016` (match) or `E5007` (if) on programs `aic check` accepts.
- The checker now records the type of every `if` and `match` expression in `expr_type_hints` (`Checker::record_branching_expr_type`, called from `check_expr_with_expected`): the merged branch type when it is complete, else a complete expected type the branches agree with. `()`, `!` and types that still contain `<?>` are not recorded. The type may name the enclosing function's type parameters (`Option[T]`).
- `gen_expr_with_expected` uses the hint as the expected type when the caller passes none (`parse_expr_type_hint`). Inside a generic instance it substitutes `active_type_bindings` first. A hint for an `if` / `match` that codegen cannot lower (a closure type, a type parameter of a lifted closure) is dropped without a diagnostic, and the branches are lowered as before.
- The context-free branch may come first or last; nested payloads (`Some(Err("x"))`, `Some(None)`), guarded arms, tuple, Bool and String scrutinees, `else if` chains and generic functions are covered.
- Tests: `exec_match_arm_constructor_without_type_context`, `exec_if_branch_constructor_without_type_context` and `exec_branch_constructor_without_type_context_nested_and_generic` in `tests/execution_tests.rs`; `branching_expression_types_are_recorded_for_codegen` in `src/typecheck.rs`.
- Block-bodied arms: `gen_expr_with_expected` lowers `ExprKind::Block` and `ExprKind::UnsafeBlock` with `gen_block_with_expected_tail`, so the expected type (passed in, or the `match` hint) reaches the block's tail. Before, it called `gen_block`, which dropped the type, and an arm such as `Some(v) => { let y = v + 1; Ok(y) }` failed with `E5016` even under an annotated `let` or a known return type. `if` branches already used `gen_block_with_expected_tail`. The same path covers nested blocks (`{ let a = v; { Ok(a) } }`), `unsafe { .. }` arms and an annotated `let x: T = { ..; None }`.
- A block tail whose expected type contains a resource (`type_contains_explicit_drop`) marks the resource locals it moves (`Ok(Holder { m: m })`), so the block does not close them when it ends; this is the same rule as for function tails and `if` branches.
- The checker side is unchanged. It still reports real mismatches in block-bodied arms: `E1221` when arms disagree, `E1204` against an annotated `let`, `E1202` against the return type. It cannot infer a user generic enum from sibling arms (`Right(s)` / `Left(d)` without context is `E1212`), so that case needs an annotation and check and build agree.
- Tests: `exec_match_arm_block_constructor_without_type_context` and `exec_match_arm_block_moves_resource_into_constructor` in `tests/execution_tests.rs`; `block_bodied_match_arms_ending_in_constructors_build` and `block_bodied_match_arms_with_wrong_types_still_fail_check` in `tests/check_build_parity_tests.rs`. Example: `examples/core/match_arm_block_constructors.aic` (run, prints `42`). The `docs/io-cookbook.md` frame example no longer annotates its `Ok(buf)` tail.

## Std Types Need Their Module (E1313)

- `Vec`, `Map`, `Set`, `Deque`, `Bytes`, `ByteBuffer`, `JsonValue`, and `Box` are known to the checker by name, but they are not prelude types. Code generation takes their layout from the struct in `std.vec`, `std.map`, `std.set`, `std.deque`, `std.bytes`, `std.buffer`, or `std.json`.
- `check_type_name_known` in `src/typecheck.rs` calls `check_std_module_type_loaded`, which reports `E1313` when one of these names is used in a type position and no struct, enum, alias, or generic parameter of that name is visible. The help line names the `import` to add (mapping in `std_module_for_type`).
- A module loaded through another import (for example `std.vec` through `std.string`) satisfies the check, because code generation then has the layout. A user declaration with the same name shadows the std type.
- Without this check, such programs passed `aic check` and failed `aic build` with `E5019`, which broke the check/build parity gate (`tests/check_build_parity_tests.rs`).
- Examples: `examples/core/std_type_without_import_invalid.aic` (check-fail) and `examples/core/std_type_with_import.aic` (run, prints `2`).

## The Self-Host Compiler Is A Demonstrator (SELF-T0, #563)

- Decision, milestones and the rules for the frozen compiler: `docs/selfhost/port-decision.md`. `docs/selfhost/scope-decision.md` is a short page that points to it, because issues and code comments name it.
- What the compiler can and cannot do is a table in `docs/selfhost/README.md`. `scripts/selfhost/check_statements.py` reads the commands and the expected results from that table and runs them. A new statement about the compiler goes into the table, with its command. The programs are in `tests/selfhost/statements/`.
- `aic build`: `run_selfhost_build` in `src/main.rs` refuses the modes `selfhost`, `supported` and `default` for inputs outside of `compiler/aic/` (exit code 2), and prints a warning for `experimental`.
- Tests: `selfhost_statements_of_the_documents_are_true`, `no_document_presents_the_selfhost_compiler_as_a_choice_for_programs` and `selfhost_scope_decision_is_recorded_and_enforced` in `tests/selfhost_parity_tests.rs`, and `build_refuses_the_selfhost_compiler_for_programs` in `tests/e9_release_ops_tests.rs`.

## Safe Extension Checklist

1. Keep lockfile schema deterministic; sort dependencies and outputs.
2. Do not bypass checksum validation when lockfile is present.
3. Keep offline mode conservative: fail fast on missing/corrupted cache.
4. When changing std API surface, update baseline intentionally and review deprecations.
5. Keep new diagnostics registered in `diagnostic registry`.
6. Run `make ci` before commit.
7. For E8 changes, update corpus/budget docs and ensure `make test-e8` remains deterministic.
8. For E9 changes, run `make test-e9`, `make security-audit`, and `make repro-check`.
