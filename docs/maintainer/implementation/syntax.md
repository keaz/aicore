# Implementation Notes: Syntax

*For the maintainer of Liyana.*

Lexer, parser, formatter, statements, expressions and patterns. The [index](../ai-agent-implementation.md) has the other parts.

## Source Formatter Trivia (`liyana fmt`)

- `lexer::lex_with_comments` returns `Comment { text, span }` for every `//` and `/* */` comment. Plain `lexer::lex` scans the same bytes and reports the same errors without allocating comment text.
- `formatter::format_source(source, file)` is the only entry point for formatting a file a person wrote. It prints from the IR and threads a `SourceContext` (source text, tokens, comment cursor) through the printer:
  - comments are flushed before each item, attribute, statement, block tail, struct field, enum variant, trait/impl method, match arm, item of a list, and closing `}`; a comment on the same line after an element is appended to that line;
  - comments inside a part that has no line of its own are flushed above the element or the list item around it (`first_nested_region` finds where the element's own comment slots start);
  - literal tokens are re-emitted from source by exact span (`0xFF`, escapes, template prefix); `self` receivers come from source tokens because the IR drops `&`/`&mut`;
  - lowered sugar is re-sugared: `for` (range and iterator protocol), `else if`, tuple `let` (`__tuple_let_N` temporaries), and the synthesized `Name::default` function for defaulted structs is skipped.
- Line breaks (`src/formatter/layout.rs`, `LINE_WIDTH = 100`): the printer writes the text of an element on one line and records marks at the places where a line can end: `Layout::open` and `close` around a group (a list or a chain), `Layout::line_break` and `last_break` between its parts. `Layout::finish` then breaks the groups that do not fit, from the outer to the inner ones, and adds the indentation. What was on several lines for another reason (a block, a kept list) breaks the groups around it, so a second run finds the same layout.
- Lists (`src/formatter/lists.rs`): each comma-separated list goes through `Printer::list`, with the brackets of the source, so that a comma after the last item or a comment between the items keeps the lines. A new form with a comma-separated list has to use it too, and a new chain or clause has to open a group.
- Parentheses: `Printer::operand` keeps written parentheses only where `is_clearer_in_parens` says so (`&&` in `||`, mixed bit operations).
- Files and folders (`src/format_files.rs`): `format_path` gives an `Outcome` for each file; the command in `src/main.rs` only prints them and picks the exit code.
- `format_source` re-parses its output and compares comment texts plus the span-free, canonicalized AST (`verify_formatted`). Any mismatch returns `FormatError::Verification`, and `liyana fmt` exits `3` without writing.
- `formatter::format_program(&ir)` remains the trivia-free printer for generated code (synthesize, scaffold, differential, fuzzing).
- When adding syntax that the parser lowers, extend the printer to re-sugar it; `tests/formatter_tests.rs` formats every checked-in `.liy` file and fails on a guard trip, a changed comment, or a non-idempotent result.
- User guide: [`docs/agent-tooling/commands/liyana-fmt.md`](../../agent-tooling/commands/liyana-fmt.md).

## Text ownership during parsing and IR construction

- The parser owns its token vector. Once it consumes an identifier or a literal, it can move the string into the AST. The token keeps its kind and byte span. A failed identifier read leaves the token intact. Reading by index charges the same step budget as reading by reference.
- Keep names after `fn` available for the macro fix in `parser/macros.rs`. Keep module and import path segments available when recovery replays a header. A retry of the full parser for a foreign form starts with fresh tokens.
- Desugaring a tuple or a loop moves the expressions into the generated statements. Capture the original span before moving the expression. Generated names and shadowing still follow source order.
- The loader keeps its item-to-module table. The IR builder prepares a separate table of generated names only for programs with an `impl`, a trait default or a trait contract. Struct defaults and refinement constructors still use their declaring module.
- The IR builder borrows simple type names for lookup. The existing per-program type table owns each new spelling, including the canonical spelling for a primitive type. Source tools keep the written spelling. Neither a name nor a type ID keeps an old source revision alive.

This program shadows `value` in a tuple binding and returns zero. The original `value` is still in scope on the right-hand side.

```liyana
// Keep λ in the original byte positions.
fn main() -> Int {
    let value = 41;
    let (value, delta) = (value, 1);
    let text = f"λ={value + delta}";
    if text == "λ=42" { 0 } else { 1 }
}
```

## Limits for Levels (`E1381`)

- The compiler calls itself for each level of a program, in every phase. So the limits are in one place, the parser: `src/parser/levels.rs` has `MOST_LEVELS`, `MOST_BLOCK_LEVELS`, `MOST_LOOP_LEVELS` and `MOST_TYPE_LEVELS`. No later phase needs a limit for the syntax tree.
- A parse function that can call itself runs in `nested`, `nested_type`, `nested_block` or `nested_loop`. A loop of the parser that puts what it has into a new node (operators, method calls, `else if`) calls `wrap_in_level` for it, because the tree gets higher without a call. A new form of the language needs one of them, and a row in `DEEP` in `tests/deep_code_tests.rs`.
- After the limit the parser reads the rest as the end of the file, and `E1381` is the only error.
- Threads that run the compiler have `COMPILER_THREAD_STACK_BYTES` (`src/driver.rs`). A level needs up to 190 KiB in a build without optimization. Start such a thread with `run_on_compiler_stack`.
- A type can be far larger than the program. `src/typecheck/type_size.rs` has the limit for types that the type checker makes. It stops the type checker, because each further step would make a larger one.
- Work that starts again for each level grows with a power of the depth. An analysis that searches for a state that does not change (`src/last_use.rs`, `src/ownership/data.rs`) has one search for a whole nest of loops, not one for each loop. A receiver of a method call is checked once (the field `receiver` in `src/typecheck.rs`).
- `liyana ir --emit json` indents at most 100 levels (`src/json_text.rs`).

## Named Function Arguments (`[ERGO-T6]`)

- Parser contract: call sites support `name: value` in argument lists and carry labels via `arg_names: Vec<Option<String>>` on AST/IR call nodes.
- Typechecker contract (`src/typecheck.rs`):
  - validates named arguments against declared parameter names
  - enforces positional-then-named ordering (`E1092` on violations)
  - reports unknown/duplicate/missing named parameters with `E1213` and nearest-name suggestions
- Lowering contract: `src/driver.rs` applies `call_arg_orders` after typecheck so downstream passes/codegen receive parameter-order arguments.
- Current limitation: named arguments are rejected for method syntax and first-class `Fn(...)` values because parameter names are not preserved in those call paths.

```liyana
fn connect(host: Int, port: Int, timeout_ms: Int, retry: Bool) -> Int {
    if retry { host + port + timeout_ms } else { 0 }
}

fn main() -> Int {
    connect(timeout_ms: 30, retry: true, host: 10, port: 2)
}
```

## Place Assignment and `&mut self` (SYNTAX-T1, #448)

- Language surface: `p.x = v`, `p.a.b = v`, `t.0 = v`, `t.1.0 = v`, `v[i] = x`, `items[i].qty = x`, and `self.n = v` / `self = v` in `&mut self` methods. Rules and diagnostics are in `docs/reference/statements.md`.
- Data model:
  - `ast::Stmt::Assign` / `ir::Stmt::Assign` carry `path: Vec<PlaceProjection>` after the root `target`.
  - The IR builder binds each index expression to a hidden `$place_index<N>` local (`ir_builder::PLACE_INDEX_BINDING_PREFIX`) emitted just before the assignment; `ir::PlaceProjection::Index` names that binding. The formatter prints the expression back inside the brackets.
  - `Param.mutable_receiver` marks a `&mut self` receiver; the resolver copies it to `FunctionInfo.mutable_receiver`.
- Checker (`src/typecheck.rs`): `place_type` types the path (`E1297`, `E1298`); `check_mutability` (`src/typecheck/mutability.rs`) checks the root, and the ownership pass borrows and moves; `mutable_receiver_calls` records `&mut self` calls so `check_mutable_receiver_call` and the closure capture check can validate the receiver.
- Codegen (`src/codegen/generator_place.rs`): a place assignment rebuilds each level (`insertvalue` for structs and tuples, `aic_rt_vec_set` for `Vec`), re-runs invariant helpers, and stores the new root. A `&mut self` function takes its receiver as `T*`; callers pass the receiver's storage address (`place_address`) or spill a temporary.
- Invariants around a receiver: `call_on_place` runs the invariant helpers of the structs around the receiver after the call, from the inside out (`ir::fields_around`), while a scope owns the result. The other passes know of this read: `Lowering::call` in `src/last_use.rs` (by the names of the fields, since it has no types), `with_invariant` in `src/ownership/data.rs`, `read_by_invariants` in `src/ownership.rs` (`E1277`, also for an assignment), and `check_total_receiver` in `src/typecheck.rs` (`E2015`).
- Verification: `tests/execution_tests.rs` (`exec_place_assignment_*`, `exec_mutable_self_methods_update_the_callers_value`, `exec_field_assignment_rechecks_struct_invariants`, `exec_mutable_self_calls_recheck_the_invariants_around_the_receiver`, `exec_vec_index_assignment_out_of_bounds_panics`), `tests/panic_cleanup_tests.rs` (`a_method_that_breaks_an_invariant_around_its_receiver_panics`), `tests/ownership_tests.rs` (`an_invariant_that_is_checked_again_reads_its_fields`), `src/typecheck.rs` tests (`place_assignment_targets_are_type_checked`, `mutable_self_receivers_are_checked`, `trait_impl_receiver_mode_must_match`), `src/parser.rs` tests, and `examples/core/place_assignment.liy`.

## `match`

- **Two lowerings (`src/codegen/generator_match.rs`).** `gen_match_cases` takes a `match` on a `Bool` or an enum whose patterns are flat (`match_needs_general_lowering`): it jumps on the value or the tag. `gen_match_general` tests the arms one after the other. Tuples with flat patterns have `gen_match_tuple`.
- **The code of an arm exists once.** Many variants can use one arm: `other => ..`, `_ => ..`, or `A(x) | B(x) => ..`. The body can contain another `match`, so a copy for each variant would multiply. The cases of an arm jump to the same label. When its guard is false, `push_case_jump` sends each case to its own next arm, with a second `switch` only when these differ.
- **Names.** An arm for one variant, and one that names the whole value, binds with `bind_pattern_value`. The alternatives of `A(x) | B(x)` store into one slot (`gen_pattern_test`), and `bind_tested_names` declares it.
- The code of a function with a large enum, struct or tuple still grows with the number of fields, because values are passed and moved as a whole: about 12 KB without `--release` for `match v { V0(t) => t, other => rest(other) }` with 70 variants that hold a `String`. Copies and releases are calls of one function for each type (`memory_glue`).

Verification: `an_arm_for_many_variants_is_generated_once` in `tests/check_build_parity_tests.rs`, `a_function_that_binds_a_large_enum_adds_little_code` in `tests/execution_tests.rs` and `variants_that_share_an_arm_keep_their_own_values` in `tests/memory_management_tests.rs`.

## `&&` and `||`

The right operand runs only when the left one does not decide the result ([Expressions](../../reference/expressions.md)). Every pass treats it like a branch of an `if`:

- **Code generation.** `gen_logical` (`src/codegen/generator_control_flow.rs`) makes the branch and keeps the result in a stack slot. The right operand has a region of its own (`open_region`, `close_region`), so its temporaries end there. A `phi` would need the label of the block that ends the operand, and `current_label` is not kept up to date by every expression (an `await` for example). LLVM turns the slot into a `phi` in `--release`. The left operand is no operand hazard: only its `Bool` is left when the right one runs.
- **Ownership.** `src/ownership.rs` joins the states of both paths, `src/ownership/data.rs` does the same, and `src/last_use.rs` has a `Step::Choice`. A value with one owner that moves in the right operand gets a drop flag.
- **Checker.** The borrow check uses a copy of its state for the right operand. A right operand of type `!` is allowed.
- **Constants.** `eval_expr` in `src/const_eval.rs` ignores a division by zero, an overflow or a shift out of range in a right operand that does not run. Everything else in it is still an error.
- **Facts from `requires`.** The checks that a `requires` clause makes unnecessary are left out in the body only. The clause itself is generated without them, because its left side runs before its right side holds.
- **Tail calls.** When the function returns the value of the whole expression, a call in the right operand is a tail call: `ok(v[i]) && all(v, i + 1)`. `gen_logical` hands `FnCtx::tail_return_mode` on to the right operand only, and `src/ownership/data.rs` evaluates it with the need of the result, so that the parameters of such a function get the same modes as with `if`. `gen_return` sets the mode too, so `return a || f(x)` and `return if ...` are equal to the same tail expression.

Verification: `exec_logical_operators_run_the_right_side_only_when_it_decides`, `exec_the_right_side_of_a_logical_operator_can_leave_or_wait`, `exec_a_requires_clause_does_not_use_its_right_side_early` and `exec_tail_call_after_and_or_or_handles_one_million_steps` in `tests/execution_tests.rs`, `the_right_side_of_a_logical_operator_is_a_path_of_its_own` and `a_tail_call_after_and_or_or_releases_the_values_of_its_caller` in `tests/memory_management_tests.rs`. Example: `examples/core/short_circuit.liy`.

## String Ergonomics (SYNTAX-T12, #463)

- Language surface: `String + String`, string ordering, raw (`r"..."`, `r#"..."#`) and multiline (`"""..."""`) literals, interpolation of numbers, `Bool` and `Char`; `std.string` gains `byte_count`, `char_count` and `compare` (`byte_len`/`concat` would clash with `std.bytes` names in modules that import both). Rules: `docs/reference/expressions.md`, `docs/reference/syntax.md`.
- Lexer: `lex_raw_string` (`raw_string_hashes`) and `lex_multiline_string` (`dedent_multiline`) produce ordinary `String` tokens.
- Checker: `check_binary` types `String + String` as `String` and accepts string ordering. An interpolation argument of a scalar type is wrapped in the `$display` builtin (`ast::DISPLAY_BUILTIN`, recorded in `expr_rewrites`).
- Codegen/runtime: `gen_string_concat` calls `aic_rt_string_concat` (explicit lengths, so embedded NUL bytes survive); ordering compares the result of `aic_rt_string_compare`; `gen_display` widens integers to `i128` for `aic_rt_string_i128_to_string` (signed or unsigned) and uses `aic_rt_string_float_to_string`, `aic_rt_string_bool_to_string` and `aic_rt_string_from_char` (UTF-8).
- Text of floats (#526): `aic_rt_float_text` in `src/codegen/runtime/part01.c` is the only place that writes one. It tries 15, 16 and 17 digits (6 to 9 for a `Float32`, and from 1 for numbers close to zero) until the text reads back. The generator widens a `Float32` to `double` and passes `is_single`. A `Float32` text also reads back through `parse_float(..)` and `.to_f32()`, which round twice. At a power of two the closest text can fail where the next one above is right. Verification: `exec_floats_have_the_shortest_text_that_reads_back`, `exec_the_text_of_each_finite_float_reads_back` and `exec_parse_float_takes_decimal_numbers`; `examples/data/float_text.liy`.
- Floats with a chosen number of digits (#532, #639): `string.float_to_fixed`, `string.float_to_precision` and `string.float_to_exponent` share `gen_string_float_digits_call` and `aic_rt_float_with_digits` in `part03.c`. `printf` rounds, with at most 1074 decimals or 767 digits, and the runtime writes the point and the zeros, so the text does not depend on the locale and a large count needs no large buffer in the C library. A count that is too small and a text without memory end in `aic_rt_string_runtime_panic`. F-strings have no format specifiers: `format_specifier_help` in `src/parser.rs` writes the call for `{x:.3}` and `{x:.3e}`. Verification: `exec_floats_with_a_number_of_digits_agree_with_printf`, `exec_floats_have_a_chosen_number_of_digits`, `exec_a_wrong_number_of_digits_panics` and `a_format_specifier_names_the_function_to_call`; `examples/data/float_digits.liy`.
- User types: interpolation uses the core trait `Display`; see [Core Traits](types.md#core-traits-trait-t5-481).
- Verification: `exec_string_concatenation_ordering_literals_and_interpolation`, `string_concatenation_ordering_and_interpolation_are_checked`, `unit_typecheck_orders_strings_and_rejects_mixed_comparisons`, `unit_template_literal_shows_scalars_and_rejects_other_values`, `lexes_raw_and_multiline_strings`, formatter test `raw_and_multiline_strings_round_trip`, golden `case37_strings.liy`, `examples/core/string_ergonomics.liy`.

## Block Comments, Binary/Octal Literals and Digit Separators (SYNTAX-T13, #459)

- Lexer: `lex_block_comment` records nested `/* */` comments in the comment list that `lex_with_comments` returns, so `liyana fmt` keeps them like line comments (E0002 when unclosed). `lex_number` reads a radix prefix (`0x`, `0b`, `0o`) and `lex_digit_run` digits with `_` separators (E0003 for a digit outside the base or no digits). Tokens keep the source text in `raw_text`.
- `lexer::parse_int_literal_text` turns that text into its value (`u128`) for every radix and separator; the token keeps that exact value (see SYNTAX-T17 below).
- Verification: `lexes_binary_octal_literals_and_digit_separators`, `lexes_nested_block_comments_as_comments`, formatter test `block_comments_and_new_literals_round_trip`, `exec_binary_octal_and_separated_literals`, `examples/core/number_literals.liy`.

## Integer Literals Above `Int64::MAX` (SYNTAX-T17, #516)

- Values are exact from the lexer on. `IntLiteralToken::value` is the `u128` value of the digits; `push_int_literal` reports `E0004` only above `UInt128`'s maximum (with a help line naming it). Before, every value above `i64::MAX` without an `i128`/`u128` suffix was `E0004`, and the wide ones were stored truncated to `i64` with only the raw text exact.
- AST/IR: `ExprKind::Int(u128, meta)` holds the literal's exact magnitude (a `-` before it stays a `Unary` negation). `PatternKind::Int` and `RangeBound::Int` hold an `ast::IntPatternValue` (sign and `u128` magnitude, `-` folded in, `Ord`, `Display`, `to_i128`, `to_i128_wrapping`), so every value from `Int128`'s minimum to `UInt128`'s maximum fits. Serde writes a JSON number when the value fits `i64`/`u64` (unchanged IR for older programs) and a decimal string otherwise (`ast::int_literal_value_serde`, `IntPatternValue`'s own impls), so `serde_json::Value` round trips keep it exact. Synthesized literals (`make_int_expr`, `Int(0, None)`) are non-negative.
- Checker: `check_int_literal_expr` and `check_negated_int_literal_expr` go through `check_integer_literal`, which types the literal (suffix, else expected integer type, else `Int`) and reports `E1204` with the type's range in every case, including `Int` with no expected type (`let x = 9223372036854775808;`). Patterns use `integer_pattern_literal_value` for `E1234`; `check_range_pattern` orders bounds with `IntPatternValue`'s `Ord` (`E1309`); usefulness encodes with `to_i128_wrapping` (`UInt128`'s upper half as `encode_pattern_int` expects).
- Code generation prints the exact value (`i64 18446744073709551615`; LLVM reads it as its bits); `negated_int_literal_repr` and the pattern `icmp` constants use it too. The raw-text helper `parse_raw_int_literal_magnitude` is gone.
- `const_eval`: a constant holds an `ast::IntPatternValue` too (named `ExactInt` there), and `src/const_eval/exact_int.rs` has its arithmetic, so `UInt128` constants above `Int128`'s maximum are exact. Bitwise operators and shifts work on the 128 bits in two's complement and cut the result to the type (`from_bits`). `-literal` is evaluated by `eval_negated_literal`, so `-9223372036854775808` and `Int128`'s minimum are constants. Test `exec_uint128_constants_are_exact`.
- Other consumers that reason in `i64` take only literals that fit: `contracts::int_literal_i64` (verifier ranges and constants; `-9223372036854775808` included, wider literals keep their run-time check), `synthesize::literal_value`, `testgen::int_literal`, the repl (`eval_repl_expr`, which also evaluates `-literal` as a constant). `divisor_facts::plain_int_literal` uses `i128::try_from`. Integer attribute arguments must fit `Int` (`Parser::attribute_int_value`, `E0004`).
- The runtime gets a `UInt64` as the bits of an `int64_t`, so a function that takes one must not refuse negative numbers. `aic_rt_buffer_put_64_be` and `_le` in `src/codegen/runtime/part02.c` write both `Int64` and `UInt64` (test `exec_buffer_u64_codecs_take_every_value`).
- Verification: lexer `lexes_literals_above_int64_max_with_their_exact_value`, `reports_out_of_range_u128_literal_deterministically`; parser `literals_above_int64_max_keep_their_exact_value`, `attribute_integer_arguments_must_fit_int`; `ast::tests` (`IntPatternValue` order and serde); `const_eval::tests::negated_literals_reach_each_signed_minimum`; typecheck `literals_above_int64_max_fit_unsigned_64_bit_types_and_int64_minimum`, `literals_outside_their_type_are_e1204_and_e1234`, `range_patterns_above_int64_max_order_exactly`; `tests/check_build_parity_tests.rs` (`integer_literals_above_int64_max_check_and_build_alike`); `tests/execution_tests.rs` (`exec_integer_literals_above_int64_max_print_their_exact_values`, `exec_contract_with_literal_above_int64_max_is_checked_at_run_time`); `examples/core/integer_literal_limits.liy`, `examples/core/integer_literal_limits_invalid.liy` (`E1204`).

## Types of Number Literals

- The rule is in `docs/reference/types.md` (Number literals): the expected type, then a value beside the literal, then `Int` or `Float64`.
- `ir::Expr::has_untyped_number` says whether the type of a value depends on a literal without a suffix (`3`, `~(1 + 2)`, `Some(3)`, `[1, 2]`, an `if` with literals in both branches). When one side of a construct is such a value and the other is not, the checker checks the other side first and passes its type on. `src/typecheck/number_literals.rs` has the helpers. The places are: operands, bounds of a range, elements of a list, arguments of a generic call (`argument_order`), fields and payloads of a generic type, branches and arms.
- `check_generic_parts` (`src/typecheck/generic_parts.rs`) checks the parts of a struct literal or a variant in this order, and then again each part whose type stayed open, as a generic call does with its arguments. So `Node { kids: [], item: 1.5 }` needs no annotation.
- `context_from` checks an expression only to know its type and drops the findings. The caller checks it again.
- The checker builds a list literal from calls of `vec.vec_of` and `vec.push`. `Checker::list_calls` has their nodes, because their expected type binds the type parameter before the elements are checked. In other calls the arguments come first.
- `check_integer_literal` and `check_float_literal_expr` record the type of a literal in `expr_type_hints`, except for `Int` and `Float64`. Code generation takes this type for `ExprKind::Int` and `ExprKind::Float`, also when the surrounding code expects another one. A new construct needs no rule of its own in code generation.
- `const_eval::eval_expr` uses the same test (`ir::left_takes_type_of_right`).
- Paths with different integer types, and paths that become a `dyn` value: `converted_type_of_paths` (`src/typecheck/branch_types.rs`) chooses the type of an `if`, `match` or `loop`. The type is recorded for the expression, and code generation converts the value at the end of each path (`widen_path_value`, `store_match_arm_value`). Where a `dyn` value is expected, code generation takes the recorded type, not the expected one: `Int` and `Int8` paths first become an `Int` when `Int8` has no `impl`. A loop collects its breaks in `LoopContext::breaks` and compares them at its end.
- Tests: `tests/number_literal_tests.rs`. Examples: `examples/core/number_literal_types.liy` and `examples/core/number_literal_out_of_range_invalid.liy` (`E1204`), `examples/core/branch_integer_types.liy`.

## Unused Results (`E6008`, `E6009`)

- `src/typecheck/unused_results.rs` runs after the check of each function body, so it has the types and the functions that the calls mean (`call_symbols`). A default method that an `impl` inherits is not checked again.
- `Finder` walks the body and knows for each expression whether something uses its value (`Fate`). A call that does nothing else is `E6008`. Each other expression whose type is a `Result`, or an `Async` of one, is `E6009`; effects do not matter. A value with a part that must be ended (`#[must_end(..)]`) has `E2025` alone.
- `Ok(..)` and `Err(..)` as a statement or as the end of an unused branch are `E6009` too, but no call fails there. `unused_constructor` gives them a text and helps of their own.
- For `E6008` the declaration of the function decides (`can_act`), not the types at the call: a function can do nothing with a value of an unbounded type parameter. A new type of the runtime that changes in place belongs in `HANDLE_TYPES` or `COUNTED_TYPES` of `src/ownership.rs`; then calls with it give no error.
- `E6008` says nothing about calls of trait methods through a bound or a `dyn` value, and nothing about function values. A `Result` of such a call is `E6009`.
- The help and the fix of `E6008` need to know whether the first value can change. So the finder runs before the check of mutability and registers these values in `Checker::unchanged_values`. The walk in `src/typecheck/mutability.rs` meets each call and records a `Change`: assign, declare first (with the text to write), captured by a closure, or unknown. The errors are reported after both.
- A fix is offered only for `Change::Assign`, for a place without an index. It inserts `place = ` before a statement, and it replaces the last expression of a block with an assignment and a `;`.
- Code that a tool writes must not ignore a `Result`: `liyana testgen` and `liyana synthesize` write `let _ = ..;`.
- Tests: `tests/unused_result_tests.rs`. Examples: `examples/core/unused_result.liy` and `examples/core/unused_result_invalid.liy`.

## Ranges, Range Patterns and `@` Bindings (SYNTAX-T11, #458)

- Language surface: range values `a..b` / `a..=b` (`std.range::Range[T]`), slices `v[a..b]` (and the open forms), range patterns `lo..=hi` / `lo..hi` / `lo..` / `..=hi`, negative and float literal patterns, `name @ pattern`. Rules: `docs/reference/expressions.md`, `docs/reference/pattern-matching.md`.
- Lexer: `..=` (`DotDotEq`) and `@` (`At`).
- Parser: `parse_range` sits above `||` and produces builtin calls (`ast::RANGE_BUILTIN`, `RANGE_INCLUSIVE_BUILTIN`, `RANGE_FROM_BUILTIN`, `RANGE_TO_BUILTIN`, `RANGE_TO_INCLUSIVE_BUILTIN`, `RANGE_FULL_BUILTIN`). `for i in a..b` / `a..=b` is detected with `split_range_call` and desugared by `desugar_for_range` (the inclusive form adds a `done` flag so it never computes `end + 1`); the formatter's `extract_range_for` recognizes both shapes. Patterns gain `PatternKind::Float`, `Range { start, end, inclusive }` (`ast::RangeBound`) and `Binding { name, pattern }`; a top-level `@` in a plain `let` binds the whole value, then destructures it.
- Checker: `check_range_value` rewrites `a..b` to `range.new_range(a, b, false)`; `slice_lookup` rewrites `v[range]` to `range.slice_vec(v, start, end, inclusive)` (or `slice_*_by` for a `Range` value) and `finish_index_lookup` wraps it in the panicking match that indexing uses. `check_range_pattern` validates bounds (E1234/E1245/E1309).
- Exhaustiveness: integer and `Char` patterns are `match_usefulness::Ctor::Range(lo, hi)` over `PatternTypes::int_domain`; columns are split at range boundaries (`range_boundaries`, `split_range`, `domain_pieces`), missing ranges are merged. `UInt128` values use an order-preserving `i128` encoding (`encode_pattern_int`).
- Codegen: `gen_pattern_test` emits signed/unsigned `icmp` range checks, `fcmp oeq` for floats and stores `@` bindings before testing the inner pattern; the tuple fast path never sees these patterns (`pattern_is_flat` is false).
- Std: `std/range.liy` (`Range`, `new_range`, `range_contains`, `range_len`, `range_is_empty`, `range_next`, the `Iterator` impl for `Range[Int]`, `slice_bounds`, `slice_vec`/`slice_string`/`slice_bytes` and their `_by` forms). The std API baseline is regenerated with `LIYANA_STD_ROOT=$PWD/std liyana std-compat`.
- Verification: `exec_range_negative_float_and_binding_patterns`, `exec_range_values_iteration_and_slices`, `exec_out_of_range_slices_panic`, `range_patterns_are_checked_and_split_for_exhaustiveness`, `open_ranges_and_non_integer_ranges_are_rejected_as_values`, `parses_range_float_negative_and_binding_patterns`, `parses_range_expressions_with_lowest_precedence`, `lexes_range_operators_and_at`, formatter test `ranges_and_new_patterns_round_trip`, golden `case33_ranges_and_patterns.liy`, `examples/core/ranges_and_patterns.liy`.

### `Char` and Fixed-Width Integer Ranges in `for` (SYNTAX-T19, #518)

- Before #518, `desugar_for_range` stepped the hidden counter with `cur = cur + 1`, so `for c in 'a'..'c'` was `E1230` (`Char + Int`). A `Range` value went through `aic_for_into_iter` / `aic_for_next_iter`, which find `Range::next` by name; std declares it only for `Range[Int]`, so a `Range[Char]` or `Range[UInt8]` value was `E1214` on `Range::next` plus `E1269` on the hidden `aic_for_iter_0`.
- Parser: the step is `cur = $for_range_step(cur)` (`ast::FOR_RANGE_STEP_BUILTIN`), with the span of the range `a..b`. `totality::range_for_loop` (`counter_step`) and the formatter's `extract_range_for` (`is_range_step_expr`) recognize that shape. The total-function overflow exemption for the old `+` node (`TotalContext::exempt_nodes`, `RangeForLoop::increment`) is gone, since the step is no longer an addition; `classify_total_call` accepts `$` builtins as before.
- Checker: `check_for_range_step` types the step as the counter's type when it is an integer or `Char`, else `E1311` (`range bounds must be integers or chars, found 'Float64'`) at the range. `range_iteration` sorts a `Range[E]`: `E` = `Int` (or not yet known) keeps std's `Range::next`; another integer type or `Char` is `RangeIteration::Native` (`check_for_into_iter_call` returns the range as the iterator state, also behind `&r`, which now holds for `Range[Int]` too (before, `for i in &r` was `E1214`); and `check_for_next_iter_call` types the step `IterStep[E, Range[E]]` when the hidden iterator local is such a range); any other `E` (`Float64`, a type parameter) is `E1228` naming the element type. The `iter = step.iter` assignment of a `for` over an iterator (target prefix `FOR_ITER_BINDING_PREFIX`) reports `E1269` with the iterator's and the returned state's types instead of the hidden name. A `for` source that already failed (`<?>`) adds no `E1228`, and a `match` on a failed scrutinee only binds its arms' names (no `E1245`/`E1251` cascades).
- Code generation: `gen_for_range_step_call` emits `add <ty> cur, 1` (`gen_range_successor`); for `Char` it then selects U+E000 when the sum is U+D800. `gen_for_next_iter_call` sends a `Range[E]` with `native_range_element` (an integer type other than `Int`, or `Char`) to `gen_native_range_next`, which builds the `IterStep` the way std's `range_next` does: `empty` is `start > end` (inclusive) or `start >= end` (exclusive), with `icmp u*` for unsigned types and `Char` and `icmp s*` otherwise; the item is `Some(start)` unless empty; the next range keeps `start` and clears `inclusive` at the last value of an inclusive range (so the value after the type's maximum is never stored), keeps itself when empty, and starts at the successor otherwise. `aic_for_into_iter` needs no change (the range is its own state).
- Not changed: an unsuffixed literal bound does not take an expected element type (`let r: Range[UInt8] = 0..3;` is `E1204`, like `let v: Vec[UInt8] = [1, 2];`), and `for b in 0..n` with `n: UInt8` compares an `Int` counter with a `UInt8` end (`E1232`); write `0u8..n`.
- Verification: typecheck `for_loops_count_char_and_fixed_width_integer_ranges`, `range_values_of_char_and_fixed_width_integers_are_iterable`, `iterator_state_mismatch_names_the_iterator_types`, `range_for_loops_terminate_but_other_loops_do_not` (a total `Char` loop); `totality::tests::range_for_loops_are_recognized`; formatter `ranges_and_new_patterns_round_trip`; `tests/check_build_parity_tests.rs` (`char_and_fixed_width_integer_ranges_check_and_build_alike`); `tests/execution_tests.rs` (`exec_char_and_fixed_width_integer_ranges_drive_for`, printing the visited values). Examples: `examples/core/char_and_byte_ranges.liy` (prints 42 last), `examples/core/char_and_byte_ranges_invalid.liy` (`E1311`, `E1228`).

### `_` as a Discard in `let` and `for` (SYNTAX-T20, #519)

- Rule: `let _ = expr;` binds no name and moves no local. A value no local owns is cleaned up at the end of the statement; a value that may still belong to a local that `expr` names stays with that local. The user-facing rule is in `docs/reference/memory.md` (Discarded values). `let _` never makes a local `E1277`.
- Parser: `_` is `TokenKind::Underscore`, not an identifier. `parse_let_stmt` and `parse_for_expr` record it as the binding name `ast::DISCARD_BINDING` (`"_"`), which no expression can refer to. `let mut _` is `E1031` (`report_mutable_discard`, fix removes `mut `) and keeps parsing as `let _`. `for _ in a..b` keeps the range desugaring with `let _ = cur`, so `totality::range_for_loop` and the formatter recognize it as before. `for _ in items` binds the item to a hidden `aic_for_item_N` and starts the body with `$for_discard_item(item, iter)` (`ast::FOR_DISCARD_ITEM_BUILTIN`), after `iter = step.iter`; the formatter's `extract_iter_for` prints it back as `_` (`is_for_discard_item`).
- Checker: `check_block` records the type of a `_` symbol (async frames and code generation need it) but adds nothing to the scope. A value whose type later uses would have to fix goes through `finish_pending_discard` and is `E1204` with its own message (not when the value is a local, which reports itself). `check_borrow_block` checks uses of moved locals in the initializer, releases its borrows at once and records no move.
- Code generation: the initializer is generated in its own `DropScope`, whose temporaries are released at the end of the statement. Nothing keeps the value, so a value that `expr` names stays in its place, and a result that may still belong to a local is an alias or a second reference (see [Handle Ownership and Last Use](ownership.md#handle-ownership-and-last-use-mem-t3-471)). `collect_async_locals_in_block` reserves no frame slot for `_`, and `$for_discard_item` releases the item before the body.
- REPL: `let _ = expr` evaluates and shows the value without defining a name.
- Verification: parser `underscore_discards_in_let_and_for`, `misplaced_underscores_report_one_error`; formatter `discards_round_trip`; `underscore_discards_check_and_build_alike` in `tests/check_build_parity_tests.rs`; the grammar conformance suite; drop order in `tests/execution_tests.rs` (`exec_let_underscore_drops_a_new_value_at_the_end_of_the_statement`, `exec_let_underscore_drops_once_on_every_branch`, `exec_for_underscore_discards_each_item_before_the_body`, `exec_let_underscore_with_handles_and_futures`); `repl_let_underscore_binds_nothing` in `tests/e7_cli_tests.rs`. Examples: `examples/core/discard_bindings.liy`, `examples/core/discard_bindings_invalid.liy`.

### Heads, Assignment Indexes, `pub (..)` Fields and the Receiver Comma (SYNTAX-T21, #520)

- Parser state: `Parser::braces` (`BraceContext`) says what a `{` means in the expression being parsed. It replaces the two flags `disallow_struct_literal` and `disallow_block_expr`.
  - `Operand`: block expressions and struct literals. `parse_nested_expr` (parentheses, brackets, call arguments, struct literal fields, `match` guards and arm bodies) and `parse_block` switch back to it, so everything inside brackets or a block in a head parses as usual.
  - `BeforeBlock` (`parse_expr_before_block`: `if`/`while` conditions, `match` scrutinees, contracts): `{` starts the following block, also in `name {}`. `name { field: .. }` cannot be a block and is still read as a literal, although the grammar and the formatter use parentheses.
  - `BeforeBlockOnly` (`parse_expr_without_struct_literals`: `for`, `if let` and `while let` heads): `{` always starts the block.
  - `Invariant` (invariant of a struct with named fields): no block follows, so `name {}` stays a literal.
  - `at_struct_literal_body` decides for a path that a `{` follows. A program that wrote `if Flags {}.on { .. }` or `match Flags {} { .. }` no longer parses; it needs `(Flags {})`. Where the braces can only be a literal, `at_struct_literal_without_parentheses` reports `E1377` with a fix, and the parser goes on with the literal.
- Assignment: `at_assignment_stmt_start` skips each index with `after_bracket_pair`, which matches `(`, `[` and `{` and stops at a `;` outside a block. `ir_builder` already binds every index to a hidden `let` before the right-hand side, so a block in an index runs once, also for `op=`.
- Arms without a comma: after an arm body that is a block form, `starts_an_arm` looks at the tokens that follow a `(`, `-` or `..=`. With a `=>` before the next `,` outside of brackets and closure parameters, it is the next arm: `Parser::next_arm` keeps the place, so that no call, operator or range is read at it. No valid expression has `=>` there, so `{ f }(1)` stays a call. Tests: `an_arm_with_a_block_needs_no_comma_before_any_pattern`, `a_block_in_an_arm_can_be_the_start_of_a_longer_expression`, `examples/core/forms_before_a_bracket.liy`.
- Tuple fields: `parse_tuple_field_visibility` reads `pub (` as `pub` plus a parenthesized type, unless the parentheses start with `crate`, or hold only words and a type follows them (`pub(crat) Int`, `E1090`).
- Parameters: `param_separator` runs after every parameter and receiver. When the next parameter follows without `,`, it reports `E1024` with a fix (on the `apply-fixes` list in `src/diag_fixes.rs`) and goes on as if the `,` were there.
- Formatter: `Printer::head` prints conditions, scrutinees, contracts and named-field struct invariants with `in_head` set; `needs_parens_in_head` then puts struct literals, blocks, closures and valueless `break`/`return` in parentheses. `block`, `nested` and `parenthesized` clear the flag. `ContractPrinter` prints the clauses of `liyana suggest-contracts` in the same way.
- Verification: parser `missing_comma_after_a_receiver_is_one_error_with_a_fix`, `pub_tuple_fields_take_parenthesized_types`, `assignment_indexes_may_contain_braces`, `empty_braces_after_a_head_are_its_block`, `struct_literals_in_and_around_heads`; formatter `heads_with_empty_blocks_and_struct_literals_round_trip`, `braces_in_assignment_indexes_round_trip`; the grammar conformance suite (rules for these forms are no longer skipped); `closed_parser_gaps_check_and_build_alike` in `tests/check_build_parity_tests.rs`; `exec_braces_in_assignment_indexes_and_empty_head_blocks` in `tests/execution_tests.rs`. Examples: `examples/core/heads_indexes_and_pub_fields.liy` (prints 42), `examples/core/receiver_missing_comma_invalid.liy` (`E1024`).

## Loop Labels (SYNTAX-T10, #457)

- Language surface: `'name: while|loop|for`, `break 'name [value]`, `continue 'name`. Rules: `docs/reference/expressions.md`.
- Lexer: a quote followed by a name and no closing quote is `TokenKind::Label(name)`; `'a'` stays a `Char`.
- AST/IR: `While`, `Loop`, `Break` and `Continue` carry `label: Option<String>` (omitted from JSON when absent). `parse_labeled_loop` parses the loop and `set_loop_label` puts the label on the loop node, including the `loop` inside the `if true { ..; loop { .. } }` a `for` desugars to. Passes that rebuild expressions (`ir_builder`, `contracts.rs`) copy the label. Template lowering leaves the label in place.
- Checker: `LoopContext.label`; `loop_target` resolves the frame a `break`/`continue` targets (E1307), `check_new_loop_label` rejects reused labels (E1308). A labeled break with a value types the target loop.
- Codegen: `LoopFrame.source_label`; `loop_frame_index` picks the frame, and the break/continue runs drops down to that frame's scope depth before branching.
- Formatter: prints `'name: ` before `while`, `while let`, `loop` and `for` (`for_loop_label`), and the label after `break`/`continue`.
- Verification: `exec_labeled_break_and_continue_target_outer_loops`, `loop_labels_are_resolved_and_typed`, `parses_loop_labels_on_while_loop_and_for`, `lexes_loop_labels_apart_from_char_literals`, formatter test `loop_labels_round_trip`, golden `case32_loop_labels.liy`, `examples/core/loop_labels.liy`.

## Indexing, List Literals and Std Method Syntax (SYNTAX-T8, #455)

- Language surface: `v[i]`, `m[k]`, `s[i]`, `b[i]`, `[a, b, c]`, and `value.f(args)` on std collections. Rules: `docs/reference/expressions.md`.
- Parser: `base[index]` → `$index(base, index)` and `[a, b]` → `$vec_literal(a, b)` (`ast::INDEX_BUILTIN`, `VEC_LITERAL_BUILTIN`), so every `Call` walker already handles them; the formatter prints them back.
- Checker: `check_index_expr`, `check_vec_literal` and `check_std_method_call` type-check an equivalent std expression built from synthetic nodes (`match vec.get(v, i) { Some(x) => x, None => $index_panic() }`, `vec.push(vec.vec_of(a), b)`, `vec.vec_len(v)`) and record it in `TypecheckOutput::expr_rewrites`; the driver (`apply_expr_rewrites`) substitutes them before codegen, so codegen only adds `$index_panic` (`ast::INDEX_PANIC_BUILTIN`, a structured `index_out_of_bounds` panic).
- Verification: `exec_index_expressions_list_literals_and_std_methods`, `exec_index_out_of_bounds_and_missing_key_panic`, `index_expressions_require_indexable_types_and_imports`, `parses_index_expressions_and_list_literals`, formatter test `index_expressions_and_list_literals_round_trip`, golden `case30_indexing.liy`, `examples/core/indexing.liy`.

## Multi-field and Struct-like Enum Variants (SYNTAX-T4, #454)

- Language surface: `Rect(Int, Int)` and `Move { x: Int, y: Int }` variants, constructed as `Shape::Rect(2, 3)` / `Shape::Move { x: 1, y: 2 }` and matched as `Rect(w, h)` / `Move { x, .. }`. Rules: `docs/reference/pattern-matching.md`.
- Data model (no new IR): a multi-field variant's payload is the tuple of its fields; the parser rewrites `V(a, b)` patterns to `V((a, b))`, and the checker and codegen (`gen_variant_constructor`) accept one argument per tuple element. `type_in_payload` (`src/typecheck/generic_parts.rs`) gives each argument the type of its field: an integer that widens becomes a cast for code generation (`cast_to_integer`). For an enum with a `dyn` field the checker records the type of the whole value. A struct-like variant's fields become the hidden struct `Enum__Variant` (`ast::struct_variant_payload_name`, generic over the enum's parameters) that the parser emits after the enum (`Parser::pending_items`).
- Checker: `struct_variant_for` resolves `Variant { .. }` literals and `struct_variant_pattern` resolves `Variant { .. }` patterns against the payload struct; both are recorded (`TypecheckOutput::variant_struct_inits`, `pattern_rewrites`) and the driver (`apply_struct_variants`) rewrites them to `Variant(Enum__Variant { .. })` before codegen. `user_struct_name` shows `Shape::Move` in field diagnostics; `match_usefulness::render_variant` prints witnesses as `Rect(_, _)` and `Move { .. }`.
- Formatter: prints the variants back in source form and skips the payload structs.
- Verification: `exec_multi_field_and_struct_like_variants` (including nested patterns, generics and JSON round trip), `multi_field_and_struct_like_variants_are_checked`, `parses_multi_field_and_struct_like_variants`, golden `case29_variant_fields.liy`, `examples/core/variant_fields.liy`.

## `if let`, `while let`, `let ... else` and Destructuring `let` (SYNTAX-T5, #452)

- Language surface and rules: `docs/reference/expressions.md`, `docs/reference/statements.md`.
- Parser desugaring (no new IR): `if let P = e {A} else {B}` → `match e { P => {A}, _$if_let_else => {B} }`; `while let P = e {A}` → `loop { match e { P => {A}, _$while_let_end => break } }`; `let P = e else {B};` → a match whose catch-all arm binds `_$let_else` (one binding: `let x = match ..`; several: a `_$let_else_value_N` temporary plus projections); struct patterns in `let` → a `__struct_let_N__Struct` temporary plus field projections. The marker names are `ast::IF_LET_ELSE_BINDING`, `WHILE_LET_END_BINDING`, `LET_ELSE_BINDING` and `LET_ELSE_TMP_PREFIX` (`_$` cannot be written in source, and the leading `_` keeps unused-variable analysis quiet).
- Checker: `desugared_arm_kind` recognizes the marker arms to require a diverging let-else block (`E1302`) and to explain an always-matching pattern (`E1251`) or a missing `else` (`E1220`); `let_pattern_fits` checks the pattern of a destructuring `let` with `check_pattern`, as a `match` arm (`E1242`, `E1245`). The parser keeps that pattern on the `let` of the first temporary (`Stmt::Let::pattern`), because the projections after it show neither a left out field nor one that is `_`. The parser rejects a literal or an or-pattern in a plain `let` (`E1110`).
- A plain `let` with a `V(x)` in it: the parser does not know whether `V` is the one form of a struct or one of several variants, so it makes a `match` with one arm (`Parser::expand_let_match`), and `Checker::report_missing_match_patterns` reports `E1110`. The span of the arm is the one of the whole statement, by which `ast::is_let_match` knows the `match`. The matched value is `{ let _$let_whole = e; _$let_whole }` (`ast::LET_WHOLE_BINDING`): the block takes the value, so the parts without a name are released with the statement, as for `let P { a, .. } = e;`.
- `ast::let_match_pattern` gives the pattern of such a `let` and of a `let ... else`, for renames (`src/lsp_names.rs`) and unused variables (`src/unused_analysis.rs`).
- Formatter: `if_let_parts`, `while_let_parts`, `let_else_group` and the generalized `tuple_let_group` print the sugar back from IR (with or without source text).
- Verification: `exec_if_let_while_let_let_else_and_struct_destructuring`, `pattern_lets_are_checked`, parser tests `desugars_if_let_while_let_and_let_else` and `destructures_structs_in_let_and_rejects_refutable_patterns`, formatter test `pattern_lets_keep_their_sugar`, golden `case28_pattern_lets.liy`, `examples/core/pattern_lets.liy`.

## Bare and Qualified Unit Variants (SYNTAX-T7, #451)

- Language surface: unit variants as values (`Red`, `Color::Red`, `None`, `Option::None`), qualified constructor calls (`Color::Blue(3)`, `Option::Some(x)`, `Result::Ok(v)`), and qualified patterns (`Color::Red =>`, `Option::Some(x) =>`).
- Checker: `unit_variant_callee` resolves a value name the scope does not bind; the `Var` is checked as a zero-argument constructor call and recorded in `TypecheckOutput::variant_callees`. Qualified calls filter `find_variants` by enum (`split_variant_path`); `builtin_variant_constructor` maps `Option::`/`Result::` names to the builtins. Qualified patterns must name the scrutinee's enum (`E1245`).
- Driver: `apply_variant_callees` (using `ir::visit_exprs_mut`) rewrites those `Var`s into constructor calls before codegen; `gen_variant_constructor` filters candidates by the qualifier.
- Formatter: prints `None()` as `None`, and its verifier treats the two as the same program.
- Verification: `exec_bare_and_qualified_unit_variants`, `bare_and_qualified_unit_variants_resolve`, `parses_qualified_variant_patterns_and_values`, golden `case27_unit_variants.liy`, `examples/core/unit_variants.liy`, and the README examples.

## Block Expressions and `if` Without `else` (SYNTAX-T3, #450)

- Language surface: `{ stmts; tail }` as an expression, `if cond { ... }` without `else`, block bodies in match arms (the arm comma is then optional), and block-like statements without `;`. Rules: `docs/reference/expressions.md`, `docs/reference/statements.md`.
- Data model: `ast::ExprKind::Block` / `ir::ExprKind::Block { block }`; every walker that visits `UnsafeBlock` visits `Block` the same way, without the unsafe context. `if` without `else` is an `If` whose else block is empty and zero-width (`else_block.span.start == else_block.span.end`); the checker uses that to explain `E1220`, and `liyana fmt` omits the `else`.
- Parser: `parse_primary` accepts `{`; `is_block_like` decides when a statement may omit `;` and a match arm its comma.
- Verification: `tests/execution_tests.rs` (`exec_block_expressions_and_if_without_else`), `src/parser.rs` and `src/typecheck.rs` unit tests, golden `tests/golden/case26_block_expressions.liy`, `examples/core/block_expressions.liy`, and `examples/io/signal_shutdown.liy` in `make examples-check`.

## Compound Assignment (SYNTAX-T2, #449)

- Language surface: `+=`, `-=`, `*=`, `/=`, `%=` alongside the bitwise `&=`, `|=`, `^=`, `<<=`, `>>=`, `>>>=`, on any assignment place (`x`, `p.a.b`, `t.0`, `v[i]`, `items[i].qty`).
- Data model: the parser no longer desugars compound assignment. `ast::Stmt::Assign.op` / `ir::Stmt::Assign.op` hold the operator and `expr` is the right operand, so `liyana fmt` prints the compound form and indexed places need no expression for the element read.
- Checker: the stored value is typed with `check_binary(op, place, rhs)`; a compound assignment reads the root, so it is checked for use after move.
- Codegen (`gen_place_assign` in `src/codegen/generator_place.rs`): evaluates the right-hand side, reads the place (`read_place`, which panics on an out-of-range `Vec` index), applies `gen_binary`, and rebuilds the place.
- Verification: `tests/execution_tests.rs` (`exec_compound_assignment_*`), `src/typecheck.rs` (`compound_assignment_is_type_checked`), `src/parser.rs` (`parses_every_compound_assignment_operator`), golden `tests/golden/case25_place_assignment.liy`, REPL test in `tests/e7_cli_tests.rs`.

## Struct Default Fields (ERGO-T5 #171)

- Parser/IR support `field: Type = expr` in struct declarations.
- Typechecker enforces compile-time-evaluable defaults and validates default type compatibility.
- Struct literals may omit fields that define defaults; non-default fields remain required.
- Builder synthesizes `TypeName::default()` for structs where all fields declare defaults.
- LLVM codegen materializes omitted fields from evaluated default expressions.
- Example: `examples/core/struct_defaults.liy`.

## Template Literals (ERGO-T2 #168)

- Lexer accepts prefixed template strings: `f"..."` and `$"..."`.
- Parser supports interpolation segments with nested expressions: `{expr}`.
- `src/lexer/templates.rs` finds the end of an f-string and the ends of its expressions (#525). `Scan` is the only code that knows this rule. The lexer uses it for the end of the token, `Parser::parse_template_literal` for each `}` (`end_of_expression`), rename for the names in the expressions (`tokens_in_template`), and `tests/grammar_conformance_tests.rs` for the expressions of the corpus (`template_expressions`). It keeps a list of open parts (text or code) and does not recurse. A string, char, raw or multiline string, comment, label or nested f-string in the code is skipped as a whole.
- In an expression, `\"` can start and end a string or an f-string. `lex_template_expression` is the lexer with this rule; `lex` reports `\"` as `E0001`. So a pass that lexes the text between the braces must use `lex_template_expression`. The text of the token starts at `template_text_start`, because the quotes of a nested f-string can have two characters.
- The scan reports a form without support as `E1001` with its own help. After most of them it still finds the end of the f-string, and the token becomes an empty string: the code behind it gets no error. When the scan cannot find the end, the first quote of the line that is not `\"` ends the f-string. Without such a quote it is `E0006`.
- The text scanners of `liyana synthesize` (`find_spec_body_start`, `find_matching_brace`, `strip_line_comment`) and of the fix for a missing effect (`Checker::own_text`) use the lexer, so a quote or a brace in a char, a string or an f-string does not end a clause.
- Verification for #525: `lexer::templates::tests`, formatter test `f_strings_with_quotes_in_their_expressions_round_trip`, rename test `a_rename_of_a_variable_stays_in_its_scope`, `synthesize::tests::a_bracket_in_a_literal_or_in_a_comment_ends_no_spec`, `exec_fstring_expressions_have_quotes_and_braces_of_their_own`, `examples/core/fstring_expressions.liy`.
- Escaped braces are supported via either `{{`/`}}` or `\{`/`\}`.
- Parser/IR preserve template literals as explicit expression nodes.
- Before LLVM emission, `src/template_lowering.rs` changes each interpolation to `$template_format(template, arg0, arg1, ...)` (`ast::TEMPLATE_FORMAT_BUILTIN`). It keeps the literal's span and node ID. A literal without interpolations becomes a plain string.
- `codegen::emit_llvm_from_lowered` takes ownership of the program returned by contract lowering. The frontend retains the checked IR. Clients that need their lowered input afterwards can use `emit_llvm_with_resolution_and_options`. It borrows the input until a template needs rewriting.
- The scan for the highest allocated node ID also identifies which functions, methods and structs contain templates. Only those items need a second visit. The mutable visitor handles children before their parents so that, for example, the inner format string and callee in `f"outer {f"inner {n}"}"` get IDs before the outer pair. See `examples/core/fstring_expressions.liy` and the tests in `src/template_lowering.rs`.
- Typechecking accepts `String`, integer, float, `Bool` and `Char` values; it wraps each non-`String` one in `$display` (`ast::DISPLAY_BUILTIN`, an `expr_rewrites` entry), so every `$template_format` argument after the template is a `String`. A type of the program needs an `impl Display`; other types are `E1204`.
- Reference example: `examples/data/template_literals.liy` (with a line in `scripts/ci/example-results.txt`).

The following example returns zero. The nested interpolation uses both a generic function and a closure in a function with entry and exit checks.

```liyana
fn identity[T](a: T) -> T { a }
fn render(n: Int) -> String requires n >= 0 ensures result != "" {
    let fun = |x: Int| -> String { f"{{n}}:{x}" };
    let text = f"answer {f"left {identity(n)}"} right {fun(9)}";
    text
}
fn main() -> Int {
    if render(3) == "answer left 3 right {n}:9" { 0 } else { 1 }
}
```

## f-strings Without `std.string` (PARITY-T6, #507)

- Before #507 the lowering produced `aic_string_format_intrinsic(template, aic_vec_push_intrinsic(aic_vec_of_intrinsic(a0), a1))`. Code generation lowers those calls only when the declaring std modules are loaded: without `std.vec`, `gen_vec_of_call` could not name `Vec[String]` (`parse_type_repr` returns `None` with no diagnostic), and without `std.string`, `sig_matches_shape` failed for `format` (`E5012`). A file that imported neither (or only `std.vec`) passed `liyana check`, and then an unannotated `let g = f"..."` lost its binding (`E5001` at the next use), while a tail or annotated `let` built and silently produced an empty string.
- Now `gen_call` (`src/codegen/generator_core.rs`) sends `$template_format` to `gen_template_format_call` (`src/codegen/generator_string_math.rs`). It lowers the template and each argument (`String`, else `E5011` as an internal backstop), stores the arguments in a `[N x { i8*, i64, i64 }]` array and calls `aic_rt_string_format` with it (the C side reads it as `AicString[N]`, like a `Vec[String]` buffer). It needs no std declaration. The array and the out slots come from `alloc_entry_slot_llvm` (new; `alloc_entry_slot` delegates to it), so they live in the entry block and an f-string in a loop does not grow the stack.
- The `let` arm of `gen_block_with_expected_tail` reports `E5038` at the `let` when its initializer returns no value, did not diverge (`fctx.terminated`) and added no diagnostic. Before, that case dropped the binding or stored a default value with nothing reported. `E5038` is an internal backstop: no checked program reaches it.
- Numbers and `Bool` need no block (#658). `gen_template_part` sees the `$display` call around such a part. `aic_rt_int_text_to` and `aic_rt_float_text_to` write the text into a room of 40 bytes on the stack (`NUMBER_ROOM`, `AIC_RT_NUMBER_ROOM`), and `Bool` chooses between two literals. No owner counts this text, so it is in `MemCtx::literals`. Only the f-string may read it.
  - **Rooms.** They are in the entry block. An f-string takes the next free ones and gives them back when its text is complete, so all f-strings of a function share as many as one of them needs (`MemCtx::number_rooms`).
  - **`await`.** The generated code gets the start of the text with `getelementptr` from the room, not from a pointer that the runtime returns. `keep_over_suspensions` follows only such addresses. It then puts the room into the frame of the future.
  - **`f"{n}"` alone** goes the old way, with `aic_rt_string_i128_to_string` and `aic_rt_string_format`. The block of the number becomes the block of the text, so there is nothing to save.
  - `Char` and the types of the program keep their block. Their text comes from `gen_display_of`.
  - Tests: `tests/number_text_tests.rs`, `f_strings_share_the_rooms_for_their_numbers`, `a_number_in_an_f_string_asks_for_no_block` and the two after it in `tests/memory_count_tests.rs`, `tests/runtime/old_numbers.c`.
- Unchanged: the placeholder text (`{0}`, `{1}`) and `aic_rt_string_format`, so output is the same as before for files that imported `std.string`.
- A literal brace is doubled in the `template` of a `TemplateLiteral`, as in the source: `f"{{0}}-{a}"` has the template `{{0}}-{0}`. `ast::template_texts` splits a template into its literal texts; the renderers and the lowering use it. The runtime function has no such rule, because `string.format` shares it: a literal `{` in front of a digit goes to it as one more argument (`$template_format("{1}0}-{0}", a, "{")`). Before, the literal `{0}` was replaced by the first argument. Tests: `template_lowering::tests::literal_braces_do_not_become_placeholders`, `exec_fstrings_keep_literal_braces_with_digits`.
- Verification: `template_lowering::tests` (`lowers_template_literal_to_template_format_builtin`, `lowers_template_literals_in_let_initializers_and_closures`), `codegen::tests` (`template_literal_lowers_without_std_string_or_vec`, `let_whose_initializer_fails_silently_reports_e5038_at_the_let`, `let_whose_initializer_reports_its_own_error_gets_no_e5038`), `tests/execution_tests.rs` (`exec_fstring_forms_build_and_run_without_std_string`, `exec_fstring_let_builds_as_object_artifact_without_std_string`: no imports and only `import std.vec;`, exe and obj), `tests/check_build_parity_tests.rs` (`fstrings_build_whatever_the_file_imports`, `fstrings_still_reject_values_they_cannot_show`), `examples/core/fstring_without_imports.liy`.

## Constants as Patterns (#569)

- Parser: a bare name with a capital letter and each path stay `PatternKind::Variant` without arguments. A path before or after `..`/`..=` is `ast::RangeBound::Const { name, span }` (`parse_pattern_path`).
- Names: `type_names::constant_in_pattern` gives a constant the separate name that it has when two modules declare one. Variables hide no constant in a pattern.
- Checker: `src/typecheck/constant_patterns.rs`. The values of constants are known only after all bodies are checked (`evaluate_compile_time_values`), so the check has two steps. `check_constant_pattern` and `check_constant_bounds` check the type and note the constant. `check_match_later` notes a `match` with a constant in an arm. `finish_constant_patterns` then puts a literal for each constant into `pattern_rewrites` and compares the arms with these literals (`E1251`, `E1290` and the others). A `match` without a constant has only the first step, as before.
- Later passes and code generation see only literals. A `Const` bound that reaches code generation is an error of the compiler.
- Tests: `tests/constant_pattern_tests.rs`. Examples: `examples/core/constant_patterns.liy` and `examples/core/constant_patterns_invalid.liy`.

## `if` / `match` Branch Types for Codegen (E5016 / E5007)

- Codegen lowers the branches of an `if` or `match` one at a time and stores each into a result slot. A branch such as `None`, `Err(e)` or `Ok("x")` gets its full type only from a sibling branch, so without an expected type it lowered to an incomplete type (`Option[<?>]`) and codegen reported `E5016` (match) or `E5007` (if) on programs `liyana check` accepts.
- The checker now records the type of every `if` and `match` expression in `expr_type_hints` (`Checker::record_branching_expr_type`, called from `check_expr_with_expected`): the merged branch type when it is complete, else a complete expected type the branches agree with. `()`, `!` and types that still contain `<?>` are not recorded. The type may name the enclosing function's type parameters (`Option[T]`).
- `gen_expr_with_expected` uses the hint as the expected type when the caller passes none (`parse_expr_type_hint`). Inside a generic instance it substitutes `active_type_bindings` first. A hint for an `if` / `match` that codegen cannot lower (a closure type, a type parameter of a lifted closure) is dropped without a diagnostic, and the branches are lowered as before.
- The context-free branch may come first or last; nested payloads (`Some(Err("x"))`, `Some(None)`), guarded arms, tuple, Bool and String scrutinees, `else if` chains and generic functions are covered.
- Tests: `exec_match_arm_constructor_without_type_context`, `exec_if_branch_constructor_without_type_context` and `exec_branch_constructor_without_type_context_nested_and_generic` in `tests/execution_tests.rs`; `branching_expression_types_are_recorded_for_codegen` in `src/typecheck.rs`.
- Block-bodied arms: `gen_expr_with_expected` lowers `ExprKind::Block` and `ExprKind::UnsafeBlock` with `gen_block_with_expected_tail`, so the expected type (passed in, or the `match` hint) reaches the block's tail. Before, it called `gen_block`, which dropped the type, and an arm such as `Some(v) => { let y = v + 1; Ok(y) }` failed with `E5016` even under an annotated `let` or a known return type. `if` branches already used `gen_block_with_expected_tail`. The same path covers nested blocks (`{ let a = v; { Ok(a) } }`), `unsafe { .. }` arms and an annotated `let x: T = { ..; None }`.
- A block tail whose expected type contains a resource (`type_contains_explicit_drop`) marks the resource locals it moves (`Ok(Holder { m: m })`), so the block does not close them when it ends; this is the same rule as for function tails and `if` branches.
- The checker side is unchanged. It still reports real mismatches in block-bodied arms: `E1221` when arms disagree, `E1204` against an annotated `let`, `E1202` against the return type. It cannot infer a user generic enum from sibling arms (`Right(s)` / `Left(d)` without context is `E1212`), so that case needs an annotation and check and build agree.
- Tests: `exec_match_arm_block_constructor_without_type_context` and `exec_match_arm_block_moves_resource_into_constructor` in `tests/execution_tests.rs`; `block_bodied_match_arms_ending_in_constructors_build` and `block_bodied_match_arms_with_wrong_types_still_fail_check` in `tests/check_build_parity_tests.rs`. Example: `examples/core/match_arm_block_constructors.liy` (run, prints `42`). The `docs/io-cookbook.md` frame example no longer annotates its `Ok(buf)` tail.
