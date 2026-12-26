//! The calls behind `run_program` and its family in `std.proc`: programs with a
//! list of arguments. Their code in C is in `runtime/part03.c`.

use super::*;

impl Generator<'_> {
    /// `stages: Vec[Vec[String]], options: RunOptions`
    pub(super) fn gen_proc_run_programs_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let stages = self.gen_expr(&args[0], fctx)?;
        let options = self.gen_expr(&args[1], fctx)?;
        let (stages, stages_len, stages_cap) =
            self.vec_ptr_len_cap_i8(&stages, args[0].span, fctx)?;
        let options = self.proc_run_options_args(&options, args[1].span, fctx)?;
        let stages = format!("i8* {stages}, i64 {stages_len}, i64 {stages_cap}");
        self.call_for_proc_output(
            name,
            "aic_rt_proc_run_programs",
            &format!("{stages}, {options}"),
            span,
            fctx,
        )
    }

    /// `words: Vec[String], options: RunOptions, reads_input: Bool`
    pub(super) fn gen_proc_spawn_program_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let words = self.gen_expr(&args[0], fctx)?;
        let options = self.gen_expr(&args[1], fctx)?;
        let reads_input = self.gen_expr(&args[2], fctx)?;
        let (words, words_len, words_cap) = self.vec_ptr_len_cap_i8(&words, args[0].span, fctx)?;
        let options = self.proc_run_options_args(&options, args[1].span, fctx)?;
        let reads_input = reads_input.repr.unwrap_or_else(|| "0".to_string());
        let reads_input_int = self.new_temp();
        fctx.lines.push(format!(
            "  {reads_input_int} = zext i1 {reads_input} to i64"
        ));
        let handle_slot = self.new_temp();
        fctx.lines.push(format!("  {handle_slot} = alloca i64"));
        let err = self.new_temp();
        fctx.lines.push(format!(
            "  {err} = call i64 @aic_rt_proc_spawn_program(i8* {words}, i64 {words_len}, i64 {words_cap}, {options}, i64 {reads_input_int}, i64* {handle_slot})"
        ));
        let handle = self.new_temp();
        fctx.lines
            .push(format!("  {handle} = load i64, i64* {handle_slot}"));
        let handle = Value {
            ty: LType::Int,
            repr: Some(handle),
        };
        let result_ty = self.fn_sig(name)?.ret.clone();
        self.wrap_proc_result(&result_ty, handle, &err, span, fctx)
    }

    /// The arguments of the runtime for a `RunOptions`: input, folder, variables, time limit.
    pub(super) fn proc_run_options_args(
        &mut self,
        options: &Value,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<String> {
        let (stdin, cwd, env, timeout) = self.proc_run_options_parts(options, span, fctx)?;
        let (stdin, stdin_len, stdin_cap) = self.string_parts(&stdin, span, fctx)?;
        let (cwd, cwd_len, cwd_cap) = self.string_parts(&cwd, span, fctx)?;
        let (env, env_len, env_cap) = self.vec_ptr_len_cap_i8(&env, span, fctx)?;
        let timeout = timeout.repr.unwrap_or_else(|| "0".to_string());
        Some(format!(
            "i8* {stdin}, i64 {stdin_len}, i64 {stdin_cap}, i8* {cwd}, i64 {cwd_len}, i64 {cwd_cap}, i8* {env}, i64 {env_len}, i64 {env_cap}, i64 {timeout}"
        ))
    }

    /// Calls a function of the runtime that writes a status and two texts after `args`.
    pub(super) fn call_for_proc_output(
        &mut self,
        name: &str,
        symbol: &str,
        args: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let mut slot = |ty: &str| {
            let slot = self.new_temp();
            fctx.lines.push(format!("  {slot} = alloca {ty}"));
            slot
        };
        let status = slot("i64");
        let (stdout, stdout_len) = (slot("i8*"), slot("i64"));
        let (stderr, stderr_len) = (slot("i8*"), slot("i64"));
        let err = self.new_temp();
        fctx.lines.push(format!(
            "  {err} = call i64 @{symbol}({args}, i64* {status}, i8** {stdout}, i64* {stdout_len}, i8** {stderr}, i64* {stderr_len})"
        ));
        self.build_proc_output_result(
            name, &err, status, stdout, stdout_len, stderr, stderr_len, span, fctx,
        )
    }
}
