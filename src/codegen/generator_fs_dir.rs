//! The calls behind `Dir` and `ReadDir` of `std.fs`, and those that force data to disk. The
//! runtime is at the end of `runtime/part03.c` and in `runtime/part02.c`.

use super::*;

/// What a function of the runtime writes when it succeeds.
#[derive(Clone, Copy)]
enum Output {
    /// The id of an open file or directory, for a `FileHandle`.
    Handle,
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
        _ => return None,
    })
}

impl Generator<'_> {
    pub(super) fn gen_fs_dir_builtin_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Option<Value>> {
        let (runtime_fn, last, output) = runtime_call(name)?;
        Some(self.gen_fs_dir_call(name, runtime_fn, last, output, args, span, fctx))
    }

    #[allow(clippy::too_many_arguments)]
    fn gen_fs_dir_call(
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
            Output::Handle => vec![("i64", self.new_temp())],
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
        self.wrap_fs_result(&result_ty, payload, &status, span, fctx)
    }
}
