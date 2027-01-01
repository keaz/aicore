use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use sha2::{Digest, Sha256};
use tempfile::tempdir;

use crate::{
    contracts::lower_runtime_asserts,
    diagnostics::Diagnostic,
    driver::{has_errors, run_frontend, run_frontend_with_sources, FrontendOutput},
    ir,
    ir_builder::build,
    parser::parse,
};

use super::{
    add_function_attribute, add_library_panic_fallback, emit_llvm_with_options,
    ensure_supported_toolchain, ensure_supported_toolchain_with_pin, normalize_macos_uuid,
    parse_llvm_major, rewrite_wasm_entry_wrapper, runtime_c_source, runtime_compile_flags,
    target_is_linux, target_is_wasm, CodegenOptions, CodegenOutput, CompileOptions, EnumStorage,
    FunctionSet, OptimizationLevel, RuntimeInstrumentationOptions, ToolchainInfo,
};

/// Most programs here have no `main`, or functions that it does not call.
const ALL_FUNCTIONS: CodegenOptions = CodegenOptions {
    debug_info: false,
    debug_variables: false,
    functions: FunctionSet::All,
    enums: EnumStorage::Pointers64,
};

fn emit_llvm(program: &ir::Program, file: &str) -> Result<CodegenOutput, Vec<Diagnostic>> {
    emit_llvm_with_options(program, file, ALL_FUNCTIONS)
}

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
    let (program, d) = parse(src, "test.liy");
    assert!(d.is_empty());
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "test.liy").expect("llvm");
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
    let (program, d) = parse(src, "test.liy");
    assert!(d.is_empty(), "{d:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "test.liy").expect("llvm");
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
    let (program, d) = parse(src, "test.liy");
    assert!(d.is_empty(), "{d:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let Err(diagnostics) = emit_llvm(&lowered, "test.liy") else {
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
    let (program, diags) = parse(src, "fixed_width_ops.liy");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "fixed_width_ops.liy").expect("llvm");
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
    let (program, diags) = parse(src, "extern_fixed_width.liy");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "extern_fixed_width.liy").expect("llvm");
    assert!(output.llvm_ir.contains("declare i16 @c_add_u16(i16, i16)"));
    assert!(output.llvm_ir.contains("declare i8 @c_neg_i8(i8)"));
}

#[test]
fn entry_wrapper_casts_fixed_width_main_returns_to_i32() {
    let src = r#"
fn main() -> UInt8 { 7 }
"#;
    let (program, diags) = parse(src, "main_u8_return.liy");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "main_u8_return.liy").expect("llvm");
    assert!(output.llvm_ir.contains("define i8 @aic_main()"));
    assert!(output.llvm_ir.contains("zext i8"));
    assert!(output.llvm_ir.contains("ret i32"));
}

#[test]
fn struct_literal_fields_provide_builtin_type_hints_without_outer_expected_layout() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("struct_holder.liy");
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

    let lowered = front.lowered();
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");
    assert!(output.llvm_ir.contains("define i64 @aic_main()"));
}

/// Most programs compare no struct, so its functions must not cost them
/// compile time.
#[test]
fn core_functions_exist_only_when_used() {
    let llvm = |body: &str| {
        let src = format!("struct P {{ x: Int, name: String }}\n\nfn main() -> Int {{ {body} }}\n");
        let (program, diagnostics) = parse(&src, "core_functions.liy");
        assert!(diagnostics.is_empty(), "diagnostics={diagnostics:#?}");
        let lowered = lower_runtime_asserts(&build(&program.expect("program")));
        let output = emit_llvm(&lowered, "core_functions.liy").expect("llvm");
        output.llvm_ir
    };
    let unused = llvm("let p = P { x: 1, name: \"a\" }; if p.name == \"a\" { p.x } else { 0 }");
    for name in ["@aic_eq_", "@aic_cmp_", "@aic_hash_", "@aic_debug_"] {
        assert!(!unused.contains(name), "{name} in\n{unused}");
    }
    let twice = llvm("let p = P { x: 1, name: \"a\" }; if p == p && !(p != p) { 1 } else { 0 }");
    assert_eq!(twice.matches("define internal i1 @aic_eq_").count(), 1);
}

/// Nobody can choose keys with one hash when all parts of a key get the seed of the
/// maps. An `impl Hash` gives the hash that everybody knows.
#[test]
fn a_derived_hash_has_the_seed_of_the_maps() {
    let llvm = |hash: &str| {
        checked_llvm(&format!(
            "import std.map; import std.traits; {hash}
            fn main() -> Int {{ map.size(map.insert(map.new_map(), Id(\"a\"), 1)) }}"
        ))
    };
    let derived = llvm("#[derive(Hash)] struct Id(String);");
    assert!(derived.contains("call i64 @aic_rt_map_text_hash("));
    assert!(!derived.contains("call i64 @aic_rt_string_hash("));
    let written =
        llvm("struct Id(String); impl Hash[Id] { fn hash(self: Id) -> UInt64 { self.0.hash() } }");
    assert!(written.contains("call i64 @aic_rt_string_hash("));
}

/// The LLVM IR of `source` with the callees that the checker chose.
fn checked_llvm(source: &str) -> String {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    fs::write(&file, source).expect("write source");
    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = lower_runtime_asserts(&front.ir);
    emit_llvm(&lowered, "main.liy").expect("llvm").llvm_ir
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
    let llvm_ir = checked_llvm(src);
    assert!(
        llvm_ir.contains("musttail call i64 @aic_fib_tail(i64"),
        "llvm missing musttail for fibonacci self recursion:\n{}",
        llvm_ir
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
    let llvm_ir = checked_llvm(src);
    assert!(
        llvm_ir.contains("musttail call i64 @aic_fib_tail(i64"),
        "llvm missing musttail for tail-expression fibonacci:\n{}",
        llvm_ir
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
    let llvm_ir = checked_llvm(src);
    assert!(
        llvm_ir.contains("musttail call i1 @aic_is_odd(i64"),
        "llvm missing musttail for even->odd:\n{}",
        llvm_ir
    );
    assert!(
        llvm_ir.contains("musttail call i1 @aic_is_even(i64"),
        "llvm missing musttail for odd->even:\n{}",
        llvm_ir
    );
}

#[test]
fn borrowed_arguments_are_not_counted() {
    let src = r#"
import std.string;

fn text_size(text: String) -> Int { len(text) }

fn count_down(text: String, n: Int, total: Int) -> Int {
    if n == 0 { total } else { count_down(text, n - 1, total + text_size(text)) }
}

fn measure(text: String) -> Int {
    let mut total = 0;
    for i in 0..10 { total = total + text_size(text); };
    total + count_down(text, 10, 0)
}

fn main() -> Int { measure(f"text {1}") }
"#;
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("borrowed.liy");
    fs::write(&file, src).expect("write source");
    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let output = emit_llvm(&front.lowered(), "borrowed.liy").expect("llvm");
    for name in ["@aic_text_size(", "@aic_count_down(", "@aic_measure("] {
        let block = find_define_block(&output.llvm_ir, name);
        assert!(
            !block.contains("retain") && !block.contains("release"),
            "{name} counts references:\n{block}"
        );
    }
    let count_down = find_define_block(&output.llvm_ir, "@aic_count_down(");
    assert!(
        count_down.contains("musttail call i64 @aic_count_down("),
        "{count_down}"
    );

    // The reference build of the memory gates counts every copy.
    let mut lowered = front.lowered();
    lowered.ownership.count_every_copy();
    let output = emit_llvm(&lowered, "borrowed.liy").expect("llvm");
    for name in ["@aic_text_size(", "@aic_count_down(", "@aic_measure("] {
        let block = find_define_block(&output.llvm_ir, name);
        assert!(
            block.contains("release"),
            "{name} releases nothing:\n{block}"
        );
    }
    let measure = find_define_block(&output.llvm_ir, "@aic_measure(");
    assert!(measure.contains("retain"), "{measure}");
}

#[test]
fn json_values_leave_their_temporaries_without_a_share() {
    let src = r#"
import std.json;
import std.string;

enum Contact { Nobody, Mail(String) }
struct Address { street: String, city: Option[String] }
struct Person { name: String, home: Address, contact: Contact }

fn to_json(person: Person) -> Result[JsonValue, JsonError] {
    json.encode(person)
}

fn from_json(value: JsonValue) -> Result[Person, JsonError] {
    let marker: Option[Person] = None();
    json.decode_with(value, marker)
}
"#;
    let llvm = llvm_of(src);
    for (name, helper) in [
        ("@aic_to_json(", "@aic_json_encode_"),
        ("@aic_from_json(", "@aic_json_decode_"),
    ] {
        let block = find_define_block(&llvm, name);
        assert!(block.contains(helper), "{name}:\n{block}");
        assert!(!block.contains("retain"), "{name} shares:\n{block}");
    }
    let mut helpers = 0;
    for block in llvm.split("\ndefine internal i64 @aic_json_").skip(1) {
        let block = block.split("\n}\n").next().unwrap_or(block);
        assert!(!block.contains("retain"), "shares:\n{block}");
        helpers += 1;
    }
    // One for each call, and one for each struct and enum, in both directions.
    assert!(helpers >= 10, "{llvm}");
}

#[test]
fn a_for_loop_that_only_reads_does_not_count() {
    let src = r#"
import std.string;
import std.vec;

struct User { name: String, tags: Vec[String] }

fn total(users: Vec[User]) -> Int {
    let mut sum = 0;
    for user in users {
        let name = user.name;
        sum = sum + len(name);
        for tag in user.tags { sum = sum + len(tag); };
    };
    sum
}

fn main() -> Int { total([User { name: f"user {1}", tags: [f"tag {1}"] }]) }
"#;
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("loops.liy");
    fs::write(&file, src).expect("write source");
    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let output = emit_llvm(&front.lowered(), "loops.liy").expect("llvm");
    let total = find_define_block(&output.llvm_ir, "@aic_total(");
    assert!(
        !total.contains("retain") && !total.contains("release"),
        "the loop counts references:\n{total}"
    );
}

#[test]
fn a_direct_character_loop_needs_no_vector() {
    let code = emit_checked(
        r#"
import std.char;
import std.iterator;
import std.vec;

fn direct(text: String) -> Int {
    let mut count = 0;
    for _ in char.chars(text) { count += 1; };
    count
}
fn letters(text: String) -> Vec[Char] { char.chars(text) }
fn forwarded(text: String) -> Int {
    for letter in letters(text) { return char.char_to_int(letter); };
    0
}
fn named(text: String) -> Int {
    let list = char.chars(text);
    let mut count = 0;
    for _ in list { count += 1; };
    count
}
fn indexed(text: String) -> Int { char.char_to_int(char.chars(text)[0]) }
fn pipeline(text: String) -> Int {
    let mut count = 0;
    for _ in char.chars(text).iter().take(2) { count += 1; };
    count
}
fn main() -> Int {
    let text = f"ab{3}";
    direct(text) + forwarded(text) + named(text) + indexed(text) + pipeline(text)
}
"#,
    );
    for (function, streams) in [
        ("direct", true),
        ("forwarded", true),
        ("named", false),
        ("indexed", false),
        ("pipeline", false),
    ] {
        let body = find_define_block(&code, &format!("@aic_{function}("));
        assert_eq!(
            body.contains("@aic_rt_char_next("),
            streams,
            "{function}:\n{body}"
        );
        assert_eq!(
            body.contains("@aic_rt_char_chars("),
            !streams,
            "{function}:\n{body}"
        );
    }
}

/// A loop over `string.split` makes one part in each turn (#704). Everything else that a
/// program does with the parts needs the list.
#[test]
fn a_loop_over_the_parts_of_a_text_makes_no_list() {
    let code = emit_checked(
        r#"
import std.iterator;
import std.string;
import std.vec;

fn read(text: String) -> Int {
    let mut sum = 0;
    for part in string.split(text, ",") { sum += string.len(part); };
    sum
}
fn method(text: String) -> Int {
    let mut count = 0;
    for _ in text.split(",") { count += 1; };
    count
}
fn keep(text: String) -> Vec[String] {
    let mut kept: Vec[String] = vec.new_vec();
    for part in string.split(text, ",") { kept = vec.push(kept, part); };
    kept
}

fn list_with_name(text: String) -> Int {
    let parts = string.split(text, ",");
    let mut sum = 0;
    for part in parts { sum += string.len(part); };
    sum
}
fn list_with_index(text: String) -> Int { string.len(string.split(text, ",")[0]) }
fn list_with_iterator(text: String) -> Int {
    let mut sum = 0;
    for size in string.split(text, ",").iter().map(|part: String| -> Int { string.len(part) }) { sum += size; };
    sum
}
fn returned(text: String) -> Vec[String] { string.split(text, ",") }

fn main() -> Int {
    let text = f"a,{1}";
    read(text) + method(text) + vec.vec_len(keep(text)) + list_with_name(text) + list_with_index(text)
        + list_with_iterator(text) + vec.vec_len(returned(text))
}
"#,
    );
    for (function, has_list) in [
        ("read", false),
        ("method", false),
        ("keep", false),
        ("list_with_name", true),
        ("list_with_index", true),
        ("list_with_iterator", true),
        ("returned", true),
    ] {
        let body = find_define_block(&code, &format!("@aic_{function}("));
        let makes_list = body.contains("@aic_rt_string_split(");
        let makes_parts = body.contains("@aic_rt_string_next_part(");
        assert_eq!(
            (makes_list, makes_parts),
            (has_list, !has_list),
            "{function}:\n{body}"
        );
    }
}

/// The code of a program that passes `liyana check`.
fn emit_checked(src: &str) -> String {
    emit_checked_with(src, ALL_FUNCTIONS)
}

fn emit_checked_with(src: &str, options: CodegenOptions) -> String {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    fs::write(&file, src).expect("write source");
    let front = run_frontend(&file).expect("frontend");
    let errors = &front.diagnostics;
    assert!(!has_errors(errors), "diagnostics={errors:#?}");
    // Debug information needs the lines of the file.
    let name = match options.debug_info {
        true => file.to_str().expect("path"),
        false => "main.liy",
    };
    let output = emit_llvm_with_options(&front.lowered(), name, options).expect("llvm");
    output.llvm_ir
}

#[test]
fn only_a_local_trait_receiver_used_once_can_borrow_its_box() {
    let llvm = emit_checked(include_str!("../../tests/support/trait_receivers.liy"));
    for name in ["immediate", "tail_receiver", "default_body"] {
        let body = function_body(&llvm, &format!("aic_{name}"));
        assert!(!body.contains("@aic_rt_box_alloc("), "{name}: {body}");
        assert!(body.contains("@aic_dyn_vtable_"), "{name}: {body}");
        assert!(body.contains("i64 -1, 0"), "{name}: {body}");
        assert!(
            !body.contains("@aic_mem_release_ordered("),
            "{name}: {body}"
        );
    }
    for name in [
        "returned",
        "upcast",
        "alias",
        "captured",
        "stored",
        "reassigned",
        "nested",
        "counted",
    ] {
        let body = function_body(&llvm, &format!("aic_{name}"));
        assert!(body.contains("@aic_rt_box_alloc("), "{name}: {body}");
    }
    // The method runs in the poll function. The constructor allocates the frame itself.
    let poll = function_body(&llvm, "aic_delayed")
        .split_whitespace()
        .find(|word| word.starts_with("@__aic_async_poll_"))
        .expect("the poll function");
    let body = function_body(&llvm, &poll[1..]);
    assert!(body.contains("@aic_dyn_vtable_") && body.contains("@aic_rt_box_alloc("));
}

#[test]
fn a_closure_transfer_tests_every_environment_in_the_value_it_takes() {
    for width in [1, 4, 5] {
        let fields = (0..width)
            .map(|i| format!("f{i}: Fn(Int) -> Int"))
            .collect::<Vec<_>>()
            .join(", ");
        let values = (0..width)
            .map(|i| format!("f{i}: |x: Int| -> Int {{ x + n }}"))
            .collect::<Vec<_>>()
            .join(", ");
        let llvm = emit_checked(&format!(
            r#"
struct Plan {{ {fields} }}
fn pass[T](x: T) -> T {{ x }}
fn make(n: Int) -> Plan {{ Plan {{ {values} }} }}
fn main() -> Int {{
    let p = make(3);
    let q = pass(p);
    q.f0(4) - 7
}}
"#
        ));
        let body = find_define_block(&llvm, "@aic_mem_closure_take_");
        assert_eq!(body.matches(" = load ").count(), 1, "{body}");
        assert_eq!(
            body.matches("@aic_mem_closure_can_end(").count(),
            width,
            "{body}"
        );
        assert_eq!(body.matches(" = and i1 ").count(), width - 1, "{body}");
        assert_eq!(body.contains(" alwaysinline "), width <= 4, "{body}");
    }
}

#[test]
fn a_for_loop_that_only_leaves_with_an_item_moves_no_other_item() {
    let src = r#"
import std.vec;

struct User { name: String, tags: Vec[String] }

fn returned(users: Vec[User], name: String) -> Option[User] {
    for user in users { if user.name == name { return Some(user); }; };
    None()
}

fn broken(users: Vec[User], name: String) -> User {
    let mut found = User { name: "none", tags: [] };
    for user in users { if user.name == name { found = user; break; }; };
    found
}

fn goes_on(users: Vec[User], name: String) -> Vec[User] {
    let mut found: Vec[User] = [];
    for user in users { if user.name == name { found = found.push(user); }; };
    found
}

fn users() -> Vec[User] { [User { name: f"user {1}", tags: [] }] }

fn main() -> Int {
    let one = returned(users(), "a").is_some();
    broken(users(), "a").tags.len + goes_on(users(), "a").len + if one { 1 } else { 0 }
}
"#;
    let llvm = emit_checked(src);
    for (name, moves) in [("returned", false), ("broken", false), ("goes_on", true)] {
        let block = find_define_block(&llvm, &format!("@aic_{name}("));
        // None of the three needs the general iterator. The continuing
        // loop checks the buffer once, then takes or copies each slot.
        assert!(!block.contains("next_SUser"), "{name}:\n{block}");
        assert_eq!(
            block.matches("@aic_mem_vec_drain_").count(),
            usize::from(moves),
            "{name}:\n{block}"
        );
        assert_eq!(
            block.contains("@aic_mem_box_take_"),
            moves,
            "{name}:\n{block}"
        );
    }
}

#[test]
fn a_list_literal_asks_for_the_room_of_all_its_elements() {
    let src = r#"
import std.vec;

fn numbers(n: Int) -> Vec[Int] { [n, n + 1, n + 2, n + 3, n + 4] }
fn nested(n: Int) -> Vec[Vec[Int]] { [[n, n], [n], [], [n, n, n]] }
fn written_out(n: Int) -> Vec[Int] { vec.push(vec.vec_of(n), n) }

fn main() -> Int { numbers(1).len + nested(1).len + written_out(1).len }
"#;
    let llvm = emit_checked(src);
    for (name, rooms) in [
        ("numbers", vec!["5"]),
        ("nested", vec!["4", "2", "1", "3"]),
        ("written_out", vec!["1"]),
    ] {
        let block = find_define_block(&llvm, &format!("@aic_{name}("));
        let mut found: Vec<_> = block
            .split("call void @aic_rt_vec_of(")
            .skip(1)
            .map(|call| call.split(", ").nth(2).unwrap_or(call))
            .collect();
        let mut rooms: Vec<_> = rooms.iter().map(|room| format!("i64 {room}")).collect();
        found.sort_unstable();
        rooms.sort_unstable();
        assert_eq!(found, rooms, "{name}:\n{block}");
    }
}

#[test]
fn sums_over_lists_and_trees_of_boxes_do_not_count() {
    let src = r#"
import std.box;

enum List { Nil, Cons(Int, Box[List]) }
enum Tree { Leaf, Node(Box[Tree], Int, Box[Tree]) }

fn total(list: List, start: Int) -> Int {
    match list {
        Nil => start,
        Cons(value, rest) => total(*rest, start + value),
    }
}

fn sum(tree: Tree) -> Int {
    match tree {
        Leaf => 0,
        Node(left, value, right) if value == 0 => sum(*left) + sum(*right),
        Node(left, value, right) => sum(*left) + value + sum(*right),
    }
}

fn main() -> Int {
    total(Cons(1, box.new_box(Nil())), 0) + sum(Node(box.new_box(Leaf()), 1, box.new_box(Leaf())))
}
"#;
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("tree.liy");
    fs::write(&file, src).expect("write source");
    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let output = emit_llvm(&front.lowered(), "tree.liy").expect("llvm");
    let total = find_define_block(&output.llvm_ir, "@aic_total(");
    assert!(total.contains("musttail call"), "{total}");
    let sum = find_define_block(&output.llvm_ir, "@aic_sum(");
    for body in [total, sum] {
        assert!(
            !body.contains("retain") && !body.contains("release"),
            "a function that only reads counts references:\n{body}"
        );
    }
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
    let (program, diags) = parse(src, "tail_non_tail.liy");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "tail_non_tail.liy").expect("llvm");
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
    let options = RuntimeInstrumentationOptions {
        check_leaks: true,
        asan: true,
        ..RuntimeInstrumentationOptions::default()
    };
    let flags = runtime_compile_flags(options, true);
    assert!(flags.contains(&"-DAIC_RT_CHECK_LEAKS=1"));
    assert!(flags.contains(&"-fsanitize=address"));
    assert!(flags.contains(&"-fno-omit-frame-pointer"));
}

#[test]
fn only_the_system_allocator_leaves_out_the_one_for_small_blocks() {
    for system_allocator in [false, true] {
        let options = RuntimeInstrumentationOptions {
            system_allocator,
            ..RuntimeInstrumentationOptions::default()
        };
        let flags = runtime_compile_flags(options, true);
        assert_eq!(
            flags.contains(&"-DAIC_RT_SMALL_BLOCKS=1"),
            !system_allocator
        );
    }
}

#[test]
fn runtime_compile_flags_include_the_thread_sanitizer() {
    let options = RuntimeInstrumentationOptions {
        tsan: true,
        ..RuntimeInstrumentationOptions::default()
    };
    let flags = runtime_compile_flags(options, false);
    // The runtime itself leaves its allocator out of a build with a sanitizer.
    assert_eq!(
        flags,
        [
            "-DAIC_RT_SMALL_BLOCKS=1",
            "-fsanitize=thread",
            "-fno-omit-frame-pointer"
        ]
    );
}

#[test]
fn sanitizers_check_every_function_that_the_program_defines() {
    // Clang instruments only functions with the attribute.
    let llvm = concat!(
        "declare void @other(i64)\n",
        "define internal i64 @plain(i64 %arg0) {\n",
        "  ret i64 %arg0\n",
        "}\n",
        "define i64 @debug(i8* (i8*)* %arg0) !dbg !4 {\n",
        "  ret i64 0\n",
        "}\n",
    );
    let checked = add_function_attribute(llvm, "sanitize_thread");
    assert!(checked.contains("declare void @other(i64)\n"), "{checked}");
    assert!(
        checked.contains("@plain(i64 %arg0) sanitize_thread {\n"),
        "{checked}"
    );
    assert!(
        checked.contains("@debug(i8* (i8*)* %arg0) sanitize_thread !dbg !4 {\n"),
        "{checked}"
    );
}

#[test]
fn an_optimization_level_has_one_text() {
    for level in [
        OptimizationLevel::O0,
        OptimizationLevel::O1,
        OptimizationLevel::O2,
        OptimizationLevel::O3,
    ] {
        let text = level.as_str();
        for form in [text, &text[1..], &text.to_lowercase(), &format!(" {text} ")] {
            assert_eq!(form.parse(), Ok(level), "{form}");
        }
        // The reports and the replay files have the same text.
        assert_eq!(serde_json::to_value(level).expect("JSON"), text);
    }
    for wrong in ["", "O", "4", "-1", "s", "O11"] {
        let error = wrong.parse::<OptimizationLevel>().expect_err(wrong);
        assert!(error.contains(&format!("`{wrong}`")), "{error}");
    }
}

#[test]
fn optimization_levels_map_to_expected_clang_flags() {
    assert_eq!(OptimizationLevel::O0.clang_flag(), "-O0");
    assert_eq!(OptimizationLevel::O1.clang_flag(), "-O1");
    assert_eq!(OptimizationLevel::O2.clang_flag(), "-O2");
    assert_eq!(OptimizationLevel::O3.clang_flag(), "-O3");
}

#[test]
fn compile_options_default_to_a_debug_build() {
    let level = CompileOptions::default().opt_level;
    assert_eq!(level, OptimizationLevel::Debug);
    assert_eq!(level.of_observed_program(), OptimizationLevel::O0);
    let chosen = OptimizationLevel::O2;
    assert_eq!(chosen.of_observed_program(), chosen);
    // It is no value for the option.
    assert!(level.as_str().parse::<OptimizationLevel>().is_err());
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
    let (program, diags) = parse(src, "layout.liy");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "layout.liy").expect("llvm");
    assert!(output.llvm_ir.contains(" = type { i8, { i64, i64 } }\n"));
    assert!(output.llvm_ir.contains("switch i32"));
}

#[test]
fn monomorphized_generic_symbols_are_deduped_and_stable() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("generic.liy");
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

    let lowered = front.lowered();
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
    let file = dir.path().join("determinism_100x.liy");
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
    let lowered = front.lowered();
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
    let file = dir.path().join("lexical_drop_order.liy");
    fs::write(
        &file,
        r#"
fn main() -> Int {
let mut outer = "outer";
let fixed = "nobody counts a literal";
let mut inner = "inner";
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
    let lowered = front.lowered();
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");
    let main_block = function_block(&output.llvm_ir, "aic_main");
    let locals = slots_of_type(main_block, "{ i8*, i64, i64 }");
    let [outer, _, inner] = locals[..] else {
        panic!("expected three locals\nllvm={}", output.llvm_ir);
    };

    // Each release loads the local, takes the block pointer out of it and
    // hands it to the function that gives up one reference.
    let lines: Vec<&str> = main_block.lines().map(str::trim).collect();
    let released: Vec<&str> = lines
        .windows(3)
        .filter(|window| window[2].starts_with("call void @aic_mem_release(i8* "))
        .filter_map(|window| window[0].split_once(", { i8*, i64, i64 }* %"))
        .map(|(_, slot)| slot)
        .collect();
    assert_eq!(
        released,
        [inner, outer],
        "expected one release per local that can change, last local first\nllvm={}",
        output.llvm_ir
    );

    // Generated code changes counts itself, except when the runtime checks
    // each block.
    let counts = |llvm: &str, inline: bool| {
        llvm.contains(&format!(
            "@aic_mem_inline_counts = internal constant i1 {inline}"
        ))
    };
    assert!(counts(&output.llvm_ir, true));
    let checked = super::generator_memory::count_in_runtime(&output.llvm_ir);
    assert!(counts(&checked, false) && !counts(&checked, true));
}

/// The body of the function `name` in the module.
fn function_body<'a>(llvm: &'a str, name: &str) -> &'a str {
    let start = llvm
        .match_indices("\ndefine ")
        .map(|(start, _)| start + 1)
        .find(|start| {
            let header = llvm[*start..].lines().next().unwrap_or_default();
            header.contains(&format!("@{name}("))
        })
        .unwrap_or_else(|| panic!("no function {name}\nllvm={llvm}"));
    let end = llvm[start..].find("\n}").expect("end of the function");
    &llvm[start..start + end]
}

/// The runtime functions that close the handles `body` releases, in order.
/// Releases go through generated functions, which this follows.
fn closed_handles(llvm: &str, body: &str) -> Vec<String> {
    let mut closed = Vec::new();
    for line in body.lines() {
        if let Some((_, call)) = line.split_once("call void @aic_mem_release_") {
            let id = call.split('(').next().expect("function name");
            let glue = function_body(llvm, &format!("aic_mem_release_{id}"));
            closed.extend(closed_handles(llvm, glue));
        } else if line.contains("call void @aic_rt_handle_release(") {
            let (_, close_fn) = line.rsplit_once('@').expect("close function");
            closed.push(close_fn.trim_end_matches(')').to_string());
        }
    }
    closed
}

/// The front end for a program that can `import std.probe;`, which makes handles out of
/// numbers. Only a module of `std` can do that, so it gets a file there that no disk has.
fn frontend_with_probe(file: &std::path::Path) -> FrontendOutput {
    let std = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("std");
    let std = std.canonicalize().expect("path of std");
    let probe = include_str!("../../tests/support/probe.liy").to_string();
    let sources = [(std.join("probe.liy"), probe)].into();
    run_frontend_with_sources(file, Default::default(), &sources).expect("frontend")
}

fn llvm_of(src: &str) -> String {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("handles.liy");
    fs::write(&file, src).expect("write source");
    let front = frontend_with_probe(&file);
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = front.lowered();
    emit_llvm(&lowered, &file.to_string_lossy())
        .expect("llvm")
        .llvm_ir
}

/// Every way out of `body` closes exactly the handles `expected`.
fn assert_every_return_closes(llvm: &str, body: &str, expected: &[&str]) {
    let mut exits: Vec<&str> = body.split("\n  ret ").collect();
    exits.pop();
    assert!(!exits.is_empty(), "no return in\n{body}");
    for exit in exits {
        // The code after an earlier return starts with its own block.
        assert_eq!(closed_handles(llvm, exit), expected, "function:\n{body}");
    }
}

#[test]
fn handles_are_closed_in_reverse_lexical_order() {
    let llvm = llvm_of(
        r#"
import std.fs;
import std.probe;

fn main() -> Int {
let first = file_of(1);
let second = file_of(2);
if first.id() == 1 && second.id() == 2 { 0 } else { 1 }
}
"#,
    );
    let body = function_body(&llvm, "aic_main");
    // The slots of the two locals, in the order of their first store.
    let slots = |marker: &str| -> Vec<String> {
        body.lines()
            .filter(|line| line.contains(marker))
            .filter_map(|line| line.rsplit_once("{ i64 }* "))
            .map(|(_, slot)| slot.trim().to_string())
            .collect()
    };
    let stored = slots("  store { i64 } %");
    let lines: Vec<&str> = body.lines().collect();
    let released: Vec<String> = lines
        .windows(2)
        .filter(|pair| pair[1].contains("call void @aic_mem_release_"))
        .filter_map(|pair| pair[0].rsplit_once("{ i64 }* "))
        .map(|(_, slot)| slot.trim().to_string())
        .collect();
    let locals: Vec<String> = stored
        .into_iter()
        .filter(|slot| released.contains(slot))
        .collect();
    assert_eq!(locals.len(), 2, "function:\n{body}");
    assert_eq!(
        released,
        locals.into_iter().rev().collect::<Vec<_>>(),
        "function:\n{body}"
    );
}

#[test]
fn a_handle_is_closed_before_an_early_return() {
    let llvm = llvm_of(
        r#"
import std.fs;
import std.probe;

fn helper() -> () {
let file = file_of(3);
if file.id() == 3 {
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
    );
    let body = function_body(&llvm, "aic_helper");
    assert_every_return_closes(&llvm, body, &["aic_rt_fs_file_close"]);
}

#[test]
fn a_handle_is_closed_before_a_question_mark_returns() {
    let llvm = llvm_of(
        r#"
import std.fs;
import std.probe;

fn helper() -> Result[Int, FsError] effects { fs } capabilities { fs } {
let file = file_of(3);
read_text("")?;
if file.id() == 3 {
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
    );
    let body = function_body(&llvm, "aic_helper");
    assert_every_return_closes(&llvm, body, &["aic_rt_fs_file_close"]);
}

#[test]
fn each_kind_of_handle_is_closed_by_its_last_owner_only() {
    let llvm = llvm_of(
        r#"
import std.fs;
import std.concurrent;
import std.probe;

fn make_file() -> FileHandle {
let file = file_of(1);
file
}

fn make_flag() -> AtomicInt {
let flag = atomic_of(2);
flag
}

fn make_mutex() -> IntMutex {
let mutex = int_mutex_of(3);
mutex
}

fn main() -> Int {
let file = make_file();
let flag = make_flag();
let mutex = make_mutex();
if file.id() + flag.id() + mutex.id() == 6 { 0 } else { 1 }
}
"#,
    );
    for maker in ["aic_make_file", "aic_make_flag", "aic_make_mutex"] {
        let body = function_body(&llvm, maker);
        assert!(closed_handles(&llvm, body).is_empty(), "{maker}:\n{body}");
    }
    assert_eq!(
        closed_handles(&llvm, function_body(&llvm, "aic_main")),
        [
            "aic_rt_conc_mutex_close",
            "aic_rt_conc_atomic_int_end",
            "aic_rt_fs_file_close"
        ]
    );
}

#[test]
fn collection_and_stream_handles_are_closed_in_reverse_order() {
    let llvm = llvm_of(
        r#"
import std.map;
import std.probe;
import std.set;
import std.io;
import std.net;
import std.proc;
import std.tls;

fn main() -> Int {
let map: Map[Int, Int] = map_of(11);
let set: Set[Int] = set_of(map_of(22));
let reader = TcpReader { stream: stream_of(33), max_bytes: 64, timeout_ms: 10 };
let tls = tls_of(44);
let listener = listener_of(55);
let socket = udp_of(66);
let process = process_of(77);
if map.id() + set_size(set) + reader.stream.id() + tls.id() == 88 &&
    listener.id() + socket.id() + process.id() == 198 { 0 } else { 1 }
}
"#,
    );
    assert_eq!(
        closed_handles(&llvm, function_body(&llvm, "aic_main")),
        [
            "aic_rt_proc_close",
            "aic_rt_net_udp_close",
            "aic_rt_net_tcp_close",
            "aic_rt_tls_close",
            "aic_rt_net_tcp_close",
            "aic_rt_map_close",
            "aic_rt_map_close"
        ]
    );
}

#[test]
fn a_returned_map_or_set_is_not_closed_by_the_function() {
    let llvm = llvm_of(
        r#"
import std.map;
import std.probe;
import std.set;

fn make_map() -> Map[Int, Int] {
let map: Map[Int, Int] = map_of(1);
map
}

fn make_set() -> Set[Int] {
let set: Set[Int] = set_of(map_of(2));
set
}

fn main() -> Int {
let map = make_map();
let set = make_set();
if map.id() + set_size(set) == 1 { 0 } else { 1 }
}
"#,
    );
    for maker in ["aic_make_map", "aic_make_set"] {
        let body = function_body(&llvm, maker);
        assert!(closed_handles(&llvm, body).is_empty(), "{maker}:\n{body}");
    }
    assert_eq!(
        closed_handles(&llvm, function_body(&llvm, "aic_main")),
        ["aic_rt_map_close", "aic_rt_map_close"]
    );
}

#[test]
fn trait_drop_releases_are_lifo_and_drop_runs_for_the_owner() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("trait_drop_lifo_and_moves.liy");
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
    let lowered = front.lowered();
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");
    let probe = "{ i64, i64 }";

    // The value moves out of the local, which is then empty: `make_probe` has
    // nothing to release, and no copy to count.
    let make_probe = function_block(&output.llvm_ir, "aic_make_probe");
    assert!(
        make_probe.contains("store { i64, i64 } zeroinitializer")
            && !make_probe.contains("call void @aic_mem_"),
        "llvm={}",
        output.llvm_ir
    );
    assert!(
        !output.llvm_ir.contains("call i8* @aic_rt_heap_alloc("),
        "llvm={}",
        output.llvm_ir
    );

    let main_block = function_block(&output.llvm_ir, "aic_main");
    let lines: Vec<&str> = main_block.lines().map(str::trim).collect();
    let released: Vec<&str> = lines
        .windows(2)
        .filter(|window| window[1].starts_with("call void @aic_mem_release_"))
        .filter_map(|window| window[0].split_once(", { i64, i64 }* %"))
        .map(|(_, slot)| slot)
        .collect();
    // The other slots held a value before it moved into its local.
    let mut expected = slots_of_type(main_block, probe);
    expected.retain(|slot| released.contains(slot));
    expected.reverse();
    assert_eq!(released.len(), 3, "llvm={}", output.llvm_ir);
    assert_eq!(
        released, expected,
        "expected one release per Probe local, last local first\nllvm={}",
        output.llvm_ir
    );

    // `drop` is called from one place, the release of the owner.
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
            && glue.contains(", 0\n  br i1 %")
            && glue.contains(", label %fields, label %due\n"),
        "llvm={}",
        output.llvm_ir
    );
}

#[test]
fn trait_drop_runs_before_question_mark_error_return() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("trait_drop_try_return.liy");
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
    let lowered = front.lowered();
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
    let file = dir.path().join("async_lowering_state_shape.liy");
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
    let lowered = front.lowered();
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");

    assert!(
        output
            .llvm_ir
            .contains("define { i8*, i8*, i8* } @aic_ping(i64 %arg0)"),
        "async function should lower to Async[Int] return type\nllvm={}",
        output.llvm_ir
    );
    assert!(
        output
            .llvm_ir
            .contains("define internal i64 @__aic_async_poll_0"),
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
    let file = dir.path().join("await_submit_bridge_polling.liy");
    fs::write(
        &file,
        r#"
import std.net;

async fn serve(listener: TcpListener, stream: TcpStream) -> Int effects { net, concurrency } capabilities { net, concurrency } {
let accepted = await async_accept_submit(listener, 25);
let _recv = await async_tcp_recv_submit(stream, 8, 25);
let _server = match accepted {
    Ok(_) => 1,
    Err(_) => 0,
};
0
}

fn main() -> Int {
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
    let lowered = front.lowered();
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
        !output.llvm_ir.contains("call i64 @aic_rt_conc_spawn_fn("),
        "await submit bridge must not lower to thread-per-task spawn\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn await_submit_bridge_lowers_tls_result_polling_runtime_calls() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("await_submit_bridge_polling_tls.liy");
    fs::write(
        &file,
        r#"
import std.bytes;
import std.tls;

async fn talk(stream: TlsStream) -> Int effects { net, concurrency } capabilities { net, concurrency } {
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

fn main() -> Int {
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
    let lowered = front.lowered();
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
        !output.llvm_ir.contains("call i64 @aic_rt_conc_spawn_fn("),
        "tls await submit bridge must not lower to thread-per-task spawn\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn await_submit_bridge_lowers_fs_submit_results_to_task_join_runtime_calls() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("await_submit_bridge_polling_fs.liy");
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
    let lowered = front.lowered();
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
    let file = dir.path().join("fs_runtime_controls_lowering.liy");
    fs::write(
        &file,
        r#"
import std.fs;

fn main() -> Int effects { fs, concurrency } capabilities { fs, concurrency } {
let _explicit = spawn_read_text("demo.txt");
let _submitted = async_read_text_submit("demo.txt");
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
    let lowered = front.lowered();
    let output = emit_llvm(&lowered, &file.to_string_lossy()).expect("llvm");
    let main_block = find_define_block(&output.llvm_ir, "@aic_main(");

    let explicit = find_define_block(&output.llvm_ir, "@aic_spawn_read_text(");
    let submitted = find_define_block(&output.llvm_ir, "@aic_async_read_text_submit(");
    assert!(explicit.contains("@aic_rt_conc_spawn_fn_named("));
    assert!(!explicit.contains("@aic_rt_fs_async_spawn("));
    assert!(submitted.contains("@aic_rt_fs_async_spawn("));
    assert!(!submitted.contains("@aic_rt_conc_spawn_fn_named("));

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
    let file = dir.path().join("struct_tail_move_map.liy");
    fs::write(
        &file,
        r#"
import std.map;
import std.probe;

struct Seen { items: Map[Int, Int] }

fn build() -> Seen {
let m: Map[Int, Int] = map_of(7);
Seen { items: m }
}

fn main() -> Int {
let value = build();
if value.items.id() == 7 { 0 } else { 1 }
}
"#,
    )
    .expect("write source");

    let front = frontend_with_probe(&file);
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = front.lowered();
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
        "build must not close moved map handle before returning Seen\nllvm={}",
        output.llvm_ir
    );
}

#[test]
fn emits_debug_metadata_and_panic_line_mapping() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("panic_line_map.liy");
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
        CodegenOptions {
            debug_info: true,
            ..ALL_FUNCTIONS
        },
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
    let file = dir.path().join("wave5c_net_runtime_boundary.liy");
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
    let lowered = front.lowered();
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
    let file = dir.path().join("wave5c_typed_net_wrapper_lowering.liy");
    fs::write(
        &file,
        r#"
import std.net;
import std.probe;

fn main() -> Int effects { net } capabilities { net } {
let stream = stream_of(7);
let _recv = tcp_stream_recv_u32(stream, 32, 10);
let _keepalive = tcp_set_keepalive_interval_secs_u32(stream, 15);
let _udp = udp_recv_from_u32(udp_of(8), 64, 10);
0
}
"#,
    )
    .expect("write source");
    let front = frontend_with_probe(&file);
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    let lowered = front.lowered();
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
        keepalive_block.contains("@aic_tcp_set_keepalive_interval_secs("),
        "tcp_set_keepalive_interval_secs_u32 must delegate to the Int function after conversion\nllvm={}",
        output.llvm_ir
    );
    let keepalive_int_block =
        find_define_block(&output.llvm_ir, "@aic_tcp_set_keepalive_interval_secs(");
    assert!(
        keepalive_int_block.contains("@aic_rt_net_tcp_set_keepalive_interval_secs(i64"),
        "tcp_set_keepalive_interval_secs must keep an explicit i64 runtime boundary\nllvm={}",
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
    let (program, diags) = parse(src, "release_mode.liy");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "release_mode.liy").expect("llvm");
    assert!(!output.llvm_ir.contains("!DICompileUnit("));
    assert!(!output.llvm_ir.contains("!DILocation("));
}

#[test]
fn panic_runtime_and_ir_abi_match() {
    let src = r#"fn main() -> Int { 0 }"#;
    let (program, diags) = parse(src, "abi_check.liy");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "abi_check.liy").expect("llvm");
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_panic(i8*, i64, i64, i64, i64, i8*)"));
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
        .contains("declare void @aic_rt_vec_with_capacity(i64, i64, i8**, i64*, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_vec_of(i8*, i64, i64, i8**, i64*, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_vec_get(i8*, i64, i64, i64, i64, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_vec_push_counted(i8**, i64*, i64*, i64, i8*, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_vec_pop(i8**, i64*, i64*, i64, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_vec_set(i8**, i64*, i64*, i64, i64, i8*, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_vec_insert(i8**, i64*, i64*, i64, i64, i8*, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_vec_remove_at(i8**, i64*, i64*, i64, i64, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_vec_reserve(i8**, i64*, i64*, i64, i64, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_vec_shrink_to_fit(i8**, i64*, i64*, i64, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_vec_reverse(i8**, i64*, i64*, i64, i8*)"));
    assert!(output.llvm_ir.contains(
        "declare void @aic_rt_vec_slice(i8*, i64, i64, i64, i64, i64, i8**, i64*, i64*, i8*)"
    ));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_vec_append(i8**, i64*, i64*, i64, i8*, i64, i64, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_vec_clear(i8**, i64*, i64*, i64, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_fs_metadata(i8*, i64, i64, i64*, i64*, i64*)"));
    assert!(output
        .llvm_ir
        .contains("@aic_rt_map_strings = external constant i8"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_new(i8*, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_close(i64)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_map_insert(i8*, i64, i64, i8*, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_get(i8*, i64, i64, i8*, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_contains(i8*, i64, i64, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_map_remove(i8*, i64, i64, i8*, i8*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_map_size(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare void @aic_rt_map_items(i8*, i64, i64, i8**, i64*)"));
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
        .contains("declare i64 @aic_rt_conc_join(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_join_timeout(i64, i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_join_poll(i64, i64*)"));
    assert!(output
        .llvm_ir
        .contains("declare i64 @aic_rt_conc_channel_int(i64, i64*)"));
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
        .contains("declare i64 @aic_rt_conc_tl_get(i64, i8*, i64)"));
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
        .contains("declare i64 @aic_rt_tls_recv_exact(i64, i64, i64, i8**, i64*)"));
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
        "declare i64 @aic_rt_regex_captures(i8*, i64, i64, i64, i8*, i64, i64, i64, i8**, i64*, i8**, i64*, i64*, i64*, i64*)"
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
        "const char* ptr, int64_t len, int64_t cap, int64_t line, int64_t column, const char* file"
    ));
    assert!(runtime_c_source().contains("LIYANA_BACKTRACE"));
    assert!(runtime_c_source().contains("void* aic_rt_heap_alloc(int64_t size)"));
    assert!(runtime_c_source().contains("memory_leak_detected"));
    assert!(runtime_c_source().contains("#ifdef AIC_RT_CHECK_LEAKS"));
    assert!(runtime_c_source().contains("stack backtrace:"));
    assert!(runtime_c_source().contains("int64_t aic_rt_fs_read_text("));
    assert!(runtime_c_source().contains("int64_t aic_rt_string_contains("));
    assert!(runtime_c_source().contains("aic_rt_string_slice_valid_cap"));
    assert!(runtime_c_source().contains("int64_t aic_rt_string_parse_int("));
    assert!(runtime_c_source().contains("void aic_rt_string_join("));
    assert!(runtime_c_source().contains("void aic_rt_vec_new("));
    assert!(runtime_c_source().contains("void aic_rt_vec_with_capacity("));
    assert!(runtime_c_source().contains("void aic_rt_vec_of("));
    assert!(runtime_c_source().contains("int64_t aic_rt_vec_get("));
    assert!(runtime_c_source().contains("void aic_rt_vec_pop("));
    assert!(runtime_c_source().contains("int64_t aic_rt_vec_set("));
    assert!(runtime_c_source().contains("void aic_rt_vec_insert("));
    assert!(runtime_c_source().contains("void aic_rt_vec_remove_at("));
    assert!(runtime_c_source().contains("void aic_rt_vec_reserve("));
    assert!(runtime_c_source().contains("void aic_rt_vec_shrink_to_fit("));
    assert!(runtime_c_source().contains("void aic_rt_vec_reverse("));
    assert!(runtime_c_source().contains("void aic_rt_vec_slice("));
    assert!(runtime_c_source().contains("void aic_rt_vec_append("));
    assert!(runtime_c_source().contains("void aic_rt_vec_clear("));
    assert!(runtime_c_source().contains("int64_t aic_rt_fs_metadata("));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_map_new(const AicRtMapType* type, int64_t* out_handle)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_map_close(int64_t handle)"));
    assert!(runtime_c_source().contains("void aic_rt_map_insert("));
    assert!(runtime_c_source().contains("int64_t aic_rt_map_get("));
    assert!(runtime_c_source().contains("int64_t aic_rt_map_contains("));
    assert!(runtime_c_source().contains("void aic_rt_map_remove("));
    assert!(runtime_c_source().contains("void aic_rt_map_clear(int64_t handle)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_map_size("));
    assert!(runtime_c_source().contains("void aic_rt_map_items("));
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
    assert!(runtime_c_source().contains("LIYANA_TEST_TIME_MS"));
    assert!(runtime_c_source().contains("LIYANA_TEST_MODE"));
    assert!(runtime_c_source().contains("int64_t aic_rt_signal_register(int64_t signal_code)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_signal_wait(int64_t* out_signal_code)"));
    assert!(runtime_c_source().contains("void aic_rt_rand_seed(int64_t seed)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_rand_next(void)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_rand_range(int64_t min_inclusive"));
    assert!(runtime_c_source().contains("LIYANA_TEST_SEED"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_mock_io_set_stdin(const char* ptr, int64_t len, int64_t cap)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_mock_io_take_stdout(char** out_ptr, int64_t* out_len)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_mock_io_take_stderr(char** out_ptr, int64_t* out_len)"));
    assert!(runtime_c_source().contains("LIYANA_TEST_NO_REAL_IO"));
    assert!(runtime_c_source().contains("LIYANA_TEST_IO_CAPTURE"));
    assert!(
        runtime_c_source().contains("int64_t aic_rt_conc_join(int64_t handle, int64_t* out_value)")
    );
    assert!(runtime_c_source().contains(
        "int64_t aic_rt_conc_join_timeout(int64_t handle, int64_t timeout_ms, int64_t* out_value)"
    ));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_join_poll(int64_t handle, int64_t* out_value)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_channel_int(int64_t capacity, int64_t* out_handle)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_conc_send_value("));
    assert!(runtime_c_source().contains("int64_t aic_rt_conc_recv_value("));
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
        .contains("int64_t aic_rt_conc_tl_get(int64_t handle, void* out, int64_t size)"));
    assert!(runtime_c_source()
        .contains("int64_t aic_rt_conc_tl_set(int64_t handle, void* block, int64_t value_size)"));
    assert!(runtime_c_source().contains("#include <stdatomic.h>"));
    // The count of a shared value only changes while its slot is locked, and
    // the lock is taken with one atomic compare and exchange.
    assert!(runtime_c_source().contains("static AicSlotTable aic_rt_conc_arcs"));
    assert!(runtime_c_source().contains(
        "    if (atomic_compare_exchange_strong_explicit(\n            &slot->state,\n            &open,\n            open + 1,\n            memory_order_acquire,"
    ));
    for change in ["+= 1", "-= 1"] {
        assert!(runtime_c_source().contains(&format!(
            "    AicConcArcSlot* slot = aic_rt_conc_arc_lock(handle);\n    if (slot == NULL) {{\n        return 1;\n    }}\n    slot->ref_count {change};\n"
        )));
        assert_eq!(
            runtime_c_source()
                .matches(&format!("slot->ref_count {change};"))
                .count(),
            1
        );
    }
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
    // Only one thread can close a socket or give it away, and only with the
    // handle that names it now.
    assert!(runtime_c_source().contains("static AicSlotTable aic_rt_net_sockets"));
    assert!(runtime_c_source().contains(
        "static int64_t aic_rt_net_socket_close(int64_t handle, int kind_a, int kind_b) {\n    AicNetSlot* slot = (AicNetSlot*)aic_rt_slot_enter(&aic_rt_net_sockets, handle);"
    ));
    assert!(runtime_c_source().contains(
        "    if (!aic_rt_slot_end(slot)) {\n        (void)aic_rt_net_socket_leave(slot);\n        return 8;\n    }"
    ));
    assert!(runtime_c_source().contains(
        "static int aic_rt_net_socket_give_away(AicNetSlot* slot) {\n    if (!aic_rt_slot_end(slot)) {\n        return 0;\n    }\n    aic_rt_net_tell(&slot->news);\n    aic_rt_async_close(&slot->async);\n    aic_rt_slot_wait_alone(slot);"
    ));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_async_accept_submit("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_async_send_submit("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_async_recv_submit("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_async_wait_int("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_async_wait_string("));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_async_shutdown(void)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_net_async_pressure("));
    assert!(runtime_c_source().contains("static int aic_rt_net_async_step("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_connect("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_connect_addr("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_accept("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_send("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_recv("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_recv_exact("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_async_send_submit("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_async_recv_submit("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_async_wait_int("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_async_wait_string("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_async_shutdown(void)"));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_async_pressure("));
    assert!(runtime_c_source().contains("\"LIYANA_RT_LIMIT_TLS_ASYNC_OPS\""));
    assert!(
        runtime_c_source().contains("{.closed = 6, .timeout = 8, .not_found = 5, .invalid = 5}")
    );
    assert!(runtime_c_source().contains("op->claimed = 0;"));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_close("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_peer_subject("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_peer_issuer("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_peer_fingerprint_sha256("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_peer_san_entries("));
    assert!(runtime_c_source().contains("int64_t aic_rt_tls_version("));
    assert!(runtime_c_source().contains("int64_t aic_rt_async_poll_int(int64_t op_handle"));
    assert!(runtime_c_source().contains("int64_t aic_rt_async_poll_string(int64_t op_handle"));
    assert!(runtime_c_source().contains("int64_t aic_rt_json_parse("));
    assert!(runtime_c_source().contains("int64_t aic_rt_json_stringify("));
    assert!(runtime_c_source().contains("int64_t aic_rt_json_decode_string("));
    assert!(runtime_c_source().contains("int64_t aic_rt_json_object_set("));
    assert!(runtime_c_source().contains("int64_t aic_rt_json_object_get("));
    assert!(runtime_c_source().contains("int64_t aic_rt_json_object_keys("));
    assert!(runtime_c_source().contains("int64_t aic_rt_json_object_value_texts("));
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
    let (program, diags) = parse(src, "division_guards.liy");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "division_guards.liy").expect("llvm");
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
    let (program, diags) = parse(&src, "overflow_widths.liy");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let lowered = lower_runtime_asserts(&build(&program.expect("program")));
    let output = emit_llvm(&lowered, "overflow_widths.liy").expect("llvm");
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
    let (program, diags) = parse(src, "negated_literals.liy");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let lowered = lower_runtime_asserts(&build(&program.expect("program")));
    let output = emit_llvm(&lowered, "negated_literals.liy").expect("llvm");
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

/// `if cond { n += 1 }` has no branch on `cond`: the overflow check would keep it in the code.
#[test]
fn a_literal_in_a_condition_is_added_without_a_branch() {
    let src = r#"
import std.vec;

fn compound(by: Bool, start: Int) -> Int { let mut n = start; if by { n += 1; }; n }
fn plain(by: Bool, start: Int) -> Int { let mut n = start; if by { n = n - 2; }; n }
fn small(by: Bool, start: UInt8) -> UInt8 { let mut n = start; if by { n += 1; }; n }
fn computed(by: Bool, start: Int) -> Int { let mut n = start; if by { n += start; }; n }
fn both(by: Bool, start: Int) -> Int { let mut n = start; if by { n += 1; } else { n = 5; }; n }
fn more(by: Bool, start: Int) -> Int { let mut n = start; if by { n += 1; n += 2; }; n }
fn element(by: Bool, start: Int) -> Int { let mut n = [start]; if by { n[0] += 1; }; n[0] }
fn float(by: Bool, start: Float) -> Float { let mut n = start; if by { n = n - 2.0; }; n }
fn other(by: Bool, start: Int) -> Int { let mut n = start; if by { n = start + 1; }; n }
fn main() -> Int { 0 }
"#;
    let llvm = emit_checked(src);
    for (name, step) in [
        ("aic_compound", Some("i64 1, i64 0")),
        ("aic_plain", Some("i64 2, i64 0")),
        ("aic_small", Some("i8 1, i8 0")),
        ("aic_computed", None),
        ("aic_both", None),
        ("aic_more", None),
        ("aic_element", None),
        ("aic_float", None),
        ("aic_other", None),
    ] {
        let body = llvm_function_body(&llvm, name);
        assert_eq!(!body.contains("if_then"), step.is_some(), "{name}: {body}");
        if let Some(step) = step {
            let is_chosen = |line: &str| line.contains("select i1 ") && line.ends_with(step);
            assert!(body.lines().any(is_chosen), "{name}: {body}");
        }
    }
    // A debugger shows each line that runs, so the block stays there.
    let options = CodegenOptions {
        debug_info: true,
        debug_variables: true,
        ..ALL_FUNCTIONS
    };
    let llvm = emit_checked_with(src, options);
    assert!(llvm_function_body(&llvm, "aic_compound").contains("if_then"));
}

/// The operations with a value of a type with a condition whose guards are not needed.
#[test]
fn the_condition_of_a_type_leaves_out_guards() {
    let src = r#"
type Port = Int where 1 <= self && self <= 65535;
type NonZero = Int where self != 0;
fn share(p: Port) -> Int { 100 / p }
fn above(p: Port) -> Int { p + 1 }
fn below(p: Port) -> Port { if p > 1 { Port(p - 1) } else { p } }
fn divided(n: Int, d: NonZero) -> Int { n / d }
fn other(p: Port, n: Int) -> Int { 100 / (p - n) }
fn main() -> Int { 0 }
"#;
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("guards.liy");
    std::fs::write(&file, src).expect("write source");
    let front = crate::driver::run_frontend(&file).expect("frontend");
    assert!(!front.diagnostics.iter().any(|it| it.is_error()));
    let lowered = lower_runtime_asserts(&front.ir);
    let llvm = emit_llvm(&lowered, "guards.liy").expect("llvm").llvm_ir;
    let has = |name: &str, part: &str| llvm_function_body(&llvm, name).contains(part);
    for (name, part, is_there) in [
        ("aic_share", "sdiv", true),
        ("aic_share", "br i1", false),
        ("aic_above", "with.overflow", false),
        ("aic_below", "with.overflow", false),
        ("aic_below", "invariant", false),
        // `MIN / -1` stays.
        ("aic_divided", "br i1", true),
        ("aic_other", "br i1", true),
        ("aic_other", "with.overflow", true),
    ] {
        let body = llvm_function_body(&llvm, name);
        assert_eq!(has(name, part), is_there, "{name} {part}: {body}");
    }
}

#[test]
fn library_artifacts_get_a_weak_panic_fallback() {
    let ir = "declare void @aic_rt_panic(i8*, i64, i64, i64, i64, i8*)\n\
              define i64 @aic_f() {\n  call void @aic_rt_panic(i8* null, i64 0, i64 0, i64 1, i64 2, i8* null)\n  unreachable\n}\n";
    let unix = add_library_panic_fallback(ir, false);
    assert!(!unix.contains("declare void @aic_rt_panic("), "{unix}");
    assert!(unix.contains(
        "define weak void @aic_rt_panic(i8* %ptr, i64 %len, i64 %cap, i64 %line, i64 %column, i8* %file)"
    ));
    assert!(unix.contains("declare i64 @write(i32, i8*, i64)"));
    assert!(unix.contains("declare void @exit(i32)"));
    assert!(unix.contains("define i64 @aic_f()"));
    let windows = add_library_panic_fallback(ir, true);
    assert!(windows.contains("declare i32 @_write(i32, i8*, i32)"));
    assert!(!windows.contains("@write("));

    // A module that never panics is left alone.
    let quiet = "declare void @aic_rt_panic(i8*, i64, i64, i64, i64, i8*)\ndefine i64 @aic_g() {\n  ret i64 0\n}\n";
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
    let (program, diags) = parse(src, "overflow_facts.liy");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let lowered = lower_runtime_asserts(&build(&program.expect("program")));
    let output = emit_llvm(&lowered, "overflow_facts.liy").expect("llvm");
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
fn shift_checks_are_skipped_only_when_the_amount_is_proved() {
    let src = r#"
const THREE: Int = 3;
fn unknown(x: Int, n: Int) -> Int { x << n }
fn literal(x: Int) -> Int { (x << 3) >> 63 }
fn constant(x: Int) -> Int { x << THREE }
fn masked(x: Int, n: Int) -> Int { x >>> (n & 63) }
fn masked_too_wide(x: Int, n: Int) -> Int { x >>> (n & 64) }
fn bounded(x: Int, n: Int) -> Int requires n >= 0 && n < 64 { x >> n }
fn half_bounded(x: Int, n: Int) -> Int requires n < 64 { x >> n }
fn unsigned(x: UInt8, n: UInt8) -> UInt8 requires n < 8 { x << n }
fn signed_remainder(x: Int, n: Int) -> Int { x << (n % 64) }
fn wide_unknown(x: UInt128, n: UInt128) -> UInt128 { x << n }
fn wide_literal(x: Int128) -> Int128 { x << 127 }
fn wide_masked(x: Int128, n: Int128) -> Int128 { x >> (n & 127) }
fn wide_remainder(x: UInt128, n: UInt128) -> UInt128 { x >> (n % 128) }
fn wide_bounded(x: UInt128, n: UInt128) -> UInt128 requires n <= 127 { x >>> n }
fn wide_cast(x: UInt128, n: UInt8) -> UInt128 { x << (n as UInt128) }
fn wide_cast_bounded(x: Int128, n: UInt8) -> Int128 requires n < 128 { x << (n as Int128) }
fn compound(x: Int, n: Int) -> Int { let mut y = x; y <<= 1; y >>= n & 7; y >>>= n; y }

fn main() -> Int { 0 }
"#;
    let (program, diags) = parse(src, "shift_facts.liy");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let lowered = lower_runtime_asserts(&build(&program.expect("program")));
    let output = emit_llvm(&lowered, "shift_facts.liy").expect("llvm");
    let checks = |name: &str| {
        llvm_function_body(&output.llvm_ir, &format!("aic_{name}"))
            .matches("\nshift_out_of_range")
            .count()
    };
    for name in [
        "literal",
        "constant",
        "masked",
        "bounded",
        "unsigned",
        "wide_literal",
        "wide_masked",
        "wide_remainder",
        "wide_bounded",
        "wide_cast_bounded",
    ] {
        assert_eq!(checks(name), 0, "{name}");
    }
    for name in [
        "unknown",
        "masked_too_wide",
        "half_bounded",
        "signed_remainder",
        "wide_unknown",
        "wide_cast",
        "compound",
    ] {
        assert_eq!(checks(name), 1, "{name}");
    }
}

#[test]
fn every_builtin_intrinsic_lowering_is_dispatched_by_the_generator() {
    let sources = [
        include_str!("mod.rs"),
        include_str!("generator_arbitrary.rs"),
        include_str!("generator_core.rs"),
        include_str!("generator_collections.rs"),
        include_str!("generator_concurrency.rs"),
        include_str!("generator_control_flow.rs"),
        include_str!("generator_crypto.rs"),
        include_str!("generator_fs_dir.rs"),
        include_str!("generator_fs_env.rs"),
        include_str!("generator_io.rs"),
        include_str!("generator_json_regex.rs"),
        include_str!("generator_map.rs"),
        include_str!("generator_memory.rs"),
        include_str!("generator_net_tls_buffer.rs"),
        include_str!("generator_path_proc.rs"),
        include_str!("generator_programs.rs"),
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
    let (program, d) = parse(src, "test.liy");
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
    let (program, d) = parse(src, "test.liy");
    assert!(d.is_empty(), "{d:#?}");
    let ir = build(&program.expect("program"));
    emit_llvm(&ir, "test.liy").map(|output| output.llvm_ir)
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

/// #658: all f-strings of a function share the rooms for the texts of numbers, and the
/// rooms are in the entry block. So neither a loop nor many f-strings need more stack.
#[test]
fn f_strings_share_the_rooms_for_their_numbers() {
    let src = r#"
fn many(n: Int) -> String {
    let mut t = f"{n} {n + 1}";
    for i in 0..n {
        t = f"{t}{i}/{f"<{i}{i * 2}>"}{i + 1}";
        if i == 3 { return f"{i}{t}{n}"; };
    };
    f"{n}{t}{f"{n}"}{n > 1} {n}"
}
fn alone(n: Int) -> String { f"{n}" }
fn truth(b: Bool) -> String { f"is {b}" }
fn main() -> Int { 0 }
"#;
    let llvm = emit_checked(src);
    let many = find_define_block(&llvm, "@aic_many(");
    // The number `i`, and the two of the f-string between it and the last one.
    assert_eq!(many.matches("alloca [40 x i8]").count(), 3, "{many}");
    let entry_end = many.find("\n  br ").expect("a loop has blocks");
    let last_room = many.rfind("alloca [40 x i8]").expect("a room");
    assert!(last_room < entry_end, "{many}");
    for name in ["@aic_alone(", "@aic_truth("] {
        let block = find_define_block(&llvm, name);
        assert!(!block.contains("[40 x i8]"), "{block}");
    }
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

    let layout = LType::from(StructLayoutType {
        llvm: Default::default(),
        drop_flag: false,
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
    assert_eq!(default_value(&layout), "zeroinitializer");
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
    let (program, d) = parse(src, "test.liy");
    assert!(d.is_empty(), "{d:#?}");
    let ir = build(&program.expect("program"));
    let lowered = lower_runtime_asserts(&ir);
    let output = emit_llvm(&lowered, "test.liy").expect("llvm");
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

/// `TLS_STREAM_MAKERS` decides if a program needs OpenSSL, so it has to name each function of the
/// runtime that a module can call for a stream.
#[test]
fn the_functions_that_make_a_tls_stream_are_all_known() {
    let runtime = runtime_c_source();
    // A server is no stream, but its certificate and key need OpenSSL too.
    let mut makers = BTreeSet::from(["aic_rt_tls_adopt", "aic_rt_tls_server_new"]);
    loop {
        let before = makers.len();
        for body in runtime.split("\n}\n") {
            // The last line without an indent starts the function.
            let head = body.rmatch_indices("\n").find_map(|(at, _)| {
                let line = body[at + 1..].lines().next()?;
                let start = line.strip_prefix("static ").unwrap_or(line);
                start.strip_prefix("int64_t ")?.split_once('(')
            });
            let Some((name, _)) = head else { continue };
            let calls = |maker: &&str| body.matches(&format!(" {maker}(")).count();
            if makers
                .iter()
                .any(|maker| *maker != name && calls(maker) > 0)
            {
                makers.insert(name);
            }
        }
        if makers.len() == before {
            break;
        }
    }
    makers.retain(|name| runtime.contains(&format!("\nint64_t {name}(")));
    assert_eq!(makers, BTreeSet::from(super::TLS_STREAM_MAKERS));
}

/// Builds the program `harness` from `source`, which includes `runtime.c`.
fn build_runtime_harness(dir: &std::path::Path, source: &str) {
    fs::write(dir.join("runtime.c"), runtime_c_source()).expect("write runtime");
    fs::write(dir.join("main.c"), source).expect("write harness");
    let mut args = vec![
        "-O1",
        "-w",
        "-DAIC_RT_TLS_OPENSSL=0",
        "main.c",
        "-o",
        "harness",
    ];
    if cfg!(windows) {
        args.extend(["-lws2_32", "-lbcrypt"]);
    } else {
        args.extend(["-lm", "-lpthread"]);
    }
    let output = std::process::Command::new("clang")
        .current_dir(dir)
        .args(&args)
        .output()
        .expect("run clang");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A host can have an address that sends no answer, such as an IPv6 address in a network without
/// IPv6. The other addresses get their try then, and all of them share one time limit.
#[cfg(unix)]
#[test]
fn a_silent_address_of_a_host_does_not_use_up_the_time_limit() {
    const HARNESS: &str = r#"#include "runtime.c"
#include <assert.h>
#include <fcntl.h>

static struct sockaddr_in loopback(uint32_t host, uint16_t port) {
    struct sockaddr_in address;
    memset(&address, 0, sizeof(address));
    address.sin_family = AF_INET;
    address.sin_addr.s_addr = htonl(host);
    address.sin_port = htons(port);
    return address;
}

/* A listener with this queue, or -1 when the machine does not have the address. */
static int listens(struct sockaddr_in* address, int queue) {
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    socklen_t len = sizeof(*address);
    if (bind(fd, (struct sockaddr*)address, len) != 0) {
        close(fd);
        return -1;
    }
    assert(listen(fd, queue) == 0 && getsockname(fd, (struct sockaddr*)address, &len) == 0);
    return fd;
}

static int next_fd(void) {
    int fd = dup(1);
    close(fd);
    return fd;
}

/* Connects to the addresses in this order. Returns the error, and the time in `*took`. */
static int64_t connects(struct sockaddr_in** to, int count, int64_t limit, int64_t* took) {
    struct addrinfo infos[4];
    memset(infos, 0, sizeof(infos));
    for (int i = 0; i < count; ++i) {
        infos[i].ai_family = AF_INET;
        infos[i].ai_socktype = SOCK_STREAM;
        infos[i].ai_addr = (struct sockaddr*)to[i];
        infos[i].ai_addrlen = sizeof(*to[i]);
        infos[i].ai_next = i + 1 < count ? &infos[i + 1] : NULL;
    }
    int free_before = next_fd();
    aic_rt_socket_t fd = -1;
    int64_t start = aic_rt_clock_monotonic_ms();
    int64_t err = aic_rt_net_connect_any(infos, limit, &fd);
    *took = aic_rt_clock_monotonic_ms() - start;
    if (err == 0) {
        assert((fcntl(fd, F_GETFL) & O_NONBLOCK) == 0);
        close(fd);
    }
    /* The tries that did not win are closed. */
    assert(next_fd() == free_before);
    return err;
}

int main(void) {
    int families[] = {AF_INET6, AF_INET6, AF_INET6, AF_INET, AF_INET};
    size_t order[] = {0, 3, 1, 4, 2};
    struct addrinfo infos[5];
    unsigned char tried[5] = {0};
    memset(infos, 0, sizeof(infos));
    for (int i = 0; i < 5; ++i) {
        infos[i].ai_family = families[i];
        infos[i].ai_next = i < 4 ? &infos[i + 1] : NULL;
    }
    int family = AF_UNSPEC;
    for (int i = 0; i < 5; ++i) {
        const struct addrinfo* next = aic_rt_net_next_address(infos, tried, family);
        assert(next == &infos[order[i]]);
        family = next->ai_family;
    }
    assert(aic_rt_net_next_address(infos, tried, family) == NULL);

    struct sockaddr_in good = loopback(INADDR_LOOPBACK, 0);
    assert(listens(&good, 16) >= 0);
    struct sockaddr_in closed = loopback(INADDR_LOOPBACK, 0);
    close(listens(&closed, 1));
    /* macOS does not have 127.0.0.2, and nothing answers there. Linux has it, and a listener
     * with a full queue does not answer. */
    struct sockaddr_in silent = loopback(INADDR_LOOPBACK + 1, 0);
    if (listens(&silent, 0) < 0) {
        silent.sin_port = good.sin_port;
    } else {
        for (int i = 0; i < 8; ++i) {
            int fd = socket(AF_INET, SOCK_STREAM, 0);
            fcntl(fd, F_SETFL, O_NONBLOCK);
            (void)connect(fd, (struct sockaddr*)&silent, sizeof(silent));
        }
    }

    int64_t took = 0;
    struct sockaddr_in* silent_first[] = {&silent, &good};
    assert(connects(silent_first, 2, 20000, &took) == 0 && took >= 200 && took < 15000);
    struct sockaddr_in* closed_first[] = {&closed, &good};
    assert(connects(closed_first, 2, 20000, &took) == 0 && took < 15000);
    struct sockaddr_in* all_silent[] = {&silent, &silent, &silent, &silent};
    assert(connects(all_silent, 4, 1500, &took) == 4 && took >= 1450 && took < 4500);
    assert(connects(all_silent, 4, 0, &took) == 4 && took < 1000);
    struct sockaddr_in* all_closed[] = {&closed, &closed, &closed};
    assert(connects(all_closed, 3, 20000, &took) == 3 && took < 15000);
    puts("ok");
    return 0;
}
"#;
    let dir = tempdir().expect("tempdir");
    build_runtime_harness(dir.path(), HARNESS);
    let output = std::process::Command::new(dir.path().join("harness"))
        .output()
        .expect("run the harness");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "ok\n",
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn pbkdf2_has_the_right_result_with_and_without_instructions_for_sha256() {
    // The lengths are at the ends of the blocks of SHA-256 and of the derived key.
    // The expected value is the SHA-256 of the 960 keys that `hashlib.pbkdf2_hmac` of
    // Python gives for them.
    const HARNESS: &str = r#"#include "runtime.c"
static void fill(unsigned char* out, size_t len) {
    for (size_t i = 0; i < len; ++i) out[i] = (unsigned char)(i * 7 + len);
}
int main(void) {
    static const size_t passwords[] = {0, 1, 63, 64, 65, 200};
    static const size_t salts[] = {0, 1, 51, 52, 59, 60, 61, 128};
    static const uint64_t iterations[] = {1, 2, 3, 50};
    static const size_t keys[] = {1, 31, 32, 33, 100};
    unsigned char password[200], salt[128], key[100], digest[32];
    AicRtSha256 all;
    aic_rt_sha256_start(&all);
    for (int p = 0; p < 6; ++p) for (int s = 0; s < 8; ++s)
        for (int i = 0; i < 4; ++i) for (int k = 0; k < 5; ++k) {
            fill(password, passwords[p]);
            fill(salt, salts[s]);
            if (!aic_rt_crypto_pbkdf2_sha256_bytes(
                    password, passwords[p], salt, salts[s], iterations[i], keys[k], key)) return 2;
            aic_rt_sha256_add(&all, key, keys[k]);
        }
    aic_rt_sha256_finish(&all, digest);
    for (int i = 0; i < 32; ++i) printf("%02x", digest[i]);
    return 0;
}
"#;
    for define in ["", "#define AIC_RT_SHA256_PORTABLE 1\n"] {
        let dir = tempdir().expect("tempdir");
        build_runtime_harness(dir.path(), &format!("{define}{HARNESS}"));
        let output = std::process::Command::new(dir.path().join("harness"))
            .output()
            .expect("run harness");
        assert!(output.status.success(), "{define}: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "2daf5f9a9de159c399904c45d287be8ecafb9d4e6fb3e3f6ac147fa63502f65a",
            "{define}"
        );
    }
}

#[test]
fn md5_and_sha256_have_the_published_results_for_each_length() {
    // The texts are those of RFC 1321 and of the examples for FIPS 180-4. The last line is
    // the SHA-256 of all digests that `hashlib` of Python gives for the lengths 0 to 130.
    const HARNESS: &str = r#"#include "runtime.c"
static void show(const char* text, size_t len) {
    char* hex = NULL;
    int64_t hex_len = 0;
    aic_rt_crypto_md5(text, (int64_t)len, (int64_t)len, &hex, &hex_len);
    printf("%s ", hex);
    free(hex);
    aic_rt_crypto_sha256(text, (int64_t)len, (int64_t)len, &hex, &hex_len);
    printf("%s\n", hex);
    free(hex);
}
int main(void) {
    static const char* const texts[] = {
        "", "a", "abc", "message digest", "abcdefghijklmnopqrstuvwxyz",
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
        "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
        "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
    };
    for (int i = 0; i < 8; ++i) show(texts[i], strlen(texts[i]));
    char* million = (char*)malloc(1000000);
    memset(million, 'a', 1000000);
    show(million, 1000000);
    free(million);

    AicRtSha256 all;
    aic_rt_sha256_start(&all);
    unsigned char digest[32];
    for (size_t len = 0; len <= 130; ++len) {
        // In two parts, and with a buffer of this size, so that a read past it shows up.
        unsigned char* data = (unsigned char*)malloc(len + 1);
        for (size_t i = 0; i < len; ++i) data[i] = (unsigned char)(i * 7 + len);
        size_t part = len / 3;
        AicRtMd5 md5;
        aic_rt_md5_start(&md5);
        aic_rt_md5_add(&md5, data, part);
        aic_rt_md5_add(&md5, data + part, len - part);
        aic_rt_md5_finish(&md5, digest);
        aic_rt_sha256_add(&all, digest, 16);
        AicRtSha256 sha256;
        aic_rt_sha256_start(&sha256);
        aic_rt_sha256_add(&sha256, data, part);
        aic_rt_sha256_add(&sha256, data + part, len - part);
        aic_rt_sha256_finish(&sha256, digest);
        aic_rt_sha256_add(&all, digest, 32);
        free(data);
    }
    aic_rt_sha256_finish(&all, digest);
    for (int i = 0; i < 32; ++i) printf("%02x", digest[i]);
    return 0;
}
"#;
    const EXPECTED: &str = "\
d41d8cd98f00b204e9800998ecf8427e e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n\
0cc175b9c0f1b6a831c399e269772661 ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb\n\
900150983cd24fb0d6963f7d28e17f72 ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\n\
f96b697d7cb7938d525a2f31aaf161d0 f7846f55cf23e14eebeab5b4e1550cad5b509e3348fbc4efa3a1413d393cb650\n\
c3fcd3d76192e4007dfb496cca67e13b 71c480df93d6ae2f1efad1447c66c9525e316218cf51fc8d9ed832f2daf18b73\n\
d174ab98d277d9f5a5611c2c9f419d9f db4bfcbd4da0cd85a60c3c37d3fbd8805c77f15fc6b1fdfe614ee0a7c8fdb4c0\n\
57edf4a22be3c955ac49da2e2107b67a f371bc4a311f2b009eef952dd83ca80e2b60026c8e935592d0f9c308453c813e\n\
8215ef0796a20bcaaae116d3876c664a 248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1\n\
7707d6ae4e027c70eea2a935c2296f21 cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0\n\
43fd7027752eca6b8fcc323c164798239f86583981156d308a96bc18144fa1f5";
    for define in ["", "#define AIC_RT_SHA256_PORTABLE 1\n"] {
        let dir = tempdir().expect("tempdir");
        build_runtime_harness(dir.path(), &format!("{define}{HARNESS}"));
        let output = std::process::Command::new(dir.path().join("harness"))
            .output()
            .expect("run harness");
        assert!(output.status.success(), "{define}: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            EXPECTED,
            "{define}"
        );
    }
}

#[test]
fn base64_follows_rfc_4648_and_refuses_each_wrong_text() {
    // The first lines are the examples of RFC 4648. The last one is the SHA-256 of the texts
    // that `base64` of Python gives for the lengths 0 to 130.
    const HARNESS: &str = r#"#include "runtime.c"
static char* encoded(const char* data, size_t len, int64_t* text_len) {
    char* text = NULL;
    aic_rt_crypto_base64_encode(data, (int64_t)len, (int64_t)len, &text, text_len);
    return text;
}
/* The number of bytes, or -1 for a wrong text, which must leave no result. */
static int64_t decoded(const char* text, int64_t len, char out[200]) {
    char* data = (char*)text;
    int64_t data_len = 77;
    int64_t error = aic_rt_crypto_base64_decode(text, len, len, &data, &data_len);
    if (error != 0) return error == 1 && data == NULL && data_len == 0 ? -1 : -2;
    memcpy(out, data, (size_t)data_len + 1);
    free(data);
    return out[data_len] == 0 ? data_len : -3;
}
static int is_digit(int c) {
    return (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') ||
        c == '+' || c == '/';
}
int main(void) {
    char out[200];
    for (size_t len = 0; len <= 6; ++len) {
        int64_t text_len = 0;
        char* text = encoded("foobar", len, &text_len);
        printf("%s ", text);
        free(text);
    }
    puts("");

    AicRtSha256 all;
    aic_rt_sha256_start(&all);
    for (size_t len = 0; len <= 130; ++len) {
        char data[130];
        for (size_t i = 0; i < len; ++i) data[i] = (char)(unsigned char)(i * 7 + len);
        int64_t text_len = 0;
        char* text = encoded(data, len, &text_len);
        aic_rt_sha256_add(&all, (const unsigned char*)text, (size_t)text_len);
        if (decoded(text, text_len, out) != (int64_t)len || memcmp(out, data, len) != 0) return 2;
        free(text);
    }
    unsigned char digest[32];
    aic_rt_sha256_finish(&all, digest);

    /* Each byte at each place of a text with 0, 1 and 2 bytes of padding. */
    static const char* const texts[] = {"QUJDREVGR0hJ", "QUJDREVGR0g=", "QUJDREVGRw=="};
    for (int t = 0; t < 3; ++t) for (int at = 0; at < 12; ++at) for (int c = 0; c < 256; ++c) {
        char text[12];
        memcpy(text, texts[t], 12);
        text[at] = (char)(unsigned char)c;
        int64_t expected = 9 - t;
        if (at == 11 && t == 0 && c == '=') expected = 8;
        else if (at == 11 && t == 1 && is_digit(c)) expected = 9;
        else if (at == 10 && t == 1 && c == '=') expected = 7;
        else if (at == 10 && t == 2 && is_digit(c)) expected = 8;
        else if (at >= 12 - t ? c != '=' : !is_digit(c)) expected = -1;
        if (decoded(text, 12, out) != expected) {
            printf("byte %d at %d of %s\n", c, at, texts[t]);
            return 3;
        }
    }
    static const char* const wrong[] = {
        "Q", "QQ", "QQ=", "QUI", "QUJDR", "=", "==", "===", "====", "Q===", "=QQQ", "Q=QQ",
        "QQ=Q", "QQ==QUJD", "QUI=QUJD", "QQ==\n", "QUJD\n", " QUJD", "QUJDQQ=", "QUJD====",
    };
    for (int i = 0; i < 20; ++i) {
        if (decoded(wrong[i], (int64_t)strlen(wrong[i]), out) != -1) return 4;
    }
    /* The padding leaves 4 or 2 bits without a use. They may be set. */
    if (decoded("QR==", 4, out) != 1 || strcmp(out, "A") != 0) return 5;
    if (decoded("QUL=", 4, out) != 2 || strcmp(out, "AB") != 0) return 6;

    for (int i = 0; i < 32; ++i) printf("%02x", digest[i]);
    return 0;
}
"#;
    let dir = tempdir().expect("tempdir");
    build_runtime_harness(dir.path(), HARNESS);
    let output = std::process::Command::new(dir.path().join("harness"))
        .output()
        .expect("run harness");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        " Zg== Zm8= Zm9v Zm9vYg== Zm9vYmE= Zm9vYmFy \n\
         296f238ab95d4e5563e0d7047579dd2e57e6eacc12ddc50f45fd34d578c157d3"
    );
}

#[test]
fn threads_that_share_no_object_do_not_meet_at_the_free_slots() {
    // Each change of the free list of a table counts in `free_head`. All threads of a
    // program change this one word, so a change for each map or each message makes a
    // program with more threads slower instead of faster.
    const HARNESS: &str = r#"#include "runtime.c"
enum { VALUES = 200000, THREADS = 200, IN_FLIGHT = 1000 };

static void check(int ok, const char* what, int64_t number) {
    if (!ok) {
        printf("%s: %lld\n", what, (long long)number);
        fflush(stdout);
        _exit(1);
    }
}

static int64_t changes(AicSlotTable* table) {
    return (int64_t)(atomic_load(&table->free_head) >> 32);
}

/* No free slot, and no thread, may name a slot that the table never handed out. */
static void check_free_slots(AicSlotTable* table, AicSlotSpares* spares) {
    int64_t len = aic_rt_slot_table_len(table);
    check((int64_t)(atomic_load(&table->free_head) & UINT64_C(0xffffffff)) <= len, "head", len);
    check(spares->first <= len && spares->full <= len, "a spare slot", len);
    for (int64_t i = 0; i < len; ++i) {
        AicSlotHeader* slot = (AicSlotHeader*)aic_rt_slot_at(table, i);
        check(slot->next_spare <= len && slot->next_free <= len, "a slot that names one", i);
    }
}

static int64_t queue[IN_FLIGHT];
static _Atomic int64_t sent;
static _Atomic int64_t received;

static int64_t store(int64_t value) {
    int64_t id = 0;
    check(aic_rt_conc_payload_store_value(&value, 8, NULL, &id) == 0, "not stored", value);
    return id;
}

static void take(int64_t id, int64_t expected) {
    int64_t value = -1;
    check(aic_rt_conc_payload_take_value(id, &value, 8) == 0, "gone", expected);
    check(value == expected, "another value", value);
    check(aic_rt_conc_payload_take_value(id, &value, 8) != 0, "taken twice", expected);
}

static void* sends(void* unused) {
    for (int64_t i = 0; i < VALUES; ++i) {
        while (i - atomic_load(&received) >= IN_FLIGHT) {
            sched_yield();
        }
        queue[i % IN_FLIGHT] = store(i);
        atomic_store(&sent, i + 1);
    }
    aic_rt_conc_thread_values_end();
    return unused;
}

static void* receives(void* unused) {
    for (int64_t i = 0; i < VALUES; ++i) {
        while (atomic_load(&sent) <= i) {
            sched_yield();
        }
        take(queue[i % IN_FLIGHT], i);
        atomic_store(&received, i + 1);
    }
    aic_rt_conc_thread_values_end();
    return unused;
}

/* Has more maps open at a time than a thread has spare slots. */
static void* makes_maps(void* unused) {
    int64_t maps[100];
    for (int round = 0; round < 10; ++round) {
        for (int i = 0; i < 100; ++i) {
            check(aic_rt_map_new(&aic_rt_map_strings, &maps[i]) == 0, "no map", i);
        }
        for (int i = 0; i < 100; ++i) {
            check(aic_rt_map_close(maps[i]) == 0, "not closed", i);
        }
    }
    aic_rt_conc_thread_values_end();
    return unused;
}

int main(void) {
    /* A thread that uses up each group of new slots, and then closes an object. */
    int64_t ids[20 * AIC_RT_SLOT_GROUP];
    for (int i = 0; i < 20 * AIC_RT_SLOT_GROUP; ++i) {
        ids[i] = store(i);
        check_free_slots(&aic_rt_conc_payloads, &aic_rt_conc_payload_spares);
        if (i % AIC_RT_SLOT_GROUP == AIC_RT_SLOT_GROUP - 1) {
            take(ids[i / 2], i / 2);
            check_free_slots(&aic_rt_conc_payloads, &aic_rt_conc_payload_spares);
            ids[i / 2] = store(i / 2);
        }
    }
    for (int i = 0; i < 20 * AIC_RT_SLOT_GROUP; ++i) {
        take(ids[i], i);
        check_free_slots(&aic_rt_conc_payloads, &aic_rt_conc_payload_spares);
    }

    /* One thread with its own objects. */
    int64_t before = changes(&aic_rt_conc_payloads);
    for (int64_t i = 0; i < VALUES; ++i) {
        int64_t id = store(i);
        int64_t second = store(-i);
        take(id, i);
        take(second, -i);
    }
    check(changes(&aic_rt_conc_payloads) == before, "changes for one thread", before);

    /* One thread stores all values and another one takes them. */
    pthread_t threads[THREADS];
    check(pthread_create(&threads[0], NULL, sends, NULL) == 0, "no thread", 0);
    check(pthread_create(&threads[1], NULL, receives, NULL) == 0, "no thread", 1);
    pthread_join(threads[0], NULL);
    pthread_join(threads[1], NULL);
    int64_t count = changes(&aic_rt_conc_payloads) - before;
    check(count <= 2 * VALUES / AIC_RT_SLOT_GROUP + 10, "changes for two threads", count);
    int64_t len = aic_rt_slot_table_len(&aic_rt_conc_payloads);
    check(len <= IN_FLIGHT + 8 * AIC_RT_SLOT_GROUP, "slots for two threads", len);

    /* A thread gives its spare slots back at its end. */
    for (int i = 0; i < THREADS; ++i) {
        check(pthread_create(&threads[i], NULL, makes_maps, NULL) == 0, "no thread", i);
        pthread_join(threads[i], NULL);
    }
    len = aic_rt_slot_table_len(&aic_rt_maps);
    check(len <= 100 + 2 * AIC_RT_SLOT_GROUP, "slots for threads in turn", len);

    /* Several of them at the same time. */
    for (int i = 0; i < THREADS; ++i) {
        check(pthread_create(&threads[i], NULL, makes_maps, NULL) == 0, "no thread", i);
    }
    for (int i = 0; i < THREADS; ++i) {
        pthread_join(threads[i], NULL);
    }
    len = aic_rt_slot_table_len(&aic_rt_maps);
    check(len <= THREADS * (100 + 2 * AIC_RT_SLOT_GROUP), "slots for all threads", len);

    /* Threads that use neighbors must not wait for the same line of the cache. */
    AicSlotTable* tables[] = {&aic_rt_conc_channels, &aic_rt_conc_mutexes, &aic_rt_conc_rwlocks};
    for (int i = 0; i < 3; ++i) {
        aic_rt_slot_reserve_block(tables[i], 0);
        uintptr_t place = (uintptr_t)aic_rt_slot_at(tables[i], 0) | tables[i]->slot_size;
        check(place % AIC_RT_CACHE_LINE == 0, "a slot shares a line", i);
    }
    return 0;
}
"#;
    let dir = tempdir().expect("tempdir");
    build_runtime_harness(dir.path(), HARNESS);
    let output = std::process::Command::new(dir.path().join("harness")).output();
    let output = output.expect("run harness");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{}: {text}", output.status);
}

#[test]
fn stale_handles_do_not_disturb_a_slot_that_opens_at_the_same_time() {
    // One thread opens and closes objects in one slot. Three threads use its
    // handles, which are often closed already. Such a use must not touch the
    // slot: it could undo the opening of the next object, or lock it for ever.
    const HARNESS: &str = r#"#include "runtime.c"
typedef struct {
    const char* name;
    int64_t (*open)(int64_t* out_handle);
    int64_t (*use)(int64_t handle);
    int64_t (*close)(int64_t handle);
} Kind;

static int64_t open_map(int64_t* out) { return aic_rt_map_new(&aic_rt_map_strings, out); }
static int64_t use_map(int64_t handle) { int64_t size = 0; return aic_rt_map_size(handle, &size); }
static int64_t open_buffer(int64_t* out) { return aic_rt_buffer_new(8, out); }
static int64_t use_buffer(int64_t handle) { int64_t at = 0; return aic_rt_buffer_position(handle, &at); }
static int64_t open_arc(int64_t* out) { return aic_rt_conc_arc_new("x", 1, 1, out); }
static int64_t use_arc(int64_t handle) { int64_t n = 0; return aic_rt_conc_arc_strong_count(handle, &n); }

/* Maps and buffers use the spare slots of the thread, an Arc the free list. */
static const Kind kinds[] = {
    {"map", open_map, use_map, aic_rt_map_close},
    {"buffer", open_buffer, use_buffer, aic_rt_buffer_close},
    {"arc", open_arc, use_arc, aic_rt_conc_arc_release},
};
static const Kind* kind;
static _Atomic int64_t shared;
static atomic_int stop;

static void* user(void* unused) {
    while (!atomic_load(&stop)) {
        int64_t handle = atomic_load(&shared);
        for (int i = 0; handle != 0 && i < 20; ++i) {
            (void)kind->use(handle);
        }
    }
    return unused;
}

static void check(int ok, const char* what, int object) {
    if (!ok) {
        printf("%s %d: %s\n", kind->name, object, what);
        fflush(stdout);
        _exit(1);
    }
}

int main(int argc, char** argv) {
    kind = &kinds[argc > 1 ? atoi(argv[1]) : 0];
    pthread_t users[3];
    for (int i = 0; i < 3; ++i) {
        check(pthread_create(&users[i], NULL, user, NULL) == 0, "no thread", i);
    }
    for (int object = 0; object < 1000000; ++object) {
        int64_t handle = 0;
        check(kind->open(&handle) == 0, "cannot be opened", object);
        atomic_store(&shared, handle);
        check(kind->use(handle) == 0, "an open handle is refused", object);
        check(kind->close(handle) == 0, "cannot be closed", object);
        check(kind->use(handle) != 0, "a closed handle is accepted", object);
    }
    atomic_store(&stop, 1);
    for (int i = 0; i < 3; ++i) {
        pthread_join(users[i], NULL);
    }
    return 0;
}
"#;
    let dir = tempdir().expect("tempdir");
    build_runtime_harness(dir.path(), HARNESS);

    for (index, name) in ["map", "buffer", "arc"].iter().enumerate() {
        let mut child = std::process::Command::new(dir.path().join("harness"))
            .arg(index.to_string())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("run harness");
        // It needs about a second. A slot that stays locked never ends.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while child.try_wait().expect("poll harness").is_none() {
            if std::time::Instant::now() > deadline {
                child.kill().expect("stop harness");
                child.wait().expect("wait for harness");
                panic!("{name}: the thread that opens objects hangs");
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let output = child.wait_with_output().expect("harness output");
        assert!(
            output.status.success(),
            "{}{:?}",
            String::from_utf8_lossy(&output.stdout),
            output.status
        );
    }
}

#[cfg(not(windows))]
#[test]
fn a_close_between_the_wait_and_the_call_is_reported_as_a_close() {
    // On Linux, a close wakes a thread that waits for a listener, and the `accept` after
    // that fails with EINVAL. Other systems do not wake the thread. Here every wait lasts
    // until the close, so the close always comes between the wait and the next call.
    const HARNESS: &str = r#"#ifdef __linux__
#define _GNU_SOURCE 1
#include <sys/epoll.h>
#else
#include <sys/event.h>
#endif
#include <errno.h>
#include <poll.h>
#include <stdatomic.h>
#include <sys/socket.h>
#include <unistd.h>

static atomic_int is_shut_down;

static int test_shutdown(int fd, int how) {
    int rc = shutdown(fd, how);
    atomic_store(&is_shut_down, 1);
    return rc;
}

static void wait_for_shutdown(void) {
    while (!atomic_load(&is_shut_down)) {
        usleep(1000);
    }
}

#ifdef __linux__
static int test_poll(struct pollfd* pollers, nfds_t len, int timeout) {
    wait_for_shutdown();
    return poll(pollers, len, timeout);
}
static int test_epoll_wait(int epfd, struct epoll_event* events, int cap, int timeout) {
    wait_for_shutdown();
    return epoll_wait(epfd, events, cap, timeout);
}
#define epoll_wait(epfd, events, cap, timeout) test_epoll_wait(epfd, events, cap, timeout)
#else
static int test_poll(struct pollfd* pollers, nfds_t len, int timeout) {
    wait_for_shutdown();
    pollers[0].revents = pollers[0].events | POLLHUP;
    return 1;
}
static struct kevent watched;
static int test_kevent(const struct kevent* changes, struct kevent* events) {
    if (changes != NULL) {
        watched = changes[0];
        return 0;
    }
    wait_for_shutdown();
    events[0] = watched;
    events[0].flags = EV_EOF;
    return 1;
}
static int test_accept(void) {
    errno = atomic_load(&is_shut_down) ? EINVAL : EAGAIN;
    return -1;
}
#define kevent(kq, changes, len, events, cap, timeout) test_kevent(changes, events)
#define accept(fd, peer, peer_len) test_accept()
#endif
#define poll(pollers, len, timeout) test_poll(pollers, len, timeout)
#define shutdown(fd, how) test_shutdown(fd, how)
#include "runtime.c"

static int64_t open_listener(void) {
    int64_t handle = 0;
    (void)aic_rt_net_tcp_listen("127.0.0.1:0", 11, 11, &handle);
    return handle;
}

static void* accepts(void* handle) {
    int64_t client = 0;
    return (void*)(intptr_t)aic_rt_net_tcp_accept((int64_t)(intptr_t)handle, 20000, &client);
}

static void* receives(void* handle) {
    char* from = NULL;
    char* payload = NULL;
    int64_t from_len = 0;
    int64_t payload_len = 0;
    return (void*)(intptr_t)aic_rt_net_udp_recv_from(
        (int64_t)(intptr_t)handle, 16, 20000, &from, &from_len, &payload, &payload_len
    );
}

/* Returns when another thread works with the socket. */
static void wait_for_user(int64_t handle) {
    AIC_RT_USE_SOCKET(slot, handle);
    while (!aic_rt_slot_is_shared(slot)) {
        usleep(1000);
    }
}

static void check_call(const char* name, void* (*call)(void*), int64_t handle, int64_t (*close)(int64_t)) {
    pthread_t thread;
    void* error = NULL;
    atomic_store(&is_shut_down, 0);
    pthread_create(&thread, NULL, call, (void*)(intptr_t)handle);
    wait_for_user(handle);
    (void)close(handle);
    pthread_join(thread, &error);
    printf("%s %d\n", name, (int)(intptr_t)error);
}

int main(void) {
    alarm(60);
    int64_t udp = 0;
    (void)aic_rt_net_udp_bind("127.0.0.1:0", 11, 11, &udp);
    check_call("accept", accepts, open_listener(), aic_rt_net_tcp_close);
    check_call("receive", receives, udp, aic_rt_net_udp_close);

    /* The loop waits for the first listener when the second operation starts. */
    int64_t listeners[2] = {open_listener(), open_listener()};
    int64_t ops[2] = {0, 0};
    int64_t client = 0;
    atomic_store(&is_shut_down, 0);
    (void)aic_rt_net_async_accept_submit(listeners[0], 20000, &ops[0]);
    wait_for_user(listeners[0]);
    (void)aic_rt_net_async_accept_submit(listeners[1], 20000, &ops[1]);
    (void)aic_rt_net_tcp_close(listeners[1]);
    (void)aic_rt_net_tcp_close(listeners[0]);
    printf("async %d\n", (int)aic_rt_net_async_wait_int(ops[0], 20000, &client));
    printf("queued %d\n", (int)aic_rt_net_async_wait_int(ops[1], 20000, &client));
    /* This one was closed before the call. */
    (void)aic_rt_net_async_accept_submit(listeners[1], 20000, &ops[1]);
    printf("late %d\n", (int)aic_rt_net_async_wait_int(ops[1], 20000, &client));
    return 0;
}
"#;
    let dir = tempdir().expect("tempdir");
    build_runtime_harness(dir.path(), HARNESS);
    let output = std::process::Command::new(dir.path().join("harness"))
        .output()
        .expect("run harness");
    // 8 is ConnectionClosed.
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "accept 8\nreceive 8\nasync 8\nqueued 8\nlate 8\n",
        "{:?}",
        output.status
    );
}

#[cfg(not(windows))]
#[test]
fn the_worker_never_waits_with_a_descriptor_that_another_thread_closed() {
    // A cancel ends an operation while the worker prepares its next wait. After a close,
    // the number of the descriptor can stand for another file. The wrappers give the other
    // thread time for the close while the worker uses the descriptor.
    const HARNESS: &str = r#"#ifdef __linux__
#define _GNU_SOURCE 1
#include <sys/epoll.h>
#else
#include <sys/event.h>
#endif
#include <poll.h>
#include <stdatomic.h>
#include <sys/socket.h>
#include <unistd.h>

static atomic_int used_fd = -1;
static atomic_int closed_fd = -1;
static atomic_int uses_closed_fd;

static int test_close(int fd) {
    int rc = close(fd);
    if (fd == atomic_load(&used_fd)) {
        atomic_store(&closed_fd, fd);
    }
    return rc;
}

static void use_descriptor(int fd) {
    int none = -1;
    if (!atomic_compare_exchange_strong(&used_fd, &none, fd)) {
        return;
    }
    for (int i = 0; i < 300 && atomic_load(&closed_fd) != fd; ++i) {
        usleep(1000);
    }
    atomic_store(&uses_closed_fd, atomic_load(&closed_fd) == fd);
}

#ifdef __linux__
static int test_epoll_ctl(int epfd, int change, int fd, struct epoll_event* event) {
    use_descriptor(fd);
    return epoll_ctl(epfd, change, fd, event);
}
#define epoll_ctl(epfd, change, fd, event) test_epoll_ctl(epfd, change, fd, event)
#ifdef NO_POLLER
#define epoll_create1(flags) (-1)
#endif
#else
static int test_kevent(
    int kq, const struct kevent* changes, int len, struct kevent* events, int cap, const struct timespec* timeout
) {
    if (len > 0) {
        use_descriptor((int)changes[0].ident);
    }
    return kevent(kq, changes, len, events, cap, timeout);
}
#define kevent(kq, changes, len, events, cap, timeout) \
    test_kevent(kq, changes, len, events, cap, timeout)
#ifdef NO_POLLER
#define kqueue() (-1)
#endif
#endif
static int test_poll(struct pollfd* pollers, nfds_t len, int timeout) {
    use_descriptor(pollers[0].fd);
    return poll(pollers, len, timeout);
}
#define poll(pollers, len, timeout) test_poll(pollers, len, timeout)
#define close(fd) test_close(fd)
#include "runtime.c"

int main(void) {
    alarm(60);
    int64_t listener = 0;
    int64_t op = 0;
    int64_t client = 0;
    int64_t is_cancelled = 0;
    (void)aic_rt_net_tcp_listen("127.0.0.1:0", 11, 11, &listener);
    (void)aic_rt_net_async_accept_submit(listener, 20000, &op);
    while (atomic_load(&used_fd) < 0) {
        usleep(1000);
    }
    (void)aic_rt_net_async_cancel(op, &is_cancelled);
    printf("cancelled %d\n", (int)is_cancelled);
    printf("wait %d\n", (int)aic_rt_net_async_wait_int(op, 20000, &client));
    printf("close %d\n", (int)aic_rt_net_tcp_close(listener));
    /* The worker is done with the socket when it takes the next operation. */
    int64_t next = 0;
    (void)aic_rt_net_tcp_listen("127.0.0.1:0", 11, 11, &listener);
    (void)aic_rt_net_async_accept_submit(listener, 1, &next);
    printf("next %d\n", (int)aic_rt_net_async_wait_int(next, 20000, &client));
    printf("closed too early %d\n", atomic_load(&uses_closed_fd));
    return 0;
}
"#;
    for with_poller in [true, false] {
        let dir = tempdir().expect("tempdir");
        let define = if with_poller {
            ""
        } else {
            "#define NO_POLLER 1\n"
        };
        build_runtime_harness(dir.path(), &format!("{define}{HARNESS}"));
        let output = std::process::Command::new(dir.path().join("harness"))
            .output()
            .expect("run harness");
        // 9 is Cancelled, and 4 is Timeout.
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "cancelled 1\nwait 9\nclose 0\nnext 4\nclosed too early 0\n",
            "with a poller: {with_poller}, {:?}",
            output.status
        );
    }
}

#[test]
fn only_the_hashes_of_maps_have_the_seed_of_the_process() {
    let hashes = |body: &str| {
        let source = format!(
            "import std.map;\nimport std.traits;\n\nfn main() -> Int {{\n    let key = (\"a\", 1);\n    {body}\n    0\n}}\n"
        );
        let dir = tempdir().expect("tempdir");
        let file = dir.path().join("main.liy");
        fs::write(&file, source).expect("write source");
        let front = run_frontend(&file).expect("frontend");
        assert!(!has_errors(&front.diagnostics), "{:#?}", front.diagnostics);
        let llvm = emit_llvm(&lower_runtime_asserts(&front.ir), "main.liy")
            .expect("llvm")
            .llvm_ir;
        [
            "load i64, i64* getelementptr inbounds ([2 x i64], [2 x i64]* @aic_rt_map_seeds",
            "call i64 @aic_rt_map_text_hash(",
            "call i64 @aic_rt_string_hash(",
        ]
        .map(|call| llvm.contains(call))
    };
    assert_eq!(hashes("let _hash = key.hash();"), [false, false, true]);
    assert_eq!(
        hashes("let _map = map.insert(map.new_map(), key, 1);"),
        [true, true, false]
    );
}

#[test]
fn chosen_texts_cannot_make_a_map_slow() {
    // The hash that a program can see is known, so somebody can choose texts of
    // 16 bytes that all have the same one: for any first half, there is a second
    // half that leads to the wanted hash. A seed that is mixed into the finished
    // hash would not separate them, so maps have a hash with a seed of their own.
    const HARNESS: &str = r#"#include "runtime.c"
enum { COUNT = 4096 };

static int is_printable(uint64_t word) {
    for (int i = 0; i < 8; ++i) {
        unsigned char byte = (unsigned char)(word >> (8 * i));
        if (byte < 32 || byte > 126) {
            return 0;
        }
    }
    return 1;
}

int main(void) {
    int64_t map = 0;
    aic_rt_map_new(&aic_rt_map_strings, &map);
    uint64_t start = aic_rt_hash_mix(UINT64_C(0x243F6A8885A308D3), 16);
    int64_t known = 0;
    int count = 0;
    for (uint64_t n = 0; count < COUNT; ++n) {
        char text[17];
        snprintf(text, sizeof(text), "%08llu", (unsigned long long)n);
        uint64_t first = 0;
        memcpy(&first, text, 8);
        uint64_t second = aic_rt_hash_mix(start, first) ^ UINT64_C(0x6161616161616161);
        if (!is_printable(second)) {
            continue;
        }
        memcpy(text + 8, &second, 8);
        int64_t hash = aic_rt_string_hash(text, 16);
        known = count == 0 ? hash : known;
        if (hash != known) {
            printf("the texts have different hashes\n");
            return 1;
        }
        AicString key = {aic_rt_copy_bytes(text, 16), 16, 16};
        AicString value = {aic_rt_copy_bytes("x", 1), 1, 1};
        aic_rt_map_insert(
            &aic_rt_map_strings, map, aic_rt_map_text_hash(key.ptr, key.len), &key, &value
        );
        count += 1;
    }
    AicMapSlot* slot = (AicMapSlot*)aic_rt_slot_lock(&aic_rt_maps, map);
    size_t steps = 0;
    AicMapIndex index = aic_rt_map_index(slot);
    for (size_t at = 0; at <= slot->index_mask; ++at) {
        uint32_t number = aic_rt_map_index_get(index, at);
        if (number != 0) {
            steps += (at - aic_rt_map_home(slot, slot->hashes[number - 1])) & slot->index_mask;
        }
    }
    printf("%zu entries, %zu steps\n", slot->len, steps);
    return slot->len == COUNT && steps < 4 * COUNT ? 0 : 1;
}
"#;
    let dir = tempdir().expect("tempdir");
    build_runtime_harness(dir.path(), HARNESS);
    let output = std::process::Command::new(dir.path().join("harness"))
        .output()
        .expect("run harness");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

/// `map.update` compares as often as `map.get`: once for a key with a hash of its own.
#[test]
fn an_update_of_a_map_searches_once() {
    const HARNESS: &str = r#"#include "runtime.c"
static int compared;

static int64_t eq(const void* left, const void* right) {
    compared += 1;
    return *(const int64_t*)left == *(const int64_t*)right;
}

static const AicRtMapType type = {7, AIC_RT_MAP_KEY_OTHER, 8, 8, 8, 16, NULL, NULL, eq, NULL};

int main(void) {
    int64_t map = 0;
    aic_rt_map_new(&type, &map);
    for (int64_t n = 0; n < 200; ++n) {
        int64_t key = n % 100;
        int64_t hash = key + 10;
        int64_t first = 1000;
        int64_t held = 0;
        int64_t value = 0;
        AicMapPlace place;
        compared = 0;
        aic_rt_map_take(&type, map, hash, &key, &first, &held, &value, &place);
        value += key;
        aic_rt_map_put_back(&type, map, hash, &held, &value, place.entry, place.changes);
        int64_t len = 0;
        aic_rt_map_size(map, &len);
        if (compared != (n < 100 ? 0 : 1) || held != key || len != (n < 100 ? n + 1 : 100)) {
            printf("key %d: %d compared, %d entries\n", (int)key, compared, (int)len);
            return 1;
        }
    }
    for (int64_t key = 0; key < 100; ++key) {
        int64_t value = 0;
        if (!aic_rt_map_get(&type, map, key + 10, &key, &value) || value != 1000 + 2 * key) {
            printf("key %d has %d\n", (int)key, (int)value);
            return 1;
        }
    }
    return 0;
}
"#;
    let dir = tempdir().expect("tempdir");
    build_runtime_harness(dir.path(), HARNESS);
    let output = std::process::Command::new(dir.path().join("harness"))
        .output()
        .expect("run harness");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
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

/// The number after `name` in the text of a node.
fn number_of(node: &str, name: &str) -> u64 {
    let (_, rest) = node.split_once(name).expect(node);
    let digits = rest.split(|c: char| !c.is_ascii_digit()).next();
    digits.expect("digits").parse().expect("a number")
}

/// The types in a structure type of LLVM.
fn parts_of(ty: &str) -> Vec<&str> {
    let inner = ty.strip_prefix('{').and_then(|ty| ty.strip_suffix('}'));
    let mut depth = 0;
    let parts = inner.expect("a structure").split(|c: char| {
        match c {
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => depth -= 1,
            _ => {}
        }
        c == ',' && depth == 0
    });
    parts.map(str::trim).collect()
}

/// The runtime returns a number for each error, and the program makes the variant from it.
/// Some variants of `JsonError` have a text, which is empty then: all variants share the
/// same bytes, so nothing else would make it empty.
#[test]
fn an_error_from_a_number_has_an_empty_payload() {
    let llvm = emit_checked_with(
        r#"
import std.json;

fn main() -> Int {
    match decode_float(encode_string("abc")) { Ok(_) => 1, Err(_) => 0 }
}
"#,
        CodegenOptions::default(),
    );
    let lines: Vec<_> = llvm.lines().collect();
    assert!(lines
        .iter()
        .any(|line| line.contains(" zeroinitializer, i8 %")));
    // Without an empty value at the start, the payload comes next.
    for (index, line) in lines.iter().enumerate() {
        if line.contains(" undef, i8 %") {
            let (value, _) = line.trim().split_once(" = ").expect("a register");
            let gets_payload = |line: &&str| line.contains(&format!(" {value}, "));
            assert!(
                lines[index + 1..].iter().take(9).any(gets_payload),
                "{line}"
            );
        }
    }
}

/// The debug information has the size of each type and the offset of each part as a
/// number. clang says what the numbers are, also for the processor of another machine.
#[test]
fn debug_records_place_each_member_once_for_each_alignment() {
    let fields = (0..1024)
        .map(|i| format!("f{i}: Int"))
        .collect::<Vec<_>>()
        .join(", ");
    let source = format!(
        "struct Record {{ {fields} }}
        fn inspect(a: Record, b: Record) -> Int {{ a.f1023 + b.f0 }}
        fn main() -> Int {{ 0 }}"
    );
    super::debug_types::FIELD_PLACEMENTS.set(0);
    let plain = emit_checked(&source);
    assert!(!plain.contains("!DICompositeType"));
    assert_eq!(super::debug_types::FIELD_PLACEMENTS.get(), 0);
    let llvm = emit_checked_with(
        &source,
        CodegenOptions {
            debug_info: true,
            debug_variables: true,
            ..ALL_FUNCTIONS
        },
    );
    assert_eq!(super::debug_types::FIELD_PLACEMENTS.get(), 2 * 1024);
    let members: Vec<_> = llvm
        .lines()
        .filter(|line| line.contains("DW_TAG_member"))
        .collect();
    assert_eq!(members.len(), 1024);
    for (index, member) in members.into_iter().enumerate() {
        assert!(member.contains(&format!("name: \"f{index}\"")));
        assert!(member.ends_with(&format!("size: 64, offset: {})", 64 * index)));
    }
    assert!(llvm.contains("name: \"Record\", size: 65536,"));
}

#[test]
fn debug_records_distinguish_concrete_types_and_both_i128_alignments() {
    let llvm = emit_checked_with(
        r#"
struct Empty {}
struct Inner[T] { a: Int8, b: T, c: Char }
struct Outer { first: Inner[Int128], next: Inner[Int128], short: Inner[Int8] }
fn inspect(pair: Outer, empty: Empty) -> Int { 0 }
fn main() -> Int { 0 }
"#,
        CodegenOptions {
            debug_info: true,
            debug_variables: true,
            ..ALL_FUNCTIONS
        },
    );
    let old = super::debug_types::with_old_layout(&llvm);
    for (text, stride, size) in [(&llvm, 384, 896), (&old, 256, 576)] {
        let scalar = text
            .lines()
            .find_map(|line| {
                line.strip_suffix(
                    " = !DIBasicType(name: \"char32_t\", size: 32, encoding: DW_ATE_UTF)",
                )
            })
            .expect("the debugger reads one 32-bit code point");
        assert!(text.contains(&format!(
            "!DIDerivedType(tag: DW_TAG_typedef, name: \"Char\", baseType: {scalar})"
        )));
        assert!(text.contains("name: \"Empty\", size: 8, elements: !{}"));
        assert!(text.contains("name: \"Inner[Int8]\", size: 64,"));
        assert!(text.contains(&format!("name: \"Inner[Int128]\", size: {stride},")));
        assert!(text.contains(&format!("name: \"Outer\", size: {size},")));
        let next = text
            .lines()
            .find(|line| line.contains("name: \"next\", baseType:"))
            .unwrap();
        assert!(next
            .split(" ; ")
            .next()
            .unwrap()
            .ends_with(&format!("size: {stride}, offset: {stride})")));
    }
}

#[test]
fn debug_information_has_the_layout_of_clang() {
    // The parts of a struct in LLVM and the members in the debug information are the same
    // list. Only the flag for `drop` has no member. Every payload in Choice shares the area.
    const FIELDS_OF_ENUMS: [(&str, &[usize]); 2] =
        [("choice", &[0, 1, 1, 1, 1, 1]), ("link", &[0, 0])];
    let llvm = emit_checked_with(
        r#"
import std.vec;
import std.box;

struct Small { a: Int8, b: Int16, c: Bool, d: Char, e: Float32, f: Int }
struct Wide { a: Int8, big: Int128, c: Char }
struct Outer { a: Bool, wide: Wide, small: Small, names: Vec[String], f: Fn(Int) -> Int }
enum Choice { One(Int8), Big(UInt128), Text(String), Boxed(Box[Small]), Pair(Outer) }
struct Dropped { a: Bool, b: Int16 }
trait Drop[T] { fn drop(self: T) -> (); }
impl Drop[Dropped] { fn drop(self: Dropped) -> () { () } }

fn show(small: Small, wide: Wide, outer: Outer, choice: Choice, link: Option[Box[Small]], dropped: Dropped) -> Int {
    let pair = (true, wide.big, 'x');
    let text = "text";
    let list = [small];
    0
}
fn main() -> Int { 0 }
"#,
        CodegenOptions {
            debug_info: true,
            debug_variables: true,
            functions: FunctionSet::All,
            ..CodegenOptions::default()
        },
    );
    let (clang, toolchain) = super::resolve_clang_binary().expect("clang");
    let dir = tempdir().expect("tempdir");
    let architecture = std::env::consts::ARCH;
    let targets = [
        None,
        Some("x86_64-unknown-linux-gnu"),
        Some("aarch64-unknown-linux-gnu"),
    ];
    for target in targets {
        let is_old = super::debug_types::has_old_layout(target, &toolchain);
        let llvm = match is_old {
            true => super::debug_types::with_old_layout(&llvm),
            false => llvm.clone(),
        };
        let node = |id: &str| {
            let head = format!("!{id} = ");
            let node = llvm.lines().find(|line| line.starts_with(&head));
            node.unwrap_or_else(|| panic!("no node {id}"))
        };
        let field = |node: &str, name: &str| {
            let (_, rest) = node.split_once(name).expect(name);
            rest.split([',', ')']).next().expect(name).to_string()
        };

        let named = llvm.lines().filter_map(|line| line.split_once(" = type "));
        let named: BTreeMap<&str, &str> = named.collect();
        let definitions = named
            .iter()
            .map(|(name, ty)| format!("{name} = type {ty}\n"));
        let mut constants: String = definitions.collect();
        let mut wanted = Vec::new();
        for line in llvm.lines() {
            let Some((_, declared)) = line.split_once("@llvm.dbg.declare(metadata ") else {
                continue;
            };
            let (ty, rest) = declared.split_once("* %").expect("a type");
            let whole = named.get(ty).copied().unwrap_or(ty);
            if !(whole.starts_with('{') && whole.ends_with('}')) {
                continue;
            }
            let variable = node(&field(rest, "metadata !"));
            let of_type = node(&field(variable, " type: !"));
            let (_, members) = of_type.split_once("elements: !{").expect("members");
            let (members, _) = members.split_once('}').expect("members");
            let mut numbers = vec![number_of(of_type, " size: ") / 8];
            let members = members.split(", ");
            let offsets = members.map(|id| number_of(node(&id[1..]), " offset: ") / 8);
            numbers.extend(offsets);

            // The first address is the end of the value, so it is the size.
            let mut values = vec![format!(
                "i64 ptrtoint ({ty}* getelementptr ({ty}, {ty}* null, i32 1) to i64)"
            )];
            let of_enum = FIELDS_OF_ENUMS.iter().find(|(name, _)| {
                let name = format!("name: \"{name}\"");
                variable.contains(&name)
            });
            let fields = match of_enum {
                Some((_, fields)) => fields.to_vec(),
                None => (0..numbers.len() - 1).collect(),
            };
            let parts = parts_of(whole);
            for index in fields {
                let part = parts[index];
                values.push(format!(
                    "i64 ptrtoint ({part}* getelementptr ({ty}, {ty}* null, i32 0, i32 {index}) to i64)"
                ));
            }
            constants.push_str(&format!(
                "@c{} = constant [{} x i64] [{}]\n",
                wanted.len(),
                values.len(),
                values.join(", ")
            ));
            wanted.push((variable, numbers));
        }
        for name in [
            "small", "wide", "outer", "choice", "link", "dropped", "pair", "text", "list",
        ] {
            let name = format!("name: \"{name}\"");
            assert!(wanted.iter().any(|(it, _)| it.contains(&name)), "{name}");
        }

        fs::write(dir.path().join("c.ll"), constants).expect("write constants");
        let mut command = std::process::Command::new(&clang);
        command.current_dir(dir.path()).arg("-w");
        command.args(target.map(|target| format!("--target={target}")));
        let output = command
            .args(["-S", "c.ll", "-o", "-"])
            .output()
            .expect("run clang");
        let text = String::from_utf8_lossy(&output.stdout);
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{errors}");
        for (index, (variable, numbers)) in wanted.iter().enumerate() {
            // `_c0:` and then `.quad 0+48` or `.xword 0+48 // comment` for each number.
            let mut lines = text.lines();
            let label = format!("c{index}:");
            let is_label = |line: &str| line.trim_start_matches('_').starts_with(&label);
            assert!(lines.any(is_label), "no {label} in {text}");
            let found = lines.take(numbers.len()).map(|line| {
                let value = line.split_whitespace().nth(1).expect(line);
                let terms = value
                    .split('+')
                    .map(|term| term.parse::<u64>().expect(line));
                terms.sum::<u64>()
            });
            let found = found.collect::<Vec<_>>();
            let target = target.unwrap_or(architecture);
            assert_eq!(&found, numbers, "{target}: {variable}");
        }
    }
}

/// Without the layout in front of the module, a place on the stack for a 128-bit integer had an
/// alignment of 8, and a program could stop on x86-64 (defect 238).
#[test]
fn a_place_on_the_stack_has_the_alignment_of_the_target() {
    let (clang, toolchain) = super::resolve_clang_binary().expect("clang");
    let dir = tempdir().expect("tempdir");
    // What `clang` makes of the module, or nothing when it does not know the target.
    let read = |module: &str, target: Option<&str>| {
        fs::write(dir.path().join("a.ll"), module).expect("write a module");
        let mut command = std::process::Command::new(&clang);
        command.args(target.map(|target| format!("--target={target}")));
        command.args(["-O0", "-w", "-S", "-emit-llvm", "-o", "-", "a.ll"]);
        let output = command.current_dir(dir.path()).output().expect("run clang");
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        output.status.success().then_some(text)
    };
    let alignments = |text: &str| -> Vec<String> {
        let ends = text.lines().filter_map(|line| line.split_once(", align "));
        ends.map(|(_, align)| align.to_string()).collect()
    };
    let types = [
        "i128",
        "{ i8, i128 }",
        "i64",
        "{ i8, i8* }",
        "double",
        "i32",
    ];
    let code = types.iter().enumerate().map(|(at, ty)| {
        format!("  %p{at} = alloca {ty}\n  %v{at} = load {ty}, {ty}* %p{at}\n  store {ty} %v{at}, {ty}* %p{at}\n")
    });
    let code: String = code.collect();
    let module = format!("define i32 @main() {{\n{code}  ret i32 0\n}}\n");
    let targets = [
        None,
        Some("x86_64-unknown-linux-gnu"),
        Some("aarch64-unknown-linux-gnu"),
        Some("x86_64-apple-darwin"),
        Some("arm64-apple-darwin"),
        Some("wasm32-unknown-unknown"),
    ];
    for target in targets {
        let options = CompileOptions {
            target_triple: target.map(str::to_string),
            opt_level: OptimizationLevel::O2,
            ..CompileOptions::default()
        };
        let input = super::ClangInput::new(
            &module,
            super::ArtifactKind::Exe,
            &options,
            RuntimeInstrumentationOptions::default(),
            super::debug_types::has_old_layout(target, &toolchain),
        );
        let [(_, ours)] = &input.modules()[..] else {
            panic!("one module");
        };
        let Some(found) = read(ours, target) else {
            // The clang of Apple has no WebAssembly.
            assert_eq!(target, Some("wasm32-unknown-unknown"));
            continue;
        };
        // `clang` writes its own layout into the result.
        let layout = found
            .lines()
            .find(|line| line.starts_with("target datalayout"));
        let (_, rest) = ours.split_once('\n').expect("a line");
        let wanted = read(&format!("{}\n{rest}", layout.expect("a layout")), target);
        let wanted = alignments(&wanted.expect("the module with the layout of clang"));
        assert!(wanted.len() >= 3 * types.len(), "{target:?}: {found}");
        assert_eq!(alignments(&found), wanted, "{target:?}");
    }
}

#[test]
fn each_part_of_a_program_starts_with_the_layout() {
    let function = |at: usize| {
        let line = "  store i64 1, i64* %p\n".repeat(200);
        format!("define internal void @aic_f{at}(i64* %p) {{\n{line}  ret void\n}}\n")
    };
    let calls = |at| format!("  call void @aic_f{at}(i64* null)\n");
    let functions: String = (0..300).map(function).collect();
    let calls: String = (0..300).map(calls).collect();
    let module = format!("{functions}define i32 @main() {{\n{calls}  ret i32 0\n}}\n");
    let options = CompileOptions {
        target_triple: Some("x86_64-unknown-linux-gnu".to_string()),
        ..CompileOptions::default()
    };
    let checks = RuntimeInstrumentationOptions::default();
    let input = super::ClangInput::new(&module, super::ArtifactKind::Exe, &options, checks, false);
    let modules = input.modules();
    assert!(modules.len() > 1, "one module");
    let layout = "target datalayout = \"e-i64:64-i128:128\"\n";
    for (name, text) in modules {
        assert!(text.starts_with(layout), "{name}: {text:.200}");
    }
}

#[test]
fn an_option_without_a_number_chooses_each_field_of_its_payload() {
    let llvm = emit_checked(
        r#"
import std.box;
import std.vec;

trait Shape { fn area(self: Self) -> Int; }

fn total(shapes: Vec[dyn Shape], cells: Vec[Box[Int]]) -> Int {
    let mut sum = 0;
    for one in shapes { sum += one.area(); };
    for one in cells { sum += *one; };
    match cells.get(1) { Some(one) => sum + *one, None => sum }
}
"#,
    );
    // LLVM 18 does not see through `select i1 %found, { i8*, i8* } %item, ...`.
    for ty in ["{ i8*, i8* }", "{ i64 }"] {
        let whole = format!(", {ty} ");
        let mut selects = llvm.lines().filter(|line| line.contains(" = select i1 "));
        assert!(!selects.any(|line| line.contains(&whole)), "{ty}: {llvm}");
    }
    let body = function_body(&llvm, "aic_total");
    let checks = body.matches("@aic_mem_panic_if_empty(").count();
    assert!(checks >= 3, "{checks} checks: {body}");
}

/// What the clang of this machine makes of `llvm`.
fn optimize(llvm: &str) -> String {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.ll");
    fs::write(&file, llvm).expect("write the code");
    let (clang, _) = super::resolve_clang_binary().expect("clang");
    let mut command = std::process::Command::new(&clang);
    command.args(["-O2", "-w", "-S", "-emit-llvm", "-o", "-"]);
    let output = command.arg(&file).output().expect("run clang");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// `Option[dyn T]` cost 13 % of the time of a loop on Linux when its items were chosen as a whole
/// (#646). LLVM 18 kept that choice, and with it a second test for each item. Newer versions
/// remove it. The number of instructions hardly changes, so `make program-speed` cannot see it.
#[test]
fn clang_removes_the_choice_of_an_item_from_each_loop() {
    let source = r#"
import std.box;
import std.string;
import std.vec;

trait Shape { fn area(self: Self) -> Int; }
struct Row { name: String, cells: Vec[Int], at: Int }
enum Kind { Empty, Number(Int), Text(String), Many(Vec[Int]) }

fn shapes(items: Vec[dyn Shape]) -> Int { let mut sum = 0; for it in items { sum += it.area(); }; sum }
fn boxes(items: Vec[Box[Int]]) -> Int { let mut sum = 0; for it in items { sum += *it; }; sum }
fn maybe(items: Vec[Option[Box[Int]]]) -> Int {
    let mut sum = 0;
    for it in items { sum += match it { Some(one) => *one, None => 1 }; };
    sum
}
fn texts(items: Vec[String]) -> Int { let mut sum = 0; for it in items { sum += len(it); }; sum }
fn lists(items: Vec[Vec[Int]]) -> Int { let mut sum = 0; for it in items { sum += it.len; }; sum }
fn rows(items: Vec[Row]) -> Int { let mut sum = 0; for it in items { sum += it.at + it.cells.len; }; sum }
fn kinds(items: Vec[Kind]) -> Int {
    let mut sum = 0;
    for it in items {
        sum += match it { Empty => 0, Number(n) => n, Text(text) => len(text), Many(list) => list.len };
    };
    sum
}
fn pairs(items: Vec[(String, Int)]) -> Int { let mut sum = 0; for it in items { sum += it.1; }; sum }
fn main() -> Int { 0 }
"#;
    let optimized = optimize(&emit_checked(source));
    for name in [
        "shapes", "boxes", "maybe", "texts", "lists", "rows", "kinds", "pairs",
    ] {
        let body = function_body(&optimized, &format!("aic_{name}"));
        let is_whole = |line: &str| {
            let choice = line.split_once(" = select i1 ");
            choice.is_some_and(|(_, choice)| choice.contains(", { ") || choice.contains(", %type."))
        };
        assert!(!body.lines().any(is_whole), "{name}: {body}");
    }
}

/// The first write of a loop asks whether the list has one owner, and the others do not even look
/// at the answer (#652). A loop where another owner can come still looks.
#[test]
fn clang_asks_for_the_owner_in_front_of_a_loop() {
    let source = r#"
import std.vec;

struct Point { x: Int, y: Float }

fn cross(from: Vec[Bool], step: Int) -> Vec[Bool] {
    let mut list = from;
    let mut at = step;
    while at < 5000 { list[at] = false; at += step; };
    list
}
fn tally(from: Vec[Int], limit: Int) -> Vec[Int] {
    let mut list = from;
    for i in 0..limit { list[i % 16] += i; };
    list
}
fn shift(from: Vec[Point], limit: Int) -> Vec[Point] {
    let mut list = from;
    for i in 0..limit { list[i].x = i; };
    list
}
fn keep(from: Vec[Int], limit: Int) -> Vec[Vec[Int]] {
    let mut list = from;
    let mut all: Vec[Vec[Int]] = [];
    for i in 0..limit { list[i] = i; if i % 100 == 99 { all = all.push(list); } else { () }; };
    all
}
fn main() -> Int { 0 }
"#;
    let optimized = optimize(&emit_checked(source));
    for (name, looks) in [
        ("cross", false),
        ("tally", false),
        ("shift", false),
        ("keep", true),
    ] {
        let body = function_body(&optimized, &format!("aic_{name}"));
        assert_eq!(body.contains("phi i1 "), looks, "{name}: {body}");
        // Without a turn, nothing asks and nothing copies.
        let calls = body.matches("@aic_rt_vec_element_marked(").count();
        assert_eq!(calls, 1, "{name}: {body}");
    }
}

/// `push` in a loop asks for the owner once, and later ones only look at the mark (#713).
#[test]
fn clang_keeps_the_owner_from_one_push_to_the_next() {
    let source = r#"
import std.string;
import std.vec;

fn numbers(limit: Int) -> Vec[Int] {
    let mut list: Vec[Int] = [];
    for i in 0..limit { list = list.push(i); };
    list
}
fn texts(from: Vec[String]) -> Vec[String] {
    let mut list: Vec[String] = [];
    for text in from { list = vec.push(list, text); };
    list
}
fn keep(limit: Int) -> Vec[Vec[Int]] {
    let mut list: Vec[Int] = [];
    let mut all: Vec[Vec[Int]] = [];
    for i in 0..limit { list = list.push(i); all = all.push(list); };
    all
}
fn functions(limit: Int) -> Vec[Fn() -> Int] {
    let mut list: Vec[Fn() -> Int] = [];
    for i in 0..limit { list = list.push(|| -> Int { i }); };
    list
}
fn main() -> Int { 0 }
"#;
    let llvm = emit_checked(source);
    for (name, marks) in [("numbers", 1), ("texts", 1), ("keep", 2), ("functions", 0)] {
        let body = function_body(&llvm, &format!("aic_{name}"));
        let calls = body.matches("@aic_mem_vec_marked_push_").count();
        assert_eq!(calls, marks, "{name}: {body}");
    }
    let optimized = optimize(&llvm);
    // Each push is in the place of its call, also with several of them in a module, and the later
    // turns of a loop only look at the mark.
    for name in ["numbers", "texts", "keep"] {
        let body = function_body(&optimized, &format!("aic_{name}"));
        let mut calls = body
            .lines()
            .filter(|line| line.contains("@aic_mem_vec_marked_push_"));
        assert!(calls.all(|line| line.contains("_slow(")), "{name}: {body}");
    }
    let body = function_body(&optimized, "aic_numbers");
    assert!(body.contains("phi i1 "), "{body}");
    assert_eq!(body.matches("load atomic ").count(), 1, "{body}");
}

/// The length of a list is known after `push`, although the runtime can make the buffer (#713).
/// So a loop over all elements needs no check of the index.
#[test]
fn clang_knows_the_length_after_a_push() {
    let source = r#"
import std.vec;

fn updates(turns: Int) -> Int {
    let mut list: Vec[Int] = [];
    for i in 0..300 { list = list.push(i); };
    for _ in 0..turns { for i in 0..300 { list[i] += 1; }; };
    list[299]
}
fn reserved(turns: Int) -> Int {
    let mut list: Vec[Int] = vec.reserve(vec.new_vec(), 300);
    for i in 0..300 { list = list.push(i); };
    for _ in 0..turns { for i in 0..300 { list[i] = list[i] + 1; }; };
    list[299]
}
fn literal(turns: Int) -> Int {
    let mut list = [1, 2, 3, 4];
    for _ in 0..turns { for i in 0..4 { list[i] += 1; }; };
    list[3]
}
fn too_short(turns: Int) -> Int {
    let mut list: Vec[Int] = [];
    for i in 0..299 { list = list.push(i); };
    for _ in 0..turns { for i in 0..300 { list[i] += 1; }; };
    list[0]
}
fn main() -> Int { 0 }
"#;
    let optimized = optimize(&emit_checked(source));
    let checks = |name: &str| {
        let body = function_body(&optimized, &format!("aic_{name}"));
        body.matches("index out of bounds").count() + body.matches("@aic_rt_panic(").count()
    };
    // What is left is the panic of an addition that is too large.
    let without = checks("updates");
    assert_eq!(checks("reserved"), without);
    assert_eq!(checks("literal"), without);
    assert!(checks("too_short") > without);
}

/// `list[i].x += e` looks for the item once: it reads and writes at the same address (#705).
#[test]
fn a_change_with_an_operator_looks_for_the_item_once() {
    let source = r#"
import std.vec;

struct Point { x: Int, y: Float }
struct Row { cells: Vec[Int], at: Point }

fn number(from: Vec[Int], i: Int) -> Vec[Int] { let mut list = from; list[i] += 2; list }
fn field(from: Vec[Point], i: Int) -> Vec[Point] { let mut list = from; list[i].y *= 2.0; list }
fn deep(from: Vec[Row], i: Int) -> Vec[Row] { let mut list = from; list[i].cells[i] %= 3; list }
fn bits(from: Vec[UInt8], i: Int) -> Vec[UInt8] { let mut list = from; list[i] <<= 1; list }
fn main() -> Int { 0 }
"#;
    let llvm = emit_checked(source);
    for (name, lists) in [("number", 1), ("field", 1), ("deep", 2), ("bits", 1)] {
        let body = function_body(&llvm, &format!("aic_{name}"));
        let calls = |part: &str| body.matches(&format!("@aic_mem_vec_{part}_")).count();
        assert_eq!(calls("read"), 0, "{name}: {body}");
        assert_eq!(calls("own") + calls("marked"), lists, "{name}: {body}");
    }
}

/// A write to an item keeps the length of the list, also when the list gets a buffer of its own.
/// So the index of a `for` loop needs no check, and the writes to two fields next to each other
/// become one. A single write in front of a load of both made a loop two times slower (#705).
#[test]
fn clang_sees_that_a_write_keeps_the_length() {
    let source = r#"
import std.vec;

struct Body { x: Float, y: Float, vx: Float, vy: Float }

fn moved(from: Vec[Body], dx: Float, dy: Float) -> Vec[Body] {
    let mut list = from;
    for i in 0..list.len { list[i].vx -= dx; list[i].vy -= dy; };
    list
}
fn main() -> Int { 0 }
"#;
    let optimized = optimize(&emit_checked(source));
    let body = function_body(&optimized, "aic_moved");
    assert!(!body.contains("@aic_rt_panic("), "{body}");
    // Only the first turn, which asks for the owner, can write one field at a time.
    assert!(body.contains("store <2 x double> "), "{body}");
    assert!(body.matches("store double ").count() <= 2, "{body}");
}

/// A literal has as many items as its text, and a write keeps the length. So LLVM can see how
/// often a loop over a small list turns (#705).
#[test]
fn clang_knows_the_length_of_a_list_from_a_literal() {
    let source = r#"
import std.vec;

fn one(a: Int) -> Int { let list = [a]; list.len }
fn many(a: Int) -> Int { let list = [a, a, a, a, a, a, a]; list.len }
fn texts(a: Int) -> Int { let list = [f"{a}", "b", f"c{a}"]; list.len }
fn changed(a: Int) -> Int { let mut list = [a, 2, 3]; list[a] += 7; list[a] = 1; list.len }
fn main() -> Int { 0 }
"#;
    let optimized = optimize(&emit_checked(source));
    for (name, len) in [("one", 1), ("many", 7), ("texts", 3), ("changed", 3)] {
        let body = function_body(&optimized, &format!("aic_{name}"));
        let result = body.lines().find(|line| line.starts_with("  ret "));
        assert_eq!(result, Some(&*format!("  ret i64 {len}")), "{body}");
    }
}

#[test]
fn only_a_direct_integer_comparison_selects_the_byte_sort() {
    let code = emit_checked(
        r#"
import std.vec;
fn ascending(xs: Vec[Int]) -> Vec[Int] {
    vec.sort(xs, |a: Int, b: Int| -> Bool { a < b })
}
fn descending(xs: Vec[Int]) -> Vec[Int] {
    vec.sort(xs, |a: Int, b: Int| -> Bool { b < a })
}
fn checked(xs: Vec[Int]) -> Vec[Int] {
    vec.sort(xs, |a: Int, b: Int| -> Bool { let delta = a - b; a < b })
}
fn narrow(xs: Vec[Int32]) -> Vec[Int32] {
    vec.sort(xs, |a: Int32, b: Int32| -> Bool { a < b })
}
fn main() -> Int { 0 }
"#,
    );
    for name in ["ascending", "descending", "checked", "narrow"] {
        let body = find_define_block(&code, &format!("@aic_{name}("));
        assert_eq!(
            body.contains("sort_ascending_int"),
            name == "ascending",
            "{body}"
        );
    }
}
