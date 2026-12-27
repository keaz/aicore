#!/usr/bin/env bash
set -euo pipefail

MODE="${1:-check}"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

ARTIFACT_DIR="$(mktemp -d "${TMPDIR:-/tmp}/aic-examples.XXXXXX")"
# Every check runs this copy of the compiler: another `cargo` command, as in
# `make -j ci`, can put a new file in the place of `target/debug/aic`, and a
# program that starts in that moment is not found.
AIC=("$ARTIFACT_DIR/aic")
# A copy counts as an installed compiler, which uses the `std` in the home folder.
export AIC_STD_ROOT="${AIC_STD_ROOT:-$ROOT_DIR/std}"
# How many checks run at the same time, as in example_programs.py.
MAX_JOBS="$(getconf _NPROCESSORS_ONLN)"
MAX_JOBS="${AIC_GATE_JOBS:-$(( MAX_JOBS < 8 ? MAX_JOBS : 8 ))}"
if (( MAX_JOBS < 1 )); then
  MAX_JOBS=1
fi
job_count=0
finished_jobs=0

stop() {
  local job
  for job in $(jobs -pr); do
    kill -KILL -- "-$job" "$job" 2>/dev/null || true
  done
  rm -rf "$ARTIFACT_DIR"
}
trap stop EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
# Per-run scratch files live under ARTIFACT_DIR so concurrent runs from other
# checkouts or worktrees never read each other's output.
EXAMPLE_OUT="$ARTIFACT_DIR/example.out"
EXAMPLE_ERR="$ARTIFACT_DIR/example.err"
INCLUDE_PROTOCOL_EXAMPLES="${AIC_INCLUDE_PROTOCOL_EXAMPLES:-0}"

check_pass=(
  "examples/test/allocation_limit.aic"
  "examples/test/allocation_limit_exceeded.aic"
  "examples/option_match.aic"
  "examples/contracts_abs_ok.aic"
  "examples/e1/syntax_showcase.aic"
  "examples/non_empty_string.aic"
  "examples/e3/infer_let.aic"
  "examples/e3/generic_id.aic"
  "examples/e3/generic_option_map.aic"
  "examples/e3/result_payloads.aic"
  "examples/e3/match_exhaustive.aic"
  "examples/e3/option_only_absence.aic"
  "examples/e4/effect_decl.aic"
  "examples/e4/verified_abs.aic"
  "examples/e5/hello_int.aic"
  "examples/e5/enum_match.aic"
  "examples/e5/generic_pair.aic"
  "examples/e5/string_len.aic"
  "examples/e5/object_link_main.aic"
  "examples/e5/library_from_c.aic"
  "examples/e5/panic_line_map.aic"
  "examples/ops/stack_trace/src/main.aic"
  "examples/e6/std_smoke.aic"
  "examples/e6/std_docs_walkthrough.aic"
  "examples/e2/explicit_imports.aic"
  "examples/e2/multi_file_app/src/main.aic"
  "examples/interop/wasm_hello_world.aic"
  "examples/io/signal_shutdown.aic"
  "examples/io/fs_backup.aic"
  "examples/io/fs_all_ops.aic"
  "examples/io/fs_async_await_bridge.aic"
  "examples/io/fs_async_runtime_controls.aic"
  "examples/io/fs_async_tasks.aic"
  "examples/io/async_nested_futures.aic"
  "examples/io/raii_file_cleanup.aic"
  "examples/io/file_flush.aic"
  "examples/io/drop_trait_cleanup.aic"
  "examples/io/stream_copy.aic"
  "examples/io/error_handling.aic"
  "examples/io/interactive_cli.aic"
  "examples/io/stderr_logging.aic"
  "examples/io/cli_file_pipeline.aic"
  "examples/io/process_pipeline.aic"
  "examples/io/run_program.aic"
  "examples/io/tcp_echo.aic"
  "examples/io/http_exchange.aic"
  "examples/io/tcp_echo_client.aic"
  "examples/io/tcp_socket_tuning.aic"
  "examples/io/async_net_event_loop.aic"
  "examples/io/async_net_worker_pool.aic"
  "examples/io/async_await_submit_bridge.aic"
  "examples/io/async_lifecycle_controls.aic"
  "examples/io/prod_t1_intrinsics_runtime_smoke.aic"
  "examples/io/tls_connect.aic"
  "examples/io/tls_async_submit_wait.aic"
  "examples/io/tls_metadata_pinning_scaffold.aic"
  "examples/io/async_runtime_pressure_gating.aic"
  "examples/io/tls_policy_defaults.aic"
  "examples/io/worker_pool.aic"
  "examples/io/many_senders_and_receivers.aic"
  "examples/io/maps_in_threads.aic"
  "examples/io/maps_between_threads.aic"
  "examples/io/shared_values.aic"
  "examples/io/channels_close_themselves.aic"
  "examples/io/sockets_close_themselves.aic"
  "examples/io/shared_listener.aic"
  "examples/io/shared_connection.aic"
  "examples/io/tasks_end_by_themselves.aic"
  "examples/io/async_ops_end_themselves.aic"
  "examples/io/channel_slot_reuse.aic"
  "examples/io/mutex_rwlock_shared_state.aic"
  "examples/io/arc_mutex_shared_ownership.aic"
  "examples/io/atomic_counter_vs_mutex.aic"
  "examples/io/thread_local_isolation.aic"
  "examples/io/generic_channel_types.aic"
  "examples/io/structured_concurrency.aic"
  "examples/io/select_multi_channel.aic"
  "examples/io/interactive_greeter.aic"
  "examples/io/file_processor.aic"
  "examples/io/log_tee.aic"
  "examples/io/env_config.aic"
  "examples/io/subprocess_pipeline.aic"
  "examples/io/ffi_string_view_return_demo"
  "examples/data/bitwise_protocol.aic"
  "examples/data/binary_protocol.aic"
  "examples/data/buffer_untyped_literals.aic"
  "examples/data/broken_text.aic"
  "examples/data/bytes_random_access.aic"
  "examples/data/net_typed_endpoint_u16.aic"
  "examples/data/wave5_numeric_end_to_end.aic"
  "examples/data/wave5_migration_buffer_u32.aic"
  "examples/data/log_parse_regex.aic"
  "examples/data/join_module_qualification.aic"
  "examples/data/map_headers.aic"
  "examples/data/map_bool_values.aic"
  "examples/data/map_u64_values.aic"
  "examples/data/generic_map_keys.aic"
  "examples/data/map_bytes_and_u64_keys_values.aic"
  "examples/data/deque_workloads.aic"
  "examples/data/float_ops.aic"
  "examples/data/float_text.aic"
  "examples/data/float_digits.aic"
  "examples/data/math_functions.aic"
  "examples/data/math_ops.aic"
  "examples/data/config_json.aic"
  "examples/data/serde_models.aic"
  "examples/data/serde_negative_cases.aic"
  "examples/data/json_checked_decoding.aic"
  "examples/data/json_derive.aic"
  "examples/data/json_field_names.aic"
  "examples/data/string_comparison_eq_ne.aic"
  "examples/data/string_ops.aic"
  "examples/data/string_unicode_case_trim.aic"
  "examples/data/char_ops.aic"
  "examples/data/template_literals.aic"
  "examples/data/address_parts.aic"
  "examples/data/audit_timestamps.aic"
  "examples/data/ingest_transform_emit.aic"
  "examples/data/data_stack_negative_cases.aic"
  "examples/e6/deps_checksum.aic"
  "examples/e6/doc_sample.aic"
  "examples/e6/deprecated_api_use.aic"
  "examples/pkg/ffi_zlib.aic"
  "examples/pkg/library_package"
  "examples/pkg/policy_enforced_project"
  "examples/pkg/workspace_demo"
  "examples/e6/pkg_app"
  "examples/e7/cli_smoke.aic"
  "examples/e7/suggest_contracts_demo.aic"
  "examples/e7/scaffold_examples"
  "examples/e7/test_harness_sample.aic"
  "examples/e7/lsp_project"
  "examples/e7/semantic_diff_v1.aic"
  "examples/e7/semantic_diff_v2.aic"
  "examples/e7/ownership_diff_v1.aic"
  "examples/e7/ownership_diff_v2.aic"
  "examples/e7/behavior_diff_v1.aic"
  "examples/e7/behavior_diff_v2.aic"
  "examples/e7/review/base"
  "examples/e7/review/candidate"
  "examples/e7/bug_fix/base"
  "examples/e7/bug_fix/candidate"
  "examples/e7/ownership_patch"
  "examples/e7/context_query"
  "examples/e7/symbol_query"
  "examples/e7/agent_commands"
  "examples/e7/patch_protocol"
  "examples/e7/spec_first"
  "examples/vscode/snippets_showcase.aic"
  "examples/vscode/inlay_hints_demo.aic"
  "examples/vscode/semantic_highlighting_showcase.aic"
  "examples/vscode/status_bar_demo.aic"
  "examples/vscode/symbol_outline.aic"
  "examples/vscode/marketplace_packaging_demo.aic"
  "examples/vscode/folding_selection_showcase.aic"
  "examples/vscode/auto_import_workspace"
  "examples/vscode/call_hierarchy_showcase.aic"
  "examples/vscode/extension_test_suite_demo.aic"
  "examples/vscode/doc_hover_completion_showcase.aic"
  "examples/vscode/debugger_launch_demo.aic"
  "examples/agent/lsp_workspace"
  "examples/agent/incremental_demo/app"
  "examples/e8/conformance_pack/syntax/module_import_match.aic"
  "examples/e8/conformance_pack/typing/generics_inference.aic"
  "examples/e8/conformance_pack/codegen/enum_codegen.aic"
  "examples/e8/roundtrip_random_seed.aic"
  "examples/e8/matrix_program.aic"
  "examples/e8/large_project_bench/bench01_math.aic"
  "examples/e8/large_project_bench/bench02_adt.aic"
  "examples/e8/large_project_bench/bench03_effects_contracts.aic"
  "examples/e9/sandbox_smoke.aic"
  "examples/ops/sandbox_profiles/fs_blocked_demo.aic"
  "examples/ops/sandbox_profiles/net_blocked_demo.aic"
  "examples/ops/sandbox_profiles/proc_blocked_demo.aic"
  "examples/ops/sandbox_profiles/time_blocked_demo.aic"
  "examples/ops/sandbox_profiles/c_code_refused.aic"
  "examples/ops/observability_demo/main.aic"
  "examples/core/async_ping.aic"
  "examples/core/async_trait_methods.aic"
  "examples/core/trait_sort.aic"
  "examples/core/trait_methods.aic"
  "examples/core/trait_default_methods.aic"
  "examples/core/supertraits.aic"
  "examples/core/generic_impls.aic"
  "examples/core/error_conversion.aic"
  "examples/core/associated_constants.aic"
  "examples/core/constant_patterns.aic"
  "examples/core/associated_types.aic"
  "examples/core/associated_type_owners.aic"
  "examples/core/generic_iterators.aic"
  "examples/core/trait_method_types.aic"
  "examples/core/for_in_loop.aic"
  "examples/core/formatter_comments.aic"
  "examples/core/line_layout.aic"
  "examples/core/borrow_checker_completeness.aic"
  "examples/core/result_propagation.aic"
  "examples/core/mut_vec.aic"
  "examples/core/vec_capacity.aic"
  "examples/core/core_language_tour.aic"
  "examples/core/traits_and_dispatch_tour.aic"
  "examples/core/integer_division_semantics.aic"
  "examples/core/early_return_and_diverging.aic"
  "examples/core/closure_capture_by_value.aic"
  "examples/core/std_name_shadowing.aic"
  "examples/core/generic_argument_inference.aic"
  "examples/core/check_build_parity.aic"
  "examples/core/method_values.aic"
  "examples/core/place_assignment.aic"
  "examples/core/block_expressions.aic"
  "examples/core/match_arm_block_constructors.aic"
  "examples/core/repeated_contract_clauses.aic"
  "examples/core/repeated_contract_clause_violation.aic"
  "examples/core/unit_variants.aic"
  "examples/core/pattern_lets.aic"
  "examples/core/option_combinators.aic"
  "examples/core/variant_fields.aic"
  "examples/core/indexing.aic"
  "examples/core/numeric_conversions.aic"
  "examples/core/checked_arithmetic.aic"
  "examples/core/integer_overflow_trap.aic"
  "examples/core/loop_labels.aic"
  "examples/core/ranges_and_patterns.aic"
  "examples/core/number_literals.aic"
  "examples/core/closure_inference.aic"
  "examples/core/closure_pattern_bindings.aic"
  "examples/core/fstring_without_imports.aic"
  "examples/core/integer_width_type_arguments.aic"
  "examples/core/unit_values.aic"
  "examples/core/type_argument_arity.aic"
  "examples/core/try_error_types.aic"
  "examples/core/let_typed_by_later_use.aic"
  "examples/core/names_and_result_types.aic"
  "examples/core/literal_text_and_width.aic"
  "examples/core/bound_trait_methods.aic"
  "examples/core/bounded_type_parameters.aic"
  "examples/core/integer_literal_limits.aic"
  "examples/core/shared_import_tails"
  "examples/core/private_items"
  "examples/core/user_effects"
  "examples/core/effect_polymorphism.aic"
  "examples/core/equal_type_names"
  "examples/core/costs_of_calls"
  "examples/core/equal_method_names"
  "examples/core/relative_entry_paths"
  "examples/core/char_and_byte_ranges.aic"
  "examples/core/discard_bindings.aic"
  "examples/core/constant_memory.aic"
  "examples/core/handle_ownership.aic"
  "examples/core/drop_effects.aic"
  "examples/core/small_fields.aic"
  "examples/core/capability_clause.aic"
  "examples/io/scoped_directory.aic"
  "examples/io/tls_certificate_text.aic"
  "examples/io/exact_reads.aic"
  "examples/io/tls_server.aic"
  "examples/io/terminal_prompt.aic"
  "examples/core/drop_single_owner.aic"
  "examples/core/drop_on_panic.aic"
  "examples/core/catch_panic.aic"
  "examples/core/shift_amounts.aic"
  "examples/core/memory_counts.aic"
  "examples/core/catch_many_panics.aic"
  "examples/core/empty_place_after_panic.aic"
  "examples/core/core_traits.aic"
  "examples/core/derive.aic"
  "examples/core/ownership_shares.aic"
  "examples/core/ownership_report.aic"
  "examples/core/hidden_copies.aic"
  "examples/core/no_share.aic"
  "examples/core/no_alloc.aic"
  "examples/core/cost_promises.aic"
  "examples/core/heads_indexes_and_pub_fields.aic"
  "examples/core/box_list.aic"
  "examples/core/box_tree.aic"
  "examples/core/box_map_in_place.aic"
  "examples/core/box_expression_ast.aic"
  "examples/core/references.aic"
  "examples/core/contracts_with_references.aic"
  "examples/core/change_behind_reference.aic"
  "examples/core/changed_parameter.aic"
  "examples/core/changed_maps.aic"
  "examples/core/update_element.aic"
  "examples/core/growing_text.aic"
  "examples/core/element_references.aic"
  "examples/core/explicit_type_arguments.aic"
  "examples/core/tuple_structs.aic"
  "examples/core/string_ergonomics.aic"
  "examples/core/fstring_expressions.aic"
  "examples/core/enum_without_variants.aic"
  "examples/core/match_exhaustiveness.aic"
  "examples/core/vec_value_semantics.aic"
  "examples/core/integer_division_by_zero.aic"
  "examples/core/effects_capabilities_patterns_tour.aic"
  "examples/core/opt_levels_demo.aic"
  "examples/core/tail_call_optimization.aic"
  "examples/core/map_string_workload.aic"
  "examples/core/loop_control.aic"
  "examples/core/borrow_move_join_reinit.aic"
  "examples/core/borrow_call_move_reinit.aic"
  "examples/core/closure_fn_values.aic"
  "examples/core/leak_check_closure_capture.aic"
  "examples/core/borrowed_parameters.aic"
  "examples/core/borrowing_loops.aic"
  "examples/core/match_guard_assigns.aic"
  "examples/core/await_in_expressions.aic"
  "examples/core/short_circuit.aic"
  "examples/core/take_from_vec.aic"
  "examples/core/try_reserve.aic"
  "examples/core/names_keep_their_value.aic"
  "examples/core/tuple_types.aic"
  "examples/core/iterator_trait_pipeline.aic"
  "examples/core/dyn_trait_objects.aic"
  "examples/core/intrinsic_declaration_demo.aic"
  "examples/core/extern_effects.aic"
  "examples/core/total_functions.aic"
  "examples/core/unreachable_arms.aic"
  "examples/core/intrinsic_std_wrapper_migration.aic"
  "examples/core/named_function_arguments.aic"
  "examples/core/struct_methods.aic"
  "examples/core/struct_defaults.aic"
  "examples/core/visibility_modifiers_demo"
  "examples/core/pub_crate_boundary/app"
  "examples/core/enum_methods_option_result.aic"
  "examples/core/cross_compile_targets.aic"
  "examples/core/pattern_or.aic"
  "examples/core/pattern_guard_check.aic"
  "examples/core/pattern_extended_match.aic"
  "examples/core/std_type_with_import.aic"
  "examples/core/const_evaluation.aic"
  "examples/core/generic_names_with_underscores.aic"
  "examples/core/written_type_arguments.aic"
  "examples/core/branch_integer_types.aic"
  "examples/core/number_literal_types.aic"
  "examples/core/unused_result.aic"
  "examples/selfhost/driver_basic.aic"
  "examples/selfhost/driver_package"
  "examples/verify/capability_protocol_ok.aic"
  "examples/verify/fs_protocol_ok.aic"
  "examples/verify/file_protocol.aic"
  "examples/verify/generic_channel_protocol_ok.aic"
  "examples/verify/used_up_values.aic"
  "examples/verify/must_end.aic"
  "examples/verify/conn_states.aic"
  "examples/verify/net_proc_protocol_ok.aic"
  "examples/verify/says_nothing.aic"
  "examples/verify/range_proofs.aic"
  "examples/verify/show_checks.aic"
  "examples/verify/known_lengths.aic"
  "examples/verify/known_limits.aic"
  "examples/verify/qv_contract_proof_fixed.aic"
  "examples/verify/method_contracts.aic"
  "examples/verify/method_contract_violation.aic"
  "examples/verify/extern_contracts.aic"
  "examples/verify/extern_contract_violation.aic"
  "examples/verify/contract_not_a_number.aic"
  "examples/verify/checked_calls.aic"
  "examples/verify/std_clauses.aic"
  "examples/verify/trait_contracts.aic"
  "examples/verify/newtypes.aic"
  "examples/verify/refinement_types.aic"
  "examples/verify/refinement_facts.aic"
  "examples/verify/solver_proofs.aic"
  "examples/verify/solver_counterexamples.aic"
  "examples/verify/tried_calls.aic"
  "examples/verify/loops_and_recursion.aic"
  "examples/verify/old_and_quantifiers.aic"
  "examples/verify/quantifier_violation.aic"
  "examples/verify/generated_tests"
)
# Files that must already be in `aic fmt` canonical form.
fmt_check_pass=(
  "examples/io/exit_codes.aic"
  "examples/e7/suggest_contracts_demo.aic"
  "examples/core/formatter_comments.aic"
  "examples/core/line_layout.aic"
  # A folder: each file of the project.
  "examples/core/user_effects"
  "examples/core/extern_effects.aic"
  "examples/core/total_functions.aic"
  "examples/core/number_literal_out_of_range_invalid.aic"
  "examples/core/unused_result_invalid.aic"
  "examples/core/total_drop_invalid.aic"
  "examples/core/total_functions_invalid.aic"
  "examples/core/unreachable_arms.aic"
  "examples/core/repeated_contract_clauses.aic"
  "examples/core/repeated_contract_clause_violation.aic"
  "examples/verify/used_up_values.aic"
  "examples/verify/must_end.aic"
  "examples/verify/conn_states.aic"
  "examples/verify/used_up_values_invalid.aic"
  "examples/verify/must_end_invalid.aic"
  "examples/verify/must_end_list_invalid.aic"
  "examples/verify/forged_handles_invalid.aic"
  "examples/verify/conn_states_invalid.aic"
  "examples/verify/conn_protocol_invalid.aic"
  "examples/verify/checked_calls.aic"
  "examples/verify/std_clauses.aic"
  "examples/verify/checked_calls_invalid.aic"
  "examples/verify/std_clauses_invalid.aic"
  "examples/verify/newtypes.aic"
  "examples/verify/newtypes_invalid.aic"
  "examples/verify/refinement_types.aic"
  "examples/verify/refinement_facts.aic"
  "examples/verify/refinement_types_invalid.aic"
  "examples/verify/refinement_values_invalid.aic"
  "examples/verify/solver_proofs.aic"
  "examples/verify/solver_counterexamples.aic"
  "examples/verify/extern_contracts.aic"
  "examples/verify/extern_contract_violation.aic"
  "examples/verify/tried_calls.aic"
  "examples/verify/loops_and_recursion.aic"
  "examples/verify/loops_and_recursion_invalid.aic"
  "examples/verify/tried_calls_invalid.aic"
  "examples/verify/old_and_quantifiers.aic"
  "examples/verify/old_and_quantifiers_invalid.aic"
  "examples/verify/quantifier_violation.aic"
  "examples/core/unit_values.aic"
  "examples/core/try_error_types.aic"
  "examples/core/try_error_type_widening_invalid.aic"
  "examples/core/trait_default_methods.aic"
  "examples/core/supertraits.aic"
  "examples/core/generic_impls.aic"
  "examples/core/error_conversion.aic"
  "examples/core/associated_constants.aic"
  "examples/core/constant_patterns.aic"
  "examples/core/associated_types.aic"
  "examples/core/associated_type_owners.aic"
  "examples/core/generic_iterators.aic"
  "examples/core/derive.aic"
  "examples/core/derive_invalid.aic"
  "examples/data/json_checked_decoding.aic"
  "examples/data/json_derive.aic"
  "examples/data/json_field_names.aic"
  "examples/data/json_handles_invalid.aic"
  "examples/data/json_derive_invalid.aic"
  "examples/test/allocation_limit.aic"
  "examples/test/allocation_limit_exceeded.aic"
  "examples/test/derived_generators.aic"
  "examples/test/derived_generators_invalid.aic"
  "examples/test/edge_values.aic"
  "examples/test/condition_values.aic"
  "examples/test/one_process_for_each_test.aic"
  "examples/test/program_with_tests.aic"
  "examples/core/trait_method_types.aic"
  "examples/core/trait_default_methods_invalid.aic"
  "examples/core/supertraits_invalid.aic"
  "examples/core/generic_impls_invalid.aic"
  "examples/core/error_conversion_invalid.aic"
  "examples/core/associated_constants_invalid.aic"
  "examples/core/constant_patterns_invalid.aic"
  "examples/core/associated_types_invalid.aic"
  "examples/core/generic_iterators_invalid.aic"
  "examples/core/trait_method_types_invalid.aic"
)
# Files whose formatted copy must stay valid, keep every comment, and be a
# fixed point of `aic fmt` (the checked-in file itself is not rewritten).
fmt_roundtrip=(
  "examples/core/formatter_comments.aic"
  "examples/core/place_assignment.aic"
  "examples/core/block_expressions.aic"
  "examples/core/unit_variants.aic"
  "examples/core/pattern_lets.aic"
  "examples/core/option_combinators.aic"
  "examples/core/variant_fields.aic"
  "examples/core/indexing.aic"
  "examples/core/numeric_conversions.aic"
  "examples/core/checked_arithmetic.aic"
  "examples/core/loop_labels.aic"
  "examples/core/ranges_and_patterns.aic"
  "examples/core/number_literals.aic"
  "examples/core/closure_inference.aic"
  "examples/core/explicit_type_arguments.aic"
  "examples/core/tuple_structs.aic"
  "examples/core/string_ergonomics.aic"
  "examples/core/fstring_expressions.aic"
  "examples/core/bound_trait_methods.aic"
  "examples/core/trait_default_methods.aic"
  "examples/core/supertraits.aic"
  "examples/core/generic_impls.aic"
  "examples/core/error_conversion.aic"
  "examples/core/associated_constants.aic"
  "examples/core/constant_patterns.aic"
  "examples/core/associated_types.aic"
  "examples/core/associated_type_owners.aic"
  "examples/core/generic_iterators.aic"
  "examples/core/trait_method_types.aic"
  "examples/core/effect_polymorphism.aic"
  "examples/core/bounded_type_parameters.aic"
  "examples/core/integer_literal_limits.aic"
  "examples/core/shared_import_tails/src/main.aic"
  "examples/core/shared_import_tails/src/report.aic"
  "examples/core/private_items/src/main.aic"
  "examples/core/user_effects/src/main.aic"
  "examples/core/private_items/src/account.aic"
  "examples/core/user_effects/src/storage.aic"
  "examples/core/user_effects/src/audit.aic"
  "examples/core/costs_of_calls/src/main.aic"
  "examples/core/costs_of_calls/src/text/label.aic"
  "examples/core/equal_type_names/src/main.aic"
  "examples/core/equal_type_names/src/post/parcel.aic"
  "examples/core/equal_type_names/src/shop/order.aic"
  "examples/core/equal_method_names/src/main.aic"
  "examples/core/equal_method_names/src/audit/log.aic"
  "examples/core/equal_method_names/src/screen/view.aic"
  "examples/core/relative_entry_paths/src/main.aic"
  "examples/core/relative_entry_paths/lib/area.aic"
  "examples/core/char_and_byte_ranges.aic"
  "examples/core/discard_bindings.aic"
  "examples/core/constant_memory.aic"
  "examples/core/handle_ownership.aic"
  "examples/core/drop_effects.aic"
  "examples/core/small_fields.aic"
  "examples/core/capability_clause.aic"
  "examples/io/scoped_directory.aic"
  "examples/io/tls_certificate_text.aic"
  "examples/io/exact_reads.aic"
  "examples/io/tls_server.aic"
  "examples/io/terminal_prompt.aic"
  "examples/core/drop_single_owner.aic"
  "examples/core/drop_on_panic.aic"
  "examples/core/catch_panic.aic"
  "examples/core/shift_amounts.aic"
  "examples/core/memory_counts.aic"
  "examples/core/catch_many_panics.aic"
  "examples/core/empty_place_after_panic.aic"
  "examples/core/core_traits.aic"
  "examples/core/derive.aic"
  "examples/core/ownership_shares.aic"
  "examples/core/ownership_report.aic"
  "examples/e7/ownership_diff_v1.aic"
  "examples/e7/ownership_diff_v2.aic"
  "examples/e7/behavior_diff_v1.aic"
  "examples/e7/behavior_diff_v2.aic"
  "examples/e7/review/base/src/main.aic"
  "examples/e7/review/base/src/price.aic"
  "examples/e7/review/base/tests/price_tests.aic"
  "examples/e7/review/candidate/src/main.aic"
  "examples/e7/review/candidate/src/price.aic"
  "examples/e7/review/candidate/tests/price_tests.aic"
  "examples/e7/bug_fix/base/src/main.aic"
  "examples/e7/bug_fix/base/src/eval.aic"
  "examples/e7/bug_fix/base/tests/eval_tests.aic"
  "examples/e7/bug_fix/candidate/src/main.aic"
  "examples/e7/bug_fix/candidate/src/eval.aic"
  "examples/e7/bug_fix/candidate/tests/eval_tests.aic"
  "examples/core/hidden_copies.aic"
  "examples/core/no_share.aic"
  "examples/core/no_alloc.aic"
  "examples/core/cost_promises.aic"
  "examples/core/heads_indexes_and_pub_fields.aic"
  "examples/core/box_list.aic"
  "examples/core/box_tree.aic"
  "examples/core/box_map_in_place.aic"
  "examples/core/box_expression_ast.aic"
  "examples/core/references.aic"
  "examples/core/contracts_with_references.aic"
  "examples/core/change_behind_reference.aic"
  "examples/core/changed_parameter.aic"
  "examples/core/changed_maps.aic"
  "examples/core/update_element.aic"
  "examples/core/growing_text.aic"
  "examples/core/element_references.aic"
  "examples/e7/typed_holes.aic"
  "examples/e1/syntax_showcase.aic"
  "examples/core/struct_defaults.aic"
  "examples/core/tuple_types.aic"
  "examples/core/for_in_loop.aic"
  "examples/data/template_literals.aic"
  "examples/core/visibility_modifiers_demo/src/api.aic"
  "std/vec.aic"
  "std/box.aic"
)
check_fail=(
  "examples/effects_reject.aic"
  "examples/e4/transitive_effect_violation.aic"
  "examples/e7/diag_errors.aic"
  "examples/vscode/error_lens_diagnostics.aic"
  "examples/io/effect_misuse_fs.aic"
  "examples/e8/conformance_pack/diagnostics/missing_effect.aic"
  "examples/io/lock_guard_invalid.aic"
  "examples/io/socket_moved_invalid.aic"
  "examples/verify/capability_missing_invalid.aic"
  "examples/verify/fs_protocol_invalid.aic"
  "examples/verify/file_protocol_invalid.aic"
  "examples/verify/generic_channel_protocol_invalid.aic"
  "examples/verify/used_up_values_invalid.aic"
  "examples/verify/must_end_invalid.aic"
  "examples/verify/must_end_list_invalid.aic"
  "examples/verify/forged_handles_invalid.aic"
  "examples/verify/conn_states_invalid.aic"
  "examples/verify/conn_protocol_invalid.aic"
  "examples/verify/net_proc_protocol_invalid.aic"
  "examples/verify/qv_contract_proof_fail.aic"
  "examples/verify/checked_calls_invalid.aic"
  "examples/verify/std_clauses_invalid.aic"
  "examples/verify/trait_contracts_invalid.aic"
  "examples/verify/loops_and_recursion_invalid.aic"
  "examples/verify/tried_calls_invalid.aic"
  "examples/verify/contract_exits.aic"
  "examples/e4/non_empty_string_ctor.aic"
  "examples/e4/contracts_all_returns.aic"
  "examples/contracts_abs_fail.aic"
  "examples/verify/old_and_quantifiers_invalid.aic"
  "examples/verify/newtypes_invalid.aic"
  "examples/verify/refinement_types_invalid.aic"
  "examples/verify/refinement_values_invalid.aic"
  "examples/core/intrinsic_declaration_invalid_body.aic"
  "examples/core/extern_effects_pure_caller_invalid.aic"
  "examples/core/trait_unsupported_members_invalid.aic"
  "examples/core/trait_default_methods_invalid.aic"
  "examples/core/supertraits_invalid.aic"
  "examples/core/generic_impls_invalid.aic"
  "examples/core/error_conversion_invalid.aic"
  "examples/core/associated_constants_invalid.aic"
  "examples/core/constant_patterns_invalid.aic"
  "examples/core/associated_types_invalid.aic"
  "examples/core/generic_iterators_invalid.aic"
  "examples/core/trait_method_types_invalid.aic"
  "examples/core/unknown_type_invalid.aic"
  "examples/core/std_type_without_import_invalid.aic"
  "examples/core/const_evaluation_invalid.aic"
  "examples/core/closure_capture_mutation_invalid.aic"
  "examples/core/match_missing_witness_invalid.aic"
  "examples/core/constant_overflow_invalid.aic"
  "examples/core/pub_crate_boundary/app_invalid"
  "examples/core/integer_width_type_arguments_invalid.aic"
  "examples/core/non_generic_type_arguments_invalid.aic"
  "examples/core/try_error_type_widening_invalid.aic"
  "examples/core/let_pattern_left_out_invalid.aic"
  "examples/core/let_typed_by_later_use_invalid.aic"
  "examples/core/bounded_type_parameters_invalid.aic"
  "examples/core/integer_literal_limits_invalid.aic"
  "examples/core/shared_import_tails/main_invalid.aic"
  "examples/core/private_items/main_invalid.aic"
  "examples/core/user_effects/main_invalid.aic"
  "examples/core/effect_polymorphism_invalid.aic"
  "examples/core/equal_type_names/main_invalid.aic"
  "examples/core/equal_method_names/main_invalid.aic"
  "examples/core/char_and_byte_ranges_invalid.aic"
  "examples/core/discard_bindings_invalid.aic"
  "examples/core/handle_ownership_invalid.aic"
  "examples/core/changed_parameter_invalid.aic"
  "examples/core/drop_effects_invalid.aic"
  "examples/core/capability_clause_invalid.aic"
  "examples/io/scoped_directory_invalid.aic"
  "examples/core/drop_single_owner_invalid.aic"
  "examples/core/explicit_drop_invalid.aic"
  "examples/core/drop_form_invalid.aic"
  "examples/core/drop_target_invalid.aic"
  "examples/core/core_traits_invalid.aic"
  "examples/core/derive_invalid.aic"
  "examples/data/generic_map_keys_invalid.aic"
  "examples/data/json_handles_invalid.aic"
  "examples/data/json_derive_invalid.aic"
  "examples/data/json_field_names_invalid.aic"
  "examples/test/derived_generators_invalid.aic"
  "examples/core/no_share_invalid.aic"
  "examples/core/no_alloc_invalid.aic"
  "examples/core/cost_promises_invalid.aic"
  "examples/core/unknown_attributes_invalid.aic"
  "examples/core/moved_by_call_invalid.aic"
  "examples/core/references_invalid.aic"
  "examples/core/changed_maps_invalid.aic"
  "examples/core/catch_panic_invalid.aic"
  "examples/core/catch_panic_reference_invalid.aic"
  "examples/core/receiver_missing_comma_invalid.aic"
)
run_pass=(
  "examples/option_match.aic"
  "examples/contracts_abs_ok.aic"
  "examples/e4/verified_abs.aic"
  "examples/e5/hello_int.aic"
  "examples/e5/enum_match.aic"
  "examples/e5/generic_pair.aic"
  "examples/e5/string_len.aic"
  "examples/e6/std_smoke.aic"
  "examples/e6/std_docs_walkthrough.aic"
  "examples/e1/syntax_showcase.aic"
  "examples/e2/explicit_imports.aic"
  "examples/e2/multi_file_app/src/main.aic"
  "examples/io/fs_backup.aic"
  "examples/io/fs_all_ops.aic"
  "examples/io/fs_async_await_bridge.aic"
  "examples/io/fs_async_runtime_controls.aic"
  "examples/io/fs_async_tasks.aic"
  "examples/io/async_nested_futures.aic"
  "examples/io/raii_file_cleanup.aic"
  "examples/io/file_flush.aic"
  "examples/io/drop_trait_cleanup.aic"
  "examples/io/error_context_chain.aic"
  "examples/io/stream_copy.aic"
  "examples/io/error_handling.aic"
  "examples/io/cli_file_pipeline.aic"
  "examples/io/process_pipeline.aic"
  "examples/io/run_program.aic"
  "examples/io/tcp_echo.aic"
  "examples/io/http_exchange.aic"
  "examples/io/tcp_echo_client.aic"
  "examples/io/tcp_socket_tuning.aic"
  "examples/io/async_net_event_loop.aic"
  "examples/io/async_net_worker_pool.aic"
  "examples/io/async_await_submit_bridge.aic"
  "examples/io/async_lifecycle_controls.aic"
  "examples/io/prod_t1_intrinsics_runtime_smoke.aic"
  "examples/io/tls_connect.aic"
  "examples/io/tls_async_submit_wait.aic"
  "examples/io/tls_metadata_pinning_scaffold.aic"
  "examples/io/async_runtime_pressure_gating.aic"
  "examples/io/tls_policy_defaults.aic"
  "examples/io/worker_pool.aic"
  "examples/io/many_senders_and_receivers.aic"
  "examples/io/maps_in_threads.aic"
  "examples/io/maps_between_threads.aic"
  "examples/io/shared_values.aic"
  "examples/io/channels_close_themselves.aic"
  "examples/io/sockets_close_themselves.aic"
  "examples/io/shared_listener.aic"
  "examples/io/shared_connection.aic"
  "examples/io/tasks_end_by_themselves.aic"
  "examples/io/async_ops_end_themselves.aic"
  "examples/io/channel_slot_reuse.aic"
  "examples/io/mutex_rwlock_shared_state.aic"
  "examples/io/arc_mutex_shared_ownership.aic"
  "examples/io/atomic_counter_vs_mutex.aic"
  "examples/io/thread_local_isolation.aic"
  "examples/io/generic_channel_types.aic"
  "examples/io/structured_concurrency.aic"
  "examples/io/select_multi_channel.aic"
  "examples/io/file_processor.aic"
  "examples/io/log_tee.aic"
  "examples/io/env_config.aic"
  "examples/io/subprocess_pipeline.aic"
  "examples/io/ffi_string_view_return_demo"
  "examples/io/exit_codes.aic"
  "examples/crypto/pg_scram_auth.aic"
  "examples/crypto/secure_token.aic"
  "examples/test/std_testing_asserts.aic"
  "examples/test/allocation_limit.aic"
  "examples/test/derived_generators.aic"
  "examples/test/edge_values.aic"
  "examples/test/condition_values.aic"
  "examples/test/one_process_for_each_test.aic"
  "examples/test/program_with_tests.aic"
  "examples/data/bitwise_protocol.aic"
  "examples/data/binary_protocol.aic"
  "examples/data/buffer_untyped_literals.aic"
  "examples/data/broken_text.aic"
  "examples/data/bytes_random_access.aic"
  "examples/data/net_typed_endpoint_u16.aic"
  "examples/data/wave5_numeric_end_to_end.aic"
  "examples/data/wave5_migration_buffer_u32.aic"
  "examples/data/log_parse_regex.aic"
  "examples/data/join_module_qualification.aic"
  "examples/data/map_headers.aic"
  "examples/data/map_bool_values.aic"
  "examples/data/map_u64_values.aic"
  "examples/data/generic_map_keys.aic"
  "examples/data/map_bytes_and_u64_keys_values.aic"
  "examples/data/deque_workloads.aic"
  "examples/data/float_ops.aic"
  "examples/data/float_text.aic"
  "examples/data/float_digits.aic"
  "examples/data/math_functions.aic"
  "examples/data/math_ops.aic"
  "examples/data/config_json.aic"
  "examples/data/serde_models.aic"
  "examples/data/serde_negative_cases.aic"
  "examples/data/json_checked_decoding.aic"
  "examples/data/json_derive.aic"
  "examples/data/json_field_names.aic"
  "examples/data/string_comparison_eq_ne.aic"
  "examples/data/string_ops.aic"
  "examples/data/string_unicode_case_trim.aic"
  "examples/data/char_ops.aic"
  "examples/data/template_literals.aic"
  "examples/data/address_parts.aic"
  "examples/data/audit_timestamps.aic"
  "examples/data/ingest_transform_emit.aic"
  "examples/data/data_stack_negative_cases.aic"
  "examples/e6/deps_checksum.aic"
  "examples/e6/pkg_app"
  "examples/e7/cli_smoke.aic"
  "examples/e7/suggest_contracts_demo.aic"
  "examples/core/dyn_trait_objects.aic"
  "examples/vscode/snippets_showcase.aic"
  "examples/vscode/inlay_hints_demo.aic"
  "examples/vscode/semantic_highlighting_showcase.aic"
  "examples/vscode/status_bar_demo.aic"
  "examples/vscode/symbol_outline.aic"
  "examples/vscode/marketplace_packaging_demo.aic"
  "examples/vscode/folding_selection_showcase.aic"
  "examples/vscode/auto_import_workspace"
  "examples/vscode/call_hierarchy_showcase.aic"
  "examples/vscode/extension_test_suite_demo.aic"
  "examples/vscode/doc_hover_completion_showcase.aic"
  "examples/vscode/debugger_launch_demo.aic"
  "examples/agent/lsp_workspace"
  "examples/agent/incremental_demo/app"
  "examples/e8/conformance_pack/codegen/enum_codegen.aic"
  "examples/e8/roundtrip_random_seed.aic"
  "examples/e8/matrix_program.aic"
  "examples/e8/large_project_bench/bench03_effects_contracts.aic"
  "examples/e9/sandbox_smoke.aic"
  "examples/ops/observability_demo/main.aic"
  "examples/core/async_ping.aic"
  "examples/core/async_trait_methods.aic"
  "examples/core/trait_sort.aic"
  "examples/core/trait_methods.aic"
  "examples/core/trait_default_methods.aic"
  "examples/core/supertraits.aic"
  "examples/core/generic_impls.aic"
  "examples/core/error_conversion.aic"
  "examples/core/associated_constants.aic"
  "examples/core/constant_patterns.aic"
  "examples/core/associated_types.aic"
  "examples/core/associated_type_owners.aic"
  "examples/core/generic_iterators.aic"
  "examples/core/trait_method_types.aic"
  "examples/core/for_in_loop.aic"
  "examples/core/formatter_comments.aic"
  "examples/core/line_layout.aic"
  "examples/core/borrow_checker_completeness.aic"
  "examples/core/result_propagation.aic"
  "examples/core/mut_vec.aic"
  "examples/core/vec_capacity.aic"
  "examples/core/core_language_tour.aic"
  "examples/core/traits_and_dispatch_tour.aic"
  "examples/core/integer_division_semantics.aic"
  "examples/core/early_return_and_diverging.aic"
  "examples/core/closure_capture_by_value.aic"
  "examples/core/std_name_shadowing.aic"
  "examples/core/generic_argument_inference.aic"
  "examples/core/check_build_parity.aic"
  "examples/core/method_values.aic"
  "examples/core/place_assignment.aic"
  "examples/core/block_expressions.aic"
  "examples/core/match_arm_block_constructors.aic"
  "examples/core/repeated_contract_clauses.aic"
  "examples/core/unit_variants.aic"
  "examples/core/pattern_lets.aic"
  "examples/core/option_combinators.aic"
  "examples/core/variant_fields.aic"
  "examples/core/indexing.aic"
  "examples/core/numeric_conversions.aic"
  "examples/core/checked_arithmetic.aic"
  "examples/core/loop_labels.aic"
  "examples/core/ranges_and_patterns.aic"
  "examples/core/number_literals.aic"
  "examples/core/closure_inference.aic"
  "examples/core/closure_pattern_bindings.aic"
  "examples/core/fstring_without_imports.aic"
  "examples/core/integer_width_type_arguments.aic"
  "examples/core/unit_values.aic"
  "examples/core/type_argument_arity.aic"
  "examples/core/try_error_types.aic"
  "examples/core/let_typed_by_later_use.aic"
  "examples/core/names_and_result_types.aic"
  "examples/core/literal_text_and_width.aic"
  "examples/core/bound_trait_methods.aic"
  "examples/core/bounded_type_parameters.aic"
  "examples/core/integer_literal_limits.aic"
  "examples/core/shared_import_tails"
  "examples/core/private_items"
  "examples/core/user_effects"
  "examples/core/effect_polymorphism.aic"
  "examples/core/equal_type_names"
  "examples/core/costs_of_calls"
  "examples/core/equal_method_names"
  "examples/core/relative_entry_paths"
  "examples/core/char_and_byte_ranges.aic"
  "examples/core/discard_bindings.aic"
  "examples/core/constant_memory.aic"
  "examples/core/handle_ownership.aic"
  "examples/core/drop_effects.aic"
  "examples/core/small_fields.aic"
  "examples/core/capability_clause.aic"
  "examples/io/scoped_directory.aic"
  "examples/io/tls_certificate_text.aic"
  "examples/io/exact_reads.aic"
  "examples/io/tls_server.aic"
  "examples/io/terminal_prompt.aic"
  "examples/core/drop_single_owner.aic"
  "examples/core/drop_on_panic.aic"
  "examples/core/catch_panic.aic"
  "examples/core/shift_amounts.aic"
  "examples/core/memory_counts.aic"
  "examples/core/catch_many_panics.aic"
  "examples/core/empty_place_after_panic.aic"
  "examples/core/core_traits.aic"
  "examples/core/derive.aic"
  "examples/core/ownership_shares.aic"
  "examples/core/ownership_report.aic"
  "examples/e7/ownership_diff_v1.aic"
  "examples/e7/ownership_diff_v2.aic"
  "examples/e7/behavior_diff_v1.aic"
  "examples/e7/behavior_diff_v2.aic"
  "examples/e7/review/base/src/main.aic"
  "examples/e7/review/candidate/src/main.aic"
  "examples/e7/bug_fix/base/src/main.aic"
  "examples/e7/bug_fix/candidate/src/main.aic"
  "examples/core/hidden_copies.aic"
  "examples/core/no_share.aic"
  "examples/core/no_alloc.aic"
  "examples/core/cost_promises.aic"
  "examples/core/heads_indexes_and_pub_fields.aic"
  "examples/core/box_list.aic"
  "examples/core/box_tree.aic"
  "examples/core/box_map_in_place.aic"
  "examples/core/box_expression_ast.aic"
  "examples/core/references.aic"
  "examples/core/contracts_with_references.aic"
  "examples/core/change_behind_reference.aic"
  "examples/core/changed_parameter.aic"
  "examples/core/changed_maps.aic"
  "examples/core/update_element.aic"
  "examples/core/growing_text.aic"
  "examples/core/element_references.aic"
  "examples/core/explicit_type_arguments.aic"
  "examples/core/tuple_structs.aic"
  "examples/core/string_ergonomics.aic"
  "examples/core/fstring_expressions.aic"
  "examples/core/enum_without_variants.aic"
  "examples/core/match_exhaustiveness.aic"
  "examples/core/vec_value_semantics.aic"
  "examples/core/effects_capabilities_patterns_tour.aic"
  "examples/core/opt_levels_demo.aic"
  "examples/core/tail_call_optimization.aic"
  "examples/core/map_string_workload.aic"
  "examples/core/loop_control.aic"
  "examples/core/borrow_move_join_reinit.aic"
  "examples/core/borrow_call_move_reinit.aic"
  "examples/core/closure_context_inference.aic"
  "examples/core/closure_fn_values.aic"
  "examples/core/leak_check_closure_capture.aic"
  "examples/core/borrowed_parameters.aic"
  "examples/core/borrowing_loops.aic"
  "examples/core/match_guard_assigns.aic"
  "examples/core/await_in_expressions.aic"
  "examples/core/short_circuit.aic"
  "examples/core/take_from_vec.aic"
  "examples/core/try_reserve.aic"
  "examples/core/names_keep_their_value.aic"
  "examples/core/tuple_types.aic"
  "examples/core/iterator_trait_pipeline.aic"
  "examples/core/named_function_arguments.aic"
  "examples/core/struct_methods.aic"
  "examples/core/struct_defaults.aic"
  "examples/core/visibility_modifiers_demo"
  "examples/core/pub_crate_boundary/app"
  "examples/core/enum_methods_option_result.aic"
  "examples/core/cross_compile_targets.aic"
  "examples/core/pattern_or.aic"
  "examples/core/std_type_with_import.aic"
  "examples/core/const_evaluation.aic"
  "examples/core/generic_names_with_underscores.aic"
  "examples/core/written_type_arguments.aic"
  "examples/core/branch_integer_types.aic"
  "examples/core/number_literal_types.aic"
  "examples/core/unused_result.aic"
  "examples/selfhost/driver_basic.aic"
  "examples/selfhost/driver_package"
  "examples/verify/generic_channel_protocol_ok.aic"
  "examples/verify/used_up_values.aic"
  "examples/verify/must_end.aic"
  "examples/verify/conn_states.aic"
  "examples/verify/range_proofs.aic"
  "examples/verify/show_checks.aic"
  "examples/verify/known_lengths.aic"
  "examples/verify/known_limits.aic"
  "examples/verify/qv_contract_proof_fixed.aic"
  "examples/verify/method_contracts.aic"
  "examples/verify/checked_calls.aic"
  "examples/verify/std_clauses.aic"
  "examples/verify/trait_contracts.aic"
  "examples/verify/newtypes.aic"
  "examples/verify/refinement_types.aic"
  "examples/verify/refinement_facts.aic"
  "examples/verify/contract_exits.aic"
  "examples/verify/solver_proofs.aic"
  "examples/verify/solver_counterexamples.aic"
  "examples/verify/tried_calls.aic"
  "examples/verify/loops_and_recursion.aic"
  "examples/verify/old_and_quantifiers.aic"
)
run_fail=(
  "examples/e4/non_empty_string_ctor.aic:contract_violation{kind:invariant,owner:NonEmptyString}"
  "examples/contracts_abs_fail.aic:ensures failed"
  "examples/e4/contracts_all_returns.aic:ensures failed"
  "examples/e5/panic_line_map.aic:AICore panic at panic_line_map.aic:4:11:"
  "examples/verify/method_contract_violation.aic:contract_violation{kind:requires,owner:Account::withdraw}"
  "examples/verify/quantifier_violation.aic:requires failed in total for \`price\` = -4"
  "examples/verify/extern_contract_violation.aic:extern_contract_violation.aic:13:9: contract_violation{kind:ensures,owner:labs}: ensures failed in labs, a C function"
  "examples/verify/contract_not_a_number.aic:contract_violation{kind:requires,owner:half}"
  "examples/core/repeated_contract_clause_violation.aic:AICore panic at repeated_contract_clause_violation.aic:11:14: contract_violation{kind:requires,owner:percent}"
  "examples/core/integer_division_by_zero.aic:division_by_zero{op:div,type:Int}"
  "examples/core/integer_overflow_trap.aic:integer_overflow{op:add,type:UInt8}: UInt8 addition overflows"
)

wave1_numeric_check_candidates=(
  "examples/core/int128_uint128.aic"
  "examples/data/std_numeric.aic"
)
wave1_numeric_run_candidates=(
  "examples/core/int128_uint128.aic"
  "examples/data/std_numeric.aic"
)
wave1_numeric_run_smoke=()

wave2a_size_check_candidates=(
  "examples/core/isize_usize_uint.aic"
  "examples/core/isize_usize_conversions.aic"
)
wave2a_size_run_candidates=(
  "examples/core/isize_usize_uint.aic"
  "examples/core/isize_usize_conversions.aic"
)
wave2a_size_run_smoke=()

wave2b_float_check_candidates=(
  "examples/types/float32_float64_precision.aic"
  "examples/types/float_ffi_contract.aic"
)
wave2b_float_run_candidates=(
  "examples/types/float32_float64_precision.aic"
  "examples/types/float_ffi_contract.aic"
)
wave2b_float_run_smoke=()

if [[ "$INCLUDE_PROTOCOL_EXAMPLES" == "1" ]]; then
  check_pass+=(
    "examples/io/postgres_tls_scram_reference.aic"
    "examples/crypto/pg_scram_auth.aic"
  )
  run_pass+=(
    "examples/io/postgres_tls_scram_reference.aic"
    "examples/crypto/pg_scram_auth.aic"
  )
fi

for f in "${wave1_numeric_check_candidates[@]}"; do
  if [[ -f "$f" || -d "$f" ]]; then
    check_pass+=("$f")
  fi
done

for f in "${wave1_numeric_run_candidates[@]}"; do
  if [[ -f "$f" || -d "$f" ]]; then
    run_pass+=("$f")
    wave1_numeric_run_smoke+=("$f")
  fi
done

for f in "${wave2a_size_check_candidates[@]}"; do
  if [[ -f "$f" || -d "$f" ]]; then
    check_pass+=("$f")
  fi
done

for f in "${wave2a_size_run_candidates[@]}"; do
  if [[ -f "$f" || -d "$f" ]]; then
    run_pass+=("$f")
    wave2a_size_run_smoke+=("$f")
  fi
done

for f in "${wave2b_float_check_candidates[@]}"; do
  if [[ -f "$f" || -d "$f" ]]; then
    check_pass+=("$f")
  fi
done

for f in "${wave2b_float_run_candidates[@]}"; do
  if [[ -f "$f" || -d "$f" ]]; then
    run_pass+=("$f")
    wave2b_float_run_smoke+=("$f")
  fi
done

build_compiler() {
  local target_dir
  cargo build --quiet --locked --bin aic
  target_dir="$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
  cp "$target_dir/debug/aic" "$ARTIFACT_DIR/aic"
}

# Starts a check, a function of this script with its arguments, next to the
# others that run. Each one has its own scratch files, and is its own process
# group, so `stop` also ends the programs that it started.
in_parallel() {
  while (( $(jobs -pr | wc -l) >= MAX_JOBS )); do
    sleep 0.05
  done
  job_count=$((job_count + 1))
  local dir="$ARTIFACT_DIR/jobs/$job_count"
  mkdir -p "$dir/tmp"
  echo "$*" >"$dir/command"
  {
    set -m
    (
      export TMPDIR="$dir/tmp"
      EXAMPLE_OUT="$dir/example.out"
      EXAMPLE_ERR="$dir/example.err"
      "$@"
      rm -rf "$dir/tmp"
      touch "$dir/passed"
    ) </dev/null >"$dir/log" 2>&1 &
    set +m
  } 2>/dev/null # On macOS, Bash sometimes says "child setpgid" here.
}

# Waits for the checks that `in_parallel` started, and prints what they printed.
finish_jobs() {
  local failed=0
  local dir
  wait
  while (( finished_jobs < job_count )); do
    finished_jobs=$((finished_jobs + 1))
    dir="$ARTIFACT_DIR/jobs/$finished_jobs"
    cat "$dir/log" >&2
    if [[ ! -f "$dir/passed" ]]; then
      echo "failed: $(<"$dir/command")" >&2
      failed=$((failed + 1))
    fi
  done
  if (( failed > 0 )); then
    echo "$failed example checks failed" >&2
    exit 1
  fi
}

check_format() {
  "${AIC[@]}" fmt "$1" --check
}

expect_fmt_roundtrip() {
  in_parallel check_fmt_roundtrip "$@"
}

check_fmt_roundtrip() {
  local file="$1"
  local copy="$ARTIFACT_DIR/fmt-roundtrip/${file//\//__}"
  mkdir -p "$ARTIFACT_DIR/fmt-roundtrip"
  cp "$file" "$copy"
  if ! "${AIC[@]}" fmt "$copy" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "aic fmt failed for: $file" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  if ! "${AIC[@]}" fmt "$copy" --check >/dev/null 2>"$EXAMPLE_ERR"; then
    echo "aic fmt is not idempotent for: $file" >&2
    exit 1
  fi
  python3 - "$file" "$copy" <<'PY'
import pathlib, sys

def comments(path):
    out = []
    for line in pathlib.Path(path).read_text().splitlines():
        in_string = False
        idx = 0
        while idx < len(line):
            ch = line[idx]
            if ch == "\\" and in_string:
                idx += 2
                continue
            if ch == '"':
                in_string = not in_string
            elif not in_string and line.startswith("//", idx):
                out.append(line[idx:].rstrip())
                break
            idx += 1
    return sorted(out)

before, after = comments(sys.argv[1]), comments(sys.argv[2])
if before != after:
    raise SystemExit(f"aic fmt changed comments in {sys.argv[1]}: {len(before)} -> {len(after)}")
if "<?>" in pathlib.Path(sys.argv[2]).read_text():
    raise SystemExit(f"aic fmt printed an internal type marker for {sys.argv[1]}")
PY
}

expect_run_fail() {
  in_parallel check_run_fail "$@"
}

check_run_fail() {
  local file="$1"
  local marker="${2:-ensures failed}"
  if "${AIC[@]}" run "$file" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "expected run failure but passed: $file" >&2
    exit 1
  fi
  if ! grep -q "$marker" "$EXAMPLE_ERR" && ! grep -q "$marker" "$EXAMPLE_OUT"; then
    echo "expected contract failure marker not found for: $file" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
}

expect_run_success() {
  in_parallel check_run_success "$@"
}

check_run_success() {
  local file="$1"
  # An example that reads must not wait for the person who started this script.
  if ! "${AIC[@]}" run "$file" </dev/null >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "expected run success but failed: $file" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
}

expect_run_value() {
  in_parallel check_run_value "$@"
}

check_run_value() {
  local file="$1"
  local expected="$2"
  # Keeps standard error out of the log: `catch_many_panics.aic` writes 10,000 lines.
  check_run_success "$file"
  local got
  got="$(tr -d '\r' <"$EXAMPLE_OUT" | tail -n 1)"
  if [[ "$got" != "$expected" ]]; then
    echo "unexpected output for $file: expected '$expected' got '$got'" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
}

# `aic review` for a change from `<folder>/base` to `<folder>/candidate` prints
# `<folder>/review.txt`. The other arguments are options of `aic review`. The names of the
# commits and the ids are left out, because they depend on the time and on the texts of the
# report.
expect_review() {
  in_parallel check_review "$@"
}

check_review() {
  local name="$1"
  shift
  local example="$PWD/$name"
  local folder="$TMPDIR/review"
  local code=0
  cp -R "$example/base" "$folder"
  # The checks can run in a hook of git, which names the repository of the compiler.
  unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX
  export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
  (
    cd "$folder"
    git init --quiet
    git add --all
    git -c user.name=example -c user.email=example@example.invalid \
      commit --quiet --message "Version 0.1.0"
    cp -R "$example/candidate/." .
    "${AIC[@]}" review --base HEAD "$@"
  ) >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR" || code=$?
  if [[ "$code" != 1 ]]; then
    echo "expected exit code 1, got $code: aic review $name $*" >&2
    cat "$EXAMPLE_OUT" "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  if ! tr -d '\r' <"$EXAMPLE_OUT" | grep -v -E '^ +(base|candidate|id): ' | diff "$example/review.txt" - >&2; then
    echo "unexpected review of $name" >&2
    exit 1
  fi
}

# Makes the repository of `examples/pkg/git_dependency`, as its README.md says, and runs
# `aic lock` and then `aic` with the arguments. The last line of the output is `expected`.
check_git_dependency() {
  local expected="$1"
  shift
  local folder="$TMPDIR/git_dependency"
  cp -R examples/pkg/git_dependency "$folder"
  # The checks can run in a hook of git, which names the repository of the compiler.
  unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX
  export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 AIC_HOME="$TMPDIR/home"
  (
    cd "$folder/greeting"
    git init --quiet
    git add --all
    git -c user.name=example -c user.email=example@example.invalid \
      commit --quiet --message "Version 0.1.0"
    git tag v0.1.0
  )
  cd "$folder/app"
  "${AIC[@]}" lock >"$EXAMPLE_OUT"
  local got
  got="$("${AIC[@]}" "$@" | tail -n 1)"
  if [[ "$got" != "$expected" ]]; then
    echo "unexpected output of \`aic $*\` in git_dependency: expected '$expected' got '$got'" >&2
    exit 1
  fi
}

# `aic check --report-shares` prints what the file next to the example has.
expect_share_report() {
  in_parallel check_share_report "$@"
}

check_share_report() {
  local file="$1"
  local expected="${file%.aic}.report.txt"
  if ! "${AIC[@]}" check --report-shares "$file" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "expected check success but failed: $file" >&2
    cat "$EXAMPLE_OUT" "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  # The report has absolute paths.
  if ! tr -d '\r' <"$EXAMPLE_OUT" | sed 's|^[^ ].*/examples/|examples/|' | diff "$expected" - >&2; then
    echo "unexpected share report for $file" >&2
    exit 1
  fi
}

# `aic check --report-ownership` prints what the file next to the example has.
expect_ownership_report() {
  in_parallel check_ownership_report "$@"
}

check_ownership_report() {
  local file="$1"
  local expected="${file%.aic}.report.txt"
  if ! "${AIC[@]}" check --report-ownership "$file" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "expected check success but failed: $file" >&2
    cat "$EXAMPLE_OUT" "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  if ! tr -d '\r' <"$EXAMPLE_OUT" | diff "$expected" - >&2; then
    echo "unexpected ownership report for $file" >&2
    exit 1
  fi
}

# `aic diff --ownership` for the reports of `<name>_v1.aic` and `<name>_v2.aic` prints
# `<name>.txt`.
expect_ownership_diff() {
  in_parallel check_ownership_diff "$@"
}

check_ownership_diff() {
  local name="$1"
  local version
  for version in v1 v2; do
    if ! "${AIC[@]}" check --report-ownership=full --json "${name}_$version.aic" >"$EXAMPLE_OUT.$version" 2>"$EXAMPLE_ERR"; then
      echo "expected check success but failed: ${name}_$version.aic" >&2
      cat "$EXAMPLE_OUT.$version" "$EXAMPLE_ERR" >&2 || true
      exit 1
    fi
  done
  if ! "${AIC[@]}" diff --ownership --before "$EXAMPLE_OUT.v1" --after "$EXAMPLE_OUT.v2" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "expected two reports that fit: $name" >&2
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  if ! tr -d '\r' <"$EXAMPLE_OUT" | diff "$name.txt" - >&2; then
    echo "unexpected comparison of the reports for $name" >&2
    exit 1
  fi
}

# `aic diff --behavior` for `<name>_v1.aic` and `<name>_v2.aic` prints `<name>.txt`. With
# `--fail-on-difference` it fails.
#
# The line about `z3` is left out, because not each computer has it. So the example has no
# function that `z3` proves.
expect_behavior_diff() {
  in_parallel check_behavior_diff "$@"
}

check_behavior_diff() {
  local name="$1"
  local code=0
  "${AIC[@]}" diff --behavior "${name}_v1.aic" "${name}_v2.aic" --fail-on-difference >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR" || code=$?
  if [[ "$code" != 1 ]]; then
    echo "expected exit code 1, got $code: aic diff --behavior $name" >&2
    cat "$EXAMPLE_OUT" "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  if ! tr -d '\r' <"$EXAMPLE_OUT" | grep -v '^solver: ' | diff "$name.txt" - >&2; then
    echo "unexpected comparison of the results for $name" >&2
    exit 1
  fi
}

# `check_costs_of_patch.py` refuses the patch `later_read.json` of a project, and with
# `repair.json` after it, it prints `costs.txt`.
expect_costs_of_patches() {
  in_parallel check_costs_of_patches "$@"
}

check_costs_of_patches() {
  local project="$1"
  local script="examples/agent/check_costs_of_patch.py"
  local slower="$project/patches/later_read.json"
  local code=0
  python3 "$script" "${AIC[0]}" "$project" "$slower" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR" || code=$?
  if [[ $code -ne 1 ]] || ! grep -q "is worse" "$EXAMPLE_OUT"; then
    echo "expected a patch that costs more: $slower" >&2
    cat "$EXAMPLE_OUT" "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  if ! python3 "$script" "${AIC[0]}" "$project" "$slower" "$project/patches/repair.json" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "expected the costs before the patches: $project" >&2
    cat "$EXAMPLE_OUT" "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  if ! tr -d '\r' <"$EXAMPLE_OUT" | diff "$project/costs.txt" - >&2; then
    echo "unexpected costs of the patches for $project" >&2
    exit 1
  fi
}

# Runs `aic <command> [path]` inside a directory of an example project, so its
# entry path is relative to that directory. No path means the default entry.
expect_output_in_dir() {
  in_parallel check_output_in_dir "$@"
}

check_output_in_dir() {
  local dir="$1"
  local expected="$2"
  shift 2
  local out
  if ! out="$(cd "$dir" && "${AIC[@]}" "$@" 2>"$EXAMPLE_ERR")"; then
    echo "expected success but failed in $dir: aic $*" >&2
    printf '%s\n' "$out" >&2
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  if [[ "$out" != "$expected" ]]; then
    echo "unexpected output in $dir: aic $*" >&2
    printf 'expected: %s\nactual: %s\n' "$expected" "$out" >&2
    exit 1
  fi
}

# Every relative way to name the entry file finds the project root (#521).
expect_relative_entry_paths() {
  local command="$1"
  local expected="$2"
  local project="examples/core/relative_entry_paths"
  expect_output_in_dir "$project" "$expected" "$command"
  expect_output_in_dir "$project" "$expected" "$command" src/main.aic
  expect_output_in_dir "$project" "$expected" "$command" ./src/main.aic
  expect_output_in_dir "$project" "$expected" "$command" .
  expect_output_in_dir "$project/src" "$expected" "$command" main.aic
  expect_output_in_dir "$project/lib" "$expected" "$command" ../src/main.aic
}

expect_run_exit_code() {
  in_parallel check_run_exit_code "$@"
}

check_run_exit_code() {
  local file="$1"
  local expected="$2"
  local binary="$TMPDIR/$(basename "$file" .aic).exit_check"
  "${AIC[@]}" build "$file" -o "$binary" >"$EXAMPLE_OUT"
  set +e
  "$binary" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"
  local got=$?
  set -e
  if [[ "$got" != "$expected" ]]; then
    echo "unexpected exit code for $file: expected '$expected' got '$got'" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
}

# The exit code of the program, also when it says that something is wrong.
expect_program_exit_code() {
  local expected="$1"
  local got=0
  shift
  "${AIC[@]}" run --propagate-exit-code "$@" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR" || got=$?
  if [[ "$got" != "$expected" ]] || grep -q "is from \`aic\`" "$EXAMPLE_ERR"; then
    echo "unexpected exit code for $*: expected '$expected' got '$got'" >&2
    cat "$EXAMPLE_OUT" "$EXAMPLE_ERR" >&2
    exit 1
  fi
}

expect_build_artifact() {
  in_parallel check_build_artifact "$@"
}

check_build_artifact() {
  local file="$1"
  local artifact="$2"
  local out="$3"
  "${AIC[@]}" build "$file" --artifact "$artifact" -o "$out" >/dev/null
  if [[ ! -f "$out" ]]; then
    echo "expected artifact missing: $out" >&2
    exit 1
  fi
}

# A program with `--debug-info` that panics. Its trace has the lines in `want`.
expect_trace() {
  in_parallel check_trace "$@"
}

check_trace() {
  local file="$1"
  local want="$2"
  local program out code=0
  program="$ARTIFACT_DIR/trace_$(basename "$(dirname "$(dirname "$file")")")"
  "${AIC[@]}" build "$file" --debug-info -o "$program" >/dev/null
  # The program panics, so it ends with 1.
  AIC_BACKTRACE=1 "$program" >/dev/null 2>"$EXAMPLE_ERR" || code=$?
  out="$(sed -n 's/^ *at //p' "$EXAMPLE_ERR" | tr '\n' ' ')"
  if (( code != 1 )); then
    echo "$file ended with $code and not with 1" >&2
    exit 1
  fi
  if [[ "$out" != "$want " ]]; then
    echo "unexpected trace of $file: $out" >&2
    exit 1
  fi
}

# A C program `<path>.c` that calls the library `<path>.aic`.
expect_c_program() {
  in_parallel check_c_program "$@"
}

check_c_program() {
  local path="$1"
  local want="$2"
  local name out
  name="$(basename "$path")"
  "${AIC[@]}" build "$path.aic" --artifact lib -o "$ARTIFACT_DIR/lib$name.a" >/dev/null
  clang "$path.c" "$ARTIFACT_DIR/lib$name.a" -pthread -lm -o "$ARTIFACT_DIR/$name"
  out="$("$ARTIFACT_DIR/$name" | tr '\n' ' ')"
  if [[ "$out" != "$want " ]]; then
    echo "unexpected output of $path.c: $out" >&2
    exit 1
  fi
}

expect_file_exists() {
  local path="$1"
  if [[ ! -f "$path" ]]; then
    echo "expected file missing: $path" >&2
    exit 1
  fi
}

wasm_target_unavailable() {
  local err_file="$1"
  local stderr_lower
  stderr_lower="$(tr '[:upper:]' '[:lower:]' <"$err_file")"
  if [[ "$stderr_lower" == *"failed to locate a working clang toolchain"* ]] || [[ "$stderr_lower" == *"set aic_clang to a valid clang binary"* ]] || [[ "$stderr_lower" == *"clang toolchain"* ]]; then
    return 0
  fi
  if [[ "$stderr_lower" != *"wasm32-unknown-unknown"* ]]; then
    return 1
  fi
  if [[ "$stderr_lower" == *"no available targets"* ]] || [[ "$stderr_lower" == *"unknown target"* ]] || [[ "$stderr_lower" == *"unable to create target"* ]] || [[ "$stderr_lower" == *"is not a valid target"* ]] || [[ "$stderr_lower" == *"unsupported option"* ]]; then
    return 0
  fi
  return 1
}

expect_wasm_magic() {
  local path="$1"
  python3 - "$path" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
b = p.read_bytes()
if len(b) < 4 or b[:4] != b"\x00asm":
    raise SystemExit(f"missing wasm magic bytes: {p}")
PY
}

expect_wasm_contains() {
  local path="$1"
  local symbol="$2"
  python3 - "$path" "$symbol" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
needle = sys.argv[2].encode("utf-8")
if needle not in p.read_bytes():
    raise SystemExit(f"expected symbol '{sys.argv[2]}' in {p}")
PY
}

validate_wasm_manifest() {
  local manifest="$1"
  local expected_output="$2"
  python3 - "$manifest" "$expected_output" <<'PY'
import json, pathlib, sys
manifest = pathlib.Path(sys.argv[1])
data = json.loads(manifest.read_text())
if data.get("target") != "wasm32":
    raise SystemExit(f"manifest target mismatch: {data.get('target')!r}")
if data.get("artifact_kind") != "exe":
    raise SystemExit(f"manifest artifact kind mismatch: {data.get('artifact_kind')!r}")
# The paths start at the folder of the manifest.
actual = (manifest.parent / data.get("output_path", "")).resolve()
expected = pathlib.Path(sys.argv[2]).resolve()
if actual != expected:
    raise SystemExit(f"manifest output path mismatch: {actual!s} != {expected!s}")
PY
}

run_wasm_with_node() {
  local wasm="$1"
  local harness="$ARTIFACT_DIR/wasm-node-runner.js"
  cat >"$harness" <<'JS'
const fs = require("fs");

async function main() {
  const bytes = fs.readFileSync(process.argv[2]);
  let printed = 0;
  const env = new Proxy(
    {
      aic_rt_print_str: () => { printed += 1; },
      aic_rt_print_int: () => { printed += 1; },
      aic_rt_env_set_args: () => {},
    },
    {
      get(target, prop) {
        if (!(prop in target)) {
          target[prop] = () => 0;
        }
        return target[prop];
      },
    },
  );
  const { instance } = await WebAssembly.instantiate(bytes, { env });
  const fn = instance.exports.aic_main || instance.exports.main;
  if (typeof fn !== "function") {
    throw new Error("missing exported entry function (aic_main/main)");
  }
  const result = fn();
  if (result !== 0 && result !== 0n) {
    throw new Error(`unexpected wasm return value: ${result}`);
  }
  if (printed === 0) {
    throw new Error("expected print import to be invoked");
  }
}

main().catch((err) => {
  console.error(err && err.stack ? err.stack : String(err));
  process.exit(1);
});
JS
  node "$harness" "$wasm" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"
}

run_pure_wasm_with_wasmtime() {
  local source="$ARTIFACT_DIR/wasm_pure_probe.aic"
  local wasm="$ARTIFACT_DIR/wasm_pure_probe.wasm"
  cat >"$source" <<'AIC'
fn main() -> Int {
    0
}
AIC
  if ! "${AIC[@]}" build "$source" --target wasm32 -o "$wasm" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    return 1
  fi
  wasmtime --invoke aic_main "$wasm" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"
}

validate_wasm_example() {
  local file="examples/interop/wasm_hello_world.aic"
  local wasm="$ARTIFACT_DIR/wasm_hello_world.wasm"
  local manifest="$ARTIFACT_DIR/wasm_hello_world.build.json"
  if ! "${AIC[@]}" build "$file" --target wasm32 -o "$wasm" --manifest "$manifest" >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    if wasm_target_unavailable "$EXAMPLE_ERR"; then
      echo "note: skipping wasm example validation (toolchain lacks wasm32 prerequisites)" >&2
      return 0
    fi
    echo "wasm example build failed: $file" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi

  expect_file_exists "$wasm"
  expect_file_exists "$manifest"
  expect_wasm_magic "$wasm"
  expect_wasm_contains "$wasm" "aic_rt_print_str"
  validate_wasm_manifest "$manifest" "$wasm"

  if command -v node >/dev/null 2>&1; then
    if run_wasm_with_node "$wasm"; then
      return 0
    fi
    echo "node wasm runtime validation failed for $file" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi

  if command -v wasmtime >/dev/null 2>&1; then
    if run_pure_wasm_with_wasmtime; then
      return 0
    fi
    echo "wasmtime wasm runtime validation failed" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi

  echo "note: wasm runtime engine unavailable; validated artifact bytes and imports only" >&2
}


expect_verify_intrinsics_pass() {
  in_parallel check_verify_intrinsics_pass "$@"
}

check_verify_intrinsics_pass() {
  local target="$1"
  if ! "${AIC[@]}" verify-intrinsics "$target" --json >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "expected verify-intrinsics success but failed: $target" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  python3 -m json.tool "$EXAMPLE_OUT" >/dev/null
  if ! grep -q '"ok": true' "$EXAMPLE_OUT"; then
    echo "verify-intrinsics success report missing ok=true: $target" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    exit 1
  fi
}

expect_verify_intrinsics_fail() {
  in_parallel check_verify_intrinsics_fail "$@"
}

check_verify_intrinsics_fail() {
  local target="$1"
  local marker="$2"
  if "${AIC[@]}" verify-intrinsics "$target" --json >"$EXAMPLE_OUT" 2>"$EXAMPLE_ERR"; then
    echo "expected verify-intrinsics failure but passed: $target" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
  python3 -m json.tool "$EXAMPLE_OUT" >/dev/null
  if ! grep -q "$marker" "$EXAMPLE_OUT"; then
    echo "verify-intrinsics failure marker not found for $target: $marker" >&2
    cat "$EXAMPLE_OUT" >&2 || true
    cat "$EXAMPLE_ERR" >&2 || true
    exit 1
  fi
}

build_compiler
case "$MODE" in
  check)
    # Every example file passes `aic check` or is listed, with its codes, in
    # scripts/ci/example-check-failures.txt.
    # It also checks the projects in `check_pass`, and compares both lists here
    # with its own.
    python3 scripts/ci/examples-check-all.py "${AIC[0]}" --jobs "$MAX_JOBS" \
      --pass "${check_pass[@]}" --fail "${check_fail[@]}"
    expect_relative_entry_paths check "check: ok"
    expect_share_report "examples/core/ownership_shares.aic"
    expect_share_report "examples/core/hidden_copies.aic"
    expect_ownership_report "examples/core/ownership_report.aic"
    expect_ownership_diff "examples/e7/ownership_diff"
    expect_behavior_diff "examples/e7/behavior_diff"
    expect_review "examples/e7/review"
    expect_review "examples/e7/bug_fix" --bug-fix
    for f in "${fmt_check_pass[@]}"; do
      in_parallel check_format "$f"
    done
    for f in "${fmt_roundtrip[@]}"; do
      expect_fmt_roundtrip "$f"
    done
    expect_verify_intrinsics_pass "std"
    expect_verify_intrinsics_pass "examples/verify/intrinsics/valid_bindings.aic"
    expect_verify_intrinsics_fail "examples/verify/intrinsics/invalid_bindings.aic" "signature_mismatch"
    expect_verify_intrinsics_fail "examples/verify/intrinsics/invalid_bindings.aic" "missing_lowering"
    in_parallel validate_wasm_example
    in_parallel check_git_dependency "check: ok" check --offline .
    finish_jobs
    ;;
  run)
    # The first build starts with an empty cache, as on a new computer.
    export AIC_BUILD_CACHE="$ARTIFACT_DIR/build-cache"
    in_parallel check_git_dependency "Hello, Ada!" run --offline .
    expect_run_value "examples/option_match.aic" "42"
    expect_run_value "examples/contracts_abs_ok.aic" "7"
    expect_run_value "examples/e4/verified_abs.aic" "7"
    expect_run_value "examples/e5/hello_int.aic" "42"
    expect_run_value "examples/e5/enum_match.aic" "42"
    expect_run_value "examples/e5/generic_pair.aic" "42"
    expect_run_value "examples/e5/string_len.aic" "5"
    expect_run_value "examples/e6/std_smoke.aic" "1"
    expect_run_value "examples/e1/syntax_showcase.aic" "42"
    expect_run_value "examples/e2/explicit_imports.aic" "42"
    expect_run_value "examples/e2/multi_file_app/src/main.aic" "42"
    expect_run_value "examples/io/fs_backup.aic" "42"
    expect_run_value "examples/io/fs_all_ops.aic" "42"
    expect_run_value "examples/io/fs_async_tasks.aic" "42"
    expect_run_value "examples/io/error_context_chain.aic" "42"
    expect_run_value "examples/io/stream_copy.aic" "42"
    expect_run_value "examples/io/error_handling.aic" "42"
    expect_run_value "examples/io/cli_file_pipeline.aic" "42"
    expect_run_exit_code "examples/io/process_pipeline.aic" "42"
    expect_run_value "examples/io/run_program.aic" "name: converting photo.png; echo INJECTED (status 0)"
    expect_run_exit_code "examples/core/pattern_extended_match.aic" "34"
    expect_run_value "examples/io/async_net_event_loop.aic" "42"
    expect_run_value "examples/io/async_net_worker_pool.aic" "42"
    expect_run_value "examples/io/async_await_submit_bridge.aic" "42"
    expect_run_value "examples/io/async_nested_futures.aic" "42"
    expect_run_value "examples/io/file_processor.aic" "42"
    expect_run_value "examples/io/log_tee.aic" "42"
    expect_run_value "examples/io/env_config.aic" "42"
    expect_run_value "examples/io/subprocess_pipeline.aic" "42"
    expect_run_value "examples/io/tcp_echo.aic" "42"
    expect_run_value "examples/io/http_exchange.aic" "served 2"
    expect_run_value "examples/io/tcp_echo_client.aic" "42"
    expect_run_value "examples/io/tcp_socket_tuning.aic" "42"
    expect_run_value "examples/io/prod_t1_intrinsics_runtime_smoke.aic" "42"
    expect_run_value "examples/io/tls_connect.aic" "42"
    expect_run_value "examples/io/tls_async_submit_wait.aic" "42"
    expect_run_value "examples/io/tls_metadata_pinning_scaffold.aic" "42"
    expect_run_value "examples/io/async_runtime_pressure_gating.aic" "42"
expect_run_value "examples/crypto/secure_token.aic" "secure token ok"
expect_program_exit_code 0 "examples/io/exit_codes.aic" -- key "a key"
expect_program_exit_code 1 "examples/io/exit_codes.aic" -- key "a lock"
expect_program_exit_code 2 "examples/io/exit_codes.aic" --release
optimized_out="$("${AIC[@]}" run "examples/core/opt_levels_demo.aic" -O1 | tr -d '\r' | tail -n 1)"
if [[ "$optimized_out" != "42" ]]; then
  echo "unexpected output for examples/core/opt_levels_demo.aic with -O1: got '$optimized_out'" >&2
  exit 1
fi
    expect_run_value "examples/io/worker_pool.aic" "42"
    expect_run_value "examples/io/many_senders_and_receivers.aic" "4000 sent, 4000 received, sum 7998000"
    expect_run_value "examples/io/maps_in_threads.aic" "2042000"
    expect_run_value "examples/io/maps_between_threads.aic" "500 500 1000 500"
    expect_run_value "examples/io/shared_values.aic" "130 52188 400"
    expect_run_value "examples/io/channels_close_themselves.aic" "200 1 6000"
    expect_run_value "examples/io/sockets_close_themselves.aic" "hello ada, hello bob, 18, closed"
    expect_run_value "examples/io/shared_listener.aic" "1"
    expect_run_value "examples/io/shared_connection.aic" "3"
    expect_run_value "examples/io/tasks_end_by_themselves.aic" "12750 20 3"
    expect_run_value "examples/io/async_ops_end_themselves.aic" "4004 0 7"
    expect_run_value "examples/io/channel_slot_reuse.aic" "42"
    expect_run_value "examples/io/mutex_rwlock_shared_state.aic" "42"
    expect_run_value "examples/io/arc_mutex_shared_ownership.aic" "42"
    expect_run_value "examples/io/atomic_counter_vs_mutex.aic" "42"
    expect_run_value "examples/io/thread_local_isolation.aic" "42"
    expect_run_value "examples/io/raii_file_cleanup.aic" "42"
    expect_run_value "examples/io/file_flush.aic" "42"
    expect_run_value "examples/io/drop_trait_cleanup.aic" "42"
    expect_run_value "examples/io/generic_channel_types.aic" "42"
    expect_run_value "examples/io/structured_concurrency.aic" "42"
    expect_run_value "examples/io/select_multi_channel.aic" "42"
    expect_run_value "examples/data/buffer_untyped_literals.aic" "42"
    expect_run_value "examples/data/broken_text.aic" "42"
    expect_run_value "examples/data/log_parse_regex.aic" "42"
    expect_run_value "examples/data/join_module_qualification.aic" "42"
    expect_run_value "examples/data/map_headers.aic" "42"
    expect_run_value "examples/data/deque_workloads.aic" "42"
    expect_run_value "examples/data/float_ops.aic" "42"
    expect_run_value "examples/data/float_text.aic" "42"
    expect_run_value "examples/data/float_digits.aic" "42"
    expect_run_value "examples/data/math_functions.aic" "42"
    expect_run_value "examples/data/math_ops.aic" "42"
    expect_run_value "examples/data/config_json.aic" "42"
    expect_run_value "examples/data/serde_models.aic" "42"
    expect_run_value "examples/data/serde_negative_cases.aic" "42"
    expect_run_value "examples/data/json_checked_decoding.aic" "42"
    expect_run_value "examples/data/json_derive.aic" "42"
    expect_run_value "examples/data/json_field_names.aic" "42"
    expect_run_value "examples/data/string_ops.aic" "42"
    expect_run_value "examples/data/string_unicode_case_trim.aic" "42"
    expect_run_value "examples/data/template_literals.aic" "42"
    expect_run_value "examples/data/address_parts.aic" "42"
    expect_run_value "examples/data/audit_timestamps.aic" "42"
    expect_run_value "examples/data/ingest_transform_emit.aic" "42"
    expect_run_value "examples/data/data_stack_negative_cases.aic" "42"
    expect_run_value "examples/data/wave5_numeric_end_to_end.aic" "42"
    expect_run_value "examples/data/wave5_migration_buffer_u32.aic" "42"
    expect_run_value "examples/e6/deps_checksum.aic" "42"
    expect_run_value "examples/e6/pkg_app" "42"
    expect_run_value "examples/e7/cli_smoke.aic" "42"
    expect_run_value "examples/e7/suggest_contracts_demo.aic" "42"
    expect_run_value "examples/e7/scaffold_examples" "42"
    expect_run_value "examples/e7/agent_commands" "42"
    expect_run_value "examples/e7/patch_protocol" "42"
    expect_run_value "examples/e7/spec_first" "60"
    expect_run_value "examples/vscode/snippets_showcase.aic" "42"
    expect_run_value "examples/vscode/inlay_hints_demo.aic" "42"
    expect_run_value "examples/vscode/semantic_highlighting_showcase.aic" "42"
    expect_run_value "examples/vscode/status_bar_demo.aic" "42"
    expect_run_value "examples/vscode/symbol_outline.aic" "42"
    expect_run_value "examples/vscode/marketplace_packaging_demo.aic" "42"
    expect_run_value "examples/vscode/folding_selection_showcase.aic" "42"
    expect_run_value "examples/vscode/auto_import_workspace" "42"
    expect_relative_entry_paths run "42"
    expect_run_value "examples/vscode/call_hierarchy_showcase.aic" "42"
    expect_run_value "examples/vscode/extension_test_suite_demo.aic" "42"
    expect_run_value "examples/vscode/doc_hover_completion_showcase.aic" "42"
    expect_run_value "examples/vscode/debugger_launch_demo.aic" "42"
    expect_run_value "examples/agent/incremental_demo/app" "42"
    expect_run_value "examples/e8/conformance_pack/codegen/enum_codegen.aic" "42"
    expect_run_value "examples/e8/roundtrip_random_seed.aic" "42"
    expect_run_value "examples/e8/matrix_program.aic" "42"
    expect_run_value "examples/e8/large_project_bench/bench03_effects_contracts.aic" "42"
    expect_run_value "examples/e9/sandbox_smoke.aic" "42"
    expect_run_value "examples/ops/observability_demo/main.aic" "42"
    expect_run_value "examples/core/async_ping.aic" "42"
    expect_run_value "examples/core/line_layout.aic" "4199"
    expect_run_value "examples/core/async_trait_methods.aic" "42"
    expect_run_value "examples/core/trait_sort.aic" "42"
    expect_run_value "examples/core/trait_methods.aic" "42"
    expect_run_value "examples/core/trait_default_methods.aic" "end of lease 2"
    expect_run_value "examples/core/supertraits.aic" "42"
    expect_run_value "examples/core/generic_impls.aic" "42"
    expect_run_value "examples/core/error_conversion.aic" "42"
    expect_run_value "examples/core/associated_constants.aic" "42"
    expect_run_value "examples/core/constant_patterns.aic" "42"
    expect_run_value "examples/core/associated_types.aic" "42"
    expect_run_value "examples/core/associated_type_owners.aic" "42"
    expect_run_value "examples/core/generic_iterators.aic" "42"
    expect_run_value "examples/core/trait_method_types.aic" "42"
    expect_run_value "examples/core/for_in_loop.aic" "35"
    expect_run_value "examples/core/formatter_comments.aic" "42"
    expect_run_value "examples/core/borrow_checker_completeness.aic" "2"
    expect_run_value "examples/core/result_propagation.aic" "42"
    expect_run_value "examples/core/mut_vec.aic" "2"
    expect_run_value "examples/core/vec_capacity.aic" "42"
    expect_run_value "examples/core/core_language_tour.aic" "42"
    expect_run_value "examples/core/traits_and_dispatch_tour.aic" "42"
    expect_run_value "examples/core/integer_division_semantics.aic" "-1"
    expect_run_value "examples/core/early_return_and_diverging.aic" "8"
    expect_run_value "examples/core/closure_capture_by_value.aic" "100"
    expect_run_value "examples/core/std_name_shadowing.aic" "738"
    expect_run_value "examples/core/generic_argument_inference.aic" "42"
    expect_run_value "examples/core/check_build_parity.aic" "42"
    expect_run_value "examples/core/method_values.aic" "42"
    expect_run_value "examples/core/place_assignment.aic" "42"
    expect_run_value "examples/core/block_expressions.aic" "42"
    expect_run_value "examples/core/match_arm_block_constructors.aic" "42"
    expect_run_value "examples/core/repeated_contract_clauses.aic" "7"
    expect_run_value "examples/core/unit_variants.aic" "42"
    expect_run_value "examples/core/pattern_lets.aic" "42"
    expect_run_value "examples/core/option_combinators.aic" "42"
    expect_run_value "examples/core/variant_fields.aic" "42"
    expect_run_value "examples/core/indexing.aic" "42"
    expect_run_value "examples/core/numeric_conversions.aic" "42"
    expect_run_value "examples/core/checked_arithmetic.aic" "42"
    expect_run_value "examples/core/loop_labels.aic" "42"
    expect_run_value "examples/core/ranges_and_patterns.aic" "42"
    expect_run_value "examples/core/number_literals.aic" "42"
    expect_run_value "examples/core/closure_inference.aic" "42"
    expect_run_value "examples/core/closure_pattern_bindings.aic" "42"
    expect_run_exit_code "examples/core/fstring_without_imports.aic" "42"
    expect_build_artifact "examples/core/fstring_without_imports.aic" "obj" "$ARTIFACT_DIR/fstring_without_imports.o"
    expect_run_value "examples/core/integer_width_type_arguments.aic" "42"
    expect_run_value "examples/core/unit_values.aic" "42"
    expect_run_value "examples/core/type_argument_arity.aic" "42"
    expect_run_value "examples/core/try_error_types.aic" "42"
    expect_run_value "examples/core/let_typed_by_later_use.aic" "42"
    expect_run_value "examples/core/names_and_result_types.aic" "42"
    expect_run_value "examples/core/literal_text_and_width.aic" "42"
    expect_run_value "examples/core/bound_trait_methods.aic" "42"
    expect_run_value "examples/core/bounded_type_parameters.aic" "42"
    expect_run_value "examples/core/integer_literal_limits.aic" "18446744073709551615 -9223372036854775808"
    expect_run_value "examples/core/shared_import_tails" "42"
    expect_run_value "examples/core/private_items" "42"
    expect_run_value "examples/core/user_effects" "42"
    expect_run_value "examples/core/effect_polymorphism.aic" "42"
    expect_run_value "examples/core/equal_type_names" "cup: 750 cents, 901 grams, large: false"
    expect_run_value "examples/core/costs_of_calls" "42"
    expect_run_value "examples/core/equal_method_names" "new order cup"
    expect_run_value "examples/core/char_and_byte_ranges.aic" "42"
    expect_run_value "examples/core/discard_bindings.aic" "close 1"
    expect_run_value "examples/core/constant_memory.aic" "200000"
    expect_run_value "examples/core/handle_ownership.aic" "42"
    expect_run_value "examples/core/drop_effects.aic" "42"
    expect_run_value "examples/core/small_fields.aic" "42"
    expect_run_value "examples/core/capability_clause.aic" "42"
    expect_run_value "examples/io/scoped_directory.aic" "42"
    expect_run_value "examples/io/tls_certificate_text.aic" "42"
    expect_run_value "examples/io/exact_reads.aic" "the connection ended"
    expect_run_value "examples/io/tls_server.aic" "the silent client is out"
    expect_run_value "examples/io/terminal_prompt.aic" "0"
    expect_run_value "examples/core/drop_single_owner.aic" "42"
    expect_run_value "examples/core/drop_on_panic.aic" "42"
    expect_run_value "examples/core/catch_panic.aic" "42"
    expect_run_value "examples/core/shift_amounts.aic" "42"
    expect_run_value "examples/core/memory_counts.aic" "42"
    expect_run_value "examples/core/catch_many_panics.aic" "10000"
    expect_run_value "examples/core/empty_place_after_panic.aic" "total 10"
    expect_run_value "examples/core/core_traits.aic" "42"
    expect_run_value "examples/core/derive.aic" "42"
    expect_run_value "examples/core/ownership_shares.aic" "3"
    expect_run_value "examples/core/ownership_report.aic" "tea: 4, milk: 6, total: 10"
    expect_run_value "examples/e7/ownership_diff_v1.aic" "tea: 3 sold, 7 letters"
    expect_run_value "examples/e7/ownership_diff_v2.aic" "tea: 3 sold, 7 letters"
    expect_run_value "examples/e7/behavior_diff_v1.aic" "7"
    expect_run_value "examples/e7/behavior_diff_v2.aic" "7"
    expect_run_value "examples/e7/review/base/src/main.aic" "150"
    expect_run_value "examples/e7/review/candidate/src/main.aic" "150"
    expect_run_value "examples/e7/ownership_patch/src/main.aic" "3 sold"
    expect_run_value "examples/core/hidden_copies.aic" "17"
    expect_run_value "examples/core/no_share.aic" "42"
    expect_run_value "examples/core/no_alloc.aic" "42"
    expect_run_value "examples/core/cost_promises.aic" "42"
    expect_run_value "examples/core/heads_indexes_and_pub_fields.aic" "42"
    expect_run_value "examples/core/box_list.aic" "10"
    expect_run_value "examples/core/box_tree.aic" "4"
    expect_run_value "examples/core/box_map_in_place.aic" "7 keys, then 8"
    expect_run_value "examples/core/box_expression_ast.aic" "42"
    expect_run_value "examples/core/references.aic" "46"
    expect_run_value "examples/core/contracts_with_references.aic" "42"
    expect_run_value "examples/core/change_behind_reference.aic" "42"
    expect_run_value "examples/core/changed_parameter.aic" "42"
    expect_run_value "examples/core/changed_maps.aic" "42"
    expect_run_value "examples/core/update_element.aic" "42"
    expect_run_value "examples/core/growing_text.aic" "4"
    expect_run_value "examples/core/element_references.aic" "42"
    expect_run_value "examples/core/explicit_type_arguments.aic" "42"
    expect_run_value "examples/core/tuple_structs.aic" "42"
    expect_run_value "examples/core/string_ergonomics.aic" "42"
    expect_run_value "examples/core/fstring_expressions.aic" 'C:\a\b 2 one'
    expect_run_value "examples/core/enum_without_variants.aic" "port 8080"
    expect_run_value "examples/core/match_exhaustiveness.aic" "213"
    expect_run_value "examples/core/vec_value_semantics.aic" "1"
    expect_run_value "examples/core/effects_capabilities_patterns_tour.aic" "42"
    expect_run_value "examples/core/opt_levels_demo.aic" "42"
    expect_run_value "examples/core/tail_call_optimization.aic" "42"
    expect_run_value "examples/core/map_string_workload.aic" "42"
    expect_run_value "examples/core/loop_control.aic" "42"
    expect_run_value "examples/core/borrow_move_join_reinit.aic" "42"
    expect_run_value "examples/core/borrow_call_move_reinit.aic" "42"
    expect_run_value "examples/core/closure_fn_values.aic" "23"
    expect_run_value "examples/core/leak_check_closure_capture.aic" "42"
    expect_run_value "examples/core/borrowed_parameters.aic" "42"
    expect_run_value "examples/core/borrowing_loops.aic" "42"
    expect_run_value "examples/core/match_guard_assigns.aic" "42"
    expect_run_value "examples/core/await_in_expressions.aic" "42"
    expect_run_value "examples/core/short_circuit.aic" "42"
    expect_run_value "examples/core/take_from_vec.aic" "42"
    expect_run_value "examples/core/try_reserve.aic" "42"
    expect_run_value "examples/core/names_keep_their_value.aic" "42"
    expect_run_value "examples/core/iterator_trait_pipeline.aic" "42"
    expect_run_value "examples/core/struct_defaults.aic" "9094"
    expect_run_value "examples/core/extern_effects.aic" "42"
    expect_run_value "examples/verify/extern_contracts.aic" "6"
    expect_run_value "examples/core/total_functions.aic" "42"
    expect_run_value "examples/core/unreachable_arms.aic" "42"
    expect_run_value "examples/core/visibility_modifiers_demo" "42"
    expect_run_value "examples/core/pub_crate_boundary/app" "42"
    expect_run_value "examples/core/tuple_types.aic" "42"
    expect_run_value "examples/core/named_function_arguments.aic" "42"
    expect_run_value "examples/core/struct_methods.aic" "42"
    expect_run_value "examples/core/enum_methods_option_result.aic" "42"
    expect_run_value "examples/core/cross_compile_targets.aic" "42"
    expect_run_value "examples/core/pattern_or.aic" "42"
    expect_run_value "examples/core/closure_context_inference.aic" "42"
    expect_run_value "examples/core/pattern_guard_check.aic" "42"
    expect_run_value "examples/core/std_type_with_import.aic" "2"
    expect_run_value "examples/core/const_evaluation.aic" "66706"
    expect_run_value "examples/core/generic_names_with_underscores.aic" "42"
    expect_run_value "examples/core/written_type_arguments.aic" "42"
    expect_run_value "examples/core/branch_integer_types.aic" "first over 192 1000"
    expect_run_value "examples/core/number_literal_types.aic" "retry after 400 ms"
    expect_run_value "examples/core/unused_result.aic" "6 numbers, 2 lines"
    expect_run_value "examples/data/map_u64_values.aic" "42"
    expect_run_value "examples/data/generic_map_keys.aic" "42"
    expect_run_value "examples/data/map_bytes_and_u64_keys_values.aic" "42"
    if command -v clang >/dev/null 2>&1; then
      clang -O0 -c "examples/io/ffi_string_view_demo/native/ffi_string_view.c" -o "examples/io/ffi_string_view_demo/native/ffi_string_view.o"
      expect_run_value "examples/io/ffi_string_view_demo" "8"
    fi
    if command -v clang >/dev/null 2>&1; then
      clang -O0 -c "examples/io/ffi_string_view_return_demo/native/ffi_string_return.c" -o "examples/io/ffi_string_view_return_demo/native/ffi_string_return.o"
      expect_run_value "examples/io/ffi_string_view_return_demo" "8"
    fi
    expect_run_value "examples/verify/range_proofs.aic" "5"
    expect_run_value "examples/verify/show_checks.aic" "2"
    expect_run_value "examples/verify/known_lengths.aic" "2"
    expect_run_value "examples/verify/known_limits.aic" "33"
    expect_run_value "examples/verify/qv_contract_proof_fixed.aic" "7"
    expect_run_value "examples/verify/method_contracts.aic" "44"
    expect_run_value "examples/verify/generated_tests" "6"
    expect_run_value "examples/verify/trait_contracts.aic" "14"
    expect_run_value "examples/verify/newtypes.aic" "[1,3]"
    expect_run_value "examples/verify/refinement_types.aic" "a value breaks its condition"
    expect_run_value "examples/verify/refinement_facts.aic" "43"
    if [[ "${#wave1_numeric_run_smoke[@]}" -gt 0 ]]; then
      for f in "${wave1_numeric_run_smoke[@]}"; do
        expect_run_success "$f"
      done
    fi
    if [[ "${#wave2a_size_run_smoke[@]}" -gt 0 ]]; then
      for f in "${wave2a_size_run_smoke[@]}"; do
        expect_run_success "$f"
      done
    fi
    if [[ "${#wave2b_float_run_smoke[@]}" -gt 0 ]]; then
      for f in "${wave2b_float_run_smoke[@]}"; do
        expect_run_success "$f"
      done
    fi
    if [[ "$INCLUDE_PROTOCOL_EXAMPLES" == "1" ]]; then
      expect_run_value "examples/crypto/pg_scram_auth.aic" "42"
      expect_run_value "examples/io/postgres_tls_scram_reference.aic" "42"
    fi
    # The commands from here on change example folders, or read what another
    # one wrote, so they run one after another.
    finish_jobs
    "${AIC[@]}" lock "examples/e6/pkg_app" >/dev/null
    "${AIC[@]}" check "examples/e6/pkg_app" --offline >/dev/null
    if "${AIC[@]}" check "examples/e7/diag_errors.aic" --sarif >"$ARTIFACT_DIR/diag_errors.sarif"; then
      echo "expected sarif check failure but passed: examples/e7/diag_errors.aic" >&2
      exit 1
    fi
    python3 -m json.tool "$ARTIFACT_DIR/diag_errors.sarif" >/dev/null
    "${AIC[@]}" explain "E2001" >/dev/null
    if "${AIC[@]}" explain "E9999" >"$EXAMPLE_OUT"; then
      echo "expected explain unknown-code failure but passed" >&2
      exit 1
    fi
    "${AIC[@]}" contract --json >"$EXAMPLE_OUT"
    python3 -m json.tool "$EXAMPLE_OUT" >/dev/null
    "${AIC[@]}" context --project "examples/e7/context_query" --for function process_user --depth 2 --limit 3 --json >"$ARTIFACT_DIR/context_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/context_report.json" >/dev/null
    grep -q '"phase": "context"' "$ARTIFACT_DIR/context_report.json"
    # All callers of a function, one on each page.
    python3 examples/agent/all_callers.py "${AIC[0]}" "examples/e7/context_query" process_user 2 1 >"$ARTIFACT_DIR/all_callers.txt"
    diff - "$ARTIFACT_DIR/all_callers.txt" <<'EOF'
1 demo.context.app.orchestrate
1 demo.context.tests.test_process_user_ok
2 demo.context.app.main
EOF
    # A patch that makes a program slower and keeps its result, and then its repair.
    expect_costs_of_patches "examples/e7/ownership_patch"
    "${AIC[@]}" query --project "examples/e7/symbol_query" --kind function --name 'validate*' --module demo.search --effects io --has-contract --generic-over T --limit 10 --json >"$ARTIFACT_DIR/query_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/query_report.json" >/dev/null
    "${AIC[@]}" symbols --project "examples/e7/symbol_query" --json >"$ARTIFACT_DIR/symbols_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/symbols_report.json" >/dev/null
    "${AIC[@]}" suggest-contracts "examples/e7/suggest_contracts_demo.aic" --json >"$ARTIFACT_DIR/suggested_contracts.json"
    python3 - "$ARTIFACT_DIR/suggested_contracts.json" <<'PY'
import json
import sys

with open(sys.argv[1], encoding="utf-8") as report:
    suggestions = json.load(report)["suggestions"]
clauses = {
    entry["function"]: [clause["expr"] for clause in entry["suggested_requires"]]
    for entry in suggestions
}
found = {name: exprs for name, exprs in clauses.items() if exprs}
expected = {"bounded_index": ["idx < limit", "idx >= 0"], "guard": ["depth <= 200"]}
if found != expected:
    sys.exit(f"unexpected `requires` suggestions: {found}")
PY
    "${AIC[@]}" test "examples/e7/harness" --json >"$ARTIFACT_DIR/harness_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/harness_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/harness_report.json"
    "${AIC[@]}" test "examples/verify/generated_tests" --json >"$ARTIFACT_DIR/generated_tests_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/generated_tests_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/generated_tests_report.json"
    grep -q '"total": 25' "$ARTIFACT_DIR/generated_tests_report.json"
    "${AIC[@]}" test "examples/e7/scaffold_examples" --json >"$ARTIFACT_DIR/scaffold_examples_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/scaffold_examples_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/scaffold_examples_report.json"
    grep -q '"total": 1' "$ARTIFACT_DIR/scaffold_examples_report.json"
    patch_project="$ARTIFACT_DIR/patch_protocol_project"
    cp -R "examples/e7/patch_protocol" "$patch_project"
    "${AIC[@]}" patch --preview "$patch_project/patches/valid_patch.json" --project "$patch_project" --json >"$ARTIFACT_DIR/patch_preview.json"
    python3 -m json.tool "$ARTIFACT_DIR/patch_preview.json" >/dev/null
    grep -q '"ok": true' "$ARTIFACT_DIR/patch_preview.json"
    "${AIC[@]}" patch --apply "$patch_project/patches/valid_patch.json" --project "$patch_project" --json >"$ARTIFACT_DIR/patch_apply.json"
    python3 -m json.tool "$ARTIFACT_DIR/patch_apply.json" >/dev/null
    grep -q '"ok": true' "$ARTIFACT_DIR/patch_apply.json"
    "${AIC[@]}" check "$patch_project" >/dev/null
    # An edit after the preview stops the apply, and a new preview allows it.
    receipt_project="$ARTIFACT_DIR/patch_protocol_receipt_project"
    cp -R "examples/e7/patch_protocol" "$receipt_project"
    preview_with_receipt() {
      "${AIC[@]}" patch --preview "$receipt_project/patches/new_file_patch.json" --project "$receipt_project" --protocol 1.1 --json >"$ARTIFACT_DIR/patch_receipt.json"
      python3 - "$ARTIFACT_DIR/patch_receipt.json" "$receipt_project/patches/new_file_patch.json" "$ARTIFACT_DIR/patch_guarded.json" <<'PY'
import json
import sys

preview, patch, guarded = sys.argv[1:]
document = json.load(open(patch, encoding="utf-8"))
document["receipt"] = json.load(open(preview, encoding="utf-8"))["receipt"]
json.dump(document, open(guarded, "w", encoding="utf-8"))
PY
    }
    preview_with_receipt
    printf '\n// A newer line.\n' >>"$receipt_project/src/main.aic"
    cp -R "$receipt_project" "$receipt_project.newer"
    if "${AIC[@]}" patch --apply "$ARTIFACT_DIR/patch_guarded.json" --project "$receipt_project" --protocol 1.1 --json >"$ARTIFACT_DIR/patch_stale.json"; then
      echo "expected an old preview to stop the apply" >&2
      exit 1
    fi
    grep -q '"reason": "files_changed"' "$ARTIFACT_DIR/patch_stale.json"
    diff -r "$receipt_project.newer" "$receipt_project"
    preview_with_receipt
    "${AIC[@]}" patch --apply "$ARTIFACT_DIR/patch_guarded.json" --project "$receipt_project" --protocol 1.1 --json >/dev/null
    grep -q 'A newer line' "$receipt_project/src/main.aic"
    test "$("${AIC[@]}" run "$receipt_project")" = "$(printf '100\n-7\n2')"
    # A `pub fn` in a new file, its import, and the arm that calls it.
    new_file_project="$ARTIFACT_DIR/patch_protocol_new_file_project"
    cp -R "examples/e7/patch_protocol" "$new_file_project"
    if "${AIC[@]}" patch --apply "$new_file_project/patches/failing_new_file_patch.json" --project "$new_file_project" --json >"$ARTIFACT_DIR/patch_failing_new_file.json"; then
      echo "expected failing new file patch to fail but passed" >&2
      exit 1
    fi
    grep -q '"operation_index": 1' "$ARTIFACT_DIR/patch_failing_new_file.json"
    diff -r "examples/e7/patch_protocol" "$new_file_project"
    "${AIC[@]}" patch --apply "$new_file_project/patches/new_file_patch.json" --project "$new_file_project" --json >"$ARTIFACT_DIR/patch_new_file.json"
    "${AIC[@]}" check "$new_file_project" >/dev/null
    test "$("${AIC[@]}" run "$new_file_project")" = "$(printf '100\n-7\n2')"
    invalid_patch_project="$ARTIFACT_DIR/patch_protocol_invalid_project"
    cp -R "examples/e7/patch_protocol" "$invalid_patch_project"
    if "${AIC[@]}" patch --apply "$invalid_patch_project/patches/invalid_semantic_patch.json" --project "$invalid_patch_project" --json >"$ARTIFACT_DIR/patch_invalid.json"; then
      echo "expected invalid semantic patch failure but passed" >&2
      exit 1
    fi
    python3 -m json.tool "$ARTIFACT_DIR/patch_invalid.json" >/dev/null
    grep -q '"kind": "validate_semantics"' "$ARTIFACT_DIR/patch_invalid.json"
    overlap_patch_project="$ARTIFACT_DIR/patch_protocol_overlap_project"
    cp -R "examples/e7/patch_protocol" "$overlap_patch_project"
    if "${AIC[@]}" patch --preview "$overlap_patch_project/patches/overlap_patch.json" --project "$overlap_patch_project" --json >"$ARTIFACT_DIR/patch_overlap.json"; then
      echo "expected overlap patch preview failure but passed" >&2
      exit 1
    fi
    python3 -m json.tool "$ARTIFACT_DIR/patch_overlap.json" >/dev/null
    grep -q '"kind": "overlap"' "$ARTIFACT_DIR/patch_overlap.json"
    # The tests for a spec call the function of the project.
    spec_project="$ARTIFACT_DIR/spec_first_project"
    cp -R "examples/e7/spec_first" "$spec_project"
    "${AIC[@]}" synthesize --from spec price_after --project "$spec_project" --emit-dir . --json >"$ARTIFACT_DIR/synthesize_report.json"
    grep -q '"form": "imports-project"' "$ARTIFACT_DIR/synthesize_report.json"
    "${AIC[@]}" test "$spec_project" --json >"$ARTIFACT_DIR/spec_first_test_report.json"
    grep -q '"passed": 2' "$ARTIFACT_DIR/spec_first_test_report.json"

    "${AIC[@]}" test "examples/e7/test_framework" --json >"$ARTIFACT_DIR/test_framework_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/test_framework_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/test_framework_report.json"
    grep -q '"total": 2' "$ARTIFACT_DIR/test_framework_report.json"
    "${AIC[@]}" test "examples/e7/test_framework" --filter "addition" --json >"$ARTIFACT_DIR/test_framework_filtered_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/test_framework_filtered_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/test_framework_filtered_report.json"
    grep -q '"total": 1' "$ARTIFACT_DIR/test_framework_filtered_report.json"
    "${AIC[@]}" test "examples/e7/property_framework" --seed 123 --json >"$ARTIFACT_DIR/property_framework_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/property_framework_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/property_framework_report.json"
    grep -q '"total": 2' "$ARTIFACT_DIR/property_framework_report.json"
    "${AIC[@]}" test "examples/e7/property_framework" --filter "reverse" --seed 123 --json >"$ARTIFACT_DIR/property_framework_filtered_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/property_framework_filtered_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/property_framework_filtered_report.json"
    grep -q '"total": 1' "$ARTIFACT_DIR/property_framework_filtered_report.json"
    "${AIC[@]}" test "examples/test" --filter "mock_reader_and_writer" --seed 123 --json >"$ARTIFACT_DIR/mock_reader_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/mock_reader_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/mock_reader_report.json"
    grep -q '"total": 1' "$ARTIFACT_DIR/mock_reader_report.json"
    "${AIC[@]}" test "examples/test" --filter "rand_and_time_determinism" --seed 123 --json >"$ARTIFACT_DIR/mock_rand_time_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/mock_rand_time_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/mock_rand_time_report.json"
    grep -q '"total": 1' "$ARTIFACT_DIR/mock_rand_time_report.json"
    "${AIC[@]}" test "examples/test" --filter "std_testing" --json >"$ARTIFACT_DIR/std_testing_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/std_testing_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/std_testing_report.json"
    grep -q '"total": 2' "$ARTIFACT_DIR/std_testing_report.json"
    "${AIC[@]}" test "examples/test" --filter "derived_generators" --seed 123 --json >"$ARTIFACT_DIR/derived_generators_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/derived_generators_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/derived_generators_report.json"
    grep -q '"total": 3' "$ARTIFACT_DIR/derived_generators_report.json"
    "${AIC[@]}" test "examples/test" --filter "edge_values" --seed 123 --json >"$ARTIFACT_DIR/edge_values_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/edge_values_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/edge_values_report.json"
    grep -q '"total": 4' "$ARTIFACT_DIR/edge_values_report.json"
    "${AIC[@]}" test "examples/test" --filter "condition_values" --seed 123 --json >"$ARTIFACT_DIR/condition_values_report.json"
    python3 -m json.tool "$ARTIFACT_DIR/condition_values_report.json" >/dev/null
    grep -q '"failed": 0' "$ARTIFACT_DIR/condition_values_report.json"
    grep -q '"total": 3' "$ARTIFACT_DIR/condition_values_report.json"
    "${AIC[@]}" test "examples/test" --filter "one_process_for_each_test" --jobs 2 --json >"$ARTIFACT_DIR/one_process_report.json"
    grep -q '"failed": 0' "$ARTIFACT_DIR/one_process_report.json"
    grep -q '"total": 5' "$ARTIFACT_DIR/one_process_report.json"
    "${AIC[@]}" test "examples/test" --filter "program_with_tests" --json >"$ARTIFACT_DIR/program_with_tests_report.json"
    grep -q '"failed": 0' "$ARTIFACT_DIR/program_with_tests_report.json"
    grep -q '"total": 3' "$ARTIFACT_DIR/program_with_tests_report.json"
    "${AIC[@]}" test "examples/test" --filter "edge_values" --release --json >"$ARTIFACT_DIR/optimized_tests_report.json"
    grep -q '"failed": 0' "$ARTIFACT_DIR/optimized_tests_report.json"
    grep -q '"opt_level": "O2"' "$ARTIFACT_DIR/optimized_tests_report.json"
    "${AIC[@]}" test "examples/verify/says_nothing.aic" --json >"$ARTIFACT_DIR/says_nothing_report.json"
    grep -q '"passed": 3' "$ARTIFACT_DIR/says_nothing_report.json"
    test "$(grep -c '"code": "E40\(18\|19\|20\)"' "$ARTIFACT_DIR/says_nothing_report.json")" -eq 4
    "${AIC[@]}" test "examples/test/allocation_limit.aic" --json >"$ARTIFACT_DIR/allocation_limit_report.json"
    grep -q '"passed": 3' "$ARTIFACT_DIR/allocation_limit_report.json"
    if "${AIC[@]}" test "examples/test/allocation_limit_exceeded.aic" --json >"$ARTIFACT_DIR/allocation_limit_exceeded_report.json"; then
      echo "expected allocation_limit_exceeded example to fail but passed" >&2
      exit 1
    fi
    grep -q 'E1388.*requested 224 bytes of memory, and its limit is 80' "$ARTIFACT_DIR/allocation_limit_exceeded_report.json"
    if "${AIC[@]}" test "examples/test" --filter "endless_loop" --timeout 2 --json >"$ARTIFACT_DIR/endless_loop_report.json"; then
      echo "expected endless_loop example to fail but passed" >&2
      exit 1
    fi
    grep -q 'the test did not end within 2s and was stopped' "$ARTIFACT_DIR/endless_loop_report.json"
    if "${AIC[@]}" test "examples/test" --filter "replay_failure" --seed 777 --json >"$ARTIFACT_DIR/replay_failure_report.json"; then
      echo "expected replay_failure example to fail but passed" >&2
      exit 1
    fi
    python3 -m json.tool "$ARTIFACT_DIR/replay_failure_report.json" >/dev/null
    grep -q '"replay"' "$ARTIFACT_DIR/replay_failure_report.json"
    REPLAY_ID="$(python3 -c 'import json,sys; data=json.load(open(sys.argv[1])); print(data.get("replay",{}).get("replay_id",""))' "$ARTIFACT_DIR/replay_failure_report.json")"
    if [[ -z "$REPLAY_ID" ]]; then
      echo "missing replay id in replay_failure report" >&2
      exit 1
    fi
    if "${AIC[@]}" test "examples/test" --filter "replay_failure" --replay "$REPLAY_ID" --json >"$ARTIFACT_DIR/replay_failure_replay_report.json"; then
      echo "expected replay run to reproduce failure but it passed" >&2
      exit 1
    fi
    python3 -m json.tool "$ARTIFACT_DIR/replay_failure_replay_report.json" >/dev/null
    if "${AIC[@]}" test "examples/test" --filter "isolation_violation" --json >"$ARTIFACT_DIR/mock_isolation_report.json"; then
      echo "expected mock isolation violation example to fail but passed" >&2
      exit 1
    fi
    python3 -m json.tool "$ARTIFACT_DIR/mock_isolation_report.json" >/dev/null
    grep -q 'sandbox_policy_violation' "$ARTIFACT_DIR/mock_isolation_report.json"
    python3 - "$ARTIFACT_DIR/mock_isolation_report.json" <<'PY'
import json
import sys

with open(sys.argv[1], "r", encoding="utf-8") as handle:
    report = json.load(handle)

details = "\n".join(case.get("details", "") for case in report.get("cases", []))
if '"domain":"net"' not in details:
    raise SystemExit("missing net sandbox domain marker")
if '"domain":"proc"' not in details:
    raise SystemExit("missing proc sandbox domain marker")
PY
    DOC_DIR="$ARTIFACT_DIR/doc_sample"
    "${AIC[@]}" doc "examples/e6/doc_sample.aic" -o "$DOC_DIR" >/dev/null
    expect_file_exists "$DOC_DIR/index.md"
    expect_file_exists "$DOC_DIR/api.json"
    MIGRATION_DIR="$ARTIFACT_DIR/migration_v1_to_v2"
    cp -R "examples/ops/migration_v1_to_v2" "$MIGRATION_DIR"
    "${AIC[@]}" migrate "$MIGRATION_DIR" --dry-run --json >"$ARTIFACT_DIR/migration_dry_run.json"
    python3 -m json.tool "$ARTIFACT_DIR/migration_dry_run.json" >/dev/null
    "${AIC[@]}" migrate "$MIGRATION_DIR" --report "$ARTIFACT_DIR/migration_report.json" >/dev/null
    python3 -m json.tool "$ARTIFACT_DIR/migration_report.json" >/dev/null
    "${AIC[@]}" check "$MIGRATION_DIR/src/main.aic" >/dev/null
    expect_build_artifact "examples/e5/object_link_main.aic" "obj" "$ARTIFACT_DIR/object_link_main.o"
    expect_build_artifact "examples/e5/object_link_main.aic" "lib" "$ARTIFACT_DIR/libobject_link_main.a"
    expect_c_program "examples/e5/library_from_c" "price 42 total 126"
    expect_trace "examples/ops/stack_trace/src/main.aic" \
      "src/shop/stock.aic:16:5 src/main.aic:11:17 src/main.aic:21:17"
    validate_wasm_example
    for entry in "${run_fail[@]}"; do
      file="${entry%%:*}"
      marker="${entry#*:}"
      expect_run_fail "$file" "$marker"
    done
    finish_jobs
    ;;
  *)
    echo "usage: $0 [check|run]" >&2
    exit 2
    ;;
esac
