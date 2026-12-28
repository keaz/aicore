use super::debug_info::{attachment, DebugInfo};
use super::generator_functions::exported_names;
use super::generator_memory::GlueKind;
use super::generator_place::Receiver;
use super::*;

/// The parameter of the function that drops the frame of a future.
const ASYNC_FRAME: &str = "%frame_raw";

/// The function has to free its frame from here on, also after a panic.
fn own_async_frame() -> String {
    unwind::own_call(
        ASYNC_FRAME,
        "aic_rt_heap_free",
        &format!("i8* {ASYNC_FRAME}"),
    )
}

impl<'a> Generator<'a> {
    pub(super) fn new(
        program: &'a ir::Program,
        resolution: Option<&'a crate::resolver::Resolution>,
        file: &'a str,
        options: CodegenOptions,
    ) -> Self {
        let mut type_map = BTreeMap::new();
        for ty in &program.types {
            type_map.insert(ty.id, ty.repr.clone());
        }
        let (type_aliases, const_defs) = collect_internal_aliases_and_consts(program, &type_map);
        let (
            struct_templates,
            struct_templates_by_module,
            enum_templates,
            enum_templates_by_module,
            variant_ctors,
        ) = collect_type_templates(program, &type_map, resolution);
        let drop_methods = DropMethods::collect(program, &type_map);
        let recursive_call_targets = collect_recursive_call_targets(program);
        let (mutable_receiver_fns, mutable_receiver_symbols) =
            super::generator_place::collect_mutable_receiver_fns(program);
        let function_modules_by_symbol = resolution
            .map(|resolution| {
                resolution
                    .module_function_infos
                    .iter()
                    .map(|((module, _), info)| (info.symbol, module.clone()))
                    .chain(modules_of_contracts(program, resolution))
                    .collect::<BTreeMap<_, _>>()
            })
            .unwrap_or_default();
        let callers = Callers::of(program, &function_modules_by_symbol);
        // `file` can be the folder of a package.
        let entry_file = resolution.and_then(|resolution| {
            let module = resolution.entry_module.as_deref().unwrap_or("<root>");
            resolution.module_files.get(module).map(String::as_str)
        });
        let entry_file = entry_file.unwrap_or(file);
        let debug = options.debug_info.then(|| {
            let files = resolution.map(|resolution| resolution.module_files.clone());
            DebugInfo::new(
                entry_file,
                files.unwrap_or_default(),
                options.debug_variables,
            )
        });
        Self {
            program,
            resolution,
            file,
            source_files: SourceFiles::new(entry_file),
            callers,
            debug,
            instances: BTreeMap::new(),
            closures: BTreeMap::new(),
            functions: options.functions,
            exported_names: exported_names(program, resolution, &function_modules_by_symbol),
            diagnostics: Vec::new(),
            out: Vec::new(),
            globals: Vec::new(),
            string_counter: 0,
            temp_counter: 0,
            label_counter: 0,
            fn_sigs: BTreeMap::new(),
            fn_sigs_by_symbol: BTreeMap::new(),
            fn_llvm_names: BTreeMap::new(),
            fn_symbols: BTreeMap::new(),
            functions_by_symbol: BTreeMap::new(),
            functions_with_contract: BTreeSet::new(),
            extern_decls: BTreeSet::new(),
            type_map,
            type_aliases,
            const_defs,
            const_values: BTreeMap::new(),
            const_failures: BTreeSet::new(),
            struct_templates,
            struct_templates_by_module,
            enum_templates,
            enum_templates_by_module,
            variant_ctors,
            drop_methods,
            recursive_core_types: BTreeMap::new(),
            recursive_json_types: BTreeMap::new(),
            uses_dyn: program.types.iter().any(|ty| ty.repr.contains("dyn ")),
            generic_fn_instances: BTreeMap::new(),
            specializations: BTreeMap::new(),
            #[cfg(test)]
            specialization_hits: 0,
            call_type_args: Vec::new(),
            call_measures: Vec::new(),
            proved_calls: ProvedCalls::default(),
            shared_fn_names: BTreeSet::new(),
            active_type_bindings: None,
            closure_counter: 0,
            async_counter: 0,
            deferred_fn_defs: Vec::new(),
            mutable_receiver_fns,
            mutable_receiver_symbols,
            llvm_intrinsic_decls: BTreeSet::new(),
            async_ready_helpers: BTreeMap::new(),
            fn_value_adapters: BTreeMap::new(),
            function_modules_by_symbol,
            recursive_call_targets,
            dyn_traits: BTreeMap::new(),
            dyn_vtable_globals: BTreeMap::new(),
            generated_dyn_wrappers: BTreeSet::new(),
            call_sig_overrides: Vec::new(),
            type_module_stack: Vec::new(),
            known_types: HashMap::new(),
            builtin_call_arg_types: BTreeMap::new(),
            generic_fn_numeric_params: BTreeMap::new(),
            memory_glue_fns: BTreeMap::new(),
            core_fns: BTreeMap::new(),
            core_text_fns: BTreeMap::new(),
            vec_contents: BTreeMap::new(),
            null_checked_fns: BTreeSet::new(),
            memory_ops_globals: BTreeMap::new(),
            element_writes: BTreeMap::new(),
            element_pushes: BTreeMap::new(),
            marked_accesses: BTreeSet::new(),
            assigning_exprs: BTreeMap::new(),
            last_uses: crate::last_use::LastUses::of_program(program),
        }
    }

    pub(super) fn finish(mut self) -> String {
        super::enum_layout::share_payloads(&mut self.out);
        super::generator_arguments::store_arguments_by_field(&mut self.out);
        super::generator_tail_call::return_tail_calls_through_memory(&mut self.out);
        self.add_trace_files();
        if let Some(debug) = &mut self.debug {
            debug.attach(&mut self.out);
        }
        let mut text = String::new();
        text.push_str("; AICore LLVM IR (deterministic)\n");
        if self.debug.is_some() {
            let source_file = escape_llvm_string(self.file);
            text.push_str(&format!("source_filename = \"{}\"\n", source_file));
        }
        text.push_str(&super::type_names::definitions());
        for decl in &self.llvm_intrinsic_decls {
            text.push_str(decl);
            text.push('\n');
        }
        if (self.debug.as_ref()).is_some_and(|debug| debug.has_variables) {
            text.push_str(super::debug_info::DECLARATIONS);
        }
        text.push_str("declare void @aic_rt_print_int(i64)\n");
        text.push_str("declare void @aic_rt_print_float(double)\n");
        text.push_str("declare void @aic_rt_print_str(i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_read_line(i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_read_int(i64*)\n");
        text.push_str("declare i64 @aic_rt_read_char(i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_prompt(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_eprint_str(i8*, i64, i64)\n");
        text.push_str("declare void @aic_rt_eprint_int(i64)\n");
        text.push_str("declare void @aic_rt_println_str(i8*, i64, i64)\n");
        text.push_str("declare void @aic_rt_test_report(i8*, i64, i64)\n");
        text.push_str("declare void @aic_rt_println_int(i64)\n");
        text.push_str("declare void @aic_rt_print_bool(i64)\n");
        text.push_str("declare void @aic_rt_println_bool(i64)\n");
        text.push_str("declare i64 @aic_rt_io_is_terminal(i64)\n");
        text.push_str("declare i64 @aic_rt_io_write_standard(i64, i8*, i64)\n");
        text.push_str("declare i64 @aic_rt_io_copy_chunk(i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_io_read_chunk(i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_flush_stdout()\n");
        text.push_str("declare void @aic_rt_flush_stderr()\n");
        text.push_str("declare i64 @aic_rt_mock_io_set_stdin(i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_mock_io_take_stdout(i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_mock_io_take_stderr(i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_string_contains(i8*, i64, i64, i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_string_starts_with(i8*, i64, i64, i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_string_ends_with(i8*, i64, i64, i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_string_index_of(i8*, i64, i64, i8*, i64, i64, i64*)\n");
        text.push_str(
            "declare i64 @aic_rt_string_last_index_of(i8*, i64, i64, i8*, i64, i64, i64*)\n",
        );
        text.push_str(
            "declare void @aic_rt_string_substring(i8*, i64, i64, i64, i64, i8**, i64*)\n",
        );
        text.push_str(
            "declare void @aic_rt_string_byte_substring(i8*, i64, i64, i64, i64, i8**, i64*)\n",
        );
        text.push_str("declare i64 @aic_rt_string_char_at(i8*, i64, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_string_compare(i8*, i64, i64, i8*, i64, i64)\n");
        text.push_str(
            "declare void @aic_rt_string_concat(i8*, i64, i64, i8*, i64, i64, i8**, i64*)\n",
        );
        text.push_str("declare void @aic_rt_string_i128_to_string(i128, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_string_from_char(i32, i8**, i64*)\n");
        text.push_str(
            "declare void @aic_rt_string_split(i8*, i64, i64, i8*, i64, i64, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_string_next_part(i8*, i64, i8*, i64, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_string_split_first(i8*, i64, i64, i8*, i64, i64, i8**, i64*)\n",
        );
        text.push_str("declare void @aic_rt_string_trim(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_string_trim_start(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_string_trim_end(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_string_to_upper(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_string_to_lower(i8*, i64, i64, i8**, i64*)\n");
        text.push_str(
            "declare void @aic_rt_string_replace(i8*, i64, i64, i8*, i64, i64, i8*, i64, i64, i8**, i64*)\n",
        );
        text.push_str("declare void @aic_rt_string_repeat(i8*, i64, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_string_parse_int(i8*, i64, i64, i64*, i8**, i64*)\n");
        text.push_str(
            "declare i64 @aic_rt_string_parse_float(i8*, i64, i64, double*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_numeric_bigint_parse(i8*, i64, i64, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_numeric_bigint_add(i8*, i64, i64, i8*, i64, i64, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_numeric_bigint_sub(i8*, i64, i64, i8*, i64, i64, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_numeric_bigint_mul(i8*, i64, i64, i8*, i64, i64, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_numeric_bigint_div(i8*, i64, i64, i8*, i64, i64, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_numeric_biguint_parse(i8*, i64, i64, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_numeric_biguint_add(i8*, i64, i64, i8*, i64, i64, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_numeric_biguint_sub(i8*, i64, i64, i8*, i64, i64, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_numeric_biguint_mul(i8*, i64, i64, i8*, i64, i64, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_numeric_biguint_div(i8*, i64, i64, i8*, i64, i64, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_numeric_decimal_parse(i8*, i64, i64, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_numeric_decimal_add(i8*, i64, i64, i8*, i64, i64, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_numeric_decimal_sub(i8*, i64, i64, i8*, i64, i64, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_numeric_decimal_mul(i8*, i64, i64, i8*, i64, i64, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_numeric_decimal_div(i8*, i64, i64, i8*, i64, i64, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str("declare void @aic_rt_string_int_to_string(i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_string_float_to_string(double, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_string_float_to_fixed(double, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_string_float_to_precision(double, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_string_float_to_exponent(double, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_string_bool_to_string(i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_string_is_valid_utf8(i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_string_is_ascii(i8*, i64, i64)\n");
        text.push_str(
            "declare void @aic_rt_string_bytes_to_string_lossy(i8*, i64, i64, i8**, i64*)\n",
        );
        text.push_str(
            "declare void @aic_rt_string_join(i8*, i64, i64, i8*, i64, i64, i8**, i64*)\n",
        );
        text.push_str(
            "declare void @aic_rt_string_format(i8*, i64, i64, i8*, i64, i64, i8**, i64*)\n",
        );
        text.push_str("declare i64 @aic_rt_char_is_digit(i32)\n");
        text.push_str("declare i64 @aic_rt_char_is_alpha(i32)\n");
        text.push_str("declare i64 @aic_rt_char_is_whitespace(i32)\n");
        text.push_str("declare i64 @aic_rt_char_to_int(i32)\n");
        text.push_str("declare i64 @aic_rt_char_int_to_char(i64, i32*)\n");
        text.push_str("declare i32 @aic_rt_char_next(i8*, i64, i64*)\n");
        text.push_str("declare void @aic_rt_char_chars(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_char_from_chars(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_math_abs(i64)\n");
        text.push_str("declare double @aic_rt_math_abs_float(double)\n");
        text.push_str("declare double @aic_rt_math_pow(double, double)\n");
        text.push_str("declare double @aic_rt_math_sqrt(double)\n");
        text.push_str("declare i64 @aic_rt_math_floor(double)\n");
        text.push_str("declare i64 @aic_rt_math_ceil(double)\n");
        text.push_str("declare i64 @aic_rt_math_round(double)\n");
        text.push_str("declare double @aic_rt_math_log(double)\n");
        text.push_str("declare double @aic_rt_math_sin(double)\n");
        text.push_str("declare double @aic_rt_math_cos(double)\n");
        text.push_str("declare double @aic_rt_math_tan(double)\n");
        text.push_str("declare double @aic_rt_math_asin(double)\n");
        text.push_str("declare double @aic_rt_math_acos(double)\n");
        text.push_str("declare double @aic_rt_math_atan(double)\n");
        text.push_str("declare double @aic_rt_math_sinh(double)\n");
        text.push_str("declare double @aic_rt_math_cosh(double)\n");
        text.push_str("declare double @aic_rt_math_tanh(double)\n");
        text.push_str("declare double @aic_rt_math_asinh(double)\n");
        text.push_str("declare double @aic_rt_math_acosh(double)\n");
        text.push_str("declare double @aic_rt_math_atanh(double)\n");
        text.push_str("declare double @aic_rt_math_expm1(double)\n");
        text.push_str("declare double @aic_rt_math_log1p(double)\n");
        text.push_str("declare double @aic_rt_math_exp(double)\n");
        text.push_str("declare double @aic_rt_math_log10(double)\n");
        text.push_str("declare double @aic_rt_math_log2(double)\n");
        text.push_str("declare double @aic_rt_math_cbrt(double)\n");
        text.push_str("declare double @aic_rt_math_trunc(double)\n");
        text.push_str("declare double @aic_rt_math_floor_float(double)\n");
        text.push_str("declare double @aic_rt_math_ceil_float(double)\n");
        text.push_str("declare double @aic_rt_math_round_float(double)\n");
        text.push_str("declare double @aic_rt_math_atan2(double, double)\n");
        text.push_str("declare double @aic_rt_math_hypot(double, double)\n");
        text.push_str("declare double @aic_rt_math_rem(double, double)\n");
        text.push_str("declare i64 @aic_rt_vec_len(i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_vec_cap(i8*, i64, i64)\n");
        text.push_str("declare void @aic_rt_vec_new(i8**, i64*, i64*)\n");
        text.push_str("declare void @aic_rt_vec_with_capacity(i64, i64, i8**, i64*, i64*)\n");
        text.push_str("declare void @aic_rt_vec_of(i8*, i64, i64, i8**, i64*, i64*)\n");
        text.push_str("declare i64 @aic_rt_vec_get(i8*, i64, i64, i64, i64, i8*)\n");
        text.push_str("declare void @aic_rt_vec_push_counted(i8**, i64*, i64*, i64, i8*, i8*)\n");
        text.push_str("declare void @aic_rt_vec_pop(i8**, i64*, i64*, i64, i8*)\n");
        text.push_str("declare i64 @aic_rt_vec_set(i8**, i64*, i64*, i64, i64, i8*, i8*)\n");
        text.push_str("declare void @aic_rt_vec_insert(i8**, i64*, i64*, i64, i64, i8*, i8*)\n");
        text.push_str("declare void @aic_rt_vec_remove_at(i8**, i64*, i64*, i64, i64, i8*)\n");
        text.push_str("declare i64 @aic_rt_vec_take_at(i8**, i64*, i64*, i64, i64, i8*, i8*)\n");
        text.push_str(
            "declare i64 @aic_rt_vec_swap_remove(i8**, i64*, i64*, i64, i64, i8*, i8*)\n",
        );
        text.push_str("declare void @aic_rt_vec_reserve(i8**, i64*, i64*, i64, i64, i8*)\n");
        text.push_str("declare i64 @aic_rt_vec_try_reserve(i8**, i64*, i64*, i64, i64, i8*)\n");
        text.push_str("declare void @aic_rt_vec_shrink_to_fit(i8**, i64*, i64*, i64, i8*)\n");
        text.push_str("declare void @aic_rt_vec_reverse(i8**, i64*, i64*, i64, i8*)\n");
        text.push_str(
            "declare void @aic_rt_vec_slice(i8*, i64, i64, i64, i64, i64, i8**, i64*, i64*, i8*)\n",
        );
        text.push_str(
            "declare void @aic_rt_vec_append(i8**, i64*, i64*, i64, i8*, i64, i64, i8*)\n",
        );
        text.push_str("declare void @aic_rt_vec_clear(i8**, i64*, i64*, i64, i8*)\n");
        text.push_str("declare void @aic_rt_panic(i8*, i64, i64, i64, i64, i8*)\n\n");
        text.push_str("declare i64 @aic_rt_time_now_ms()\n");
        text.push_str("declare i64 @aic_rt_time_monotonic_ms()\n");
        text.push_str("declare i64 @aic_rt_conc_clock_ms()\n");
        text.push_str("declare void @aic_rt_time_sleep_ms(i64)\n\n");
        text.push_str(
            "declare i64 @aic_rt_time_parse_rfc3339(i8*, i64, i64, i64*, i64*, i64*, i64*, i64*, i64*, i64*, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_time_parse_iso8601(i8*, i64, i64, i64*, i64*, i64*, i64*, i64*, i64*, i64*, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_time_format_rfc3339(i64, i64, i64, i64, i64, i64, i64, i64, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_time_format_iso8601(i64, i64, i64, i64, i64, i64, i64, i64, i8**, i64*)\n\n",
        );
        text.push_str("declare i64 @aic_rt_signal_register(i64)\n");
        text.push_str("declare i64 @aic_rt_signal_wait(i64*)\n\n");
        text.push_str("declare void @aic_rt_rand_seed(i64)\n");
        text.push_str("declare i64 @aic_rt_rand_next()\n");
        text.push_str("declare i64 @aic_rt_rand_range(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_rand_secure_bytes(i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_rand_secure_int(i64*)\n");
        text.push_str("declare i64 @aic_rt_rand_secure_range(i64, i64, i64*)\n\n");
        text.push_str("declare i64 @aic_rt_conc_spawn_fn(i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_spawn_fn_named(i64, i64, i8*, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_fs_async_spawn(i64, i64, i8*, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_spawn_fn_stack(i64, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_join(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_join_value(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_join_poll(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_scope_new(i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_scope_spawn_fn(i64, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_scope_join_all(i64)\n");
        text.push_str("declare i64 @aic_rt_conc_scope_cancel(i64)\n");
        text.push_str("declare i64 @aic_rt_conc_scope_close(i64)\n");
        text.push_str("declare i64 @aic_rt_conc_join_timeout(i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_cancel(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_channel_int(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_close_channel(i64)\n");
        text.push_str("declare i64 @aic_rt_conc_mutex_int(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_mutex_lock(i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_mutex_unlock(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_conc_mutex_close(i64)\n");
        text.push_str("declare i64 @aic_rt_conc_rwlock_int(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_rwlock_read(i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_rwlock_write_lock(i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_rwlock_write_unlock(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_conc_rwlock_close(i64)\n");
        text.push_str("declare i64 @aic_rt_conc_payload_drop(i64, i64*)\n\n");
        text.push_str("declare i64 @aic_rt_conc_arc_new(i8*, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_arc_clone(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_arc_get(i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_arc_strong_count(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_arc_release(i64)\n\n");
        text.push_str("declare i64 @aic_rt_conc_atomic_int_new(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_atomic_int_load(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_atomic_int_store(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_conc_atomic_int_add(i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_atomic_int_sub(i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_atomic_int_cas(i64, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_atomic_bool_new(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_atomic_bool_load(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_atomic_bool_store(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_conc_atomic_bool_swap(i64, i64, i64*)\n\n");
        text.push_str("declare i64 @aic_rt_conc_tl_new(i64, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_tl_get(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_conc_tl_set(i64, i8*, i64)\n\n");
        text.push_str("declare i64 @aic_rt_fs_exists(i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_fs_read_text(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_fs_write_text(i8*, i64, i64, i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_fs_append_text(i8*, i64, i64, i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_fs_copy(i8*, i64, i64, i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_fs_move(i8*, i64, i64, i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_fs_delete(i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_fs_metadata(i8*, i64, i64, i64*, i64*, i64*)\n");
        text.push_str("declare i64 @aic_rt_fs_walk_dir(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_fs_temp_file(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_fs_temp_dir(i8*, i64, i64, i8**, i64*)\n\n");
        text.push_str("declare i64 @aic_rt_fs_read_bytes(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_fs_write_bytes(i8*, i64, i64, i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_fs_append_bytes(i8*, i64, i64, i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_fs_open_read(i8*, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_fs_open_write(i8*, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_fs_open_append(i8*, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_fs_file_read_line(i64, i8**, i64*, i64*)\n");
        text.push_str("declare i64 @aic_rt_fs_file_write_str(i64, i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_fs_file_flush(i64)\n");
        text.push_str("declare i64 @aic_rt_fs_file_close(i64)\n");
        text.push_str("declare i64 @aic_rt_fs_mkdir(i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_fs_mkdir_all(i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_fs_rmdir(i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_fs_list_dir(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_fs_create_symlink(i8*, i64, i64, i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_fs_read_symlink(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_fs_set_readonly(i8*, i64, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_fs_async_submit_allowed(i64*)\n");
        text.push_str("declare i64 @aic_rt_fs_async_shutdown(i64*)\n");
        text.push_str("declare i64 @aic_rt_fs_async_pressure(i64*, i64*, i64*, i64*)\n\n");
        text.push_str("declare void @aic_rt_env_set_args(i32, i8**)\n");
        text.push_str("declare void @aic_rt_env_args(i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_env_arg_count()\n");
        text.push_str("declare i64 @aic_rt_env_arg_at(i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_stack_ensure_min(i64)\n");
        text.push_str("declare void @aic_rt_exit(i64)\n");
        text.push_str("declare void @aic_rt_env_all_vars(i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_env_home_dir(i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_env_temp_dir(i8**, i64*)\n");
        text.push_str("declare void @aic_rt_env_os_name(i8**, i64*)\n");
        text.push_str("declare void @aic_rt_env_arch(i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_env_get(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_env_set(i8*, i64, i64, i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_env_remove(i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_env_cwd(i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_env_set_cwd(i8*, i64, i64)\n\n");
        text.push_str("@aic_rt_map_strings = external constant i8\n");
        text.push_str("declare i64 @aic_rt_map_new(i8*, i64*)\n");
        text.push_str("declare i64 @aic_rt_map_close(i64)\n");
        text.push_str("declare void @aic_rt_map_clear(i64)\n");
        text.push_str("declare void @aic_rt_map_expose(i64)\n");
        text.push_str("declare void @aic_rt_map_insert(i8*, i64, i64, i8*, i8*)\n");
        text.push_str("declare void @aic_rt_map_take(i8*, i64, i64, i8*, i8*, i8*, i8*, i8*)\n");
        text.push_str("declare void @aic_rt_map_put_back(i8*, i64, i64, i8*, i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_map_get(i8*, i64, i64, i8*, i8*)\n");
        text.push_str("declare i64 @aic_rt_map_peek(i8*, i64, i64, i8*, i8*)\n");
        text.push_str("declare i64 @aic_rt_map_contains(i8*, i64, i64, i8*)\n");
        text.push_str("declare void @aic_rt_map_remove(i8*, i64, i64, i8*, i8*)\n");
        text.push_str("declare i64 @aic_rt_map_size(i64, i64*)\n");
        text.push_str("declare void @aic_rt_map_items(i8*, i64, i64, i8**, i64*)\n\n");
        text.push_str("declare i64 @aic_rt_bytes_byte_at(i8*, i64, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_bytes_find_byte(i8*, i64, i64, i64, i64*)\n");
        text.push_str("declare void @aic_rt_bytes_from_byte_values(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_bytes_from_u8_values(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_new(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_new_growable(i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_from_bytes(i8*, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_to_bytes(i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_position(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_remaining(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_seek(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_reset(i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_close(i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_read_u8(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_read_i16_be(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_read_u16_be(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_read_i32_be(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_read_u32_be(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_read_i64_be(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_read_u64_be(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_read_i16_le(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_read_u16_le(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_read_i32_le(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_read_u32_le(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_read_i64_le(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_read_u64_le(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_read_bytes(i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_read_cstring(i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_read_length_prefixed(i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_buffer_write_u8(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_write_i16_be(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_write_u16_be(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_write_i32_be(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_write_u32_be(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_write_i64_be(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_write_u64_be(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_write_i16_le(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_write_u16_le(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_write_i32_le(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_write_u32_le(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_write_i64_le(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_write_u64_le(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_write_bytes(i64, i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_write_cstring(i64, i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_write_string_prefixed(i64, i8*, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_patch_u16_be(i64, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_patch_u32_be(i64, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_patch_u64_be(i64, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_patch_u16_le(i64, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_patch_u32_le(i64, i64, i64)\n");
        text.push_str("declare i64 @aic_rt_buffer_patch_u64_le(i64, i64, i64)\n\n");
        text.push_str("declare void @aic_rt_crypto_md5(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_crypto_sha256(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_crypto_sha256_raw(i8*, i64, i64, i8**, i64*)\n");
        text.push_str(
            "declare void @aic_rt_crypto_hmac_sha256(i8*, i64, i64, i8*, i64, i64, i8**, i64*)\n",
        );
        text.push_str(
            "declare void @aic_rt_crypto_hmac_sha256_raw(i8*, i64, i64, i8*, i64, i64, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_crypto_pbkdf2_sha256(i8*, i64, i64, i8*, i64, i64, i64, i64, i8**, i64*)\n",
        );
        text.push_str("declare void @aic_rt_crypto_hex_encode(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_crypto_hex_decode(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_crypto_base64_encode(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_crypto_base64_decode(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_crypto_random_bytes(i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_crypto_secure_eq(i8*, i64, i64, i8*, i64, i64)\n\n");
        text.push_str("declare void @aic_rt_path_join(i8*, i64, i64, i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_path_basename(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_path_dirname(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare void @aic_rt_path_extension(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_path_is_abs(i8*, i64, i64)\n\n");
        text.push_str("declare i64 @aic_rt_proc_spawn(i8*, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_proc_wait(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_proc_kill(i64)\n");
        text.push_str("declare i64 @aic_rt_proc_close(i64)\n");
        text.push_str(
            "declare i64 @aic_rt_proc_run(i8*, i64, i64, i64*, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_proc_pipe(i8*, i64, i64, i8*, i64, i64, i64*, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_proc_run_with(i8*, i64, i64, i8*, i64, i64, i8*, i64, i64, i8*, i64, i64, i64, i64*, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str("declare i64 @aic_rt_proc_is_running(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_proc_current_pid(i64*)\n");
        text.push_str(
            "declare i64 @aic_rt_proc_run_timeout(i8*, i64, i64, i64, i64*, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_proc_pipe_chain(i8*, i64, i64, i64*, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_proc_run_programs(i8*, i64, i64, i8*, i64, i64, i8*, i64, i64, i8*, i64, i64, i64, i64*, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_proc_spawn_program(i8*, i64, i64, i8*, i64, i64, i8*, i64, i64, i8*, i64, i64, i64, i64, i64*)\n\n",
        );
        text.push_str("declare i64 @aic_rt_net_tcp_listen(i8*, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_local_addr(i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_accept(i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_connect(i8*, i64, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_send(i64, i8*, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_send_timeout(i64, i8*, i64, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_recv(i64, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_recv_exact(i64, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_io_tcp_error(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_close(i64)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_set_nodelay(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_get_nodelay(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_set_keepalive(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_get_keepalive(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_set_keepalive_idle_secs(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_get_keepalive_idle_secs(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_set_keepalive_interval_secs(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_get_keepalive_interval_secs(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_set_keepalive_count(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_get_keepalive_count(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_peer_addr(i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_shutdown(i64)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_shutdown_read(i64)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_shutdown_write(i64)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_set_send_buffer_size(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_get_send_buffer_size(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_set_recv_buffer_size(i64, i64)\n");
        text.push_str("declare i64 @aic_rt_net_tcp_get_recv_buffer_size(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_udp_bind(i8*, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_udp_local_addr(i64, i8**, i64*)\n");
        text.push_str(
            "declare i64 @aic_rt_net_udp_send_to(i64, i8*, i64, i64, i8*, i64, i64, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_net_udp_recv_from(i64, i64, i64, i8**, i64*, i8**, i64*)\n",
        );
        text.push_str("declare i64 @aic_rt_net_udp_close(i64)\n");
        text.push_str("declare i64 @aic_rt_net_dns_lookup(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_dns_lookup_all(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_dns_reverse(i8*, i64, i64, i8**, i64*)\n\n");
        text.push_str("declare i64 @aic_rt_net_async_accept_submit(i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_async_send_submit(i64, i8*, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_async_recv_submit(i64, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_async_wait_int(i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_async_wait_string(i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_async_cancel(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_net_async_shutdown()\n\n");
        text.push_str("declare i64 @aic_rt_net_async_pressure(i64*, i64*, i64*, i64*)\n\n");
        text.push_str(
            "declare i64 @aic_rt_tls_connect(i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_tls_connect_timeout(i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i64, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_tls_connect_addr(i8*, i64, i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i64, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_tls_accept(i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i64, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_tls_accept_stream(i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i64, i64*)\n",
        );
        text.push_str("declare i64 @aic_rt_tls_send(i64, i8*, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_tls_send_timeout(i64, i8*, i64, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_tls_recv(i64, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_tls_recv_exact(i64, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_tls_async_send_submit(i64, i8*, i64, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_tls_async_recv_submit(i64, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_tls_async_wait_int(i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_tls_async_wait_string(i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_tls_async_cancel(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_tls_async_shutdown()\n");
        text.push_str("declare i64 @aic_rt_tls_async_pressure(i64*, i64*, i64*, i64*)\n");
        text.push_str("declare i64 @aic_rt_tls_close(i64)\n");
        text.push_str("declare i64 @aic_rt_tls_peer_subject(i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_tls_peer_cn(i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_tls_peer_issuer(i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_tls_peer_fingerprint_sha256(i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_tls_peer_san_entries(i64, i8**, i64*)\n\n");
        text.push_str("declare i64 @aic_rt_tls_version(i64, i64*)\n\n");
        text.push_str("declare i64 @aic_rt_async_poll_int(i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_async_poll_string(i64, i8**, i64*)\n\n");
        text.push_str("declare i64 @aic_rt_json_parse(i8*, i64, i64, i8**, i64*, i64*)\n");
        text.push_str("declare i64 @aic_rt_json_stringify(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_json_encode_int(i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_json_encode_float(double, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_json_encode_bool(i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_json_encode_string(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_json_encode_null(i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_json_decode_int(i8*, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_json_decode_float(i8*, i64, i64, double*)\n");
        text.push_str("declare i64 @aic_rt_json_decode_bool(i8*, i64, i64, i64*)\n");
        text.push_str("declare i64 @aic_rt_json_decode_string(i8*, i64, i64, i8**, i64*)\n");
        text.push_str("declare i64 @aic_rt_json_object_empty(i8**, i64*)\n");
        text.push_str(
            "declare i64 @aic_rt_json_object_set(i8*, i64, i64, i8*, i64, i64, i8*, i64, i64, i8**, i64*, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_json_object_get(i8*, i64, i64, i8*, i64, i64, i8**, i64*, i64*, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_json_object_keys(i8*, i64, i64, i8**, i64*)\n\
             declare i64 @aic_rt_json_object_value_texts(i8*, i64, i64, i8**, i64*)\n\n",
        );
        text.push_str("declare i64 @aic_rt_regex_compile(i8*, i64, i64, i64)\n");
        text.push_str(
            "declare i64 @aic_rt_regex_is_match(i8*, i64, i64, i64, i8*, i64, i64, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_regex_find(i8*, i64, i64, i64, i8*, i64, i64, i8**, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_regex_captures(i8*, i64, i64, i64, i8*, i64, i64, i64, i8**, i64*, i8**, i64*, i64*, i64*, i64*)\n",
        );
        text.push_str(
            "declare i64 @aic_rt_regex_replace(i8*, i64, i64, i64, i8*, i64, i64, i8*, i64, i64, i8**, i64*)\n\n",
        );
        if !self.extern_decls.is_empty() {
            for decl in &self.extern_decls {
                text.push_str(decl);
                text.push('\n');
            }
            text.push('\n');
        }

        for global in &self.globals {
            text.push_str(global);
            text.push('\n');
        }
        if !self.globals.is_empty() {
            text.push('\n');
        }

        super::reach::push_with_linkage(&self.out, &mut text);

        if let Some(debug) = &self.debug {
            if !self.out.is_empty() || !self.globals.is_empty() {
                text.push('\n');
            }
            debug.push_metadata(&mut text);
        }
        text
    }

    pub(super) fn collect_fn_sigs(&mut self) {
        let mut function_items_by_name: BTreeMap<String, Vec<&ir::Function>> = BTreeMap::new();
        let mut name_counts: BTreeMap<String, usize> = BTreeMap::new();
        for item in &self.program.items {
            if let ir::Item::Function(func) = item {
                self.with_file_of(func.symbol, |gen| {
                    gen.collect_function_sig_item(
                        func,
                        &mut function_items_by_name,
                        &mut name_counts,
                    );
                });
            } else if let ir::Item::Impl(impl_def) = item {
                for method in &impl_def.methods {
                    self.with_file_of(method.symbol, |gen| {
                        gen.collect_function_sig_item(
                            method,
                            &mut function_items_by_name,
                            &mut name_counts,
                        );
                    });
                }
            }
        }

        self.shared_fn_names = name_counts
            .into_iter()
            .filter(|(_, count)| *count > 1)
            .map(|(name, _)| name)
            .collect();

        for inst in self
            .program
            .generic_instantiations
            .iter()
            .filter(|inst| inst.kind == ir::GenericInstantiationKind::Function)
        {
            let func = if let Some(symbol) = inst.symbol {
                self.functions_by_symbol.get(&symbol).copied()
            } else {
                match function_items_by_name.get(&inst.name) {
                    Some(items) if items.len() == 1 => items.first().copied(),
                    Some(items) if items.len() > 1 => {
                        self.diagnostics.push(Diagnostic::error(
                            "E5019",
                            format!(
                                "ambiguous generic function instantiation '{}': {} symbols match; include symbol metadata",
                                inst.name,
                                items.len()
                            ),
                            self.file,
                            self.program.span,
                        ));
                        None
                    }
                    _ => None,
                }
            };
            let Some(func) = func else {
                continue;
            };
            self.with_file_of(func.symbol, |gen| gen.collect_instance(func, inst));
        }

        self.fn_sigs.insert(
            "print_int".to_string(),
            FnSig {
                is_extern: false,
                extern_symbol: None,
                extern_abi: None,
                is_intrinsic: false,
                intrinsic_abi: None,
                params: vec![LType::Int],
                ret: LType::Unit,
            },
        );
        self.fn_sigs.insert(
            "print_str".to_string(),
            FnSig {
                is_extern: false,
                extern_symbol: None,
                extern_abi: None,
                is_intrinsic: false,
                intrinsic_abi: None,
                params: vec![LType::String],
                ret: LType::Unit,
            },
        );
        self.fn_sigs.insert(
            "print_float".to_string(),
            FnSig {
                is_extern: false,
                extern_symbol: None,
                extern_abi: None,
                is_intrinsic: false,
                intrinsic_abi: None,
                params: vec![LType::Float64],
                ret: LType::Unit,
            },
        );
        self.fn_sigs.insert(
            "len".to_string(),
            FnSig {
                is_extern: false,
                extern_symbol: None,
                extern_abi: None,
                is_intrinsic: false,
                intrinsic_abi: None,
                params: vec![LType::String],
                ret: LType::Int,
            },
        );
        self.fn_sigs.insert(
            "panic".to_string(),
            FnSig {
                is_extern: false,
                extern_symbol: None,
                extern_abi: None,
                is_intrinsic: false,
                intrinsic_abi: None,
                params: vec![LType::String],
                ret: LType::Unit,
            },
        );
        self.fn_sigs.insert(
            crate::typecheck::UNREACHABLE_BUILTIN.to_string(),
            FnSig {
                is_extern: false,
                extern_symbol: None,
                extern_abi: None,
                is_intrinsic: false,
                intrinsic_abi: None,
                params: vec![LType::String],
                ret: LType::Unit,
            },
        );
    }

    /// Adds the instance `inst` of the generic function `func`, which the checker chose.
    fn collect_instance(&mut self, func: &ir::Function, inst: &ir::GenericInstantiation) {
        let _module_guard = self.type_module_guard_for_symbol(func.symbol);
        if func.generics.len() != inst.type_args.len() {
            self.diagnostics.push(Diagnostic::error(
                "E5019",
                format!(
                    "generic arity mismatch for function '{}': expected {}, found {}",
                    func.name,
                    func.generics.len(),
                    inst.type_args.len()
                ),
                self.file,
                func.span,
            ));
            return;
        }

        let bindings = func
            .generics
            .iter()
            .zip(inst.type_args.iter())
            .map(|(generic, arg)| (generic.name.clone(), arg.clone()))
            .collect::<BTreeMap<_, _>>();

        let params = func
            .params
            .iter()
            .map(|param| {
                let raw = self
                    .type_map
                    .get(&param.ty)
                    .cloned()
                    .unwrap_or_else(|| "<?>".to_string());
                let concrete = substitute_type_vars(&raw, &bindings);
                self.parse_type_repr(&concrete, param.span)
            })
            .collect::<Option<Vec<_>>>();
        let ret = {
            let raw = self
                .type_map
                .get(&func.ret_type)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string());
            let concrete = substitute_type_vars(&raw, &bindings);
            self.parse_type_repr(&concrete, func.span)
        };
        let (Some(params), Some(mut ret)) = (params, ret) else {
            return;
        };
        if func.is_async {
            ret = LType::Async(Box::new(ret));
        }

        let instance = GenericFnInstance {
            symbol: func.symbol,
            mangled: inst.mangled.clone(),
            params,
            ret,
            bindings,
        };
        self.register_generic_instance(
            &func.name,
            instance,
            inst.symbol.map(|_| inst.type_args.as_slice()),
        );
    }

    fn collect_function_sig_item(
        &mut self,
        func: &'a ir::Function,
        function_items_by_name: &mut BTreeMap<String, Vec<&'a ir::Function>>,
        name_counts: &mut BTreeMap<String, usize>,
    ) {
        let _module_guard = self.type_module_guard_for_symbol(func.symbol);
        if decode_internal_type_alias(&func.name).is_some()
            || decode_internal_const(&func.name).is_some()
        {
            return;
        }
        self.functions_by_symbol.insert(func.symbol, func);
        function_items_by_name
            .entry(func.name.clone())
            .or_default()
            .push(func);
        let count = name_counts.entry(func.name.clone()).or_insert(0);
        let entry_main = self
            .resolution
            .and_then(|resolution| resolution.entry_main());
        let entry_main = entry_main.filter(|_| func.name == "main");
        // C code knows an exported function by its plain name.
        let owner = entry_main.or_else(|| self.exported_names.get(&func.name).copied());
        let has_plain_name = owner.map_or(*count == 0, |owner| owner == func.symbol);
        let llvm_name = if has_plain_name {
            mangle(&func.name)
        } else {
            format!("{}__s{}", mangle(&func.name), func.symbol.0)
        };
        *count += 1;
        self.fn_symbols.insert(llvm_name.clone(), func.symbol);
        self.fn_llvm_names.insert(func.symbol, llvm_name);
        // No program checks what `std` says about its C code, so this has no code.
        let has_contract = func.requires.is_some() || func.ensures.is_some();
        if has_contract && !func.is_intrinsic {
            self.functions_with_contract.insert(func.symbol);
        }
        if !func.generics.is_empty() {
            // A generic function has no signature here, but a parameter
            // spelled as a numeric primitive (`index: Int` in `vec.get`) has
            // the same type in every instance.
            let numeric_params = func
                .params
                .iter()
                .map(|param| {
                    let repr = self.type_map.get(&param.ty)?.trim();
                    if func.generics.iter().any(|generic| generic.name == repr) {
                        return None;
                    }
                    numeric_primitive_type(repr)
                })
                .collect::<Vec<_>>();
            if numeric_params.iter().any(Option::is_some) {
                self.generic_fn_numeric_params
                    .insert(func.symbol, numeric_params);
            }
            return;
        }
        let params = func
            .params
            .iter()
            .map(|p| self.type_from_id(p.ty, p.span))
            .collect::<Option<Vec<_>>>();
        let ret = self.type_from_id(func.ret_type, func.span);
        if let (Some(params), Some(mut ret)) = (params, ret) {
            if func.is_async {
                ret = LType::Async(Box::new(ret));
            }
            let sig = FnSig {
                is_extern: func.is_extern,
                extern_symbol: name_in_c(func),
                extern_abi: func.extern_abi.clone(),
                is_intrinsic: func.is_intrinsic,
                intrinsic_abi: func.intrinsic_abi.clone(),
                params,
                ret,
            };
            self.fn_sigs.insert(func.name.clone(), sig.clone());
            self.fn_sigs_by_symbol.insert(func.symbol, sig);
        }
    }

    pub(super) fn function_signature(&mut self, func: &ir::Function) -> Option<FnSig> {
        let _module_guard = self.type_module_guard_for_symbol(func.symbol);
        let params = func
            .params
            .iter()
            .map(|p| self.type_from_id(p.ty, p.span))
            .collect::<Option<Vec<_>>>()?;
        let mut ret = self.type_from_id(func.ret_type, func.span)?;
        if func.is_async {
            ret = LType::Async(Box::new(ret));
        }
        Some(FnSig {
            is_extern: func.is_extern,
            extern_symbol: name_in_c(func),
            extern_abi: func.extern_abi.clone(),
            is_intrinsic: func.is_intrinsic,
            intrinsic_abi: func.intrinsic_abi.clone(),
            params,
            ret,
        })
    }

    pub(super) fn llvm_name_for_function(&self, func: &ir::Function) -> String {
        self.fn_llvm_names
            .get(&func.symbol)
            .cloned()
            .unwrap_or_else(|| mangle(&func.name))
    }

    pub(super) fn gen_extern_wrapper(&mut self, func: &ir::Function) {
        let Some(sig) = self.function_signature(func) else {
            return;
        };
        if !sig.is_extern {
            return;
        }
        let abi = sig.extern_abi.clone().unwrap_or_else(|| "<?>".to_string());
        if abi != "C" {
            self.diagnostics.push(
                Diagnostic::error(
                    "E5024",
                    format!(
                        "backend only supports extern \"C\"; function '{}' uses extern \"{}\"",
                        func.name, abi
                    ),
                    self.file,
                    func.span,
                )
                .with_help("change the declaration to `extern \"C\" fn ...;`"),
            );
            return;
        }

        let Some(raw_symbol) = sig.extern_symbol.clone() else {
            self.diagnostics.push(Diagnostic::error(
                "E5024",
                format!(
                    "extern function '{}' is missing a native symbol name",
                    func.name
                ),
                self.file,
                func.span,
            ));
            return;
        };

        // A `()` parameter carries no data: the C function declares no
        // parameter for it and the wrapper does not pass it.
        let raw_params = sig
            .params
            .iter()
            .flat_map(|ty| match ty {
                LType::String => vec!["i8*".to_string(), "i64".to_string(), "i64".to_string()],
                LType::Unit => Vec::new(),
                _ => vec![llvm_type(ty)],
            })
            .collect::<Vec<_>>()
            .join(", ");
        if sig.ret == LType::String {
            self.extern_decls.insert(format!(
                "declare void @{}({}* sret({}){})",
                raw_symbol,
                llvm_type(&sig.ret),
                llvm_type(&sig.ret),
                if raw_params.is_empty() {
                    String::new()
                } else {
                    format!(", {}", raw_params)
                }
            ));
        } else {
            self.extern_decls.insert(format!(
                "declare {} @{}({})",
                llvm_type(&sig.ret),
                raw_symbol,
                raw_params
            ));
        }

        let wrapper_name = self.llvm_name_for_function(func);
        let wrapper_params = sig
            .params
            .iter()
            .enumerate()
            .map(|(idx, ty)| format!("{} %arg{}", llvm_slot_type(ty), idx))
            .collect::<Vec<_>>()
            .join(", ");
        self.out.push(format!(
            "define {} @{}({}) {{",
            llvm_type(&sig.ret),
            wrapper_name,
            wrapper_params
        ));
        self.out.push("entry:".to_string());
        let mut call_args = Vec::new();
        for (idx, ty) in sig.params.iter().enumerate() {
            if *ty == LType::String {
                let ptr = self.new_temp();
                let len = self.new_temp();
                let cap = self.new_temp();
                self.out.push(format!(
                    "  {} = extractvalue {} %arg{}, 0",
                    ptr,
                    llvm_type(ty),
                    idx
                ));
                self.out.push(format!(
                    "  {} = extractvalue {} %arg{}, 1",
                    len,
                    llvm_type(ty),
                    idx
                ));
                self.out.push(format!(
                    "  {} = extractvalue {} %arg{}, 2",
                    cap,
                    llvm_type(ty),
                    idx
                ));
                call_args.push(format!("i8* {}", ptr));
                call_args.push(format!("i64 {}", len));
                call_args.push(format!("i64 {}", cap));
            } else if *ty != LType::Unit {
                call_args.push(format!("{} %arg{}", llvm_type(ty), idx));
            }
        }
        let call_args = call_args.join(", ");
        if sig.ret == LType::Unit {
            self.out
                .push(format!("  call void @{}({})", raw_symbol, call_args));
            self.out.push("  ret void".to_string());
        } else if sig.ret == LType::String {
            let raw_slot = self.new_temp();
            self.out
                .push(format!("  {} = alloca {}", raw_slot, llvm_type(&sig.ret)));
            self.out.push(format!(
                "  call void @{}({}* sret({}) {}{})",
                raw_symbol,
                llvm_type(&sig.ret),
                llvm_type(&sig.ret),
                raw_slot,
                if call_args.is_empty() {
                    String::new()
                } else {
                    format!(", {}", call_args)
                }
            ));
            let raw_loaded = self.new_temp();
            self.out.push(format!(
                "  {} = load {}, {}* {}",
                raw_loaded,
                llvm_type(&sig.ret),
                llvm_type(&sig.ret),
                raw_slot
            ));
            // C keeps the storage it returned: the caller gets a copy in a
            // counted block of its own.
            self.extern_decls
                .insert("declare i8* @aic_rt_string_clone(i8*, i64)".to_string());
            let string_ty = llvm_type(&sig.ret);
            let ptr = self.new_temp();
            let len = self.new_temp();
            let copy = self.new_temp();
            let with_ptr = self.new_temp();
            let owned = self.new_temp();
            self.out.extend([
                format!("  {ptr} = extractvalue {string_ty} {raw_loaded}, 0"),
                format!("  {len} = extractvalue {string_ty} {raw_loaded}, 1"),
                format!("  {copy} = call i8* @aic_rt_string_clone(i8* {ptr}, i64 {len})"),
                format!("  {with_ptr} = insertvalue {string_ty} {raw_loaded}, i8* {copy}, 0"),
                format!("  {owned} = insertvalue {string_ty} {with_ptr}, i64 {len}, 2"),
                format!("  ret {string_ty} {owned}"),
            ]);
        } else {
            let out = self.new_temp();
            self.out.push(format!(
                "  {} = call {} @{}({})",
                out,
                llvm_type(&sig.ret),
                raw_symbol,
                call_args
            ));
            self.out
                .push(format!("  ret {} {}", llvm_type(&sig.ret), out));
        }
        self.out.push("}".to_string());
        self.out.push(String::new());
    }

    pub(super) fn gen_function(&mut self, func: &ir::Function) {
        let Some(sig) = self.function_signature(func) else {
            return;
        };
        let llvm_name = self.llvm_name_for_function(func);
        self.with_file_of(func.symbol, |gen| {
            gen.gen_function_with_signature(func, &sig, &llvm_name, None);
        });
    }

    pub(super) fn gen_monomorphized_function(
        &mut self,
        func: &ir::Function,
        inst: &GenericFnInstance,
    ) {
        let sig = FnSig {
            is_extern: false,
            extern_symbol: None,
            extern_abi: None,
            is_intrinsic: false,
            intrinsic_abi: None,
            params: inst.params.clone(),
            ret: inst.ret.clone(),
        };
        self.with_file_of(func.symbol, |gen| {
            gen.gen_function_with_signature(
                func,
                &sig,
                &mangle(&inst.mangled),
                Some(inst.bindings.clone()),
            );
        });
    }

    pub(super) fn gen_function_with_signature(
        &mut self,
        func: &ir::Function,
        sig: &FnSig,
        llvm_name: &str,
        bindings: Option<BTreeMap<String, String>>,
    ) {
        let _module_guard = self.type_module_guard_for_symbol(func.symbol);
        let previous_bindings = self.active_type_bindings.clone();
        self.active_type_bindings = bindings;
        if func.is_async {
            self.gen_async_function_with_signature(func, sig, llvm_name);
            self.active_type_bindings = previous_bindings;
            return;
        }
        let async_inner_ret = if func.is_async {
            if let LType::Async(inner) = &sig.ret {
                Some((**inner).clone())
            } else {
                None
            }
        } else {
            None
        };

        let llvm_ret = llvm_type(&sig.ret);
        // A `drop` method leaves what it does not take to the caller.
        let by_ref_receiver = func.params.first().is_some_and(|p| p.mutable_receiver)
            || self.drop_methods.has(func.symbol);
        let mut param_defs = Vec::new();
        for (idx, ty) in sig.params.iter().enumerate() {
            if idx == 0 && by_ref_receiver {
                // `&mut self`, or `self` of `drop`: a pointer to the caller's
                // storage.
                param_defs.push(format!("{}* %arg0", llvm_slot_type(ty)));
            } else {
                param_defs.push(format!("{} %arg{}", llvm_slot_type(ty), idx));
            }
        }

        let debug_scope = self.scope_of_function(func, llvm_name);
        self.out.push(format!(
            "define {llvm_ret} @{llvm_name}({}){} {{",
            param_defs.join(", "),
            attachment(debug_scope)
        ));

        let mut fctx = FnCtx {
            lines: Vec::new(),
            vars: vec![BTreeMap::new()],
            drop_scopes: vec![DropScope::default()],
            terminated: false,
            current_label: "entry".to_string(),
            ret_ty: async_inner_ret.clone().unwrap_or_else(|| sig.ret.clone()),
            async_inner_ret: async_inner_ret.clone(),
            debug_scope,
            debug_place: None,
            loop_stack: Vec::new(),
            current_fn_llvm_name: llvm_name.to_string(),
            current_fn_sig: sig.clone(),
            tail_return_mode: false,
            async_poll_ctx: None,
            divisor_facts: divisor_facts::requires_divisor_facts(func),
            range_facts: overflow_facts::requires_range_facts(func),
            local_ranges: BTreeMap::new(),
            mem: Default::default(),
        };
        fctx.lines.push("entry:".to_string());
        fctx.mem.param_modes = self.modes_of_symbol(func.symbol).to_vec();
        self.take_call_place(func.symbol, &mut fctx);
        self.take_proved_call(&mut fctx);

        for (idx, param) in func.params.iter().enumerate() {
            let Some(ty) = sig.params.get(idx).cloned() else {
                continue;
            };
            if idx == 0 && by_ref_receiver {
                // Reads and writes of `self` go straight to the caller's
                // storage.
                fctx.vars.last_mut().expect("scope").insert(
                    param.name.clone(),
                    Local {
                        ty,
                        ptr: "%arg0".to_string(),
                        indirect: false,
                    },
                );
                self.note_variable(&param.name, Some(1), &mut fctx);
                continue;
            }
            let ptr = self.new_temp();
            fctx.lines
                .push(format!("  {} = alloca {}", ptr, llvm_slot_type(&ty)));
            fctx.lines.push(format!(
                "  store {} %arg{}, {}* {}",
                llvm_slot_type(&ty),
                idx,
                llvm_slot_type(&ty),
                ptr
            ));
            if fctx.mem.param_modes.get(idx) == Some(&ParamMode::Use) {
                self.bind_borrowed_slot(&param.name, ty, ptr, &mut fctx);
            } else {
                self.bind_owned_slot(&param.name, ty, ptr, &mut fctx);
            }
            self.note_variable(&param.name, Some(idx + 1), &mut fctx);
        }

        let expected_tail = async_inner_ret.as_ref().unwrap_or(&sig.ret);
        fctx.tail_return_mode = true;
        let tail = self.gen_block_with_expected_tail(&func.body, Some(expected_tail), &mut fctx);
        fctx.tail_return_mode = false;
        let tail = match tail {
            Some(value) if !fctx.terminated => {
                self.coerce_value_to_expected(value, expected_tail, func.span, &mut fctx)
            }
            tail => tail,
        };
        let tail = self.close_region(tail, &mut fctx);

        if !fctx.terminated {
            if let Some(inner_ty) = async_inner_ret.as_ref() {
                let async_value = if let Some(value) = tail {
                    self.build_ready_async_value(value, inner_ty, &mut fctx)
                } else {
                    self.build_ready_async_value(
                        Value {
                            ty: inner_ty.clone(),
                            repr: if *inner_ty == LType::Unit {
                                None
                            } else {
                                Some(default_value(inner_ty))
                            },
                        },
                        inner_ty,
                        &mut fctx,
                    )
                };
                fctx.lines.push(format!(
                    "  ret {} {}",
                    llvm_type(&async_value.ty),
                    async_value
                        .repr
                        .unwrap_or_else(|| default_value(&async_value.ty))
                ));
            } else {
                match sig.ret {
                    LType::Unit => fctx.lines.push("  ret void".to_string()),
                    _ => {
                        if let Some(value) = tail {
                            let coerced = self
                                .coerce_value_to_expected(value, &sig.ret, func.span, &mut fctx);
                            if let Some(value) = coerced {
                                if value.ty == sig.ret {
                                    fctx.lines.push(format!(
                                        "  ret {} {}",
                                        llvm_type(&value.ty),
                                        value.repr.unwrap_or_else(|| default_value(&value.ty))
                                    ));
                                } else {
                                    self.diagnostics.push(Diagnostic::error(
                                        "E5007",
                                        format!(
                                            "function '{}' return type mismatch in codegen",
                                            func.name
                                        ),
                                        self.file,
                                        func.span,
                                    ));
                                    fctx.lines.push(format!(
                                        "  ret {} {}",
                                        llvm_type(&sig.ret),
                                        default_value(&sig.ret)
                                    ));
                                }
                            } else {
                                self.diagnostics.push(Diagnostic::error(
                                    "E5007",
                                    format!(
                                        "function '{}' return type mismatch in codegen",
                                        func.name
                                    ),
                                    self.file,
                                    func.span,
                                ));
                                fctx.lines.push(format!(
                                    "  ret {} {}",
                                    llvm_type(&sig.ret),
                                    default_value(&sig.ret)
                                ));
                            }
                        } else {
                            fctx.lines.push(format!(
                                "  ret {} {}",
                                llvm_type(&sig.ret),
                                default_value(&sig.ret)
                            ));
                        }
                    }
                }
            }
        }

        generator_memory::hoist_allocas(&mut fctx.lines);
        self.mark_owners(&mut fctx.lines);
        self.out.extend(fctx.lines);
        self.out.push("}".to_string());
        self.out.push(String::new());
        self.active_type_bindings = previous_bindings;
    }

    fn gen_async_function_with_signature(
        &mut self,
        func: &ir::Function,
        sig: &FnSig,
        llvm_name: &str,
    ) {
        let LType::Async(_) = &sig.ret else {
            self.diagnostics.push(Diagnostic::error(
                "E5020",
                format!("async function '{}' must lower to Async[T]", func.name),
                self.file,
                func.span,
            ));
            return;
        };

        let suffix = self.async_counter;
        self.async_counter += 1;
        let frame_repr = format!("__AicAsyncFrame_{suffix}");
        let Some(frame_plan) = self.build_async_frame_plan(func, sig, &frame_repr) else {
            return;
        };
        let poll_name = format!("__aic_async_poll_{suffix}");
        let drop_name = format!("__aic_async_drop_{suffix}");

        let Some(poll) = self.emit_async_poll_helper(func, sig, &frame_plan, &poll_name) else {
            return;
        };
        let frame_ops = self.async_frame_ops(suffix, sig, &frame_plan, &poll);
        self.emit_async_constructor_wrapper(
            sig,
            llvm_name,
            &frame_plan,
            &poll_name,
            &drop_name,
            &frame_ops,
        );
        self.emit_async_drop_helper(sig, &frame_plan, &drop_name, &poll);
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_async_constructor_wrapper(
        &mut self,
        sig: &FnSig,
        llvm_name: &str,
        frame_plan: &AsyncFramePlan,
        poll_name: &str,
        drop_name: &str,
        frame_ops: &str,
    ) {
        self.extern_decls
            .insert("declare i8* @aic_rt_box_alloc(i64, i8*)".to_string());

        let llvm_ret = llvm_type(&sig.ret);
        let mut param_defs = Vec::new();
        for (idx, ty) in sig.params.iter().enumerate() {
            param_defs.push(format!("{} %arg{}", llvm_slot_type(ty), idx));
        }
        self.out.push(format!(
            "define {llvm_ret} @{llvm_name}({}) {{",
            param_defs.join(", ")
        ));
        self.out.push("entry:".to_string());
        let frame_size_ptr = self.new_temp();
        self.out.push(format!(
            "  {} = getelementptr inbounds {}, {}* null, i32 1",
            frame_size_ptr, frame_plan.frame_llvm, frame_plan.frame_llvm
        ));
        let frame_size = self.new_temp();
        self.out.push(format!(
            "  {} = ptrtoint {}* {} to i64",
            frame_size, frame_plan.frame_llvm, frame_size_ptr
        ));
        let frame_raw = self.new_temp();
        self.out.push(format!(
            "  {} = call i8* @aic_rt_box_alloc(i64 {}, i8* {})",
            frame_raw, frame_size, frame_ops
        ));
        let frame_ptr = self.new_temp();
        self.out.push(format!(
            "  {} = bitcast i8* {} to {}*",
            frame_ptr, frame_raw, frame_plan.frame_llvm
        ));
        self.out.push(format!(
            "  store {} zeroinitializer, {}* {}",
            frame_plan.frame_llvm, frame_plan.frame_llvm, frame_ptr
        ));
        for (idx, field_index) in frame_plan.param_indices.iter().enumerate() {
            let Some(param_ty) = sig.params.get(idx) else {
                continue;
            };
            let field_ptr = self.new_temp();
            self.out.push(format!(
                "  {} = getelementptr inbounds {}, {}* {}, i32 0, i32 {}",
                field_ptr, frame_plan.frame_llvm, frame_plan.frame_llvm, frame_ptr, field_index
            ));
            self.out.push(format!(
                "  store {} %arg{}, {}* {}",
                llvm_slot_type(param_ty),
                idx,
                llvm_slot_type(param_ty),
                field_ptr
            ));
        }

        let with_frame = self.new_temp();
        self.out.push(format!(
            "  {} = insertvalue {} undef, i8* {}, 0",
            with_frame, llvm_ret, frame_raw
        ));
        let with_poll = self.new_temp();
        self.out.push(format!(
            "  {} = insertvalue {} {}, i8* bitcast (i64 (i8*, i8*)* @{} to i8*), 1",
            with_poll, llvm_ret, with_frame, poll_name
        ));
        let repr = self.new_temp();
        self.out.push(format!(
            "  {} = insertvalue {} {}, i8* bitcast (void (i8*)* @{} to i8*), 2",
            repr, llvm_ret, with_poll, drop_name
        ));
        self.out.push(format!("  ret {} {}", llvm_ret, repr));
        self.out.push("}".to_string());
        self.out.push(String::new());
    }

    fn emit_async_poll_helper(
        &mut self,
        func: &ir::Function,
        sig: &FnSig,
        frame_plan: &AsyncFramePlan,
        poll_name: &str,
    ) -> Option<AsyncPollCtx> {
        let LType::Async(inner_ret) = &sig.ret else {
            return None;
        };
        let entry_label = "entry".to_string();
        let start_label = self.new_label("async_state_0");
        let completed_label = self.new_label("async_completed");
        let invalid_label = self.new_label("async_invalid");
        let dispatch_placeholder = format!("  ; __aic_async_dispatch_{poll_name}");
        let debug_scope = self.scope_of_function(func, poll_name);
        let mut fctx = FnCtx {
            lines: vec![entry_label.clone() + ":"],
            vars: vec![BTreeMap::new()],
            drop_scopes: vec![DropScope::default()],
            terminated: false,
            current_label: start_label.clone(),
            ret_ty: (**inner_ret).clone(),
            async_inner_ret: None,
            debug_scope,
            debug_place: None,
            loop_stack: Vec::new(),
            current_fn_llvm_name: poll_name.to_string(),
            current_fn_sig: FnSig {
                is_extern: false,
                extern_symbol: None,
                extern_abi: None,
                is_intrinsic: false,
                intrinsic_abi: None,
                params: vec![LType::Async(Box::new((**inner_ret).clone()))],
                ret: LType::Int,
            },
            tail_return_mode: false,
            async_poll_ctx: None,
            divisor_facts: divisor_facts::requires_divisor_facts(func),
            range_facts: overflow_facts::requires_range_facts(func),
            local_ranges: BTreeMap::new(),
            mem: Default::default(),
        };

        let frame_ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {} = bitcast i8* %frame_raw to {}*",
            frame_ptr, frame_plan.frame_llvm
        ));
        let state_ptr = self.emit_async_frame_field_ptr(
            &frame_plan.frame_llvm,
            &frame_ptr,
            frame_plan.state_index,
            &mut fctx,
        );
        let await_storage_ptr = self.emit_async_frame_field_ptr(
            &frame_plan.frame_llvm,
            &frame_ptr,
            frame_plan.await_storage_index,
            &mut fctx,
        );

        let mut local_ptrs = BTreeMap::new();
        for (symbol, field_index) in &frame_plan.local_indices {
            let ptr = self.emit_async_frame_field_ptr(
                &frame_plan.frame_llvm,
                &frame_ptr,
                *field_index,
                &mut fctx,
            );
            local_ptrs.insert(*symbol, ptr);
        }
        for (idx, param) in func.params.iter().enumerate() {
            let Some(field_index) = frame_plan.param_indices.get(idx) else {
                continue;
            };
            let Some(param_ty) = sig.params.get(idx).cloned() else {
                continue;
            };
            let ptr = self.emit_async_frame_field_ptr(
                &frame_plan.frame_llvm,
                &frame_ptr,
                *field_index,
                &mut fctx,
            );
            fctx.vars.last_mut().expect("scope").insert(
                param.name.clone(),
                Local {
                    ty: param_ty,
                    ptr,
                    indirect: false,
                },
            );
            fctx.drop_scopes[0].locals.insert(
                param.symbol,
                DropSlot {
                    ty: sig.params[idx].clone(),
                    ptr: fctx
                        .vars
                        .last()
                        .expect("scope")
                        .get(&param.name)
                        .expect("param")
                        .ptr
                        .clone(),
                },
            );
            fctx.drop_scopes[0].lexical_order.push(param.symbol);
            self.note_variable(&param.name, Some(idx + 1), &mut fctx);
        }

        let spill_ptr = self.emit_async_frame_field_ptr(
            &frame_plan.frame_llvm,
            &frame_ptr,
            frame_plan.spill_index,
            &mut fctx,
        );
        fctx.lines.push(dispatch_placeholder.clone());
        fctx.lines.push(format!("{start_label}:"));

        fctx.async_poll_ctx = Some(AsyncPollCtx {
            state_ptr: state_ptr.clone(),
            await_storage_ptr,
            local_ptrs,
            state_labels: vec![(0, start_label.clone())],
            pending_states: Vec::new(),
            next_state_id: 1,
            dispatch_placeholder: dispatch_placeholder.clone(),
            completed_label: completed_label.clone(),
            invalid_label: invalid_label.clone(),
            spill_llvm: frame_plan.spill_llvm.clone(),
            spill_ptr,
            spill_types: Vec::new(),
            borrowed_spills: BTreeSet::new(),
        });

        fctx.tail_return_mode = true;
        let tail = self.gen_block_with_expected_tail(&func.body, Some(inner_ret), &mut fctx);
        fctx.tail_return_mode = false;
        let tail = match tail {
            Some(value) if !fctx.terminated => {
                self.coerce_value_to_expected(value, inner_ret, func.body.span, &mut fctx)
            }
            tail => tail,
        };
        let tail = self.close_region(tail, &mut fctx);
        if !fctx.terminated {
            let value = tail.unwrap_or(Value {
                ty: (**inner_ret).clone(),
                repr: if **inner_ret == LType::Unit {
                    None
                } else {
                    Some(default_value(inner_ret))
                },
            });
            self.emit_async_poll_return(value, func.body.span, &mut fctx);
        }

        let async_ctx = fctx.async_poll_ctx.clone().expect("async poll ctx");
        if let Some(idx) = fctx
            .lines
            .iter()
            .position(|line| line == &async_ctx.dispatch_placeholder)
        {
            let dispatch = self.emit_async_dispatch_lines(&async_ctx);
            fctx.lines.splice(idx..=idx, dispatch);
        }
        fctx.lines.push(format!("{}:", completed_label));
        fctx.lines.push("  ret i64 4".to_string());
        fctx.lines.push(format!("{}:", invalid_label));
        fctx.lines.push("  ret i64 4".to_string());
        generator_memory::hoist_allocas(&mut fctx.lines);
        let mut spill_slots = async_ctx
            .spill_types
            .iter()
            .map(llvm_type)
            .collect::<Vec<_>>();
        let resume_labels = async_ctx.pending_states.iter();
        let kept = async_keep::keep_over_suspensions(
            &mut fctx.lines,
            &resume_labels.map(|state| state.label.as_str()).collect(),
            &self.emit_async_dispatch_lines(&async_ctx)[0],
            &async_keep::KeepStorage {
                llvm_ty: &async_ctx.spill_llvm,
                ptr: &async_ctx.spill_ptr,
                used: spill_slots.len(),
            },
        );
        match kept {
            Ok(types) => spill_slots.extend(types),
            Err(instruction) => self.diagnostics.push(
                Diagnostic::error(
                    "E5020",
                    format!("async lowering cannot keep `{instruction}` over an `await`"),
                    self.file,
                    func.body.span,
                )
                .with_help("this is a compiler bug: report it with this program"),
            ),
        }
        self.globals.push(format!(
            "{} = type {{ {} }}",
            frame_plan.spill_llvm,
            spill_slots.join(", ")
        ));

        let mut lines = Vec::new();
        lines.push(format!(
            "define i64 @{poll_name}(i8* %frame_raw, i8* %out_raw){} {{",
            attachment(debug_scope)
        ));
        lines.extend(fctx.lines);
        lines.push("}".to_string());
        self.deferred_fn_defs.push(lines);
        Some(async_ctx)
    }

    fn emit_async_drop_helper(
        &mut self,
        sig: &FnSig,
        frame_plan: &AsyncFramePlan,
        drop_name: &str,
        poll: &AsyncPollCtx,
    ) {
        self.extern_decls
            .insert("declare void @aic_rt_heap_free(i8*)".to_string());
        self.extern_decls
            .insert("declare void @aic_rt_async_drop(i8*, i8*)".to_string());

        let mut lines = vec![
            format!("define void @{}(i8* %frame_raw) {{", drop_name),
            "entry:".to_string(),
            format!(
                "  %frame = bitcast i8* %frame_raw to {}*",
                frame_plan.frame_llvm
            ),
            own_async_frame(),
        ];
        let frame_slots = self.push_owned_frame_slots(sig, frame_plan, poll, &mut lines);
        let state_ptr = self.new_temp();
        lines.push(format!(
            "  {} = getelementptr inbounds {}, {}* %frame, i32 0, i32 {}",
            state_ptr, frame_plan.frame_llvm, frame_plan.frame_llvm, frame_plan.state_index
        ));
        let state = self.new_temp();
        lines.push(format!("  {} = load i32, i32* {}", state, state_ptr));

        let await_slot_ptr = self.new_temp();
        lines.push(format!(
            "  {} = getelementptr inbounds {}, {}* %frame, i32 0, i32 {}",
            await_slot_ptr,
            frame_plan.frame_llvm,
            frame_plan.frame_llvm,
            frame_plan.await_storage_index
        ));

        let mut pending_cases = Vec::new();
        let mut async_case_fctx = FnCtx {
            lines: Vec::new(),
            vars: vec![BTreeMap::new()],
            drop_scopes: vec![DropScope::default()],
            terminated: false,
            current_label: "entry".to_string(),
            ret_ty: LType::Unit,
            async_inner_ret: None,
            debug_scope: None,
            debug_place: None,
            loop_stack: Vec::new(),
            current_fn_llvm_name: drop_name.to_string(),
            current_fn_sig: FnSig {
                is_extern: false,
                extern_symbol: None,
                extern_abi: None,
                is_intrinsic: false,
                intrinsic_abi: None,
                params: vec![sig.ret.clone()],
                ret: LType::Unit,
            },
            tail_return_mode: false,
            async_poll_ctx: None,
            divisor_facts: BTreeMap::new(),
            range_facts: BTreeMap::new(),
            local_ranges: BTreeMap::new(),
            mem: Default::default(),
        };

        let cleanup_done_label = self.new_label("async_drop_cleanup_done");
        pending_cases.push(format!(
            "  switch i32 {}, label %{} [",
            state, cleanup_done_label
        ));
        for AsyncPendingState { state_id, .. } in &poll.pending_states {
            pending_cases.push(format!(
                "    i32 {}, label %async_drop_state_{}",
                state_id, state_id
            ));
        }
        pending_cases.push("  ]".to_string());
        lines.extend(pending_cases);

        for AsyncPendingState { state_id, kind, .. } in &poll.pending_states {
            lines.push(format!("async_drop_state_{}:", state_id));
            match kind {
                AsyncPendingKind::Future => {
                    let typed = self.new_temp();
                    lines.push(format!(
                        "  {} = bitcast {}* {} to {}*",
                        typed,
                        llvm_type(&self.async_await_storage_ty()),
                        await_slot_ptr,
                        llvm_type(&LType::Async(Box::new(LType::Unit)))
                    ));
                    let slot = DropSlot {
                        ty: LType::Async(Box::new(LType::Unit)),
                        ptr: typed,
                    };
                    self.emit_local_release(&slot, &mut async_case_fctx);
                }
                // The frame has a value of the operation, and the release of that ends
                // a receive. A send and a file task would go on without a cancel.
                AsyncPendingKind::NetString | AsyncPendingKind::TlsString => {}
                AsyncPendingKind::NetInt | AsyncPendingKind::TlsInt | AsyncPendingKind::FsTask => {
                    let cancel_fn = match kind {
                        AsyncPendingKind::NetInt => "aic_rt_net_async_cancel",
                        AsyncPendingKind::TlsInt => "aic_rt_tls_async_cancel",
                        _ => "aic_rt_conc_cancel",
                    };
                    let [typed, handle, cancelled, status] = [(); 4].map(|()| self.new_temp());
                    lines.extend([
                        format!(
                            "  {typed} = bitcast {}* {await_slot_ptr} to i64*",
                            llvm_type(&self.async_await_storage_ty())
                        ),
                        format!("  {handle} = load i64, i64* {typed}"),
                        format!("  {cancelled} = alloca i64"),
                        format!(
                            "  {status} = call i64 @{cancel_fn}(i64 {handle}, i64* {cancelled})"
                        ),
                    ]);
                }
            }
            lines.extend(async_case_fctx.lines.drain(..));
            lines.push(format!("  br label %{}", cleanup_done_label));
        }

        lines.push(format!("{}:", cleanup_done_label));
        let mut cleanup_fctx = FnCtx {
            lines: Vec::new(),
            vars: vec![BTreeMap::new()],
            drop_scopes: vec![DropScope::default()],
            terminated: false,
            current_label: cleanup_done_label.clone(),
            ret_ty: LType::Unit,
            async_inner_ret: None,
            debug_scope: None,
            debug_place: None,
            loop_stack: Vec::new(),
            current_fn_llvm_name: drop_name.to_string(),
            current_fn_sig: FnSig {
                is_extern: false,
                extern_symbol: None,
                extern_abi: None,
                is_intrinsic: false,
                intrinsic_abi: None,
                params: vec![sig.ret.clone()],
                ret: LType::Unit,
            },
            tail_return_mode: false,
            async_poll_ctx: None,
            divisor_facts: BTreeMap::new(),
            range_facts: BTreeMap::new(),
            local_ranges: BTreeMap::new(),
            mem: Default::default(),
        };
        for slot in &frame_slots {
            self.emit_local_release(slot, &mut cleanup_fctx);
        }
        lines.extend(cleanup_fctx.lines);
        lines.push(unwind::disown(ASYNC_FRAME));
        lines.push("  call void @aic_rt_heap_free(i8* %frame_raw)".to_string());
        lines.push("  ret void".to_string());
        lines.push("}".to_string());
        self.deferred_fn_defs.push(lines);
    }

    /// The slots of the frame `%frame`, in the order in which its drop function
    /// releases them. A slot is zero once its value was released or moved away.
    /// The function owns them from the start: one `drop` method that panics does
    /// not keep the others from running.
    fn push_owned_frame_slots(
        &mut self,
        sig: &FnSig,
        frame_plan: &AsyncFramePlan,
        poll: &AsyncPollCtx,
        lines: &mut Vec<String>,
    ) -> Vec<DropSlot> {
        let mut fields: Vec<(LType, String)> = Vec::new();
        for (ty, index) in sig.params.iter().zip(&frame_plan.param_indices) {
            fields.push((ty.clone(), index.to_string()));
        }
        for (symbol, index) in &frame_plan.local_indices {
            if let Some(ty) = frame_plan.local_types.get(symbol) {
                fields.push((ty.clone(), index.to_string()));
            }
        }
        for (index, ty) in poll.spill_types.iter().enumerate() {
            if !poll.borrowed_spills.contains(&index) {
                fields.push((
                    ty.clone(),
                    format!("{}, i32 {index}", frame_plan.spill_index),
                ));
            }
        }
        let frame_llvm = &frame_plan.frame_llvm;
        let mut slots = Vec::new();
        for (ty, field) in fields {
            if !self.type_has_shared(&ty) {
                continue;
            }
            let ptr = self.new_temp();
            lines.push(format!(
                "  {ptr} = getelementptr inbounds {frame_llvm}, {frame_llvm}* %frame, i32 0, i32 {field}"
            ));
            let release = self.memory_glue(GlueKind::Release, &ty);
            lines.push(unwind::own_slot(&release, &llvm_type(&ty), &ptr));
            slots.push(DropSlot { ty, ptr });
        }
        slots.reverse();
        slots
    }

    pub(super) fn gen_entry_wrapper(&mut self) {
        // An imported module can have a `main` too, and does not start the program.
        let main_sig = match self.resolution {
            Some(resolution) => {
                let main = resolution.entry_main();
                main.and_then(|main| self.fn_sigs_by_symbol.get(&main))
            }
            None => self.fn_sig("main"),
        };
        let Some(main_sig) = main_sig.cloned() else {
            return;
        };
        self.out
            .push("define i32 @main(i32 %argc, i8** %argv) {".to_string());
        self.out.push("entry:".to_string());
        self.out
            .push("  call void @aic_rt_stack_ensure_min(i64 67108864)".to_string());
        self.out
            .push("  call void @aic_rt_env_set_args(i32 %argc, i8** %argv)".to_string());
        match main_sig.ret {
            ref ty if is_integral_type(ty) => {
                let r = self.new_temp();
                let c = self.new_temp();
                self.out
                    .push(format!("  {} = call {} @aic_main()", r, llvm_type(ty)));
                let width = integer_width_bits(ty).unwrap_or(64);
                if width > 32 {
                    self.out
                        .push(format!("  {} = trunc {} {} to i32", c, llvm_type(ty), r));
                } else if width < 32 {
                    let cast = if is_unsigned_integer_type(ty) {
                        "zext"
                    } else {
                        "sext"
                    };
                    self.out
                        .push(format!("  {} = {} {} {} to i32", c, cast, llvm_type(ty), r));
                } else {
                    self.out.push(format!("  {} = add i32 {}, 0", c, r));
                }
                self.out.push(format!("  ret i32 {}", c));
            }
            LType::Bool => {
                let r = self.new_temp();
                let c = self.new_temp();
                self.out.push(format!("  {} = call i1 @aic_main()", r));
                self.out.push(format!("  {} = zext i1 {} to i32", c, r));
                self.out.push(format!("  ret i32 {}", c));
            }
            LType::Unit => {
                self.out.push("  call void @aic_main()".to_string());
                self.out.push("  ret i32 0".to_string());
            }
            LType::Async(ref inner) => {
                self.extern_decls
                    .insert("declare i64 @aic_rt_async_drive(i8*, i8*, i8*)".to_string());
                self.extern_decls
                    .insert("declare void @aic_rt_async_drop(i8*, i8*)".to_string());
                let async_reg = self.new_temp();
                self.out.push(format!(
                    "  {} = call {} @aic_main()",
                    async_reg,
                    llvm_type(&main_sig.ret)
                ));
                let mut events = Vec::new();
                self.push_owned_value(&main_sig.ret, &async_reg, &mut events);
                self.out.extend(events);
                let frame = self.new_temp();
                let poll = self.new_temp();
                let drop_fn = self.new_temp();
                self.out.push(format!(
                    "  {} = extractvalue {} {}, 0",
                    frame,
                    llvm_type(&main_sig.ret),
                    async_reg
                ));
                self.out.push(format!(
                    "  {} = extractvalue {} {}, 1",
                    poll,
                    llvm_type(&main_sig.ret),
                    async_reg
                ));
                self.out.push(format!(
                    "  {} = extractvalue {} {}, 2",
                    drop_fn,
                    llvm_type(&main_sig.ret),
                    async_reg
                ));
                match inner.as_ref() {
                    ty if is_integral_type(ty) => {
                        let out_slot = self.new_temp();
                        self.out
                            .push(format!("  {} = alloca {}", out_slot, llvm_type(ty)));
                        let out_raw = self.new_temp();
                        self.out.push(format!(
                            "  {} = bitcast {}* {} to i8*",
                            out_raw,
                            llvm_type(ty),
                            out_slot
                        ));
                        let drive_rc = self.new_temp();
                        self.out.push(format!(
                            "  {} = call i64 @aic_rt_async_drive(i8* {}, i8* {}, i8* {})",
                            drive_rc, frame, poll, out_raw
                        ));
                        let _ = drive_rc;
                        self.out.push(unwind::disown(&async_reg));
                        self.out.push(format!(
                            "  call void @aic_rt_async_drop(i8* {}, i8* {})",
                            frame, drop_fn
                        ));
                        let value = self.new_temp();
                        let c = self.new_temp();
                        self.out.push(format!(
                            "  {} = load {}, {}* {}",
                            value,
                            llvm_type(ty),
                            llvm_type(ty),
                            out_slot
                        ));
                        let width = integer_width_bits(ty).unwrap_or(64);
                        if width > 32 {
                            self.out.push(format!(
                                "  {} = trunc {} {} to i32",
                                c,
                                llvm_type(ty),
                                value
                            ));
                        } else if width < 32 {
                            let cast = if is_unsigned_integer_type(ty) {
                                "zext"
                            } else {
                                "sext"
                            };
                            self.out.push(format!(
                                "  {} = {} {} {} to i32",
                                c,
                                cast,
                                llvm_type(ty),
                                value
                            ));
                        } else {
                            self.out.push(format!("  {} = add i32 {}, 0", c, value));
                        }
                        self.out.push(format!("  ret i32 {}", c));
                    }
                    LType::Bool => {
                        let out_slot = self.new_temp();
                        self.out.push(format!("  {} = alloca i1", out_slot));
                        let out_raw = self.new_temp();
                        self.out
                            .push(format!("  {} = bitcast i1* {} to i8*", out_raw, out_slot));
                        let drive_rc = self.new_temp();
                        self.out.push(format!(
                            "  {} = call i64 @aic_rt_async_drive(i8* {}, i8* {}, i8* {})",
                            drive_rc, frame, poll, out_raw
                        ));
                        let _ = drive_rc;
                        self.out.push(unwind::disown(&async_reg));
                        self.out.push(format!(
                            "  call void @aic_rt_async_drop(i8* {}, i8* {})",
                            frame, drop_fn
                        ));
                        let value = self.new_temp();
                        let c = self.new_temp();
                        self.out
                            .push(format!("  {} = load i1, i1* {}", value, out_slot));
                        self.out.push(format!("  {} = zext i1 {} to i32", c, value));
                        self.out.push(format!("  ret i32 {}", c));
                    }
                    LType::Unit => {
                        let drive_rc = self.new_temp();
                        self.out.push(format!(
                            "  {} = call i64 @aic_rt_async_drive(i8* {}, i8* {}, i8* null)",
                            drive_rc, frame, poll
                        ));
                        let _ = drive_rc;
                        self.out.push(unwind::disown(&async_reg));
                        self.out.push(format!(
                            "  call void @aic_rt_async_drop(i8* {}, i8* {})",
                            frame, drop_fn
                        ));
                        self.out.push("  ret i32 0".to_string());
                    }
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            "E5020",
                            "async main must return Async[Int], Async[Bool], or Async[()]",
                            self.file,
                            crate::span::Span::new(0, 0),
                        ));
                        self.out.push("  ret i32 1".to_string());
                    }
                }
            }
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    "E5020",
                    "main must return Int, Bool, or () in MVP backend",
                    self.file,
                    crate::span::Span::new(0, 0),
                ));
                self.out.push("  ret i32 1".to_string());
            }
        }
        self.out.push("}".to_string());
        self.out.push(String::new());
    }

    pub(super) fn async_await_storage_ty(&self) -> LType {
        LType::from(StructLayoutType {
            llvm: Default::default(),
            drop_flag: false,
            repr: "__AsyncAwaitStorage".to_string(),
            fields: vec![
                StructFieldType {
                    name: "w0".to_string(),
                    ty: LType::Int,
                },
                StructFieldType {
                    name: "w1".to_string(),
                    ty: LType::Int,
                },
                StructFieldType {
                    name: "w2".to_string(),
                    ty: LType::Int,
                },
                StructFieldType {
                    name: "w3".to_string(),
                    ty: LType::Int,
                },
            ],
        })
    }

    fn collect_async_locals_in_block(
        &mut self,
        block: &ir::Block,
        locals: &mut Vec<(ir::SymbolId, String, LType)>,
    ) -> Option<()> {
        for stmt in &block.stmts {
            match stmt {
                ir::Stmt::Let {
                    symbol,
                    name,
                    ty,
                    span,
                    expr,
                    ..
                } => {
                    // `let _` has no slot, so the frame keeps nothing for it.
                    if name == DISCARD_BINDING {
                        self.collect_async_locals_in_expr(expr, locals)?;
                        continue;
                    }
                    let Some(ty_id) = ty else {
                        self.diagnostics.push(Diagnostic::error(
                            "E5020",
                            format!(
                                "async lowering requires a concrete local type for '{}'",
                                name
                            ),
                            self.file,
                            *span,
                        ));
                        return None;
                    };
                    let local_ty = self.type_from_id(*ty_id, *span)?;
                    locals.push((*symbol, name.clone(), local_ty));
                    self.collect_async_locals_in_expr(expr, locals)?;
                }
                ir::Stmt::Assign { expr, .. }
                | ir::Stmt::Expr { expr, .. }
                | ir::Stmt::Assert { expr, .. } => {
                    self.collect_async_locals_in_expr(expr, locals)?;
                }
                ir::Stmt::Return { expr, .. } => {
                    if let Some(expr) = expr {
                        self.collect_async_locals_in_expr(expr, locals)?;
                    }
                }
            }
        }
        if let Some(tail) = &block.tail {
            self.collect_async_locals_in_expr(tail, locals)?;
        }
        Some(())
    }

    fn collect_async_locals_in_expr(
        &mut self,
        expr: &ir::Expr,
        locals: &mut Vec<(ir::SymbolId, String, LType)>,
    ) -> Option<()> {
        match &expr.kind {
            ir::ExprKind::Call { callee, args, .. } => {
                self.collect_async_locals_in_expr(callee, locals)?;
                for arg in args {
                    self.collect_async_locals_in_expr(arg, locals)?;
                }
            }
            ir::ExprKind::Unary { expr: inner, .. }
            | ir::ExprKind::Borrow { expr: inner, .. }
            | ir::ExprKind::Await { expr: inner }
            | ir::ExprKind::Try { expr: inner } => {
                self.collect_async_locals_in_expr(inner, locals)?;
            }
            ir::ExprKind::Binary { lhs, rhs, .. } => {
                self.collect_async_locals_in_expr(lhs, locals)?;
                self.collect_async_locals_in_expr(rhs, locals)?;
            }
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.collect_async_locals_in_expr(cond, locals)?;
                self.collect_async_locals_in_block(then_block, locals)?;
                self.collect_async_locals_in_block(else_block, locals)?;
            }
            ir::ExprKind::While { cond, body, .. } => {
                self.collect_async_locals_in_expr(cond, locals)?;
                self.collect_async_locals_in_block(body, locals)?;
            }
            ir::ExprKind::Loop { body, .. }
            | ir::ExprKind::UnsafeBlock { block: body }
            | ir::ExprKind::Block { block: body } => {
                self.collect_async_locals_in_block(body, locals)?;
            }
            ir::ExprKind::Break { expr, .. } | ir::ExprKind::Return { expr } => {
                if let Some(expr) = expr {
                    self.collect_async_locals_in_expr(expr, locals)?;
                }
            }
            ir::ExprKind::Match { expr, arms } => {
                self.collect_async_locals_in_expr(expr, locals)?;
                for arm in arms {
                    if let Some(guard) = &arm.guard {
                        self.collect_async_locals_in_expr(guard, locals)?;
                    }
                    self.collect_async_locals_in_expr(&arm.body, locals)?;
                }
            }
            ir::ExprKind::StructInit { fields, .. } => {
                for (_, value, _) in fields {
                    self.collect_async_locals_in_expr(value, locals)?;
                }
            }
            ir::ExprKind::FieldAccess { base, .. } => {
                self.collect_async_locals_in_expr(base, locals)?;
            }
            ir::ExprKind::Closure { .. }
            | ir::ExprKind::Var(_)
            | ir::ExprKind::Int(_, ..)
            | ir::ExprKind::Float(_, ..)
            | ir::ExprKind::Bool(_)
            | ir::ExprKind::Char(_)
            | ir::ExprKind::String(_)
            | ir::ExprKind::TemplateLiteral { .. }
            | ir::ExprKind::Unit
            | ir::ExprKind::Continue { .. } => {}
        }
        Some(())
    }

    fn build_async_frame_plan(
        &mut self,
        func: &ir::Function,
        sig: &FnSig,
        frame_repr: &str,
    ) -> Option<AsyncFramePlan> {
        let mut fields = Vec::new();
        fields.push(StructFieldType {
            name: "state".to_string(),
            ty: LType::Int32,
        });
        fields.push(StructFieldType {
            name: "await_slot".to_string(),
            ty: self.async_await_storage_ty(),
        });

        let mut param_indices = Vec::with_capacity(sig.params.len());
        for (idx, ty) in sig.params.iter().enumerate() {
            param_indices.push(fields.len());
            fields.push(StructFieldType {
                name: format!("arg{idx}"),
                ty: ty.clone(),
            });
        }

        let mut collected_locals = Vec::new();
        self.collect_async_locals_in_block(&func.body, &mut collected_locals)?;
        let mut local_indices = BTreeMap::new();
        let mut local_types = BTreeMap::new();
        for (symbol, name, ty) in collected_locals {
            let field_index = fields.len();
            fields.push(StructFieldType {
                name: format!("{}_{}", name, symbol.0),
                ty: ty.clone(),
            });
            local_indices.insert(symbol, field_index);
            local_types.insert(symbol, ty);
        }

        let frame_ty = LType::from(StructLayoutType {
            llvm: Default::default(),
            drop_flag: false,
            repr: frame_repr.to_string(),
            fields,
        });
        // The last field holds the temporaries. The poll function finds out
        // which ones it needs, so the field has a named type defined later.
        let spill_llvm = format!("%aic.async.spill.{}", frame_repr.trim_start_matches('_'));
        let LType::Struct(frame_layout) = &frame_ty else {
            return None;
        };
        let spill_index = frame_layout.fields.len();
        let mut frame_fields = frame_layout
            .fields
            .iter()
            .map(|field| llvm_slot_type(&field.ty))
            .collect::<Vec<_>>();
        frame_fields.push(spill_llvm.clone());
        let frame_llvm = format!("{{ {} }}", frame_fields.join(", "));
        Some(AsyncFramePlan {
            frame_llvm,
            spill_llvm,
            spill_index,
            state_index: 0,
            await_storage_index: 1,
            param_indices,
            local_indices,
            local_types,
        })
    }

    fn emit_async_frame_field_ptr(
        &mut self,
        frame_llvm: &str,
        frame_ptr: &str,
        field_index: usize,
        fctx: &mut FnCtx,
    ) -> String {
        let ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {} = getelementptr inbounds {}, {}* {}, i32 0, i32 {}",
            ptr, frame_llvm, frame_llvm, frame_ptr, field_index
        ));
        ptr
    }

    fn emit_async_poll_return(&mut self, value: Value, span: crate::span::Span, fctx: &mut FnCtx) {
        let Some(state_ptr) = fctx
            .async_poll_ctx
            .as_ref()
            .map(|async_ctx| async_ctx.state_ptr.clone())
        else {
            return;
        };
        let ret_ty = fctx.ret_ty.clone();
        let Some(value) = self.coerce_value_to_expected(value, &ret_ty, span, fctx) else {
            fctx.lines.push("  ret i64 4".to_string());
            fctx.terminated = true;
            return;
        };
        if ret_ty != LType::Unit {
            let out_typed = self.new_temp();
            fctx.lines.push(format!(
                "  {} = bitcast i8* %out_raw to {}*",
                out_typed,
                llvm_type(&ret_ty)
            ));
            fctx.lines.push(format!(
                "  store {} {}, {}* {}",
                llvm_type(&ret_ty),
                coerce_repr(&value, &ret_ty),
                llvm_type(&ret_ty),
                out_typed
            ));
        }
        fctx.lines
            .push(format!("  store i32 -1, i32* {}", state_ptr));
        fctx.lines.push("  ret i64 0".to_string());
        fctx.terminated = true;
    }

    fn emit_async_dispatch_lines(&self, async_ctx: &AsyncPollCtx) -> Vec<String> {
        let mut lines = vec![format!(
            "  %async_state = load i32, i32* {}",
            async_ctx.state_ptr
        )];
        let mut cases = vec![
            format!("    i32 -1, label %{}", async_ctx.completed_label),
            format!("    i32 0, label %{}", async_ctx.state_labels[0].1),
        ];
        cases.extend(
            async_ctx
                .pending_states
                .iter()
                .map(|state| format!("    i32 {}, label %{}", state.state_id, state.label)),
        );
        lines.push(format!(
            "  switch i32 %async_state, label %{} [",
            async_ctx.invalid_label
        ));
        lines.extend(cases);
        lines.push("  ]".to_string());
        lines
    }

    fn register_async_pending_state(
        &mut self,
        kind: AsyncPendingKind,
        fctx: &mut FnCtx,
    ) -> Option<(i32, String)> {
        let label = self.new_label("async_resume");
        let async_ctx = fctx.async_poll_ctx.as_mut()?;
        let state_id = async_ctx.next_state_id;
        async_ctx.next_state_id += 1;
        async_ctx.state_labels.push((state_id, label.clone()));
        async_ctx.pending_states.push(AsyncPendingState {
            state_id,
            label: label.clone(),
            kind,
        });
        Some((state_id, label))
    }

    fn async_storage_ptr_for_type(&mut self, ty: &LType, fctx: &mut FnCtx) -> Option<String> {
        let async_ctx = fctx.async_poll_ctx.as_ref()?;
        let ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {} = bitcast {}* {} to {}*",
            ptr,
            llvm_type(&self.async_await_storage_ty()),
            async_ctx.await_storage_ptr,
            llvm_type(ty)
        ));
        Some(ptr)
    }

    /// The backstop for a `let` initializer that code generation could not
    /// lower and did not report.
    pub(super) fn report_unlowered_let_initializer(&mut self, name: &str, span: crate::span::Span) {
        self.diagnostics.push(
            Diagnostic::error(
                "E5038",
                format!("code generation could not lower the initializer of `let {name}`"),
                self.file,
                span,
            )
            .with_help(
                "this is a compiler bug: the checker accepted the binding; report it with this program",
            ),
        );
    }

    /// Notes the code `llvm_name` for `func`, and its entry in the debug information.
    fn scope_of_function(&mut self, func: &ir::Function, llvm_name: &str) -> Option<usize> {
        let instance = Instance {
            function: func.symbol,
            type_arguments: self.active_type_bindings.clone().unwrap_or_default(),
        };
        self.instances.insert(llvm_name.to_string(), instance);
        self.debug_scope(&func.name, llvm_name, func.span)
    }

    /// Reads the files with a text in `sources` from there.
    pub(super) fn use_sources(&mut self, sources: &Sources) {
        if let Some(debug) = &mut self.debug {
            debug.use_sources(sources);
        }
    }

    /// The entry of a function in the debug information.
    fn debug_scope(&mut self, name: &str, symbol: &str, span: crate::span::Span) -> Option<usize> {
        let module = self.current_type_module().map(str::to_string);
        let debug = self.debug.as_mut()?;
        debug.scope(module.as_deref(), name, symbol, span.start)
    }

    /// The code from here on is for the byte `offset` of the file. Returns the
    /// place before, for `FnCtx::set_place` when this code ends.
    pub(super) fn note_place(&self, offset: usize, fctx: &mut FnCtx) -> Option<debug_info::Place> {
        let outer = fctx.debug_place;
        fctx.set_place(self.debug_place(offset, fctx));
        outer
    }

    pub(super) fn gen_block(&mut self, block: &ir::Block, fctx: &mut FnCtx) -> Option<Value> {
        self.gen_block_with_expected_tail(block, None, fctx)
    }

    pub(super) fn gen_block_with_expected_tail(
        &mut self,
        block: &ir::Block,
        expected_tail: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let inherited_tail_return_mode = fctx.tail_return_mode;
        fctx.tail_return_mode = false;
        fctx.vars.push(BTreeMap::new());
        fctx.drop_scopes.push(DropScope {
            lexical_order: lexical_block_drop_order(block),
            ..DropScope::default()
        });

        let mut destructured = Vec::new();
        for (index, stmt) in block.stmts.iter().enumerate() {
            if fctx.terminated {
                break;
            }
            // Temporaries of the statement live until its end.
            self.open_statement(fctx);
            self.note_place(stmt.span().start, fctx);
            let binding = self.gen_stmt(block, index, fctx);
            if let Some(slot) = binding.as_ref().and_then(|binding| binding.slot.as_ref()) {
                self.note_owned_binding(&slot.ty, &slot.ptr, fctx);
            }
            self.close_region(None, fctx);
            if let Some(binding) = binding {
                if crate::parser::is_destructured_temporary(&binding.name) {
                    destructured.push(binding.symbol);
                }
                self.bind_let_local(binding, fctx);
            }
            if !fctx.terminated && !block.stmts.get(index + 1).is_some_and(reads_destructured) {
                for symbol in std::mem::take(&mut destructured).into_iter().rev() {
                    self.release_destructured_temporary(symbol, fctx);
                }
            }
        }

        self.open_statement(fctx);
        let tail = if !fctx.terminated {
            if let Some(expr) = &block.tail {
                let previous_tail_mode = fctx.tail_return_mode;
                fctx.tail_return_mode = inherited_tail_return_mode;
                let tail = if inherited_tail_return_mode
                    && self.try_emit_musttail_tail_expr_return(expr, fctx)
                {
                    None
                } else {
                    self.gen_expr_with_expected(expr, expected_tail, fctx)
                };
                fctx.tail_return_mode = previous_tail_mode;
                tail
            } else {
                Some(Value {
                    ty: LType::Unit,
                    repr: None,
                })
            }
        } else {
            None
        };

        // A debugger shows the end of the block for what it releases.
        self.note_place(block.span.end.saturating_sub(1), fctx);
        // The block's result outlives its temporaries and locals. A value with
        // an owner outside of the block stays there.
        let mut is_owned = false;
        let tail = self.close_scope_of_tail(tail, &mut is_owned, fctx);
        let tail = self.close_scope_of_tail(tail, &mut is_owned, fctx);
        fctx.vars.pop();
        fctx.tail_return_mode = inherited_tail_return_mode;
        if !is_owned {
            return tail;
        }
        tail.map(|value| self.temp_value(value, fctx))
    }

    /// Lowers one statement. A `let` returns the local it creates, which the
    /// block registers once the temporaries of the statement are released.
    fn gen_stmt(
        &mut self,
        block: &ir::Block,
        index: usize,
        fctx: &mut FnCtx,
    ) -> Option<LetBinding> {
        match &block.stmts[index] {
            ir::Stmt::Let {
                symbol,
                name,
                mutable,
                ty,
                expr,
                span,
                ..
            } => {
                let expected = if let Some(ty) = ty {
                    self.type_from_id(*ty, *span)
                } else {
                    None
                };
                if let Some(binding) = self.gen_vec_loop_start(*symbol, name, expr, fctx) {
                    return binding;
                }
                let discarded = name == DISCARD_BINDING;
                let diagnostics_before = self.diagnostics.len();
                let outer = self.open_named_reads(*symbol, expr, fctx);
                let value = self.gen_expr_with_expected(expr, expected.as_ref(), fctx);
                self.close_named_reads(*symbol, outer, fctx);
                let Some(value) = value else {
                    if fctx.terminated {
                        return None;
                    }
                    // An initializer that stops without a diagnostic of its own
                    // would otherwise drop the binding, or store a default value,
                    // with nothing reported (#507).
                    if self.diagnostics.len() == diagnostics_before {
                        self.report_unlowered_let_initializer(name, *span);
                    }
                    // Preserve the local slot shape after a failed initializer so
                    // later statements do not cascade into unrelated unknown-local
                    // diagnostics while backend errors are already being reported.
                    if let Some(expected) = expected.clone().filter(|_| !discarded) {
                        let ptr = self.let_slot(*symbol, &expected, fctx);
                        fctx.lines.push(format!(
                            "  store {} {}, {}* {}",
                            llvm_slot_type(&expected),
                            slot_default_value(&expected),
                            llvm_slot_type(&expected),
                            ptr
                        ));
                        return Some(LetBinding::new(*symbol, name, expected, ptr));
                    }
                    return None;
                };
                let is_step = generator_borrow::is_vec_loop_step(&value.ty);
                let expected = expected.filter(|_| !is_step);
                let expected = expected.unwrap_or_else(|| value.ty.clone());
                let value = match &expected {
                    LType::DynTrait(trait_name)
                        if self.can_borrow_receiver(block, index, trait_name, &value.ty, fctx) =>
                    {
                        self.make_dyn_value(value, trait_name, *span, true, fctx)?
                    }
                    _ => self.coerce_value_to_expected(value, &expected, *span, fctx)?,
                };
                if value.ty != expected {
                    self.diagnostics.push(Diagnostic::error(
                        "E5007",
                        format!(
                            "let codegen type mismatch for '{}': expected '{}', found '{}'",
                            name,
                            render_type(&expected),
                            render_type(&value.ty)
                        ),
                        self.file,
                        *span,
                    ));
                }
                if discarded {
                    // A named value stays where it is, and a new one ends with
                    // the statement.
                    return None;
                }
                let can_borrow = self.last_uses.borrows().lets.contains(symbol);
                if self.borrows_value(can_borrow, &value.ty) && self.type_is_counted_data(&value.ty)
                {
                    // The name outlives this statement.
                    let block = fctx.drop_scopes.len().saturating_sub(2);
                    if let Some(local) = self.borrow_as_local(&value, block, fctx) {
                        return Some(LetBinding {
                            symbol: *symbol,
                            name: name.to_string(),
                            local,
                            slot: None,
                        });
                    }
                }
                let value = self.own_value(value, fctx);
                let ptr = if is_step {
                    // The frame of an `async` function has no room for it.
                    self.alloc_binding_slot(&expected, fctx)
                } else {
                    self.let_slot(*symbol, &expected, fctx)
                };
                let repr = if expected == LType::Unit {
                    slot_default_value(&expected)
                } else {
                    coerce_repr(&value, &expected)
                };
                fctx.lines.push(format!(
                    "  store {} {}, {}* {}",
                    llvm_slot_type(&expected),
                    repr,
                    llvm_slot_type(&expected),
                    ptr
                ));
                if matches!(expected, LType::Ref { .. }) {
                    self.note_reference(&ptr, Some(&value), fctx);
                } else if !*mutable {
                    self.record_let_range(&ptr, expr, &expected, fctx);
                }
                let mut binding = LetBinding::new(*symbol, name, expected, ptr);
                if !*mutable && fctx.mem.literals.contains(&repr) {
                    // Nobody counts it, so there is nothing to release.
                    binding.slot = None;
                }
                return Some(binding);
            }
            ir::Stmt::Assign {
                target,
                path,
                op,
                expr,
                span,
            } => {
                if !path.is_empty() || op.is_some() {
                    self.gen_place_assign(target, path, *op, expr, *span, fctx);
                    return None;
                }
                let Some(local) = find_local(&fctx.vars, target) else {
                    self.diagnostics.push(Diagnostic::error(
                        "E5001",
                        format!(
                            "unknown local variable '{}' during assignment codegen",
                            target
                        ),
                        self.file,
                        *span,
                    ));
                    return None;
                };
                if fctx.mem.vec_views.contains(&local.ptr) {
                    // The step of the loop already moved the view on.
                    return None;
                }
                let local_ty = local.ty.clone();
                let Some(value) = self.gen_expr_with_expected(expr, Some(&local_ty), fctx) else {
                    return None;
                };
                let Some(value) = self.coerce_value_to_expected(value, &local.ty, *span, fctx)
                else {
                    return None;
                };
                if value.ty != local.ty {
                    self.diagnostics.push(Diagnostic::error(
                        "E5007",
                        format!(
                            "assignment codegen type mismatch for '{}': expected '{}', found '{}'",
                            target,
                            render_type(&local.ty),
                            render_type(&value.ty)
                        ),
                        self.file,
                        *span,
                    ));
                }
                let value = self.own_value(value, fctx);
                self.assign_local(&local, &value, fctx);
                if matches!(local.ty, LType::Ref { .. }) {
                    self.note_reference(&local.ptr, Some(&value), fctx);
                }
            }
            ir::Stmt::Expr { expr, .. } => {
                let _ = self.gen_expr(expr, fctx);
            }
            ir::Stmt::Return { expr, span } => {
                self.gen_return(expr.as_ref(), *span, fctx);
            }
            ir::Stmt::Assert { expr, message, .. } => {
                // What a `requires` clause says holds after its check, not
                // inside of it: `100 / n > 1 && n != 0` divides first.
                let facts = divisor_facts::checks_requires(message).then(|| {
                    (
                        std::mem::take(&mut fctx.divisor_facts),
                        std::mem::take(&mut fctx.range_facts),
                    )
                });
                let cond = self.gen_expr(expr, fctx);
                if let Some((divisor_facts, range_facts)) = facts {
                    fctx.divisor_facts = divisor_facts;
                    fctx.range_facts = range_facts;
                }
                if let Some(cond) = cond {
                    if cond.ty != LType::Bool {
                        self.diagnostics.push(Diagnostic::error(
                            "E5008",
                            "assert lowered with non-bool expression",
                            self.file,
                            expr.span,
                        ));
                        return None;
                    }
                    let cond_repr = cond.repr.unwrap_or_else(|| "0".to_string());
                    let ok_label = self.new_label("assert_ok");
                    let fail_label = self.new_label("assert_fail");
                    fctx.lines.push(format!(
                        "  br i1 {}, label %{}, label %{}",
                        cond_repr, ok_label, fail_label
                    ));
                    fctx.lines.push(format!("{}:", fail_label));
                    let msg = self.string_literal(message, fctx);
                    if let Some((ptr, len, cap)) = self.string_parts(&msg, expr.span, fctx) {
                        let check = (expr.span, CheckOf::clause(message));
                        self.emit_panic_call(&ptr, &len, &cap, check, fctx);
                    }
                    fctx.lines.push("  unreachable".to_string());
                    fctx.lines.push(format!("{}:", ok_label));
                    fctx.current_label = ok_label;
                }
            }
        }
        None
    }

    /// The slot of the `let` local `symbol`: its frame slot in an `async`
    /// function, a stack slot otherwise.
    pub(super) fn let_slot(
        &mut self,
        symbol: ir::SymbolId,
        ty: &LType,
        fctx: &mut FnCtx,
    ) -> String {
        if let Some(ptr) = fctx
            .async_poll_ctx
            .as_ref()
            .and_then(|async_ctx| async_ctx.local_ptrs.get(&symbol).cloned())
        {
            return ptr;
        }
        let ptr = self.new_temp();
        fctx.lines
            .push(format!("  {} = alloca {}", ptr, llvm_slot_type(ty)));
        ptr
    }

    /// Releases the value of `let (a, _) = pair;` once its parts are bound:
    /// what `_` skips ends with the statement.
    fn release_destructured_temporary(&mut self, symbol: ir::SymbolId, fctx: &mut FnCtx) {
        let Some(scope) = fctx.drop_scopes.last_mut() else {
            return;
        };
        if let Some(slot) = scope.locals.remove(&symbol) {
            self.emit_local_release(&slot, fctx);
        }
    }

    fn bind_let_local(&mut self, binding: LetBinding, fctx: &mut FnCtx) {
        if let Some(slot) = binding.slot.as_ref() {
            if crate::parser::is_destructured_temporary(&binding.name) {
                fctx.mem.destructured.insert(slot.ptr.clone());
            }
        }
        fctx.vars
            .last_mut()
            .expect("scope")
            .insert(binding.name.clone(), binding.local);
        self.note_variable(&binding.name, None, fctx);
        if let (Some(scope), Some(slot)) = (fctx.drop_scopes.last_mut(), binding.slot) {
            scope.locals.insert(binding.symbol, slot);
        }
    }

    pub(super) fn emit_scope_drops_to_depth(&mut self, min_depth: usize, fctx: &mut FnCtx) {
        let start = min_depth.min(fctx.drop_scopes.len());
        for scope_index in (start..fctx.drop_scopes.len()).rev() {
            self.emit_scope_drops_at(scope_index, fctx);
        }
    }

    pub(super) fn emit_scope_drops_at(&mut self, scope_index: usize, fctx: &mut FnCtx) {
        let Some(scope) = fctx.drop_scopes.get(scope_index).cloned() else {
            return;
        };
        self.emit_temp_releases(&scope.temps, fctx);
        for symbol in scope.lexical_order.iter().rev() {
            if let Some(local) = scope.locals.get(symbol) {
                self.emit_local_release(local, fctx);
            }
        }
        for binding in scope.bindings.iter().rev() {
            self.emit_local_release(binding, fctx);
        }
    }

    /// The poll function, the drop function and the frame's routines of a future
    /// that is ready from the start.
    fn ensure_async_ready_helpers(&mut self, inner_ty: &LType) -> (String, String, String) {
        let key = render_type(inner_ty);
        if let Some(existing) = self.async_ready_helpers.get(&key) {
            return existing.clone();
        }

        self.extern_decls
            .insert("declare void @aic_rt_heap_free(i8*)".to_string());

        let suffix = self.async_counter;
        self.async_counter += 1;
        let poll_name = format!("__aic_async_ready_poll_{suffix}");
        let drop_name = format!("__aic_async_ready_drop_{suffix}");
        let frame_ty = if *inner_ty == LType::Unit {
            "{ i1 }".to_string()
        } else {
            format!("{{ i1, {} }}", llvm_type(inner_ty))
        };

        let mut poll_lines = vec![
            format!("define i64 @{}(i8* %frame_raw, i8* %out_raw) {{", poll_name),
            "entry:".to_string(),
            format!("  %frame = bitcast i8* %frame_raw to {}*", frame_ty),
            format!("  %loaded = load {}, {}* %frame", frame_ty, frame_ty),
            format!("  %consumed = extractvalue {} %loaded, 0", frame_ty),
            "  %was_ready = xor i1 %consumed, true".to_string(),
            "  br i1 %was_ready, label %mark_ready, label %done".to_string(),
            "mark_ready:".to_string(),
        ];
        if *inner_ty != LType::Unit {
            poll_lines.push(format!("  %payload = extractvalue {} %loaded, 1", frame_ty));
            poll_lines.push(format!(
                "  %out_typed = bitcast i8* %out_raw to {}*",
                llvm_type(inner_ty)
            ));
            poll_lines.push(format!(
                "  store {} %payload, {}* %out_typed",
                llvm_type(inner_ty),
                llvm_type(inner_ty)
            ));
        }
        poll_lines.push(format!(
            "  %updated = insertvalue {} %loaded, i1 1, 0",
            frame_ty
        ));
        poll_lines.push(format!(
            "  store {} %updated, {}* %frame",
            frame_ty, frame_ty
        ));
        poll_lines.push("  br label %done".to_string());
        poll_lines.push("done:".to_string());
        poll_lines.push("  ret i64 0".to_string());
        poll_lines.push("}".to_string());

        let mut drop_lines = vec![
            format!("define void @{}(i8* %frame_raw) {{", drop_name),
            "entry:".to_string(),
            format!("  %frame = bitcast i8* %frame_raw to {}*", frame_ty),
            format!("  %loaded = load {}, {}* %frame", frame_ty, frame_ty),
        ];
        if self.type_has_shared(inner_ty) {
            drop_lines.push(format!(
                "  %consumed = extractvalue {} %loaded, 0",
                frame_ty
            ));
            drop_lines
                .push("  br i1 %consumed, label %free_frame, label %drop_payload".to_string());
            drop_lines.push("drop_payload:".to_string());
            drop_lines.push(format!("  %payload = extractvalue {} %loaded, 1", frame_ty));
            drop_lines.push(format!("  %payload_slot = alloca {}", llvm_type(inner_ty)));
            drop_lines.push(format!(
                "  store {} %payload, {}* %payload_slot",
                llvm_type(inner_ty),
                llvm_type(inner_ty)
            ));
            let mut helper_ctx = FnCtx {
                lines: Vec::new(),
                vars: Vec::new(),
                drop_scopes: Vec::new(),
                terminated: false,
                current_label: "drop_payload".to_string(),
                ret_ty: LType::Unit,
                async_inner_ret: None,
                debug_scope: None,
                debug_place: None,
                loop_stack: Vec::new(),
                current_fn_llvm_name: drop_name.clone(),
                current_fn_sig: FnSig {
                    is_extern: false,
                    extern_symbol: None,
                    extern_abi: None,
                    is_intrinsic: false,
                    intrinsic_abi: None,
                    params: vec![LType::Async(Box::new(inner_ty.clone()))],
                    ret: LType::Unit,
                },
                tail_return_mode: false,
                async_poll_ctx: None,
                divisor_facts: BTreeMap::new(),
                range_facts: BTreeMap::new(),
                local_ranges: BTreeMap::new(),
                mem: Default::default(),
            };
            let slot = DropSlot {
                ty: inner_ty.clone(),
                ptr: "%payload_slot".to_string(),
            };
            self.emit_local_release(&slot, &mut helper_ctx);
            drop_lines.push(own_async_frame());
            drop_lines.extend(helper_ctx.lines);
            drop_lines.push(unwind::disown(ASYNC_FRAME));
            drop_lines.push("  br label %free_frame".to_string());
            drop_lines.push("free_frame:".to_string());
        }
        drop_lines.push("  call void @aic_rt_heap_free(i8* %frame_raw)".to_string());
        drop_lines.push("  ret void".to_string());
        drop_lines.push("}".to_string());

        self.deferred_fn_defs.push(poll_lines);
        self.deferred_fn_defs.push(drop_lines);
        let frame_ops = self.async_ready_frame_ops(suffix, inner_ty, &frame_ty);
        let helpers = (poll_name, drop_name, frame_ops);
        self.async_ready_helpers.insert(key, helpers.clone());
        helpers
    }

    pub(super) fn build_ready_async_value(
        &mut self,
        value: Value,
        inner_ty: &LType,
        fctx: &mut FnCtx,
    ) -> Value {
        self.extern_decls
            .insert("declare i8* @aic_rt_box_alloc(i64, i8*)".to_string());
        let (poll_name, drop_name, frame_ops) = self.ensure_async_ready_helpers(inner_ty);
        let async_ty = LType::Async(Box::new(inner_ty.clone()));
        let frame_ty = if *inner_ty == LType::Unit {
            "{ i1 }".to_string()
        } else {
            format!("{{ i1, {} }}", llvm_type(inner_ty))
        };
        let frame_size_ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {} = getelementptr inbounds {}, {}* null, i32 1",
            frame_size_ptr, frame_ty, frame_ty
        ));
        let frame_size = self.new_temp();
        fctx.lines.push(format!(
            "  {} = ptrtoint {}* {} to i64",
            frame_size, frame_ty, frame_size_ptr
        ));
        let frame_raw = self.new_temp();
        fctx.lines.push(format!(
            "  {} = call i8* @aic_rt_box_alloc(i64 {}, i8* {})",
            frame_raw, frame_size, frame_ops
        ));
        let frame_ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {} = bitcast i8* {} to {}*",
            frame_ptr, frame_raw, frame_ty
        ));

        let frame_value = if *inner_ty == LType::Unit {
            let ready = self.new_temp();
            fctx.lines.push(format!(
                "  {} = insertvalue {} undef, i1 0, 0",
                ready, frame_ty
            ));
            ready
        } else {
            let ready = self.new_temp();
            fctx.lines.push(format!(
                "  {} = insertvalue {} undef, i1 0, 0",
                ready, frame_ty
            ));
            let with_payload = self.new_temp();
            fctx.lines.push(format!(
                "  {} = insertvalue {} {}, {} {}, 1",
                with_payload,
                frame_ty,
                ready,
                llvm_type(inner_ty),
                coerce_repr(&value, inner_ty)
            ));
            with_payload
        };
        fctx.lines.push(format!(
            "  store {} {}, {}* {}",
            frame_ty, frame_value, frame_ty, frame_ptr
        ));

        let with_frame = self.new_temp();
        fctx.lines.push(format!(
            "  {} = insertvalue {} undef, i8* {}, 0",
            with_frame,
            llvm_type(&async_ty),
            frame_raw
        ));
        let with_poll = self.new_temp();
        fctx.lines.push(format!(
            "  {} = insertvalue {} {}, i8* bitcast (i64 (i8*, i8*)* @{} to i8*), 1",
            with_poll,
            llvm_type(&async_ty),
            with_frame,
            poll_name
        ));
        let repr = self.new_temp();
        fctx.lines.push(format!(
            "  {} = insertvalue {} {}, i8* bitcast (void (i8*)* @{} to i8*), 2",
            repr,
            llvm_type(&async_ty),
            with_poll,
            drop_name
        ));

        Value {
            ty: async_ty,
            repr: Some(repr),
        }
    }

    pub(super) fn load_boxed_runtime_value(
        &mut self,
        value_ty: &LType,
        boxed_value: &str,
        label_prefix: &str,
        _span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if *value_ty == LType::Unit {
            return Some(Value {
                ty: LType::Unit,
                repr: None,
            });
        }

        self.extern_decls
            .insert("declare void @aic_rt_heap_free(i8*)".to_string());
        let value_llvm = llvm_type(value_ty);
        let value_stack = self.new_temp();
        fctx.lines
            .push(format!("  {} = alloca {}", value_stack, value_llvm));
        fctx.lines.push(format!(
            "  store {} {}, {}* {}",
            value_llvm,
            default_value(value_ty),
            value_llvm,
            value_stack
        ));

        let has_ptr = self.new_temp();
        fctx.lines
            .push(format!("  {} = icmp ne i64 {}, 0", has_ptr, boxed_value));
        let load_label = self.new_label(&format!("{label_prefix}_load"));
        let cont_label = self.new_label(&format!("{label_prefix}_cont"));
        fctx.lines.push(format!(
            "  br i1 {}, label %{}, label %{}",
            has_ptr, load_label, cont_label
        ));
        fctx.lines.push(format!("{}:", load_label));
        let out_ptr_i8 = self.new_temp();
        fctx.lines.push(format!(
            "  {} = inttoptr i64 {} to i8*",
            out_ptr_i8, boxed_value
        ));
        let typed_ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {} = bitcast i8* {} to {}*",
            typed_ptr, out_ptr_i8, value_llvm
        ));
        let loaded_value = self.new_temp();
        fctx.lines.push(format!(
            "  {} = load {}, {}* {}",
            loaded_value, value_llvm, value_llvm, typed_ptr
        ));
        fctx.lines.push(format!(
            "  store {} {}, {}* {}",
            value_llvm, loaded_value, value_llvm, value_stack
        ));
        fctx.lines
            .push(format!("  call void @aic_rt_heap_free(i8* {})", out_ptr_i8));
        fctx.lines.push(format!("  br label %{}", cont_label));
        fctx.lines.push(format!("{}:", cont_label));
        let final_value = self.new_temp();
        fctx.lines.push(format!(
            "  {} = load {}, {}* {}",
            final_value, value_llvm, value_llvm, value_stack
        ));
        Some(Value {
            ty: value_ty.clone(),
            repr: Some(final_value),
        })
    }

    pub(super) fn classify_await_submit_result(
        &mut self,
        ty: &LType,
        span: crate::span::Span,
    ) -> Option<(usize, usize, LType, LType, LType, String, String)> {
        let LType::Enum(layout) = ty else {
            return None;
        };
        if base_type_name(&layout.repr) != "Result" {
            return None;
        }
        let ok_idx = layout
            .variants
            .iter()
            .position(|variant| variant.name == "Ok")?;
        let err_idx = layout
            .variants
            .iter()
            .position(|variant| variant.name == "Err")?;
        let ok_payload_ty = layout.variants.get(ok_idx)?.payload.clone()?;
        let err_payload_ty = layout.variants.get(err_idx)?.payload.clone()?;
        let LType::Enum(err_layout) = &err_payload_ty else {
            return None;
        };
        let err_name = method_base_name(base_type_name(&err_layout.repr));
        let LType::Struct(op_layout) = &ok_payload_ty else {
            return None;
        };
        let op_name = method_base_name(base_type_name(&op_layout.repr));
        let output_ty = match (op_name, err_name) {
            ("AsyncAcceptOp", "NetError") => {
                self.parse_type_repr("Result[TcpStream, NetError]", span)?
            }
            ("AsyncIntOp", "NetError") => self.parse_type_repr("Result[Int, NetError]", span)?,
            ("AsyncStringOp", "NetError") => {
                self.parse_type_repr("Result[Bytes, NetError]", span)?
            }
            ("AsyncIntOp", "TlsError") => self.parse_type_repr("Result[Int, TlsError]", span)?,
            ("AsyncStringOp", "TlsError") => {
                self.parse_type_repr("Result[Bytes, TlsError]", span)?
            }
            ("AsyncFsBoolOp", "FsError") => self.parse_type_repr("Result[Bool, FsError]", span)?,
            ("AsyncFsTextOp", "FsError") => {
                self.parse_type_repr("Result[String, FsError]", span)?
            }
            ("AsyncFsBytesOp", "FsError") => {
                self.parse_type_repr("Result[Bytes, FsError]", span)?
            }
            _ => return None,
        };
        let op_name = op_name.to_string();
        let err_name = err_name.to_string();
        Some((
            ok_idx,
            err_idx,
            ok_payload_ty,
            err_payload_ty,
            output_ty,
            op_name,
            err_name,
        ))
    }

    /// The value for the number that an awaited operation of `std.net` gave: the number
    /// itself, or the stream that it is the handle of.
    fn awaited_number(
        &mut self,
        ty: &LType,
        number: String,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let number = Value {
            ty: LType::Int,
            repr: Some(number),
        };
        match ty {
            LType::Struct(stream) => self.build_struct_value(stream, &[number], span, fctx),
            _ => Some(number),
        }
    }

    pub(super) fn gen_await_submit_result(
        &mut self,
        submitted: Value,
        ok_idx: usize,
        err_idx: usize,
        submit_ok_payload_ty: LType,
        submit_err_payload_ty: LType,
        output_ty: LType,
        op_name: String,
        err_name: String,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let submitted_repr = submitted
            .repr
            .clone()
            .unwrap_or_else(|| default_value(&submitted.ty));
        let Some((output_layout, output_ok_ty, output_err_ty, _, output_err_idx)) =
            self.result_layout_parts(&output_ty, span)
        else {
            return None;
        };
        if output_err_ty != submit_err_payload_ty {
            self.diagnostics.push(Diagnostic::error(
                "E5002",
                "await submit bridge requires matching submit error payload type",
                self.file,
                span,
            ));
            return None;
        }

        let out_slot = self.new_temp();
        fctx.lines
            .push(format!("  {} = alloca {}", out_slot, llvm_type(&output_ty)));

        let tag = self.new_temp();
        fctx.lines.push(format!(
            "  {} = extractvalue {} {}, 0",
            tag,
            llvm_type(&submitted.ty),
            submitted_repr
        ));
        let is_ok = self.new_temp();
        fctx.lines
            .push(format!("  {} = icmp eq i32 {}, {}", is_ok, tag, ok_idx));

        let ok_label = self.new_label("await_submit_ok");
        let err_label = self.new_label("await_submit_err");
        let done_label = self.new_label("await_submit_done");
        fctx.lines.push(format!(
            "  br i1 {}, label %{}, label %{}",
            is_ok, ok_label, err_label
        ));

        fctx.lines.push(format!("{}:", err_label));
        let err_payload = self.new_temp();
        fctx.lines.push(format!(
            "  {} = extractvalue {} {}, {}",
            err_payload,
            llvm_type(&submitted.ty),
            submitted_repr,
            err_idx + 1
        ));
        let err_payload = Value {
            ty: submit_err_payload_ty.clone(),
            repr: Some(err_payload),
        };
        let err_payload = self.own_value(err_payload, fctx);
        let err_value = self.build_enum_variant(
            &output_layout,
            output_err_idx,
            Some(err_payload),
            span,
            fctx,
        )?;
        fctx.lines.push(format!(
            "  store {} {}, {}* {}",
            llvm_type(&output_ty),
            err_value
                .repr
                .clone()
                .unwrap_or_else(|| default_value(&output_ty)),
            llvm_type(&output_ty),
            out_slot
        ));
        fctx.lines.push(format!("  br label %{}", done_label));

        fctx.lines.push(format!("{}:", ok_label));
        let op_payload = self.new_temp();
        fctx.lines.push(format!(
            "  {} = extractvalue {} {}, {}",
            op_payload,
            llvm_type(&submitted.ty),
            submitted_repr,
            ok_idx + 1
        ));
        let op_value = Value {
            ty: submit_ok_payload_ty.clone(),
            repr: Some(op_payload),
        };
        let op_handle = self.extract_named_handle_from_value(
            &op_value,
            &op_name,
            "await submit bridge",
            span,
            fctx,
        )?;

        let bridged_result = if matches!(
            (op_name.as_str(), err_name.as_str()),
            ("AsyncStringOp", "NetError") | ("AsyncStringOp", "TlsError")
        ) {
            let out_ptr_slot = self.new_temp();
            fctx.lines.push(format!("  {} = alloca i8*", out_ptr_slot));
            let out_len_slot = self.new_temp();
            fctx.lines.push(format!("  {} = alloca i64", out_len_slot));
            let poll_err = self.new_temp();
            fctx.lines.push(format!(
                "  {} = call i64 @aic_rt_async_poll_string(i64 {}, i8** {}, i64* {})",
                poll_err, op_handle, out_ptr_slot, out_len_slot
            ));
            let out_ptr = self.new_temp();
            fctx.lines
                .push(format!("  {} = load i8*, i8** {}", out_ptr, out_ptr_slot));
            let out_len = self.new_temp();
            fctx.lines
                .push(format!("  {} = load i64, i64* {}", out_len, out_len_slot));
            let data_value = self.build_string_value(&out_ptr, &out_len, &out_len, fctx);
            let payload = if output_ok_ty == LType::String {
                data_value
            } else {
                self.build_bytes_value_from_data(
                    &output_ok_ty,
                    data_value,
                    "await submit bridge",
                    span,
                    fctx,
                )?
            };
            if err_name == "TlsError" {
                self.wrap_tls_result(&output_ty, payload, &poll_err, span, fctx)?
            } else {
                self.wrap_net_result(&output_ty, payload, &poll_err, span, fctx)?
            }
        } else if matches!(
            (op_name.as_str(), err_name.as_str()),
            ("AsyncAcceptOp" | "AsyncIntOp", "NetError") | ("AsyncIntOp", "TlsError")
        ) {
            let out_int_slot = self.new_temp();
            fctx.lines.push(format!("  {} = alloca i64", out_int_slot));
            let poll_err = self.new_temp();
            fctx.lines.push(format!(
                "  {} = call i64 @aic_rt_async_poll_int(i64 {}, i64* {})",
                poll_err, op_handle, out_int_slot
            ));
            let out_int = self.new_temp();
            fctx.lines
                .push(format!("  {} = load i64, i64* {}", out_int, out_int_slot));
            let payload = self.awaited_number(&output_ok_ty, out_int, span, fctx)?;
            if err_name == "TlsError" {
                self.wrap_tls_result(&output_ty, payload, &poll_err, span, fctx)?
            } else {
                self.wrap_net_result(&output_ty, payload, &poll_err, span, fctx)?
            }
        } else {
            let joined_slot = self.new_temp();
            fctx.lines.push(format!("  {} = alloca i64", joined_slot));
            let join_err = self.new_temp();
            fctx.lines.push(format!(
                "  {} = call i64 @aic_rt_conc_join_value(i64 {}, i64* {})",
                join_err, op_handle, joined_slot
            ));
            let joined_value = self.new_temp();
            fctx.lines.push(format!(
                "  {} = load i64, i64* {}",
                joined_value, joined_slot
            ));
            let joined_payload = self.load_boxed_runtime_value(
                &output_ty,
                &joined_value,
                "await_submit_fs",
                span,
                fctx,
            )?;
            let joined_slot_out = self.alloc_entry_slot(&output_ty, fctx);
            let runtime_done = self.new_temp();
            fctx.lines
                .push(format!("  {} = icmp eq i64 {}, 0", runtime_done, join_err));
            let joined_ok_label = self.new_label("await_submit_fs_ok");
            let joined_err_label = self.new_label("await_submit_fs_err");
            let joined_done_label = self.new_label("await_submit_fs_done");
            fctx.lines.push(format!(
                "  br i1 {}, label %{}, label %{}",
                runtime_done, joined_ok_label, joined_err_label
            ));
            fctx.lines.push(format!("{}:", joined_ok_label));
            fctx.lines.push(format!(
                "  store {} {}, {}* {}",
                llvm_type(&output_ty),
                joined_payload
                    .repr
                    .clone()
                    .unwrap_or_else(|| default_value(&output_ty)),
                llvm_type(&output_ty),
                joined_slot_out
            ));
            fctx.lines
                .push(format!("  br label %{}", joined_done_label));
            fctx.lines.push(format!("{}:", joined_err_label));
            let async_err_payload =
                self.build_fs_error_from_concurrency_code(&output_err_ty, &join_err, span, fctx)?;
            let async_err_value = self.build_enum_variant(
                &output_layout,
                output_err_idx,
                Some(async_err_payload),
                span,
                fctx,
            )?;
            fctx.lines.push(format!(
                "  store {} {}, {}* {}",
                llvm_type(&output_ty),
                async_err_value
                    .repr
                    .clone()
                    .unwrap_or_else(|| default_value(&output_ty)),
                llvm_type(&output_ty),
                joined_slot_out
            ));
            fctx.lines
                .push(format!("  br label %{}", joined_done_label));
            fctx.lines.push(format!("{}:", joined_done_label));
            let joined_result = self.new_temp();
            fctx.lines.push(format!(
                "  {} = load {}, {}* {}",
                joined_result,
                llvm_type(&output_ty),
                llvm_type(&output_ty),
                joined_slot_out
            ));
            Value {
                ty: output_ty.clone(),
                repr: Some(joined_result),
            }
        };
        fctx.lines.push(format!(
            "  store {} {}, {}* {}",
            llvm_type(&output_ty),
            bridged_result
                .repr
                .clone()
                .unwrap_or_else(|| default_value(&output_ty)),
            llvm_type(&output_ty),
            out_slot
        ));
        fctx.lines.push(format!("  br label %{}", done_label));

        fctx.lines.push(format!("{}:", done_label));
        let out_reg = self.new_temp();
        fctx.lines.push(format!(
            "  {} = load {}, {}* {}",
            out_reg,
            llvm_type(&output_ty),
            llvm_type(&output_ty),
            out_slot
        ));
        let output = Value {
            ty: output_ty,
            repr: Some(out_reg),
        };
        Some(self.temp_value(output, fctx))
    }

    pub(super) fn gen_await(
        &mut self,
        inner: &ir::Expr,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if fctx.async_poll_ctx.is_some() {
            return self.gen_async_poll_await(inner, span, fctx);
        }
        let mut awaited = self.gen_expr(inner, fctx)?;
        if matches!(awaited.ty, LType::Async(_)) {
            // `await` drops the finished future.
            awaited = self.own_value(awaited, fctx);
        }
        if let LType::Async(output_ty) = awaited.ty.clone() {
            let repr = awaited.repr.unwrap_or_else(|| default_value(&awaited.ty));
            self.note_owned_value(&awaited.ty, &repr, fctx);
            self.extern_decls
                .insert("declare i64 @aic_rt_async_drive(i8*, i8*, i8*)".to_string());
            self.extern_decls
                .insert("declare void @aic_rt_async_drop(i8*, i8*)".to_string());
            let frame = self.new_temp();
            fctx.lines.push(format!(
                "  {} = extractvalue {} {}, 0",
                frame,
                llvm_type(&awaited.ty),
                repr
            ));
            let poll = self.new_temp();
            fctx.lines.push(format!(
                "  {} = extractvalue {} {}, 1",
                poll,
                llvm_type(&awaited.ty),
                repr
            ));
            let drop_fn = self.new_temp();
            fctx.lines.push(format!(
                "  {} = extractvalue {} {}, 2",
                drop_fn,
                llvm_type(&awaited.ty),
                repr
            ));
            let mut result_slot = None;
            let out_arg = if matches!(&*output_ty, LType::Unit) {
                "null".to_string()
            } else {
                let out_slot = self.alloc_entry_slot(&output_ty, fctx);
                // Stays empty when the future fails.
                fctx.lines.push(format!(
                    "  store {} zeroinitializer, {}* {}",
                    llvm_type(&output_ty),
                    llvm_type(&output_ty),
                    out_slot
                ));
                let out_raw = self.new_temp();
                fctx.lines.push(format!(
                    "  {} = bitcast {}* {} to i8*",
                    out_raw,
                    llvm_type(&output_ty),
                    out_slot
                ));
                result_slot = Some(out_slot);
                out_raw
            };
            let drive_rc = self.new_temp();
            fctx.lines.push(format!(
                "  {} = call i64 @aic_rt_async_drive(i8* {}, i8* {}, i8* {})",
                drive_rc, frame, poll, out_arg
            ));
            let _ = drive_rc;
            self.note_disowned(&repr, fctx);
            self.drop_finished_future(&frame, &drop_fn, &output_ty, result_slot, fctx);
            if matches!(&*output_ty, LType::Unit) {
                return Some(Value {
                    ty: LType::Unit,
                    repr: None,
                });
            }
            let value = self.new_temp();
            let out_slot = out_arg;
            fctx.lines.push(format!(
                "  {} = bitcast i8* {} to {}*",
                value,
                out_slot,
                llvm_type(&output_ty)
            ));
            let loaded = self.new_temp();
            fctx.lines.push(format!(
                "  {} = load {}, {}* {}",
                loaded,
                llvm_type(&output_ty),
                llvm_type(&output_ty),
                value
            ));
            let output = Value {
                ty: (*output_ty).clone(),
                repr: Some(loaded),
            };
            return Some(self.temp_value(output, fctx));
        }

        if let Some((ok_idx, err_idx, submit_ok_ty, submit_err_ty, output_ty, op_name, err_name)) =
            self.classify_await_submit_result(&awaited.ty, span)
        {
            return self.gen_await_submit_result(
                awaited,
                ok_idx,
                err_idx,
                submit_ok_ty,
                submit_err_ty,
                output_ty,
                op_name,
                err_name,
                span,
                fctx,
            );
        }

        self.diagnostics.push(Diagnostic::error(
            "E5002",
            "await expects Async[T] or Result[Async*Op, NetError/TlsError/FsError] during codegen",
            self.file,
            span,
        ));
        None
    }

    /// Ends a future whose result is in `result_slot`.
    fn drop_finished_future(
        &mut self,
        frame: &str,
        drop_fn: &str,
        output_ty: &LType,
        result_slot: Option<String>,
        fctx: &mut FnCtx,
    ) {
        if let Some(slot) = &result_slot {
            self.note_owned_slot(output_ty, slot, fctx);
        }
        fctx.lines.push(format!(
            "  call void @aic_rt_async_drop(i8* {frame}, i8* {drop_fn})"
        ));
        if let Some(slot) = &result_slot {
            self.note_disowned(slot, fctx);
        }
    }

    /// The operation that the function waited for is over. A panic in the code
    /// after it must not end the operation again when it drops the frame.
    fn note_nothing_pending(state_ptr: &str, fctx: &mut FnCtx) {
        fctx.lines.push(format!("  store i32 -1, i32* {state_ptr}"));
    }

    fn gen_async_poll_await(
        &mut self,
        inner: &ir::Expr,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let mut awaited = self.gen_expr(inner, fctx)?;
        if matches!(awaited.ty, LType::Async(_)) {
            // `await` drops the finished future.
            awaited = self.own_value(awaited, fctx);
        }
        let state_ptr = fctx
            .async_poll_ctx
            .as_ref()
            .map(|ctx| ctx.state_ptr.clone())?;

        if let LType::Async(output_ty) = awaited.ty.clone() {
            self.extern_decls
                .insert("declare i64 @aic_rt_async_poll_once(i8*, i8*, i8*)".to_string());
            self.extern_decls
                .insert("declare void @aic_rt_async_drop(i8*, i8*)".to_string());

            let storage_ptr = self.async_storage_ptr_for_type(&awaited.ty, fctx)?;
            let repr = awaited.repr.unwrap_or_else(|| default_value(&awaited.ty));
            fctx.lines.push(format!(
                "  store {} {}, {}* {}",
                llvm_type(&awaited.ty),
                repr,
                llvm_type(&awaited.ty),
                storage_ptr
            ));

            let (state_id, resume_label) =
                self.register_async_pending_state(AsyncPendingKind::Future, fctx)?;
            fctx.lines
                .push(format!("  store i32 {}, i32* {}", state_id, state_ptr));
            fctx.lines.push(format!("  br label %{}", resume_label));
            fctx.lines.push(format!("{}:", resume_label));
            let storage_ptr = self.async_storage_ptr_for_type(&awaited.ty, fctx)?;
            let loaded_future = self.new_temp();
            fctx.lines.push(format!(
                "  {} = load {}, {}* {}",
                loaded_future,
                llvm_type(&awaited.ty),
                llvm_type(&awaited.ty),
                storage_ptr
            ));
            let frame = self.new_temp();
            fctx.lines.push(format!(
                "  {} = extractvalue {} {}, 0",
                frame,
                llvm_type(&awaited.ty),
                loaded_future
            ));
            let poll = self.new_temp();
            fctx.lines.push(format!(
                "  {} = extractvalue {} {}, 1",
                poll,
                llvm_type(&awaited.ty),
                loaded_future
            ));
            let drop_fn = self.new_temp();
            fctx.lines.push(format!(
                "  {} = extractvalue {} {}, 2",
                drop_fn,
                llvm_type(&awaited.ty),
                loaded_future
            ));

            let mut result_slot = None;
            let out_arg = if matches!(&*output_ty, LType::Unit) {
                "null".to_string()
            } else {
                let out_slot = self.alloc_entry_slot(&output_ty, fctx);
                // Stays empty when the future fails.
                fctx.lines.push(format!(
                    "  store {} zeroinitializer, {}* {}",
                    llvm_type(&output_ty),
                    llvm_type(&output_ty),
                    out_slot
                ));
                let out_raw = self.new_temp();
                fctx.lines.push(format!(
                    "  {} = bitcast {}* {} to i8*",
                    out_raw,
                    llvm_type(&output_ty),
                    out_slot
                ));
                result_slot = Some(out_slot);
                out_raw
            };
            let poll_rc = self.new_temp();
            fctx.lines.push(format!(
                "  {} = call i64 @aic_rt_async_poll_once(i8* {}, i8* {}, i8* {})",
                poll_rc, frame, poll, out_arg
            ));
            let is_pending = self.new_temp();
            fctx.lines
                .push(format!("  {} = icmp eq i64 {}, 1", is_pending, poll_rc));
            let pending_label = self.new_label("await_pending");
            let check_ready_label = self.new_label("await_check_ready");
            fctx.lines.push(format!(
                "  br i1 {}, label %{}, label %{}",
                is_pending, pending_label, check_ready_label
            ));
            fctx.lines.push(format!("{}:", pending_label));
            fctx.lines.push("  ret i64 1".to_string());
            fctx.lines.push(format!("{}:", check_ready_label));
            let is_ready = self.new_temp();
            fctx.lines
                .push(format!("  {} = icmp eq i64 {}, 0", is_ready, poll_rc));
            let ready_label = self.new_label("await_ready");
            let error_label = self.new_label("await_error");
            fctx.lines.push(format!(
                "  br i1 {}, label %{}, label %{}",
                is_ready, ready_label, error_label
            ));
            fctx.lines.push(format!("{}:", error_label));
            fctx.lines.push(format!("  ret i64 {}", poll_rc));
            fctx.lines.push(format!("{}:", ready_label));
            Self::note_nothing_pending(&state_ptr, fctx);
            self.drop_finished_future(&frame, &drop_fn, &output_ty, result_slot, fctx);
            fctx.lines.push(format!(
                "  store {} {}, {}* {}",
                llvm_type(&awaited.ty),
                default_value(&awaited.ty),
                llvm_type(&awaited.ty),
                storage_ptr
            ));
            if matches!(&*output_ty, LType::Unit) {
                return Some(Value {
                    ty: LType::Unit,
                    repr: None,
                });
            }
            let typed_out = self.new_temp();
            fctx.lines.push(format!(
                "  {} = bitcast i8* {} to {}*",
                typed_out,
                out_arg,
                llvm_type(&output_ty)
            ));
            let loaded = self.new_temp();
            fctx.lines.push(format!(
                "  {} = load {}, {}* {}",
                loaded,
                llvm_type(&output_ty),
                llvm_type(&output_ty),
                typed_out
            ));
            let output = Value {
                ty: (*output_ty).clone(),
                repr: Some(loaded),
            };
            return Some(self.temp_value(output, fctx));
        }

        let Some((ok_idx, err_idx, submit_ok_ty, submit_err_ty, output_ty, op_name, err_name)) =
            self.classify_await_submit_result(&awaited.ty, span)
        else {
            self.diagnostics.push(Diagnostic::error(
                "E5002",
                "await expects Async[T] or Result[Async*Op, NetError/TlsError/FsError] during codegen",
                self.file,
                span,
            ));
            return None;
        };

        let Some((output_layout, output_ok_ty, output_err_ty, _output_ok_idx, output_err_idx)) =
            self.result_layout_parts(&output_ty, span)
        else {
            return None;
        };
        if output_err_ty != submit_err_ty {
            self.diagnostics.push(Diagnostic::error(
                "E5002",
                "await submit bridge requires matching submit error payload type",
                self.file,
                span,
            ));
            return None;
        }

        let submitted_repr = awaited
            .repr
            .clone()
            .unwrap_or_else(|| default_value(&awaited.ty));
        let tag = self.new_temp();
        fctx.lines.push(format!(
            "  {} = extractvalue {} {}, 0",
            tag,
            llvm_type(&awaited.ty),
            submitted_repr
        ));
        let is_ok = self.new_temp();
        fctx.lines
            .push(format!("  {} = icmp eq i32 {}, {}", is_ok, tag, ok_idx));
        let ok_label = self.new_label("await_submit_ok");
        let err_label = self.new_label("await_submit_err");
        let done_label = self.new_label("await_submit_done");
        let out_slot = self.alloc_entry_slot(&output_ty, fctx);
        fctx.lines.push(format!(
            "  br i1 {}, label %{}, label %{}",
            is_ok, ok_label, err_label
        ));
        fctx.lines.push(format!("{}:", err_label));
        let err_payload = self.new_temp();
        fctx.lines.push(format!(
            "  {} = extractvalue {} {}, {}",
            err_payload,
            llvm_type(&awaited.ty),
            submitted_repr,
            err_idx + 1
        ));
        let err_payload = Value {
            ty: submit_err_ty.clone(),
            repr: Some(err_payload),
        };
        let err_payload = self.own_value(err_payload, fctx);
        let err_value = self.build_enum_variant(
            &output_layout,
            output_err_idx,
            Some(err_payload),
            span,
            fctx,
        )?;
        fctx.lines.push(format!(
            "  store {} {}, {}* {}",
            llvm_type(&output_ty),
            err_value
                .repr
                .clone()
                .unwrap_or_else(|| default_value(&output_ty)),
            llvm_type(&output_ty),
            out_slot
        ));
        fctx.lines.push(format!("  br label %{}", done_label));

        fctx.lines.push(format!("{}:", ok_label));
        let op_payload = self.new_temp();
        fctx.lines.push(format!(
            "  {} = extractvalue {} {}, {}",
            op_payload,
            llvm_type(&awaited.ty),
            submitted_repr,
            ok_idx + 1
        ));
        let op_value = Value {
            ty: submit_ok_ty.clone(),
            repr: Some(op_payload),
        };
        let op_handle = self.extract_named_handle_from_value(
            &op_value,
            &op_name,
            "await submit bridge",
            span,
            fctx,
        )?;
        let storage_ptr = self.async_storage_ptr_for_type(&LType::Int, fctx)?;
        fctx.lines
            .push(format!("  store i64 {}, i64* {}", op_handle, storage_ptr));
        let pending_kind = match (op_name.as_str(), err_name.as_str()) {
            ("AsyncAcceptOp" | "AsyncIntOp", "NetError") => AsyncPendingKind::NetInt,
            ("AsyncStringOp", "NetError") => AsyncPendingKind::NetString,
            ("AsyncIntOp", "TlsError") => AsyncPendingKind::TlsInt,
            ("AsyncStringOp", "TlsError") => AsyncPendingKind::TlsString,
            _ => AsyncPendingKind::FsTask,
        };
        let (state_id, resume_label) = self.register_async_pending_state(pending_kind, fctx)?;
        fctx.lines
            .push(format!("  store i32 {}, i32* {}", state_id, state_ptr));
        fctx.lines.push(format!("  br label %{}", resume_label));
        fctx.lines.push(format!("{}:", resume_label));
        let storage_ptr = self.async_storage_ptr_for_type(&LType::Int, fctx)?;
        let loaded_handle = self.new_temp();
        fctx.lines.push(format!(
            "  {} = load i64, i64* {}",
            loaded_handle, storage_ptr
        ));

        let bridged_result = if matches!(
            (op_name.as_str(), err_name.as_str()),
            ("AsyncStringOp", "NetError") | ("AsyncStringOp", "TlsError")
        ) {
            let helper = if err_name == "TlsError" {
                self.extern_decls.insert(
                    "declare i64 @aic_rt_tls_async_poll_string_once(i64, i8**, i64*)".to_string(),
                );
                "@aic_rt_tls_async_poll_string_once"
            } else {
                self.extern_decls.insert(
                    "declare i64 @aic_rt_net_async_poll_string_once(i64, i8**, i64*)".to_string(),
                );
                "@aic_rt_net_async_poll_string_once"
            };
            let out_ptr_slot = self.new_temp();
            fctx.lines.push(format!("  {} = alloca i8*", out_ptr_slot));
            let out_len_slot = self.new_temp();
            fctx.lines.push(format!("  {} = alloca i64", out_len_slot));
            let poll_err = self.new_temp();
            fctx.lines.push(format!(
                "  {} = call i64 {}(i64 {}, i8** {}, i64* {})",
                poll_err, helper, loaded_handle, out_ptr_slot, out_len_slot
            ));
            let is_pending = self.new_temp();
            fctx.lines
                .push(format!("  {} = icmp eq i64 {}, -1", is_pending, poll_err));
            let pending_label = self.new_label("await_submit_pending");
            let ready_label = self.new_label("await_submit_ready");
            fctx.lines.push(format!(
                "  br i1 {}, label %{}, label %{}",
                is_pending, pending_label, ready_label
            ));
            fctx.lines.push(format!("{}:", pending_label));
            fctx.lines.push("  ret i64 1".to_string());
            fctx.lines.push(format!("{}:", ready_label));
            Self::note_nothing_pending(&state_ptr, fctx);
            let out_ptr = self.new_temp();
            fctx.lines
                .push(format!("  {} = load i8*, i8** {}", out_ptr, out_ptr_slot));
            let out_len = self.new_temp();
            fctx.lines
                .push(format!("  {} = load i64, i64* {}", out_len, out_len_slot));
            let data_value = self.build_string_value(&out_ptr, &out_len, &out_len, fctx);
            let payload = if output_ok_ty == LType::String {
                data_value
            } else {
                self.build_bytes_value_from_data(
                    &output_ok_ty,
                    data_value,
                    "await submit bridge",
                    span,
                    fctx,
                )?
            };
            if err_name == "TlsError" {
                self.wrap_tls_result(&output_ty, payload, &poll_err, span, fctx)?
            } else {
                self.wrap_net_result(&output_ty, payload, &poll_err, span, fctx)?
            }
        } else if matches!(
            (op_name.as_str(), err_name.as_str()),
            ("AsyncAcceptOp" | "AsyncIntOp", "NetError") | ("AsyncIntOp", "TlsError")
        ) {
            let helper = if err_name == "TlsError" {
                self.extern_decls
                    .insert("declare i64 @aic_rt_tls_async_poll_int_once(i64, i64*)".to_string());
                "@aic_rt_tls_async_poll_int_once"
            } else {
                self.extern_decls
                    .insert("declare i64 @aic_rt_net_async_poll_int_once(i64, i64*)".to_string());
                "@aic_rt_net_async_poll_int_once"
            };
            let out_int_slot = self.new_temp();
            fctx.lines.push(format!("  {} = alloca i64", out_int_slot));
            let poll_err = self.new_temp();
            fctx.lines.push(format!(
                "  {} = call i64 {}(i64 {}, i64* {})",
                poll_err, helper, loaded_handle, out_int_slot
            ));
            let is_pending = self.new_temp();
            fctx.lines
                .push(format!("  {} = icmp eq i64 {}, -1", is_pending, poll_err));
            let pending_label = self.new_label("await_submit_pending");
            let ready_label = self.new_label("await_submit_ready");
            fctx.lines.push(format!(
                "  br i1 {}, label %{}, label %{}",
                is_pending, pending_label, ready_label
            ));
            fctx.lines.push(format!("{}:", pending_label));
            fctx.lines.push("  ret i64 1".to_string());
            fctx.lines.push(format!("{}:", ready_label));
            Self::note_nothing_pending(&state_ptr, fctx);
            let out_int = self.new_temp();
            fctx.lines
                .push(format!("  {} = load i64, i64* {}", out_int, out_int_slot));
            let payload = self.awaited_number(&output_ok_ty, out_int, span, fctx)?;
            if err_name == "TlsError" {
                self.wrap_tls_result(&output_ty, payload, &poll_err, span, fctx)?
            } else {
                self.wrap_net_result(&output_ty, payload, &poll_err, span, fctx)?
            }
        } else {
            let joined_slot = self.new_temp();
            fctx.lines.push(format!("  {} = alloca i64", joined_slot));
            let join_err = self.new_temp();
            fctx.lines.push(format!(
                "  {} = call i64 @aic_rt_conc_join_poll(i64 {}, i64* {})",
                join_err, loaded_handle, joined_slot
            ));
            let is_pending = self.new_temp();
            fctx.lines
                .push(format!("  {} = icmp eq i64 {}, 2", is_pending, join_err));
            let pending_label = self.new_label("await_submit_pending");
            let ready_label = self.new_label("await_submit_ready");
            fctx.lines.push(format!(
                "  br i1 {}, label %{}, label %{}",
                is_pending, pending_label, ready_label
            ));
            fctx.lines.push(format!("{}:", pending_label));
            fctx.lines.push("  ret i64 1".to_string());
            fctx.lines.push(format!("{}:", ready_label));
            Self::note_nothing_pending(&state_ptr, fctx);
            let joined_value = self.new_temp();
            fctx.lines.push(format!(
                "  {} = load i64, i64* {}",
                joined_value, joined_slot
            ));
            let joined_payload = self.load_boxed_runtime_value(
                &output_ty,
                &joined_value,
                "await_submit_fs",
                span,
                fctx,
            )?;
            let runtime_done = self.new_temp();
            fctx.lines
                .push(format!("  {} = icmp eq i64 {}, 0", runtime_done, join_err));
            let ok_payload_label = self.new_label("await_submit_fs_ok");
            let err_payload_label = self.new_label("await_submit_fs_err");
            let payload_done_label = self.new_label("await_submit_fs_done");
            let payload_slot = self.alloc_entry_slot(&output_ty, fctx);
            fctx.lines.push(format!(
                "  br i1 {}, label %{}, label %{}",
                runtime_done, ok_payload_label, err_payload_label
            ));
            fctx.lines.push(format!("{}:", ok_payload_label));
            fctx.lines.push(format!(
                "  store {} {}, {}* {}",
                llvm_type(&output_ty),
                joined_payload
                    .repr
                    .clone()
                    .unwrap_or_else(|| default_value(&output_ty)),
                llvm_type(&output_ty),
                payload_slot
            ));
            fctx.lines
                .push(format!("  br label %{}", payload_done_label));
            fctx.lines.push(format!("{}:", err_payload_label));
            let async_err_payload =
                self.build_fs_error_from_concurrency_code(&output_err_ty, &join_err, span, fctx)?;
            let async_err_value = self.build_enum_variant(
                &output_layout,
                output_err_idx,
                Some(async_err_payload),
                span,
                fctx,
            )?;
            fctx.lines.push(format!(
                "  store {} {}, {}* {}",
                llvm_type(&output_ty),
                async_err_value
                    .repr
                    .clone()
                    .unwrap_or_else(|| default_value(&output_ty)),
                llvm_type(&output_ty),
                payload_slot
            ));
            fctx.lines
                .push(format!("  br label %{}", payload_done_label));
            fctx.lines.push(format!("{}:", payload_done_label));
            let bridged = self.new_temp();
            fctx.lines.push(format!(
                "  {} = load {}, {}* {}",
                bridged,
                llvm_type(&output_ty),
                llvm_type(&output_ty),
                payload_slot
            ));
            Value {
                ty: output_ty.clone(),
                repr: Some(bridged),
            }
        };

        fctx.lines.push(format!(
            "  store {} {}, {}* {}",
            llvm_type(&output_ty),
            bridged_result
                .repr
                .clone()
                .unwrap_or_else(|| default_value(&output_ty)),
            llvm_type(&output_ty),
            out_slot
        ));
        fctx.lines.push(format!("  br label %{}", done_label));
        fctx.lines.push(format!("{}:", done_label));
        let out_reg = self.new_temp();
        fctx.lines.push(format!(
            "  {} = load {}, {}* {}",
            out_reg,
            llvm_type(&output_ty),
            llvm_type(&output_ty),
            out_slot
        ));
        let output = Value {
            ty: output_ty,
            repr: Some(out_reg),
        };
        Some(self.temp_value(output, fctx))
    }

    /// Whether `ty` has a `drop` method. Layouts ask this while the functions
    /// still get their names in the generated code.
    pub(super) fn has_drop_impl(&self, ty: &LType) -> bool {
        self.drop_methods.find(ty).is_some()
    }

    /// The function in the generated code that is the `drop` method of `ty`.
    pub(super) fn drop_impl_method_for_type(&mut self, ty: &LType) -> Option<String> {
        let method = self.drop_methods.find(ty)?;
        self.method_llvm_name(&method, crate::span::Span::new(0, 0))
    }

    pub(super) fn try_emit_musttail_return(&mut self, expr: &ir::Expr, fctx: &mut FnCtx) -> bool {
        if fctx.async_inner_ret.is_some() || fctx.async_poll_ctx.is_some() {
            return false;
        }
        let ir::ExprKind::Call {
            callee,
            args,
            symbol,
            ..
        } = &expr.kind
        else {
            return false;
        };
        let outer = self.note_place(expr.span.start, fctx);
        self.enter_measured_call(expr);
        self.enter_proved_call(expr);
        let is_emitted = self.try_emit_musttail_call(callee, args, *symbol, fctx);
        self.leave_proved_call();
        self.call_measures.pop();
        fctx.set_place(outer);
        is_emitted
    }

    pub(super) fn try_emit_musttail_tail_expr_return(
        &mut self,
        expr: &ir::Expr,
        fctx: &mut FnCtx,
    ) -> bool {
        fctx.tail_return_mode && self.try_emit_musttail_return(expr, fctx)
    }

    pub(super) fn try_emit_musttail_call(
        &mut self,
        callee: &ir::Expr,
        args: &[ir::Expr],
        symbol: Option<ir::SymbolId>,
        fctx: &mut FnCtx,
    ) -> bool {
        // A call of a function value has no symbol.
        let (ir::ExprKind::Var(callee_name), Some(symbol)) = (&callee.kind, symbol) else {
            return false;
        };
        // An instance of a generic function has no signature by symbol.
        let Some(callee_sig) = self.callee_sig(callee_name, Some(symbol)) else {
            return false;
        };
        if callee_sig.is_extern || callee_sig.is_intrinsic {
            return false;
        }
        let recursive_target = self
            .fn_symbols
            .get(&fctx.current_fn_llvm_name)
            .and_then(|caller| self.recursive_call_targets.get(caller))
            .is_some_and(|targets| targets.contains(&symbol));
        if !recursive_target {
            return false;
        }
        if callee_sig.params != fctx.current_fn_sig.params
            || callee_sig.ret != fctx.current_fn_sig.ret
        {
            return false;
        }
        if args.len() != callee_sig.params.len() {
            return false;
        }
        let callee_llvm = self.callee_llvm_name(callee_name, Some(symbol));
        let modes = if callee_llvm == fctx.current_fn_llvm_name {
            fctx.mem.param_modes.clone()
        } else {
            self.modes_of(&callee_llvm).to_vec()
        };
        // Nothing can be released after the call, so an argument that the
        // callee does not take has to belong to somebody else.
        let mut borrowed = BTreeSet::new();
        for (index, (arg, ty)) in args.iter().zip(&callee_sig.params).enumerate() {
            if matches!(ty, LType::Ref { .. }) && !Self::reference_outlives_frame(arg, fctx) {
                return false;
            }
            if modes.get(index) == Some(&ParamMode::Use) && self.type_has_shared(ty) {
                let is_overlap = self.program.ownership.overlaps.contains(&arg.node);
                if is_overlap || !Self::outlives_frame(arg, fctx) {
                    return false;
                }
                borrowed.insert(index);
            }
        }
        let Some(handovers) = self.tail_call_handovers(args, &callee_sig.params, fctx) else {
            return false;
        };
        if !handovers.is_empty() && args.iter().any(|arg| self.expr_may_assign(arg)) {
            return false;
        }

        // The locals that are handed over come last: the other arguments can
        // still read them.
        let (handed_over, evaluated): (Vec<usize>, Vec<usize>) =
            (0..args.len()).partition(|index| handovers.contains(index));
        let mut call_args = vec![String::new(); args.len()];
        let mut values = Vec::with_capacity(args.len());
        let mut owned = Vec::new();
        for index in evaluated.into_iter().chain(handed_over) {
            let (arg, expected_ty) = (&args[index], &callee_sig.params[index]);
            let hazard = fctx.mem.operand_hazard;
            // No other argument can change a value that belongs to the caller.
            fctx.mem.operand_hazard = hazard && !borrowed.contains(&index);
            let value = self.gen_argument(arg, Some(expected_ty), fctx);
            fctx.mem.operand_hazard = hazard;
            let Some(value) = value else {
                if fctx.terminated {
                    return true;
                }
                self.emit_scope_drops_to_depth(0, fctx);
                if callee_sig.ret == LType::Unit {
                    fctx.lines.push("  ret void".to_string());
                } else {
                    fctx.lines.push(format!(
                        "  ret {} {}",
                        llvm_type(&callee_sig.ret),
                        default_value(&callee_sig.ret)
                    ));
                }
                fctx.terminated = true;
                return true;
            };
            let Some(value) = self.coerce_value_to_expected(value, expected_ty, arg.span, fctx)
            else {
                return false;
            };
            if handovers.contains(&index) {
                self.move_out(&value, fctx);
            }
            let value = if borrowed.contains(&index) {
                value
            } else {
                self.own_value(value, fctx)
            };
            call_args[index] = slot_operand(&value, expected_ty);
            if let Some(repr) = value.repr.as_ref().filter(|_| !borrowed.contains(&index)) {
                // The other arguments and the end of the locals can panic.
                self.note_owned_value(&value.ty, repr, fctx);
                owned.push(value.clone());
            }
            values.push(value);
        }

        self.finish_borrows(&values, fctx);
        self.emit_scope_drops_to_depth(0, fctx);
        for value in &owned {
            self.note_disowned_value(value, fctx);
        }
        self.hand_measure_over(Some(symbol), fctx);
        if callee_sig.ret == LType::Unit {
            fctx.lines.push(format!(
                "  musttail call void @{}({})",
                callee_llvm,
                call_args.join(", ")
            ));
            fctx.lines.push("  ret void".to_string());
        } else {
            let out = self.new_temp();
            fctx.lines.push(format!(
                "  {} = musttail call {} @{}({})",
                out,
                llvm_type(&callee_sig.ret),
                callee_llvm,
                call_args.join(", ")
            ));
            fctx.lines
                .push(format!("  ret {} {}", llvm_type(&callee_sig.ret), out));
        }
        fctx.terminated = true;
        true
    }

    fn int_literal_type_hint(&self, expr: &ir::Expr, expected_ty: Option<&LType>) -> Option<LType> {
        if let Some(meta) = expr.int_literal_metadata() {
            return Some(match (meta.kind.signedness, meta.kind.width) {
                (crate::ast::IntLiteralSignedness::Signed, crate::ast::IntLiteralWidth::W8) => {
                    LType::Int8
                }
                (crate::ast::IntLiteralSignedness::Signed, crate::ast::IntLiteralWidth::W16) => {
                    LType::Int16
                }
                (crate::ast::IntLiteralSignedness::Signed, crate::ast::IntLiteralWidth::W32) => {
                    LType::Int32
                }
                (crate::ast::IntLiteralSignedness::Signed, crate::ast::IntLiteralWidth::W64) => {
                    LType::Int64
                }
                (crate::ast::IntLiteralSignedness::Signed, crate::ast::IntLiteralWidth::W128) => {
                    LType::Int128
                }
                (crate::ast::IntLiteralSignedness::Unsigned, crate::ast::IntLiteralWidth::W8) => {
                    LType::UInt8
                }
                (crate::ast::IntLiteralSignedness::Unsigned, crate::ast::IntLiteralWidth::W16) => {
                    LType::UInt16
                }
                (crate::ast::IntLiteralSignedness::Unsigned, crate::ast::IntLiteralWidth::W32) => {
                    LType::UInt32
                }
                (crate::ast::IntLiteralSignedness::Unsigned, crate::ast::IntLiteralWidth::W64) => {
                    LType::UInt64
                }
                (crate::ast::IntLiteralSignedness::Unsigned, crate::ast::IntLiteralWidth::W128) => {
                    LType::UInt128
                }
            });
        }
        expected_ty.filter(|ty| is_integral_type(ty)).cloned()
    }

    /// The constant for `-literal` on the signed type `ty`, when the negated
    /// literal is within the type's range. A negated literal is a constant,
    /// so `-128i8` is `Int8`'s minimum even though `128i8` alone does not fit.
    fn negated_int_literal_repr(&self, inner: &ir::Expr, ty: &LType) -> Option<String> {
        let ir::ExprKind::Int(magnitude, _) = &inner.kind else {
            return None;
        };
        let magnitude = *magnitude;
        let bits = integer_width_bits(ty)?;
        // The magnitude of a signed type's minimum is 2^(bits - 1).
        if magnitude > 1u128 << (bits - 1) {
            return None;
        }
        Some(if magnitude == 0 {
            "0".to_string()
        } else {
            format!("-{magnitude}")
        })
    }

    fn float_literal_type_hint(&self, expr: &ir::Expr, expected_ty: Option<&LType>) -> LType {
        if let Some(meta) = expr.float_literal_metadata() {
            return match meta.kind.width {
                crate::ast::FloatLiteralWidth::W32 => LType::Float32,
                crate::ast::FloatLiteralWidth::W64 => LType::Float64,
            };
        }
        if let Some(expected) = expected_ty {
            if let Some(kind) = float_common_type(expected, expected) {
                return kind;
            }
        }
        LType::Float64
    }

    pub(super) fn gen_expr(&mut self, expr: &ir::Expr, fctx: &mut FnCtx) -> Option<Value> {
        self.gen_expr_with_expected(expr, None, fctx)
    }

    /// Parses a type the checker recorded for `expr`. Inside a generic
    /// instance the instance's type arguments replace the type parameters.
    /// The type of an `if`, `match` or `loop` is only a hint for lowering branches
    /// that need context (`None`, `Err(e)`): when it cannot be lowered here
    /// (a closure type, a parameter of an enclosing scope), it is dropped
    /// without a diagnostic and the branches are lowered as before.
    fn parse_expr_type_hint(&mut self, expr: &ir::Expr, repr: &str) -> Option<LType> {
        let concrete = match &self.active_type_bindings {
            Some(bindings) => substitute_type_vars(repr, bindings),
            None => repr.to_string(),
        };
        if !matches!(
            expr.kind,
            ir::ExprKind::If { .. } | ir::ExprKind::Match { .. } | ir::ExprKind::Loop { .. }
        ) {
            return self.parse_type_repr(&concrete, expr.span);
        }
        let diagnostics_before = self.diagnostics.len();
        let parsed = self.parse_type_repr(&concrete, expr.span);
        if parsed.is_none() || self.diagnostics.len() != diagnostics_before {
            self.diagnostics.truncate(diagnostics_before);
            return None;
        }
        parsed
    }

    pub(super) fn gen_expr_with_expected(
        &mut self,
        expr: &ir::Expr,
        expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        self.gen_expr_by(expr, fctx, |this, fctx| {
            this.lower_expr_with_expected(expr, expected_ty, fctx)
        })
    }

    /// The value of `expr`, whose own code comes from `lower`.
    pub(super) fn gen_expr_by(
        &mut self,
        expr: &ir::Expr,
        fctx: &mut FnCtx,
        lower: impl FnOnce(&mut Self, &mut FnCtx) -> Option<Value>,
    ) -> Option<Value> {
        let inherited_hazard = fctx.mem.operand_hazard;
        fctx.mem.operand_hazard = self.operand_hazard(expr);
        // Only these can end with a part that is in tail position too.
        let is_tail = fctx.tail_return_mode;
        fctx.tail_return_mode &= matches!(
            expr.kind,
            ir::ExprKind::If { .. }
                | ir::ExprKind::Match { .. }
                | ir::ExprKind::Block { .. }
                | ir::ExprKind::UnsafeBlock { .. }
                | ir::ExprKind::Binary {
                    op: BinOp::And | BinOp::Or,
                    ..
                }
        );
        let outer = match expr.span.start < expr.span.end {
            true => self.note_place(expr.span.start, fctx),
            // An expression that the compiler added.
            false => fctx.debug_place,
        };
        // An operand before one that changes a place needs an owner at once.
        let refilled = match inherited_hazard {
            true => None,
            false => self.refilled_place(expr, fctx),
        };
        let is_call = matches!(expr.kind, ir::ExprKind::Call { .. });
        if is_call {
            let type_args = self.type_args_of_call(expr.node);
            self.call_type_args.push(type_args);
            self.enter_measured_call(expr);
            self.enter_proved_call(expr);
        }
        let value = match refilled {
            Some(refilled) => self.gen_refilled(refilled, fctx),
            None => lower(self, fctx),
        };
        if is_call {
            self.call_type_args.pop();
            self.call_measures.pop();
            self.leave_proved_call();
        }
        fctx.set_place(outer);
        fctx.tail_return_mode = is_tail;
        fctx.mem.operand_hazard = inherited_hazard;
        // An expression that leaves has no value, so nothing around it goes on.
        if fctx.terminated {
            return None;
        }
        if !inherited_hazard {
            return value;
        }
        let value = value?;
        let is_borrowed = generator_memory::is_place_expr(expr)
            || (self.type_is_counted_data(&value.ty) && self.has_owner(&value, fctx));
        Some(if is_borrowed {
            self.share_value(value, fctx)
        } else {
            value
        })
    }

    fn lower_expr_with_expected(
        &mut self,
        expr: &ir::Expr,
        expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if expected_ty.is_none() {
            if let Some(param_ty) = self.builtin_call_arg_types.remove(&expr.node) {
                return self.gen_builtin_call_arg(expr, &param_ty, fctx);
            }
        }
        // The checker records the type of expressions (such as a generic
        // constructor nested in another generic call) that cannot be derived
        // here from the surrounding code. The type of a number literal is always
        // the one of the checker. So is the type of an `if`, `match` or `loop` where
        // a `dyn` value is expected: the paths, or the whole value, turn into one.
        let is_number = matches!(expr.kind, ir::ExprKind::Int(..) | ir::ExprKind::Float(..));
        let is_joined = matches!(expected_ty, Some(LType::DynTrait(_)))
            && matches!(
                expr.kind,
                ir::ExprKind::If { .. } | ir::ExprKind::Match { .. } | ir::ExprKind::Loop { .. }
            );
        let hinted_ty = if expected_ty.is_none() || is_number || is_joined {
            self.program
                .expr_type_hints
                .get(&expr.node)
                .cloned()
                .and_then(|repr| self.parse_expr_type_hint(expr, &repr))
        } else {
            None
        };
        let expected_ty = hinted_ty.as_ref().or(expected_ty);
        match &expr.kind {
            ir::ExprKind::Int(v, ..) => {
                let literal_ty = self
                    .int_literal_type_hint(expr, expected_ty)
                    .unwrap_or(LType::Int);
                // The literal holds its exact value; LLVM reads an unsigned
                // constant such as `i64 18446744073709551615` as its bits.
                Some(Value {
                    ty: literal_ty,
                    repr: Some(v.to_string()),
                })
            }
            ir::ExprKind::Float(v, ..) => {
                let literal_ty = self.float_literal_type_hint(expr, expected_ty);
                if literal_ty == LType::Float32 {
                    let narrowed = self.new_temp();
                    fctx.lines.push(format!(
                        "  {} = fptrunc double {} to float",
                        narrowed,
                        llvm_float_literal(*v)
                    ));
                    Some(Value {
                        ty: LType::Float32,
                        repr: Some(narrowed),
                    })
                } else {
                    Some(Value {
                        ty: literal_ty,
                        repr: Some(llvm_float_literal(*v)),
                    })
                }
            }
            ir::ExprKind::Bool(v) => Some(Value {
                ty: LType::Bool,
                repr: Some(if *v { "1".to_string() } else { "0".to_string() }),
            }),
            ir::ExprKind::Char(v) => Some(Value {
                ty: LType::Char,
                repr: Some((*v as u32).to_string()),
            }),
            ir::ExprKind::String(s) => Some(self.string_literal(s, fctx)),
            ir::ExprKind::Unit => Some(Value {
                ty: LType::Unit,
                repr: None,
            }),
            ir::ExprKind::Var(name) => {
                if let Some(local) = find_local(&fctx.vars, name) {
                    if local.ty == LType::Unit {
                        // A `()` slot always holds 0; the value has no register.
                        return Some(Value {
                            ty: LType::Unit,
                            repr: None,
                        });
                    }
                    let ptr = self.local_ptr(&local, fctx);
                    let reg = self.new_temp();
                    fctx.lines.push(format!(
                        "  {} = load {}, {}* {}",
                        reg,
                        llvm_type(&local.ty),
                        llvm_type(&local.ty),
                        ptr
                    ));
                    self.track_local(expr.node, &local, &reg, fctx);
                    let value = Value {
                        ty: local.ty,
                        repr: Some(reg),
                    };
                    Some(value)
                } else if let Some(const_value) = self.const_values.get(name).cloned() {
                    let const_ty = self
                        .const_defs
                        .get(name)
                        .cloned()
                        .and_then(|def| self.parse_type_repr(&def.declared_ty, def.span));
                    let value =
                        self.runtime_value_from_const(&const_value, const_ty.as_ref(), fctx);
                    match const_ty {
                        Some(const_ty) => {
                            self.coerce_value_to_expected(value, &const_ty, expr.span, fctx)
                        }
                        None => Some(value),
                    }
                } else if self.const_defs.contains_key(name) {
                    self.diagnostics.push(Diagnostic::error(
                        "E5023",
                        format!(
                            "const '{}' is unavailable during codegen because its initializer could not be evaluated",
                            name
                        ),
                        self.file,
                        expr.span,
                    ));
                    None
                } else if let Some(sig) = self.sig_of_function_value(expr.node, name) {
                    let symbol = self.program.value_symbols.get(&expr.node).copied();
                    self.gen_function_value(name, symbol, &sig, expr.span, fctx)
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        "E5001",
                        format!("unknown local variable '{}' during codegen", name),
                        self.file,
                        expr.span,
                    ));
                    None
                }
            }
            ir::ExprKind::Unary { op, expr: inner } => {
                // A signed or float expected type reaches the operand of
                // `-`, so `-2` and `-1.5` take the type of the context
                // (`Int16`, `Float32`), as the checker types them, instead of
                // `Int` or `Float`.
                let operand_expected = expected_ty.filter(|ty| {
                    matches!(op, UnaryOp::Neg) && (is_signed_integer_type(ty) || is_float_type(ty))
                });
                let value = self.gen_expr_with_expected(inner, operand_expected, fctx)?;
                match (op, value.ty.clone()) {
                    (UnaryOp::Neg, ty) if is_signed_integer_type(&ty) => {
                        // `-128i8` is the literal `MIN`, not the negation of
                        // the out-of-range `128i8`.
                        if let Some(constant) = self.negated_int_literal_repr(inner, &ty) {
                            return Some(Value {
                                ty,
                                repr: Some(constant),
                            });
                        }
                        let repr = value.repr.unwrap_or_else(|| default_value(&ty));
                        let fit = match self.negation_overflow_proven(inner, &ty, fctx) {
                            true => Fit::InRange,
                            false => Fit::Unknown,
                        };
                        let reg = self.emit_trapping_int_op(
                            ArithOp::Neg,
                            &ty,
                            "0",
                            &repr,
                            fit,
                            expr.span,
                            fctx,
                        );
                        Some(Value {
                            ty,
                            repr: Some(reg),
                        })
                    }
                    (UnaryOp::Neg, ty) if is_float_type(&ty) => {
                        let reg = self.new_temp();
                        let repr = value.repr.unwrap_or_else(|| default_value(&ty));
                        fctx.lines
                            .push(format!("  {} = fneg {} {}", reg, llvm_type(&ty), repr));
                        Some(Value {
                            ty,
                            repr: Some(reg),
                        })
                    }
                    (UnaryOp::Not, LType::Bool) => {
                        let reg = self.new_temp();
                        let repr = value.repr.unwrap_or_else(|| "0".to_string());
                        fctx.lines
                            .push(format!("  {} = xor i1 {}, true", reg, repr));
                        Some(Value {
                            ty: LType::Bool,
                            repr: Some(reg),
                        })
                    }
                    (UnaryOp::BitNot, ty) if is_integral_type(&ty) => {
                        let reg = self.new_temp();
                        let repr = value.repr.unwrap_or_else(|| default_value(&ty));
                        fctx.lines
                            .push(format!("  {} = xor {} {}, -1", reg, llvm_type(&ty), repr));
                        Some(Value {
                            ty,
                            repr: Some(reg),
                        })
                    }
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            "E5002",
                            "unsupported unary operation in codegen",
                            self.file,
                            expr.span,
                        ));
                        None
                    }
                }
            }
            ir::ExprKind::Borrow {
                mutable,
                expr: inner,
            } => self.gen_borrow(inner, *mutable, fctx),
            ir::ExprKind::Await { expr: inner } => self.gen_await(inner, expr.span, fctx),
            ir::ExprKind::Try { expr: inner } => self.gen_try(inner, expr.node, expr.span, fctx),
            // The expected type reaches the block's tail expression, so a
            // block-bodied match arm such as `Some(v) => { let y = v + 1; Ok(y) }`
            // lowers `Ok(y)` to the arm's full type, as `if` branches do.
            ir::ExprKind::UnsafeBlock { block } | ir::ExprKind::Block { block } => {
                self.gen_block_with_expected_tail(block, expected_ty, fctx)
            }
            ir::ExprKind::Binary {
                op: op @ (BinOp::And | BinOp::Or),
                lhs,
                rhs,
            } => self.gen_logical(*op, lhs, rhs, fctx),
            ir::ExprKind::Binary { op, lhs, rhs } => {
                let numeric_expected =
                    expected_ty.filter(|ty| is_integral_type(ty) || is_float_type(ty));
                let lv = self.gen_expr_with_expected(lhs, numeric_expected, fctx)?;
                let rhs_expected = if let Some(expected) = numeric_expected {
                    Some(expected)
                } else if is_integral_type(&lv.ty) || is_float_type(&lv.ty) || op.is_comparison() {
                    Some(&lv.ty)
                } else {
                    None
                };
                let rv = self.gen_expr_with_expected(rhs, rhs_expected, fctx)?;
                if *op == BinOp::Add && lv.ty == LType::String && rv.ty == LType::String {
                    return self.gen_text_add(lhs, lv, rv, fctx);
                }
                let divisor = if matches!(op, BinOp::Div | BinOp::Mod) {
                    self.divisor_fact(rhs, fctx)
                } else {
                    DivisorFact::Unknown
                };
                let fit = match lv.ty == rv.ty {
                    true => {
                        let operands = (OverflowOperand::Expr(lhs), rhs.as_ref());
                        self.fit_of(Operation::Value(expr.node), *op, operands, &lv.ty, fctx)
                    }
                    false => Fit::Unknown,
                };
                self.gen_binary(*op, lv, rv, divisor, fit, fctx, expr.span)
            }
            ir::ExprKind::Call {
                callee,
                args,
                symbol,
                ..
            } => {
                let read = self
                    .gen_element_read(expr.node, callee, args, expr.span, fctx)
                    .or_else(|| self.gen_vec_loop_step(callee, args, expr.span, fctx));
                if let Some(value) = read {
                    return value;
                }
                if let ir::ExprKind::Var(name) = &callee.kind {
                    if let Some(local) = find_local(&fctx.vars, name) {
                        if matches!(local.ty, LType::Fn(_)) {
                            let callee_value = self.gen_expr(callee, fctx)?;
                            return self.gen_fn_value_call(callee_value, args, expr.span, fctx);
                        }
                    }
                }
                if let ir::ExprKind::FieldAccess { base, field } = &callee.kind {
                    if !is_dereference(field) && !self.is_module_qualified_callee(callee, fctx) {
                        return self.gen_method_call(base, field, args, *symbol, expr.span, fctx);
                    }
                }

                let Some(path) = extract_callee_path(callee) else {
                    let callee_value = self.gen_expr(callee, fctx)?;
                    return self.gen_fn_value_call(callee_value, args, expr.span, fctx);
                };
                if path.last().is_none() {
                    self.diagnostics.push(Diagnostic::error(
                        "E5003",
                        "callee path cannot be empty",
                        self.file,
                        callee.span,
                    ));
                    return None;
                }
                self.gen_call(&path, args, *symbol, expr.span, expected_ty, fctx)
            }
            ir::ExprKind::TemplateLiteral { .. } => {
                self.diagnostics.push(Diagnostic::error(
                    "E5023",
                    "template literals must be lowered before LLVM codegen",
                    self.file,
                    expr.span,
                ));
                None
            }
            ir::ExprKind::Closure {
                params,
                ret_type,
                body,
            } => self.gen_closure_value(expr, params, *ret_type, body, expected_ty, fctx),
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => self.gen_if(expr.node, cond, then_block, else_block, expected_ty, fctx),
            ir::ExprKind::While { cond, body, label } => {
                self.gen_while(cond, body, label.as_deref(), fctx)
            }
            ir::ExprKind::Loop { body, label } => {
                self.gen_loop(body, label.as_deref(), expected_ty, fctx)
            }
            ir::ExprKind::Return { expr: value } => {
                self.gen_return(value.as_deref(), expr.span, fctx);
                Some(Value {
                    ty: LType::Unit,
                    repr: None,
                })
            }
            ir::ExprKind::Break {
                expr: break_expr,
                label,
            } => self.gen_break(break_expr.as_deref(), label.as_deref(), expr.span, fctx),
            ir::ExprKind::Continue { label } => {
                self.gen_continue(label.as_deref(), expr.span, fctx)
            }
            ir::ExprKind::Match {
                expr: scrutinee,
                arms,
            } => self.gen_match(expr.node, scrutinee, arms, expected_ty, fctx),
            ir::ExprKind::StructInit { name, fields } => {
                self.gen_struct_init(name, fields, expected_ty, expr.span, fctx)
            }
            ir::ExprKind::FieldAccess { base, field } => {
                self.gen_field_access(base, field, expr.node, expr.span, fctx)
            }
        }
    }

    /// Guards an integer `/` or `%` before the LLVM instruction runs.
    ///
    /// A zero divisor panics with `division_by_zero`. For signed types,
    /// `MIN / -1` panics with `integer_overflow`, and `MIN % -1` yields 0 by
    /// dividing by 1 instead (LLVM leaves both undefined). Guards that
    /// `divisor` rules out are not emitted. Returns the divisor operand to use.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_integer_division_guards(
        &mut self,
        op: BinOp,
        ty: &LType,
        lhs_repr: &str,
        rhs_repr: &str,
        divisor: DivisorFact,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> String {
        let llvm_ty = llvm_type(ty);
        let type_name = render_type(ty);
        let (op_name, verb) = match op {
            BinOp::Div => ("div", "division"),
            _ => ("rem", "remainder"),
        };
        let is_left_out = divisor.excludes_zero();
        if !is_left_out || self.checks_proofs() {
            let is_zero = self.new_temp();
            fctx.lines
                .push(format!("  {is_zero} = icmp eq {llvm_ty} {rhs_repr}, 0"));
            let fail_label = self.new_label("div_zero");
            let ok_label = self.new_label("div_nonzero");
            fctx.lines.push(format!(
                "  br i1 {is_zero}, label %{fail_label}, label %{ok_label}"
            ));
            fctx.lines.push(format!("{fail_label}:"));
            self.emit_static_panic(
                &format!(
                    "division_by_zero{{op:{op_name},type:{type_name}}}: integer {verb} by zero"
                ),
                (span, CheckOf::place(Check::Operation, is_left_out)),
                fctx,
            );
            fctx.lines.push(format!("{ok_label}:"));
            fctx.current_label = ok_label;
        }
        let signed = !is_unsigned_integer_type(ty);
        let is_left_out = divisor.excludes_minus_one();
        if !signed || (is_left_out && !self.checks_proofs()) {
            return rhs_repr.to_string();
        }
        let bits = integer_width_bits(ty).unwrap_or(64);
        let min = if bits >= 128 {
            i128::MIN
        } else {
            -(1i128 << (bits - 1))
        };
        let lhs_is_min = self.new_temp();
        fctx.lines.push(format!(
            "  {lhs_is_min} = icmp eq {llvm_ty} {lhs_repr}, {min}"
        ));
        let rhs_is_minus_one = self.new_temp();
        fctx.lines.push(format!(
            "  {rhs_is_minus_one} = icmp eq {llvm_ty} {rhs_repr}, -1"
        ));
        let overflows = self.new_temp();
        fctx.lines.push(format!(
            "  {overflows} = and i1 {lhs_is_min}, {rhs_is_minus_one}"
        ));
        if op == BinOp::Mod {
            let safe_rhs = self.new_temp();
            fctx.lines.push(format!(
                "  {safe_rhs} = select i1 {overflows}, {llvm_ty} 1, {llvm_ty} {rhs_repr}"
            ));
            return safe_rhs;
        }
        let fail_label = self.new_label("div_overflow");
        let ok_label = self.new_label("div_in_range");
        fctx.lines.push(format!(
            "  br i1 {overflows}, label %{fail_label}, label %{ok_label}"
        ));
        fctx.lines.push(format!("{fail_label}:"));
        self.emit_static_panic(
            &format!(
                "integer_overflow{{op:div,type:{type_name}}}: {type_name} division overflows ({min} / -1)"
            ),
            (span, CheckOf::place(Check::Operation, is_left_out)),
            fctx,
        );
        fctx.lines.push(format!("{ok_label}:"));
        fctx.current_label = ok_label;
        rhs_repr.to_string()
    }

    /// Emits a panic with a constant message followed by `unreachable`.
    pub(super) fn emit_static_panic(
        &mut self,
        message: &str,
        (span, of): (crate::span::Span, CheckOf),
        fctx: &mut FnCtx,
    ) {
        let msg = self.string_literal(message, fctx);
        if let Some((ptr, len, cap)) = self.string_parts(&msg, span, fctx) {
            self.emit_panic_call(&ptr, &len, &cap, (span, of), fctx);
        }
        fctx.lines.push("  unreachable".to_string());
    }

    /// Leaves the function with the owned `value`, which has the return type.
    pub(super) fn emit_return_value(
        &mut self,
        value: Value,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) {
        self.emit_drops_around(Some(&value), 0, fctx);
        if fctx.async_poll_ctx.is_some() {
            self.emit_async_poll_return(value, span, fctx);
        } else if let Some(async_inner) = fctx.async_inner_ret.clone() {
            let async_value = self.build_ready_async_value(value, &async_inner, fctx);
            let repr = async_value
                .repr
                .unwrap_or_else(|| default_value(&async_value.ty));
            fctx.lines
                .push(format!("  ret {} {}", llvm_type(&async_value.ty), repr));
        } else {
            let ret_ty = fctx.ret_ty.clone();
            let repr = coerce_repr(&value, &ret_ty);
            fctx.lines
                .push(format!("  ret {} {}", llvm_type(&ret_ty), repr));
        }
        fctx.terminated = true;
    }

    /// Emits `return [expr]` for a return statement or a `return` expression
    /// and marks the current block terminated.
    pub(super) fn gen_return(
        &mut self,
        expr: Option<&ir::Expr>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) {
        if let Some(expr) = expr {
            let ret_hint = fctx.ret_ty.clone();
            if self.try_emit_musttail_return(expr, fctx) {
                return;
            }
            // The paths of the value can end in a tail call too.
            let is_tail = std::mem::replace(&mut fctx.tail_return_mode, true);
            let value = self.gen_expr_with_expected(expr, Some(&ret_hint), fctx);
            fctx.tail_return_mode = is_tail;
            if let Some(value) = value {
                if fctx.terminated {
                    return;
                }
                let coerced = self.coerce_value_to_expected(value, &ret_hint, expr.span, fctx);
                let Some(value) = coerced else {
                    fctx.terminated = true;
                    return;
                };
                if value.ty != ret_hint {
                    self.diagnostics.push(Diagnostic::error(
                        "E5007",
                        format!(
                            "return type mismatch in codegen: expected '{}', found '{}'",
                            render_type(&ret_hint),
                            render_type(&value.ty)
                        ),
                        self.file,
                        expr.span,
                    ));
                }
                let value = self.own_value(value, fctx);
                self.emit_return_value(value, expr.span, fctx);
                fctx.terminated = true;
            }
        } else {
            self.emit_scope_drops_to_depth(0, fctx);
            if fctx.async_poll_ctx.is_some() {
                self.emit_async_poll_return(
                    Value {
                        ty: LType::Unit,
                        repr: None,
                    },
                    span,
                    fctx,
                );
            } else if let Some(async_inner) = fctx.async_inner_ret.clone() {
                let ready = self.build_ready_async_value(
                    Value {
                        ty: async_inner.clone(),
                        repr: if async_inner == LType::Unit {
                            None
                        } else {
                            Some(default_value(&async_inner))
                        },
                    },
                    &async_inner,
                    fctx,
                );
                fctx.lines.push(format!(
                    "  ret {} {}",
                    llvm_type(&ready.ty),
                    ready.repr.unwrap_or_else(|| default_value(&ready.ty))
                ));
            } else {
                fctx.lines.push("  ret void".to_string());
            }
            fctx.terminated = true;
        }
    }

    /// `$display(x)`: the text of an integer, float, `Bool` or `Char` (the
    /// interpolation `f"{x}"` of a non-String value).
    pub(super) fn gen_display(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let [arg] = args else {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "display expects one argument",
                self.file,
                span,
            ));
            return None;
        };
        let value = self.gen_expr(arg, fctx)?;
        self.gen_display_of(value, span, fctx)
    }

    pub(super) fn gen_display_of(
        &mut self,
        value: Value,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if value.ty == LType::String {
            return Some(self.share_value(value, fctx));
        }
        if let Some(text) = self.gen_core_display(&value, fctx) {
            return Some(text);
        }
        if self.is_derived(crate::core_traits::CoreTrait::Display, &value.ty) {
            return self.gen_derived_display(&value, span, fctx);
        }
        let repr = value
            .repr
            .clone()
            .unwrap_or_else(|| default_value(&value.ty));
        let out_ptr_slot = self.new_temp();
        let out_len_slot = self.new_temp();
        fctx.lines.push(format!("  {} = alloca i8*", out_ptr_slot));
        fctx.lines.push(format!("  {} = alloca i64", out_len_slot));
        let ty = llvm_type(&value.ty);
        if let Some(bits) = integer_width_bits(&value.ty) {
            let unsigned = is_unsigned_integer_type(&value.ty);
            let wide = if bits == 128 {
                repr
            } else {
                let reg = self.new_temp();
                let ext = if unsigned { "zext" } else { "sext" };
                fctx.lines
                    .push(format!("  {reg} = {ext} {ty} {repr} to i128"));
                reg
            };
            fctx.lines.push(format!(
                "  call void @aic_rt_string_i128_to_string(i128 {}, i64 {}, i8** {}, i64* {})",
                wide,
                i64::from(unsigned),
                out_ptr_slot,
                out_len_slot
            ));
        } else if let Some(bits) = float_width_bits(&value.ty) {
            let double = if bits == 32 {
                let reg = self.new_temp();
                fctx.lines
                    .push(format!("  {reg} = fpext float {repr} to double"));
                reg
            } else {
                repr
            };
            fctx.lines.push(format!(
                "  call void @aic_rt_string_float_to_string(double {}, i64 {}, i8** {}, i64* {})",
                double,
                i64::from(bits == 32),
                out_ptr_slot,
                out_len_slot
            ));
        } else if value.ty == LType::Bool {
            let wide = self.new_temp();
            fctx.lines.push(format!("  {wide} = zext i1 {repr} to i64"));
            fctx.lines.push(format!(
                "  call void @aic_rt_string_bool_to_string(i64 {}, i8** {}, i64* {})",
                wide, out_ptr_slot, out_len_slot
            ));
        } else if value.ty == LType::Char {
            fctx.lines.push(format!(
                "  call void @aic_rt_string_from_char({} {}, i8** {}, i64* {})",
                ty, repr, out_ptr_slot, out_len_slot
            ));
        } else {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "cannot display a value of type '{}' in codegen",
                    render_type(&value.ty)
                ),
                self.file,
                span,
            ));
            return None;
        }
        self.load_string_from_out_slots(&out_ptr_slot, &out_len_slot, fctx)
    }

    /// `a + b` on strings: a new string with both byte sequences.
    pub(super) fn gen_string_concat(
        &mut self,
        lhs: Value,
        rhs: Value,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let mut parts = Vec::new();
        for value in [&lhs, &rhs] {
            let repr = value
                .repr
                .clone()
                .unwrap_or_else(|| default_value(&value.ty));
            let ty = llvm_type(&value.ty);
            for idx in 0..3 {
                let reg = self.new_temp();
                fctx.lines
                    .push(format!("  {reg} = extractvalue {ty} {repr}, {idx}"));
                parts.push(reg);
            }
        }
        let out_ptr_slot = self.new_temp();
        let out_len_slot = self.new_temp();
        fctx.lines.push(format!("  {} = alloca i8*", out_ptr_slot));
        fctx.lines.push(format!("  {} = alloca i64", out_len_slot));
        fctx.lines.push(format!(
            "  call void @aic_rt_string_concat(i8* {}, i64 {}, i64 {}, i8* {}, i64 {}, i64 {}, i8** {}, i64* {})",
            parts[0], parts[1], parts[2], parts[3], parts[4], parts[5], out_ptr_slot, out_len_slot
        ));
        let joined = self.load_string_from_out_slots(&out_ptr_slot, &out_len_slot, fctx)?;
        Some(self.temp_value(joined, fctx))
    }

    /// `lhs op rhs`. When `fit` is unknown, integer `+`, `-` and `*` trap on overflow, and a
    /// shift traps on an amount out of range; integer `/` and `%` are guarded per `divisor`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn gen_binary(
        &mut self,
        op: BinOp,
        lhs: Value,
        rhs: Value,
        divisor: DivisorFact,
        fit: Fit,
        fctx: &mut FnCtx,
        span: crate::span::Span,
    ) -> Option<Value> {
        match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                let mut lhs = lhs;
                let mut rhs = rhs;
                if is_integral_type(&lhs.ty) && is_integral_type(&rhs.ty) && lhs.ty != rhs.ty {
                    if let Some(common_ty) = comparison_integral_common_type(&lhs.ty, &rhs.ty) {
                        if let Some(coerced) =
                            self.coerce_value_to_expected(lhs.clone(), &common_ty, span, fctx)
                        {
                            lhs = coerced;
                        }
                        if let Some(coerced) =
                            self.coerce_value_to_expected(rhs.clone(), &common_ty, span, fctx)
                        {
                            rhs = coerced;
                        }
                    }
                }
                if is_float_type(&lhs.ty) && is_float_type(&rhs.ty) && lhs.ty != rhs.ty {
                    if let Some(common_ty) = float_common_type(&lhs.ty, &rhs.ty) {
                        if let Some(coerced) =
                            self.coerce_value_to_expected(lhs.clone(), &common_ty, span, fctx)
                        {
                            lhs = coerced;
                        }
                        if let Some(coerced) =
                            self.coerce_value_to_expected(rhs.clone(), &common_ty, span, fctx)
                        {
                            rhs = coerced;
                        }
                    } else {
                        self.diagnostics.push(Diagnostic::error(
                            "E5006",
                            "arithmetic codegen expects matching float widths",
                            self.file,
                            span,
                        ));
                        return None;
                    }
                }
                match (&lhs.ty, &rhs.ty) {
                    (lhs_ty, rhs_ty) if lhs_ty == rhs_ty && is_integral_type(lhs_ty) => {
                        let inst = match op {
                            BinOp::Add => "add",
                            BinOp::Sub => "sub",
                            BinOp::Mul => "mul",
                            BinOp::Div => {
                                if is_unsigned_integer_type(lhs_ty) {
                                    "udiv"
                                } else {
                                    "sdiv"
                                }
                            }
                            BinOp::Mod => {
                                if is_unsigned_integer_type(lhs_ty) {
                                    "urem"
                                } else {
                                    "srem"
                                }
                            }
                            _ => unreachable!(),
                        };
                        let lhs_repr = lhs.repr.unwrap_or_else(|| "0".to_string());
                        let mut rhs_repr = rhs.repr.unwrap_or_else(|| "0".to_string());
                        if let Some(arith) = ArithOp::from_bin_op(op) {
                            let reg = self.emit_trapping_int_op(
                                arith, lhs_ty, &lhs_repr, &rhs_repr, fit, span, fctx,
                            );
                            return Some(Value {
                                ty: lhs_ty.clone(),
                                repr: Some(reg),
                            });
                        }
                        if matches!(op, BinOp::Div | BinOp::Mod) {
                            rhs_repr = self.emit_integer_division_guards(
                                op, lhs_ty, &lhs_repr, &rhs_repr, divisor, span, fctx,
                            );
                        }
                        let reg = self.new_temp();
                        fctx.lines.push(format!(
                            "  {} = {} {} {}, {}",
                            reg,
                            inst,
                            llvm_type(lhs_ty),
                            lhs_repr,
                            rhs_repr
                        ));
                        Some(Value {
                            ty: lhs_ty.clone(),
                            repr: Some(reg),
                        })
                    }
                    (lhs_ty, rhs_ty)
                        if lhs_ty == rhs_ty
                            && is_float_type(lhs_ty)
                            && !matches!(op, BinOp::Mod) =>
                    {
                        let inst = match op {
                            BinOp::Add => "fadd",
                            BinOp::Sub => "fsub",
                            BinOp::Mul => "fmul",
                            BinOp::Div => "fdiv",
                            _ => unreachable!(),
                        };
                        let reg = self.new_temp();
                        fctx.lines.push(format!(
                            "  {} = {} {} {}, {}",
                            reg,
                            inst,
                            llvm_type(lhs_ty),
                            lhs.repr.unwrap_or_else(|| default_value(lhs_ty)),
                            rhs.repr.unwrap_or_else(|| default_value(rhs_ty))
                        ));
                        Some(Value {
                            ty: lhs_ty.clone(),
                            repr: Some(reg),
                        })
                    }
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            "E5006",
                            "arithmetic codegen expects matching integer or float operands",
                            self.file,
                            span,
                        ));
                        None
                    }
                }
            }
            BinOp::BitAnd
            | BinOp::BitOr
            | BinOp::BitXor
            | BinOp::Shl
            | BinOp::Shr
            | BinOp::Ushr => {
                if lhs.ty != rhs.ty || !is_integral_type(&lhs.ty) {
                    self.diagnostics.push(Diagnostic::error(
                        "E5006",
                        "bitwise codegen only supports matching integer operands",
                        self.file,
                        span,
                    ));
                    return None;
                }
                let inst = match op {
                    BinOp::BitAnd => "and",
                    BinOp::BitOr => "or",
                    BinOp::BitXor => "xor",
                    BinOp::Shl => "shl",
                    BinOp::Shr => {
                        if is_unsigned_integer_type(&lhs.ty) {
                            "lshr"
                        } else {
                            "ashr"
                        }
                    }
                    BinOp::Ushr => "lshr",
                    _ => unreachable!(),
                };
                let lhs_repr = lhs.repr.unwrap_or_else(|| "0".to_string());
                let rhs_repr = rhs.repr.unwrap_or_else(|| "0".to_string());
                let is_proven = fit != Fit::Unknown;
                if op.is_shift() && (!is_proven || self.checks_proofs()) {
                    let check = (span, CheckOf::place(Check::Operation, is_proven));
                    self.emit_shift_guard(op, &lhs.ty, &rhs_repr, check, fctx);
                }
                let reg = self.new_temp();
                fctx.lines.push(format!(
                    "  {reg} = {inst} {} {lhs_repr}, {rhs_repr}",
                    llvm_type(&lhs.ty)
                ));
                Some(Value {
                    ty: lhs.ty,
                    repr: Some(reg),
                })
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let mut lhs = lhs;
                let mut rhs = rhs;
                if is_integral_type(&lhs.ty) && is_integral_type(&rhs.ty) && lhs.ty != rhs.ty {
                    if let Some(common_ty) = comparison_integral_common_type(&lhs.ty, &rhs.ty) {
                        if let Some(coerced) =
                            self.coerce_value_to_expected(lhs.clone(), &common_ty, span, fctx)
                        {
                            lhs = coerced;
                        }
                        if let Some(coerced) =
                            self.coerce_value_to_expected(rhs.clone(), &common_ty, span, fctx)
                        {
                            rhs = coerced;
                        }
                    }
                }
                if is_float_type(&lhs.ty) && is_float_type(&rhs.ty) && lhs.ty != rhs.ty {
                    if let Some(common_ty) = float_common_type(&lhs.ty, &rhs.ty) {
                        if let Some(coerced) =
                            self.coerce_value_to_expected(lhs.clone(), &common_ty, span, fctx)
                        {
                            lhs = coerced;
                        }
                        if let Some(coerced) =
                            self.coerce_value_to_expected(rhs.clone(), &common_ty, span, fctx)
                        {
                            rhs = coerced;
                        }
                    } else {
                        self.diagnostics.push(Diagnostic::error(
                            "E5006",
                            "comparison codegen expects matching float widths",
                            self.file,
                            span,
                        ));
                        return None;
                    }
                }
                if lhs.ty == LType::String && rhs.ty == LType::String {
                    let lhs_repr = lhs.repr.unwrap_or_else(|| default_value(&lhs.ty));
                    let rhs_repr = rhs.repr.unwrap_or_else(|| default_value(&rhs.ty));
                    let lhs_ptr = self.new_temp();
                    let lhs_len = self.new_temp();
                    let lhs_cap = self.new_temp();
                    let rhs_ptr = self.new_temp();
                    let rhs_len = self.new_temp();
                    let rhs_cap = self.new_temp();
                    let lhs_llvm_ty = llvm_type(&lhs.ty);
                    let rhs_llvm_ty = llvm_type(&rhs.ty);
                    fctx.lines.push(format!(
                        "  {} = extractvalue {} {}, 0",
                        lhs_ptr, lhs_llvm_ty, &lhs_repr
                    ));
                    fctx.lines.push(format!(
                        "  {} = extractvalue {} {}, 1",
                        lhs_len, lhs_llvm_ty, &lhs_repr
                    ));
                    fctx.lines.push(format!(
                        "  {} = extractvalue {} {}, 2",
                        lhs_cap, lhs_llvm_ty, &lhs_repr
                    ));
                    fctx.lines.push(format!(
                        "  {} = extractvalue {} {}, 0",
                        rhs_ptr, rhs_llvm_ty, &rhs_repr
                    ));
                    fctx.lines.push(format!(
                        "  {} = extractvalue {} {}, 1",
                        rhs_len, rhs_llvm_ty, &rhs_repr
                    ));
                    fctx.lines.push(format!(
                        "  {} = extractvalue {} {}, 2",
                        rhs_cap, rhs_llvm_ty, &rhs_repr
                    ));
                    let cmp = self.new_temp();
                    fctx.lines.push(format!(
                        "  {} = call i64 @aic_rt_string_compare(i8* {}, i64 {}, i64 {}, i8* {}, i64 {}, i64 {})",
                        cmp, lhs_ptr, lhs_len, lhs_cap, rhs_ptr, rhs_len, rhs_cap
                    ));
                    // Byte-wise lexicographic order (UTF-8 keeps code point order).
                    let pred = match op {
                        BinOp::Eq => "eq",
                        BinOp::Ne => "ne",
                        BinOp::Lt => "slt",
                        BinOp::Le => "sle",
                        BinOp::Gt => "sgt",
                        _ => "sge",
                    };
                    let reg = self.new_temp();
                    fctx.lines
                        .push(format!("  {} = icmp {} i64 {}, 0", reg, pred, cmp));
                    return Some(Value {
                        ty: LType::Bool,
                        repr: Some(reg),
                    });
                }

                let (cmp, ty) = match (&lhs.ty, &rhs.ty) {
                    (lhs_ty, rhs_ty) if lhs_ty == rhs_ty && is_integral_type(lhs_ty) => {
                        let cmp = match op {
                            BinOp::Eq => "eq",
                            BinOp::Ne => "ne",
                            BinOp::Lt => {
                                if is_unsigned_integer_type(lhs_ty) {
                                    "ult"
                                } else {
                                    "slt"
                                }
                            }
                            BinOp::Le => {
                                if is_unsigned_integer_type(lhs_ty) {
                                    "ule"
                                } else {
                                    "sle"
                                }
                            }
                            BinOp::Gt => {
                                if is_unsigned_integer_type(lhs_ty) {
                                    "ugt"
                                } else {
                                    "sgt"
                                }
                            }
                            BinOp::Ge => {
                                if is_unsigned_integer_type(lhs_ty) {
                                    "uge"
                                } else {
                                    "sge"
                                }
                            }
                            _ => unreachable!(),
                        };
                        (cmp, llvm_type(lhs_ty))
                    }
                    (lhs_ty, rhs_ty) if lhs_ty == rhs_ty && is_float_type(lhs_ty) => {
                        let cmp = match op {
                            BinOp::Eq => "oeq",
                            BinOp::Ne => "une",
                            BinOp::Lt => "olt",
                            BinOp::Le => "ole",
                            BinOp::Gt => "ogt",
                            BinOp::Ge => "oge",
                            _ => unreachable!(),
                        };
                        (cmp, llvm_type(lhs_ty))
                    }
                    (LType::Bool, LType::Bool) if matches!(op, BinOp::Eq | BinOp::Ne) => {
                        let cmp = if matches!(op, BinOp::Eq) { "eq" } else { "ne" };
                        (cmp, "i1".to_string())
                    }
                    (LType::Char, LType::Char) => {
                        let cmp = match op {
                            BinOp::Eq => "eq",
                            BinOp::Ne => "ne",
                            BinOp::Lt => "slt",
                            BinOp::Le => "sle",
                            BinOp::Gt => "sgt",
                            BinOp::Ge => "sge",
                            _ => unreachable!(),
                        };
                        (cmp, "i32".to_string())
                    }
                    _ => return self.gen_core_operator(op, &lhs, rhs, span, fctx),
                };
                let reg = self.new_temp();
                let is_float_cmp = is_float_type(&lhs.ty) && is_float_type(&rhs.ty);
                let (inst, lhs_repr, rhs_repr) = if is_float_cmp {
                    (
                        "fcmp",
                        lhs.repr.unwrap_or_else(|| default_value(&lhs.ty)),
                        rhs.repr.unwrap_or_else(|| default_value(&rhs.ty)),
                    )
                } else {
                    (
                        "icmp",
                        lhs.repr.unwrap_or_else(|| default_value(&lhs.ty)),
                        rhs.repr.unwrap_or_else(|| default_value(&rhs.ty)),
                    )
                };
                fctx.lines.push(format!(
                    "  {} = {} {} {} {}, {}",
                    reg, inst, cmp, ty, lhs_repr, rhs_repr
                ));
                Some(Value {
                    ty: LType::Bool,
                    repr: Some(reg),
                })
            }
            BinOp::And | BinOp::Or => unreachable!("`gen_logical` makes a branch for `{op:?}`"),
        }
    }

    /// A call that the checker resolved to a user (non-std) function must
    /// reach that function, even when std lowers a builtin with the same
    /// bare name (`size`, `get`, `count`, ...). This holds for qualified
    /// calls too: `codec.encode(p)` into a user module named `codec` is
    /// not `json.encode`. A function of std with a contract checks its
    /// clauses itself, so its intrinsic cannot stand for it either.
    fn call_must_reach_function(&self, call_symbol: Option<ir::SymbolId>) -> bool {
        let Some(symbol) = call_symbol else {
            return false;
        };
        let module = self.function_modules_by_symbol.get(&symbol);
        self.functions_with_contract.contains(&symbol)
            || module.is_some_and(|module| module != "std" && !module.starts_with("std."))
    }

    pub(super) fn gen_call(
        &mut self,
        call_path: &[String],
        args: &[ir::Expr],
        call_symbol: Option<ir::SymbolId>,
        span: crate::span::Span,
        expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if let Some((name, method, type_args)) = self.called_trait_item(call_symbol) {
            self.call_type_args.push(type_args);
            let value = self.gen_call(&[name], args, Some(method), span, expected_ty, fctx);
            self.call_type_args.pop();
            return value;
        }
        let recorded = self.record_builtin_call_arg_types(call_path, args, call_symbol);
        let value = self.gen_call_lowered(call_path, args, call_symbol, span, expected_ty, fctx);
        for node in recorded {
            self.builtin_call_arg_types.remove(&node);
        }
        // Builtins return owned values. A call of a user function already
        // made its result a temporary, which this keeps.
        value.map(|value| self.temp_value(value, fctx))
    }

    /// Records the parameter type of each argument of a call that may lower to
    /// a builtin, for `gen_expr_with_expected`: the types of numbers, structs
    /// and enums. Builtin lowerings generate their arguments without an expected
    /// type: without this, an untyped literal passed to a fixed-width parameter
    /// (`buffer.buf_write_u8(buf, 1)`) was lowered as `Int` and rejected with
    /// `E5011`, and so was a narrower integer the checker widens into the
    /// parameter (`UInt8` for `UInt16`). The elements of `[]` in
    /// `string.join([], ",")` have no other type than the one of the parameter.
    /// Returns the nodes it recorded.
    fn record_builtin_call_arg_types(
        &mut self,
        call_path: &[String],
        args: &[ir::Expr],
        call_symbol: Option<ir::SymbolId>,
    ) -> Vec<ir::NodeId> {
        if self.call_must_reach_function(call_symbol) {
            return Vec::new();
        }
        let Some(name) = call_path.last() else {
            return Vec::new();
        };
        // A resolved generic callee has no signature: its bare name must not
        // pick up another function's (`vec.get` is not `map.get`).
        let params = match call_symbol {
            Some(symbol) => self
                .fn_sigs_by_symbol
                .get(&symbol)
                .map(|sig| sig.params.iter().cloned().map(Some).collect::<Vec<_>>())
                .or_else(|| self.generic_fn_numeric_params.get(&symbol).cloned()),
            None => self
                .fn_sig(name)
                .map(|sig| sig.params.iter().cloned().map(Some).collect::<Vec<_>>()),
        };
        let Some(params) = params else {
            return Vec::new();
        };
        if params.len() != args.len() {
            return Vec::new();
        }
        let mut recorded = Vec::new();
        for (arg, param) in args.iter().zip(params) {
            let Some(param) = param else {
                continue;
            };
            let is_typed = is_integral_type(&param)
                || is_float_type(&param)
                || matches!(param, LType::Struct(_) | LType::Enum(_));
            if !is_typed || self.builtin_call_arg_types.contains_key(&arg.node) {
                continue;
            }
            self.builtin_call_arg_types.insert(arg.node, param);
            recorded.push(arg.node);
        }
        recorded
    }

    /// Lowers an argument of a builtin call as `gen_call` lowers the
    /// argument of a user call: the parameter type is the expected type
    /// (unless the checker recorded the argument's own type), and an integer
    /// that widens losslessly into the parameter is converted, as the
    /// checker's widening rule for values allows. Any other value is
    /// returned unchanged, so the builtin still reports a real mismatch.
    fn gen_builtin_call_arg(
        &mut self,
        expr: &ir::Expr,
        param_ty: &LType,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let expected = if self.program.expr_type_hints.contains_key(&expr.node) {
            None
        } else {
            Some(param_ty)
        };
        let value = self.gen_expr_with_expected(expr, expected, fctx)?;
        if value.ty == *param_ty || !integer_value_widens_losslessly(param_ty, &value.ty) {
            return Some(value);
        }
        self.coerce_value_to_expected(value, param_ty, expr.span, fctx)
    }

    fn gen_call_lowered(
        &mut self,
        call_path: &[String],
        args: &[ir::Expr],
        call_symbol: Option<ir::SymbolId>,
        span: crate::span::Span,
        expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let Some(name) = call_path.last().map(String::as_str) else {
            self.diagnostics.push(Diagnostic::error(
                "E5003",
                "callee path cannot be empty",
                self.file,
                span,
            ));
            return None;
        };
        let must_reach_function = self.call_must_reach_function(call_symbol);
        let exact_sig = call_symbol.and_then(|symbol| self.fn_sigs_by_symbol.get(&symbol).cloned());
        // A generic function has no exact signature. A signature found by name
        // is the one of another function: `concurrent.arc_new` is not the
        // intrinsic for a `String`, and `concurrent.join` is not `path.join`.
        let intrinsic = qualified_builtin_intrinsic(call_path);
        let calls_generic_function = call_symbol.is_some() && exact_sig.is_none();
        let builtin_name = if must_reach_function
            || (calls_generic_function && self.fn_sigs.contains_key(intrinsic.unwrap_or(name)))
        {
            ""
        } else {
            match intrinsic {
                // A qualified call such as `proc.wait(h)` may lower straight to
                // its intrinsic only when the std wrapper has the intrinsic's
                // signature. Wrappers that convert arguments or results
                // (`ProcHandle` -> `Int`, `Int` -> `ProcExitStatus`) must run.
                Some(intrinsic)
                    if !self.wrapper_matches_intrinsic(exact_sig.as_ref(), intrinsic) =>
                {
                    ""
                }
                Some(intrinsic) => intrinsic,
                None => name,
            }
        };
        let _sig_guard = if let Some(sig) = exact_sig.clone() {
            self.call_sig_overrides.push(CallSigOverride {
                name: name.to_string(),
                sig,
            });
            CallSigOverrideGuard {
                stack: &mut self.call_sig_overrides as *mut _,
                pushed: true,
            }
        } else {
            CallSigOverrideGuard {
                stack: std::ptr::null_mut(),
                pushed: false,
            }
        };

        if let Some(value) = self.gen_variant_constructor(name, args, expected_ty, span, fctx) {
            return value;
        }

        if let Some(value) =
            self.gen_mutable_receiver_function_call(name, call_symbol, args, span, fctx)
        {
            return value;
        }

        if name == "aic_for_into_iter" {
            return self.gen_for_into_iter_call(args, call_symbol, span, expected_ty, fctx);
        }
        if name == "aic_for_next_iter" {
            return self.gen_for_next_iter_call(args, call_symbol, span, expected_ty, fctx);
        }
        if name == crate::ast::TEMPLATE_FORMAT_BUILTIN {
            return self.gen_template_format_call(args, span, fctx);
        }

        if builtin_name == "print_int" || name == "aic_io_print_int_intrinsic" {
            if args.len() != 1 {
                self.diagnostics.push(Diagnostic::error(
                    "E5010",
                    "print_int expects one argument",
                    self.file,
                    span,
                ));
                return None;
            }
            let arg = self.gen_expr(&args[0], fctx)?;
            if arg.ty != LType::Int {
                self.diagnostics.push(Diagnostic::error(
                    "E5011",
                    "print_int expects Int",
                    self.file,
                    args[0].span,
                ));
                return None;
            }
            fctx.lines.push(format!(
                "  call void @aic_rt_print_int(i64 {})",
                arg.repr.unwrap_or_else(|| "0".to_string())
            ));
            return Some(Value {
                ty: LType::Unit,
                repr: None,
            });
        }

        if builtin_name == "print_str" || name == "aic_io_print_str_intrinsic" {
            if args.len() != 1 {
                self.diagnostics.push(Diagnostic::error(
                    "E5010",
                    "print_str expects one argument",
                    self.file,
                    span,
                ));
                return None;
            }
            let arg = self.gen_expr(&args[0], fctx)?;
            if arg.ty != LType::String {
                self.diagnostics.push(Diagnostic::error(
                    "E5011",
                    "print_str expects String",
                    self.file,
                    args[0].span,
                ));
                return None;
            }
            let (ptr, len, cap) = self.string_parts(&arg, args[0].span, fctx)?;
            fctx.lines.push(format!(
                "  call void @aic_rt_print_str(i8* {}, i64 {}, i64 {})",
                ptr, len, cap
            ));
            return Some(Value {
                ty: LType::Unit,
                repr: None,
            });
        }

        if builtin_name == "print_float" || name == "aic_io_print_float_intrinsic" {
            if args.len() != 1 {
                self.diagnostics.push(Diagnostic::error(
                    "E5010",
                    "print_float expects one argument",
                    self.file,
                    span,
                ));
                return None;
            }
            let arg = self.gen_expr(&args[0], fctx)?;
            if !is_float_type(&arg.ty) {
                self.diagnostics.push(Diagnostic::error(
                    "E5011",
                    "print_float expects Float32, Float64, or Float",
                    self.file,
                    args[0].span,
                ));
                return None;
            }
            let arg = self.coerce_value_to_expected(arg, &LType::Float64, args[0].span, fctx)?;
            let repr = arg.repr.unwrap_or_else(|| default_value(&LType::Float64));
            fctx.lines
                .push(format!("  call void @aic_rt_print_float(double {})", repr));
            return Some(Value {
                ty: LType::Unit,
                repr: None,
            });
        }

        if builtin_name == "len" {
            if args.len() != 1 {
                self.diagnostics.push(Diagnostic::error(
                    "E5010",
                    "len expects one argument",
                    self.file,
                    span,
                ));
                return None;
            }
            let arg = self.gen_expr(&args[0], fctx)?;
            if arg.ty != LType::String {
                self.diagnostics.push(Diagnostic::error(
                    "E5011",
                    "len expects String",
                    self.file,
                    args[0].span,
                ));
                return None;
            }
            let (_, len, _) = self.string_parts(&arg, args[0].span, fctx)?;
            return Some(Value {
                ty: LType::Int,
                repr: Some(len),
            });
        }

        if let Some(result) = self.gen_string_builtin_call(builtin_name, args, span, fctx) {
            return result;
        }
        if let Some(result) = self.gen_char_builtin_call(builtin_name, args, span, fctx) {
            return result;
        }
        if let Some(result) = self.gen_math_builtin_call(builtin_name, args, span, fctx) {
            return result;
        }

        if let Some(target) = name.strip_prefix(crate::ast::CAST_BUILTIN_PREFIX) {
            return self.gen_numeric_conversion_call("exact", target, args, span, fctx);
        }
        if name == crate::ast::FOR_RANGE_STEP_BUILTIN {
            return self.gen_for_range_step_call(args, span, fctx);
        }
        if name == crate::ast::OUTER_MEASURE_BUILTIN {
            return self.gen_outer_measure_call(fctx);
        }
        if name == crate::ast::FOR_DISCARD_ITEM_BUILTIN {
            return self.gen_for_discard_item_call(args, span, fctx);
        }
        if let Some(core) = crate::core_traits::CoreTrait::from_builtin(name) {
            return self.gen_core_builtin(core, args, span, fctx);
        }
        if let Some(rest) = name.strip_prefix(crate::ast::CONVERT_BUILTIN_PREFIX) {
            let (mode, target) = rest.split_once(':').unwrap_or((rest, ""));
            return self.gen_numeric_conversion_call(mode, target, args, span, fctx);
        }
        if let Some(spec) = name.strip_prefix(crate::ast::ARITH_BUILTIN_PREFIX) {
            return self.gen_arith_method_call(spec, args, span, fctx);
        }
        if name == crate::ast::INDEX_PANIC_BUILTIN {
            let check = (span, CheckOf::Place(Check::Index));
            self.emit_static_panic(super::generator_place::INDEX_OUT_OF_BOUNDS, check, fctx);
            fctx.terminated = true;
            return Some(Value {
                ty: LType::Unit,
                repr: None,
            });
        }

        if builtin_name == "panic"
            || builtin_name == crate::typecheck::UNREACHABLE_BUILTIN
            || name == "aic_io_panic_intrinsic"
            // `io.panic(..)`. The function in `std` would not know this line.
            || builtin_name == "aic_io_panic_intrinsic"
        {
            if args.len() != 1 {
                self.diagnostics.push(Diagnostic::error(
                    "E5010",
                    "panic expects one argument",
                    self.file,
                    span,
                ));
                return None;
            }
            let arg = self.gen_expr(&args[0], fctx)?;
            if arg.ty != LType::String {
                self.diagnostics.push(Diagnostic::error(
                    "E5011",
                    "panic expects String",
                    self.file,
                    args[0].span,
                ));
                return None;
            }
            let (ptr, len, cap) = self.string_parts(&arg, args[0].span, fctx)?;
            let check = (args[0].span, CheckOf::Place(Check::Panic));
            self.emit_panic_call(&ptr, &len, &cap, check, fctx);
            fctx.lines.push("  unreachable".to_string());
            fctx.terminated = true;
            return Some(Value {
                ty: LType::Unit,
                repr: None,
            });
        }

        if let Some(result) = self.gen_io_builtin_call(builtin_name, args, span, fctx) {
            return result;
        }

        if let Some(result) = self.gen_time_builtin_call(builtin_name, args, span, fctx) {
            return result;
        }
        if let Some(result) = self.gen_signal_builtin_call(builtin_name, args, span, fctx) {
            return result;
        }
        if let Some(result) = self.gen_rand_builtin_call(builtin_name, args, span, fctx) {
            return result;
        }
        if let Some(result) =
            self.gen_concurrency_builtin_call(builtin_name, args, span, expected_ty, fctx)
        {
            return result;
        }
        if let Some(result) =
            self.gen_handle_builtin_call(builtin_name, args, span, expected_ty, fctx)
        {
            return result;
        }
        if builtin_name == "aic_conc_guard_end_intrinsic" {
            return self.gen_guard_end_call(args, span, fctx);
        }
        if let Some(result) = self.gen_fs_dir_builtin_call(builtin_name, args, span, fctx) {
            return result;
        }
        if let Some(result) = self.gen_fs_builtin_call(builtin_name, args, span, fctx) {
            return result;
        }
        if let Some(result) = self.gen_env_builtin_call(builtin_name, args, span, fctx) {
            return result;
        }
        if let Some(result) = self.gen_map_builtin_call(builtin_name, args, span, expected_ty, fctx)
        {
            return result;
        }
        if builtin_name == generator_panic::CATCH_INTRINSIC {
            return self.gen_catch_call(args, span, fctx);
        }
        if builtin_name == "aic_box_new_intrinsic" {
            return self.gen_new_box_call(args, span, expected_ty, fctx);
        }
        if let Some(result) = self.gen_vec_builtin_call(builtin_name, args, span, expected_ty, fctx)
        {
            return result;
        }
        if let Some(result) = self.gen_path_builtin_call(builtin_name, args, span, fctx) {
            return result;
        }
        if let Some(result) = self.gen_proc_builtin_call(builtin_name, args, span, fctx) {
            return result;
        }
        if let Some(result) = self.gen_net_builtin_call(builtin_name, args, span, fctx) {
            return result;
        }
        if let Some(result) = self.gen_tls_builtin_call(builtin_name, args, span, fctx) {
            return result;
        }
        if let Some(result) = self.gen_buffer_builtin_call(builtin_name, args, span, fctx) {
            return result;
        }
        if let Some(result) = self.gen_crypto_builtin_call(builtin_name, args, span, fctx) {
            return result;
        }
        if let Some(result) =
            self.gen_json_builtin_call(builtin_name, call_symbol, args, span, fctx)
        {
            return result;
        }
        if let Some(result) = self.gen_regex_builtin_call(builtin_name, args, span, fctx) {
            return result;
        }
        if let Some(result) = self.gen_testing_builtin_call(builtin_name, args, fctx) {
            return result;
        }

        let sig_hint = self.callee_sig(name, call_symbol);
        let dyn_params = match expected_ty {
            Some(expected) if exact_sig.is_none() => {
                self.dyn_params_of_generic_call(name, call_symbol, expected, span)
            }
            _ => BTreeMap::new(),
        };
        let mut values = Vec::new();
        for (idx, expr) in args.iter().enumerate() {
            if let Some(param) = dyn_params.get(&idx) {
                let value = self.gen_expr_with_expected(expr, Some(param), fctx)?;
                values.push(self.coerce_value_to_expected(value, param, expr.span, fctx)?);
                continue;
            }
            // A checker hint (the argument's type once the call's generics
            // are fixed) is exact; the signature's parameter type may still
            // contain the callee's type variables.
            let expected_hint = sig_hint
                .as_ref()
                .and_then(|sig| sig.params.get(idx))
                .filter(|_| !self.program.expr_type_hints.contains_key(&expr.node));
            values.push(self.gen_argument(expr, expected_hint, fctx)?);
        }
        // A call the checker resolved to a non-generic function has an exact
        // signature. It must not pick up a generic instance of another
        // function with the same bare name (std `first[T]` vs a user `first`).
        let generic_instance = if exact_sig.is_some() {
            None
        } else {
            self.resolve_generic_instance(name, call_symbol, &values, expected_ty, span)
        };
        if let Some(instance) = generic_instance {
            let mut operands = Vec::with_capacity(values.len());
            for (idx, (value, expected)) in values.iter().zip(instance.params.iter()).enumerate() {
                let Some(coerced) =
                    self.coerce_value_to_expected(value.clone(), expected, args[idx].span, fctx)
                else {
                    return None;
                };
                if !self.types_compatible_for_codegen(expected, &coerced.ty, args[idx].span) {
                    self.diagnostics.push(Diagnostic::error(
                        "E5014",
                        format!(
                            "argument type mismatch for call to '{}': expected '{}', found '{}'",
                            name,
                            render_type(expected),
                            render_type(&coerced.ty)
                        ),
                        self.file,
                        args[idx].span,
                    ));
                    return None;
                }
                operands.push((coerced, expected.clone()));
            }
            let symbol = instance.symbol;
            let modes = self.modes_of_symbol(symbol).to_vec();
            let rendered_args = self.call_operands(operands, Some(symbol), &modes, None, fctx);
            self.finish_borrows(&values, fctx);
            self.keep_lent_values(&values, None, fctx);

            let llvm_name = mangle(&instance.mangled);
            self.hand_measure_over(Some(symbol), fctx);
            self.pass_call_place(Some(symbol), span, fctx);
            if instance.ret == LType::Unit {
                fctx.lines.push(format!(
                    "  call void @{}({})",
                    llvm_name,
                    rendered_args.join(", ")
                ));
                return Some(Value {
                    ty: LType::Unit,
                    repr: None,
                });
            }

            let reg = self.new_temp();
            fctx.lines.push(format!(
                "  {} = call {} @{}({})",
                reg,
                llvm_type(&instance.ret),
                llvm_name,
                rendered_args.join(", ")
            ));
            let result = Value {
                ty: instance.ret,
                repr: Some(reg),
            };
            return Some(self.temp_value(result, fctx));
        }
        let Some(sig) = self.callee_sig(name, call_symbol) else {
            self.report_missing_callee(name, call_symbol, span);
            return None;
        };

        if sig.is_intrinsic {
            let abi = sig
                .intrinsic_abi
                .clone()
                .unwrap_or_else(|| "<unknown>".to_string());
            self.diagnostics.push(
                Diagnostic::error(
                    "E5020",
                    format!(
                        "missing runtime lowering for intrinsic '{}' (abi '{}')",
                        name, abi
                    ),
                    self.file,
                    span,
                )
                .with_help(
                    "add backend lowering for this intrinsic or call a supported std API wrapper",
                ),
            );
            return None;
        }

        if values.len() != sig.params.len() {
            self.diagnostics.push(Diagnostic::error(
                "E5013",
                format!(
                    "call to '{}' arity mismatch: expected {}, got {}",
                    name,
                    sig.params.len(),
                    values.len()
                ),
                self.file,
                span,
            ));
            return None;
        }

        let mut operands = Vec::with_capacity(values.len());
        for (idx, value) in values.iter().enumerate() {
            let expected = &sig.params[idx];
            let Some(coerced) =
                self.coerce_value_to_expected(value.clone(), expected, args[idx].span, fctx)
            else {
                return None;
            };
            if !self.types_compatible_for_codegen(expected, &coerced.ty, args[idx].span) {
                self.diagnostics.push(Diagnostic::error(
                    "E5014",
                    format!("argument type mismatch for call to '{}'", name),
                    self.file,
                    args[idx].span,
                ));
                return None;
            }
            operands.push((coerced, expected.clone()));
        }

        let llvm_name = call_symbol
            .and_then(|symbol| self.fn_llvm_names.get(&symbol).cloned())
            .unwrap_or_else(|| mangle(name));
        let rendered_args = if sig.is_extern {
            // C functions borrow their arguments.
            let operands = operands.iter();
            operands
                .map(|(value, ty)| slot_operand(value, ty))
                .collect()
        } else {
            let modes = self.modes_of(&llvm_name).to_vec();
            self.call_operands(operands, call_symbol, &modes, None, fctx)
        };
        self.finish_borrows(&values, fctx);
        self.keep_lent_values(&values, None, fctx);
        self.hand_measure_over(call_symbol, fctx);
        self.pass_call_place(call_symbol, span, fctx);
        if sig.ret == LType::Unit {
            fctx.lines.push(format!(
                "  call void @{}({})",
                llvm_name,
                rendered_args.join(", ")
            ));
            Some(Value {
                ty: LType::Unit,
                repr: None,
            })
        } else {
            let reg = self.new_temp();
            fctx.lines.push(format!(
                "  {} = call {} @{}({})",
                reg,
                llvm_type(&sig.ret),
                llvm_name,
                rendered_args.join(", ")
            ));
            let result = Value {
                ty: sig.ret,
                repr: Some(reg),
            };
            Some(self.temp_value(result, fctx))
        }
    }

    pub(super) fn is_module_qualified_callee(&self, callee: &ir::Expr, fctx: &FnCtx) -> bool {
        let Some(path) = extract_callee_path(callee) else {
            return false;
        };
        if path.len() < 2 {
            return false;
        }
        let qualifier = &path[..path.len() - 1];
        if qualifier.len() == 1 && find_local(&fctx.vars, &qualifier[0]).is_some() {
            return false;
        }
        let qualifier_joined = qualifier.join(".");
        if qualifier_joined == "std" || qualifier_joined.starts_with("std.") {
            return true;
        }
        if self
            .program
            .imports
            .iter()
            .any(|import| import.join(".") == qualifier_joined)
        {
            return true;
        }
        if qualifier.len() == 1 {
            let alias = &qualifier[0];
            return self
                .program
                .imports
                .iter()
                .any(|import| import.last().map(|tail| tail == alias).unwrap_or(false));
        }
        false
    }

    /// Emits `base.field(args)` as a call to `Type::field`. `symbol` is the
    /// checker's resolution of the method call.
    pub(super) fn gen_method_call(
        &mut self,
        base: &ir::Expr,
        field: &str,
        args: &[ir::Expr],
        symbol: Option<ir::SymbolId>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if let Some(value) = self.gen_mutable_receiver_method_call(base, args, symbol, span, fctx) {
            return value;
        }
        let receiver = self.gen_expr(base, fctx)?;
        if let (LType::DynTrait(trait_name), None) = (&receiver.ty, symbol) {
            let trait_name = trait_name.clone();
            return self.gen_dyn_trait_method_call(receiver, &trait_name, field, args, span, fctx);
        }
        let Some((method, symbol)) = self.called_method(symbol, &receiver.ty) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "E5012",
                    format!(
                        "internal error: no method for the call of '{field}' on a value of type '{}'",
                        render_type(&receiver.ty)
                    ),
                    self.file,
                    span,
                )
                .with_help("this is a defect of the compiler"),
            );
            return None;
        };
        let mut values = vec![receiver];
        self.gen_args_after_receiver(&method, Some(symbol), args, &mut values, fctx)?;
        self.gen_named_function_call_with_values(&method, Some(symbol), values, span, fctx)
    }

    /// The method that runs for a call of `symbol` on a value of type `ty`, with
    /// its name. The checker chose `symbol`. A method of a trait, which a call
    /// through a bound names, stands for that of the `impl` for `ty` and for the
    /// other type arguments of the trait, which the checker has with the call.
    pub(super) fn called_method(
        &self,
        symbol: Option<ir::SymbolId>,
        ty: &LType,
    ) -> Option<(String, ir::SymbolId)> {
        let symbol = symbol?;
        let method = match self.program.trait_method_impls.get(&symbol) {
            Some(impls) => {
                let of_call = self.call_type_args.last().and_then(Option::as_ref);
                impls.find(&Self::impl_types(symbol, ty, of_call))?
            }
            None => symbol,
        };
        let func = self.functions_by_symbol.get(&method)?;
        Some((func.name.clone(), method))
    }

    /// The function of an `impl` that runs for `T::zero()`, where `symbol` is the item
    /// of the trait, with its name and its type arguments. `None` for other calls.
    fn called_trait_item(
        &self,
        symbol: Option<ir::SymbolId>,
    ) -> Option<(String, ir::SymbolId, Option<ir::CallTypeArgs>)> {
        let of_call = self.call_type_args.last()?.as_ref()?;
        let own = of_call
            .own
            .as_ref()
            .filter(|_| symbol == Some(of_call.callee))?;
        let impls = self.program.trait_method_impls.get(&of_call.callee)?;
        let types: Vec<_> = (std::iter::once(own).chain(&of_call.types))
            .map(|ty| crate::typecheck::impl_type_key(ty))
            .collect();
        let (method, types) = Self::with_types_of_method(impls.find_with_types(&types)?, of_call)?;
        let name = self.functions_by_symbol.get(&method)?.name.clone();
        let type_args = (!types.is_empty()).then(|| ir::CallTypeArgs::of(method, types));
        Some((name, method, type_args))
    }

    /// The type arguments of the trait whose method `symbol` is, for a receiver of
    /// type `ty` in a call with the type arguments `of_call`.
    fn impl_types(
        symbol: ir::SymbolId,
        ty: &LType,
        of_call: Option<&ir::CallTypeArgs>,
    ) -> Vec<String> {
        let others = of_call.filter(|it| it.callee == symbol);
        let others = others.map_or(&[][..], |it| &it.types);
        let own = render_type(ty);
        (std::iter::once(&own).chain(others))
            .map(|ty| crate::typecheck::impl_type_key(ty))
            .collect()
    }

    /// The type arguments of the method `symbol` of an `impl`, which a call through
    /// a trait bound runs, when `chosen` has those of the trait method.
    fn type_args_of_impl_method(
        &self,
        symbol: ir::SymbolId,
        chosen: &ir::CallTypeArgs,
        values: &[Value],
    ) -> Option<ir::CallTypeArgs> {
        let impls = self.program.trait_method_impls.get(&chosen.callee)?;
        let types = Self::impl_types(chosen.callee, &values.first()?.ty, Some(chosen));
        let (method, types) = Self::with_types_of_method(impls.find_with_types(&types)?, chosen)?;
        (method == symbol && !types.is_empty()).then(|| ir::CallTypeArgs::of(method, types))
    }

    /// Adds the type arguments that only the method has to those of its `impl`.
    fn with_types_of_method(
        (method, mut types): (ir::SymbolId, Vec<String>),
        chosen: &ir::CallTypeArgs,
    ) -> Option<(ir::SymbolId, Vec<String>)> {
        let mut own = chosen.of_method.iter().cloned();
        if types.is_empty() {
            types.extend(own);
        } else {
            for ty in types.iter_mut().filter(|ty| *ty == "<?>") {
                *ty = own.next()?;
            }
        }
        Some((method, types))
    }

    /// Adds the arguments that follow the receiver in a call of the method
    /// `name` to `values`. The parameter type is the expected type of each, as
    /// for a call of a function: `None()` has no type of its own.
    pub(super) fn gen_args_after_receiver(
        &mut self,
        name: &str,
        symbol: Option<ir::SymbolId>,
        args: &[ir::Expr],
        values: &mut Vec<Value>,
        fctx: &mut FnCtx,
    ) -> Option<()> {
        let symbol = self.callee_symbol(name, symbol);
        let sig = self.callee_sig(name, symbol);
        for (index, arg) in args.iter().enumerate() {
            let expected = sig
                .as_ref()
                .and_then(|sig| sig.params.get(index + 1))
                .filter(|_| !self.program.expr_type_hints.contains_key(&arg.node));
            values.push(self.gen_argument(arg, expected, fctx)?);
        }
        Some(())
    }

    pub(super) fn has_callable_name(&self, name: &str) -> bool {
        self.fn_sigs.contains_key(name)
            || self.generic_fn_instances.contains_key(name)
            || self.callable_declared_in_program(name)
    }

    fn callable_declared_in_program(&self, name: &str) -> bool {
        self.program.items.iter().any(|item| match item {
            ir::Item::Function(func) => func.name == name,
            ir::Item::Impl(impl_def) => impl_def.methods.iter().any(|method| method.name == name),
            _ => false,
        })
    }

    fn method_receiver_type_name(
        &mut self,
        receiver: &Value,
        span: crate::span::Span,
    ) -> Option<String> {
        match &receiver.ty {
            LType::Struct(layout) => {
                let base = base_type_name(&layout.repr);
                if base == "Ref" || base == "RefMut" {
                    Some(
                        extract_generic_args(&layout.repr)
                            .and_then(|args| args.first().cloned())
                            .map(|inner| base_type_name(&inner).to_string())
                            .unwrap_or_else(|| base.to_string()),
                    )
                } else {
                    Some(base.to_string())
                }
            }
            LType::Enum(layout) => Some(base_type_name(&layout.repr).to_string()),
            LType::Int => Some("Int".to_string()),
            LType::ISize => Some("ISize".to_string()),
            LType::USize => Some("USize".to_string()),
            LType::Int8 => Some("Int8".to_string()),
            LType::Int16 => Some("Int16".to_string()),
            LType::Int32 => Some("Int32".to_string()),
            LType::Int64 => Some("Int64".to_string()),
            LType::Int128 => Some("Int128".to_string()),
            LType::UInt8 => Some("UInt8".to_string()),
            LType::UInt16 => Some("UInt16".to_string()),
            LType::UInt32 => Some("UInt32".to_string()),
            LType::UInt64 => Some("UInt64".to_string()),
            LType::UInt128 => Some("UInt128".to_string()),
            LType::Float32 => Some("Float32".to_string()),
            LType::Float64 => Some("Float64".to_string()),
            LType::Bool => Some("Bool".to_string()),
            LType::Char => Some("Char".to_string()),
            LType::String => Some("String".to_string()),
            LType::Unit => Some("()".to_string()),
            LType::DynTrait(trait_name) => Some(format!("dyn {}", trait_name)),
            other => {
                self.diagnostics.push(Diagnostic::error(
                    "E5012",
                    format!("type '{other:?}' does not support method call syntax"),
                    self.file,
                    span,
                ));
                None
            }
        }
    }

    pub(super) fn types_compatible_for_codegen(
        &mut self,
        expected: &LType,
        found: &LType,
        span: crate::span::Span,
    ) -> bool {
        if expected == found {
            return true;
        }
        if float_types_compatible(expected, found) {
            return true;
        }

        match (expected, found) {
            (LType::DynTrait(expected_trait), LType::DynTrait(found_trait)) => {
                expected_trait == found_trait || self.is_dyn_supertrait(expected_trait, found_trait)
            }
            (LType::DynTrait(expected_trait), concrete) => {
                let concrete_repr = render_type(concrete);
                self.ensure_dyn_trait_info(expected_trait, span)
                    .map(|info| info.has_impl_for(&concrete_repr))
                    .unwrap_or(false)
            }
            (LType::Async(expected_inner), LType::Async(found_inner)) => {
                self.types_compatible_for_codegen(expected_inner, found_inner, span)
            }
            (
                LType::Ref {
                    target: expected, ..
                },
                LType::Ref { target: found, .. },
            ) => self.types_compatible_for_codegen(expected, found, span),
            (LType::Enum(expected_layout), LType::Enum(found_layout)) => {
                if expected_layout.repr != found_layout.repr
                    || expected_layout.variants.len() != found_layout.variants.len()
                {
                    return false;
                }
                expected_layout
                    .variants
                    .iter()
                    .zip(found_layout.variants.iter())
                    .all(|(exp, got)| match (&exp.payload, &got.payload) {
                        (Some(exp_payload), Some(got_payload)) => {
                            self.types_compatible_for_codegen(exp_payload, got_payload, span)
                        }
                        (None, None) => true,
                        _ => false,
                    })
            }
            _ => false,
        }
    }

    pub(super) fn coerce_value_to_expected(
        &mut self,
        value: Value,
        expected: &LType,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if value.ty == *expected {
            return Some(value);
        }
        if is_integral_type(&value.ty) && is_integral_type(expected) {
            return Some(self.coerce_integral_value(value, expected, fctx));
        }
        if is_float_type(&value.ty) && is_float_type(expected) {
            return Some(self.coerce_float_value(value, expected, fctx));
        }
        match expected {
            LType::DynTrait(trait_name) => {
                self.coerce_value_to_dyn_trait(value, trait_name, span, fctx)
            }
            _ => Some(value),
        }
    }

    fn coerce_integral_value(&mut self, value: Value, expected: &LType, fctx: &mut FnCtx) -> Value {
        let Some(src_bits) = integer_width_bits(&value.ty) else {
            return value;
        };
        let Some(dst_bits) = integer_width_bits(expected) else {
            return value;
        };
        let repr = value
            .repr
            .clone()
            .unwrap_or_else(|| default_value(&value.ty));
        if src_bits == dst_bits {
            return Value {
                ty: expected.clone(),
                repr: Some(repr),
            };
        }

        let casted = self.new_temp();
        if src_bits > dst_bits {
            fctx.lines.push(format!(
                "  {} = trunc {} {} to {}",
                casted,
                llvm_type(&value.ty),
                repr,
                llvm_type(expected)
            ));
        } else {
            let op = if is_unsigned_integer_type(&value.ty) {
                "zext"
            } else {
                "sext"
            };
            fctx.lines.push(format!(
                "  {} = {} {} {} to {}",
                casted,
                op,
                llvm_type(&value.ty),
                repr,
                llvm_type(expected)
            ));
        }

        Value {
            ty: expected.clone(),
            repr: Some(casted),
        }
    }

    fn coerce_float_value(&mut self, value: Value, expected: &LType, fctx: &mut FnCtx) -> Value {
        let Some(src_bits) = float_width_bits(&value.ty) else {
            return value;
        };
        let Some(dst_bits) = float_width_bits(expected) else {
            return value;
        };
        let repr = value
            .repr
            .clone()
            .unwrap_or_else(|| default_value(&value.ty));
        if src_bits == dst_bits {
            return Value {
                ty: expected.clone(),
                repr: Some(repr),
            };
        }

        let casted = self.new_temp();
        let op = if src_bits > dst_bits {
            "fptrunc"
        } else {
            "fpext"
        };
        fctx.lines.push(format!(
            "  {} = {} {} {} to {}",
            casted,
            op,
            llvm_type(&value.ty),
            repr,
            llvm_type(expected)
        ));
        Value {
            ty: expected.clone(),
            repr: Some(casted),
        }
    }

    pub(super) fn coerce_value_to_dyn_trait(
        &mut self,
        value: Value,
        trait_name: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if let LType::DynTrait(found_trait) = &value.ty {
            if found_trait == trait_name {
                return Some(value);
            }
            if self.is_dyn_supertrait(trait_name, found_trait) {
                let found_trait = found_trait.clone();
                return self.gen_dyn_upcast(value, &found_trait, trait_name, span, fctx);
            }
            self.diagnostics.push(
                Diagnostic::error(
                    "E5014",
                    format!(
                        "cannot coerce dyn '{}' to dyn '{}'",
                        found_trait, trait_name
                    ),
                    self.file,
                    span,
                )
                .with_help("coerce from a concrete type that implements the target trait, or from the `dyn` value of a trait with this supertrait"),
            );
            return None;
        }
        self.make_dyn_value(value, trait_name, span, false, fctx)
    }

    fn make_dyn_value(
        &mut self,
        value: Value,
        trait_name: &str,
        span: crate::span::Span,
        borrowed: bool,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let (vtable_global, trait_info) =
            self.ensure_dyn_vtable_for_concrete(trait_name, &value.ty, span)?;

        let data_ptr = if borrowed {
            self.emit_borrowed_box(&value, fctx)
        } else {
            self.emit_box_alloc(&value, fctx)
        };

        let vtable_ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {} = bitcast [{} x i8*]* @{} to i8*",
            vtable_ptr,
            trait_info.methods.len() + trait_info.supertraits.len(),
            vtable_global
        ));

        let dyn_ty = LType::DynTrait(trait_name.to_string());
        let with_data = self.new_temp();
        fctx.lines.push(format!(
            "  {} = insertvalue {} undef, i8* {}, 0",
            with_data,
            llvm_type(&dyn_ty),
            data_ptr
        ));
        let with_vtable = self.new_temp();
        fctx.lines.push(format!(
            "  {} = insertvalue {} {}, i8* {}, 1",
            with_vtable,
            llvm_type(&dyn_ty),
            with_data,
            vtable_ptr
        ));

        let value = Value {
            ty: dyn_ty,
            repr: Some(with_vtable),
        };
        if borrowed {
            // Like a closure that borrows its captures, this local owns no block.
            fctx.mem.literals.extend(value.repr.clone());
            Some(value)
        } else {
            Some(self.temp_value(value, fctx))
        }
    }

    pub(super) fn ensure_dyn_trait_info(
        &mut self,
        trait_name: &str,
        span: crate::span::Span,
    ) -> Option<DynTraitInfo> {
        if let Some(info) = self.dyn_traits.get(trait_name).cloned() {
            return Some(info);
        }

        let short_name = method_base_name(trait_name).to_string();
        let trait_def = self.program.items.iter().find_map(|item| match item {
            ir::Item::Trait(def) if def.name == trait_name || def.name == short_name => Some(def),
            _ => None,
        })?;

        let resolved_trait_name = trait_def.name.clone();
        let mut methods = Vec::new();
        let mut method_index = BTreeMap::new();
        for (def, of, names) in self.traits_of_dyn(trait_def) {
            let resolved_trait_name = &def.name;
            let mut own_names = BTreeSet::new();
            for method in &def.methods {
                if of.name == "Drop" && method_base_name(&method.name) == "drop" {
                    // It runs with the end of the box.
                    continue;
                }
                if !method.generics.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E5019",
                            format!(
                                "dyn trait '{}' method '{}' cannot be generic",
                                resolved_trait_name,
                                method_base_name(&method.name)
                            ),
                            self.file,
                            method.span,
                        )
                        .with_help("remove method generics for dyn dispatch"),
                    );
                    return None;
                }
                if method.params.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        "E5019",
                        format!(
                            "dyn trait '{}' method '{}' is missing receiver parameter",
                            resolved_trait_name,
                            method_base_name(&method.name)
                        ),
                        self.file,
                        method.span,
                    ));
                    return None;
                }

                let type_of = |ty: &ir::TypeId| match self.type_map.get(ty) {
                    Some(ty) => substitute_type_vars(ty, &names),
                    None => "<?>".to_string(),
                };
                let receiver_repr = type_of(&method.params[0].ty);
                let param_reprs: Vec<_> = (method.params.iter().skip(1))
                    .map(|param| (type_of(&param.ty), param.span))
                    .collect();
                let ret_raw = type_of(&method.ret_type);
                if receiver_repr.trim() != "Self" {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E5019",
                            format!(
                                "dyn trait '{}' method '{}' is not object-safe: first parameter must be Self",
                                resolved_trait_name,
                                method_base_name(&method.name)
                            ),
                            self.file,
                            method.span,
                        )
                        .with_help("use `self: Self` as the first parameter"),
                    );
                    return None;
                }

                let mut param_tys = Vec::new();
                for (raw, param_span) in param_reprs {
                    if type_uses_self_repr(&raw) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E5019",
                                format!(
                                    "dyn trait '{}' method '{}' is not object-safe: Self appears outside receiver",
                                    resolved_trait_name,
                                    method_base_name(&method.name)
                                ),
                                self.file,
                                method.span,
                            )
                            .with_help("remove `Self` from non-receiver parameters"),
                        );
                        return None;
                    }
                    param_tys.push(self.parse_type_repr(&raw, param_span)?);
                }

                if type_uses_self_repr(&ret_raw) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E5019",
                            format!(
                                "dyn trait '{}' method '{}' is not object-safe: Self appears in return type",
                                resolved_trait_name,
                                method_base_name(&method.name)
                            ),
                            self.file,
                            method.span,
                        )
                        .with_help("use concrete return types for dyn dispatch"),
                    );
                    return None;
                }
                let mut ret = self.parse_type_repr(&ret_raw, method.span)?;
                if method.is_async {
                    ret = LType::Async(Box::new(ret));
                }

                let name = method_base_name(&method.name).to_string();
                if own_names.contains(&name) {
                    self.diagnostics.push(Diagnostic::error(
                        "E5019",
                        format!(
                            "duplicate dyn trait method '{}' in trait '{}'",
                            name, resolved_trait_name
                        ),
                        self.file,
                        method.span,
                    ));
                    return None;
                }
                // The nearest trait with the method hides the others.
                method_index.entry(name.clone()).or_insert(methods.len());
                own_names.insert(name.clone());
                let mut modes = vec![ParamMode::Use; param_tys.len() + 1];
                let impls = self.program.trait_method_impls.get(&method.symbol);
                for symbol in impls.into_iter().flat_map(|impls| impls.symbols()) {
                    let of_impl = self.modes_of_symbol(symbol);
                    for (index, mode) in modes.iter_mut().enumerate().skip(1) {
                        if of_impl.get(index) != Some(&ParamMode::Use) {
                            *mode = ParamMode::Take;
                        }
                    }
                }
                methods.push(DynTraitMethodInfo {
                    name,
                    of: of.name.clone(),
                    symbol: method.symbol,
                    other_args: of.args[1..].to_vec(),
                    modes,
                    params: param_tys,
                    ret,
                });
            }
        }

        let mut implementors = Vec::new();
        for item in &self.program.items {
            let ir::Item::Impl(impl_def) = item else {
                continue;
            };
            if impl_def.is_inherent {
                continue;
            }
            if impl_def.trait_name != resolved_trait_name && impl_def.trait_name != short_name {
                continue;
            }
            let target = if let Some(target) = impl_def.target {
                Some(target)
            } else if trait_def.generics.is_empty() {
                impl_def.trait_args.first().copied()
            } else {
                None
            };
            let Some(target) = target else {
                continue;
            };
            let target_raw = self
                .type_map
                .get(&target)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string());
            let Some(target_repr) = self.normalize_type_repr(&target_raw, span) else {
                continue;
            };
            implementors.push((target_repr, impl_def.generics.clone()));
        }

        let supertraits = self.program.dyn_supertraits.get(&resolved_trait_name);
        let is_object = |name: &String| {
            (self.program.items.iter()).any(|item| {
                matches!(item, ir::Item::Trait(def) if def.name == *name && def.generics.is_empty())
            })
        };
        let supertraits = (supertraits.into_iter().flatten())
            .map(|it| it.name.clone())
            .filter(is_object)
            .collect();
        let info = DynTraitInfo {
            methods,
            method_index,
            implementors,
            supertraits,
        };
        self.dyn_traits
            .insert(resolved_trait_name.clone(), info.clone());
        if trait_name != resolved_trait_name {
            self.dyn_traits.insert(trait_name.to_string(), info.clone());
        }
        Some(info)
    }

    fn emit_dyn_wrapper_if_needed(
        &mut self,
        wrapper_llvm_name: &str,
        impl_llvm_name: &str,
        concrete_ty: &LType,
        method: &DynTraitMethodInfo,
    ) {
        if !self
            .generated_dyn_wrappers
            .insert(wrapper_llvm_name.to_string())
        {
            return;
        }

        let ret_llvm = llvm_type(&method.ret);
        let mut param_defs = vec!["i8* %arg0".to_string()];
        param_defs.extend(
            method
                .params
                .iter()
                .enumerate()
                .map(|(idx, ty)| format!("{} %arg{}", llvm_slot_type(ty), idx + 1)),
        );

        let mut lines = vec![format!(
            "define {} @{}({}) {{",
            ret_llvm,
            wrapper_llvm_name,
            param_defs.join(", ")
        )];
        lines.push("entry:".to_string());

        let concrete_llvm = llvm_slot_type(concrete_ty);
        let self_ptr = self.new_temp();
        lines.push(format!(
            "  {} = bitcast i8* %arg0 to {}*",
            self_ptr, concrete_llvm
        ));
        let self_val = self.new_temp();
        lines.push(format!(
            "  {} = load {}, {}* {}",
            self_val, concrete_llvm, concrete_llvm, self_ptr
        ));

        let modes = self.modes_of(impl_llvm_name).to_vec();
        let self_val = if modes.first() == Some(&ParamMode::Use) {
            self_val
        } else {
            // The method owns `self`; the box keeps its own reference.
            self.push_retain(concrete_ty, &self_val, &mut lines)
        };

        let mut call_args = vec![format!("{} {}", concrete_llvm, self_val)];
        call_args.extend(
            method
                .params
                .iter()
                .enumerate()
                .map(|(idx, ty)| format!("{} %arg{}", llvm_slot_type(ty), idx + 1)),
        );

        // Another implementation takes these arguments, so the caller handed them
        // over.
        let params = method.params.iter().enumerate();
        let borrowed: Vec<_> = params
            .map(|(idx, ty)| (idx + 1, ty))
            .filter(|(index, _)| {
                method.modes[*index] == ParamMode::Take
                    && modes.get(*index) == Some(&ParamMode::Use)
            })
            .map(|(index, ty)| (ty.clone(), format!("%arg{index}")))
            .collect();
        self.push_wrapped_call(
            impl_llvm_name,
            &call_args.join(", "),
            &method.ret,
            &borrowed,
            &mut lines,
        );
        lines.push("}".to_string());
        self.deferred_fn_defs.push(lines);
    }

    /// The end of a wrapper around `target`, which only borrows the parameters
    /// `borrowed` of the wrapper.
    fn push_wrapped_call(
        &mut self,
        target: &str,
        operands: &str,
        ret_ty: &LType,
        borrowed: &[(LType, String)],
        lines: &mut Vec<String>,
    ) {
        let ret_llvm = llvm_type(ret_ty);
        if *ret_ty == LType::Unit {
            let call = format!("  call void @{target}({operands})");
            self.push_borrowing_call(call, None, borrowed, lines);
            lines.push("  ret void".to_string());
        } else {
            let out = self.new_temp();
            let call = format!("  {out} = call {ret_llvm} @{target}({operands})");
            self.push_borrowing_call(call, Some((ret_ty, &out)), borrowed, lines);
            lines.push(format!("  ret {ret_llvm} {out}"));
        }
    }

    fn ensure_dyn_vtable_for_concrete(
        &mut self,
        trait_name: &str,
        concrete_ty: &LType,
        span: crate::span::Span,
    ) -> Option<(String, DynTraitInfo)> {
        let concrete_repr = render_type(concrete_ty);
        let dyn_info = self.ensure_dyn_trait_info(trait_name, span)?;
        let vtable_key = format!("{}|{}", trait_name, concrete_repr);
        if let Some(global) = self.dyn_vtable_globals.get(&vtable_key).cloned() {
            return Some((global, dyn_info));
        }

        if !dyn_info.has_impl_for(&concrete_repr) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E5014",
                    format!(
                        "type '{}' does not implement dyn trait '{}'",
                        concrete_repr, trait_name
                    ),
                    self.file,
                    span,
                )
                .with_help("add a matching trait impl before coercing to dyn"),
            );
            return None;
        }

        let mut entry_exprs = Vec::new();
        for method in &dyn_info.methods {
            let function = self.dyn_method_function(method, concrete_ty, span);
            let Some(impl_llvm_name) = function else {
                self.diagnostics.push(Diagnostic::error(
                    "E5012",
                    "internal codegen error: missing LLVM name for dyn impl method",
                    self.file,
                    span,
                ));
                return None;
            };

            // The tables of all traits that have the method share it.
            let mut wrapper_parts = vec![method.of.as_str(), &method.name, &concrete_repr];
            wrapper_parts.extend(method.other_args.iter().map(String::as_str));
            let wrapper_llvm_name = crate::mangle::join("aic_dynwrap", &wrapper_parts);
            self.emit_dyn_wrapper_if_needed(
                &wrapper_llvm_name,
                &impl_llvm_name,
                concrete_ty,
                method,
            );

            let wrapper_fn_ty = dyn_wrapper_function_type(method);
            entry_exprs.push(format!(
                "i8* bitcast ({}* @{} to i8*)",
                wrapper_fn_ty, wrapper_llvm_name
            ));
        }

        for supertrait in &dyn_info.supertraits {
            let (table, info) =
                self.ensure_dyn_vtable_for_concrete(supertrait, concrete_ty, span)?;
            let len = info.methods.len() + info.supertraits.len();
            entry_exprs.push(format!("i8* bitcast ([{len} x i8*]* @{table} to i8*)"));
        }

        let global_name = crate::mangle::join("aic_dyn_vtable", &[trait_name, &concrete_repr]);
        self.globals.push(format!(
            "@{} = private unnamed_addr constant [{} x i8*] [{}]",
            global_name,
            entry_exprs.len(),
            entry_exprs.join(", ")
        ));
        self.dyn_vtable_globals
            .insert(vtable_key, global_name.clone());
        Some((global_name, dyn_info))
    }

    fn gen_dyn_trait_method_call(
        &mut self,
        receiver: Value,
        trait_name: &str,
        field: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let dyn_info = self.ensure_dyn_trait_info(trait_name, span)?;
        let method_name = method_base_name(field);
        let Some(method_idx) = dyn_info.method_index.get(method_name).copied() else {
            self.diagnostics.push(Diagnostic::error(
                "E5012",
                format!("unknown dyn trait method '{}.{}'", trait_name, method_name),
                self.file,
                span,
            ));
            return None;
        };
        let method = dyn_info.methods.get(method_idx).cloned()?;

        if args.len() != method.params.len() {
            self.diagnostics.push(Diagnostic::error(
                "E5013",
                format!(
                    "method '{}' expects {} args, got {}",
                    method_name,
                    method.params.len(),
                    args.len()
                ),
                self.file,
                span,
            ));
            return None;
        }

        let receiver_ty = receiver.ty.clone();
        let mut operands = vec![(receiver, receiver_ty.clone())];
        for (arg, expected_ty) in args.iter().zip(method.params.iter()) {
            let value = self.gen_argument(arg, Some(expected_ty), fctx)?;
            let value = self.coerce_value_to_expected(value, expected_ty, arg.span, fctx)?;
            if value.ty != *expected_ty {
                self.diagnostics.push(Diagnostic::error(
                    "E5014",
                    format!(
                        "dyn method argument type mismatch: expected '{}', found '{}'",
                        render_type(expected_ty),
                        render_type(&value.ty)
                    ),
                    self.file,
                    arg.span,
                ));
                return None;
            }
            operands.push((value, expected_ty.clone()));
        }
        let values: Vec<Value> = operands.iter().map(|(value, _)| value.clone()).collect();
        let call_args = self.call_operands(operands, None, &method.modes, None, fctx);
        self.finish_borrows(&values, fctx);
        self.keep_lent_values(&values, None, fctx);

        let obj_slot = self.new_temp();
        fctx.lines.push(format!(
            "  {} = alloca {}",
            obj_slot,
            llvm_type(&receiver_ty)
        ));
        fctx.lines.push(format!(
            "  store {}, {}* {}",
            call_args[0],
            llvm_type(&receiver_ty),
            obj_slot
        ));

        let data_ptr_ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {} = getelementptr {}, {}* {}, i32 0, i32 0",
            data_ptr_ptr,
            llvm_type(&receiver_ty),
            llvm_type(&receiver_ty),
            obj_slot
        ));
        let data_ptr = self.new_temp();
        fctx.lines
            .push(format!("  {} = load i8*, i8** {}", data_ptr, data_ptr_ptr));

        let vtable_ptr_ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {} = getelementptr {}, {}* {}, i32 0, i32 1",
            vtable_ptr_ptr,
            llvm_type(&receiver_ty),
            llvm_type(&receiver_ty),
            obj_slot
        ));
        let vtable_ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {} = load i8*, i8** {}",
            vtable_ptr, vtable_ptr_ptr
        ));
        self.panic_if_empty(&vtable_ptr, span, fctx);

        let entries_ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {} = bitcast i8* {} to i8**",
            entries_ptr, vtable_ptr
        ));
        let entry_ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {} = getelementptr i8*, i8** {}, i64 {}",
            entry_ptr, entries_ptr, method_idx
        ));
        let fn_i8 = self.new_temp();
        fctx.lines
            .push(format!("  {} = load i8*, i8** {}", fn_i8, entry_ptr));

        let dyn_fn_ty = dyn_wrapper_function_type(&method);
        let fn_ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {} = bitcast i8* {} to {}*",
            fn_ptr, fn_i8, dyn_fn_ty
        ));

        let mut rendered_args = vec![format!("i8* {}", data_ptr)];
        rendered_args.extend(call_args.into_iter().skip(1));

        self.mark_proved_dyn_call(fctx);
        if method.ret == LType::Unit {
            fctx.lines.push(format!(
                "  call {} {}({})",
                dyn_fn_ty,
                fn_ptr,
                rendered_args.join(", ")
            ));
            return Some(Value {
                ty: LType::Unit,
                repr: None,
            });
        }

        let out = self.new_temp();
        fctx.lines.push(format!(
            "  {} = call {} {}({})",
            out,
            llvm_type(&method.ret),
            fn_ptr,
            rendered_args.join(", ")
        ));
        let result = Value {
            ty: method.ret,
            repr: Some(out),
        };
        Some(self.temp_value(result, fctx))
    }

    pub(super) fn gen_for_into_iter_call(
        &mut self,
        args: &[ir::Expr],
        symbol: Option<ir::SymbolId>,
        span: crate::span::Span,
        _expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "'aic_for_into_iter' expects one argument",
                self.file,
                span,
            ));
            return None;
        }
        let receiver = self.gen_expr(&args[0], fctx)?;
        self.gen_iterator_of(receiver, symbol, args[0].span, fctx)
    }

    /// The iterator of a `for` loop over `receiver`: the result of the method
    /// `iter` that the checker chose, or the value itself.
    pub(super) fn gen_iterator_of(
        &mut self,
        receiver: Value,
        symbol: Option<ir::SymbolId>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if let Some((method, symbol)) = self.called_method(symbol, &receiver.ty) {
            let values = vec![receiver];
            return self.gen_named_function_call_with_values(
                &method,
                Some(symbol),
                values,
                span,
                fctx,
            );
        }
        Some(self.share_value(receiver, fctx))
    }

    pub(super) fn gen_for_next_iter_call(
        &mut self,
        args: &[ir::Expr],
        symbol: Option<ir::SymbolId>,
        span: crate::span::Span,
        _expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "'aic_for_next_iter' expects one argument",
                self.file,
                span,
            ));
            return None;
        }
        let receiver = self.gen_expr(&args[0], fctx)?;
        if let Some(elem) = native_range_element(&receiver.ty) {
            return self.gen_native_range_next(receiver, elem, span, fctx);
        }
        let Some((method, symbol)) = self.called_method(symbol, &receiver.ty) else {
            let receiver_name = self.method_receiver_type_name(&receiver, args[0].span)?;
            self.diagnostics.push(
                Diagnostic::error(
                    "E5012",
                    format!(
                        "for-in iterator type '{}' does not define '{}.next'",
                        receiver_name, receiver_name
                    ),
                    self.file,
                    span,
                )
                .with_help("implement `next` for this iterator type"),
            );
            return None;
        };
        self.gen_named_function_call_with_values(&method, Some(symbol), vec![receiver], span, fctx)
    }

    /// `$for_range_step(cur)`: the counter step of `for x in a..b`. The
    /// loop runs it only while `cur` is below the range's end, so the next
    /// value always exists.
    fn gen_for_range_step_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let [cur] = args else {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "range `for` step expects one argument",
                self.file,
                span,
            ));
            return None;
        };
        let cur = self.gen_expr(cur, fctx)?;
        let Some(next) = self.gen_range_successor(&cur, fctx) else {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "range `for` step expects an integer or Char counter, found '{}'",
                    render_type(&cur.ty)
                ),
                self.file,
                span,
            ));
            return None;
        };
        Some(Value {
            ty: cur.ty,
            repr: Some(next),
        })
    }

    /// The register holding the value after `value` (an integer, or a
    /// `Char`), or `None` for any other type. The addition wraps at the
    /// type's maximum; callers use the result only below it. A `Char` skips
    /// the surrogate gap: the value after U+D7FF is U+E000.
    fn gen_range_successor(&mut self, value: &Value, fctx: &mut FnCtx) -> Option<String> {
        let is_integer = matches!(
            value.ty,
            LType::Int
                | LType::ISize
                | LType::USize
                | LType::Int8
                | LType::Int16
                | LType::Int32
                | LType::Int64
                | LType::Int128
                | LType::UInt8
                | LType::UInt16
                | LType::UInt32
                | LType::UInt64
                | LType::UInt128
        );
        if !is_integer && value.ty != LType::Char {
            return None;
        }
        let ty = llvm_type(&value.ty);
        let repr = value
            .repr
            .clone()
            .unwrap_or_else(|| default_value(&value.ty));
        let next = self.new_temp();
        fctx.lines.push(format!("  {next} = add {ty} {repr}, 1"));
        if is_integer {
            return Some(next);
        }
        let in_gap = self.new_temp();
        fctx.lines.push(format!(
            "  {in_gap} = icmp eq i32 {next}, {SURROGATE_FIRST}"
        ));
        let skipped = self.new_temp();
        fctx.lines.push(format!(
            "  {skipped} = select i1 {in_gap}, i32 {SURROGATE_AFTER}, i32 {next}"
        ));
        Some(skipped)
    }

    /// `aic_for_next_iter(r)` for a `Range[E]` whose `E` is an integer type
    /// other than `Int`, or `Char` (std's `Iterator` impl covers
    /// `Range[Int]` only). It builds `IterStep[E, Range[E]]` the way std's
    /// `range_next` does: an empty range yields `None` and itself; the last
    /// value of an inclusive range yields that value and the empty exclusive
    /// range that starts at it, so the value after the type's maximum is
    /// never stored; any other value yields it and the range from the next
    /// value.
    fn gen_native_range_next(
        &mut self,
        range: Value,
        elem: LType,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let LType::Struct(range_layout) = &range.ty else {
            return None;
        };
        let range_layout = range_layout.clone();
        let step_repr = format!(
            "IterStep[{}, {}]",
            render_type(&elem),
            render_type(&range.ty)
        );
        let Some(LType::Struct(step_layout)) = self.parse_type_repr(&step_repr, span) else {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!("range `for` loop needs the struct '{step_repr}' from std.iterator"),
                self.file,
                span,
            ));
            return None;
        };
        let field_index = |layout: &StructLayoutType, name: &str| {
            layout.fields.iter().position(|field| field.name == name)
        };
        let (Some(start_idx), Some(end_idx), Some(incl_idx), Some(item_idx), Some(iter_idx)) = (
            field_index(&range_layout, "start"),
            field_index(&range_layout, "end"),
            field_index(&range_layout, "inclusive"),
            field_index(&step_layout, "item"),
            field_index(&step_layout, "iter"),
        ) else {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "range `for` loop expects '{}' and '{step_repr}' to have std's fields",
                    range_layout.repr
                ),
                self.file,
                span,
            ));
            return None;
        };
        let item_ty = step_layout.fields[item_idx].ty.clone();
        if step_layout.fields[iter_idx].ty != range.ty {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "range `for` loop expects '{step_repr}' to hold '{}'",
                    range_layout.repr
                ),
                self.file,
                span,
            ));
            return None;
        }

        let range_ty = llvm_type(&range.ty);
        let range_repr = range
            .repr
            .clone()
            .unwrap_or_else(|| default_value(&range.ty));
        let field = |gen: &mut Self, idx: usize, fctx: &mut FnCtx| {
            let reg = gen.new_temp();
            fctx.lines.push(format!(
                "  {reg} = extractvalue {range_ty} {range_repr}, {idx}"
            ));
            reg
        };
        let start = field(self, start_idx, fctx);
        let end = field(self, end_idx, fctx);
        let inclusive = field(self, incl_idx, fctx);

        let ty = llvm_type(&elem);
        let (gt, ge) = if is_unsigned_integer_type(&elem) || elem == LType::Char {
            ("ugt", "uge")
        } else {
            ("sgt", "sge")
        };
        let emit = |gen: &mut Self, fctx: &mut FnCtx, rhs: String| {
            let reg = gen.new_temp();
            fctx.lines.push(format!("  {reg} = {rhs}"));
            reg
        };
        let after_end = emit(self, fctx, format!("icmp {gt} {ty} {start}, {end}"));
        let at_or_after_end = emit(self, fctx, format!("icmp {ge} {ty} {start}, {end}"));
        let empty = emit(
            self,
            fctx,
            format!("select i1 {inclusive}, i1 {after_end}, i1 {at_or_after_end}"),
        );
        let has_item = emit(self, fctx, format!("xor i1 {empty}, true"));
        let at_end = emit(self, fctx, format!("icmp eq {ty} {start}, {end}"));
        let last = emit(self, fctx, format!("and i1 {inclusive}, {at_end}"));
        let keep_start = emit(self, fctx, format!("or i1 {empty}, {last}"));
        let start_value = Value {
            ty: elem.clone(),
            repr: Some(start.clone()),
        };
        let successor = self.gen_range_successor(&start_value, fctx)?;
        let next_start = emit(
            self,
            fctx,
            format!("select i1 {keep_start}, {ty} {start}, {ty} {successor}"),
        );
        let not_last = emit(self, fctx, format!("xor i1 {last}, true"));
        let next_inclusive = emit(self, fctx, format!("and i1 {inclusive}, {not_last}"));

        let mut range_fields = vec![None; range_layout.fields.len()];
        range_fields[start_idx] = Some(Value {
            ty: elem.clone(),
            repr: Some(next_start),
        });
        range_fields[end_idx] = Some(Value {
            ty: elem.clone(),
            repr: Some(end),
        });
        range_fields[incl_idx] = Some(Value {
            ty: LType::Bool,
            repr: Some(next_inclusive),
        });
        let range_fields = range_fields.into_iter().collect::<Option<Vec<_>>>()?;
        let next_range = self.build_struct_value(&range_layout, &range_fields, span, fctx)?;
        let item = self.wrap_option_with_condition(&item_ty, start_value, &has_item, span, fctx)?;

        let mut step_fields = vec![None; step_layout.fields.len()];
        step_fields[item_idx] = Some(item);
        step_fields[iter_idx] = Some(next_range);
        let step_fields = step_fields.into_iter().collect::<Option<Vec<_>>>()?;
        self.build_struct_value(&step_layout, &step_fields, span, fctx)
    }

    pub(super) fn gen_named_function_call_with_values(
        &mut self,
        name: &str,
        symbol: Option<ir::SymbolId>,
        values: Vec<Value>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        self.gen_named_function_call_with_receiver(name, symbol, values, None, span, fctx)
    }

    /// Calls `name` with `values`. When `name` has a `&mut self` receiver,
    /// `receiver_place` is the address of the caller's receiver storage; a
    /// receiver without storage (a temporary) is spilled to a fresh slot.
    ///
    /// `symbol` is the checker's resolution of the call. When it names a
    /// function called `name` (see `callee_symbol`), the signature, generic
    /// instance and LLVM name come from that function, so a same-named
    /// function in another module (two `Meter::read` methods on types
    /// named `Meter`) is never called instead.
    pub(super) fn gen_named_function_call_with_receiver(
        &mut self,
        name: &str,
        symbol: Option<ir::SymbolId>,
        values: Vec<Value>,
        receiver_place: Option<Receiver<'_>>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let symbol = self.callee_symbol(name, symbol);
        let by_ref_receiver = self.has_mutable_receiver(name, symbol);
        if let Some(instance) = self.resolve_generic_instance(name, symbol, &values, None, span) {
            let mut operands = Vec::with_capacity(values.len());
            for (value, expected) in values.iter().zip(instance.params.iter()) {
                let Some(coerced) =
                    self.coerce_value_to_expected(value.clone(), expected, span, fctx)
                else {
                    return None;
                };
                if !self.types_compatible_for_codegen(expected, &coerced.ty, span) {
                    self.diagnostics.push(Diagnostic::error(
                        "E5014",
                        format!(
                            "argument type mismatch for call to '{}': expected '{}', found '{}'",
                            name,
                            render_type(expected),
                            render_type(&coerced.ty)
                        ),
                        self.file,
                        span,
                    ));
                    return None;
                }
                operands.push((coerced, expected.clone()));
            }
            let symbol = instance.symbol;
            let modes = self.modes_of_symbol(symbol).to_vec();
            let (receiver, temporary_receiver) =
                self.receiver_storage(by_ref_receiver, &receiver_place, &operands, fctx);
            let receiver_ty = operands.first().map(|(_, ty)| ty.clone());
            let (rendered_args, taken) =
                self.take_operands(operands, Some(symbol), &modes, receiver.as_deref(), fctx);
            if let Some(place) = &receiver_place {
                self.finish_receiver(place, &taken, fctx);
            }
            self.finish_borrows(&values, fctx);
            let lent = receiver.as_deref().zip(receiver_ty.as_ref());
            self.keep_lent_values(&values, lent, fctx);

            let llvm_name = mangle(&instance.mangled);
            self.hand_measure_over(Some(symbol), fctx);
            if instance.ret == LType::Unit {
                fctx.lines.push(format!(
                    "  call void @{}({})",
                    llvm_name,
                    rendered_args.join(", ")
                ));
                self.release_temporary_receiver(temporary_receiver, fctx);
                self.hold_receiver(&receiver_place, fctx);
                return Some(Value {
                    ty: LType::Unit,
                    repr: None,
                });
            }

            let reg = self.new_temp();
            fctx.lines.push(format!(
                "  {} = call {} @{}({})",
                reg,
                llvm_type(&instance.ret),
                llvm_name,
                rendered_args.join(", ")
            ));
            self.release_temporary_receiver(temporary_receiver, fctx);
            self.hold_receiver(&receiver_place, fctx);
            let result = Value {
                ty: instance.ret,
                repr: Some(reg),
            };
            return Some(self.temp_value(result, fctx));
        }

        let Some(sig) = self.callee_sig(name, symbol) else {
            self.report_missing_callee(name, symbol, span);
            return None;
        };

        if values.len() != sig.params.len() {
            self.diagnostics.push(Diagnostic::error(
                "E5013",
                format!(
                    "call to '{}' arity mismatch: expected {}, got {}",
                    name,
                    sig.params.len(),
                    values.len()
                ),
                self.file,
                span,
            ));
            return None;
        }

        let mut operands = Vec::with_capacity(values.len());
        for (idx, value) in values.iter().enumerate() {
            let expected = &sig.params[idx];
            let Some(coerced) = self.coerce_value_to_expected(value.clone(), expected, span, fctx)
            else {
                return None;
            };
            if !self.types_compatible_for_codegen(expected, &coerced.ty, span) {
                self.diagnostics.push(Diagnostic::error(
                    "E5014",
                    format!(
                        "argument type mismatch for call to '{}': expected '{}', found '{}'",
                        name,
                        render_type(expected),
                        render_type(&coerced.ty)
                    ),
                    self.file,
                    span,
                ));
                return None;
            }
            operands.push((coerced, expected.clone()));
        }

        let mangled = self.callee_llvm_name(name, symbol);
        let modes = self.modes_of(&mangled).to_vec();
        let (receiver, temporary_receiver) =
            self.receiver_storage(by_ref_receiver, &receiver_place, &operands, fctx);
        let receiver_ty = operands.first().map(|(_, ty)| ty.clone());
        let (rendered_args, taken) =
            self.take_operands(operands, symbol, &modes, receiver.as_deref(), fctx);
        if let Some(place) = &receiver_place {
            self.finish_receiver(place, &taken, fctx);
        }
        self.finish_borrows(&values, fctx);
        let lent = receiver.as_deref().zip(receiver_ty.as_ref());
        self.keep_lent_values(&values, lent, fctx);
        self.hand_measure_over(symbol, fctx);
        if sig.ret == LType::Unit {
            fctx.lines.push(format!(
                "  call void @{}({})",
                mangled,
                rendered_args.join(", ")
            ));
            self.release_temporary_receiver(temporary_receiver, fctx);
            self.hold_receiver(&receiver_place, fctx);
            Some(Value {
                ty: LType::Unit,
                repr: None,
            })
        } else {
            let reg = self.new_temp();
            fctx.lines.push(format!(
                "  {} = call {} @{}({})",
                reg,
                llvm_type(&sig.ret),
                mangled,
                rendered_args.join(", ")
            ));
            self.release_temporary_receiver(temporary_receiver, fctx);
            self.hold_receiver(&receiver_place, fctx);
            let result = Value {
                ty: sig.ret,
                repr: Some(reg),
            };
            Some(self.temp_value(result, fctx))
        }
    }

    /// The address that a `&mut self` method gets as its receiver, the first
    /// of `operands`, and the slot to release after the call when the receiver
    /// is a temporary.
    fn receiver_storage(
        &mut self,
        by_ref_receiver: bool,
        receiver_place: &Option<Receiver<'_>>,
        operands: &[(Value, LType)],
        fctx: &mut FnCtx,
    ) -> (Option<String>, Option<(String, LType)>) {
        let Some((value, ty)) = operands.first().filter(|_| by_ref_receiver) else {
            return (None, None);
        };
        if let Some(place) = receiver_place {
            return (Some(place.ptr.clone()), None);
        }
        let ptr = self.temporary_receiver_storage(value.clone(), fctx);
        (Some(ptr.clone()), Some((ptr, ty.clone())))
    }

    /// Reports a call for which code generation has no function. For a generic
    /// function that is a defect of the compiler: the checker accepted the call
    /// and did not say which instance it is.
    fn report_missing_callee(
        &mut self,
        name: &str,
        symbol: Option<ir::SymbolId>,
        span: crate::span::Span,
    ) {
        let mut functions = self.program.items.iter().flat_map(|item| match item {
            ir::Item::Function(func) => std::slice::from_ref(func),
            ir::Item::Impl(def) => def.methods.as_slice(),
            _ => &[],
        });
        let is_generic = functions.any(|func| {
            func.name == name
                && !func.generics.is_empty()
                && symbol.is_none_or(|symbol| func.symbol == symbol)
        });
        // The call has no instance because it needs endlessly many of them.
        let is_reported = |it: &Diagnostic| {
            let mut spans = it.spans.iter().map(|at| (at.start, at.end));
            it.code == "E5037" && spans.any(|at| at == (span.start, span.end))
        };
        if is_generic && self.diagnostics.iter().any(is_reported) {
            return;
        }
        let error = if is_generic {
            let message = format!("internal error: no type arguments for the call of '{name}'");
            Diagnostic::error("E5012", message, self.file, span).with_help(
                "this is a defect of the compiler; write the type arguments in the call, or annotate its arguments and its result",
            )
        } else {
            let message = format!("unknown function '{name}' in codegen");
            Diagnostic::error("E5012", message, self.file, span)
        };
        self.diagnostics.push(error);
    }

    /// The type arguments that the checker chose for the call `node`, with the
    /// types of the instance that is generated now.
    pub(super) fn type_args_of_call(&self, node: ir::NodeId) -> Option<ir::CallTypeArgs> {
        let mut chosen = self.program.call_type_args.get(&node)?.clone();
        if let Some(active) = &self.active_type_bindings {
            let types = chosen.own.iter_mut().chain(&mut chosen.types);
            for ty in types.chain(&mut chosen.of_method) {
                let concrete = substitute_type_vars(ty, active);
                *ty = self.program.projections.known(concrete);
            }
        }
        Some(chosen)
    }

    /// Finds or creates the instance of generic function `name` for
    /// `values`. `symbol`, when the checker resolved the call, restricts the
    /// search to that function so a same-named one elsewhere is never used.
    ///
    /// The type arguments of the checker decide. Without them, such as for a
    /// method that a trait bound names, the types of the values and of the
    /// result have to say what each type parameter is. There is no instance
    /// when they do not: which others exist, or that there is only one, says
    /// nothing about this call.
    pub(super) fn resolve_generic_instance(
        &mut self,
        name: &str,
        symbol: Option<ir::SymbolId>,
        values: &[Value],
        expected_ret: Option<&LType>,
        span: crate::span::Span,
    ) -> Option<GenericFnInstance> {
        let chosen = self.call_type_args.last().cloned().flatten();
        let is_callee = |chosen: &ir::CallTypeArgs| match symbol {
            Some(symbol) => symbol == chosen.callee,
            None => self.callee_symbol(name, Some(chosen.callee)).is_some(),
        };
        let chosen = chosen.and_then(|chosen| match (is_callee(&chosen), symbol) {
            (true, _) => Some(chosen),
            (false, Some(symbol)) => self.type_args_of_impl_method(symbol, &chosen, values),
            (false, None) => None,
        });
        if let Some(chosen) = chosen {
            return self.instance_with_type_args(&chosen, span);
        }
        self.instantiate_generic_instance_on_demand(name, symbol, values, expected_ret, span)
    }

    /// Whether `ty` is a trait object or has one as a type argument.
    pub(super) fn mentions_dyn(&self, ty: &LType) -> bool {
        self.uses_dyn && render_type(ty).contains("dyn ")
    }

    /// The parameters of the generic function `name` whose type the result
    /// decides, by index: a trait object, or a type that contains one. Such an
    /// argument can have the type that implements the trait, so the arguments
    /// alone would give the wrong instance.
    fn dyn_params_of_generic_call(
        &mut self,
        name: &str,
        symbol: Option<ir::SymbolId>,
        expected: &LType,
        span: crate::span::Span,
    ) -> BTreeMap<usize, LType> {
        let mut found = BTreeMap::new();
        if !self.mentions_dyn(expected) {
            return found;
        }
        let candidate = |func: &&ir::Function| func.name == name && !func.generics.is_empty();
        let func = match symbol {
            Some(id) => self.functions_by_symbol.get(&id).copied().filter(candidate),
            None => self
                .program
                .items
                .iter()
                .flat_map(|item| match item {
                    ir::Item::Function(func) => std::slice::from_ref(func),
                    ir::Item::Impl(def) => def.methods.as_slice(),
                    _ => &[],
                })
                .find(candidate),
        };
        let Some(func) = func else {
            return found;
        };
        let _module_guard = self.type_module_guard_for_symbol(func.symbol);
        let generics: Vec<_> = func.generics.iter().map(|it| it.name.clone()).collect();
        let mut bindings = BTreeMap::new();
        if let Some(ret) = self.type_map.get(&func.ret_type) {
            infer_generic_bindings(ret, &render_type(expected), &generics, &mut bindings);
        }
        bindings.retain(|_, bound: &mut String| bound.contains("dyn "));
        for (index, param) in func.params.iter().enumerate() {
            let Some(raw) = self.type_map.get(&param.ty).cloned() else {
                continue;
            };
            let uses = |generic: &&String| type_uses_generic(&raw, generic);
            let used: Vec<_> = generics.iter().filter(uses).collect();
            if !used.is_empty() && used.iter().all(|generic| bindings.contains_key(*generic)) {
                let concrete = substitute_type_vars(&raw, &bindings);
                found.extend(self.parse_type_repr(&concrete, span).map(|ty| (index, ty)));
            }
        }
        found
    }

    pub(super) fn instantiate_generic_instance_on_demand(
        &mut self,
        name: &str,
        symbol: Option<ir::SymbolId>,
        values: &[Value],
        expected_ret: Option<&LType>,
        span: crate::span::Span,
    ) -> Option<GenericFnInstance> {
        let mut matches = Vec::new();
        if let Some(symbol) = symbol {
            let func = *self.functions_by_symbol.get(&symbol)?;
            self.collect_on_demand_instance_candidate(
                func,
                name,
                values,
                expected_ret,
                span,
                &mut matches,
            );
        } else {
            // With no resolution, a single existing instance does not prove
            // that there is only one possible definition.
            for func in self.program.items.iter().flat_map(|item| match item {
                ir::Item::Function(func) => std::slice::from_ref(func),
                ir::Item::Impl(def) => def.methods.as_slice(),
                _ => &[],
            }) {
                self.collect_on_demand_instance_candidate(
                    func,
                    name,
                    values,
                    expected_ret,
                    span,
                    &mut matches,
                );
            }
        }

        if matches.is_empty() {
            return None;
        }
        if matches.len() > 1 {
            self.diagnostics.push(Diagnostic::error(
                "E5014",
                format!("argument type mismatch for generic call to '{}'", name),
                self.file,
                span,
            ));
            return None;
        }

        let (func, instance) = matches.remove(0);
        self.add_generic_instance(func, instance, span)
    }

    /// The instance of a function with the type arguments that the checker
    /// chose for a call.
    pub(super) fn instance_with_type_args(
        &mut self,
        chosen: &ir::CallTypeArgs,
        span: crate::span::Span,
    ) -> Option<GenericFnInstance> {
        let func = *self.functions_by_symbol.get(&chosen.callee)?;
        if let Some(instance) = self
            .specializations
            .get(&chosen.callee)
            .and_then(|known| known.get(Self::specialization_types(&chosen.types).as_ref()))
        {
            #[cfg(test)]
            {
                self.specialization_hits += 1;
            }
            return Some((**instance).clone());
        }
        // Older IR can record a unique, symbol-less instantiation. Match
        // its exact mangled name without inferring a target from the count.
        if let Some(known) = self.generic_fn_instances.get(&func.name) {
            let mangled = self.generic_fn_instance_name(func, &chosen.types);
            if let Some(instance) = known.get(&mangled) {
                return Some((**instance).clone());
            }
        }
        let generics = func.generics.iter().map(|generic| generic.name.clone());
        let bindings = generics.zip(chosen.types.iter().cloned()).collect();
        let _module_guard = self.type_module_guard_for_symbol(func.symbol);
        let instance = self.generic_instance(func, bindings, span)?;
        self.add_generic_instance(func, instance, span)
    }

    /// Generates `instance` of `func` when the program has no such instance.
    fn add_generic_instance(
        &mut self,
        func: &ir::Function,
        instance: GenericFnInstance,
        span: crate::span::Span,
    ) -> Option<GenericFnInstance> {
        let name = &func.name;
        // Polymorphic recursion (`f[T]` calling `f[Option[T]]`) would need
        // infinitely many instances; stop with a diagnostic instead of
        // generating forever. The checker rejects the direct form (E1293).
        let depth = instance
            .bindings
            .values()
            .map(|ty| type_nesting_depth(ty))
            .max()
            .unwrap_or(0);
        if depth > MAX_GENERIC_INSTANCE_DEPTH {
            self.diagnostics.push(
                Diagnostic::error(
                    "E5037",
                    format!(
                        "generic instantiation of '{}' exceeds nesting depth {}; the program uses polymorphic recursion",
                        name, MAX_GENERIC_INSTANCE_DEPTH
                    ),
                    self.file,
                    span,
                )
                .with_help("call the generic function with the same type parameters it was given"),
            );
            return None;
        }
        let types: Option<Vec<_>> = func
            .generics
            .iter()
            .map(|param| instance.bindings.get(&param.name).cloned())
            .collect();
        // Recursive calls must find the instance before we generate its body.
        let inserted = self.register_generic_instance(name, instance.clone(), types.as_deref());
        if inserted {
            self.defer_monomorphized_function(func, &instance);
        }
        Some(instance)
    }

    fn collect_on_demand_instance_candidate(
        &mut self,
        func: &'a ir::Function,
        name: &str,
        values: &[Value],
        expected_ret: Option<&LType>,
        span: crate::span::Span,
        out: &mut Vec<(&'a ir::Function, GenericFnInstance)>,
    ) {
        if func.name != name || func.generics.is_empty() || func.params.len() != values.len() {
            return;
        }

        let _module_guard = self.type_module_guard_for_symbol(func.symbol);
        let generic_names = func
            .generics
            .iter()
            .map(|g| g.name.clone())
            .collect::<Vec<_>>();
        let mut bindings = BTreeMap::new();
        for (param, value) in func.params.iter().zip(values.iter()) {
            let raw = self
                .type_map
                .get(&param.ty)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string());
            infer_generic_bindings(&raw, &render_type(&value.ty), &generic_names, &mut bindings);
        }
        if let Some(expected) = expected_ret {
            let expected_rendered = if func.is_async {
                let LType::Async(inner) = expected else {
                    return;
                };
                render_type(inner)
            } else {
                render_type(expected)
            };
            let ret_raw = self
                .type_map
                .get(&func.ret_type)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string());
            // The arguments come first, as in the checker: an integer result can
            // widen into the expected type (`let r: Int = id(small)`). The type
            // of the result is compared below.
            if !infer_generic_bindings(&ret_raw, &expected_rendered, &generic_names, &mut bindings)
                && !is_integral_type(expected)
            {
                return;
            }
        }

        for generic in &generic_names {
            if bindings.contains_key(generic) {
                continue;
            }
            let is_placeholder = if name.starts_with(crate::contracts::INVARIANT_HELPER_PREFIX) {
                crate::type_params::is_placeholder_of_constructor(func, generic, &self.type_map)
            } else {
                crate::type_params::is_placeholder(func, generic, &self.type_map)
            };
            if !is_placeholder {
                return;
            }
            let ty = crate::type_params::PLACEHOLDER_TYPE;
            bindings.insert(generic.clone(), ty.to_string());
        }

        let Some(instance) = self.generic_instance(func, bindings, span) else {
            return;
        };
        // An integer argument may widen into its parameter (`pick(n, small)`
        // with `T = Int` bound by `n`); the call site converts it.
        for (expected, actual) in instance.params.iter().zip(values.iter()) {
            if !self.types_compatible_for_codegen(expected, &actual.ty, span)
                && !integer_value_widens_losslessly(expected, &actual.ty)
            {
                return;
            }
        }
        if expected_ret.is_some_and(|expected| {
            is_integral_type(expected) && !integer_value_widens_losslessly(expected, &instance.ret)
        }) {
            return;
        }
        out.push((func, instance));
    }

    /// `func` with one type for each of its type parameters. The caller holds
    /// the module guard of `func`.
    fn generic_instance(
        &mut self,
        func: &ir::Function,
        bindings: BTreeMap<String, String>,
        span: crate::span::Span,
    ) -> Option<GenericFnInstance> {
        let mut concrete = |ty: &ir::TypeId| {
            let raw = self.type_map.get(ty)?;
            let concrete = substitute_type_vars(raw, &bindings);
            self.parse_type_repr(&concrete, span)
        };
        let params = func.params.iter().map(|param| concrete(&param.ty));
        let params = params.collect::<Option<Vec<_>>>()?;
        let mut ret = concrete(&func.ret_type)?;
        if func.is_async {
            ret = LType::Async(Box::new(ret));
        }
        let type_args = func
            .generics
            .iter()
            .map(|generic| bindings.get(&generic.name).cloned().unwrap_or_default())
            .collect::<Vec<_>>();
        Some(GenericFnInstance {
            symbol: func.symbol,
            mangled: self.generic_fn_instance_name(func, &type_args),
            params,
            ret,
            bindings,
        })
    }

    /// Mangled name of `func` specialized with `type_args`. A bare name that
    /// several functions declare carries the function's symbol, matching the
    /// checker's `record_instantiation`.
    fn generic_fn_instance_name(&self, func: &ir::Function, type_args: &[String]) -> String {
        let disambiguator = self
            .shared_fn_names
            .contains(&func.name)
            .then_some(func.symbol.0);
        crate::mangle::instantiation("fn", &func.name, disambiguator, type_args)
    }

    /// Use the same equivalence as mangle::component without allocating a
    /// mangled string or a fresh vector for ordinary resolved calls.
    fn specialization_types(types: &[String]) -> std::borrow::Cow<'_, [String]> {
        if types.iter().any(|ty| ty.contains(' ')) {
            std::borrow::Cow::Owned(types.iter().map(|ty| ty.replace(' ', "")).collect())
        } else {
            std::borrow::Cow::Borrowed(types)
        }
    }

    fn register_generic_instance(
        &mut self,
        name: &str,
        instance: GenericFnInstance,
        types: Option<&[String]>,
    ) -> bool {
        let symbol = instance.symbol;
        let named = self
            .generic_fn_instances
            .entry(name.to_string())
            .or_default();
        let entry = named.entry(instance.mangled.clone());
        let new = matches!(entry, std::collections::btree_map::Entry::Vacant(_));
        let known = entry.or_insert_with(|| Rc::new(instance));
        if let Some(types) = types {
            self.specializations
                .entry(symbol)
                .or_default()
                .entry(Self::specialization_types(types).into_owned())
                .or_insert_with(|| Rc::clone(known));
        }
        new
    }

    pub(super) fn defer_monomorphized_function(
        &mut self,
        func: &ir::Function,
        inst: &GenericFnInstance,
    ) {
        if func.is_extern || func.is_intrinsic {
            return;
        }
        let start = self.out.len();
        self.gen_monomorphized_function(func, inst);
        let lines = self.out.split_off(start);
        if !lines.is_empty() {
            self.deferred_fn_defs.push(lines);
        }
    }

    pub(super) fn fn_layout_from_signature(&self, sig: &FnSig) -> FnLayoutType {
        FnLayoutType {
            repr: render_applied_type("Fn", &{
                let mut all = sig.params.clone();
                all.push(sig.ret.clone());
                all
            }),
            params: sig.params.clone(),
            ret: Box::new(sig.ret.clone()),
        }
    }

    /// The signature of the function that `name` names at `node`. The path in
    /// `a.util.add` is no name of a function, but the checker found the function.
    fn sig_of_function_value(&self, node: ir::NodeId, name: &str) -> Option<FnSig> {
        let symbol = self.program.value_symbols.get(&node);
        let by_symbol = symbol.and_then(|symbol| self.fn_sigs_by_symbol.get(symbol));
        by_symbol.or_else(|| self.fn_sig(name)).cloned()
    }

    pub(super) fn gen_function_value(
        &mut self,
        name: &str,
        symbol: Option<ir::SymbolId>,
        sig: &FnSig,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let symbol = symbol.or_else(|| self.resolve_function_value_symbol(name, fctx));
        let Some(symbol) = symbol else {
            self.diagnostics.push(Diagnostic::error(
                "E5034",
                format!(
                    "function '{}' cannot be lowered as a first-class value in codegen",
                    name
                ),
                self.file,
                span,
            ));
            return None;
        };
        let sig = self
            .fn_sigs_by_symbol
            .get(&symbol)
            .cloned()
            .unwrap_or_else(|| sig.clone());
        let target = self
            .fn_llvm_names
            .get(&symbol)
            .cloned()
            .unwrap_or_else(|| mangle(name));
        let adapter = self.ensure_fn_value_adapter(name, &target, &sig);
        let layout = self.fn_layout_from_signature(&sig);
        let value = self.build_fn_value_from_symbol(&adapter, &layout, "null", fctx)?;
        // Without captures there is nothing to count.
        fctx.mem.literals.extend(value.repr.clone());
        Some(value)
    }

    /// Picks the function a bare name refers to when used as a value, with
    /// the checker's shadowing order: the current function's module first,
    /// then non-std modules, then std.
    ///
    /// Impl methods (`C::get`) are candidates too: the `self` receiver is
    /// passed by value, so it is an ordinary first parameter.
    pub(super) fn resolve_function_value_symbol(
        &self,
        name: &str,
        fctx: &FnCtx,
    ) -> Option<ir::SymbolId> {
        // `&mut self` methods take the receiver by pointer, so they are not
        // values (the checker reports E1303).
        let lowerable = |func: &ir::Function| {
            func.generics.is_empty()
                && func.name == name
                && !func.params.first().is_some_and(|p| p.mutable_receiver)
        };
        let candidates = self
            .program
            .items
            .iter()
            .flat_map(|item| match item {
                ir::Item::Function(func) => std::slice::from_ref(func),
                ir::Item::Impl(impl_def) => impl_def.methods.as_slice(),
                _ => &[],
            })
            .filter(|func| lowerable(func))
            .map(|func| func.symbol)
            .collect::<Vec<_>>();
        if candidates.len() <= 1 {
            return candidates.into_iter().next();
        }
        let module_of = |symbol: &ir::SymbolId| self.function_modules_by_symbol.get(symbol);
        let current_module = self
            .fn_llvm_names
            .iter()
            .find(|(_, llvm)| **llvm == fctx.current_fn_llvm_name)
            .and_then(|(symbol, _)| module_of(symbol));
        if let Some(current) = current_module {
            if let Some(symbol) = candidates.iter().find(|s| module_of(s) == Some(current)) {
                return Some(*symbol);
            }
        }
        candidates
            .iter()
            .find(|s| {
                module_of(s)
                    .map(|module| module != "std" && !module.starts_with("std."))
                    .unwrap_or(true)
            })
            .or_else(|| candidates.first())
            .copied()
    }

    pub(super) fn ensure_fn_value_adapter(
        &mut self,
        name: &str,
        target: &str,
        sig: &FnSig,
    ) -> String {
        let key = format!(
            "{}({})->{}",
            target,
            sig.params
                .iter()
                .map(render_type)
                .collect::<Vec<_>>()
                .join(","),
            render_type(&sig.ret)
        );
        if let Some(existing) = self.fn_value_adapters.get(&key) {
            return existing.clone();
        }

        let adapter = format!(
            "__aic_fn_adapter_{}_{}",
            mangle(name),
            self.fn_value_adapters.len()
        );
        let mut lines = Vec::new();
        let mut params = vec!["i8* %env".to_string()];
        params.extend(
            sig.params
                .iter()
                .enumerate()
                .map(|(idx, ty)| format!("{} %arg{}", llvm_slot_type(ty), idx)),
        );
        lines.push(format!(
            "define {} @{}({}) {{",
            llvm_type(&sig.ret),
            adapter,
            params.join(", ")
        ));
        lines.push("entry:".to_string());
        lines.push("  ; adapter ignores closure env for plain functions".to_string());
        lines.push("  %env.ignore = ptrtoint i8* %env to i64".to_string());
        // What the caller lends goes on as it is, with a second owner for a function that
        // takes it. What the caller hands over ends here when the function only uses it.
        let modes = self.modes_of(target).to_vec();
        let mut call_args = Vec::new();
        let mut handed_over = Vec::new();
        for (index, ty) in sig.params.iter().enumerate() {
            let is_used = modes.get(index) == Some(&ParamMode::Use);
            let mut arg = format!("%arg{index}");
            match (self.callback_borrows(ty, &sig.ret), is_used) {
                (true, false) => arg = self.push_retain(ty, &arg, &mut lines),
                (false, true) => handed_over.push((ty.clone(), arg.clone())),
                _ => {}
            }
            call_args.push(format!("{} {arg}", llvm_slot_type(ty)));
        }
        let call_args = call_args.join(", ");
        self.push_wrapped_call(target, &call_args, &sig.ret, &handed_over, &mut lines);
        lines.push("}".to_string());
        self.deferred_fn_defs.push(lines);
        self.fn_value_adapters.insert(key, adapter.clone());
        adapter
    }

    pub(super) fn build_fn_value_from_symbol(
        &mut self,
        symbol: &str,
        layout: &FnLayoutType,
        env_ptr: &str,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let fn_sig_text = format!(
            "{} (i8*{})*",
            llvm_type(&layout.ret),
            if layout.params.is_empty() {
                String::new()
            } else {
                format!(
                    ", {}",
                    layout
                        .params
                        .iter()
                        .map(llvm_slot_type)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        );
        let fn_ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {} = bitcast {} @{} to i8*",
            fn_ptr, fn_sig_text, symbol
        ));
        let pair_ty = llvm_type(&LType::Fn(layout.repr.clone()));
        let v0 = self.new_temp();
        fctx.lines.push(format!(
            "  {} = insertvalue {} undef, i8* {}, 0",
            v0, pair_ty, fn_ptr
        ));
        let v1 = self.new_temp();
        fctx.lines.push(format!(
            "  {} = insertvalue {} {}, i8* {}, 1",
            v1, pair_ty, v0, env_ptr
        ));
        Some(Value {
            ty: LType::Fn(layout.repr.clone()),
            repr: Some(v1),
        })
    }

    pub(super) fn gen_fn_value_call(
        &mut self,
        callee: Value,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let LType::Fn(repr) = &callee.ty else {
            self.diagnostics.push(Diagnostic::error(
                "E5032",
                "indirect call expects callee of type Fn(...) -> ...",
                self.file,
                span,
            ));
            return None;
        };
        let layout = self.fn_layout(repr, span)?;

        if args.len() != layout.params.len() {
            self.diagnostics.push(Diagnostic::error(
                "E5013",
                format!(
                    "function value call arity mismatch: expected {}, got {}",
                    layout.params.len(),
                    args.len()
                ),
                self.file,
                span,
            ));
            return None;
        }

        let mut values = Vec::with_capacity(args.len());
        for (idx, expr) in args.iter().enumerate() {
            let expected = &layout.params[idx];
            let has_hint = self.program.expr_type_hints.contains_key(&expr.node);
            let value = self.gen_argument(expr, (!has_hint).then_some(expected), fctx)?;
            let value = self.coerce_value_to_expected(value, expected, expr.span, fctx)?;
            if value.ty != *expected {
                self.diagnostics.push(Diagnostic::error(
                    "E5014",
                    format!(
                        "indirect call argument {} expected '{}', found '{}'",
                        idx + 1,
                        render_type(expected),
                        render_type(&value.ty)
                    ),
                    self.file,
                    expr.span,
                ));
                return None;
            }
            values.push(value);
        }
        // Until here the scope has them, so that a panic or an early exit in another
        // argument releases them.
        let mut modes = Vec::with_capacity(values.len());
        for ty in &layout.params {
            modes.push(match self.callback_borrows(ty, &layout.ret) {
                true => ParamMode::Use,
                false => ParamMode::Take,
            });
        }
        let operands = values.iter().cloned().zip(layout.params.iter().cloned());
        let rendered = self.call_operands(operands.collect(), None, &modes, None, fctx);
        self.finish_borrows(&values, fctx);
        self.keep_lent_values(&values, None, fctx);

        let callee_repr = callee
            .repr
            .clone()
            .unwrap_or_else(|| default_value(&callee.ty));
        let pair_ty = llvm_type(&callee.ty);

        let fn_raw = self.new_temp();
        fctx.lines.push(format!(
            "  {} = extractvalue {} {}, 0",
            fn_raw, pair_ty, callee_repr
        ));
        let env_raw = self.new_temp();
        fctx.lines.push(format!(
            "  {} = extractvalue {} {}, 1",
            env_raw, pair_ty, callee_repr
        ));
        self.panic_if_empty(&fn_raw, span, fctx);

        let typed_fn = self.new_temp();
        let fn_sig_text = format!(
            "{} (i8*{})*",
            llvm_type(&layout.ret),
            if layout.params.is_empty() {
                String::new()
            } else {
                format!(
                    ", {}",
                    layout
                        .params
                        .iter()
                        .map(llvm_slot_type)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        );
        fctx.lines.push(format!(
            "  {} = bitcast i8* {} to {}",
            typed_fn, fn_raw, fn_sig_text
        ));

        let mut call_args = vec![format!("i8* {}", env_raw)];
        call_args.extend(rendered);

        if *layout.ret == LType::Unit {
            fctx.lines.push(format!(
                "  call void {}({})",
                typed_fn,
                call_args.join(", ")
            ));
            return Some(Value {
                ty: LType::Unit,
                repr: None,
            });
        }

        let out = self.new_temp();
        fctx.lines.push(format!(
            "  {} = call {} {}({})",
            out,
            llvm_type(&layout.ret),
            typed_fn,
            call_args.join(", ")
        ));
        let result = Value {
            ty: (*layout.ret).clone(),
            repr: Some(out),
        };
        Some(self.temp_value(result, fctx))
    }

    fn gen_closure_value(
        &mut self,
        closure: &ir::Expr,
        params: &[ir::ClosureParam],
        ret_type: ir::TypeId,
        body: &ir::Block,
        expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let span = closure.span;
        let capture_names = self.collect_closure_capture_names(params, body, &fctx.vars);
        let mut captures = Vec::new();
        for (name, is_callee) in capture_names {
            let Some(local) = find_local(&fctx.vars, &name) else {
                // A callee (or callee path root) that is no local names a
                // function (a generic or std function is not in `fn_sigs`
                // yet) or a module; the call resolves it as usual.
                if is_callee {
                    continue;
                }
                self.diagnostics.push(Diagnostic::error(
                    "E5031",
                    format!("closure capture '{}' is not available in this scope", name),
                    self.file,
                    span,
                ));
                return None;
            };
            captures.push((name, local));
        }

        let inferred_param_tys = match expected_ty {
            Some(LType::Fn(repr)) => self
                .fn_layout(repr, span)
                .map(|layout| layout.params)
                .filter(|tys| tys.len() == params.len()),
            _ => None,
        };

        let mut param_tys = Vec::new();
        for (idx, param) in params.iter().enumerate() {
            let ty = if let Some(ty_id) = param.ty {
                self.type_from_id(ty_id, param.span)?
            } else if let Some(inferred) = inferred_param_tys
                .as_ref()
                .and_then(|tys| tys.get(idx))
                .cloned()
            {
                inferred
            } else {
                self.diagnostics.push(Diagnostic::error(
                    "E5033",
                    format!(
                        "closure parameter '{}' requires an explicit type",
                        param.name
                    ),
                    self.file,
                    span,
                ));
                return None;
            };
            param_tys.push(ty);
        }
        let ret = self.type_from_id(ret_type, span)?;
        let layout = FnLayoutType {
            repr: render_applied_type("Fn", &{
                let mut all = param_tys.clone();
                all.push(ret.clone());
                all
            }),
            params: param_tys.clone(),
            ret: Box::new(ret.clone()),
        };

        let (env_ptr, is_counted) = self.alloc_closure_env(closure.node, &captures, fctx);

        let closure_name = format!("__aic_closure_{}", self.closure_counter);
        self.closure_counter += 1;
        let around = &fctx.current_fn_llvm_name;
        let around = self.closures.get(around).map_or(around, |it| &it.within);
        let code = ClosureCode {
            within: around.clone(),
            node: closure.node,
        };
        self.closures.insert(closure_name.clone(), code);
        self.emit_closure_helper(&closure_name, params, &param_tys, &ret, body, &captures);
        let closure = self.build_fn_value_from_symbol(&closure_name, &layout, &env_ptr, fctx)?;
        if !is_counted {
            fctx.mem.literals.extend(closure.repr.clone());
            return Some(closure);
        }
        Some(self.temp_value(closure, fctx))
    }

    pub(super) fn closure_env_layout(&self, captures: &[(String, Local)]) -> StructLayoutType {
        StructLayoutType {
            llvm: Default::default(),
            drop_flag: false,
            repr: "__ClosureEnv".to_string(),
            fields: captures
                .iter()
                .map(|(name, local)| StructFieldType {
                    name: name.clone(),
                    ty: local.ty.clone(),
                })
                .collect(),
        }
    }

    /// The environment holds its own reference to every captured value, and
    /// takes over the handles that move into the closure `node`. A closure that
    /// nothing keeps borrows what it captures. The second part of the result says
    /// whether the environment counts its references.
    pub(super) fn alloc_closure_env(
        &mut self,
        node: ir::NodeId,
        captures: &[(String, Local)],
        fctx: &mut FnCtx,
    ) -> (String, bool) {
        if captures.is_empty() {
            return ("null".to_string(), false);
        }

        let env_ty = LType::from(self.closure_env_layout(captures));
        let env_llvm = llvm_type(&env_ty);
        let can_borrow = self.last_uses.borrows().closures.contains(&node);
        let borrows = self.borrows_value(can_borrow, &env_ty) && !self.type_is_unique(&env_ty);
        let mut env = "undef".to_string();
        for (idx, (name, local)) in captures.iter().enumerate() {
            let slot_llvm = llvm_slot_type(&local.ty);
            let value = if borrows {
                self.load_local(local, fctx)
            } else {
                self.capture_local(node, name, local, fctx)
            };
            if matches!(local.ty, LType::Ref { is_mutable, .. } if is_mutable) {
                generator_reference::note_captured_reference(local, fctx);
            }
            let captured = slot_repr(&value, &local.ty);
            let next = self.new_temp();
            fctx.lines.push(format!(
                "  {next} = insertvalue {env_llvm} {env}, {slot_llvm} {captured}, {idx}"
            ));
            env = next;
        }
        let env = Value {
            ty: env_ty,
            repr: Some(env),
        };
        let env = if borrows {
            self.emit_borrowed_box(&env, fctx)
        } else {
            self.emit_owned_box(&env, fctx)
        };
        (env, !borrows)
    }

    pub(super) fn emit_closure_helper(
        &mut self,
        closure_name: &str,
        params: &[ir::ClosureParam],
        param_tys: &[LType],
        ret_ty: &LType,
        body: &ir::Block,
        captures: &[(String, Local)],
    ) {
        let mut param_defs = vec!["i8* %env".to_string()];
        param_defs.extend(
            param_tys
                .iter()
                .enumerate()
                .map(|(idx, ty)| format!("{} %arg{}", llvm_slot_type(ty), idx)),
        );

        let mut fctx = FnCtx::of_helper(closure_name, param_tys.to_vec(), ret_ty.clone());
        fctx.debug_scope = self.debug_scope("closure", closure_name, body.span);

        if captures.is_empty() {
            fctx.lines
                .push("  %env_ignore = ptrtoint i8* %env to i64".to_string());
        } else {
            let env_layout = self.closure_env_layout(captures);
            let env_ty = LType::from(env_layout);
            let env_llvm = llvm_type(&env_ty);
            let env_ptr = self.new_temp();
            fctx.lines
                .push(format!("  {} = bitcast i8* %env to {}*", env_ptr, env_llvm));
            for (idx, (name, local)) in captures.iter().enumerate() {
                let field_ptr = self.new_temp();
                fctx.lines.push(format!(
                    "  {} = getelementptr inbounds {}, {}* {}, i32 0, i32 {}",
                    field_ptr, env_llvm, env_llvm, env_ptr, idx
                ));
                if self.type_is_counted_data(&local.ty) {
                    // The closure keeps it during the call, and its body cannot
                    // assign to it.
                    self.bind_borrowed_slot(name, local.ty.clone(), field_ptr, &mut fctx);
                    self.note_variable(name, None, &mut fctx);
                    continue;
                }
                let captured = self.new_temp();
                fctx.lines.push(format!(
                    "  {} = load {}, {}* {}",
                    captured,
                    llvm_slot_type(&local.ty),
                    llvm_slot_type(&local.ty),
                    field_ptr
                ));
                let value = Value {
                    ty: local.ty.clone(),
                    repr: Some(captured),
                };
                let value = self.emit_retain(&value, &mut fctx);
                let slot = self.new_temp();
                fctx.lines
                    .push(format!("  {} = alloca {}", slot, llvm_slot_type(&local.ty)));
                fctx.lines.push(format!(
                    "  store {}, {}* {}",
                    slot_operand(&value, &local.ty),
                    llvm_slot_type(&local.ty),
                    slot
                ));
                self.bind_owned_slot(name, local.ty.clone(), slot, &mut fctx);
                self.note_variable(name, None, &mut fctx);
            }
        }

        for (idx, param) in params.iter().enumerate() {
            let Some(ty) = param_tys.get(idx).cloned() else {
                continue;
            };
            let ptr = self.new_temp();
            fctx.lines
                .push(format!("  {} = alloca {}", ptr, llvm_slot_type(&ty)));
            fctx.lines.push(format!(
                "  store {} %arg{}, {}* {}",
                llvm_slot_type(&ty),
                idx,
                llvm_slot_type(&ty),
                ptr
            ));
            if self.callback_borrows(&ty, ret_ty) {
                self.bind_borrowed_slot(&param.name, ty, ptr, &mut fctx);
            } else {
                self.bind_owned_slot(&param.name, ty, ptr, &mut fctx);
            }
            self.note_variable(&param.name, Some(idx + 1), &mut fctx);
        }

        fctx.tail_return_mode = true;
        let tail = self.gen_block_with_expected_tail(body, Some(ret_ty), &mut fctx);
        fctx.tail_return_mode = false;
        let tail = match tail {
            Some(value) if !fctx.terminated => {
                self.coerce_value_to_expected(value, ret_ty, body.span, &mut fctx)
            }
            tail => tail,
        };
        let tail = self.close_region(tail, &mut fctx);
        if !fctx.terminated {
            match ret_ty {
                LType::Unit => fctx.lines.push("  ret void".to_string()),
                _ => {
                    let value = tail.unwrap_or(Value {
                        ty: ret_ty.clone(),
                        repr: Some(default_value(ret_ty)),
                    });
                    if value.ty != *ret_ty {
                        self.diagnostics.push(Diagnostic::error(
                            "E5035",
                            "closure body return type does not match declared type",
                            self.file,
                            body.span,
                        ));
                        fctx.lines.push(format!(
                            "  ret {} {}",
                            llvm_type(ret_ty),
                            default_value(ret_ty)
                        ));
                    } else {
                        fctx.lines.push(format!(
                            "  ret {} {}",
                            llvm_type(ret_ty),
                            value.repr.unwrap_or_else(|| default_value(ret_ty))
                        ));
                    }
                }
            }
        }

        let mut lines = Vec::new();
        lines.push(format!(
            "define {} @{closure_name}({}){} {{",
            llvm_type(ret_ty),
            param_defs.join(", "),
            attachment(fctx.debug_scope)
        ));
        generator_memory::hoist_allocas(&mut fctx.lines);
        self.mark_owners(&mut fctx.lines);
        lines.extend(fctx.lines);
        lines.push("}".to_string());
        self.deferred_fn_defs.push(lines);
    }

    pub(super) fn collect_closure_capture_names(
        &self,
        params: &[ir::ClosureParam],
        body: &ir::Block,
        vars: &[BTreeMap<String, Local>],
    ) -> Vec<(String, bool)> {
        let mut known_functions = self.fn_sigs.keys().cloned().collect::<BTreeSet<_>>();
        known_functions.extend(self.variant_ctors.keys().cloned());
        known_functions.extend(self.generic_fn_instances.keys().cloned());
        known_functions.insert("Some".to_string());
        known_functions.insert("None".to_string());
        known_functions.insert("Ok".to_string());
        known_functions.insert("Err".to_string());
        // A const is read where it is used, like a function.
        known_functions.extend(self.const_defs.keys().cloned());
        // A local wins over a function or a const with the same name, as in
        // the checker.
        known_functions.retain(|name| find_local(vars, name).is_none());

        let mut scopes = vec![params
            .iter()
            .map(|param| param.name.clone())
            .collect::<BTreeSet<_>>()];
        let mut captures = BTreeSet::new();
        collect_closure_captures_block(body, &mut scopes, &mut captures, &known_functions);
        // Names used only as callees are marked: they may be functions. A name with
        // a dot is the path of a function (`a.util.add`).
        captures
            .into_iter()
            .filter(|name| !name.contains('.'))
            .filter_map(|name| match name.strip_prefix(CALLEE_CAPTURE_MARK) {
                Some(callee) => Some((callee.to_string(), true)),
                None => Some((name, false)),
            })
            .fold(
                Vec::<(String, bool)>::new(),
                |mut out, (name, is_callee)| {
                    match out.iter_mut().find(|(existing, _)| *existing == name) {
                        // Also used as a value: a real capture.
                        Some(entry) => entry.1 &= is_callee,
                        None => out.push((name, is_callee)),
                    }
                    out
                },
            )
    }

    fn wrapper_matches_intrinsic(&self, wrapper: Option<&FnSig>, intrinsic: &str) -> bool {
        let (Some(wrapper), Some(intrinsic)) = (wrapper, self.fn_sigs.get(intrinsic)) else {
            return true;
        };
        wrapper.params == intrinsic.params && wrapper.ret == intrinsic.ret
    }

    /// The checker's symbol for a call lowered under `name`, kept only when
    /// it is a function declared as `name`. A call can be lowered under
    /// another name than the function the checker resolved: `json.encode`
    /// lowers to `aic_json_serde_encode_intrinsic`. There the symbol does not
    /// name the callee, so it is dropped and the callers fall back to the bare
    /// name. For a call through a trait bound see `called_method`.
    pub(super) fn callee_symbol(
        &self,
        name: &str,
        symbol: Option<ir::SymbolId>,
    ) -> Option<ir::SymbolId> {
        symbol.filter(|symbol| {
            self.functions_by_symbol
                .get(symbol)
                .is_some_and(|func| func.name == name)
        })
    }

    /// Signature of the non-generic function a call to `name` reaches. With
    /// a symbol from `callee_symbol` it is that function's own signature.
    /// Without one the bare-name lookup is the only option: the call was
    /// synthesized by codegen (invariant helpers) or was lowered to a std
    /// intrinsic, and no checker symbol names the callee.
    pub(super) fn callee_sig(&self, name: &str, symbol: Option<ir::SymbolId>) -> Option<FnSig> {
        match symbol {
            Some(symbol) => self.fn_sigs_by_symbol.get(&symbol).cloned(),
            None => self.fn_sig(name).cloned(),
        }
    }

    /// LLVM name of the function a call to `name` reaches. Of several
    /// functions with one name, all but the first (or the `main` of the entry
    /// module) have a symbol-suffixed LLVM name, so only a symbol finds them.
    pub(super) fn callee_llvm_name(&self, name: &str, symbol: Option<ir::SymbolId>) -> String {
        symbol
            .and_then(|symbol| self.fn_llvm_names.get(&symbol).cloned())
            .unwrap_or_else(|| mangle(name))
    }

    /// Whether the function a call to `name` reaches takes `&mut self`.
    pub(super) fn has_mutable_receiver(&self, name: &str, symbol: Option<ir::SymbolId>) -> bool {
        match symbol {
            Some(symbol) => self.mutable_receiver_symbols.contains(&symbol),
            None => self.mutable_receiver_fns.contains(name),
        }
    }

    pub(super) fn fn_sig(&self, name: &str) -> Option<&FnSig> {
        self.call_sig_overrides
            .iter()
            .rev()
            .find(|entry| entry.name == name)
            .map(|entry| &entry.sig)
            .or_else(|| self.fn_sigs.get(name))
    }

    pub(super) fn type_module_guard_for_symbol(&mut self, symbol: ir::SymbolId) -> TypeModuleGuard {
        if let Some(module) = self.function_modules_by_symbol.get(&symbol).cloned() {
            self.type_module_stack.push(module);
            TypeModuleGuard {
                stack: &mut self.type_module_stack as *mut _,
                pushed: true,
            }
        } else {
            TypeModuleGuard {
                stack: std::ptr::null_mut(),
                pushed: false,
            }
        }
    }

    /// Runs `work` for the function `symbol`. Its positions are places in the file of
    /// its module, so a diagnostic has to name that file.
    pub(super) fn with_file_of<R>(
        &mut self,
        symbol: ir::SymbolId,
        work: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let module = self.function_modules_by_symbol.get(&symbol);
        let file = module.and_then(|module| self.resolution?.module_files.get(module));
        let outer = self.file;
        self.file = file.map_or(outer, String::as_str);
        let result = work(self);
        self.file = outer;
        result
    }

    pub(super) fn current_type_module(&self) -> Option<&str> {
        self.type_module_stack.last().map(String::as_str)
    }

    pub(super) fn visible_struct_template(&self, name: &str) -> Option<&StructTemplate> {
        if let Some((module, short)) = name.rsplit_once('.') {
            return self
                .struct_templates_by_module
                .get(&(module.to_string(), short.to_string()));
        }

        let short = name.rsplit('.').next().unwrap_or(name);
        if let Some(module) = self.current_type_module() {
            if let Some(template) = self
                .struct_templates_by_module
                .get(&(module.to_string(), short.to_string()))
            {
                return Some(template);
            }
            if let Some(resolution) = self.resolution {
                if let Some(imports) = resolution.module_imports.get(module) {
                    for import in imports {
                        if let Some(template) = self
                            .struct_templates_by_module
                            .get(&(import.clone(), short.to_string()))
                        {
                            return Some(template);
                        }
                    }
                }
            }
        }
        self.struct_templates.get(short)
    }

    pub(super) fn visible_enum_template(&self, name: &str) -> Option<&EnumTemplate> {
        if let Some((module, short)) = name.rsplit_once('.') {
            return self
                .enum_templates_by_module
                .get(&(module.to_string(), short.to_string()));
        }

        let short = name.rsplit('.').next().unwrap_or(name);
        if let Some(module) = self.current_type_module() {
            if let Some(template) = self
                .enum_templates_by_module
                .get(&(module.to_string(), short.to_string()))
            {
                return Some(template);
            }
            if let Some(resolution) = self.resolution {
                if let Some(imports) = resolution.module_imports.get(module) {
                    for import in imports {
                        if let Some(template) = self
                            .enum_templates_by_module
                            .get(&(import.clone(), short.to_string()))
                        {
                            return Some(template);
                        }
                    }
                }
            }
        }
        self.enum_templates.get(short)
    }

    pub(super) fn sig_matches_shape(&self, name: &str, params: &[&str], ret: &str) -> bool {
        let Some(sig) = self.fn_sig(name) else {
            return false;
        };
        if sig.params.len() != params.len() {
            return false;
        }
        if sig
            .params
            .iter()
            .zip(params.iter())
            .any(|(actual, expected)| render_type(actual) != *expected)
        {
            return false;
        }
        render_type(&sig.ret) == ret
    }

    /// Signature of the call to `name` with arguments of `arg_types`: the
    /// function's own signature, or the one generic instance at those
    /// types. `symbol` is the checker's resolution of the call; when it
    /// names a function called `name` (see `callee_symbol`) only that
    /// function and its instances are considered.
    pub(super) fn resolve_call_sig_for_types(
        &mut self,
        name: &str,
        symbol: Option<ir::SymbolId>,
        arg_types: &[LType],
        span: crate::span::Span,
    ) -> Option<FnSig> {
        let symbol = self.callee_symbol(name, symbol);
        if let Some(sig) = self.callee_sig(name, symbol) {
            if sig.params == arg_types {
                return Some(sig);
            }
        }

        if let Some(instances) = self.generic_fn_instances.get(name) {
            let matches = instances
                .values()
                .filter(|instance| symbol.is_none_or(|symbol| instance.symbol == symbol))
                .filter(|instance| instance.params == arg_types)
                .collect::<Vec<_>>();
            if matches.len() == 1 {
                let instance = matches[0];
                return Some(FnSig {
                    is_extern: false,
                    extern_symbol: None,
                    extern_abi: None,
                    is_intrinsic: false,
                    intrinsic_abi: None,
                    params: instance.params.clone(),
                    ret: instance.ret.clone(),
                });
            }
            if matches.len() > 1 {
                self.diagnostics.push(Diagnostic::error(
                    "E5014",
                    format!("ambiguous generic call to '{}'", name),
                    self.file,
                    span,
                ));
                return None;
            }
        }
        None
    }
}

fn type_uses_generic(ty: &str, generic: &str) -> bool {
    if ty == generic {
        return true;
    }
    extract_generic_args(ty)
        .map(|args| args.iter().any(|arg| type_uses_generic(arg, generic)))
        .unwrap_or(false)
}

/// Type arguments deeper than this indicate unbounded monomorphization.
const MAX_GENERIC_INSTANCE_DEPTH: usize = 12;

fn type_nesting_depth(ty: &str) -> usize {
    let mut depth = 0usize;
    let mut max = 0usize;
    for ch in ty.chars() {
        match ch {
            '[' => {
                depth += 1;
                max = max.max(depth);
            }
            ']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    max
}

/// The first surrogate code point (U+D800), which no `Char` holds.
const SURROGATE_FIRST: u32 = 0xD800;
/// The first code point after the surrogates (U+E000).
const SURROGATE_AFTER: u32 = 0xE000;

/// The element type of a `Range[E]` value that `for` steps natively: an
/// integer type other than `Int`, or `Char`. `Range[Int]` uses std's
/// `Iterator` impl (`Range::next`).
fn native_range_element(ty: &LType) -> Option<LType> {
    let LType::Struct(layout) = ty else {
        return None;
    };
    if base_type_name(&layout.repr) != "Range" {
        return None;
    }
    let elem = layout
        .fields
        .iter()
        .find(|field| field.name == "start")?
        .ty
        .clone();
    matches!(
        elem,
        LType::ISize
            | LType::USize
            | LType::Int8
            | LType::Int16
            | LType::Int32
            | LType::Int64
            | LType::Int128
            | LType::UInt8
            | LType::UInt16
            | LType::UInt32
            | LType::UInt64
            | LType::UInt128
            | LType::Char
    )
    .then_some(elem)
}

/// Whether `stmt` binds a part of such a temporary.
fn reads_destructured(stmt: &ir::Stmt) -> bool {
    let ir::Stmt::Let { expr, .. } = stmt else {
        return false;
    };
    let mut place = expr;
    while let ir::ExprKind::FieldAccess { base, .. } = &place.kind {
        place = base;
    }
    matches!(&place.kind, ir::ExprKind::Var(name) if crate::parser::is_destructured_temporary(name))
}

/// The name of an `extern` function in C code.
fn name_in_c(func: &ir::Function) -> Option<String> {
    let name = crate::contracts::foreign::behind_checks(&func.name).map_or(&*func.name, |it| it.1);
    func.is_extern.then(|| name.to_string())
}

#[cfg(test)]
mod specialization_tests {
    use super::*;

    #[test]
    fn resolved_instances_use_the_index_regardless_of_definition_order() {
        crate::driver::run_on_compiler_stack("index", || {
            let folder = tempfile::tempdir().unwrap();
            let input = folder.path().join("main.aic");
            let identity = "fn identity[T](x: T) -> T { x }\n";
            let filler = (0..256)
                .map(|i| format!("fn f{i}() -> Int {{ {i} }}\n"))
                .collect::<String>();
            let calls = "n = identity(n);\n".repeat(128);
            let main = format!("fn main() -> Int {{ let mut n = 42;\n{calls}n }}\n");
            for source in [
                format!("{identity}{filler}{main}"),
                format!("{filler}{identity}{main}"),
            ] {
                std::fs::write(&input, source).unwrap();
                let front = crate::driver::run_frontend(&input).unwrap();
                assert!(
                    !crate::driver::has_errors(&front.diagnostics),
                    "{:?}",
                    front.diagnostics
                );
                let program = front.lowered();
                let mut generator = Generator::new(
                    &program,
                    Some(&front.resolution),
                    &front.file,
                    CodegenOptions::default(),
                );
                generator.generate();
                assert!(
                    generator.diagnostics.is_empty(),
                    "{:?}",
                    generator.diagnostics
                );
                assert_eq!(generator.specialization_hits, 128);
                let func = generator
                    .functions_by_symbol
                    .values()
                    .find(|func| func.name == "identity")
                    .unwrap();
                let indexed = &generator.specializations[&func.symbol];
                assert_eq!(indexed.len(), 1);
                assert!(Rc::ptr_eq(
                    &indexed[&vec!["Int".to_string()]],
                    generator.generic_fn_instances["identity"]
                        .values()
                        .next()
                        .unwrap()
                ));
            }
        })
        .unwrap();
    }

    #[test]
    fn specialization_keys_keep_argument_order_and_the_manglers_space_rule() {
        let compact = vec!["Vec[Result[Int,String]]".to_string(), "Bool".to_string()];
        let formatted = vec!["Vec[Result[Int, String]]".to_string(), "Bool".to_string()];
        assert!(matches!(
            Generator::specialization_types(&compact),
            std::borrow::Cow::Borrowed(_)
        ));
        assert_eq!(
            Generator::specialization_types(&formatted),
            Generator::specialization_types(&compact)
        );
        let mut reversed = compact.clone();
        reversed.reverse();
        assert_ne!(
            Generator::specialization_types(&reversed),
            Generator::specialization_types(&compact)
        );
    }
}
