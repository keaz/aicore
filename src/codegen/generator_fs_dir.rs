//! Calls of the runtime that need no code of their own: `runtime_call` names the function and
//! what it writes. Here are the calls behind `Dir` and `ReadDir` of `std.fs`, those that force
//! data to disk, those for bytes at a position, private files and locks, the sets of async
//! operations and the Unix domain sockets of `std.net`, those for the server and the
//! certificates of `std.tls`, and those for the values of `std.secret`.

use super::*;

/// What a function of the runtime writes when it succeeds.
#[derive(Clone, Copy)]
enum Output {
    /// The id of an open file or directory, for a `FileHandle`.
    Handle,
    Number,
    /// A number that is 0 for `false`.
    Flag,
    Text,
    Names,
    /// Nothing, the result is `true`.
    Done,
    /// The function returns whether something is there, and no error code.
    Found,
}

/// A call without arguments of its own after those of the program.
const PLAIN: &str = "";

/// The function of the runtime, its last arguments, and what it writes.
fn runtime_call(intrinsic: &str) -> Option<(&'static str, &'static str, Output)> {
    Some(match intrinsic {
        "aic_fs_dir_open_intrinsic" => ("aic_rt_fs_dir_open", PLAIN, Output::Handle),
        "aic_fs_dir_scratch_intrinsic" => ("aic_rt_fs_dir_scratch", PLAIN, Output::Handle),
        "aic_fs_dir_share_intrinsic" => ("aic_rt_fs_dir_share", PLAIN, Output::Handle),
        // The numbers are those of `aic_rt_dir_ways`.
        "aic_fs_dir_subdir_intrinsic" => ("aic_rt_fs_dir_open_at", "i64 0", Output::Handle),
        "aic_fs_dir_open_read_intrinsic" => ("aic_rt_fs_dir_open_at", "i64 1", Output::Handle),
        "aic_fs_dir_open_write_intrinsic" => ("aic_rt_fs_dir_open_at", "i64 2", Output::Handle),
        "aic_fs_dir_read_text_intrinsic" => ("aic_rt_fs_dir_read_text", PLAIN, Output::Text),
        "aic_fs_dir_write_text_intrinsic" => ("aic_rt_fs_dir_write_text", "i64 0", Output::Done),
        "aic_fs_dir_append_text_intrinsic" => ("aic_rt_fs_dir_write_text", "i64 1", Output::Done),
        "aic_fs_dir_exists_intrinsic" => ("aic_rt_fs_dir_exists", PLAIN, Output::Found),
        "aic_fs_dir_list_intrinsic" => ("aic_rt_fs_dir_list", PLAIN, Output::Names),
        "aic_fs_dir_create_intrinsic" => ("aic_rt_fs_dir_create", PLAIN, Output::Done),
        "aic_fs_dir_delete_intrinsic" => ("aic_rt_fs_dir_delete", PLAIN, Output::Done),
        "aic_fs_dir_sync_intrinsic" => ("aic_rt_fs_dir_sync", PLAIN, Output::Done),
        "aic_fs_sync_dir_intrinsic" => ("aic_rt_fs_sync_dir", PLAIN, Output::Done),
        "aic_fs_file_sync_intrinsic" => ("aic_rt_fs_file_sync", PLAIN, Output::Done),
        "aic_fs_open_with_intrinsic" => ("aic_rt_fs_open_with", PLAIN, Output::Handle),
        "aic_fs_dir_open_with_intrinsic" => ("aic_rt_fs_dir_open_with", PLAIN, Output::Handle),
        "aic_fs_mkdir_private_intrinsic" => ("aic_rt_fs_mkdir_private", PLAIN, Output::Done),
        "aic_fs_dir_create_private_intrinsic" => {
            ("aic_rt_fs_dir_create_private", PLAIN, Output::Done)
        }
        "aic_fs_file_read_bytes_intrinsic" => ("aic_rt_fs_file_read_bytes", PLAIN, Output::Text),
        "aic_fs_file_read_at_intrinsic" => ("aic_rt_fs_file_read_at", PLAIN, Output::Text),
        "aic_fs_file_write_at_intrinsic" => ("aic_rt_fs_file_write_at", PLAIN, Output::Done),
        "aic_fs_file_length_intrinsic" => ("aic_rt_fs_file_length", PLAIN, Output::Number),
        "aic_fs_file_set_length_intrinsic" => ("aic_rt_fs_file_set_length", PLAIN, Output::Done),
        "aic_fs_file_lock_intrinsic" => ("aic_rt_fs_file_lock", PLAIN, Output::Flag),
        "aic_fs_file_unlock_intrinsic" => ("aic_rt_fs_file_unlock", PLAIN, Output::Done),
        "aic_net_async_first_accept_intrinsic"
        | "aic_net_async_first_int_intrinsic"
        | "aic_net_async_first_string_intrinsic" => {
            ("aic_rt_net_async_first", PLAIN, Output::Number)
        }
        "aic_net_async_set_new_intrinsic" => ("aic_rt_net_async_set_new", PLAIN, Output::Number),
        "aic_net_async_set_add_intrinsic" => ("aic_rt_net_async_set_add", PLAIN, Output::Done),
        "aic_net_async_set_next_intrinsic" => ("aic_rt_net_async_set_next", PLAIN, Output::Number),
        "aic_net_unix_listen_intrinsic" => ("aic_rt_net_unix_listen", PLAIN, Output::Number),
        "aic_net_unix_connect_intrinsic" => ("aic_rt_net_unix_connect", PLAIN, Output::Number),
        "aic_net_unix_peer_intrinsic" => ("aic_rt_net_unix_peer", PLAIN, Output::Number),
        "aic_tls_server_new_intrinsic" => ("aic_rt_tls_server_new", PLAIN, Output::Number),
        "aic_tls_server_accept_intrinsic" => ("aic_rt_tls_server_accept", PLAIN, Output::Number),
        "aic_tls_session_reused_intrinsic" => ("aic_rt_tls_session_reused", PLAIN, Output::Flag),
        "aic_tls_peer_certificate_intrinsic" => {
            ("aic_rt_tls_peer_certificate_der", PLAIN, Output::Text)
        }
        "aic_tls_peer_name_intrinsic" => ("aic_rt_tls_peer_name", PLAIN, Output::Names),
        "aic_tls_export_intrinsic" => ("aic_rt_tls_export", PLAIN, Output::Text),
        "aic_tls_recv_secret_intrinsic" => ("aic_rt_tls_recv_secret", PLAIN, Output::Number),
        "aic_net_recv_secret_intrinsic" => ("aic_rt_net_tcp_recv_secret", PLAIN, Output::Number),
        "aic_fs_read_secret_intrinsic" => ("aic_rt_fs_read_secret", PLAIN, Output::Number),
        "aic_env_take_secret_intrinsic" => ("aic_rt_env_take_secret", PLAIN, Output::Number),
        "aic_secret_new_intrinsic" => ("aic_rt_secret_new", PLAIN, Output::Number),
        "aic_secret_len_intrinsic" => ("aic_rt_secret_len", PLAIN, Output::Number),
        "aic_secret_byte_intrinsic" => ("aic_rt_secret_byte", PLAIN, Output::Number),
        "aic_secret_part_intrinsic" => ("aic_rt_secret_part", PLAIN, Output::Number),
        "aic_secret_expose_intrinsic" => ("aic_rt_secret_expose", PLAIN, Output::Text),
        "aic_secret_equals_intrinsic" => ("aic_rt_secret_equals", PLAIN, Output::Flag),
        "aic_secret_hmac_sha256_intrinsic" => ("aic_rt_secret_hmac_sha256", PLAIN, Output::Text),
        "aic_secret_pbkdf2_sha256_intrinsic" => {
            ("aic_rt_secret_pbkdf2_sha256", PLAIN, Output::Text)
        }
        _ => return None,
    })
}

impl Generator<'_> {
    pub(super) fn gen_table_builtin_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Option<Value>> {
        let (runtime_fn, last, output) = runtime_call(name)?;
        Some(self.gen_table_call(name, runtime_fn, last, output, args, span, fctx))
    }

    #[allow(clippy::too_many_arguments)]
    fn gen_table_call(
        &mut self,
        name: &str,
        runtime_fn: &str,
        last: &str,
        output: Output,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let mut values = Vec::new();
        for arg in args {
            values.push((self.gen_expr(arg, fctx)?, arg.span));
        }
        let mut operands = Vec::new();
        for (value, span) in &values {
            if value.ty == LType::String {
                let (ptr, len, cap) = self.string_parts(value, *span, fctx)?;
                operands.extend([
                    format!("i8* {ptr}"),
                    format!("i64 {len}"),
                    format!("i64 {cap}"),
                ]);
            } else if runtime_fn == "aic_rt_net_async_first" && operands.is_empty() {
                // Borrow the operation vector. Only these counted handles are a single Int
                // with no drop flag, and have the lifetime the wait index relies on.
                let (elem, repr) = self.vec_element_info(&value.ty, name, *span)?;
                if !matches!(
                    base_type_name(&repr).rsplit('.').next(),
                    Some("AsyncAcceptOp" | "AsyncIntOp" | "AsyncStringOp")
                ) || generator_shared_objects::counted_handle(&elem).is_none()
                {
                    self.diagnostics.push(Diagnostic::error(
                        "E5011",
                        format!("{name} expects a vector of async operations"),
                        self.file,
                        *span,
                    ));
                    return None;
                }
                let (ptr, len, cap) = self.vec_ptr_len_cap_i8(value, *span, fctx)?;
                operands.extend([
                    format!("i8* {ptr}"),
                    format!("i64 {len}"),
                    format!("i64 {cap}"),
                ]);
            } else if value.ty == LType::Int {
                let number = value.repr.as_deref().unwrap_or("0");
                operands.push(format!("i64 {number}"));
            } else if value.ty == LType::Bool {
                let flag = self.bool_arg_to_i64(value, name, *span, fctx)?;
                operands.push(format!("i64 {flag}"));
            } else {
                let id =
                    self.extract_named_handle_from_value(value, "FileHandle", name, *span, fctx)?;
                operands.push(format!("i64 {id}"));
            }
        }
        if !last.is_empty() {
            operands.push(last.to_string());
        }
        let slots: Vec<(&str, String)> = match output {
            Output::Handle | Output::Number | Output::Flag => vec![("i64", self.new_temp())],
            Output::Text | Output::Names => {
                vec![("i8*", self.new_temp()), ("i64", self.new_temp())]
            }
            Output::Done | Output::Found => Vec::new(),
        };
        for (ty, slot) in &slots {
            fctx.lines.push(format!("  {slot} = alloca {ty}"));
            operands.push(format!("{ty}* {slot}"));
        }
        let types = operands
            .iter()
            .filter_map(|operand| operand.split_once(' '))
            .map(|(ty, _)| ty);
        let types = types.collect::<Vec<_>>().join(", ");
        self.declare_runtime(&format!("declare i64 @{runtime_fn}({types})"));
        let status = self.new_temp();
        let operands = operands.join(", ");
        fctx.lines
            .push(format!("  {status} = call i64 @{runtime_fn}({operands})"));
        let mut written = Vec::new();
        for (ty, slot) in &slots {
            let value = self.new_temp();
            fctx.lines
                .push(format!("  {value} = load {ty}, {ty}* {slot}"));
            written.push(value);
        }

        let Some(result_ty) = self.fn_sig(name).map(|sig| sig.ret.clone()) else {
            self.diagnostics.push(Diagnostic::error(
                "E5012",
                format!("unknown function '{name}' in codegen"),
                self.file,
                span,
            ));
            return None;
        };
        let payload = match output {
            Output::Found => {
                let found = self.new_temp();
                fctx.lines
                    .push(format!("  {found} = icmp ne i64 {status}, 0"));
                return Some(Value {
                    ty: LType::Bool,
                    repr: Some(found),
                });
            }
            Output::Done => Value {
                ty: LType::Bool,
                repr: Some("1".to_string()),
            },
            Output::Number => Value {
                ty: LType::Int,
                repr: Some(written[0].clone()),
            },
            Output::Flag => {
                let flag = self.new_temp();
                let number = &written[0];
                fctx.lines
                    .push(format!("  {flag} = icmp ne i64 {number}, 0"));
                Value {
                    ty: LType::Bool,
                    repr: Some(flag),
                }
            }
            Output::Text => self.build_string_value(&written[0], &written[1], &written[1], fctx),
            Output::Names => {
                self.build_vec_string_payload_from_ptr(&written[0], &written[1], span, fctx)?
            }
            Output::Handle => {
                let (_, ok_ty, _, _, _) = self.result_layout_parts(&result_ty, span)?;
                let LType::Struct(layout) = ok_ty else {
                    self.diagnostics.push(Diagnostic::error(
                        "E5011",
                        format!("{name} expects Result[FileHandle, FsError] return type"),
                        self.file,
                        span,
                    ));
                    return None;
                };
                let id = Value {
                    ty: LType::Int,
                    repr: Some(written[0].clone()),
                };
                self.build_struct_value(&layout, &[id], span, fctx)?
            }
        };
        if !generator_traits::is_named(&result_ty, "Result") {
            return Some(payload);
        }
        if name.starts_with("aic_secret_") {
            self.wrap_crypto_result(&result_ty, payload, &status, span, fctx)
        } else if name.starts_with("aic_env_") {
            self.wrap_env_result(&result_ty, payload, &status, span, fctx)
        } else if name.starts_with("aic_tls_") {
            self.wrap_tls_result(&result_ty, payload, &status, span, fctx)
        } else if name.starts_with("aic_net_") {
            self.wrap_net_result(&result_ty, payload, &status, span, fctx)
        } else {
            self.wrap_fs_result(&result_ty, payload, &status, span, fctx)
        }
    }
}
