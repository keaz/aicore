use std::fs;
use std::path::Path;

use liyana::formatter::format_program;
use liyana::ir_builder::build;

mod support;

use support::library::parser::parse;

fn run_golden_case(file_name: &str) {
    let path = Path::new("tests/golden").join(file_name);
    let source = fs::read_to_string(&path).expect("read golden file");

    let (program, diags) = parse(&source, &path.to_string_lossy());
    assert!(diags.is_empty(), "unexpected diagnostics: {diags:#?}");
    let ir1 = build(&program.expect("program"));

    let printed = format_program(&ir1);
    assert_eq!(printed, source, "formatter mismatch for {}", file_name);

    let (program2, diags2) = parse(&printed, &path.to_string_lossy());
    assert!(
        diags2.is_empty(),
        "roundtrip parse diagnostics: {diags2:#?}"
    );
    let ir2 = build(&program2.expect("program"));

    let j1 = serde_json::to_value(&ir1).expect("json ir1");
    let j2 = serde_json::to_value(&ir2).expect("json ir2");
    assert_eq!(j1, j2, "IR changed on roundtrip for {}", file_name);
}

#[test]
fn golden_case01_simple_fn() {
    run_golden_case("case01_simple_fn.aic");
}

#[test]
fn golden_case02_if_expr() {
    run_golden_case("case02_if_expr.aic");
}

#[test]
fn golden_case03_option_match() {
    run_golden_case("case03_option_match.aic");
}

#[test]
fn golden_case04_effects() {
    run_golden_case("case04_effects.aic");
}

#[test]
fn golden_case05_contracts() {
    run_golden_case("case05_contracts.aic");
}

#[test]
fn golden_case06_struct_invariant() {
    run_golden_case("case06_struct_invariant.aic");
}

#[test]
fn golden_case07_enum() {
    run_golden_case("case07_enum.aic");
}

#[test]
fn golden_case08_generics() {
    run_golden_case("case08_generics.aic");
}

#[test]
fn golden_case09_module_import() {
    run_golden_case("case09_module_import.aic");
}

#[test]
fn golden_case10_match_bool() {
    run_golden_case("case10_match_bool.aic");
}

#[test]
fn golden_case11_result_match() {
    run_golden_case("case11_result_match.aic");
}

#[test]
fn golden_case12_async_await() {
    run_golden_case("case12_async_await.aic");
}

#[test]
fn golden_case13_trait_impl() {
    run_golden_case("case13_trait_impl.aic");
}

#[test]
fn golden_case14_result_propagation() {
    run_golden_case("case14_result_propagation.aic");
}

#[test]
fn golden_case15_mutability_borrow() {
    run_golden_case("case15_mutability_borrow.aic");
}

#[test]
fn golden_case16_match_or_guard() {
    run_golden_case("case16_match_or_guard.aic");
}

#[test]
fn golden_case17_loop_control() {
    run_golden_case("case17_loop_control.aic");
}

#[test]
fn golden_case18_type_alias_const() {
    run_golden_case("case18_type_alias_const.aic");
}

#[test]
fn golden_case19_for_in_loop() {
    run_golden_case("case19_for_in_loop.aic");
}

#[test]
fn golden_case20_where_bounds() {
    run_golden_case("case20_where_bounds.aic");
}

#[test]
fn golden_case21_tuple_types() {
    run_golden_case("case21_tuple_types.aic");
}

#[test]
fn golden_case22_struct_methods() {
    run_golden_case("case22_struct_methods.aic");
}

#[test]
fn golden_case23_trait_methods() {
    run_golden_case("case23_trait_methods.aic");
}

#[test]
fn golden_case24_borrow_checker_completeness() {
    run_golden_case("case24_borrow_checker_completeness.aic");
}

#[test]
fn golden_case25_place_assignment() {
    run_golden_case("case25_place_assignment.aic");
}

#[test]
fn golden_case26_block_expressions() {
    run_golden_case("case26_block_expressions.aic");
}

#[test]
fn golden_case27_unit_variants() {
    run_golden_case("case27_unit_variants.aic");
}

#[test]
fn golden_case28_pattern_lets() {
    run_golden_case("case28_pattern_lets.aic");
}

#[test]
fn golden_case29_variant_fields() {
    run_golden_case("case29_variant_fields.aic");
}

#[test]
fn golden_case30_indexing() {
    run_golden_case("case30_indexing.aic");
}

#[test]
fn golden_case31_numeric_casts() {
    run_golden_case("case31_numeric_casts.aic");
}

#[test]
fn golden_case32_loop_labels() {
    run_golden_case("case32_loop_labels.aic");
}

#[test]
fn golden_case33_ranges_and_patterns() {
    run_golden_case("case33_ranges_and_patterns.aic");
}

#[test]
fn golden_case34_closures() {
    run_golden_case("case34_closures.aic");
}

#[test]
fn golden_case35_type_arguments() {
    run_golden_case("case35_type_arguments.aic");
}

#[test]
fn golden_case36_tuple_structs() {
    run_golden_case("case36_tuple_structs.aic");
}

#[test]
fn golden_case37_strings() {
    run_golden_case("case37_strings.aic");
}

/// Parse diagnostics for common mistakes (`tests/golden/diagnostics/*.aic`).
/// Each case has a `.expected` file with the code, position, message, help
/// and fixes of every diagnostic. Applying the fixes must give a program
/// that parses without diagnostics. Set `LIYANA_BLESS=1` to rewrite the
/// expected files.
#[test]
fn golden_parse_diagnostics_for_common_mistakes() {
    let dir = Path::new("tests/golden/diagnostics");
    let mut cases = fs::read_dir(dir)
        .expect("read diagnostics dir")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "aic"))
        .collect::<Vec<_>>();
    cases.sort();
    assert!(!cases.is_empty());
    let bless = std::env::var_os("LIYANA_BLESS").is_some();
    for case in cases {
        let source = fs::read_to_string(&case).expect("read case");
        let file = case.file_name().unwrap().to_string_lossy().to_string();
        let (_, diags) = parse(&source, &file);
        assert!(!diags.is_empty(), "{file}: expected diagnostics");
        let mut rendered = String::new();
        let mut edits = Vec::new();
        for diag in &diags {
            let span = &diag.spans[0];
            let (line, col) = liyana::diagnostics::offset_to_line_col(&source, span.start);
            rendered.push_str(&format!(
                "{} {}:{} {}\n",
                diag.code, line, col, diag.message
            ));
            for help in &diag.help {
                rendered.push_str(&format!("  help: {help}\n"));
            }
            for fix in &diag.suggested_fixes {
                let (Some(start), Some(end), Some(replacement)) =
                    (fix.start, fix.end, fix.replacement.as_ref())
                else {
                    continue;
                };
                rendered.push_str(&format!(
                    "  fix: {:?} -> {:?}\n",
                    &source[start..end],
                    replacement
                ));
                edits.push(liyana::diag_fixes::FixEdit {
                    file: file.clone(),
                    start,
                    end,
                    replacement: replacement.clone(),
                    message: fix.message.clone(),
                });
            }
        }
        let expected_path = case.with_extension("expected");
        if bless {
            fs::write(&expected_path, &rendered).expect("write expected");
        } else {
            let expected = fs::read_to_string(&expected_path)
                .unwrap_or_else(|_| panic!("missing {}", expected_path.display()));
            assert_eq!(rendered, expected, "diagnostics changed for {file}");
        }
        if !edits.is_empty() {
            let fixed = liyana::diag_fixes::apply_text_edits(&source, &edits).expect("apply");
            let (_, after) = parse(&fixed, &file);
            assert!(
                after.is_empty(),
                "{file}: fixes leave diagnostics:\n{fixed}\n{after:#?}"
            );
        }
    }
}
