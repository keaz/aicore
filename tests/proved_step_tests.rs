//! The additions and subtractions without a check at run time: which ones they are, and that
//! `liyana check --show-checks` says the same as the code of the program.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use liyana::checks::{program_checks, FunctionChecks, Reported};
use liyana::codegen::{emit_llvm_with_resolution_and_options, ArtifactKind, LinkOptions};
use liyana::driver::{FrontendOptions, FrontendOutput};
use liyana::ir;
use tempfile::tempdir;

mod support;

use support::library::driver::run_frontend_without_tests;

/// In a function `left_..` no step has a check. In a function `kept_..` the last one has.
const STEPS: &str = r#"import std.env;
import std.io;
import std.string;
import std.vec;

struct Span { low: Int, high: Int } invariant 0 <= low && low <= high && high <= 1000

struct Cell { n: Int }

struct Guard { name: String }

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

impl Drop[Guard] {
    fn drop(self: Guard) -> () effects { io } capabilities { io } { println_str(self.name); }
}

extern "C" fn labs(value: Int) -> Int effects { io } ensures result >= 0 && result < 100;

fn left_below_a_bound(n: Int) -> Int {
    let mut i = 0;
    while i < n { i += 1; };
    i
}

fn left_up_to_the_largest(n: Int) -> Int {
    let mut i = n;
    while i != 9223372036854775807 { i = i + 1; };
    i
}

fn left_with_any_step(n: Int, by: Int) -> Int {
    let mut i = 0;
    if by > 0 && by <= n {
        while i <= n - by { i = i + by; };
    };
    i
}

fn left_with_early_exits(v: Vec[Int]) -> Int {
    let mut seen = 0;
    for x in v {
        if seen >= v.len() { return seen; };
        if x < 0 { continue; };
        if x == 7 { break; };
        seen += 1;
    };
    seen
}

fn left_down_to_the_smallest(n: Int) -> Int {
    let mut i = n;
    while i > -9223372036854775807 - 1 { i -= 1; if i < 5 { break; }; };
    i
}

fn left_small(n: UInt8) -> UInt8 { if n < 255u8 { n + 1u8 } else { n } }

fn left_unsigned(n: UInt64) -> UInt64 { if n > 0u64 { n - 1u64 } else { n } }

fn left_in_a_branch(n: Int, m: Int) -> Int {
    let mut i = n;
    if i < m { i += 1; };
    i
}

fn left_with_a_type[T](v: Vec[T], n: Int) -> Int { if n < v.len() { n + 1 } else { 0 } }

fn kept_inclusive(n: Int) -> Int {
    let mut i = 9223372036854775800;
    while i <= n { i += 1; };
    i
}

fn kept_small_inclusive(n: UInt8) -> UInt8 { if n <= 255u8 { n + 1u8 } else { n } }

fn kept_at_zero(n: UInt64) -> UInt64 { if n >= 0u64 { n - 1u64 } else { n } }

fn kept_by_data(v: Vec[Int]) -> Int {
    let mut at = 0;
    for x in v { if at < 9000000000000000000 { at += x; }; };
    at
}

fn kept_after_a_change(n: Int, more: Int) -> Int {
    let mut i = n;
    if i < 10 {
        i = more;
        i += 1;
    };
    i
}

fn kept_after_a_new_list(v: Vec[Int], n: Int) -> Int {
    let mut w = v;
    let mut i = n;
    if i < w.len() {
        i = 9223372036854775807 - w.len();
        w = w.push(1);
        w = w.push(2);
        i += w.len();
    };
    i
}

fn set(cell: RefMut[Cell], n: Int) -> () { cell.n = n; }

fn kept_behind_a_reference(n: Int) -> Int {
    let mut cell = Cell { n: 0 };
    if cell.n < 10 {
        set(&mut cell, n);
        cell.n += 1;
    };
    cell.n
}

fn kept_with_an_invariant(span: Span) -> Int { span.high + 1 }

fn kept_with_a_c_function(n: Int) -> Int effects { io } capabilities { io } {
    unsafe { labs(n) } + 1
}

fn kept_with_a_claim_of_std(text: String, n: Int) -> Int {
    match string.index_of(text, "x") {
        Some(at) => at + 1,
        None => n,
    }
}

fn kept_counter(v: Vec[Int]) -> Int {
    let mut found = 0;
    let mut go = true;
    while go { found += 1; go = found != v.len(); };
    found
}

fn kept_wide(n: Int128) -> Int128 { if n < 10i128 { n + 1i128 } else { n } }

fn kept_product(n: Int) -> Int { if n > 0 && n < 10 { n * 2 } else { 0 } }

fn kept_negation(n: Int) -> Int { if n > 0 { -n } else { n } }

fn main() -> Int effects { io, env } capabilities { io, env } {
    let largest = 9223372036854775807;
    let _guard = Guard { name: "the end" };
    print_int(left_with_a_type([1u8], 0));
    match env.args().len() {
        2 => print_int(kept_inclusive(largest)),
        3 => print_int(kept_small_inclusive(255u8) as Int),
        4 => print_int(if kept_at_zero(0u64) > 5u64 { 1 } else { 2 }),
        5 => print_int(kept_by_data([5, largest])),
        6 => print_int(kept_after_a_change(0, largest)),
        7 => print_int(kept_after_a_new_list([1], 0)),
        8 => print_int(kept_behind_a_reference(largest)),
        _ => print_int(left_up_to_the_largest(largest - 3)),
    };
    0
}
"#;

/// The functions that `main` of [`STEPS`] calls with values that overflow, by the number of
/// arguments of the program.
const OVERFLOWS: [&str; 7] = [
    "kept_inclusive",
    "kept_small_inclusive",
    "kept_at_zero",
    "kept_by_data",
    "kept_after_a_change",
    "kept_after_a_new_list",
    "kept_behind_a_reference",
];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn front_of(file: &Path) -> FrontendOutput {
    let front = run_frontend_without_tests(file, FrontendOptions::default()).expect("a program");
    let errors = front.diagnostics.iter().filter(|it| it.is_error());
    assert_eq!(errors.count(), 0, "{}", file.display());
    front
}

/// `liyana check --show-checks=all` for the functions of the package.
fn report_of(front: &FrontendOutput) -> Vec<FunctionChecks> {
    program_checks(front, &root(), &mut Reported::default()).functions
}

fn checks_in(function: &FunctionChecks) -> Vec<bool> {
    let places = function.places.iter();
    places.filter_map(|place| place.has_check).collect()
}

/// The lines and columns of the overflow checks of a function, in order.
type Places = Vec<(usize, usize)>;

/// The place in a call of `aic_rt_panic`, whose fourth and fifth operands are `i64 13` and
/// `i64 39`. Both are 0 in the functions of `std`.
fn place_in(call: &str) -> (usize, usize) {
    let operands = call.split(", ").skip(3).take(2);
    let numbers = operands.map(|it| it.trim_start_matches("i64 ").parse().expect("a number"));
    let numbers: Vec<usize> = numbers.collect();
    (numbers[0], numbers[1])
}

/// The overflow checks in the code of each function that `with_code` has or that they reach.
/// A generic function is there for each instance.
fn checks_in_code(
    front: &FrontendOutput,
    with_code: BTreeSet<ir::SymbolId>,
) -> Vec<(ir::SymbolId, Places)> {
    let link = LinkOptions::default();
    let program = front.lowered_with_code(ArtifactKind::Exe, &link, with_code);
    let resolution = Some(&front.resolution);
    let options = Default::default();
    let code = emit_llvm_with_resolution_and_options(&program, resolution, &front.file, options);
    let code = code.expect("the code");
    let mut found: BTreeMap<_, Places> = BTreeMap::new();
    let mut name = "";
    let mut is_in_check = false;
    for line in code.llvm_ir.lines() {
        if let Some(rest) = line.strip_prefix("define ") {
            let rest = rest.split_once('@').expect("a name").1;
            name = rest.split('(').next().expect("a name").trim_matches('"');
        }
        if line.starts_with("int_overflow") && line.ends_with(':') {
            is_in_check = true;
        }
        if is_in_check && line.contains("@aic_rt_panic(") {
            found.entry(name).or_default().push(place_in(line));
            is_in_check = false;
        }
    }
    let instances = code.instances.iter();
    let of = |(name, it): (&String, &liyana::codegen::Instance)| {
        let mut places = found.get(name.as_str()).cloned().unwrap_or_default();
        places.sort_unstable();
        (it.function, places)
    };
    instances.map(of).collect()
}

/// The functions of the program with the file and the line of each.
fn functions_of(front: &FrontendOutput) -> BTreeMap<ir::SymbolId, (String, usize, &ir::Function)> {
    let mut texts = BTreeMap::new();
    let mut found = BTreeMap::new();
    for (index, item) in front.ir.items.iter().enumerate() {
        let module = front.item_modules[index].as_ref().map(|it| it.join("."));
        let file = module.and_then(|it| front.module_files.get(&it));
        let file = file.unwrap_or(&front.file);
        for func in item.functions() {
            let text = texts
                .entry(file.to_string())
                .or_insert_with(|| fs::read_to_string(file).unwrap_or_default());
            let line = 1 + text[..func.span.start].matches('\n').count();
            let name = Path::new(file).file_name().expect("a file");
            let name = name.to_string_lossy().into_owned();
            found.insert(func.symbol, (name, line, func));
        }
    }
    found
}

/// The checks that the report says, by the file and the line of the function.
type Said = BTreeMap<(String, usize), Places>;

fn said_by(report: &[FunctionChecks]) -> Said {
    let checks = |function: &FunctionChecks| {
        let places = function.places.iter();
        let places = places.filter(|it| it.has_check == Some(true));
        let mut places: Places = places.map(|it| (it.line, it.column)).collect();
        places.sort_unstable();
        places
    };
    let name = |file: &str| file.rsplit('/').next().unwrap_or(file).to_string();
    let functions = report.iter();
    functions
        .map(|it| ((name(&it.file), it.line), checks(it)))
        .collect()
}

/// Compares the code of `front` with the reports. Returns how many functions it looked at.
fn compare(front: &FrontendOutput, with_code: BTreeSet<ir::SymbolId>, said: &Said) -> usize {
    let functions = functions_of(front);
    let mut compared = 0;
    for (symbol, in_code) in checks_in_code(front, with_code) {
        let Some((file, line, func)) = functions.get(&symbol) else {
            continue;
        };
        // A closure has code of its own, and the report has its places in the function.
        let text = fs::read_to_string(&front.file).unwrap_or_default();
        let is_own = front.file.ends_with(file.as_str());
        if is_own && text[func.span.start..func.span.end].contains('|') {
            continue;
        }
        let Some(said) = said.get(&(file.clone(), *line)) else {
            continue;
        };
        let name = format!("{file}:{line}: {}", func.name);
        assert_eq!(in_code.len(), said.len(), "{name}");
        if !in_code.contains(&(0, 0)) {
            assert_eq!(in_code, *said, "{name}");
        }
        compared += 1;
    }
    compared
}

#[test]
fn a_step_has_no_check_only_when_the_compiler_shows_it() {
    let folder = tempdir().expect("a folder");
    let file = folder.path().join("main.aic");
    fs::write(&file, STEPS).expect("write the program");
    let front = front_of(&file);
    let report = report_of(&front);
    let mut seen = 0;
    for function in &report {
        let checks = checks_in(function);
        if function.key.starts_with("left_") {
            assert!(
                !checks.is_empty() && !checks.contains(&true),
                "{function:#?}"
            );
            seen += 1;
        }
        if function.key.starts_with("kept_") {
            assert_eq!(checks.last(), Some(&true), "{function:#?}");
            seen += 1;
        }
    }
    assert_eq!(
        seen,
        STEPS.matches("\nfn left_").count() + STEPS.matches("\nfn kept_").count()
    );
    let compared = compare(&front, front.package_functions(), &said_by(&report));
    assert!(compared >= seen, "{compared} of {seen}");
}

/// Also the clean-up after the panic is that of a build that keeps all checks.
#[test]
fn an_overflow_without_a_proof_stops_the_program_at_its_place() {
    let folder = tempdir().expect("a folder");
    let file = folder.path().join("main.aic");
    fs::write(&file, STEPS).expect("write the program");
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let build = |name: &str, checks_proofs: &str| {
        let program = folder.path().join(name);
        let mut command = Command::new(support::liyana());
        command.args(["build", "--release"]).arg(&file);
        command.arg("-o").arg(&program);
        let out = command.env("LIYANA_CHECK_PROOFS", checks_proofs).output();
        let out = out.expect("run aic");
        assert!(out.status.success(), "{}", text(&out.stderr));
        program
    };
    let programs = [build("normal", "0"), build("with_all_checks", "1")];
    let run = |arguments: usize| {
        let outputs = programs.each_ref().map(|program| {
            let mut command = Command::new(program);
            // A stack trace has the name of the program and addresses.
            command.env("LIYANA_BACKTRACE", "0");
            let out = command.args(vec!["x"; arguments]).output().expect("run it");
            (out.status.code(), text(&out.stdout), text(&out.stderr))
        });
        assert_eq!(outputs[0], outputs[1]);
        outputs[0].clone()
    };
    let report = report_of(&front_of(&file));
    for (index, name) in OVERFLOWS.iter().enumerate() {
        let function = report.iter().find(|it| it.key == *name);
        let mut places = function.expect("a function").places.iter().rev();
        let place = places.find(|it| it.has_check == Some(true));
        let place = place.expect("a check");
        let (_, output, message) = run(index + 1);
        assert_eq!(output, "1\nthe end\n", "{name}");
        assert!(message.contains("integer_overflow{"), "{name}: {message}");
        let at = format!("main.aic:{}:{}", place.line, place.column);
        assert!(message.contains(&at), "{name} at {at}: {message}");
    }
    let (code, output, _) = run(0);
    assert_eq!(code, Some(0));
    assert_eq!(output, "1\n9223372036854775807\nthe end\n");
}

/// The functions of `std`, and the programs whose speed is measured.
#[test]
fn the_list_of_checks_says_the_same_as_the_code() {
    let files = |folder: &str| {
        let files = fs::read_dir(root().join(folder)).expect("a folder");
        let files = files.map(|it| it.expect("a file").path());
        let mut files: Vec<_> = files
            .filter(|it| it.extension().is_some_and(|it| it == "aic"))
            .collect();
        files.sort();
        files
    };
    let mut said = Said::new();
    let mut compared = 0;
    for file in files("std") {
        let front = front_of(&file);
        let report = said_by(&report_of(&front));
        compared += compare(&front, front.package_functions(), &report);
        said.extend(report);
    }
    assert!(compared > 30, "{compared}");
    for file in files("benchmarks/speed") {
        let front = front_of(&file);
        let own = said_by(&report_of(&front));
        let name = file.file_stem().expect("a name").to_string_lossy();
        // Nobody can prove these: `3 * n + 1`, and the sum of the numbers in a list.
        if ["collatz", "updates"].contains(&&*name) {
            assert!(own.values().flatten().count() > 0, "{name}: {own:?}");
        }
        let mut said = said.clone();
        said.extend(own);
        let compared = compare(&front, BTreeSet::new(), &said);
        // `groups` has only `main`, and it has a closure.
        assert!(compared > 0 || name == "groups", "{}", file.display());
    }
}
