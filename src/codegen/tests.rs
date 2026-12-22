use std::fs;

use sha2::{Digest, Sha256};
use tempfile::tempdir;

use crate::{
    contracts::lower_runtime_asserts,
    driver::{has_errors, run_frontend},
    ir_builder::build,
    parser::parse,
};

use super::{
    add_library_panic_fallback, emit_llvm, emit_llvm_with_options, ensure_supported_toolchain,
    ensure_supported_toolchain_with_pin, normalize_macos_uuid, parse_llvm_major,
    rewrite_wasm_entry_wrapper, runtime_c_source, runtime_compile_flags, target_is_linux,
    target_is_wasm, CodegenOptions, CompileOptions, OptimizationLevel,
    RuntimeInstrumentationOptions, ToolchainInfo,
};

fn find_define_block<'a>(llvm: &'a str, symbol: &str) -> &'a str {
    llvm.split("\ndefine ")
        .find(|block| {
            block
                .lines()
                .next()
                .map(|line| line.contains(symbol))
                .unwrap_or(false)
        })
        .unwrap_or_else(|| panic!("missing define block for '{symbol}'\nllvm={llvm}"))
}

#[test]
fn emits_basic_llvm() {
    let src = "import std.io; fn main() -> Int effects { io } { print_int(1); 0 }";
    let (program, d) = parse(src, "test.aic");
    assert!(d.is_empty());
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "test.aic").expect("llvm");
    assert!(output.llvm_ir.contains("define i64 @aic_main()"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_stack_ensure_min(i64)"));
    assert!(output
        .llvm_ir
        .contains("call void @aic_rt_stack_ensure_min(i64 67108864)"));
}

#[test]
fn impl_methods_lower_as_function_values() {
    let src = r#"
struct C { n: Int }
impl C { fn get(self) -> Int { self.n } }
fn apply(f: Fn(C) -> Int, c: C) -> Int { f(c) }
fn main() -> Int { apply(C::get, C { n: 5 }) }
"#;
    let (program, d) = parse(src, "test.aic");
    assert!(d.is_empty(), "{d:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "test.aic").expect("llvm");
    let adapter = find_define_block(&output.llvm_ir, "@__aic_fn_adapter_aic_C__get_");
    assert!(
        adapter.contains("(i8* %env, { i64 } %arg0)"),
        "adapter takes the receiver by value:\n{adapter}"
    );
    assert!(
        adapter.contains("call i64 @aic_C__get({ i64 } %arg0)"),
        "adapter forwards to the method:\n{adapter}"
    );
}

#[test]
fn mutable_receiver_methods_are_not_lowered_as_function_values() {
    // The checker rejects this (E1303); codegen must not build an adapter
    // that passes the receiver by value to a method expecting a pointer.
    let src = r#"
struct C { n: Int }
impl C { fn bump(&mut self) -> Int { self.n = self.n + 1; self.n } }
fn apply(f: Fn(C) -> Int, c: C) -> Int { f(c) }
fn main() -> Int { apply(C::bump, C { n: 5 }) }
"#;
    let (program, d) = parse(src, "test.aic");
    assert!(d.is_empty(), "{d:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let Err(diagnostics) = emit_llvm(&lowered, "test.aic") else {
        panic!("expected E5034 for a `&mut self` method value");
    };
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code == "E5034" && d.message.contains("C::bump")),
        "{diagnostics:#?}"
    );
}

#[test]
fn fixed_width_integer_functions_keep_exact_llvm_types() {
    let src = r#"
fn add_i8(a: Int8, b: Int8) -> Int8 { a + b }
fn add_u16(a: UInt16, b: UInt16) -> UInt16 { a + b }
fn div_u32(a: UInt32, b: UInt32) -> UInt32 { a / b }
fn div_i16(a: Int16, b: Int16) -> Int16 { a / b }
fn cmp_u32(a: UInt32, b: UInt32) -> Bool { a < b }
fn shr_u16(a: UInt16, b: UInt16) -> UInt16 { a >> b }

fn main() -> Int {
    let _a: Int8 = add_i8(1, 2);
    let _b: UInt16 = add_u16(3, 4);
    let c: UInt32 = div_u32(8, 2);
    let _d: Int16 = div_i16(8, 2);
    let _e: UInt16 = shr_u16(8, 1);
    if cmp_u32(c, 1) { 1 } else { 0 }
}
"#;
    let (program, diags) = parse(src, "fixed_width_ops.aic");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "fixed_width_ops.aic").expect("llvm");
    assert!(output.llvm_ir.contains("define i8 @aic_add_i8(i8"));
    assert!(output.llvm_ir.contains("define i16 @aic_add_u16(i16"));
    assert!(output.llvm_ir.contains("define i32 @aic_div_u32(i32"));
    assert!(output.llvm_ir.contains("define i16 @aic_div_i16(i16"));
    assert!(output.llvm_ir.contains("udiv i32"));
    assert!(output.llvm_ir.contains("sdiv i16"));
    assert!(output.llvm_ir.contains("icmp ult i32"));
    assert!(output.llvm_ir.contains("lshr i16"));
}

#[test]
fn extern_fixed_width_signatures_emit_exact_llvm_decls() {
    let src = r#"
extern "C" fn c_add_u16(a: UInt16, b: UInt16) -> UInt16 effects { };
extern "C" fn c_neg_i8(a: Int8) -> Int8 effects { };

fn main() -> Int { 0 }
"#;
    let (program, diags) = parse(src, "extern_fixed_width.aic");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "extern_fixed_width.aic").expect("llvm");
    assert!(output.llvm_ir.contains("declare i16 @c_add_u16(i16, i16)"));
    assert!(output.llvm_ir.contains("declare i8 @c_neg_i8(i8)"));
}

#[test]
fn entry_wrapper_casts_fixed_width_main_returns_to_i32() {
    let src = r#"
fn main() -> UInt8 { 7 }
"#;
    let (program, diags) = parse(src, "main_u8_return.aic");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "main_u8_return.aic").expect("llvm");
    assert!(output.llvm_ir.contains("define i8 @aic_main()"));
    assert!(output.llvm_ir.contains("zext i8"));
    assert!(output.llvm_ir.contains("ret i32"));
}

#[test]
fn struct_literal_fields_provide_builtin_type_hints_without_outer_expected_layout() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("struct_holder.aic");
    fs::write(
        &file,
        r#"
import std.vec;

struct Holder {
    ints: Vec[Int],
    texts: Vec[String],
}

fn build_holder() -> Holder {
    Holder {
        ints: vec.new_vec(),
        texts: vec.new_vec(),
    }
}

fn main() -> Int {
    let holder = build_holder();
    holder.ints.len
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );

    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");
    assert!(output.llvm_ir.contains("define i64 @aic_main()"));
}

#[test]
fn tail_return_fibonacci_emits_musttail() {
    let src = r#"
fn fib_tail(n: Int, a: Int, b: Int) -> Int {
if n == 0 {
    return a;
} else {
    return fib_tail(n - 1, b % 1000000007, (a + b) % 1000000007);
};
0
}

fn main() -> Int {
fib_tail(10, 0, 1)
}
"#;
    let (program, diags) = parse(src, "tail_self.aic");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "tail_self.aic").expect("llvm");
    assert!(
        output
            .llvm_ir
            .contains("musttail call i64 @aic_fib_tail(i64"),
        "llvm missing musttail for fibonacci self recursion:\n{}",
        output.llvm_ir
    );
}

#[test]
fn tail_expr_fibonacci_emits_musttail() {
    let src = r#"
fn fib_tail(n: Int, a: Int, b: Int) -> Int {
if n == 0 {
    a
} else {
    fib_tail(n - 1, b % 1000000007, (a + b) % 1000000007)
}
}

fn main() -> Int {
fib_tail(10, 0, 1)
}
"#;
    let (program, diags) = parse(src, "tail_expr_fib.aic");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "tail_expr_fib.aic").expect("llvm");
    assert!(
        output
            .llvm_ir
            .contains("musttail call i64 @aic_fib_tail(i64"),
        "llvm missing musttail for tail-expression fibonacci:\n{}",
        output.llvm_ir
    );
}

#[test]
fn tail_return_mutual_recursion_emits_musttail() {
    let src = r#"
fn is_even(n: Int) -> Bool {
if n == 0 {
    return true;
} else {
    return is_odd(n - 1);
};
false
}

fn is_odd(n: Int) -> Bool {
if n == 0 {
    return false;
} else {
    return is_even(n - 1);
};
false
}

fn main() -> Int {
if is_even(10) { 1 } else { 0 }
}
"#;
    let (program, diags) = parse(src, "tail_mutual.aic");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "tail_mutual.aic").expect("llvm");
    assert!(
        output.llvm_ir.contains("musttail call i1 @aic_is_odd(i64"),
        "llvm missing musttail for even->odd:\n{}",
        output.llvm_ir
    );
    assert!(
        output.llvm_ir.contains("musttail call i1 @aic_is_even(i64"),
        "llvm missing musttail for odd->even:\n{}",
        output.llvm_ir
    );
}

#[test]
fn non_tail_recursion_does_not_emit_musttail() {
    let src = r#"
fn countdown(n: Int) -> Int {
if n == 0 {
    0
} else {
    1 + countdown(n - 1)
}
}

fn main() -> Int {
countdown(10)
}
"#;
    let (program, diags) = parse(src, "tail_non_tail.aic");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "tail_non_tail.aic").expect("llvm");
    assert!(
        !output
            .llvm_ir
            .contains("musttail call i64 @aic_countdown(i64"),
        "non-tail recursion unexpectedly emitted musttail:\n{}",
        output.llvm_ir
    );
}

#[test]
fn parses_clang_major_from_common_version_strings() {
    let llvm = "clang version 18.1.2 (https://github.com/llvm/llvm-project.git ...)";
    let apple = "Apple clang version 17.0.0 (clang-1700.3.19.1)";
    assert_eq!(parse_llvm_major(llvm), Some(18));
    assert_eq!(parse_llvm_major(apple), Some(17));
}

#[test]
fn rejects_unsupported_llvm_major() {
    let info = ToolchainInfo {
        clang_version: "clang version 10.0.0".to_string(),
        llvm_major: 10,
    };
    let err = ensure_supported_toolchain(&info).expect_err("expected unsupported toolchain");
    assert!(err
        .to_string()
        .contains("unsupported LLVM/clang major version"));
}

#[test]
fn accepts_matching_toolchain_pin() {
    let info = ToolchainInfo {
        clang_version: "clang version 18.1.0".to_string(),
        llvm_major: 18,
    };
    ensure_supported_toolchain_with_pin(&info, Some(18))
        .expect("matching toolchain pin should pass");
}

#[test]
fn rejects_mismatched_toolchain_pin() {
    let info = ToolchainInfo {
        clang_version: "clang version 18.1.0".to_string(),
        llvm_major: 18,
    };
    let err = ensure_supported_toolchain_with_pin(&info, Some(17))
        .expect_err("mismatched toolchain pin should fail");
    assert!(err.to_string().contains("toolchain pin mismatch"));
}

#[test]
fn runtime_compile_flags_include_asan_and_leak_switches() {
    let flags = runtime_compile_flags(RuntimeInstrumentationOptions {
        check_leaks: true,
        asan: true,
    });
    assert!(flags.contains(&"-DAIC_RT_CHECK_LEAKS=1"));
    assert!(flags.contains(&"-fsanitize=address"));
    assert!(flags.contains(&"-fno-omit-frame-pointer"));
}

#[test]
fn optimization_levels_map_to_expected_clang_flags() {
    assert_eq!(OptimizationLevel::O0.clang_flag(), "-O0");
    assert_eq!(OptimizationLevel::O1.clang_flag(), "-O1");
    assert_eq!(OptimizationLevel::O2.clang_flag(), "-O2");
    assert_eq!(OptimizationLevel::O3.clang_flag(), "-O3");
}

#[test]
fn compile_options_default_to_o0() {
    assert_eq!(CompileOptions::default().opt_level, OptimizationLevel::O0);
}

#[test]
fn wasm_entry_wrapper_removes_env_args_bridge() {
    let llvm = concat!(
        "define i32 @main(i32 %argc, i8** %argv) {\n",
        "entry:\n",
        "  call void @aic_rt_stack_ensure_min(i64 67108864)\n",
        "  call void @aic_rt_env_set_args(i32 %argc, i8** %argv)\n",
        "  ret i32 0\n",
        "}\n",
    );
    let rewritten = rewrite_wasm_entry_wrapper(llvm);
    assert!(!rewritten.contains("@aic_rt_stack_ensure_min"));
    assert!(!rewritten.contains("@aic_rt_env_set_args"));
    assert!(rewritten.contains("ret i32 0"));
}

#[test]
fn detects_wasm_target_triple() {
    assert!(target_is_wasm(Some("wasm32-unknown-unknown")));
    assert!(target_is_wasm(Some("wasm32-wasi")));
    assert!(!target_is_wasm(Some("x86_64-unknown-linux-gnu")));
    assert!(!target_is_wasm(None));
}

#[test]
fn detects_linux_target_triple_for_native_stack_policy() {
    assert!(target_is_linux(Some("x86_64-unknown-linux-gnu")));
    assert!(target_is_linux(Some("aarch64-unknown-linux-gnu")));
    assert!(!target_is_linux(Some("aarch64-apple-darwin")));
    assert!(!target_is_linux(Some("x86_64-pc-windows-msvc")));
}

#[test]
fn emits_nested_adt_layout_snapshot() {
    let src = r#"
struct Pair {
left: Int,
right: Int,
}

enum Wrap[T] {
Empty,
Full(T),
}

fn fold(x: Wrap[Pair]) -> Int {
match x {
    Empty => 0,
    Full(p) => p.left + p.right,
}
}

fn main() -> Int {
fold(Full(Pair { left: 20, right: 22 }))
}
"#;
    let (program, diags) = parse(src, "layout.aic");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "layout.aic").expect("llvm");
    assert!(output.llvm_ir.contains("{ i32, i8, { i64, i64 } }"));
    assert!(output.llvm_ir.contains("switch i32"));
}

#[test]
fn monomorphized_generic_symbols_are_deduped_and_stable() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("generic.aic");
    fs::write(
        &file,
        r#"
fn id[T](x: T) -> T {
x
}

fn main() -> Int {
let a = id(40);
let b = id(2);
let c = id(true);
if c { a + b } else { 0 }
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );

    let lowered = lower_runtime_asserts(&front.ir);
    let out1 = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");
    let out2 = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");

    assert_eq!(out1.llvm_ir, out2.llvm_ir, "codegen must be deterministic");

    let int_defs = out1
        .llvm_ir
        .lines()
        .filter(|line| line.starts_with("define i64 @aic_fn_id_SInt("))
        .count();
    let bool_defs = out1
        .llvm_ir
        .lines()
        .filter(|line| line.starts_with("define i1 @aic_fn_id_SBool("))
        .count();
    assert_eq!(int_defs, 1, "Int instantiation should be deduped");
    assert_eq!(bool_defs, 1, "Bool instantiation should be emitted");
}

#[test]
fn deterministic_codegen_is_stable_across_100_iterations() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("determinism_100x.aic");
    fs::write(
        &file,
        r#"
fn add(x: Int, y: Int) -> Int {
x + y
}

fn main() -> Int {
let a = add(20, 22);
if a == 42 { 1 } else { 0 }
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let expected = emit_llvm(&lowered, &file.to_string_lossy())
        .expect("llvm")
        .llvm_ir;

    for _ in 0..100 {
        let current = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");
        assert_eq!(
            current.llvm_ir, expected,
            "codegen must remain byte-identical across repeated compiles"
        );
    }
}

#[test]
fn normalize_macos_uuid_is_deterministic_and_idempotent() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("fake-macho.bin");
    let mut bytes = vec![0u8; 32 + 24];

    bytes[0..4].copy_from_slice(&0xfeed_facf_u32.to_le_bytes());
    bytes[16..20].copy_from_slice(&1u32.to_le_bytes());
    bytes[32..36].copy_from_slice(&0x1b_u32.to_le_bytes());
    bytes[36..40].copy_from_slice(&24u32.to_le_bytes());
    bytes[40..56].copy_from_slice(&[
        0xde, 0xad, 0xbe, 0xef, 0x11, 0x22, 0x33, 0x44, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x12,
        0x34,
    ]);

    fs::write(&path, &bytes).expect("write fake macho");

    normalize_macos_uuid(&path).expect("normalize first run");
    let first = fs::read(&path).expect("read first");
    normalize_macos_uuid(&path).expect("normalize second run");
    let second = fs::read(&path).expect("read second");

    assert_eq!(first, second, "uuid normalization must be idempotent");
    assert_ne!(&first[40..56], &bytes[40..56], "uuid should change");

    let mut normalized = first.clone();
    normalized[40..56].fill(0);
    let digest = Sha256::digest(&normalized);
    let mut expected_uuid = [0u8; 16];
    expected_uuid.copy_from_slice(&digest[..16]);
    expected_uuid[6] = (expected_uuid[6] & 0x0f) | 0x40;
    expected_uuid[8] = (expected_uuid[8] & 0x3f) | 0x80;
    assert_eq!(&first[40..56], expected_uuid.as_slice());
}

/// The text of the function `name` in `llvm_ir`, without the leading `define`.
fn function_block<'a>(llvm_ir: &'a str, name: &str) -> &'a str {
    llvm_ir
        .split("\ndefine ")
        .find(|block| {
            block
                .lines()
                .next()
                .is_some_and(|line| line.contains(&format!("@{name}(")))
        })
        .and_then(|block| block.split("\n}").next())
        .unwrap_or_else(|| panic!("missing function {name}\nllvm={llvm_ir}"))
}

/// The stack slots of the LLVM type `ty` in a function, in source order.
fn slots_of_type<'a>(function: &'a str, ty: &str) -> Vec<&'a str> {
    let suffix = format!(" = alloca {ty}");
    function
        .lines()
        .filter_map(|line| line.trim().strip_suffix(suffix.as_str()))
        .map(|slot| slot.trim_start_matches('%'))
        .collect()
}

#[test]
fn lexical_drop_releases_strings_in_reverse_lexical_order() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("lexical_drop_order.aic");
    fs::write(
        &file,
        r#"
fn main() -> Int {
let outer = "outer";
let inner = "inner";
if true { 0 } else { 1 }
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");
    let main_block = function_block(&output.llvm_ir, "aic_main");
    let locals = slots_of_type(main_block, "{ i8*, i64, i64 }");
    assert_eq!(locals.len(), 2, "llvm={}", output.llvm_ir);

    // Each release loads the local, takes the block pointer out of it and
    // hands it to the runtime.
    let lines: Vec<&str> = main_block.lines().map(str::trim).collect();
    let released: Vec<&str> = lines
        .windows(3)
        .filter(|window| window[2].starts_with("call void @aic_rt_release(i8* "))
        .filter_map(|window| window[0].split_once(", { i8*, i64, i64 }* %"))
        .map(|(_, slot)| slot)
        .collect();
    let expected: Vec<&str> = locals.iter().rev().copied().collect();
    assert_eq!(
        released, expected,
        "expected one release per local, last local first\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn file_handle_drop_emits_reverse_lexical_close_order() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("file_drop_order.aic");
    fs::write(
        &file,
        r#"
import std.fs;

fn main() -> Int {
let first = FileHandle { handle: 1 };
let second = FileHandle { handle: 2 };
if first.handle == 1 && second.handle == 2 { 0 } else { 1 }
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");
    let lines: Vec<&str> = output.llvm_ir.lines().collect();
    let main_start = lines
        .iter()
        .position(|line| line.starts_with("define i64 @aic_main() {"))
        .expect("aic_main function");
    let main_end = lines[main_start + 1..]
        .iter()
        .position(|line| line.trim() == "}")
        .map(|idx| main_start + 1 + idx)
        .expect("aic_main closing brace");
    let main_lines = &lines[main_start..=main_end];

    let lexical_locals: Vec<String> = main_lines
        .iter()
        .filter_map(|line| {
            let trimmed = line.trim();
            if !trimmed.contains(" = alloca { i64 }") {
                return None;
            }
            Some(
                trimmed
                    .split('=')
                    .next()
                    .expect("alloca lhs")
                    .trim()
                    .trim_start_matches('%')
                    .to_string(),
            )
        })
        .collect();
    assert!(
        lexical_locals.len() >= 2,
        "expected at least two FileHandle locals; llvm={}",
        output.llvm_ir
    );

    let mut load_to_alloca: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    let mut extract_to_load: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    let mut close_order: Vec<String> = Vec::new();
    for line in main_lines {
        let trimmed = line.trim();
        if let Some((lhs, tail)) = trimmed.split_once(" = load { i64 }, { i64 }* %") {
            let src = tail
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .trim_end_matches(',')
                .to_string();
            load_to_alloca.insert(lhs.trim_start_matches('%').to_string(), src);
            continue;
        }
        if let Some((lhs, tail)) = trimmed.split_once(" = extractvalue { i64 } %") {
            let src = tail
                .split(',')
                .next()
                .unwrap_or_default()
                .trim()
                .trim_start_matches('%')
                .to_string();
            extract_to_load.insert(lhs.trim_start_matches('%').to_string(), src);
            continue;
        }
        if let Some((_, tail)) = trimmed.split_once("@aic_rt_fs_file_close(i64 %") {
            let handle_reg = tail
                .split(')')
                .next()
                .unwrap_or_default()
                .trim()
                .trim_start_matches('%');
            if let Some(load_reg) = extract_to_load.get(handle_reg) {
                if let Some(alloca) = load_to_alloca.get(load_reg) {
                    close_order.push(alloca.clone());
                }
            }
        }
    }

    let filtered: Vec<String> = close_order
        .iter()
        .filter(|name| lexical_locals.iter().any(|local| local == *name))
        .cloned()
        .collect();
    let expected: Vec<String> = lexical_locals.iter().rev().cloned().collect();
    assert_eq!(
        filtered,
        expected,
        "expected reverse lexical close order; lexical={lexical_locals:?}; close_order={close_order:?}\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn file_handle_drop_runs_before_early_return() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("file_drop_early_return.aic");
    fs::write(
        &file,
        r#"
import std.fs;

fn helper() -> () {
let file = FileHandle { handle: 3 };
if file.handle == 3 {
    return;
} else {
    ()
};
}

fn main() -> Int {
helper();
0
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");
    let mut checked = false;
    for block in output.llvm_ir.split("\ndefine ") {
        if !block.contains("@aic_rt_fs_file_close(") || !block.contains("ret void") {
            continue;
        }
        let close_idx = block
            .find("@aic_rt_fs_file_close(")
            .expect("file close call index");
        let ret_idx = block.find("ret void").expect("ret void index");
        assert!(
            close_idx < ret_idx,
            "expected close before return; close_idx={close_idx}; ret_idx={ret_idx}\nllvm={}",
            output.llvm_ir
        );
        checked = true;
        break;
    }
    assert!(
        checked,
        "expected a function block with file-close call followed by ret void\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn file_handle_drop_runs_before_question_mark_error_return() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("file_drop_try_return.aic");
    fs::write(
        &file,
        r#"
import std.fs;

fn helper() -> Result[Int, FsError] effects { fs } capabilities { fs } {
let file = FileHandle { handle: 3 };
read_text("")?;
if file.handle == 3 {
    Ok(1)
} else {
    Ok(0)
}
}

fn main() -> Int effects { fs } capabilities { fs } {
match helper() {
    Ok(v) => v,
    Err(_) => 0,
}
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");
    let mut checked = false;
    for block in output.llvm_ir.split("\ndefine ") {
        let is_helper = block
            .lines()
            .next()
            .map(|line| line.contains("@aic_helper("))
            .unwrap_or(false);
        if !is_helper || !block.contains("@aic_rt_fs_file_close(") {
            continue;
        }
        let close_idx = block
            .find("@aic_rt_fs_file_close(")
            .expect("file close call index");
        let ret_idx = block[close_idx..]
            .find("ret ")
            .map(|idx| close_idx + idx)
            .expect("ret after file close");
        assert!(
            close_idx < ret_idx,
            "expected close before `?` return; close_idx={close_idx}; ret_idx={ret_idx}\nllvm={}",
            output.llvm_ir
        );
        checked = true;
        break;
    }
    assert!(
        checked,
        "expected helper block with file-close call followed by return\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn supported_handle_drop_is_lifo_and_skips_moved_sources() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("handle_drop_lifo_and_moves.aic");
    fs::write(
        &file,
        r#"
import std.fs;
import std.concurrent;

fn make_file() -> FileHandle {
let file = FileHandle { handle: 1 };
file
}

fn make_channel() -> IntChannel {
let channel = IntChannel { handle: 2 };
channel
}

fn make_mutex() -> IntMutex {
let mutex = IntMutex { handle: 3 };
mutex
}

fn main() -> Int {
let file = make_file();
let channel = make_channel();
let mutex = make_mutex();
if file.handle + channel.handle + mutex.handle == 6 { 0 } else { 1 }
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");

    let make_file_block = output
        .llvm_ir
        .split("\ndefine ")
        .find(|block| block.starts_with("{ i64 } @aic_make_file("))
        .expect("make_file block");
    assert!(
        !make_file_block.contains("@aic_rt_fs_file_close("),
        "moved source in make_file should not be closed in callee\nllvm={}",
        output.llvm_ir
    );
    let make_channel_block = output
        .llvm_ir
        .split("\ndefine ")
        .find(|block| block.starts_with("{ i64 } @aic_make_channel("))
        .expect("make_channel block");
    assert!(
        !make_channel_block.contains("@aic_rt_conc_close_channel("),
        "moved source in make_channel should not be closed in callee\nllvm={}",
        output.llvm_ir
    );
    let make_mutex_block = output
        .llvm_ir
        .split("\ndefine ")
        .find(|block| block.starts_with("{ i64 } @aic_make_mutex("))
        .expect("make_mutex block");
    assert!(
        !make_mutex_block.contains("@aic_rt_conc_mutex_close("),
        "moved source in make_mutex should not be closed in callee\nllvm={}",
        output.llvm_ir
    );

    let main_block = output
        .llvm_ir
        .split("\ndefine ")
        .find(|block| block.starts_with("i64 @aic_main("))
        .expect("aic_main block");
    let mutex_close = main_block
        .find("@aic_rt_conc_mutex_close(")
        .expect("mutex close in main");
    let channel_close = main_block
        .find("@aic_rt_conc_close_channel(")
        .expect("channel close in main");
    let file_close = main_block
        .find("@aic_rt_fs_file_close(")
        .expect("file close in main");
    assert!(
        mutex_close < channel_close && channel_close < file_close,
        "expected LIFO drop order in main (mutex -> channel -> file)\nllvm={}",
        output.llvm_ir
    );
    assert_eq!(
        main_block.matches("@aic_rt_conc_mutex_close(").count(),
        1,
        "expected one mutex close in main\nllvm={}",
        output.llvm_ir
    );
    assert_eq!(
        main_block.matches("@aic_rt_conc_close_channel(").count(),
        1,
        "expected one channel close in main\nllvm={}",
        output.llvm_ir
    );
    assert_eq!(
        main_block.matches("@aic_rt_fs_file_close(").count(),
        1,
        "expected one file close in main\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn map_set_tcp_reader_drop_is_emitted_and_lifo() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("map_set_tcp_reader_drop_lifo.aic");
    fs::write(
        &file,
        r#"
import std.map;
import std.set;
import std.io;
import std.tls;

fn main() -> Int {
let map: Map[Int, Int] = Map { handle: 11 };
let set: Set[Int] = Set { items: Map { handle: 22 } };
let reader = TcpReader { handle: 33, max_bytes: 64, timeout_ms: 10 };
let tls = TlsStream { handle: 44 };
if map.handle + set.items.handle + reader.handle + tls.handle == 110 { 0 } else { 1 }
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");
    let main_block = output
        .llvm_ir
        .split("\ndefine ")
        .find(|block| block.starts_with("i64 @aic_main("))
        .expect("aic_main block");

    let tls_close = main_block
        .find("@aic_rt_tls_close(")
        .expect("tls close call in main");
    let tcp_close = main_block
        .find("@aic_rt_net_tcp_close(")
        .expect("tcp close call in main");
    let map_close_positions = main_block
        .match_indices("@aic_rt_map_close(")
        .map(|(idx, _)| idx)
        .collect::<Vec<_>>();
    assert_eq!(
        map_close_positions.len(),
        2,
        "expected two map-close calls in main (Set inner map + Map local)\nllvm={}",
        output.llvm_ir
    );
    assert!(
        tls_close < tcp_close
            && tcp_close < map_close_positions[0]
            && map_close_positions[0] < map_close_positions[1],
        "expected LIFO drop order tls -> reader -> set.items -> map\nllvm={}",
        output.llvm_ir
    );
    assert_eq!(
        main_block.matches("@aic_rt_tls_close(").count(),
        1,
        "expected one tls close in main\nllvm={}",
        output.llvm_ir
    );
    assert_eq!(
        main_block.matches("@aic_rt_net_tcp_close(").count(),
        1,
        "expected one tcp close in main\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn moved_map_and_set_sources_skip_close_in_callee() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("map_set_move_skip_drop.aic");
    fs::write(
        &file,
        r#"
import std.map;
import std.set;

fn make_map() -> Map[Int, Int] {
let map: Map[Int, Int] = Map { handle: 1 };
map
}

fn make_set() -> Set[Int] {
let set: Set[Int] = Set { items: Map { handle: 2 } };
set
}

fn main() -> Int {
let map = make_map();
let set = make_set();
if map.handle + set.items.handle == 3 { 0 } else { 1 }
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");

    let make_map_block = output
        .llvm_ir
        .split("\ndefine ")
        .find(|block| block.starts_with("{ i64 } @aic_make_map("))
        .expect("make_map block");
    assert!(
        !make_map_block.contains("@aic_rt_map_close("),
        "moved map source should not be closed in callee\nllvm={}",
        output.llvm_ir
    );
    let make_set_block = output
        .llvm_ir
        .split("\ndefine ")
        .find(|block| block.contains("@aic_make_set("))
        .expect("make_set block");
    assert!(
        !make_set_block.contains("@aic_rt_map_close("),
        "moved set source should not be closed in callee\nllvm={}",
        output.llvm_ir
    );
    let main_block = output
        .llvm_ir
        .split("\ndefine ")
        .find(|block| block.starts_with("i64 @aic_main("))
        .expect("aic_main block");
    assert_eq!(
        main_block.matches("@aic_rt_map_close(").count(),
        2,
        "expected two map-close calls in main\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn trait_drop_releases_are_lifo_and_drop_runs_for_the_last_copy() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("trait_drop_lifo_and_moves.aic");
    fs::write(
        &file,
        r#"
trait Drop[T] {
fn drop(self) -> ();
}

struct Probe {
id: Int,
}

impl Drop[Probe] {
fn drop(self) -> () {
    let _id = self.id;
    ()
}
}

fn make_probe(id: Int) -> Probe {
let probe = Probe { id: id };
probe
}

fn main() -> Int {
let first = Probe { id: 1 };
let second = Probe { id: 2 };
let third = make_probe(3);
if first.id + second.id + third.id == 6 { 0 } else { 1 }
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");
    let probe = "{ i64, i8* }";

    // The returned value is a copy of the local: it takes a reference before
    // the local gives its own back, so `drop` does not run here.
    let make_probe = function_block(&output.llvm_ir, "aic_make_probe");
    let retain = make_probe.find("call void @aic_mem_retain_");
    let release = make_probe.find("call void @aic_mem_release_");
    assert!(
        retain.is_some() && retain < release,
        "expected a retain before the release in make_probe\nllvm={}",
        output.llvm_ir
    );

    let main_block = function_block(&output.llvm_ir, "aic_main");
    let locals = slots_of_type(main_block, probe);
    assert_eq!(locals.len(), 3, "llvm={}", output.llvm_ir);
    let lines: Vec<&str> = main_block.lines().map(str::trim).collect();
    let released: Vec<&str> = lines
        .windows(2)
        .filter(|window| window[1].starts_with("call void @aic_mem_release_"))
        .filter_map(|window| window[0].split_once(", { i64, i8* }* %"))
        .map(|(_, slot)| slot)
        .collect();
    let expected: Vec<&str> = locals.iter().rev().copied().collect();
    assert_eq!(
        released, expected,
        "expected one release per Probe local, last local first\nllvm={}",
        output.llvm_ir
    );

    // `drop` is called from one place, the release of the last copy.
    assert_eq!(
        output
            .llvm_ir
            .matches("call void @aic_Probe__drop(")
            .count(),
        1,
        "llvm={}",
        output.llvm_ir
    );
    let glue = output
        .llvm_ir
        .split("\ndefine ")
        .find(|block| block.contains("call void @aic_Probe__drop("))
        .expect("release function of Probe");
    assert!(
        glue.starts_with("internal void @aic_mem_release_")
            && glue.contains("call i64 @aic_rt_is_unique("),
        "llvm={}",
        output.llvm_ir
    );
}

#[test]
fn trait_drop_runs_before_question_mark_error_return() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("trait_drop_try_return.aic");
    fs::write(
        &file,
        r#"
trait Drop[T] {
fn drop(self) -> ();
}

struct Probe {
id: Int,
}

impl Drop[Probe] {
fn drop(self) -> () {
    let _id = self.id;
    ()
}
}

fn helper() -> Result[Int, Int] {
let probe = Probe { id: 9 };
Err(1)?;
Ok(probe.id)
}

fn main() -> Int {
match helper() {
    Ok(v) => v,
    Err(v) => v,
}
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");

    let helper_block = output
        .llvm_ir
        .split("\ndefine ")
        .find(|block| {
            block
                .lines()
                .next()
                .map(|line| line.contains("@aic_helper("))
                .unwrap_or(false)
        })
        .expect("helper block");
    let drop_idx = helper_block
        .find("call void @aic_mem_release_")
        .expect("release of the probe in helper");
    let ret_idx = helper_block[drop_idx..]
        .find("ret ")
        .map(|idx| drop_idx + idx)
        .expect("return after the release");
    assert!(
        drop_idx < ret_idx,
        "expected the release before the `?` return in helper\ndrop_idx={drop_idx}\nret_idx={ret_idx}\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn async_fn_and_await_lower_to_future_handle_and_driver_calls() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("async_lowering_state_shape.aic");
    fs::write(
        &file,
        r#"
import std.io;

async fn ping(x: Int) -> Int {
x + 1
}

async fn main() -> Int effects { io } capabilities { io } {
let value = await ping(41);
value
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");

    assert!(
        output
            .llvm_ir
            .contains("define { i8*, i8*, i8* } @aic_ping(i64 %arg0)"),
        "async function should lower to Async[Int] return type\nllvm={}",
        output.llvm_ir
    );
    assert!(
        output.llvm_ir.contains("define i64 @__aic_async_poll_0"),
        "async lowering should materialize a generated poll helper for the future frame\nllvm={}",
        output.llvm_ir
    );
    assert!(
        output.llvm_ir.contains("switch i32 %async_state"),
        "async lowering should dispatch through an explicit state slot\nllvm={}",
        output.llvm_ir
    );
    assert!(
        output
            .llvm_ir
            .contains("call i64 @aic_rt_async_poll_once(i8*"),
        "await inside async functions should poll child futures once and suspend on pending\nllvm={}",
        output.llvm_ir
    );
    assert!(
        output.llvm_ir.contains("ret i64 1"),
        "async poll helpers should surface pending as rc=1\nllvm={}",
        output.llvm_ir
    );
    assert!(
        output.llvm_ir.contains("call void @aic_rt_async_drop(i8*"),
        "await should drop completed futures after extracting their result\nllvm={}",
        output.llvm_ir
    );
    assert!(
        !output.llvm_ir.contains("@__aic_async_ready_poll_"),
        "general async lowering should no longer route ordinary async fns through ready-wrapper helpers\nllvm={}",
        output.llvm_ir
    );
    assert!(
        output
            .llvm_ir
            .contains("call { i8*, i8*, i8* } @aic_main()"),
        "entry wrapper should call async main through the future handle ABI\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn await_submit_bridge_lowers_to_reactor_poll_runtime_calls() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("await_submit_bridge_polling.aic");
    fs::write(
        &file,
        r#"
import std.net;

async fn main() -> Int effects { net, concurrency } capabilities { net, concurrency } {
let accepted = await async_accept_submit(0, 25);
let _recv = await async_tcp_recv_submit(0, 8, 25);
let _server = match accepted {
    Ok(v) => v,
    Err(_) => 0,
};
0
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");

    assert!(
        output
            .llvm_ir
            .contains("declare i64 @aic_rt_net_async_poll_int_once(i64, i64*)"),
        "await submit bridge in async state machines should declare one-shot int poll helper\nllvm={}",
        output.llvm_ir
    );
    assert!(
        output
            .llvm_ir
            .contains("declare i64 @aic_rt_net_async_poll_string_once(i64, i8**, i64*)"),
        "await submit bridge in async state machines should declare one-shot string poll helper\nllvm={}",
        output.llvm_ir
    );
    assert!(
        output
            .llvm_ir
            .contains("call i64 @aic_rt_net_async_poll_int_once("),
        "await submit bridge should poll int reactor operation\nllvm={}",
        output.llvm_ir
    );
    assert!(
        output
            .llvm_ir
            .contains("call i64 @aic_rt_net_async_poll_string_once("),
        "await submit bridge should poll string reactor operation\nllvm={}",
        output.llvm_ir
    );
    assert!(
        output.llvm_ir.contains("ret i64 1"),
        "submit-bridge await in async functions should suspend with rc=1 while the op is pending\nllvm={}",
        output.llvm_ir
    );
    assert!(
        !output.llvm_ir.contains("call i64 @aic_rt_conc_spawn("),
        "await submit bridge must not lower to thread-per-task spawn\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn await_submit_bridge_lowers_tls_result_polling_runtime_calls() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("await_submit_bridge_polling_tls.aic");
    fs::write(
        &file,
        r#"
import std.bytes;
import std.tls;

async fn main() -> Int effects { net, concurrency } capabilities { net, concurrency } {
let stream = TlsStream { handle: -1 };
let sent = await tls_async_send_submit(stream, bytes.from_string("ping"), 10);
let recv = await tls_async_recv_submit(stream, 8, 10);
let _sent_score = match sent {
    Ok(_) => 1,
    Err(_) => 1,
};
let _recv_score = match recv {
    Ok(_) => 1,
    Err(_) => 1,
};
0
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");

    assert!(
        output
            .llvm_ir
            .contains("declare i64 @aic_rt_tls_async_poll_int_once(i64, i64*)"),
        "tls await submit bridge should declare one-shot int poll helper\nllvm={}",
        output.llvm_ir
    );
    assert!(
        output
            .llvm_ir
            .contains("declare i64 @aic_rt_tls_async_poll_string_once(i64, i8**, i64*)"),
        "tls await submit bridge should declare one-shot string poll helper\nllvm={}",
        output.llvm_ir
    );
    assert!(
        output
            .llvm_ir
            .contains("call i64 @aic_rt_tls_async_poll_int_once("),
        "tls await submit bridge should poll int reactor operation\nllvm={}",
        output.llvm_ir
    );
    assert!(
        output
            .llvm_ir
            .contains("call i64 @aic_rt_tls_async_poll_string_once("),
        "tls await submit bridge should poll string reactor operation\nllvm={}",
        output.llvm_ir
    );
    assert!(
        output.llvm_ir.contains("ret i64 1"),
        "tls submit-bridge await should suspend with rc=1 while pending\nllvm={}",
        output.llvm_ir
    );
    assert!(
        output.llvm_ir.contains("tls_ok"),
        "tls await submit bridge should wrap results through tls error mapping\nllvm={}",
        output.llvm_ir
    );
    assert!(
        !output.llvm_ir.contains("call i64 @aic_rt_conc_spawn("),
        "tls await submit bridge must not lower to thread-per-task spawn\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn await_submit_bridge_lowers_fs_submit_results_to_task_join_runtime_calls() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("await_submit_bridge_polling_fs.aic");
    fs::write(
        &file,
        r#"
import std.bytes;
import std.fs;

async fn main() -> Int effects { fs, concurrency } capabilities { fs, concurrency } {
let wrote = await async_write_text_submit("demo.txt", "alpha");
let text = await async_read_text_submit("demo.txt");
let payload = await async_read_bytes_submit("demo.bin");
let _wrote_score = match wrote {
    Ok(_) => 1,
    Err(_) => 1,
};
let _text_score = match text {
    Ok(_) => 1,
    Err(_) => 1,
};
let _payload_score = match payload {
    Ok(_) => 1,
    Err(_) => 1,
};
0
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");

    assert!(
        output.llvm_ir.contains("call i64 @aic_rt_conc_join_poll("),
        "fs await submit bridge in async state machines should use nonblocking task polling\nllvm={}",
        output.llvm_ir
    );
    assert!(
        !output
            .llvm_ir
            .contains("call i64 @aic_rt_net_async_poll_int_once("),
        "fs await submit bridge should not use net int poll helpers\nllvm={}",
        output.llvm_ir
    );
    assert!(
        !output
            .llvm_ir
            .contains("call i64 @aic_rt_net_async_poll_string_once("),
        "fs await submit bridge should not use net string poll helpers\nllvm={}",
        output.llvm_ir
    );
    assert!(
        output.llvm_ir.contains("ret i64 1"),
        "fs submit-bridge await should suspend with rc=1 while the task is pending\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn fs_runtime_controls_lower_to_filesystem_runtime_symbols() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("fs_runtime_controls_lowering.aic");
    fs::write(
        &file,
        r#"
import std.fs;

fn main() -> Int effects { fs, concurrency } capabilities { fs, concurrency } {
let _pressure = async_runtime_pressure();
let _shutdown = async_shutdown();
0
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");
    let main_block = find_define_block(&output.llvm_ir, "@aic_main(");

    assert!(
        main_block.contains("call i64 @aic_rt_fs_async_pressure("),
        "fs async_runtime_pressure should lower to filesystem runtime pressure\nllvm={}",
        output.llvm_ir
    );
    assert!(
        main_block.contains("call i64 @aic_rt_fs_async_shutdown(i64*"),
        "fs async_shutdown should lower to filesystem shutdown runtime\nllvm={}",
        output.llvm_ir
    );
    assert!(
        !main_block.contains("call i64 @aic_rt_net_async_pressure("),
        "fs runtime controls must not lower to net async pressure\nllvm={}",
        output.llvm_ir
    );
    assert!(
        !main_block.contains("call i64 @aic_rt_net_async_shutdown()"),
        "fs runtime controls must not lower to net async shutdown\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn struct_init_tail_move_skips_map_close_on_moved_local() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("struct_tail_move_map.aic");
    fs::write(
        &file,
        r#"
import std.map;
import std.set;

fn build() -> Set[Int] {
let m: Map[Int, Int] = Map { handle: 7 };
Set { items: m }
}

fn main() -> Int {
let value = build();
if value.items.handle == 7 { 0 } else { 1 }
}
"#,
    )
    .expect("write source");

    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");

    let build_block = output
        .llvm_ir
        .split("\ndefine ")
        .find(|block| {
            block
                .lines()
                .next()
                .map(|line| line.contains("@aic_build("))
                .unwrap_or(false)
        })
        .expect("build block");
    assert!(
        !build_block.contains("@aic_rt_map_close("),
        "build must not close moved map handle before returning Set\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn emits_debug_metadata_and_panic_line_mapping() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("panic_line_map.aic");
    let source = r#"fn main() -> Int effects { io } {
panic("boom");
0
}
"#;
    fs::write(&file, source).expect("write source");

    let (program, diags) = parse(source, &file.to_string_lossy());
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm_with_options(
        &lowered,
        &file.to_string_lossy(),
        CodegenOptions { debug_info: true },
    )
    .expect("llvm");

    assert!(output.llvm_ir.contains("!DICompileUnit("));
    assert!(output.llvm_ir.contains("!DISubprogram("));

    let panic_call = output
        .llvm_ir
        .lines()
        .find(|line| line.contains("call void @aic_rt_panic"))
        .expect("panic call line");
    assert!(panic_call.contains("i64 2"), "panic call line={panic_call}");
    assert!(
        panic_call.contains(", !dbg !"),
        "panic call should include debug location"
    );

    let dbg_ref = panic_call.split("!dbg !").nth(1).expect("debug ref").trim();
    let expected = format!("!{} = !DILocation(line: 2,", dbg_ref);
    assert!(
        output.llvm_ir.contains(&expected),
        "missing panic source line location metadata"
    );
}

#[test]
fn wave5c_net_runtime_boundary_keeps_string_endpoint_and_i64_abi() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("wave5c_net_runtime_boundary.aic");
    fs::write(
        &file,
        r#"
import std.net;

fn main() -> Int effects { net } capabilities { net } {
let _listen = tcp_listen("127.0.0.1:4100");
let _connect = tcp_connect("127.0.0.1:4100", 50);
let _udp = udp_bind("127.0.0.1:4200");
0
}
"#,
    )
    .expect("write source");
    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");

    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_tcp_listen(i8*, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_tcp_connect(i8*, i64, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_udp_bind(i8*, i64, i64, i64*)"));

    assert!(
        !output.llvm_ir.contains("@aic_rt_net_tcp_connect(i8*, i16"),
        "tcp_connect runtime ABI must not drift to i16 endpoint fields\nllvm={}",
        output.llvm_ir
    );
    assert!(
        !output.llvm_ir.contains("@aic_rt_net_tcp_connect(i8*, i32"),
        "tcp_connect runtime ABI must not drift to i32 endpoint fields\nllvm={}",
        output.llvm_ir
    );
    assert!(
        !output.llvm_ir.contains("@aic_rt_net_tcp_listen(i8*, i16"),
        "tcp_listen runtime ABI must not drift to i16 endpoint fields\nllvm={}",
        output.llvm_ir
    );
    assert!(
        !output.llvm_ir.contains("@aic_rt_net_udp_bind(i8*, i16"),
        "udp_bind runtime ABI must not drift to i16 endpoint fields\nllvm={}",
        output.llvm_ir
    );

    let tcp_connect_block = find_define_block(&output.llvm_ir, "@aic_tcp_connect(");
    assert!(
        tcp_connect_block.contains("@aic_rt_net_tcp_connect(i8*"),
        "tcp_connect wrapper must call string endpoint runtime bridge\nllvm={}",
        output.llvm_ir
    );
    assert!(
        tcp_connect_block.contains("i64"),
        "tcp_connect wrapper must keep i64-compatible runtime scalar ABI\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn wave5c_typed_net_wrappers_lower_via_explicit_conversion_helpers() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("wave5c_typed_net_wrapper_lowering.aic");
    fs::write(
        &file,
        r#"
import std.net;

fn main() -> Int effects { net } capabilities { net } {
let stream = TcpStream { handle: 7 };
let _recv = tcp_stream_recv_u32(stream, 32, 10);
let _keepalive = tcp_set_keepalive_interval_secs_u32(7, 15);
let _udp = udp_recv_from_u32(8, 64, 10);
0
}
"#,
    )
    .expect("write source");
    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");

    let recv_u32_block = find_define_block(&output.llvm_ir, "@aic_tcp_stream_recv_u32(");
    assert!(
        recv_u32_block.contains("@aic_net_u32_to_int("),
        "tcp_stream_recv_u32 must lower through explicit net_u32_to_int conversion helper\nllvm={}",
        output.llvm_ir
    );
    assert!(
        recv_u32_block.contains("@aic_tcp_recv("),
        "tcp_stream_recv_u32 must delegate to Int compatibility wrapper after conversion\nllvm={}",
        output.llvm_ir
    );
    assert!(
        !recv_u32_block.contains("@aic_rt_net_tcp_recv("),
        "tcp_stream_recv_u32 must not bypass conversion helper with direct runtime recv call\nllvm={}",
        output.llvm_ir
    );

    let keepalive_block =
        find_define_block(&output.llvm_ir, "@aic_tcp_set_keepalive_interval_secs_u32(");
    assert!(
        keepalive_block.contains("@aic_net_u32_to_int("),
        "tcp_set_keepalive_interval_secs_u32 must lower through explicit net_u32_to_int conversion helper\nllvm={}",
        output.llvm_ir
    );
    assert!(
        keepalive_block.contains("@aic_rt_net_tcp_set_keepalive_interval_secs(i64"),
        "tcp_set_keepalive_interval_secs_u32 must keep an explicit i64 runtime boundary after conversion\nllvm={}",
        output.llvm_ir
    );
    assert!(
        !keepalive_block.contains("@aic_rt_net_tcp_set_keepalive_interval_secs(i32"),
        "tcp_set_keepalive_interval_secs_u32 must not drift to i32 runtime ABI\nllvm={}",
        output.llvm_ir
    );

    let udp_recv_u32_block = find_define_block(&output.llvm_ir, "@aic_udp_recv_from_u32(");
    assert!(
        udp_recv_u32_block.contains("@aic_net_u32_to_int("),
        "udp_recv_from_u32 must lower through explicit net_u32_to_int conversion helper\nllvm={}",
        output.llvm_ir
    );
    assert!(
        udp_recv_u32_block.contains("@aic_rt_net_udp_recv_from(i64"),
        "udp_recv_from_u32 must keep an explicit i64 runtime boundary after conversion\nllvm={}",
        output.llvm_ir
    );
    assert!(
        !udp_recv_u32_block.contains("@aic_rt_net_udp_recv_from(i32"),
        "udp_recv_from_u32 must not drift to i32 runtime ABI\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn release_codegen_omits_debug_metadata() {
    let src = r#"
fn main() -> Int effects { io } {
panic("boom");
0
}
"#;
    let (program, diags) = parse(src, "release_mode.aic");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "release_mode.aic").expect("llvm");
    assert!(!output.llvm_ir.contains("!DICompileUnit("));
    assert!(!output.llvm_ir.contains("!DILocation("));
}

#[test]
fn panic_runtime_and_ir_abi_match() {
    let src = r#"fn main() -> Int { 0 }"#;
    let (program, diags) = parse(src, "abi_check.aic");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "abi_check.aic").expect("llvm");
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_panic(i8*, i64, i64, i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_log_emit(i64, i8*, i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_log_set_level(i64)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_log_set_json(i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_fs_read_text(i8*, i64, i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_string_contains(i8*, i64, i64, i8*, i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_string_parse_int(i8*, i64, i64, i64*, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_string_join(i8*, i64, i64, i8*, i64, i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_vec_new(i8**, i64*, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_vec_with_capacity(i64, i64, i8**, i64*, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_vec_of(i8*, i64, i8**, i64*, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_vec_get(i8*, i64, i64, i64, i64, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_vec_push_counted(i8**, i64*, i64*, i64, i8*, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_vec_pop(i8**, i64*, i64*, i64, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_vec_set(i8**, i64*, i64*, i64, i64, i8*, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_vec_insert(i8**, i64*, i64*, i64, i64, i8*, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_vec_remove_at(i8**, i64*, i64*, i64, i64, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_vec_reserve(i8**, i64*, i64*, i64, i64, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_vec_shrink_to_fit(i8**, i64*, i64*, i64, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_vec_contains(i8*, i64, i64, i64, i64, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_vec_index_of(i8*, i64, i64, i64, i64, i8*, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_vec_reverse(i8**, i64*, i64*, i64, i8*)"));
    assert!(output.llvm_ir.contains(
        "declare i64 @aic_rt_vec_slice(i8*, i64, i64, i64, i64, i64, i8**, i64*, i64*, i8*)"
    ));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_vec_append(i8**, i64*, i64*, i64, i8*, i64, i64, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_vec_clear(i8**, i64*, i64*, i64, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_fs_metadata(i8*, i64, i64, i64*, i64*, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_new(i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_close(i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_insert_string(i64, i8*, i64, i64, i8*, i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_insert_int(i64, i8*, i64, i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_get_string(i64, i8*, i64, i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_get_int(i64, i8*, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_contains(i64, i8*, i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_remove(i64, i8*, i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_size(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_keys(i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_values_string(i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_values_int(i64, i64**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_entries_string(i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_entries_int(i64, i8**, i64*)"));
    assert!(output.llvm_ir.contains("declare i64 @aic_rt_time_now_ms()"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_time_monotonic_ms()"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_time_sleep_ms(i64)"));
    assert!(output.llvm_ir.contains(
        "declare i64 @aic_rt_time_parse_rfc3339(i8*, i64, i64, i64*, i64*, i64*, i64*, i64*, i64*, i64*, i64*)"
    ));
    assert!(output.llvm_ir.contains(
        "declare i64 @aic_rt_time_parse_iso8601(i8*, i64, i64, i64*, i64*, i64*, i64*, i64*, i64*, i64*, i64*)"
    ));
    assert!(output.llvm_ir.contains(
        "declare i64 @aic_rt_time_format_rfc3339(i64, i64, i64, i64, i64, i64, i64, i64, i8**, i64*)"
    ));
    assert!(output.llvm_ir.contains(
        "declare i64 @aic_rt_time_format_iso8601(i64, i64, i64, i64, i64, i64, i64, i64, i8**, i64*)"
    ));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_signal_register(i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_signal_wait(i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_rand_seed(i64)"));
    assert!(output.llvm_ir.contains("declare i64 @aic_rt_rand_next()"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_rand_range(i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_mock_io_set_stdin(i8*, i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_mock_io_take_stdout(i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_mock_io_take_stderr(i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_spawn(i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_join(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_join_timeout(i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_join_poll(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_spawn_group(i8*, i64, i64, i64, i64**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_select_first(i8*, i64, i64, i64, i64*, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_channel_int(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_channel_int_buffered(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_try_send_int(i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_try_recv_int(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_select_recv_int(i64, i64, i64, i64*, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_arc_new(i8*, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_arc_clone(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_arc_get(i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_arc_strong_count(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_arc_release(i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_atomic_int_new(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_atomic_int_load(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_atomic_int_store(i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_atomic_int_add(i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_atomic_int_sub(i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_atomic_int_cas(i64, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_atomic_bool_new(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_atomic_bool_load(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_atomic_bool_store(i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_atomic_bool_swap(i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_tl_new(i64, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_tl_get(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_tl_set(i64, i8*, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_mutex_lock(i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_rwlock_write_lock(i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_tcp_listen(i8*, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_tcp_set_nodelay(i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_tcp_get_nodelay(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_tcp_set_keepalive(i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_tcp_get_keepalive(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_tcp_set_send_buffer_size(i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_tcp_get_send_buffer_size(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_tcp_set_recv_buffer_size(i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_tcp_get_recv_buffer_size(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_udp_recv_from(i64, i64, i64, i8**, i64*, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_dns_lookup(i8*, i64, i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_dns_lookup_all(i8*, i64, i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_async_accept_submit(i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_async_send_submit(i64, i8*, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_async_recv_submit(i64, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_async_wait_int(i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_async_wait_string(i64, i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_async_shutdown()"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_net_async_pressure(i64*, i64*, i64*, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_tls_connect(i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_tls_connect_addr(i8*, i64, i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_tls_accept(i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_tls_send(i64, i8*, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_tls_recv(i64, i64, i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_tls_async_send_submit(i64, i8*, i64, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_tls_async_recv_submit(i64, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_tls_async_wait_int(i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_tls_async_wait_string(i64, i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_tls_async_shutdown()"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_tls_async_pressure(i64*, i64*, i64*, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_tls_close(i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_tls_peer_subject(i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_tls_peer_issuer(i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_tls_peer_fingerprint_sha256(i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_tls_peer_san_entries(i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_tls_version(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_new(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_new_growable(i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_from_bytes(i8*, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_to_bytes(i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_read_u16_be(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_read_u32_be(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_read_u64_be(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_read_u16_le(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_read_u32_le(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_read_u64_le(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_write_u16_be(i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_write_u32_be(i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_write_u64_be(i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_write_u16_le(i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_write_u32_le(i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_write_u64_le(i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_read_length_prefixed(i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_close(i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_write_string_prefixed(i64, i8*, i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_patch_u32_be(i64, i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_buffer_patch_u32_le(i64, i64, i64)"));
    assert!(
        !output.llvm_ir.contains("{ i32, void"),
        "enum payload lowering must not materialize void fields"
    );
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_async_poll_int(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_async_poll_string(i64, i8**, i64*)"));
    assert!(output.llvm_ir.contains(
        "declare i64 @aic_rt_url_parse(i8*, i64, i64, i8**, i64*, i8**, i64*, i64*, i8**, i64*, i8**, i64*, i8**, i64*)"
    ));
    assert!(output.llvm_ir.contains(
        "declare i64 @aic_rt_url_normalize(i8*, i64, i64, i8*, i64, i64, i64, i8*, i64, i64, i8*, i64, i64, i8*, i64, i64, i8**, i64*)"
    ));
    assert!(output.llvm_ir.contains(
        "declare i64 @aic_rt_url_net_addr(i8*, i64, i64, i8*, i64, i64, i64, i8**, i64*)"
    ));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_http_parse_method(i8*, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_http_status_reason(i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_http_validate_header(i8*, i64, i64, i8*, i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_http_server_listen(i8*, i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_http_server_read_request(i64, i64, i64, i8**, i64*, i8**, i64*, i64*, i64*, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_http_server_async_read_request(i64, i64, i64, i8**, i64*, i8**, i64*, i64*, i64*, i8**, i64*)"));
    assert!(output.llvm_ir.contains(
        "declare i64 @aic_rt_http_server_async_write_response(i64, i64, i64, i8*, i64, i64, i64*)"
    ));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_router_new(i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_router_add(i64, i8*, i64, i64, i8*, i64, i64, i64)"));
    assert!(output.llvm_ir.contains(
        "declare i64 @aic_rt_router_match(i64, i8*, i64, i64, i8*, i64, i64, i64*, i64*, i64*)"
    ));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_json_parse(i8*, i64, i64, i8**, i64*, i64*)"));
    assert!(output.llvm_ir.contains(
        "declare i64 @aic_rt_json_object_set(i8*, i64, i64, i8*, i64, i64, i8*, i64, i64, i8**, i64*, i64*)"
    ));
    assert!(output.llvm_ir.contains(
        "declare i64 @aic_rt_json_object_get(i8*, i64, i64, i8*, i64, i64, i8**, i64*, i64*, i64*)"
    ));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_regex_compile(i8*, i64, i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_regex_is_match(i8*, i64, i64, i64, i8*, i64, i64, i64*)"));
    assert!(output.llvm_ir.contains(
        "declare i64 @aic_rt_regex_captures(i8*, i64, i64, i64, i8*, i64, i64, i8**, i64*, i8**, i64*, i64*, i64*, i64*)"
    ));
    assert!(output.llvm_ir.contains(
        "declare i64 @aic_rt_regex_replace(i8*, i64, i64, i64, i8*, i64, i64, i8*, i64, i64, i8**, i64*)"
    ));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_crypto_md5(i8*, i64, i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_crypto_sha256(i8*, i64, i64, i8**, i64*)"));
    assert!(output.llvm_ir.contains(
        "declare i64 @aic_rt_crypto_pbkdf2_sha256(i8*, i64, i64, i8*, i64, i64, i64, i64, i8**, i64*)"
    ));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_crypto_hex_decode(i8*, i64, i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_crypto_base64_decode(i8*, i64, i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_crypto_random_bytes(i64, i8**, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_crypto_secure_eq(i8*, i64, i64, i8*, i64, i64)"));
    assert!(runtime_c_source().contains(
        "void aic_rt_panic(const char* ptr, int64_t len, int64_t cap, int64_t line, int64_t column)"
    ));
    assert!(runtime_c_source().contains("AIC_BACKTRACE"));
    assert!(runtime_c_source().contains("void* aic_rt_heap_alloc(int64_t size)"));
    assert!(runtime_c_source().contains("memory_leak_detected"));
    assert!(runtime_c_source().contains("#ifdef AIC_RT_CHECK_LEAKS"));
    assert!(runtime_c_source().contains("stack backtrace:"));
    assert!(runtime_c_source().contains("void aic_rt_log_emit("));
    assert!(runtime_c_source().contains("void aic_rt_log_set_level(int64_t level)"));
    assert!(runtime_c_source().contains("void aic_rt_log_set_json(int64_t enabled)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_fs_read_text("));
    assert!(runtime_c_source().contains("int64_t aic_rt_string_contains("));
    assert!(runtime_c_source().contains("aic_rt_string_slice_valid_cap"));
    assert!(runtime_c_source().contains("int64_t aic_rt_string_parse_int("));
    assert!(runtime_c_source().contains("void aic_rt_string_join("));
    assert!(runtime_c_source().contains("void aic_rt_vec_new("));
    assert!(runtime_c_source().contains("int64_t aic_rt_vec_with_capacity("));
    assert!(runtime_c_source().contains("int64_t aic_rt_vec_of("));
    assert!(runtime_c_source().contains("int64_t aic_rt_vec_get("));
    assert!(runtime_c_source().contains("int64_t aic_rt_vec_push("));
    assert!(runtime_c_source().contains("int64_t aic_rt_vec_pop("));
    assert!(runtime_c_source().contains("int64_t aic_rt_vec_set("));
    assert!(runtime_c_source().contains("int64_t aic_rt_vec_insert("));
    assert!(runtime_c_source().contains("int64_t aic_rt_vec_remove_at("));
    assert!(runtime_c_source().contains("int64_t aic_rt_vec_reserve("));
    assert!(runtime_c_source().contains("int64_t aic_rt_vec_shrink_to_fit("));
    assert!(runtime_c_source().contains("int64_t aic_rt_vec_contains("));
    assert!(runtime_c_source().contains("int64_t aic_rt_vec_index_of("));
    assert!(runtime_c_source().contains("static int aic_rt_vec_option_int_equal("));
    assert!(runtime_c_source().contains("int64_t aic_rt_vec_reverse("));
    assert!(runtime_c_source().contains("int64_t aic_rt_vec_slice("));
    assert!(runtime_c_source().contains("int64_t aic_rt_vec_append("));
    assert!(runtime_c_source().contains("void aic_rt_vec_clear("));
    assert!(runtime_c_source().contains("int64_t aic_rt_fs_metadata("));
    assert!(runtime_c_source().contains(
        "int64_t aic_rt_map_new(int64_t key_kind, int64_t value_kind, int64_t* out_handle)"
    ));
    assert!(runtime_c_source().contains("int64_t aic_rt_map_close(int64_t handle)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_map_insert_string("));
    assert!(runtime_c_source().contains("int64_t aic_rt_map_insert_int("));
    assert!(runtime_c_source().contains("int64_t aic_rt_map_get_string("));
    assert!(runtime_c_source().contains("int64_t aic_rt_map_get_int("));
    assert!(runtime_c_source().contains("int64_t aic_rt_map_contains("));
    assert!(runtime_c_source().contains("int64_t aic_rt_map_remove("));
    assert!(runtime_c_source().contains("int64_t aic_rt_map_size("));
    assert!(runtime_c_source().contains("int64_t aic_rt_map_keys("));
    assert!(runtime_c_source().contains("int64_t aic_rt_map_values_string("));
    assert!(runtime_c_source().contains("int64_t aic_rt_map_values_int("));
    assert!(runtime_c_source().contains("int64_t aic_rt_map_entries_string("));
    assert!(runtime_c_source().contains("int64_t aic_rt_map_entries_int("));
    assert!(runtime_c_source().contains("#define AIC_RT_SSO_INLINE_MAX 23"));
    assert!(runtime_c_source().contains("char key_inline_buf[AIC_RT_SSO_INLINE_MAX + 1];"));
    assert!(runtime_c_source().contains("static int aic_rt_map_string_storage_replace("));
    assert!(runtime_c_source().contains("AIC_RT_DISABLE_MAP_SSO"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_buffer_new(int64_t capacity, int64_t* out_handle)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_buffer_new_growable(int64_t initial_capacity, int64_t max_capacity, int64_t* out_handle)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_buffer_from_bytes("));
    assert!(runtime_c_source().contains(
        "int64_t aic_rt_buffer_to_bytes(int64_t handle, char** out_ptr, int64_t* out_len)"
    ));
    assert!(runtime_c_source().contains(
        "int64_t aic_rt_buffer_read_length_prefixed(int64_t handle, char** out_ptr, int64_t* out_len)"
    ));
    assert!(runtime_c_source().contains("int64_t aic_rt_buffer_close(int64_t handle)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_buffer_write_string_prefixed(int64_t handle, const char* s_ptr, int64_t s_len, int64_t s_cap)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_buffer_read_u32_be(int64_t handle, int64_t* out_value)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_buffer_write_u32_le(int64_t handle, int64_t value)"));
    assert!(runtime_c_source().contains(
        "int64_t aic_rt_buffer_patch_u32_be(int64_t handle, int64_t offset, int64_t value)"
    ));
    assert!(runtime_c_source().contains("int64_t aic_rt_time_now_ms(void)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_time_monotonic_ms(void)"));
    assert!(runtime_c_source().contains("void aic_rt_time_sleep_ms(int64_t ms)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_time_parse_rfc3339("));
    assert!(runtime_c_source().contains("int64_t aic_rt_time_parse_iso8601("));
    assert!(runtime_c_source().contains("int64_t aic_rt_time_format_rfc3339("));
    assert!(runtime_c_source().contains("int64_t aic_rt_time_format_iso8601("));
    assert!(runtime_c_source().contains("AIC_TEST_TIME_MS"));
    assert!(runtime_c_source().contains("AIC_TEST_MODE"));
    assert!(runtime_c_source().contains("int64_t aic_rt_signal_register(int64_t signal_code)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_signal_wait(int64_t* out_signal_code)"));
    assert!(runtime_c_source().contains("void aic_rt_rand_seed(int64_t seed)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_rand_next(void)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_rand_range(int64_t min_inclusive"));
    assert!(runtime_c_source().contains("AIC_TEST_SEED"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_mock_io_set_stdin(const char* ptr, int64_t len, int64_t cap)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_mock_io_take_stdout(char** out_ptr, int64_t* out_len)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_mock_io_take_stderr(char** out_ptr, int64_t* out_len)"));
    assert!(runtime_c_source().contains("AIC_TEST_NO_REAL_IO"));
    assert!(runtime_c_source().contains("AIC_TEST_IO_CAPTURE"));
    assert!(
        runtime_c_source().contains("int64_t aic_rt_conc_spawn(int64_t value, int64_t delay_ms")
    );
    assert!(
        runtime_c_source().contains("int64_t aic_rt_conc_join(int64_t handle, int64_t* out_value)")
    );
    assert!(runtime_c_source().contains(
        "int64_t aic_rt_conc_join_timeout(int64_t handle, int64_t timeout_ms, int64_t* out_value)"
    ));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_join_poll(int64_t handle, int64_t* out_value)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_conc_spawn_group("));
    assert!(runtime_c_source().contains("int64_t aic_rt_conc_select_first("));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_channel_int(int64_t capacity, int64_t* out_handle)"));
    assert!(runtime_c_source().contains(
        "int64_t aic_rt_conc_channel_int_buffered(int64_t capacity, int64_t* out_handle)"
    ));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_try_send_int(int64_t handle, int64_t value)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_try_recv_int(int64_t handle, int64_t* out_value)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_conc_select_recv_int("));
    assert!(runtime_c_source().contains(
        "int64_t aic_rt_conc_mutex_lock(int64_t handle, int64_t timeout_ms, int64_t* out_value)"
    ));
    assert!(runtime_c_source().contains(
        "int64_t aic_rt_conc_rwlock_write_lock(int64_t handle, int64_t timeout_ms, int64_t* out_value)"
    ));
    assert!(runtime_c_source().contains("int64_t aic_rt_conc_arc_new("));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_arc_clone(int64_t handle, int64_t* out_handle)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_arc_get(int64_t handle, char** out_ptr, int64_t* out_len)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_arc_strong_count(int64_t handle, int64_t* out_count)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_conc_arc_release(int64_t handle)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_atomic_int_new(int64_t initial, int64_t* out_handle)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_atomic_int_load(int64_t handle, int64_t* out_value)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_atomic_int_store(int64_t handle, int64_t value)"));
    assert!(runtime_c_source().contains(
        "int64_t aic_rt_conc_atomic_int_add(int64_t handle, int64_t delta, int64_t* out_old)"
    ));
    assert!(runtime_c_source().contains(
        "int64_t aic_rt_conc_atomic_int_sub(int64_t handle, int64_t delta, int64_t* out_old)"
    ));
    assert!(runtime_c_source().contains(
        "int64_t aic_rt_conc_atomic_int_cas(int64_t handle, int64_t expected, int64_t desired, int64_t* out_swapped)"
    ));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_atomic_bool_new(int64_t initial, int64_t* out_handle)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_atomic_bool_load(int64_t handle, int64_t* out_value)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_atomic_bool_store(int64_t handle, int64_t value)"));
    assert!(runtime_c_source().contains(
        "int64_t aic_rt_conc_atomic_bool_swap(int64_t handle, int64_t desired, int64_t* out_old)"
    ));
    assert!(runtime_c_source().contains(
        "int64_t aic_rt_conc_tl_new(int64_t entry_fn, int64_t entry_env, int64_t value_size, int64_t* out_handle)"
    ));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_tl_get(int64_t handle, int64_t* out_value_raw)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_tl_set(int64_t handle, void* block, int64_t value_size)"));
    assert!(runtime_c_source().contains("#include <stdatomic.h>"));
    assert!(runtime_c_source().contains("atomic_fetch_add_explicit(&slot->ref_count"));
    assert!(runtime_c_source().contains("atomic_fetch_sub_explicit(&slot->ref_count"));
    assert!(runtime_c_source().contains("atomic_fetch_add_explicit(&slot->value"));
    assert!(runtime_c_source().contains("atomic_fetch_sub_explicit(&slot->value"));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_tcp_listen("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_tcp_set_nodelay("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_tcp_get_nodelay("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_tcp_set_keepalive("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_tcp_get_keepalive("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_tcp_set_send_buffer_size("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_tcp_get_send_buffer_size("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_tcp_set_recv_buffer_size("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_tcp_get_recv_buffer_size("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_udp_recv_from("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_dns_lookup("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_dns_lookup_all("));
    assert!(runtime_c_source().contains("static pthread_mutex_t aic_rt_net_table_mutex"));
    assert!(runtime_c_source().contains("static int64_t aic_rt_net_take_handle("));
    assert!(runtime_c_source().contains("static void aic_rt_net_reset_handle_if_matches("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_async_accept_submit("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_async_send_submit("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_async_recv_submit("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_async_wait_int("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_async_wait_string("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_async_shutdown(void)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_async_pressure("));
    assert!(runtime_c_source().contains("static int aic_rt_net_async_remove_queued_op_locked("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_connect("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_connect_addr("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_accept("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_send("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_recv("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_async_send_submit("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_async_recv_submit("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_async_wait_int("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_async_wait_string("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_async_shutdown(void)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_async_pressure("));
    assert!(runtime_c_source().contains("AIC_RT_TLS_ASYNC_OP_CAP"));
    assert!(runtime_c_source().contains("if (wait_rc == ETIMEDOUT)"));
    assert!(runtime_c_source().contains("op->claimed = 0;"));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_close("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_peer_subject("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_peer_issuer("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_peer_fingerprint_sha256("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_peer_san_entries("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_version("));
    assert!(runtime_c_source().contains("int64_t aic_rt_async_poll_int(int64_t op_handle"));
    assert!(runtime_c_source().contains("int64_t aic_rt_async_poll_string(int64_t op_handle"));
    assert!(runtime_c_source().contains("int64_t aic_rt_url_parse("));
    assert!(runtime_c_source().contains("int64_t aic_rt_url_normalize("));
    assert!(runtime_c_source().contains("int64_t aic_rt_url_net_addr("));
    assert!(runtime_c_source().contains("int64_t aic_rt_http_parse_method("));
    assert!(runtime_c_source().contains("int64_t aic_rt_http_status_reason("));
    assert!(runtime_c_source().contains("int64_t aic_rt_http_validate_header("));
    assert!(runtime_c_source().contains("int64_t aic_rt_http_validate_target("));
    assert!(runtime_c_source().contains("int64_t aic_rt_http_server_listen("));
    assert!(runtime_c_source().contains("int64_t aic_rt_http_server_read_request("));
    assert!(runtime_c_source().contains("int64_t aic_rt_http_server_write_response("));
    assert!(runtime_c_source().contains("int64_t aic_rt_http_server_async_read_request("));
    assert!(runtime_c_source().contains("int64_t aic_rt_http_server_async_write_response("));
    assert!(runtime_c_source().contains("int64_t aic_rt_router_new(int64_t* out_handle)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_router_add("));
    assert!(runtime_c_source().contains("int64_t aic_rt_router_match("));
    assert!(runtime_c_source().contains("int64_t aic_rt_json_parse("));
    assert!(runtime_c_source().contains("int64_t aic_rt_json_stringify("));
    assert!(runtime_c_source().contains("int64_t aic_rt_json_decode_string("));
    assert!(runtime_c_source().contains("int64_t aic_rt_json_object_set("));
    assert!(runtime_c_source().contains("int64_t aic_rt_json_object_get("));
    assert!(runtime_c_source().contains("int64_t aic_rt_regex_compile("));
    assert!(runtime_c_source().contains("int64_t aic_rt_regex_captures("));
    assert!(runtime_c_source().contains("int64_t aic_rt_regex_find("));
    assert!(runtime_c_source().contains("int64_t aic_rt_regex_replace("));
    assert!(runtime_c_source().contains("void aic_rt_crypto_md5("));
    assert!(runtime_c_source().contains("void aic_rt_crypto_sha256("));
    assert!(runtime_c_source().contains("void aic_rt_crypto_hmac_sha256("));
    assert!(runtime_c_source().contains("int64_t aic_rt_crypto_pbkdf2_sha256("));
    assert!(runtime_c_source().contains("int64_t aic_rt_crypto_hex_decode("));
    assert!(runtime_c_source().contains("int64_t aic_rt_crypto_base64_decode("));
    assert!(runtime_c_source().contains("void aic_rt_crypto_random_bytes("));
    assert!(runtime_c_source().contains("int64_t aic_rt_crypto_secure_eq("));
}

/// Returns the conditional-compilation frames enclosing the first line containing `marker`,
/// as (opening directive, inside `#else` branch) pairs from outermost to innermost.
fn runtime_conditional_frames(source: &str, marker: &str) -> Vec<(String, bool)> {
    let mut stack: Vec<(String, bool)> = Vec::new();
    for line in source.lines() {
        if line.contains(marker) && !line.trim_start().starts_with("//") {
            return stack;
        }
        let directive = line.trim_start();
        if directive.starts_with("#if") {
            stack.push((directive.to_string(), false));
        } else if directive.starts_with("#elif") || directive.starts_with("#else") {
            let frame = stack
                .last_mut()
                .expect("unbalanced #else in runtime source");
            frame.1 = true;
        } else if directive.starts_with("#endif") {
            stack.pop().expect("unbalanced #endif in runtime source");
        }
    }
    panic!("marker `{marker}` not found in runtime source");
}

#[test]
fn runtime_windows_shim_is_active_only_under_win32() {
    let source = runtime_c_source();
    for marker in [
        "#define AIC_RT_WINDOWS_SHARED_RUNTIME 1",
        "typedef INIT_ONCE pthread_once_t;",
        "#define PTHREAD_ONCE_INIT INIT_ONCE_STATIC_INIT",
        "#define S_ISREG(mode)",
        "#define S_ISDIR(mode)",
    ] {
        let frames = runtime_conditional_frames(source, marker);
        assert!(
            frames
                .iter()
                .any(|(directive, _)| directive == "#ifdef _WIN32"),
            "`{marker}` must be guarded by `#ifdef _WIN32`, frames: {frames:?}"
        );
        for (directive, in_else) in &frames {
            let windows_branch = directive == "#ifdef _WIN32" && !in_else;
            let include_guard = directive.starts_with("#ifndef ") && !in_else;
            assert!(
                windows_branch || include_guard,
                "`{marker}` is reachable only through `{directive}` (else branch: {in_else}); \
                 the Windows shim must not be nested under a POSIX branch"
            );
        }
    }

    let posix_frames = runtime_conditional_frames(source, "typedef int aic_rt_socket_t;");
    assert_eq!(
        posix_frames,
        vec![("#ifdef _WIN32".to_string(), true)],
        "POSIX socket typedef must be the `#else` branch of the top-level Windows shim"
    );
}

fn llvm_function_body<'a>(llvm: &'a str, name: &str) -> &'a str {
    let marker = format!("@{name}(");
    let start = llvm
        .lines()
        .scan(0usize, |offset, line| {
            let at = *offset;
            *offset += line.len() + 1;
            Some((at, line))
        })
        .find(|(_, line)| line.starts_with("define ") && line.contains(&marker))
        .map(|(at, _)| at)
        .unwrap_or_else(|| panic!("missing function {name}"));
    let rest = &llvm[start..];
    let end = rest.find("\n}\n").expect("function end");
    &rest[..end]
}

#[test]
fn integer_division_guards_follow_divisor_facts() {
    let src = r#"
fn unknown(a: Int, b: Int) -> Int { a / b }
fn unknown_rem(a: Int, b: Int) -> Int { a % b }
fn nonzero(a: Int, b: Int) -> Int requires b != 0 { a / b }
fn positive(a: Int, b: Int) -> Int requires b > 0 { a / b + a % b }
fn shadowed(a: Int, b: Int) -> Int requires b > 0 { let b = a - a; a / b }
fn literal(a: Int) -> Int { a / 4 + a % 3 }
fn literal_minus_one(a: Int) -> Int { a / -1 }
fn literal_zero(a: Int) -> Int { a / 0 }
fn unsigned(a: UInt32, b: UInt32) -> UInt32 { a / b }
fn small(a: Int8, b: Int8) -> Int8 { a / b }

fn main() -> Int { 0 }
"#;
    let (program, diags) = parse(src, "division_guards.aic");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "division_guards.aic").expect("llvm");
    let llvm = &output.llvm_ir;
    let guards = |name: &str| {
        let body = llvm_function_body(llvm, &format!("aic_{name}"));
        (
            body.matches("\ndiv_zero").count(),
            body.matches("\ndiv_overflow").count(),
            body.matches("select i1").count(),
        )
    };
    // (zero guards, `MIN / -1` panics, `MIN % -1` selects)
    assert_eq!(guards("unknown"), (1, 1, 0));
    assert_eq!(guards("unknown_rem"), (1, 0, 1));
    assert_eq!(guards("nonzero"), (0, 1, 0));
    assert_eq!(guards("positive"), (0, 0, 0));
    assert_eq!(guards("shadowed"), (1, 1, 0));
    assert_eq!(guards("literal"), (0, 0, 0));
    assert_eq!(guards("literal_minus_one"), (0, 1, 0));
    assert_eq!(guards("literal_zero"), (1, 1, 0));
    assert_eq!(guards("unsigned"), (1, 0, 0));
    assert_eq!(guards("small"), (1, 1, 0));

    let small = llvm_function_body(llvm, "aic_small");
    assert!(small.contains("icmp eq i8 "), "small={small}");
    assert!(small.contains(", -128"), "Int8 MIN guard: {small}");
    assert!(llvm.contains("division_by_zero{op:div,type:Int8}: integer division by zero"));
    assert!(llvm.contains("division_by_zero{op:rem,type:Int}: integer remainder by zero"));
    assert!(llvm.contains(
        "integer_overflow{op:div,type:Int}: Int division overflows (-9223372036854775808 / -1)"
    ));
    assert!(llvm.contains("division_by_zero{op:div,type:UInt32}"));
}

#[test]
fn integer_arithmetic_uses_overflow_intrinsics_on_every_width() {
    let widths = [
        ("Int", "i64", "s"),
        ("Int8", "i8", "s"),
        ("Int16", "i16", "s"),
        ("Int32", "i32", "s"),
        ("Int64", "i64", "s"),
        ("Int128", "i128", "s"),
        ("ISize", "i64", "s"),
        ("UInt8", "i8", "u"),
        ("UInt16", "i16", "u"),
        ("UInt32", "i32", "u"),
        ("UInt64", "i64", "u"),
        ("UInt128", "i128", "u"),
        ("USize", "i64", "u"),
    ];
    let mut src = String::new();
    for (idx, (ty, _, _)) in widths.iter().enumerate() {
        src.push_str(&format!(
            "fn add{idx}(a: {ty}, b: {ty}) -> {ty} {{ a + b }}\n\
             fn sub{idx}(a: {ty}, b: {ty}) -> {ty} {{ a - b }}\n\
             fn mul{idx}(a: {ty}, b: {ty}) -> {ty} {{ a * b }}\n"
        ));
    }
    src.push_str("fn neg(a: Int16) -> Int16 { -a }\nfn main() -> Int { 0 }\n");
    let (program, diags) = parse(&src, "overflow_widths.aic");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let lowered = lower_runtime_asserts(&build(&program.expect("program")));
    let output = emit_llvm(&lowered, "overflow_widths.aic").expect("llvm");
    let llvm = &output.llvm_ir;
    for (idx, (ty, llvm_ty, sign)) in widths.iter().enumerate() {
        for (op, noun) in [
            ("add", "addition"),
            ("sub", "subtraction"),
            ("mul", "multiplication"),
        ] {
            let body = llvm_function_body(llvm, &format!("aic_{op}{idx}"));
            let intrinsic = format!("@llvm.{sign}{op}.with.overflow.{llvm_ty}(");
            assert!(body.contains(&intrinsic), "{ty} {op}: {body}");
            assert_eq!(body.matches("\nint_overflow").count(), 1, "{ty} {op}");
            assert!(
                llvm.contains(&format!(
                    "integer_overflow{{op:{op},type:{ty}}}: {ty} {noun} overflows"
                )),
                "{ty} {op} panic message"
            );
            assert!(llvm.contains(&format!("declare {{{llvm_ty}, i1}} {intrinsic}")));
        }
    }
    let neg = llvm_function_body(llvm, "aic_neg");
    assert!(
        neg.contains("@llvm.ssub.with.overflow.i16(i16 0, "),
        "{neg}"
    );
    assert!(llvm.contains("integer_overflow{op:neg,type:Int16}: Int16 negation overflows"));
}

#[test]
fn negated_literals_at_the_minimum_are_constants() {
    let src = r#"
fn min8() -> Int8 { -128i8 }
fn min16() -> Int16 { -32768i16 }
fn min32() -> Int32 { -2147483648i32 }
fn min64() -> Int { -9223372036854775807 - 1 }
fn untyped8() -> Int8 { -128 }
fn neg_var(a: Int8) -> Int8 { -a }
fn main() -> Int { 0 }
"#;
    let (program, diags) = parse(src, "negated_literals.aic");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let lowered = lower_runtime_asserts(&build(&program.expect("program")));
    let output = emit_llvm(&lowered, "negated_literals.aic").expect("llvm");
    let llvm = &output.llvm_ir;
    for (name, constant) in [
        ("aic_min8", "i8 -128"),
        ("aic_min16", "i16 -32768"),
        ("aic_min32", "i32 -2147483648"),
        ("aic_untyped8", " -128"),
    ] {
        let body = llvm_function_body(llvm, name);
        assert!(body.contains(constant), "{name}: {body}");
        assert!(!body.contains("with.overflow"), "{name}: {body}");
        assert!(!body.contains("int_overflow"), "{name}: {body}");
    }
    let var = llvm_function_body(llvm, "aic_neg_var");
    assert!(var.contains("@llvm.ssub.with.overflow.i8(i8 0, "), "{var}");
}

#[test]
fn library_artifacts_get_a_weak_panic_fallback() {
    let ir = "declare void @aic_rt_panic(i8*, i64, i64, i64, i64)\n\
              define i64 @aic_f() {\n  call void @aic_rt_panic(i8* null, i64 0, i64 0, i64 1, i64 2)\n  unreachable\n}\n";
    let unix = add_library_panic_fallback(ir, false);
    assert!(!unix.contains("declare void @aic_rt_panic("), "{unix}");
    assert!(unix.contains(
        "define weak void @aic_rt_panic(i8* %ptr, i64 %len, i64 %cap, i64 %line, i64 %column)"
    ));
    assert!(unix.contains("declare i64 @write(i32, i8*, i64)"));
    assert!(unix.contains("declare void @exit(i32)"));
    assert!(unix.contains("define i64 @aic_f()"));
    let windows = add_library_panic_fallback(ir, true);
    assert!(windows.contains("declare i32 @_write(i32, i8*, i32)"));
    assert!(!windows.contains("@write("));

    // A module that never panics is left alone.
    let quiet = "declare void @aic_rt_panic(i8*, i64, i64, i64, i64)\ndefine i64 @aic_g() {\n  ret i64 0\n}\n";
    assert_eq!(add_library_panic_fallback(quiet, false), quiet);

    // An existing declaration of `exit` is reused, not redeclared.
    let with_exit = format!("{ir}declare void @exit(i32)\n");
    let reused = add_library_panic_fallback(&with_exit, false);
    assert_eq!(
        reused.matches("declare void @exit(i32)").count(),
        1,
        "{reused}"
    );
}

#[test]
fn overflow_checks_are_skipped_only_when_ranges_prove_them_safe() {
    let src = r#"
fn unknown(a: Int, b: Int) -> Int { a * b + 1 }
fn bounded(n: Int) -> Int requires n >= 0 && n <= 1000000 { n * n + n }
fn half_bounded(n: Int) -> Int requires n >= 0 { n + 1 }
fn rebound(n: Int) -> Int requires n >= 0 && n <= 1000 { let n = n * 2; n * n }
fn bytes(a: UInt8, b: UInt8) -> Int { let x = a as Int; let y = b as Int; x * y + 1 }
fn mutable_let(a: UInt8) -> Int { let mut x = a as Int; x = 9223372036854775807; x + 1 }
fn shadowed_let(a: UInt8, b: Int) -> Int { let x = a as Int; let y = { let x = b; x }; x * 2 + y }
fn narrow(a: UInt8, b: UInt8) -> UInt8 { a + b }
fn masked(a: Int) -> Int { (a & 255) * 3 - (a % 10) }
fn literals() -> Int { 2 * 3 + 4 }
fn negated(n: Int) -> Int requires n <= 0 && n >= -100 { -n }
fn negated_unknown(n: Int) -> Int { -n }
fn compound(n: Int) -> Int requires n >= 0 && n <= 10 { let mut x = 0; x += n; x * 2 }
fn compound_param(n: Int) -> Int requires n >= 0 && n <= 10 { let mut acc = n; acc += 1; acc }
fn wide(a: Int128) -> Int128 requires a >= 0 && a <= 10 { a + 1 }

fn main() -> Int { 0 }
"#;
    let (program, diags) = parse(src, "overflow_facts.aic");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let lowered = lower_runtime_asserts(&build(&program.expect("program")));
    let output = emit_llvm(&lowered, "overflow_facts.aic").expect("llvm");
    let llvm = &output.llvm_ir;
    let checks = |name: &str| {
        llvm_function_body(llvm, &format!("aic_{name}"))
            .matches("\nint_overflow")
            .count()
    };
    assert_eq!(checks("unknown"), 2);
    assert_eq!(checks("bounded"), 0);
    assert!(llvm_function_body(llvm, "aic_bounded").contains("mul nsw i64"));
    assert_eq!(checks("half_bounded"), 1);
    assert_eq!(checks("rebound"), 2);
    assert_eq!(checks("bytes"), 0);
    assert_eq!(checks("mutable_let"), 1);
    // The outer `x` keeps its byte range; only `+ y` needs a check.
    assert_eq!(checks("shadowed_let"), 1);
    assert_eq!(checks("narrow"), 1);
    assert_eq!(checks("masked"), 0);
    assert_eq!(checks("literals"), 0);
    assert_eq!(checks("negated"), 0);
    assert_eq!(checks("negated_unknown"), 1);
    // `x` is a mutable local with no range beyond its type; `n` is bounded.
    assert_eq!(checks("compound"), 2);
    // `acc` starts from `n` but is reassigned, so only its type is known.
    assert_eq!(checks("compound_param"), 1);
    assert_eq!(checks("wide"), 1);
}

#[test]
fn every_builtin_intrinsic_lowering_is_dispatched_by_the_generator() {
    let sources = [
        include_str!("mod.rs"),
        include_str!("generator_core.rs"),
        include_str!("generator_collections.rs"),
        include_str!("generator_concurrency.rs"),
        include_str!("generator_control_flow.rs"),
        include_str!("generator_crypto_web.rs"),
        include_str!("generator_fs_env.rs"),
        include_str!("generator_io.rs"),
        include_str!("generator_json_regex.rs"),
        include_str!("generator_net_tls_buffer.rs"),
        include_str!("generator_path_proc.rs"),
        include_str!("generator_string_math.rs"),
    ];
    let table_start = sources[0]
        .find("const BUILTIN_INTRINSIC_LOWERINGS")
        .expect("builtin table");
    let table_end = table_start + sources[0][table_start..].find("];").expect("table end");
    let outside_table: String = sources
        .iter()
        .enumerate()
        .map(|(idx, source)| {
            if idx == 0 {
                format!("{}{}", &source[..table_start], &source[table_end..])
            } else {
                source.to_string()
            }
        })
        .collect();
    for name in super::builtin_intrinsic_lowerings() {
        assert!(
            outside_table.contains(&format!("\"{name}\"")),
            "{name} is listed as a builtin lowering but no generator code dispatches it"
        );
    }
}

/// Capture names `collect_closure_captures_block` finds for each closure bound
/// by a top-level `let` in `main` (marked callee candidates keep their mark).
fn closure_captures_in_main(src: &str) -> Vec<(String, Vec<String>)> {
    let (program, d) = parse(src, "test.aic");
    assert!(d.is_empty(), "{d:#?}");
    let ir = build(&program.expect("program"));
    let main = ir
        .items
        .iter()
        .find_map(|item| match item {
            crate::ir::Item::Function(func) if func.name == "main" => Some(func),
            _ => None,
        })
        .expect("main");
    let known_functions = std::collections::BTreeSet::new();
    main.body
        .stmts
        .iter()
        .filter_map(|stmt| match stmt {
            crate::ir::Stmt::Let { name, expr, .. } => match &expr.kind {
                crate::ir::ExprKind::Closure { params, body, .. } => {
                    let mut scopes = vec![params
                        .iter()
                        .map(|param| param.name.clone())
                        .collect::<std::collections::BTreeSet<_>>()];
                    let mut captures = std::collections::BTreeSet::new();
                    super::collect_closure_captures_block(
                        body,
                        &mut scopes,
                        &mut captures,
                        &known_functions,
                    );
                    Some((name.clone(), captures.into_iter().collect()))
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[test]
fn closure_pattern_bindings_are_not_captures() {
    // #506: names bound by an arm pattern (also from `if let`, nested,
    // tuple, struct and `@` patterns) are locals of the guard and body. A
    // binding named like an outer local shadows it, so the outer local is
    // not captured; a module path root (`map.get`) is only a candidate.
    let src = r#"
struct P { x: Int, y: Int }
fn main() -> Int {
    let g = 7;
    let k = 1;
    let o: Option[Int] = Some(1);
    let t: Option[(Int, P)] = None;
    let shadow = || -> Int { match o { Some(g) if g > k => g, Some(g) => g, None => 0 } };
    let if_let = || -> Int { if let Some(g) = o { g } else { g } };
    let nested = || -> Int { match t { Some((n, P { x, y: yy })) => n + x + yy, None => k } };
    let at = |v: Int| -> Int { match v { whole @ 0..=9 => whole, _ => g } };
    let qualified = || -> Int { map.size(o) };
    0
}
"#;
    let captures = closure_captures_in_main(src);
    let expect = |name: &str, names: &[&str]| {
        let got = captures
            .iter()
            .find(|(closure, _)| closure == name)
            .map(|(_, names)| names.clone())
            .unwrap_or_else(|| panic!("closure {name} missing"));
        let want = names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(got, want, "captures of {name}");
    };
    expect("shadow", &["k", "o"]);
    // The `else` branch reads the outer `g`; the `then` branch reads the
    // binding.
    expect("if_let", &["g", "o"]);
    expect("nested", &["k", "t"]);
    expect("at", &["g"]);
    expect("qualified", &["\u{0}callee:map", "o"]);
}

fn emit_unchecked(src: &str) -> Result<String, Vec<crate::diagnostics::Diagnostic>> {
    let (program, d) = parse(src, "test.aic");
    assert!(d.is_empty(), "{d:#?}");
    let ir = build(&program.expect("program"));
    emit_llvm(&ir, "test.aic").map(|output| output.llvm_ir)
}

#[test]
fn template_literal_lowers_without_std_string_or_vec() {
    // #507: no std module is loaded here, so neither `format` nor `Vec` is
    // declared. The f-string must still lower, bound to an unannotated `let`.
    let src = r#"
fn m(a: String, b: String) -> String {
    let g = f"H {a} {b}";
    g
}
fn main() -> Int { 0 }
"#;
    let llvm = emit_unchecked(src).unwrap_or_else(|diags| panic!("{diags:#?}"));
    let block = find_define_block(&llvm, "@aic_m(");
    let array = block
        .find("alloca [2 x { i8*, i64, i64 }]")
        .unwrap_or_else(|| panic!("argument array missing\n{block}"));
    let call = block
        .find("call void @aic_rt_string_format(")
        .unwrap_or_else(|| panic!("format call missing\n{block}"));
    assert!(array < call, "the argument array lives in the entry block");
    assert!(!block.contains("@aic_rt_vec_of"), "{block}");
}

#[test]
fn let_whose_initializer_fails_silently_reports_e5038_at_the_let() {
    // Without `std.vec` loaded, `aic_vec_of_intrinsic` cannot name its
    // `Vec[String]` result and reports nothing itself (the checker never
    // lets user code call it). The `let` must not lose its binding silently.
    let src = r#"
fn m() -> Int {
    let v = aic_vec_of_intrinsic("x");
    0
}
fn main() -> Int { 0 }
"#;
    let diags = emit_unchecked(src).expect_err("a silent initializer failure must be reported");
    let backstops = diags
        .iter()
        .filter(|diag| diag.code == "E5038")
        .collect::<Vec<_>>();
    assert_eq!(backstops.len(), 1, "{diags:#?}");
    assert!(
        backstops[0].message.contains("`let v`"),
        "{:?}",
        backstops[0].message
    );
    let let_start = src.find("let v").expect("let");
    assert_eq!(backstops[0].spans[0].start, let_start, "{diags:#?}");
}

#[test]
fn let_whose_initializer_reports_its_own_error_gets_no_e5038() {
    // An initializer that already reports why it failed needs no backstop.
    let src = r#"
fn m() -> Int {
    let v = no_such_function(1);
    0
}
fn main() -> Int { 0 }
"#;
    let diags = emit_unchecked(src).expect_err("unknown function");
    assert!(diags.iter().any(|diag| diag.code == "E5012"), "{diags:#?}");
    assert!(!diags.iter().any(|diag| diag.code == "E5038"), "{diags:#?}");
}

#[test]
fn unit_slots_are_one_byte_and_unit_results_stay_void() {
    use super::{
        default_value, llvm_slot_type, llvm_type, slot_default_value, slot_operand, slot_repr,
        LType, StructFieldType, StructLayoutType, Value,
    };

    assert_eq!(llvm_type(&LType::Unit), "void");
    assert_eq!(llvm_slot_type(&LType::Unit), "i8");
    assert_eq!(llvm_slot_type(&LType::Int), "i64");
    assert_eq!(slot_default_value(&LType::Unit), "0");
    assert_eq!(slot_default_value(&LType::Int), "0");

    let unit = Value {
        ty: LType::Unit,
        repr: None,
    };
    assert_eq!(slot_repr(&unit, &LType::Unit), "0");
    assert_eq!(slot_operand(&unit, &LType::Unit), "i8 0");
    let int = Value {
        ty: LType::Int,
        repr: Some("%t1".to_string()),
    };
    assert_eq!(slot_operand(&int, &LType::Int), "i64 %t1");

    let layout = LType::Struct(StructLayoutType {
        drop_cell: false,
        repr: "S".to_string(),
        fields: vec![
            StructFieldType {
                name: "u".to_string(),
                ty: LType::Unit,
            },
            StructFieldType {
                name: "n".to_string(),
                ty: LType::Int,
            },
        ],
    });
    assert_eq!(llvm_type(&layout), "{ i8, i64 }");
    assert_eq!(default_value(&layout), "{ i8 0, i64 0 }");
}

#[test]
fn unit_locals_parameters_fields_and_tuples_use_i8_slots() {
    // #510: `()` in a local, parameter, struct field or tuple element was
    // lowered as `void`, which LLVM allows only as a function result.
    let src = r#"
struct S { u: (), n: Int }
fn take(u: ()) -> Int { 0 }
fn give(u: ()) -> () { u }
fn main() -> Int {
    let u = ();
    let s = S { u: u, n: 1 };
    let t = (s.u, 2);
    let back: () = give(t.0);
    take(back) + s.n + t.1
}
"#;
    let (program, d) = parse(src, "test.aic");
    assert!(d.is_empty(), "{d:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "test.aic").expect("llvm");
    let llvm = &output.llvm_ir;
    assert!(llvm.contains("define i64 @aic_take(i8 %arg0)"), "{llvm}");
    assert!(llvm.contains("define void @aic_give(i8 %arg0)"), "{llvm}");
    let main = find_define_block(llvm, "@aic_main()");
    assert!(main.contains("alloca i8"), "{main}");
    assert!(main.contains("store i8 0, i8* "), "{main}");
    assert!(
        main.contains("insertvalue { i8, i64 } undef, i8 0, 0"),
        "{main}"
    );
    assert!(main.contains("call void @aic_give(i8 0)"), "{main}");
    assert!(main.contains("call i64 @aic_take(i8 0)"), "{main}");
    assert!(!main.contains("void %"), "{main}");
    assert!(!main.contains("alloca void"), "{main}");
}

#[test]
fn debug_runtime_detects_misuse_of_counted_blocks() {
    // The leak-checking runtime must stop at each mistake that generated code
    // or a runtime function could make with a block, and name it.
    let cases = [
        ("aic_rt_retain(p); aic_rt_release(p, NULL); aic_rt_release(p, NULL);", ""),
        ("aic_rt_retain(literal); aic_rt_release(literal, NULL); aic_rt_release(literal, NULL); aic_rt_release(p, NULL);", ""),
        ("aic_rt_release(p, NULL); aic_rt_release(p, NULL);", "use_after_free"),
        ("aic_rt_release(p, NULL); aic_rt_retain(p);", "use_after_free"),
        ("aic_rt_heap_free(p); aic_rt_heap_free(p);", "double_free"),
        ("aic_rt_release(p, NULL); p[3] = 'x'; for (int i = 0; i < 9000; ++i) aic_rt_heap_free(aic_rt_heap_alloc(8));", "write_after_free"),
    ];
    let dir = tempdir().expect("tempdir");
    let runtime = dir.path().join("runtime.c");
    fs::write(&runtime, runtime_c_source()).expect("write runtime");
    let object = dir.path().join("runtime.o");
    let clang = |args: &[&str]| {
        let output = std::process::Command::new("clang")
            .current_dir(dir.path())
            .args(args)
            .output()
            .expect("run clang");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    clang(&[
        "-O0",
        "-w",
        "-DAIC_RT_CHECK_LEAKS=1",
        "-DAIC_RT_TLS_OPENSSL=0",
        "-c",
        "runtime.c",
        "-o",
        "runtime.o",
    ]);
    assert!(object.is_file());

    let mut switch = String::new();
    for (index, (body, _)) in cases.iter().enumerate() {
        switch.push_str(&format!("        case {index}: {{ {body} break; }}\n"));
    }
    fs::write(
        dir.path().join("main.c"),
        format!(
            r#"#include <stdint.h>
#include <stdlib.h>
void* aic_rt_heap_alloc(int64_t size);
void aic_rt_heap_free(void* ptr);
void aic_rt_retain(void* ptr);
void aic_rt_release(void* ptr, void (*contents)(void*));
static struct {{ int64_t count; int64_t meta; char text[8]; }} constant = {{-1, 0, "text"}};
int main(int argc, char** argv) {{
    char* p = aic_rt_heap_alloc(16);
    char* literal = constant.text;
    (void)literal;
    switch (argc > 1 ? atoi(argv[1]) : 0) {{
{switch}    }}
    return 0;
}}
"#
        ),
    )
    .expect("write harness");
    let mut link = vec!["-w", "main.c", "runtime.o", "-o", "harness"];
    if cfg!(windows) {
        link.extend(["-lws2_32", "-lbcrypt"]);
    } else {
        link.extend(["-lm", "-lpthread"]);
    }
    clang(&link);

    for (index, (body, expected)) in cases.iter().enumerate() {
        let output = std::process::Command::new(dir.path().join("harness"))
            .arg(index.to_string())
            .output()
            .expect("run harness");
        let stderr = String::from_utf8_lossy(&output.stderr);
        if expected.is_empty() {
            assert!(
                output.status.success() && stderr.is_empty(),
                "{body}: {stderr}"
            );
        } else {
            assert!(
                !output.status.success() && stderr.contains(expected),
                "{body}: expected {expected}, got {stderr}"
            );
        }
    }
}
