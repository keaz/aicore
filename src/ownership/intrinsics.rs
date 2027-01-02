//! What the intrinsics do with their arguments (ADR 0002, "By construct").
//!
//! The code generator and the runtime implement an intrinsic, so this table is
//! the only place that says whether it keeps an argument. An argument counts as
//! kept when the generated code stores it, or gives it to another thread. It
//! counts as borrowed when the runtime only reads it or copies its bytes.
//!
//! Every intrinsic of `std` with a parameter that is not plain needs an entry;
//! a test compares the table with the declarations.

use std::collections::BTreeSet;

use super::FnOwnership;

/// The intrinsics that keep none of their arguments and whose result is a new
/// value, in name order.
const BORROWING: &[&str] = &[
    "aic_arbitrary_intrinsic",
    "aic_buffer_from_bytes_intrinsic",
    "aic_buffer_patch_u16_be_intrinsic",
    "aic_buffer_patch_u16_le_intrinsic",
    "aic_buffer_patch_u32_be_intrinsic",
    "aic_buffer_patch_u32_le_intrinsic",
    "aic_buffer_patch_u64_be_intrinsic",
    "aic_buffer_patch_u64_le_intrinsic",
    "aic_buffer_position_intrinsic",
    "aic_buffer_read_bytes_intrinsic",
    "aic_buffer_read_cstring_intrinsic",
    "aic_buffer_read_i16_be_intrinsic",
    "aic_buffer_read_i16_le_intrinsic",
    "aic_buffer_read_i32_be_intrinsic",
    "aic_buffer_read_i32_le_intrinsic",
    "aic_buffer_read_i64_be_intrinsic",
    "aic_buffer_read_i64_le_intrinsic",
    "aic_buffer_read_length_prefixed_intrinsic",
    "aic_buffer_read_u16_be_intrinsic",
    "aic_buffer_read_u16_le_intrinsic",
    "aic_buffer_read_u32_be_intrinsic",
    "aic_buffer_read_u32_le_intrinsic",
    "aic_buffer_read_u64_be_intrinsic",
    "aic_buffer_read_u64_le_intrinsic",
    "aic_buffer_read_u8_intrinsic",
    "aic_buffer_remaining_intrinsic",
    "aic_buffer_reset_intrinsic",
    "aic_buffer_seek_intrinsic",
    "aic_buffer_to_bytes_intrinsic",
    "aic_buffer_write_bytes_intrinsic",
    "aic_buffer_write_cstring_intrinsic",
    "aic_buffer_write_i16_be_intrinsic",
    "aic_buffer_write_i16_le_intrinsic",
    "aic_buffer_write_i32_be_intrinsic",
    "aic_buffer_write_i32_le_intrinsic",
    "aic_buffer_write_i64_be_intrinsic",
    "aic_buffer_write_i64_le_intrinsic",
    "aic_buffer_write_string_prefixed_intrinsic",
    "aic_buffer_write_u16_be_intrinsic",
    "aic_buffer_write_u16_le_intrinsic",
    "aic_buffer_write_u32_be_intrinsic",
    "aic_buffer_write_u32_le_intrinsic",
    "aic_buffer_write_u64_be_intrinsic",
    "aic_buffer_write_u64_le_intrinsic",
    "aic_buffer_write_u8_intrinsic",
    "aic_bytes_byte_at_intrinsic",
    "aic_bytes_find_byte_intrinsic",
    "aic_bytes_from_byte_values_intrinsic",
    "aic_bytes_is_valid_utf8_intrinsic",
    "aic_bytes_to_byte_values_intrinsic",
    "aic_bytes_to_string_lossy_intrinsic",
    "aic_char_chars_intrinsic",
    "aic_char_from_chars_intrinsic",
    "aic_conc_arc_new_intrinsic",
    "aic_conc_cancel_intrinsic",
    "aic_conc_cancel_value_intrinsic",
    "aic_conc_join_intrinsic",
    "aic_conc_join_timeout_intrinsic",
    "aic_conc_join_value_intrinsic",
    "aic_conc_mutex_lock_intrinsic",
    "aic_conc_mutex_unlock_intrinsic",
    "aic_conc_payload_take_value_intrinsic",
    "aic_conc_poll_value_intrinsic",
    "aic_conc_recv_value_intrinsic",
    "aic_conc_rwlock_read_intrinsic",
    "aic_conc_rwlock_write_lock_intrinsic",
    "aic_conc_rwlock_write_unlock_intrinsic",
    "aic_conc_scope_cancel_intrinsic",
    "aic_conc_scope_close_intrinsic",
    "aic_conc_scope_join_all_intrinsic",
    "aic_conc_wait_any_intrinsic",
    "aic_crypto_base64_decode_intrinsic",
    "aic_crypto_base64_encode_intrinsic",
    "aic_crypto_hex_decode_intrinsic",
    "aic_crypto_hex_encode_intrinsic",
    "aic_crypto_hmac_sha256_intrinsic",
    "aic_crypto_hmac_sha256_raw_intrinsic",
    "aic_crypto_md5_intrinsic",
    "aic_crypto_pbkdf2_sha256_intrinsic",
    "aic_crypto_secure_eq_intrinsic",
    "aic_crypto_sha256_intrinsic",
    "aic_crypto_sha256_raw_intrinsic",
    "aic_debug_text_intrinsic",
    "aic_env_get_intrinsic",
    "aic_env_remove_intrinsic",
    "aic_env_set_cwd_intrinsic",
    "aic_env_set_intrinsic",
    "aic_env_take_secret_intrinsic",
    "aic_fs_append_bytes_intrinsic",
    "aic_fs_append_text_intrinsic",
    "aic_fs_copy_intrinsic",
    "aic_fs_create_symlink_intrinsic",
    "aic_fs_delete_intrinsic",
    "aic_fs_dir_append_text_intrinsic",
    "aic_fs_dir_create_intrinsic",
    "aic_fs_dir_create_private_intrinsic",
    "aic_fs_dir_delete_intrinsic",
    "aic_fs_dir_exists_intrinsic",
    "aic_fs_dir_list_intrinsic",
    "aic_fs_dir_open_intrinsic",
    "aic_fs_dir_open_read_intrinsic",
    "aic_fs_dir_open_with_intrinsic",
    "aic_fs_dir_open_write_intrinsic",
    "aic_fs_dir_read_text_intrinsic",
    "aic_fs_dir_share_intrinsic",
    "aic_fs_dir_subdir_intrinsic",
    "aic_fs_dir_sync_intrinsic",
    "aic_fs_dir_write_text_intrinsic",
    "aic_fs_exists_intrinsic",
    "aic_fs_file_flush_intrinsic",
    "aic_fs_file_length_intrinsic",
    "aic_fs_file_lock_intrinsic",
    "aic_fs_file_read_at_intrinsic",
    "aic_fs_file_read_bytes_intrinsic",
    "aic_fs_file_read_line_intrinsic",
    "aic_fs_file_set_length_intrinsic",
    "aic_fs_file_sync_intrinsic",
    "aic_fs_file_unlock_intrinsic",
    "aic_fs_file_write_at_intrinsic",
    "aic_fs_file_write_str_intrinsic",
    "aic_fs_list_dir_intrinsic",
    "aic_fs_metadata_intrinsic",
    "aic_fs_mkdir_all_intrinsic",
    "aic_fs_mkdir_intrinsic",
    "aic_fs_mkdir_private_intrinsic",
    "aic_fs_move_intrinsic",
    "aic_fs_open_append_intrinsic",
    "aic_fs_open_read_intrinsic",
    "aic_fs_open_with_intrinsic",
    "aic_fs_open_write_intrinsic",
    "aic_fs_read_bytes_intrinsic",
    "aic_fs_read_secret_intrinsic",
    "aic_fs_read_symlink_intrinsic",
    "aic_fs_read_text_intrinsic",
    "aic_fs_rmdir_intrinsic",
    "aic_fs_set_readonly_intrinsic",
    "aic_fs_sync_dir_intrinsic",
    "aic_fs_temp_dir_intrinsic",
    "aic_fs_temp_file_intrinsic",
    "aic_fs_walk_dir_intrinsic",
    "aic_fs_write_bytes_intrinsic",
    "aic_fs_write_text_intrinsic",
    "aic_io_eprint_str_intrinsic",
    "aic_io_file_flush_intrinsic",
    "aic_io_file_read_line_intrinsic",
    "aic_io_file_write_str_intrinsic",
    "aic_io_mock_reader_install_intrinsic",
    "aic_io_panic_intrinsic",
    "aic_io_print_str_intrinsic",
    "aic_io_println_str_intrinsic",
    "aic_io_prompt_intrinsic",
    "aic_io_tcp_send_intrinsic",
    "aic_io_write_stderr_intrinsic",
    "aic_io_write_stdout_intrinsic",
    "aic_json_decode_bool_intrinsic",
    "aic_json_decode_float_intrinsic",
    "aic_json_decode_int_intrinsic",
    "aic_json_decode_string_intrinsic",
    "aic_json_encode_string_intrinsic",
    "aic_json_kind_intrinsic",
    "aic_json_object_get_intrinsic",
    "aic_json_object_keys_intrinsic",
    "aic_json_object_set_intrinsic",
    "aic_json_object_value_texts_intrinsic",
    "aic_json_parse_intrinsic",
    "aic_json_serde_decode_intrinsic",
    "aic_json_serde_encode_intrinsic",
    "aic_json_serde_schema_intrinsic",
    "aic_json_stringify_intrinsic",
    "aic_map_contains_key_intrinsic",
    "aic_map_entries_intrinsic",
    "aic_map_keys_intrinsic",
    "aic_map_size_intrinsic",
    "aic_map_values_intrinsic",
    "aic_net_async_cancel_int_intrinsic",
    "aic_net_async_cancel_string_intrinsic",
    "aic_net_async_first_accept_intrinsic",
    "aic_net_async_first_int_intrinsic",
    "aic_net_async_first_string_intrinsic",
    "aic_net_async_send_submit_intrinsic",
    "aic_net_async_wait_int_intrinsic",
    "aic_net_async_wait_string_intrinsic",
    "aic_net_dns_lookup_all_intrinsic",
    "aic_net_dns_lookup_intrinsic",
    "aic_net_dns_reverse_intrinsic",
    "aic_net_tcp_connect_intrinsic",
    "aic_net_tcp_listen_intrinsic",
    "aic_net_tcp_send_intrinsic",
    "aic_net_tcp_send_timeout_intrinsic",
    "aic_net_udp_bind_intrinsic",
    "aic_net_udp_send_to_intrinsic",
    "aic_net_unix_connect_intrinsic",
    "aic_net_unix_listen_intrinsic",
    "aic_numeric_bigint_add_intrinsic",
    "aic_numeric_bigint_div_intrinsic",
    "aic_numeric_bigint_mul_intrinsic",
    "aic_numeric_bigint_parse_intrinsic",
    "aic_numeric_bigint_sub_intrinsic",
    "aic_numeric_biguint_add_intrinsic",
    "aic_numeric_biguint_div_intrinsic",
    "aic_numeric_biguint_mul_intrinsic",
    "aic_numeric_biguint_parse_intrinsic",
    "aic_numeric_biguint_sub_intrinsic",
    "aic_numeric_decimal_add_intrinsic",
    "aic_numeric_decimal_div_intrinsic",
    "aic_numeric_decimal_mul_intrinsic",
    "aic_numeric_decimal_parse_intrinsic",
    "aic_numeric_decimal_sub_intrinsic",
    "aic_panic_catch_intrinsic",
    "aic_path_basename_intrinsic",
    "aic_path_dirname_intrinsic",
    "aic_path_extension_intrinsic",
    "aic_path_is_abs_intrinsic",
    "aic_path_join_intrinsic",
    "aic_proc_pipe_chain_intrinsic",
    "aic_proc_pipe_intrinsic",
    "aic_proc_run_intrinsic",
    "aic_proc_run_programs_intrinsic",
    "aic_proc_run_timeout_intrinsic",
    "aic_proc_run_with_intrinsic",
    "aic_proc_spawn_intrinsic",
    "aic_proc_spawn_program_intrinsic",
    "aic_regex_captures_after_intrinsic",
    "aic_regex_captures_intrinsic",
    "aic_regex_find_all_intrinsic",
    "aic_regex_find_intrinsic",
    "aic_regex_is_match_intrinsic",
    "aic_regex_replace_intrinsic",
    "aic_secret_hmac_sha256_intrinsic",
    "aic_secret_new_intrinsic",
    "aic_secret_pbkdf2_sha256_intrinsic",
    "aic_string_byte_substring_intrinsic",
    "aic_string_bytes_to_string_lossy_intrinsic",
    "aic_string_char_at_intrinsic",
    "aic_string_contains_intrinsic",
    "aic_string_ends_with_intrinsic",
    "aic_string_format_intrinsic",
    "aic_string_index_of_intrinsic",
    "aic_string_is_ascii_intrinsic",
    "aic_string_is_valid_utf8_intrinsic",
    "aic_string_join_intrinsic",
    "aic_string_last_index_of_intrinsic",
    "aic_string_len_intrinsic",
    "aic_string_parse_float_intrinsic",
    "aic_string_parse_int_intrinsic",
    "aic_string_repeat_intrinsic",
    "aic_string_replace_intrinsic",
    "aic_string_split_first_intrinsic",
    "aic_string_split_intrinsic",
    "aic_string_starts_with_intrinsic",
    "aic_string_substring_intrinsic",
    "aic_string_to_lower_intrinsic",
    "aic_string_to_upper_intrinsic",
    "aic_string_trim_end_intrinsic",
    "aic_string_trim_intrinsic",
    "aic_string_trim_start_intrinsic",
    "aic_test_report_intrinsic",
    "aic_time_format_iso8601_intrinsic",
    "aic_time_format_rfc3339_intrinsic",
    "aic_time_parse_iso8601_intrinsic",
    "aic_time_parse_rfc3339_intrinsic",
    "aic_time_string_replace_intrinsic",
    "aic_tls_accept_intrinsic",
    "aic_tls_async_cancel_int_intrinsic",
    "aic_tls_async_cancel_string_intrinsic",
    "aic_tls_async_send_submit_intrinsic",
    "aic_tls_async_wait_int_intrinsic",
    "aic_tls_async_wait_string_intrinsic",
    "aic_tls_connect_addr_intrinsic",
    "aic_tls_export_intrinsic",
    "aic_tls_send_intrinsic",
    "aic_tls_send_timeout_intrinsic",
    "aic_tls_server_new_intrinsic",
    "aic_vec_contains_intrinsic",
    "aic_vec_index_of_intrinsic",
];

/// The types of `std` whose values can get other contents in a function that has them as
/// a parameter, so that `E1378` is about them. A `Set` is a struct with a map in it.
/// `ByteBuffer` has the same property and is left out so far.
pub(super) const CHANGING_TYPES: &[&str] = &["Map"];

/// The intrinsics that change the value of one of the [`CHANGING_TYPES`] in their first
/// argument.
const CHANGING: &[&str] = &[
    "aic_map_clear_intrinsic",
    "aic_map_insert_intrinsic",
    "aic_map_put_back_intrinsic",
    "aic_map_remove_intrinsic",
    "aic_map_take_intrinsic",
];

/// What an intrinsic does with its arguments and result, which no body shows.
/// `None` for a name that is not in the table. For data that means that the
/// call keeps every argument, because nothing says otherwise.
pub fn known_summary(name: &str) -> Option<FnOwnership> {
    let mut summary = FnOwnership::default();
    let (takes, returned, viewed): (&[usize], &[usize], &[usize]) = match name {
        "aic_buffer_close_intrinsic"
        | "aic_net_tcp_close_intrinsic"
        | "aic_net_udp_close_intrinsic"
        | "aic_proc_kill_intrinsic"
        | "aic_proc_wait_intrinsic"
        // The new stream owns the connection.
        | "aic_tls_connect_intrinsic"
        | "aic_tls_connect_timeout_intrinsic"
        | "aic_tls_accept_stream_intrinsic"
        | "aic_conc_mutex_close_intrinsic"
        | "aic_conc_rwlock_close_intrinsic"
        | "aic_conc_detach_intrinsic"
        | "aic_conc_guard_end_intrinsic"
        | "aic_fs_file_close_intrinsic"
        | "aic_io_file_close_intrinsic"
        | "aic_io_tcp_close_intrinsic"
        | "aic_tls_close_intrinsic"
        | "aic_map_close_intrinsic"
        | "aic_conc_payload_store_value_intrinsic"
        | "aic_conc_arc_new_value_intrinsic"
        | "aic_box_new_intrinsic"
        | "aic_vec_of_intrinsic"
        | "aic_vec_pop_intrinsic"
        | "aic_vec_remove_at_intrinsic"
        | "aic_vec_reverse_intrinsic"
        | "aic_vec_clear_intrinsic"
        | "aic_vec_reserve_intrinsic"
        | "aic_vec_try_reserve_intrinsic"
        | "aic_vec_shrink_to_fit_intrinsic"
        | "aic_vec_take_intrinsic"
        | "aic_vec_swap_remove_intrinsic"
        | "aic_conc_own_handle_intrinsic"
        | "aic_net_own_handle_intrinsic"
        | "aic_proc_own_handle_intrinsic"
        | "aic_secret_own_handle_intrinsic"
        | "aic_tls_own_handle_intrinsic"
        // The new thread owns its closure.
        | "aic_conc_spawn_fn_intrinsic"
        | "aic_conc_tl_new_intrinsic"
        | "aic_regex_compile_intrinsic" => (&[0], &[], &[]),
        "aic_conc_spawn_fn_stack_intrinsic"
        | "aic_conc_tl_set_intrinsic"
        | "aic_conc_scope_spawn_fn_intrinsic"
        | "aic_conc_send_value_intrinsic"
        | "aic_conc_spawn_fn_named_intrinsic"
        | "aic_fs_async_spawn_intrinsic"
        // The new stream owns the connection.
        | "aic_tls_server_accept_intrinsic" => (&[1], &[], &[]),
        "aic_vec_push_intrinsic" | "aic_vec_append_intrinsic" => (&[0, 1], &[], &[]),
        "aic_vec_set_intrinsic" | "aic_vec_insert_intrinsic" => (&[0, 2], &[], &[]),
        "aic_map_insert_intrinsic" => (&[1, 2], &[0], &[]),
        "aic_map_take_intrinsic" => (&[1, 2], &[], &[]),
        "aic_map_put_back_intrinsic" => (&[4, 5], &[0], &[]),
        "aic_map_clear_intrinsic" | "aic_map_remove_intrinsic" => (&[], &[0], &[]),
        "aic_map_get_intrinsic"
        | "aic_vec_get_intrinsic"
        | "aic_vec_first_intrinsic"
        | "aic_vec_last_intrinsic"
        | "aic_vec_slice_intrinsic" => (&[], &[], &[0]),
        "aic_conc_arc_get_value_intrinsic"
        | "aic_conc_tl_get_intrinsic"
        | "aic_conc_payload_view_value_intrinsic" => {
            summary.borrowed_result = true;
            (&[], &[], &[])
        }
        name if BORROWING.binary_search(&name).is_ok() => (&[], &[], &[]),
        _ => return None,
    };
    for index in takes {
        summary.take(*index);
    }
    for index in returned {
        summary
            .returned
            .insert(*index, BTreeSet::from([Vec::new()]));
    }
    summary.viewed.extend(viewed);
    summary.result_may_own.counted = name == "aic_map_get_intrinsic";
    if CHANGING.contains(&name) {
        summary.change(0, Vec::new());
    }
    Some(summary)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::ast;
    use crate::ownership::{category_of_name, ValueCategory};

    /// The intrinsics that `std` declares with a parameter that is not plain.
    fn declared_with_data() -> BTreeSet<String> {
        let is_plain = |param: &ast::Param| match &param.ty.kind {
            ast::TypeKind::Unit => true,
            ast::TypeKind::Named { name, .. } => {
                let name = name.rsplit('.').next().unwrap_or(name);
                category_of_name(name) == Some(ValueCategory::Plain)
            }
            ast::TypeKind::WithEffects { .. }
            | ast::TypeKind::DynTrait { .. }
            | ast::TypeKind::Hole => false,
        };
        let std = Path::new(env!("CARGO_MANIFEST_DIR")).join("std");
        let mut declared = BTreeSet::new();
        for entry in std::fs::read_dir(std).expect("read std") {
            let path = entry.expect("entry of std").path();
            if !crate::source_files::is_source(&path) {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("read a std module");
            let (program, _) = crate::parser::parse(&source, &path.to_string_lossy());
            for item in program.expect("parse a std module").items {
                if let ast::Item::Function(func) = item {
                    if func.is_intrinsic && !func.params.iter().all(is_plain) {
                        declared.insert(func.name);
                    }
                }
            }
        }
        declared
    }

    /// Without an entry an intrinsic counts as taking all its data, which is
    /// safe but reports shares that do not exist.
    #[test]
    fn every_intrinsic_with_data_has_an_entry() {
        let declared = declared_with_data();
        assert!(declared.len() > 200, "found only {}", declared.len());
        let missing: Vec<_> = declared
            .iter()
            .filter(|name| known_summary(name).is_none())
            .collect();
        assert!(missing.is_empty(), "add to the table: {missing:#?}");
    }

    #[test]
    fn the_list_of_borrowing_intrinsics_is_sorted_and_current() {
        assert!(BORROWING.is_sorted());
        let declared = declared_with_data();
        let unknown: Vec<_> = BORROWING
            .iter()
            .filter(|name| !declared.contains(**name))
            .collect();
        assert!(unknown.is_empty(), "remove from the table: {unknown:#?}");
    }
}
