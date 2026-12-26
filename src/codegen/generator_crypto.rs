use super::*;

impl<'a> Generator<'a> {
    pub(super) fn gen_crypto_builtin_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Option<Value>> {
        let canonical = match name {
            "md5" | "aic_crypto_md5_intrinsic" => "md5",
            "md5_bytes" => "md5_bytes",
            "sha256" | "aic_crypto_sha256_intrinsic" => "sha256",
            "sha256_raw" | "aic_crypto_sha256_raw_intrinsic" => "sha256_raw",
            "hmac_sha256" | "aic_crypto_hmac_sha256_intrinsic" => "hmac_sha256",
            "hmac_sha256_raw" | "aic_crypto_hmac_sha256_raw_intrinsic" => "hmac_sha256_raw",
            "pbkdf2_sha256" | "aic_crypto_pbkdf2_sha256_intrinsic" => "pbkdf2_sha256",
            "hex_encode" | "aic_crypto_hex_encode_intrinsic" => "hex_encode",
            "hex_decode" | "aic_crypto_hex_decode_intrinsic" => "hex_decode",
            "base64_encode" | "aic_crypto_base64_encode_intrinsic" => "base64_encode",
            "base64_decode" | "aic_crypto_base64_decode_intrinsic" => "base64_decode",
            "random_bytes" | "aic_crypto_random_bytes_intrinsic" => "random_bytes",
            "secure_eq" | "aic_crypto_secure_eq_intrinsic" => "secure_eq",
            _ => return None,
        };

        match canonical {
            "md5" if self.sig_matches_shape(name, &["String"], "String") => Some(
                self.gen_crypto_unary_data_call(name, args, "aic_rt_crypto_md5", "md5", span, fctx),
            ),
            "md5_bytes" if self.sig_matches_shape(name, &["Bytes"], "String") => {
                Some(self.gen_crypto_unary_data_call(
                    name,
                    args,
                    "aic_rt_crypto_md5",
                    "md5_bytes",
                    span,
                    fctx,
                ))
            }
            "sha256" if self.sig_matches_shape(name, &["String"], "String") => {
                Some(self.gen_crypto_unary_data_call(
                    name,
                    args,
                    "aic_rt_crypto_sha256",
                    "sha256",
                    span,
                    fctx,
                ))
            }
            "sha256_raw"
                if self.sig_matches_shape(name, &["String"], "Bytes")
                    || self.sig_matches_shape(name, &["String"], "String") =>
            {
                Some(self.gen_crypto_unary_data_call(
                    name,
                    args,
                    "aic_rt_crypto_sha256_raw",
                    "sha256_raw",
                    span,
                    fctx,
                ))
            }
            "hmac_sha256" if self.sig_matches_shape(name, &["String", "String"], "String") => {
                Some(self.gen_crypto_binary_data_call(
                    name,
                    args,
                    "aic_rt_crypto_hmac_sha256",
                    "hmac_sha256",
                    span,
                    fctx,
                ))
            }
            "hmac_sha256_raw"
                if self.sig_matches_shape(name, &["Bytes", "Bytes"], "Bytes")
                    || self.sig_matches_shape(name, &["String", "String"], "String") =>
            {
                Some(self.gen_crypto_binary_data_call(
                    name,
                    args,
                    "aic_rt_crypto_hmac_sha256_raw",
                    "hmac_sha256_raw",
                    span,
                    fctx,
                ))
            }
            "pbkdf2_sha256"
                if self.sig_matches_shape(
                    name,
                    &["String", "Bytes", "Int", "Int"],
                    "Result[Bytes, CryptoError]",
                ) || self.sig_matches_shape(
                    name,
                    &["String", "String", "Int", "Int"],
                    "Result[String, CryptoError]",
                ) =>
            {
                Some(self.gen_crypto_pbkdf2_call(name, args, span, fctx))
            }
            "hex_encode"
                if self.sig_matches_shape(name, &["Bytes"], "String")
                    || self.sig_matches_shape(name, &["String"], "String") =>
            {
                Some(self.gen_crypto_unary_data_call(
                    name,
                    args,
                    "aic_rt_crypto_hex_encode",
                    "hex_encode",
                    span,
                    fctx,
                ))
            }
            "hex_decode"
                if self.sig_matches_shape(name, &["String"], "Result[Bytes, CryptoError]")
                    || self.sig_matches_shape(name, &["String"], "Result[String, CryptoError]") =>
            {
                Some(self.gen_crypto_decode_call(
                    name,
                    args,
                    "aic_rt_crypto_hex_decode",
                    "hex_decode",
                    span,
                    fctx,
                ))
            }
            "base64_encode"
                if self.sig_matches_shape(name, &["Bytes"], "String")
                    || self.sig_matches_shape(name, &["String"], "String") =>
            {
                Some(self.gen_crypto_unary_data_call(
                    name,
                    args,
                    "aic_rt_crypto_base64_encode",
                    "base64_encode",
                    span,
                    fctx,
                ))
            }
            "base64_decode"
                if self.sig_matches_shape(name, &["String"], "Result[Bytes, CryptoError]")
                    || self.sig_matches_shape(name, &["String"], "Result[String, CryptoError]") =>
            {
                Some(self.gen_crypto_decode_call(
                    name,
                    args,
                    "aic_rt_crypto_base64_decode",
                    "base64_decode",
                    span,
                    fctx,
                ))
            }
            "random_bytes"
                if self.sig_matches_shape(name, &["Int"], "Bytes")
                    || self.sig_matches_shape(name, &["Int"], "String") =>
            {
                Some(self.gen_crypto_random_bytes_call(name, args, span, fctx))
            }
            "secure_eq"
                if self.sig_matches_shape(name, &["Bytes", "Bytes"], "Bool")
                    || self.sig_matches_shape(name, &["String", "String"], "Bool") =>
            {
                Some(self.gen_crypto_secure_eq_call(name, args, span, fctx))
            }
            _ => None,
        }
    }

    pub(super) fn crypto_data_parts(
        &mut self,
        value: &Value,
        context: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<(String, String, String)> {
        if value.ty == LType::String {
            self.string_parts(value, span, fctx)
        } else {
            self.bytes_parts(value, context, span, fctx)
        }
    }

    pub(super) fn crypto_data_output_from_slots(
        &mut self,
        output_ty: &LType,
        out_ptr_slot: &str,
        out_len_slot: &str,
        context: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let raw = self.load_string_from_out_slots(out_ptr_slot, out_len_slot, fctx)?;
        if *output_ty == LType::String {
            Some(raw)
        } else {
            self.build_bytes_value_from_data(output_ty, raw, context, span, fctx)
        }
    }

    pub(super) fn gen_crypto_unary_data_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        runtime_fn: &str,
        context: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                format!("{context} expects one argument"),
                self.file,
                span,
            ));
            return None;
        }
        let data = self.gen_expr(&args[0], fctx)?;
        let (ptr, len, cap) = self.crypto_data_parts(&data, context, args[0].span, fctx)?;
        let out_ptr_slot = self.new_temp();
        let out_len_slot = self.new_temp();
        fctx.lines.push(format!("  {} = alloca i8*", out_ptr_slot));
        fctx.lines.push(format!("  {} = alloca i64", out_len_slot));
        fctx.lines.push(format!(
            "  call void @{}(i8* {}, i64 {}, i64 {}, i8** {}, i64* {})",
            runtime_fn, ptr, len, cap, out_ptr_slot, out_len_slot
        ));
        let Some(result_ty) = self.fn_sig(name).map(|sig| sig.ret.clone()) else {
            self.diagnostics.push(Diagnostic::error(
                "E5012",
                format!("unknown function '{name}' in codegen"),
                self.file,
                span,
            ));
            return None;
        };
        self.crypto_data_output_from_slots(
            &result_ty,
            &out_ptr_slot,
            &out_len_slot,
            context,
            span,
            fctx,
        )
    }

    pub(super) fn gen_crypto_binary_data_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        runtime_fn: &str,
        context: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 2 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                format!("{context} expects two arguments"),
                self.file,
                span,
            ));
            return None;
        }
        let left = self.gen_expr(&args[0], fctx)?;
        let right = self.gen_expr(&args[1], fctx)?;
        let (lptr, llen, lcap) = self.crypto_data_parts(&left, context, args[0].span, fctx)?;
        let (rptr, rlen, rcap) = self.crypto_data_parts(&right, context, args[1].span, fctx)?;
        let out_ptr_slot = self.new_temp();
        let out_len_slot = self.new_temp();
        fctx.lines.push(format!("  {} = alloca i8*", out_ptr_slot));
        fctx.lines.push(format!("  {} = alloca i64", out_len_slot));
        fctx.lines.push(format!(
            "  call void @{}(i8* {}, i64 {}, i64 {}, i8* {}, i64 {}, i64 {}, i8** {}, i64* {})",
            runtime_fn, lptr, llen, lcap, rptr, rlen, rcap, out_ptr_slot, out_len_slot
        ));
        let Some(result_ty) = self.fn_sig(name).map(|sig| sig.ret.clone()) else {
            self.diagnostics.push(Diagnostic::error(
                "E5012",
                format!("unknown function '{name}' in codegen"),
                self.file,
                span,
            ));
            return None;
        };
        self.crypto_data_output_from_slots(
            &result_ty,
            &out_ptr_slot,
            &out_len_slot,
            context,
            span,
            fctx,
        )
    }

    pub(super) fn gen_crypto_pbkdf2_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 4 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "pbkdf2_sha256 expects four arguments",
                self.file,
                span,
            ));
            return None;
        }
        let password = self.gen_expr(&args[0], fctx)?;
        if password.ty != LType::String {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                "pbkdf2_sha256 expects first argument as String",
                self.file,
                args[0].span,
            ));
            return None;
        }
        let salt = self.gen_expr(&args[1], fctx)?;
        let iterations = self.gen_expr(&args[2], fctx)?;
        let key_length = self.gen_expr(&args[3], fctx)?;
        if iterations.ty != LType::Int || key_length.ty != LType::Int {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                "pbkdf2_sha256 expects (String, Bytes/String, Int, Int)",
                self.file,
                span,
            ));
            return None;
        }
        let (pwd_ptr, pwd_len, pwd_cap) = self.string_parts(&password, args[0].span, fctx)?;
        let (salt_ptr, salt_len, salt_cap) =
            self.crypto_data_parts(&salt, "pbkdf2_sha256", args[1].span, fctx)?;
        let out_ptr_slot = self.new_temp();
        let out_len_slot = self.new_temp();
        fctx.lines.push(format!("  {} = alloca i8*", out_ptr_slot));
        fctx.lines.push(format!("  {} = alloca i64", out_len_slot));
        let err = self.new_temp();
        fctx.lines.push(format!(
            "  {} = call i64 @aic_rt_crypto_pbkdf2_sha256(i8* {}, i64 {}, i64 {}, i8* {}, i64 {}, i64 {}, i64 {}, i64 {}, i8** {}, i64* {})",
            err,
            pwd_ptr,
            pwd_len,
            pwd_cap,
            salt_ptr,
            salt_len,
            salt_cap,
            iterations.repr.clone().unwrap_or_else(|| "0".to_string()),
            key_length.repr.clone().unwrap_or_else(|| "0".to_string()),
            out_ptr_slot,
            out_len_slot
        ));

        let raw = self.load_string_from_out_slots(&out_ptr_slot, &out_len_slot, fctx)?;
        let Some(result_ty) = self.fn_sig(name).map(|sig| sig.ret.clone()) else {
            self.diagnostics.push(Diagnostic::error(
                "E5012",
                format!("unknown function '{name}' in codegen"),
                self.file,
                span,
            ));
            return None;
        };
        let (_, ok_ty, _, _, _) = self.result_layout_parts(&result_ty, span)?;
        let ok_payload = if ok_ty == LType::String {
            raw
        } else {
            self.build_bytes_value_from_data(&ok_ty, raw, "pbkdf2_sha256", span, fctx)?
        };
        self.wrap_crypto_result(&result_ty, ok_payload, &err, span, fctx)
    }

    pub(super) fn gen_crypto_decode_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        runtime_fn: &str,
        context: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                format!("{context} expects one argument"),
                self.file,
                span,
            ));
            return None;
        }
        let encoded = self.gen_expr(&args[0], fctx)?;
        if encoded.ty != LType::String {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!("{context} expects String"),
                self.file,
                args[0].span,
            ));
            return None;
        }
        let (ptr, len, cap) = self.string_parts(&encoded, args[0].span, fctx)?;
        let out_ptr_slot = self.new_temp();
        let out_len_slot = self.new_temp();
        fctx.lines.push(format!("  {} = alloca i8*", out_ptr_slot));
        fctx.lines.push(format!("  {} = alloca i64", out_len_slot));
        let err = self.new_temp();
        fctx.lines.push(format!(
            "  {} = call i64 @{}(i8* {}, i64 {}, i64 {}, i8** {}, i64* {})",
            err, runtime_fn, ptr, len, cap, out_ptr_slot, out_len_slot
        ));
        let raw = self.load_string_from_out_slots(&out_ptr_slot, &out_len_slot, fctx)?;
        let Some(result_ty) = self.fn_sig(name).map(|sig| sig.ret.clone()) else {
            self.diagnostics.push(Diagnostic::error(
                "E5012",
                format!("unknown function '{name}' in codegen"),
                self.file,
                span,
            ));
            return None;
        };
        let (_, ok_ty, _, _, _) = self.result_layout_parts(&result_ty, span)?;
        let ok_payload = if ok_ty == LType::String {
            raw
        } else {
            self.build_bytes_value_from_data(&ok_ty, raw, context, span, fctx)?
        };
        self.wrap_crypto_result(&result_ty, ok_payload, &err, span, fctx)
    }

    pub(super) fn gen_crypto_random_bytes_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "random_bytes expects one argument",
                self.file,
                span,
            ));
            return None;
        }
        let count = self.gen_expr(&args[0], fctx)?;
        if count.ty != LType::Int {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                "random_bytes expects Int",
                self.file,
                args[0].span,
            ));
            return None;
        }
        let out_ptr_slot = self.new_temp();
        let out_len_slot = self.new_temp();
        fctx.lines.push(format!("  {} = alloca i8*", out_ptr_slot));
        fctx.lines.push(format!("  {} = alloca i64", out_len_slot));
        fctx.lines.push(format!(
            "  call void @aic_rt_crypto_random_bytes(i64 {}, i8** {}, i64* {})",
            count.repr.clone().unwrap_or_else(|| "0".to_string()),
            out_ptr_slot,
            out_len_slot
        ));
        let Some(result_ty) = self.fn_sig(name).map(|sig| sig.ret.clone()) else {
            self.diagnostics.push(Diagnostic::error(
                "E5012",
                format!("unknown function '{name}' in codegen"),
                self.file,
                span,
            ));
            return None;
        };
        self.crypto_data_output_from_slots(
            &result_ty,
            &out_ptr_slot,
            &out_len_slot,
            "random_bytes",
            span,
            fctx,
        )
    }

    pub(super) fn gen_crypto_secure_eq_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 2 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "secure_eq expects two arguments",
                self.file,
                span,
            ));
            return None;
        }
        let left = self.gen_expr(&args[0], fctx)?;
        let right = self.gen_expr(&args[1], fctx)?;
        let (lptr, llen, lcap) = self.crypto_data_parts(&left, "secure_eq", args[0].span, fctx)?;
        let (rptr, rlen, rcap) = self.crypto_data_parts(&right, "secure_eq", args[1].span, fctx)?;
        let raw = self.new_temp();
        fctx.lines.push(format!(
            "  {} = call i64 @aic_rt_crypto_secure_eq(i8* {}, i64 {}, i64 {}, i8* {}, i64 {}, i64 {})",
            raw, lptr, llen, lcap, rptr, rlen, rcap
        ));
        let bool_reg = self.new_temp();
        fctx.lines
            .push(format!("  {} = icmp ne i64 {}, 0", bool_reg, raw));
        let Some(result_ty) = self.fn_sig(name).map(|sig| sig.ret.clone()) else {
            self.diagnostics.push(Diagnostic::error(
                "E5012",
                format!("unknown function '{name}' in codegen"),
                self.file,
                span,
            ));
            return None;
        };
        if result_ty != LType::Bool {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                "secure_eq expects Bool return type",
                self.file,
                span,
            ));
            return None;
        }
        Some(Value {
            ty: LType::Bool,
            repr: Some(bool_reg),
        })
    }

    pub(super) fn wrap_crypto_result(
        &mut self,
        result_ty: &LType,
        ok_payload: Value,
        err_code: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let (_, ok_ty, err_ty, ok_index, err_index) = self.result_layout_parts(result_ty, span)?;
        if ok_payload.ty != ok_ty {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "crypto builtin ok payload expects '{}', found '{}'",
                    render_type(&ok_ty),
                    render_type(&ok_payload.ty)
                ),
                self.file,
                span,
            ));
            return None;
        }

        let err_payload = self.build_crypto_error_from_code(&err_ty, err_code, span, fctx)?;
        self.select_result(
            result_ty,
            (ok_index, ok_payload),
            (err_index, err_payload),
            err_code,
            "crypto",
            span,
            fctx,
        )
    }

    pub(super) fn build_named_struct_value(
        &mut self,
        ty: &LType,
        expected_name: &str,
        fields: &[(&str, Value)],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let LType::Struct(layout) = ty else {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "expected {expected_name} struct, found '{}'",
                    render_type(ty)
                ),
                self.file,
                span,
            ));
            return None;
        };
        if base_type_name(&layout.repr) != expected_name {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!("expected {expected_name} struct, found '{}'", layout.repr),
                self.file,
                span,
            ));
            return None;
        }
        let mut ordered = Vec::new();
        for field in &layout.fields {
            let Some((_, value)) = fields.iter().find(|(name, _)| *name == field.name) else {
                self.diagnostics.push(Diagnostic::error(
                    "E5011",
                    format!("{} is missing field '{}'", layout.repr, field.name),
                    self.file,
                    span,
                ));
                return None;
            };
            ordered.push(value.clone());
        }
        self.build_struct_value(layout, &ordered, span, fctx)
    }
}
