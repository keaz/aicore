//! Check/build parity gate.
//!
//! Every `.aic` source under `examples/` and `tests/` that passes the
//! checker must also lower through code generation without an `E5xxx`
//! diagnostic, except the codes in `REACHABLE_CODEGEN_CODES`, which are
//! documented in `docs/diagnostic-codes.md` as reachable after a clean
//! `liyana check`, and the generated module must not use `void` as a value
//! type (clang rejects it). Agents rely on `liyana check` as the fast gate, so
//! a program it accepts must build.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;

use liyana::codegen::{
    emit_llvm_with_resolution_and_options, CodegenOptions, EnumStorage, FunctionSet,
};
use liyana::diagnostics::Severity;
use liyana::driver::has_errors;

mod support;

use support::library::driver::run_frontend;

/// The code generator also looks at the functions that nothing calls, as `liyana check` does.
const ALL_FUNCTIONS: CodegenOptions = CodegenOptions {
    debug_info: false,
    debug_variables: false,
    functions: FunctionSet::All,
    enums: EnumStorage::Pointers64,
};

/// Codegen diagnostics that may follow a clean `liyana check`, with the reason
/// in `docs/diagnostic-codes.md`. Keep this list in sync with that page.
const REACHABLE_CODEGEN_CODES: &[&str] = &[
    // Mutual polymorphic recursion (`f[T]` -> `g[Option[T]]` -> `f`), which
    // the checker only detects in its direct form (E1293).
    "E5037",
];

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn collect_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if name.starts_with('.') || name == "target" || name == "node_modules" {
                continue;
            }
            collect_sources(&path, out);
        } else if path.extension().map(|ext| ext == "aic").unwrap_or(false) {
            out.push(path);
        }
    }
}

/// Returns `Some(codes)` with the `E5xxx` codes codegen reported for a
/// source that passed the checker, plus a `void-value` entry for each line
/// of the generated module that uses `void` as a value type (clang rejects
/// those, #510). Returns `None` when the checker rejected the source.
fn codegen_codes_after_clean_check(path: &Path) -> Option<Vec<String>> {
    let front = run_frontend(path).ok()?;
    if has_errors(&front.diagnostics) {
        return None;
    }
    let lowered = front.lowered();
    let file = path.to_string_lossy().to_string();
    match emit_llvm_with_resolution_and_options(
        &lowered,
        Some(&front.resolution),
        &file,
        ALL_FUNCTIONS,
    ) {
        Ok(output) => Some(
            void_value_uses(&output.llvm_ir)
                .into_iter()
                .map(|line| format!("void-value {line}"))
                .collect(),
        ),
        Err(diagnostics) => Some(
            diagnostics
                .into_iter()
                .filter(|diag| matches!(diag.severity, Severity::Error))
                .map(|diag| format!("{} {}", diag.code, diag.message))
                .collect(),
        ),
    }
}

#[test]
fn every_source_that_passes_check_also_lowers_in_codegen() {
    let root = repo_root();
    let mut sources = Vec::new();
    collect_sources(&root.join("examples"), &mut sources);
    collect_sources(&root.join("tests"), &mut sources);
    sources.sort();
    assert!(sources.len() > 200, "found only {} sources", sources.len());

    let workers = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(8);
    let (tx, rx) = mpsc::channel();
    let chunks = sources
        .chunks(sources.len().div_ceil(workers))
        .map(|chunk| chunk.to_vec())
        .collect::<Vec<_>>();
    let mut handles = Vec::new();
    for chunk in chunks {
        let tx = tx.clone();
        handles.push(
            thread::Builder::new()
                .stack_size(64 * 1024 * 1024)
                .spawn(support::corpus::in_new_thread(move || {
                    for path in chunk {
                        let result = codegen_codes_after_clean_check(&path);
                        tx.send((path, result)).expect("send result");
                    }
                }))
                .expect("spawn worker"),
        );
    }
    drop(tx);

    let mut checked = 0usize;
    let mut violations = Vec::new();
    for (path, result) in rx {
        let Some(codes) = result else {
            continue;
        };
        checked += 1;
        let unexpected = codes
            .into_iter()
            .filter(|entry| {
                let code = entry.split_whitespace().next().unwrap_or_default();
                code == "void-value"
                    || (code.starts_with("E5") && !REACHABLE_CODEGEN_CODES.contains(&code))
            })
            .collect::<Vec<_>>();
        if !unexpected.is_empty() {
            let rel = path
                .strip_prefix(&root)
                .unwrap_or(&path)
                .display()
                .to_string();
            violations.push(format!("{rel}: {}", unexpected.join("; ")));
        }
    }
    for handle in handles {
        handle.join().expect("worker panicked");
    }
    assert!(checked > 150, "only {checked} sources passed the checker");
    violations.sort();
    assert!(
        violations.is_empty(),
        "{} source(s) pass `liyana check` but fail in codegen:\n{}",
        violations.len(),
        violations.join("\n")
    );
}

fn frontend_for_source(
    source: &str,
) -> (liyana::driver::FrontendOutput, PathBuf, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(&path, source).expect("write source");
    let front = run_frontend(&path).expect("frontend");
    (front, path, dir)
}

fn error_codes(front: &liyana::driver::FrontendOutput) -> Vec<String> {
    front
        .diagnostics
        .iter()
        .filter(|diag| matches!(diag.severity, Severity::Error))
        .map(|diag| diag.code.clone())
        .collect()
}

fn codegen_error_codes(front: &liyana::driver::FrontendOutput, path: &Path) -> Vec<String> {
    let lowered = front.lowered();
    match emit_llvm_with_resolution_and_options(
        &lowered,
        Some(&front.resolution),
        &path.to_string_lossy(),
        ALL_FUNCTIONS,
    ) {
        Ok(_) => Vec::new(),
        Err(diagnostics) => diagnostics.into_iter().map(|diag| diag.code).collect(),
    }
}

#[test]
fn an_error_of_a_build_names_the_file_of_the_function() {
    // `E5037` is an error that only a build finds. Each file has it on another line. An
    // instance of a function in `main.aic` is made while `loops.aic` is generated.
    let looping = |name: &str| {
        format!(
            "pub fn {name}[T](x: T, n: Int) -> Int {{ if n == 0 {{ 0 }} else {{ {name}_next(Some(x), n - 1) }} }}\nfn {name}_next[T](x: T, n: Int) -> Int {{ {name}(x, n) }}\n"
        )
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let src = dir.path().join("src");
    fs::create_dir_all(&src).expect("create src");
    let files = [
        (
            "aic.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.aic\"\n".to_string(),
        ),
        (
            "src/loops.aic",
            format!(
                "module app.loops;\n\n// This file is longer.\n{}\npub trait Step[S] {{ fn step(self: S) -> Int; }}\npub fn run[S: Step](s: S) -> Int {{ s.step() }}\n",
                looping("far")
            ),
        ),
        (
            "src/main.aic",
            format!(
                "module app.main;\nimport app.loops;\n{}struct One[T] {{ value: T }}\nimpl[T] Step[One[T]] {{ fn step(self: One[T]) -> Int {{ near(self.value, 1) }} }}\nfn main() -> Int {{ far(1, 1) + run(One {{ value: 1 }}) }}\n",
                looping("near")
            ),
        ),
    ];
    for (name, text) in &files {
        fs::write(dir.path().join(name), text).expect("write file");
    }
    let main = src.join("main.aic");
    for input in [main.as_path(), dir.path()] {
        let front = run_frontend(input).expect("frontend");
        assert!(error_codes(&front).is_empty(), "{:#?}", front.diagnostics);
        let llvm = emit_llvm_with_resolution_and_options(
            &front.lowered(),
            Some(&front.resolution),
            &input.to_string_lossy(),
            ALL_FUNCTIONS,
        );
        let errors = llvm
            .err()
            .expect("the program needs endlessly many instances");
        let found: Vec<_> = errors
            .iter()
            .map(|error| {
                let span = &error.spans[0];
                let text = fs::read_to_string(&span.file).expect("the file of the error");
                let name = Path::new(&span.file).file_name().expect("name");
                let call = text[span.start..].split('(').next().expect("call");
                (error.code.as_str(), name.to_owned(), call.to_string())
            })
            .collect();
        assert_eq!(
            found,
            [
                ("E5037", "loops.aic".into(), "far_next".to_string()),
                ("E5037", "main.aic".into(), "near_next".to_string())
            ],
            "{errors:#?}"
        );
    }
}

#[test]
fn literal_suffixes_survive_imports() {
    // Suffix metadata used to live in a per-parse table keyed by byte
    // offsets, so parsing an imported module dropped the entry file's
    // suffixes: `300u8` passed the checker and `65u8` lowered as `Int`.
    let (front, _path, _dir) = frontend_for_source(
        "import std.vec;\n\nfn main() -> Int {\n    let x = 300u8;\n    0\n}\n",
    );
    assert_eq!(error_codes(&front), vec!["E1204".to_string()]);

    let (front, path, _dir) = frontend_for_source(
        "import std.vec;\n\nfn main() -> Int {\n    let mut raw: Vec[UInt8] = new_vec();\n    raw = push(raw, 65u8);\n    raw = push(raw, 7u8);\n    vec_len(raw)\n}\n",
    );
    assert!(error_codes(&front).is_empty(), "{:#?}", front.diagnostics);
    assert!(codegen_error_codes(&front, &path).is_empty());
}

#[test]
fn qualified_std_calls_run_converting_wrappers() {
    // `proc.wait(handle)` takes a `ProcHandle` and returns a
    // `ProcExitStatus`; it must call the std wrapper, not lower straight to
    // the `Int`-based intrinsic.
    let (front, path, _dir) = frontend_for_source(
        "import std.proc;\n\nfn check(handle: ProcHandle) -> Int effects { proc } capabilities { proc } {\n    let running = match proc.is_running(handle) {\n        Ok(flag) => if flag { 1 } else { 0 },\n        Err(_) => 0,\n    };\n    let waited = match proc.wait(handle) {\n        Ok(_) => 1,\n        Err(_) => 0,\n    };\n    running + waited\n}\n\nfn main() -> Int effects { proc, env } capabilities { proc, env } {\n    match proc.spawn(\"true\") { Ok(process) => check(process), Err(_) => 0 }\n}\n",
    );
    assert!(error_codes(&front).is_empty(), "{:#?}", front.diagnostics);
    assert!(codegen_error_codes(&front, &path).is_empty());
}

#[test]
fn resolved_typed_holes_build() {
    let (front, path, _dir) = frontend_for_source(
        "struct Counter {\n    value: _,\n}\n\nfn plus_one(x: _) -> _ {\n    let y: _ = x + 1;\n    y\n}\n\nfn main() -> Int {\n    let counter = Counter { value: 41 };\n    plus_one(counter.value)\n}\n",
    );
    assert!(error_codes(&front).is_empty(), "{:#?}", front.diagnostics);
    assert!(codegen_error_codes(&front, &path).is_empty());
}

#[test]
fn block_bodied_match_arms_ending_in_constructors_build() {
    // A match arm `{ ...; Ctor(..) }` passes the arm's expected type on to the
    // block's tail. Before, `Ok(y)` and `Err(m)` lowered without it and
    // codegen reported E5016 on a program `liyana check` accepts.
    let (front, path, _dir) = frontend_for_source(
        "fn pick(o: Option[Int]) -> Result[Int, String] {\n    let x = match o {\n        Some(v) => { let y = v + 1; Ok(y) },\n        None => { let m = \"none\"; Err(m) },\n    };\n    x\n}\n\nfn wrap(o: Option[Int]) -> Option[Int] {\n    let x: Option[Int] = match o {\n        None => { let z = 0; None },\n        Some(v) => { let y = v * 2; Some(y) },\n    };\n    x\n}\n\nfn main() -> Int {\n    match pick(wrap(Some(20))) { Ok(v) => v, Err(_) => 0 }\n}\n",
    );
    assert!(error_codes(&front).is_empty(), "{:#?}", front.diagnostics);
    assert!(codegen_error_codes(&front, &path).is_empty());
}

#[test]
fn block_bodied_match_arms_with_wrong_types_still_fail_check() {
    // Passing the expected type to block tails in codegen must not hide real
    // type errors: the checker still rejects arms that disagree, a payload
    // that does not fit an annotated `let`, and one that does not fit the
    // return type.
    let cases = [
        (
            "fn f(o: Option[Int]) -> Result[Int, String] {\n    match o {\n        Some(v) => { let y = v; Ok(y) },\n        None => { let s = \"x\"; Some(s) },\n    }\n}\n\nfn main() -> Int { 0 }\n",
            "E1221",
        ),
        (
            "fn f(o: Option[Int]) -> Option[Int] {\n    let x: Option[Int] = match o {\n        Some(v) => { let s = \"a\"; Some(s) },\n        None => { None },\n    };\n    x\n}\n\nfn main() -> Int { 0 }\n",
            "E1204",
        ),
        (
            "fn f(o: Option[Int]) -> Result[Int, String] {\n    match o {\n        Some(v) => { let s = \"a\"; Ok(s) },\n        None => { Err(\"n\") },\n    }\n}\n\nfn main() -> Int { 0 }\n",
            "E1202",
        ),
    ];
    for (source, code) in cases {
        let (front, _path, _dir) = frontend_for_source(source);
        assert_eq!(
            error_codes(&front),
            vec![code.to_string()],
            "{source}\n{:#?}",
            front.diagnostics
        );
    }
}

#[test]
fn closure_pattern_bindings_and_module_calls_build() {
    // #506: names bound by `match`, `if let`, `while let` and `let ... else`
    // inside a closure, and module-qualified calls (`map.size(m)`) inside a
    // closure, used to pass the checker and fail in codegen with E5031.
    let cases = [
        "fn main() -> Int {\n    let o: Option[Int] = Some(1);\n    let f = || -> Int { match o { Some(g) => g, None => 0 } };\n    f() - 1\n}\n",
        "fn main() -> Int {\n    let o: Option[Int] = Some(1);\n    let f = || -> Int { if let Some(g) = o { g } else { 0 } };\n    f() - 1\n}\n",
        "fn main() -> Int {\n    let o: Option[(Int, Int)] = Some((1, 2));\n    let f = |n: Int| -> Int {\n        let Some((a, b)) = o else { return 0; };\n        let mut cur: Option[Int] = Some(n);\n        let mut t = a + b;\n        while let Some(k) = cur { t = t + k; cur = if k > 0 { Some(k - 1) } else { None }; };\n        t\n    };\n    f(2)\n}\n",
        "import std.map;\n\nfn main() -> Int {\n    let m: Map[String, Int] = map.new_map();\n    let f = || -> Int { let m2 = map.insert(m, \"a\", 4); map.size(m2) };\n    f() - 1\n}\n",
    ];
    for source in cases {
        let (front, path, _dir) = frontend_for_source(source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }
}

/// Declarations for calls whose type arguments only the result names.
const RESULT_TYPED_ITEMS: &str = "import std.concurrent;\nimport std.vec;\nstruct Maker { n: Int }\nimpl Maker { fn make[T](self) -> Option[T] { None() } }\nfn blank[T]() -> Option[Vec[T]] { let v: Vec[T] = vec.new_vec(); Some(v) }\nfn nothing[T]() -> Option[T] { None() }\nfn fails[E]() -> Result[Int, E] { Ok(4) }\nfn deep[T]() -> Option[Option[T]] { Some(None()) }\nstruct Ends { both: (Sender[Int], Receiver[Int]) }\nfn use_ends(ends: (Sender[Int], Receiver[Int])) -> Int { 6 }\n";

#[test]
fn calls_typed_by_their_context_through_try_and_match_build() {
    // The checker did not pass a written type through `?` or `match` to a
    // generic call whose type arguments only the result names. The build
    // failed with `E5012`, or with `E5007` or `E5016` after it took the
    // instance of another call.
    let functions = [
        "fn go() -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } { let ends: (Sender[Int], Receiver[Int]) = try_channel()?; Ok(use_ends(ends)) }",
        "fn go() -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } { let (a, b): (Sender[String], Receiver[String]) = try_buffered_channel(8)?; let _sent = send(a, \"x\"); Ok(1) }",
        "fn go() -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } { let one = try_channel::[Int]()?; let two: (Sender[String], Receiver[String]) = try_channel()?; Ok(use_ends(one)) }",
        "fn go() -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } { let e = Ends { both: try_channel()? }; Ok(use_ends(e.both) + use_ends(try_channel()?)) }",
        "fn go() -> Result[(Sender[Int], Receiver[Int]), ConcurrencyError] effects { concurrency } capabilities { concurrency } { Ok(try_channel()?) }",
        "fn go() -> Int effects { concurrency } capabilities { concurrency } { let ends: (Sender[Int], Receiver[Int]) = match try_channel() { Ok(c) => c, Err(_) => { return 0; } }; use_ends(ends) }",
        "fn go() -> Option[Int] { let v: Vec[Int] = blank()?; Some(vec.vec_len(v)) }",
        "fn go() -> Option[Int] { let v = blank()?; Some(vec.vec_len(vec.push(v, 4))) }",
        "fn go() -> Option[Int] { let n: Int = deep()??; Some(n) }",
        "fn go() -> Result[Int, String] { let n = fails()?; Ok(n) }",
        "fn go() -> Int { let e: String = match fails() { Ok(_) => \"ok\", Err(e) => e }; 0 }",
        "fn go() -> Int { let Some(v) = blank() else { return 0; }; vec.vec_len(vec.push(v, 4)) }",
        "fn go() -> Int { let n: Int = match Maker { n: 1 }.make() { Some(n) => { n }, None => 5 }; n }",
        "fn go() -> Int { let f = || -> Option[Int] { let v: Vec[Int] = blank()?; Some(vec.vec_len(v)) }; match f() { Some(n) => n, None => 0 } }",
        "struct Pair { a: Int, b: Int }\nfn go() -> Int { let p: Option[Pair] = nothing(); let n: Int = match nothing() { Some(n) => n, None => 5 }; n }",
        "fn all[T](x: T) -> Option[Int] { let v: Vec[T] = blank()?; let w: Vec[T] = match blank() { Some(w) => w, None => vec.new_vec() }; Some(vec.vec_len(vec.push(v, x)) + vec.vec_len(w)) }\nfn go() -> Int { let a = all(1); let b = all(\"a\"); 0 }",
    ];
    for function in functions {
        let source = format!("{RESULT_TYPED_ITEMS}{function}\nfn main() -> Int {{ 0 }}\n");
        let (front, path, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).is_empty(),
            "{function}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{function}"
        );
    }
}

#[test]
fn calls_that_nothing_types_fail_check_once() {
    // These passed `liyana check`. Code generation failed, or took the instance
    // of another call.
    let bodies = [
        (
            "match nothing() { Some(_) => 1, None => 0 }",
            "`nothing::[Int]()`",
        ),
        (
            "if let Some(v) = blank() { vec.vec_len(v) } else { 0 }",
            "`blank::[Int]()`",
        ),
        ("blank(); 0", "`blank::[Int]()`"),
        ("(1, blank()).0", "`blank::[Int]()`"),
        (
            "match Maker { n: 1 }.make() { Some(_) => 1, None => 0 }",
            "`.make::[Int](..)`",
        ),
        (
            "let f = || -> Int { match nothing() { Some(_) => 1, None => 0 } }; f()",
            "`nothing::[Int]()`",
        ),
    ];
    let mut sources = bodies
        .map(|(body, help)| (format!("fn main() -> Int {{ {body} }}\n"), help))
        .to_vec();
    let effects = "effects { concurrency } capabilities { concurrency }";
    sources.push((
        format!("fn main() -> Int {effects} {{ let _ = close_sender(channel().0); 0 }}\n"),
        "`channel::[Int]()`",
    ));
    sources.push((format!("fn go() -> Result[Int, ConcurrencyError] {effects} {{ try_buffered_channel(8)?; Ok(1) }}\nfn main() -> Int {{ 0 }}\n"), "`try_buffered_channel::[Int](..)`"));
    for (source, help) in &sources {
        let (front, _path, _dir) = frontend_for_source(&format!("{RESULT_TYPED_ITEMS}{source}"));
        assert_eq!(
            error_codes(&front),
            vec!["E1212".to_string()],
            "{source}\n{:#?}",
            front.diagnostics
        );
        let open = front.diagnostics.iter().find(|diag| diag.code == "E1212");
        let open = open.expect("E1212");
        assert!(
            open.help.iter().any(|text| text.contains(help)),
            "{open:#?}"
        );
    }
    // The `let` around the call reports it already.
    let source = format!("{RESULT_TYPED_ITEMS}fn go() -> Option[Int] {{ let v = blank()?; Some(1) }}\nfn main() -> Int {{ 0 }}\n");
    let (front, _path, _dir) = frontend_for_source(&source);
    assert_eq!(error_codes(&front), vec!["E1204".to_string()]);
}

#[test]
fn type_parameters_that_only_the_call_can_name_have_to_be_written() {
    let items = "import std.vec;\ntrait Tag[T] { fn tag(self: T) -> Int; }\nimpl Tag[Int] { fn tag(self: Int) -> Int { 1 } }\ntrait Conv[T] { fn conv[B](self: T, n: Int) -> Int; fn keep[B](self: T, n: Int) -> Int; }\nimpl Conv[Int] { fn conv[B](self: Int, n: Int) -> Int { size::[B]() } fn keep[B](self: Int, n: Int) -> Int { n } }\nfn size[T]() -> Int { let v: Vec[T] = vec.new_vec(); vec.vec_len(v) }\nfn bounded[T: Tag](n: Int) -> Int { n }\nfn in_clause[T](n: Int) -> Int requires size::[T]() == 0 { n }\nfn unused[T](n: Int) -> Int { n }\nstruct Mark[T] { n: Int }\nfn kind[T](m: Mark[T]) -> Int { size::[T]() }\nfn has[T](o: Option[T]) -> Int { size::[T]() }\n";
    // `liyana check` accepted these. Code generation took `Int`, or the instance
    // of another call.
    let refused = [
        ("bounded(3)", "E1212", "`bounded::[Int](..)`"),
        ("in_clause(3)", "E1212", "`in_clause::[Int](..)`"),
        ("size()", "E1212", "`size::[Int]()`"),
        ("1.conv(3)", "E1212", "`.conv::[Int](..)`"),
        ("kind(Mark { n: 1 })", "E1212", "`kind::[Int](..)`"),
        ("has(None())", "E1212", "`has::[Int](..)`"),
        (
            "match Mark { n: 1 } { m => kind(m) }",
            "E1204",
            "type annotation",
        ),
    ];
    for (body, code, help) in refused {
        let source = format!("{items}fn main() -> Int {{ {body} }}\n");
        let (front, _path, _dir) = frontend_for_source(&source);
        let found = &front.diagnostics;
        assert_eq!(
            error_codes(&front),
            vec![code.to_string()],
            "{body}\n{found:#?}"
        );
        let error = found.iter().find(|diag| diag.code == code).expect(code);
        assert!(
            error.help.iter().any(|text| text.contains(help)),
            "{error:#?}"
        );
    }
    // A trait bound has no place for the type arguments.
    let source = format!(
        "{items}fn go[T: Conv](x: T) -> Int {{ x.conv(3) }}\nfn main() -> Int {{ go(1) }}\n"
    );
    let (front, _path, _dir) = frontend_for_source(&source);
    assert_eq!(error_codes(&front), vec!["E1212".to_string()]);

    // Nothing in `unused` and `keep` depends on the type, so no call names it.
    let accepted = [
        "unused(3)",
        "1.keep(3)",
        "bounded::[Int](3) + in_clause::[String](1)",
        "1.conv::[String](3)",
        "kind::[Int](Mark { n: 1 }) + has::[String](None())",
        "match None() { Some(_) => 1, None => 0 }",
        "match None() { Some(x) => bounded::[Int](x), None => 0 }",
        "Mark { n: 1 }.n",
    ];
    for body in accepted {
        let source = format!("{items}fn go[T: Conv](x: T) -> Int {{ x.keep(3) }}\nfn main() -> Int {{ go(1) + {body} }}\n");
        let (front, path, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).is_empty(),
            "{body}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{body}"
        );
    }
}

#[test]
fn literals_take_the_type_of_an_earlier_generic_argument() {
    // Code generation lowered the literal as an `Int` and found no instance.
    let items = "import std.vec;\nstruct Cell[T] { value: T }\nimpl Cell { fn put[T](self: Cell[T], x: T) -> T { x } }\nfn pick[T](a: Vec[T], x: T) -> T { x }\nfn last[T](a: T, b: T, c: T) -> T { c }\nfn some[T](a: T, x: Option[T]) -> T { match x { Some(v) => v, None => a } }\nfn inside[T](a: T, x: Cell[T]) -> T { x.value }\nfn from_generic[T](a: T) -> Int { last(1, 2, 3) }\n";
    let bodies = [
        "let r: Int32 = pick([a], 7);",
        "let r: Int32 = last(a, -1, 3 + 4);",
        "let r: Int32 = last(a, 1, a + 2);",
        "let r: Int32 = some(a, Some(7));",
        "let r: Int32 = inside(a, Cell { value: 7 });",
        "let r: Int32 = Cell { value: a }.put(7);",
        "let r: Int32 = last(a, 1, last(a, 2, { 7 }));",
        "let r: Int = last(1, 2, 3); let s: Int32 = last(a, 2, 3);",
        "let r: UInt64 = last(5u64, 0, 18446744073709551615);",
        "let f: Float32 = 1.5; let r: Float32 = last(f, 2.5, 0.5);",
        "let o: Option[Int32] = None(); let r: Int32 = o.unwrap_or(7);",
        "let r: Int = from_generic(a);",
    ];
    for body in bodies {
        let source = format!("{items}fn main() -> Int {{ let a: Int32 = 5; {body} 0 }}\n");
        let (front, path, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).is_empty(),
            "{body}\n{:#?}",
            front.diagnostics
        );
        assert!(
            codegen_error_codes(&front, &path).is_empty(),
            "{body}: {:?}",
            codegen_error_codes(&front, &path)
        );
    }
}

#[test]
fn qualified_calls_of_generic_std_functions_build() {
    // A generic function was lowered as the function or intrinsic of another
    // module that has its name: `concurrent.arc_new` as the one for a
    // `String`, `concurrent.join` as `path.join`.
    let items = "import std.concurrent;\nimport std.env;\nimport std.map;\nimport std.path;\nimport std.regex;\nimport std.string;\nimport std.vec;\nfn arc_get(n: Int) -> String { \"abc\" }\n";
    let bodies = [
        "let a = concurrent.arc_new(7); let b = concurrent.arc_clone(a); let n: Int = match concurrent.arc_get(b) { Ok(v) => v, Err(_) => 0 };",
        "let a = std.concurrent.arc_new(\"abc\"); let s: String = match std.concurrent.arc_get(a) { Ok(v) => v, Err(_) => arc_get(1) };",
        "let n: Int = concurrent.arc_strong_count(concurrent.arc_new([1, 2]));",
        "let closed = concurrent.close_rwlock(concurrent.new_rwlock(7));",
        "let t = concurrent.spawn(|| -> Int { 4 }); let n: Int = match concurrent.join(t) { Ok(v) => v, Err(_) => 0 };",
        "let s = path.join(string.join([\"a\", \"b\"], \"-\"), \"c\");",
        "let v = vec.set([1, 2], 0, 5); let n = vec.get(v, 0); let found = vec.contains(v, 2) && string.contains(\"ab\", \"b\");",
        "let i = vec.index_of([1, 2], 2); let j = string.index_of(\"ab\", \"b\"); let e = vec.is_empty([1]) || string.is_empty(\"\");",
        "let m = map.insert(map.new_map(), \"a\", 4); let n = map.get(m, \"a\"); let rest = map.remove(m, \"a\");",
    ];
    for body in bodies {
        let source = format!("{items}fn main() -> Int effects {{ concurrency }} capabilities {{ concurrency }} {{ {body} 0 }}\n");
        let (front, path, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).is_empty(),
            "{body}\n{:#?}",
            front.diagnostics
        );
        assert!(
            codegen_error_codes(&front, &path).is_empty(),
            "{body}: {:?}",
            codegen_error_codes(&front, &path)
        );
    }
}

#[test]
fn vectors_of_unit_values_build() {
    // `vec.push(vec.new_vec(), ())` once failed with `E5014` and `E5012`.
    let items = "import std.map;\nimport std.vec;\nstruct Marks { all: Vec[()] }\nfn nothing() -> () { () }\nfn one[T](x: T) -> Vec[T] { vec.push(vec.new_vec(), x) }\n";
    let bodies = [
        "vec.vec_len(vec.push(vec.new_vec(), ())) - 1",
        "let numbers = vec.push(vec.new_vec(), 1); let v = vec.push(vec.new_vec(), nothing()); vec.vec_len(v) - vec.vec_len(numbers)",
        "let mut v = vec.new_vec(); v = vec.push(v, ()); vec.vec_len(v) - 1",
        "let marks = Marks { all: vec.push(vec.new_vec(), ()) }; vec.vec_len(marks.all) - vec.vec_len(one(()))",
        "match vec.get(vec.push(vec.new_vec(), ()), 0) { Some(_) => 0, None => 1 }",
        "map.size(map.insert(map.new_map(), \"a\", ())) - 1",
    ];
    for body in bodies {
        let source = format!("{items}fn main() -> Int {{ {body} }}\n");
        let (front, path, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).is_empty(),
            "{body}\n{:#?}",
            front.diagnostics
        );
        assert!(
            codegen_error_codes(&front, &path).is_empty(),
            "{body}: {:?}",
            codegen_error_codes(&front, &path)
        );
    }
}

/// A trait whose method gives the width of the float it is called on.
const FLOAT_WIDTH_ITEMS: &str = "import std.vec;\ntrait Width { fn width(self) -> Int; }\nimpl Width[Float32] { fn width(self: Float32) -> Int { 32 } }\nimpl Width[Float64] { fn width(self: Float64) -> Int { 64 } }\nstruct Point { x: Float32 }\nfn single(x: Float32) -> Int { 32 }\nfn double(x: Float64) -> Int { 64 }\nfn last[T](a: T, b: T) -> T { b }\n";

#[test]
fn float_literals_take_the_type_of_their_suffix_and_sign() {
    // `liyana check` took `1.5f32` for a `Float64`, and `-0.5` did not take the
    // expected type: these gave `E1204`, `E1214` and others, or failed in the
    // build.
    let bodies = [
        "let x = 1.5f32; let y: Float32 = x;",
        "let x: Float32 = -0.5; let y: Float32 = -0.5f32; let z: Float32 = -(0.5 + 0.25); let w: Float32 = - -0.5;",
        "let a: Float32 = 0.5; let same = -a == -0.5 && a > -0.5f32;",
        "let n = single(-0.5) + single(-1.5f32) + double(-0.5) + double(1.5f64);",
        "let p = Point { x: -0.5 }; let t: (Float32, Int) = (-0.5, 1); let o: Option[Float32] = Some(-0.5);",
        "let v = [1.5f32, 0.5, -0.5]; let first: Option[Float32] = vec.get(v, 0);",
        "let r: Float32 = last(1.5f32, -2.5);",
        "let x: Float32 = if true { -0.5 } else { 0.5f32 }; let f = |x: Float32| -> Float32 { -0.5 };",
    ];
    let mut sources = bodies
        .map(|body| format!("fn main() -> Int {{ {body} 0 }}\n"))
        .to_vec();
    sources.push("const HALF: Float32 = -0.5;\nconst MORE: Float32 = HALF + 1.5f32;\nfn quarter() -> Float32 { -0.25 }\nfn main() -> Int { 0 }\n".to_string());
    for source in &sources {
        let (front, path, _dir) = frontend_for_source(&format!("{FLOAT_WIDTH_ITEMS}{source}"));
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert!(codegen_error_codes(&front, &path).is_empty(), "{source}");
    }

    let refused = [
        ("let x = 1.5f32; let y: Float64 = x;", "E1204"),
        ("let y: Float64 = 1.5f32;", "E1204"),
        ("let y: Float32 = 1.5f64;", "E1204"),
        ("let _ = double(-0.5f32);", "E1214"),
        ("let x = 0.5f32 + 0.5f64;", "E1230"),
    ];
    for (body, code) in refused {
        let source = format!("{FLOAT_WIDTH_ITEMS}fn main() -> Int {{ {body} 0 }}\n");
        let (front, _path, _dir) = frontend_for_source(&source);
        assert_eq!(error_codes(&front), vec![code.to_string()], "{body}");
    }
}

#[test]
fn closures_read_consts() {
    // A const in a closure was taken for a capture and failed with `E5031`.
    let cases = [
        "const LIMIT: Int = 9;\nfn main() -> Int { let f = |n: Int| -> Int { LIMIT + n }; f(0) - 9 }\n",
        "const LIMIT: Int = 9;\nfn main() -> Int { let f = || -> Int { let g = || -> Int { LIMIT }; g() }; f() - 9 }\n",
        "const NAME: String = \"ab\";\nfn main() -> Int { let f = || -> String { NAME }; if f() == \"ab\" { 0 } else { 1 } }\n",
        "const LIMIT: Int = 9;\nfn main() -> Int { let LIMIT = 5; let f = || -> Int { LIMIT }; f() - 5 }\n",
    ];
    for source in cases {
        let (front, path, _dir) = frontend_for_source(source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }
}

#[test]
fn closures_capture_locals_named_like_functions() {
    // A closure did not capture a local with the name of a function (`total`
    // of the program, `len` of std): its body then used the function, which
    // failed with `E5001`, `E5005`, `E5006`, `E5011` or `E5012`. See
    // `exec_closures_call_captured_locals_named_like_functions` for closures
    // that built and called the function.
    let items = "import std.concurrent;\nimport std.string;\nimport std.vec;\nstruct User { name: String }\nimpl User { fn size(self) -> Int { len(self.name) } }\nstruct Step { run: Fn(Int) -> Int }\nfn total(n: Int) -> Int { n + 100 }\nfn pick[T](x: T) -> T { x }\nfn of_param(total: Int) -> Int { let f = |n: Int| -> Int { total + n }; f(1) }\nfn made(total: Int) -> Fn(Int) -> Int { |n: Int| -> Int { total + n } }\n";
    let bodies = [
        "let total = \"text\"; let f = |n: Int| -> Int { len(total) + n }; f(1)",
        "let total = 7; let f = |n: Int| -> Int { total + n }; f(1)",
        "let len = 7; let f = |n: Int| -> Int { len + n }; f(1)",
        "let p = pick(1); let pick = 7; let f = |n: Int| -> Int { pick + n }; f(p)",
        "let total = 7; let f = |n: Int| -> Int { let g = |m: Int| -> Int { total + m }; g(n) }; f(1)",
        "let f = |total: Int| -> Int { let g = |m: Int| -> Int { total + m }; g(5) }; f(2)",
        "let o: Option[Int] = Some(7); match o { Some(total) => { let f = |n: Int| -> Int { total + n }; f(1) }, None => 0 }",
        "let mut s = 0; for total in [1, 2] { let f = |n: Int| -> Int { total + n }; s = s + f(1); }; s",
        "let mut s = 0; for total in 0..3 { let f = |n: Int| -> Int { total + n }; s = s + f(1); }; s",
        "let total = User { name: \"ab\" }; let f = || -> Int { len(total.name) + total.size() }; f()",
        "let total = Step { run: |n: Int| -> Int { n * 3 } }; let f = || -> Int { (total.run)(2) }; f()",
        "let total = 7; let f = || -> String { f\"{total}\" }; len(f())",
        "of_param(7) + made(7)(1)",
    ];
    let mut sources: Vec<String> = bodies
        .iter()
        .map(|body| format!("{items}fn main() -> Int {{ {body} }}\n"))
        .collect();
    for body in [
        "let total = \"text\"; match try_spawn(|| -> Int { len(total) }) { Ok(t) => match join_value(t) { Ok(v) => v, Err(_) => 0 }, Err(_) => 0 }",
        // `wait` is also `std.proc`'s `wait`.
        "let ends: (Sender[Int], Receiver[Int]) = channel(); let wait = ends.1; let f = || -> Int { match recv(wait) { Ok(v) => v, Err(_) => 0 } }; f()",
    ] {
        sources.push(format!("{items}fn main() -> Int effects {{ concurrency }} capabilities {{ concurrency }} {{ {body} }}\n"));
    }
    for source in sources {
        let (front, path, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }
}

#[test]
fn closure_pattern_bindings_stay_in_their_arm() {
    // A closure's arm binding is visible only in that arm's guard and body:
    // using it in another arm or after the `match` is still a check error.
    let cases = [
        "fn main() -> Int {\n    let o: Option[Int] = Some(1);\n    let f = || -> Int { match o { Some(g) => g, None => g } };\n    f()\n}\n",
        "fn main() -> Int {\n    let o: Option[Int] = Some(1);\n    let f = || -> Int { let a = match o { Some(g) => g, None => 0 }; a + g };\n    f()\n}\n",
        "fn main() -> Int {\n    let o: Option[Int] = Some(1);\n    let f = || -> Int { if let Some(g) = o { 0 } else { g } };\n    f()\n}\n",
    ];
    for source in cases {
        let (front, _path, _dir) = frontend_for_source(source);
        assert_eq!(
            error_codes(&front),
            vec!["E1208".to_string()],
            "{source}\n{:#?}",
            front.diagnostics
        );
    }
}

#[test]
fn fstrings_build_whatever_the_file_imports() {
    // #507: an f-string lowered to `std.string`'s `format` and `std.vec`'s
    // `Vec` intrinsics, so with neither module loaded an unannotated `let`
    // passed `liyana check` and failed in codegen (E5001, plus E5012 with only
    // `import std.vec;`).
    let bodies = [
        // The program from the issue: `m` is not reached from `main`.
        "fn m() -> String {\n    let a = \"x\";\n    let g = f\"H {a}\";\n    g\n}\n\nfn main() -> Int { 0 }\n",
        "fn m(n: Int, ok: Bool, c: Char) -> String {\n    let g = f\"{n} {ok} {c}\";\n    g\n}\n\nfn main() -> Int { if m(1, true, 'c') == \"1 true c\" { 0 } else { 1 } }\n",
        "fn main() -> Int {\n    let p = \"v\";\n    let f = |n: Int| -> String { let s = f\"{p}{n}\"; s };\n    if f(2) == \"v2\" { 0 } else { 1 }\n}\n",
        "fn pick(flag: Bool, a: String) -> String {\n    let g = if flag { f\"yes {a}\" } else { f\"no {a}\" };\n    g\n}\n\nfn main() -> Int { if pick(false, \"a\") == \"no a\" { 0 } else { 1 } }\n",
    ];
    for prelude in ["", "import std.vec;\n\n"] {
        for body in bodies {
            let source = format!("{prelude}{body}");
            let (front, path, _dir) = frontend_for_source(&source);
            assert!(
                error_codes(&front).is_empty(),
                "{source}\n{:#?}",
                front.diagnostics
            );
            assert_eq!(
                codegen_error_codes(&front, &path),
                Vec::<String>::new(),
                "{source}"
            );
        }
    }
}

#[test]
fn fstrings_still_reject_values_they_cannot_show() {
    // Building without std declarations must not widen what an f-string
    // accepts: a struct or a `Vec` still has no text form (E1204).
    let cases = [
        "struct P { x: Int }\n\nfn main() -> Int {\n    let p = P { x: 1 };\n    let g = f\"{p}\";\n    0\n}\n",
        "import std.vec;\n\nfn main() -> Int {\n    let v: Vec[Int] = new_vec();\n    let g = f\"{v}\";\n    0\n}\n",
    ];
    for source in cases {
        let (front, _path, _dir) = frontend_for_source(source);
        assert_eq!(
            error_codes(&front),
            vec!["E1204".to_string()],
            "{source}\n{:#?}",
            front.diagnostics
        );
    }
}

#[test]
fn integer_width_in_type_arguments_fails_check() {
    // #508: lossless integer widening was applied inside type arguments, so
    // a `Vec[UInt8]` passed `liyana check` where a `Vec[Int]` was expected and
    // failed in codegen (E5007, E5014, E5004, E5035). Type arguments are now
    // invariant in their integer width at every position.
    let cases = [
        // The two programs from the issue.
        (
            "import std.vec;\nfn take(v: Vec[Int]) -> Int { 0 }\nfn main() -> Int {\n    let a: Vec[UInt8] = vec.new_vec();\n    take(a)\n}\n",
            "E1214",
        ),
        (
            "import std.vec;\nimport std.bytes;\nfn main() -> Int {\n    let p = bytes.from_string(\"hi\");\n    let b: Vec[Int] = bytes.to_byte_values(p);\n    vec.vec_len(b)\n}\n",
            "E1204",
        ),
        (
            "import std.vec;\nfn conv(a: Vec[UInt8]) -> Vec[Int] { a }\nfn main() -> Int { 0 }\n",
            "E1202",
        ),
        (
            "import std.vec;\nstruct S { v: Vec[Int] }\nfn main() -> Int {\n    let a: Vec[UInt8] = vec.new_vec();\n    let s = S { v: a };\n    vec.vec_len(s.v)\n}\n",
            "E1226",
        ),
        (
            "import std.vec;\nfn take(v: Vec[Option[Int]]) -> Int { vec.vec_len(v) }\nfn main() -> Int {\n    let a: Vec[Option[UInt8]] = vec.new_vec();\n    take(a)\n}\n",
            "E1214",
        ),
        (
            "import std.vec;\nfn main() -> Int {\n    let a: Vec[UInt8] = vec.new_vec();\n    let mut b: Vec[Int] = vec.new_vec();\n    b = a;\n    vec.vec_len(b)\n}\n",
            "E1269",
        ),
        (
            "import std.vec;\nfn both[T](a: Vec[T], b: Vec[T]) -> Int { vec.vec_len(a) + vec.vec_len(b) }\nfn main() -> Int {\n    let a: Vec[Int] = vec.new_vec();\n    let b: Vec[UInt8] = vec.new_vec();\n    both(a, b)\n}\n",
            "E1214",
        ),
        (
            "import std.vec;\nfn main() -> Int {\n    let a: Vec[UInt8] = vec.new_vec();\n    let r: Result[Vec[Int], String] = Ok(a);\n    0\n}\n",
            "E1204",
        ),
        (
            "import std.vec;\nfn take(v: Vec[Int]) -> Int { vec.vec_len(v) }\nfn main() -> Int {\n    let a: Vec[Int64] = vec.new_vec();\n    take(a)\n}\n",
            "E1214",
        ),
        (
            "fn take(t: (Int, Int)) -> Int { t.0 + t.1 }\nfn main() -> Int {\n    let a: UInt8 = 2;\n    take((a, 3))\n}\n",
            "E1214",
        ),
        (
            "fn apply(f: Fn(Int) -> Int, x: Int) -> Int { f(x) }\nfn main() -> Int {\n    let g = |x: Int| -> UInt8 { 6u8 };\n    apply(g, 5)\n}\n",
            "E1214",
        ),
    ];
    for (source, code) in cases {
        let (front, _path, _dir) = frontend_for_source(source);
        assert_eq!(
            error_codes(&front),
            vec![code.to_string()],
            "{source}\n{:#?}",
            front.diagnostics
        );
    }
}

#[test]
fn integer_values_widen_where_the_type_argument_is_fixed() {
    // Lossless widening still converts a value whose expected type is fixed
    // by the context, an earlier generic binding or a field declaration.
    // Each case passes `liyana check` and lowers without a codegen error.
    let cases = [
        "fn take(o: Option[Int]) -> Int { match o { Some(v) => v, None => 0 } }\nfn get(a: UInt8) -> Option[Int] { Some(a) }\nfn main() -> Int {\n    let a: UInt8 = 3;\n    let o: Option[Int] = if a > 1u8 { Some(a) } else { None };\n    let small: Option[UInt8] = Some(7);\n    let wide: Option[Int64] = Some(5);\n    take(Some(a)) + take(get(a)) + take(o)\n}\n",
        "fn f(flag: Bool) -> Result[Int, Int] {\n    let ok: UInt8 = 1;\n    let err: Int8 = -3;\n    if flag { Ok(ok) } else { Err(err) }\n}\nfn main() -> Int { match f(false) { Ok(v) => v, Err(e) => e } }\n",
        "import std.vec;\nfn main() -> Int {\n    let a: UInt8 = 9;\n    let v: Vec[Int] = vec.new_vec();\n    let v2 = vec.push(v, a);\n    match vec.get(v2, 0) { Some(x) => x, None => 0 }\n}\n",
        "fn pick[T](a: T, b: T) -> T { b }\nfn main() -> Int {\n    let a: Int = 1;\n    let b: UInt8 = 2;\n    pick(a, b)\n}\n",
        "struct P { a: Int, b: Int }\nstruct Pair[T] { a: T, b: T }\nfn main() -> Int {\n    let x: UInt8 = 200;\n    let y: Int = 1000;\n    let p = P { a: x, b: 1 };\n    let q = Pair { b: y, a: x };\n    let r: Pair[Int] = Pair { a: x, b: 1 };\n    p.a + q.a + q.b + r.a\n}\n",
        "import std.vec;\nfn take(v: Vec[USize]) -> Int { vec.vec_len(v) }\nfn main() -> Int {\n    let a: Vec[UInt] = vec.new_vec();\n    take(a)\n}\n",
    ];
    for source in cases {
        let (front, path, _dir) = frontend_for_source(source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }
}

#[test]
fn literals_and_narrow_integers_at_builtin_calls_build() {
    // #509: builtin lowerings (std wrappers and intrinsics that code
    // generation lowers directly) generated their arguments without the
    // parameter type. An untyped literal passed to a fixed-width parameter
    // was lowered as `Int`, and a narrower integer the checker widens was
    // passed as is; both failed with E5011 after a clean `liyana check`.
    let buffer_cases = [
        // The program from the issue.
        "let r = buffer.buf_write_u8(buf, 1);",
        "let r = buffer.buf_write_u8(buf, 255);",
        "let r = buffer.buf_write_i16_be(buf, -2);",
        "let r = buffer.buf_write_i16_le(buf, -32768);",
        "let r = buffer.buf_write_u16_be(buf, 65535);",
        "let r = buffer.buf_write_u16_le(buf, 1);",
        "let r = buffer.buf_write_i32_be(buf, -2147483648);",
        "let r = buffer.buf_write_i32_le(buf, 7);",
        "let r = buffer.buf_write_u32_be(buf, 4294967295);",
        "let r = buffer.buf_write_u32_le(buf, 7);",
        "let r = buffer.buf_write_i64_be(buf, -5);",
        "let r = buffer.buf_write_i64_le(buf, 7);",
        "let r = buffer.buf_write_u64_be(buf, 7);",
        "let r = buffer.buf_write_u64_le(buf, 7);",
        "let r = buffer.buf_write_u8(buf, 1 + 2);",
        "let r = buffer.buf_write_u8(buf, (1));",
        "let r = buffer.buf_patch_u16_be(buf, 0, 513);",
        "let r = buffer.buf_patch_u16_le(buf, 0, 513);",
        "let r = buffer.buf_patch_u32_be(buf, 0, 7);",
        "let r = buffer.buf_patch_u32_le(buf, 0, 7);",
        "let r = buffer.buf_patch_u64_be(buf, 0, 7);",
        "let r = buffer.buf_patch_u64_le(buf, 0, 7);",
        "let small: UInt8 = 7;\n    let r = buffer.buf_write_u16_be(buf, small);",
        "let small: Int8 = -7;\n    let r = buffer.buf_write_i64_le(buf, small);",
        "let cap: UInt16 = 8;\n    let other = buffer.new_buffer(cap);",
        "let r = buf_write_u32_be(buf, 7);",
    ];
    let mut sources = buffer_cases
        .iter()
        .map(|body| {
            format!(
                "import std.buffer;\nfn main() -> Int {{\n    let buf = buffer.new_buffer(16);\n    {body}\n    0\n}}\n"
            )
        })
        .collect::<Vec<_>>();
    sources.extend([
        "import std.io;\nfn main() -> Int effects { io } capabilities { io } {\n    let small: UInt8 = 9;\n    print_int(small);\n    0\n}\n".to_string(),
        "import std.string;\nfn main() -> Int {\n    let n: UInt8 = 3;\n    string.len(string.repeat(\"ab\", n))\n}\n".to_string(),
        "import std.vec;\nfn main() -> Int {\n    let v: Vec[Int] = vec.push(vec.new_vec(), 5);\n    let i: UInt8 = 0;\n    match vec.get(v, i) { Some(x) => x, None => 0 }\n}\n".to_string(),
    ]);
    for source in sources {
        let (front, path, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }
}

#[test]
fn literals_out_of_range_for_builtin_parameters_fail_check() {
    // #509: the literal still takes its range from the parameter, and an
    // `Int` value does not narrow into a fixed-width parameter.
    let cases = [
        ("let r = buffer.buf_write_u8(buf, 256);", "E1204"),
        ("let r = buffer.buf_write_u8(buf, -1);", "E1204"),
        ("let r = buffer.buf_write_i16_be(buf, 32768);", "E1204"),
        ("let r = buffer.buf_write_i16_le(buf, -32769);", "E1204"),
        ("let r = buffer.buf_write_u16_le(buf, -1);", "E1204"),
        ("let r = buffer.buf_write_u32_be(buf, 4294967296);", "E1204"),
        ("let r = buffer.buf_write_i32_le(buf, 2147483648);", "E1204"),
        ("let r = buffer.buf_write_u64_le(buf, -1);", "E1204"),
        ("let r = buffer.buf_patch_u16_be(buf, 0, 65536);", "E1204"),
        ("let r = buffer.buf_patch_u32_le(buf, 0, -1);", "E1204"),
        (
            "let x = 1;\n    let r = buffer.buf_write_u8(buf, x);",
            "E1214",
        ),
        (
            "let x: Int32 = 1;\n    let r = buffer.buf_write_u16_be(buf, x);",
            "E1214",
        ),
    ];
    for (body, code) in cases {
        let source = format!(
            "import std.buffer;\nfn main() -> Int {{\n    let buf = buffer.new_buffer(16);\n    {body}\n    0\n}}\n"
        );
        let (front, _path, _dir) = frontend_for_source(&source);
        assert_eq!(
            error_codes(&front),
            vec![code.to_string()],
            "{source}\n{:#?}",
            front.diagnostics
        );
    }
}

/// Lines of `llvm_ir` that use `void` as a value type. LLVM accepts `void`
/// only as a function result (`define void`, `define internal void`,
/// `declare void`, `call void`, `ret void`, and `void (...)` function types);
/// anywhere else clang rejects the module after codegen reported no error.
fn void_value_uses(llvm_ir: &str) -> Vec<String> {
    let mut bad = Vec::new();
    for line in llvm_ir.lines() {
        let mut rest = line;
        let mut offset = 0usize;
        while let Some(found) = rest.find("void") {
            let at = offset + found;
            let before = &line[..at];
            let after = &line[at + "void".len()..];
            let is_word = !before
                .chars()
                .last()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
                && !after
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            let result_position = before.ends_with("define ")
                || before.ends_with("define internal ")
                || before.ends_with("declare ")
                || before.ends_with("call ")
                || before.ends_with("ret ")
                || after.starts_with(" (");
            if is_word && !result_position {
                bad.push(line.trim().to_string());
                break;
            }
            offset = at + "void".len();
            rest = &line[offset..];
        }
    }
    bad
}

fn llvm_ir_for(front: &liyana::driver::FrontendOutput, path: &Path) -> String {
    let lowered = front.lowered();
    emit_llvm_with_resolution_and_options(
        &lowered,
        Some(&front.resolution),
        &path.to_string_lossy(),
        ALL_FUNCTIONS,
    )
    .unwrap_or_else(|diags| panic!("codegen diagnostics: {diags:#?}"))
    .llvm_ir
}

#[test]
fn void_value_uses_finds_only_value_positions() {
    let ir = "define internal void @g() {\n  ret void\n}\ndefine void @f(i8 %arg0) {\n  call void @g()\n  %p = bitcast void (i8*)* @h to i8*\n  ret void\n}\ndeclare void @aic_rt_x(i8*)\n";
    assert!(void_value_uses(ir).is_empty());
    for line in [
        "  %t0 = alloca void",
        "define i64 @f(void %arg0) {",
        "  %t1 = insertvalue { void, i64 } undef, void , 0",
        "  store void , void* %t2",
        "  %t3 = bitcast i64 (i8*, void)* @c to i8*",
    ] {
        assert_eq!(void_value_uses(line), vec![line.trim().to_string()]);
    }
}

#[test]
fn unit_values_in_locals_parameters_fields_and_tuples_lower_without_void_values() {
    // #510: a `()` local, parameter, struct field or tuple element passed
    // `liyana check`, and codegen emitted `alloca void`, `void %arg0` or
    // `{ void }`, which clang rejects. A `()` slot is now an `i8` holding 0.
    let cases = [
        // The four programs from the issue.
        "fn main() -> Int { let u = (); 0 }\n",
        "fn f(u: ()) -> Int { 0 }\nfn main() -> Int { f(()) }\n",
        "struct S { u: () }\nfn main() -> Int { let s = S { u: () }; 0 }\n",
        "fn main() -> Int { let t = ((), 1); t.1 }\n",
        // Reads, writes, nesting, patterns and calls through every path.
        "fn id(u: ()) -> () { u }\nfn main() -> Int {\n    let mut u: () = id(());\n    u = ();\n    let w = u;\n    0\n}\n",
        "struct S { u: (), n: Int }\nfn make(u: ()) -> S { S { u: u, n: 1 } }\nfn main() -> Int {\n    let mut s = make(());\n    s.u = ();\n    let x: () = s.u;\n    match s { S { u, n } => { let k = u; n } }\n}\n",
        "fn main() -> Int {\n    let t = ((), (1, ()));\n    let a: () = t.0;\n    let b: () = (t.1).1;\n    match t { (x, (n, y)) => { let k = x; n } }\n}\n",
        "struct S { n: Int }\nimpl S {\n    fn by_value(self, u: ()) -> Int { self.n }\n    fn by_ref(&mut self, u: ()) -> () { self.n = self.n + 1; }\n}\nfn main() -> Int {\n    let mut s = S { n: 1 };\n    s.by_ref(());\n    s.by_value(())\n}\n",
        "fn f(u: ()) -> Int { 5 }\nfn main() -> Int {\n    let u = ();\n    let c = |x: ()| -> () { x };\n    let d = || -> Int { let y = u; 4 };\n    let g: Fn(()) -> Int = f;\n    let r: () = c(());\n    d() + g(u)\n}\n",
        "fn count(n: Int, u: ()) -> Int { if n == 0 { 0 } else { count(n - 1, u) } }\nfn main() -> Int { count(3, ()) }\n",
        "enum E { V((), Int), W }\nfn main() -> Int {\n    let e = V((), 4);\n    match e { V(u, k) => { let z = u; k }, W => 0 }\n}\n",
        "fn main() -> Int {\n    let c: () = loop { break (); };\n    let o: Option[()] = Some(());\n    let Some(v) = o else { return 1; };\n    let w: () = v;\n    0\n}\n",
        "trait Tag { fn tag(self: Self) -> Int; }\nimpl Tag[()] { fn tag(self: ()) -> Int { 8 } }\nfn via_dyn(t: dyn Tag) -> Int { t.tag() }\nfn main() -> Int {\n    let u = ();\n    u.tag() + via_dyn(())\n}\n",
        "async fn wait_on(u: ()) -> Int { let k = u; 9 }\nasync fn main() -> Int {\n    let x = await wait_on(());\n    x\n}\n",
        "extern \"C\" fn abs(u: (), x: Int32) -> Int32 effects { };\nfn main() -> Int {\n    let a = unsafe { abs((), -7i32) };\n    if a == 7i32 { 0 } else { 1 }\n}\n",
    ];
    for source in cases {
        let (front, path, _dir) = frontend_for_source(source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        let ir = llvm_ir_for(&front, &path);
        assert_eq!(void_value_uses(&ir), Vec::<String>::new(), "{source}");
    }
}

#[test]
fn unit_type_arguments_lower_without_void_values() {
    // #510: generic code instantiated with `()` stores `T` values in locals,
    // parameters, fields and `Vec` elements.
    let cases = [
        "fn id[T](x: T) -> T { x }\nstruct Box[T] { v: T }\nfn unbox[T](b: Box[T]) -> T { b.v }\nfn main() -> Int {\n    let u: () = id(());\n    let b: Box[()] = Box { v: () };\n    let w: () = unbox(b);\n    0\n}\n",
        "enum Wrap[T] { One(T), Two(T, Int) }\nfn pick[A, B](a: A, b: B) -> B { b }\nfn main() -> Int {\n    let w: Wrap[()] = Two((), 3);\n    let e: () = pick(1, ());\n    match w { One(u) => 1, Two(u, k) => k }\n}\n",
        "fn apply[T](f: Fn(T) -> T, x: T) -> T { f(x) }\nfn main() -> Int {\n    let r: () = apply(|x: ()| -> () { x }, ());\n    0\n}\n",
        "import std.vec;\nfn main() -> Int {\n    let mut v: Vec[()] = vec.new_vec();\n    v = vec.push(v, ());\n    v = vec.set(v, 0, ());\n    v[0] = ();\n    let x: () = v[0];\n    let f = vec.first(v);\n    let n = match vec.get(v, 0) { Some(u) => 1, None => 0 };\n    for u in v { let k = u; }\n    vec.vec_len(v) + n\n}\n",
        "import std.map;\nfn main() -> Int {\n    let mut m: Map[(), ()] = map.new_map();\n    m = map.insert(m, (), ());\n    let u: Option[()] = map.get(m, ());\n    for e in map.entries(m) { let k: () = e.key; };\n    map.size(m)\n}\n",
        "import std.option;\nfn main() -> Int {\n    let o: Option[()] = Some(());\n    let a: () = o.unwrap_or(());\n    let m: Option[Int] = o.map(|u: ()| -> Int { 3 });\n    match o.zip(m) { Some(p) => p.1, None => 0 }\n}\n",
        "import std.json;\nstruct S { u: (), n: Int }\nfn main() -> Int {\n    let e = json.encode(S { u: (), n: 1 });\n    match json.parse(\"{\\\"n\\\":5,\\\"u\\\":null}\") {\n        Ok(v) => {\n            let r: Result[S, JsonError] = json.decode_with(v, None);\n            match r { Ok(s) => s.n, Err(_) => 0 }\n        },\n        Err(_) => 0,\n    }\n}\n",
    ];
    for source in cases {
        let (front, path, _dir) = frontend_for_source(source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        let ir = llvm_ir_for(&front, &path);
        assert_eq!(void_value_uses(&ir), Vec::<String>::new(), "{source}");
    }
}

#[test]
fn unit_values_keep_their_check_errors() {
    // `()` values build now, but what the checker rejected stays rejected.
    let cases = [
        (
            "struct S { u: () }\nfn main() -> Int {\n    let s = S { u: 1 };\n    0\n}\n",
            "E1226",
        ),
        (
            "fn f(u: ()) -> Int { 0 }\nfn main() -> Int { f(1) }\n",
            "E1214",
        ),
    ];
    for (source, code) in cases {
        let (front, _path, _dir) = frontend_for_source(source);
        let codes = error_codes(&front);
        assert!(
            codes.contains(&code.to_string()),
            "{source}\nexpected {code}, got {codes:?}"
        );
    }
}

#[test]
fn type_arguments_on_non_generic_types_fail_check() {
    // #511: `Int[Bool]` passed `liyana check`, and `liyana build` failed with
    // `E5019` (unsupported type) and `E5012`; an unused struct field or alias
    // of that type built. `liyana check` now reports `E1250` for every one.
    let cases = [
        // The programs from the issue.
        "fn f(x: Int[Bool]) -> Int { x }\nfn main() -> Int { f(1) }\n",
        "fn f(x: Float64[Bool]) -> Float64 { x }\nfn main() -> Int { 0 }\n",
        "struct S { v: Int[Bool] }\nfn main() -> Int { 0 }\n",
        // Returns, `let` annotations, aliases, consts and casts.
        "fn f() -> UInt8[Int] { 1 }\nfn main() -> Int { 0 }\n",
        "fn main() -> Int {\n    let x: Int32[Int] = 1;\n    0\n}\n",
        "type A = Bool[Int];\nfn main() -> Int { 0 }\n",
        "const C: Int[Bool] = 1;\nfn main() -> Int { 0 }\n",
        "fn main() -> Int {\n    let x = 1 as Int[Bool];\n    0\n}\n",
        // `String`, `Char`, a closure parameter, an enum payload and a
        // generic parameter.
        "fn f(x: String[Int], c: Char[Int]) -> Int { 0 }\nfn main() -> Int { 0 }\n",
        "fn main() -> Int {\n    let g = |x: Int[Bool]| -> Int { 0 };\n    0\n}\n",
        "enum E { A(Int[Bool]), B }\nfn main() -> Int { 0 }\n",
        "fn f[T](x: T[Int]) -> Int { 0 }\nfn main() -> Int { f(1) }\n",
    ];
    for source in cases {
        let (front, _path, _dir) = frontend_for_source(source);
        let codes = error_codes(&front);
        assert!(
            codes.contains(&"E1250".to_string()),
            "{source}\nexpected E1250, got {codes:?}"
        );
    }
}

#[test]
fn generic_types_next_to_non_generic_ones_still_build() {
    // Generic types keep their arguments, and primitives written bare still
    // check and lower.
    let source = "struct Pair[A, B] { left: A, right: B }\n\
                  enum Choice[T] { One(T), Neither }\n\
                  type Labeled[T] = (String, T);\n\
                  fn pick[T](a: T, b: T) -> T { b }\n\
                  fn main() -> Int {\n\
                      let p: Pair[Int, Bool] = Pair { left: 20, right: true };\n\
                      let c: Choice[Float64] = One(1.5);\n\
                      let l: Labeled[Char] = (\"tag\", 'x');\n\
                      let w = 8u8 as Int64;\n\
                      let o: Option[UInt8] = Some(2u8);\n\
                      pick::[Int](0, p.left)\n\
                  }\n";
    let (front, path, _dir) = frontend_for_source(source);
    assert!(
        error_codes(&front).is_empty(),
        "{source}\n{:#?}",
        front.diagnostics
    );
    assert_eq!(codegen_error_codes(&front, &path), Vec::<String>::new());
}

#[test]
fn try_error_types_that_only_widen_fail_check() {
    // #512: `?` on a `Result[Int, Int8]` in a function returning
    // `Result[Int, Int]` passed `liyana check`, and `liyana build` failed with
    // `E5022` and two `E5001`s. `?` returns the error unchanged, so the error
    // types must be identical; `liyana check` now reports `E1262`.
    let cases = [
        // The program from the issue.
        "fn a(r: Result[Int, Int8]) -> Result[Int, Int] { let v = r?; Ok(v) }\nfn main() -> Int { 0 }\n",
        // Same width, different integer type.
        "fn a(r: Result[Int, Int64]) -> Result[Int, Int] { let v = r?; Ok(v) }\nfn main() -> Int { match a(Err(5)) { Ok(v) => v, Err(e) => e } }\n",
        // Generic instantiations: a generic function, a generic struct method
        // and a nested type argument.
        "fn lift[T](r: Result[T, Int8]) -> Result[T, Int] { let v = r?; Ok(v) }\nfn main() -> Int { match lift(Ok(3)) { Ok(v) => v, Err(_) => 1 } }\n",
        "struct Wrap[T] { value: T }\nimpl Wrap {\n    fn take[T](self: Wrap[T], r: Result[T, UInt8]) -> Result[T, UInt16] { let v = r?; Ok(v) }\n}\nfn main() -> Int {\n    let w = Wrap { value: 1 };\n    match w.take(Ok(2)) { Ok(v) => v, Err(_) => 0 }\n}\n",
        "fn a(r: Result[Int, Option[Int8]]) -> Result[Int, Option[Int]] { let v = r?; Ok(v) }\nfn main() -> Int { 0 }\n",
        // A closure and a `dyn` error.
        "fn main() -> Int {\n    let f = |r: Result[Int, Int8]| -> Result[Int, Int] { let v = r?; Ok(v) };\n    match f(Ok(4)) { Ok(v) => v, Err(_) => 1 }\n}\n",
        "trait Shape { fn area(self) -> Int; }\nstruct Sq { s: Int }\nimpl Shape[Sq] { fn area(self: Sq) -> Int { self.s } }\nfn a(r: Result[Int, Sq]) -> Result[Int, dyn Shape] { let v = r?; Ok(v) }\nfn main() -> Int { 0 }\n",
    ];
    for source in cases {
        let (front, _path, _dir) = frontend_for_source(source);
        let codes = error_codes(&front);
        assert_eq!(codes, vec!["E1262".to_string()], "{source}");
    }
}

#[test]
fn try_with_identical_or_converted_error_types_builds() {
    // The fixes `E1262` suggests build: convert the error with `map_err`, or
    // return `Err(e)` from a `match` (the payload widens); identical error
    // types, aliases and generic error parameters pass through `?`.
    let source = "import std.result;\n\
                  trait Shape { fn area(self) -> Int; }\n\
                  struct Sq { s: Int }\n\
                  impl Shape[Sq] { fn area(self: Sq) -> Int { self.s } }\n\
                  type Code = Int;\n\
                  fn small(x: Int) -> Result[Int, Int8] { if x > 0 { Ok(x) } else { Err(7) } }\n\
                  fn mapped(x: Int) -> Result[Int, Int] {\n\
                      let v = small(x).map_err(|e: Int8| -> Int { e as Int })?;\n\
                      Ok(v)\n\
                  }\n\
                  fn matched(x: Int) -> Result[Int, Int] {\n\
                      let v = match small(x) { Ok(v) => v, Err(e) => return Err(e) };\n\
                      Ok(v)\n\
                  }\n\
                  fn same(r: Result[Int, Int8]) -> Result[Int, Int8] { let v = r?; Ok(v) }\n\
                  fn aliased(r: Result[Int, Code]) -> Result[Int, Int] { let v = r?; Ok(v) }\n\
                  fn shaped(r: Result[Int, dyn Shape]) -> Result[Int, dyn Shape] { let v = r?; Ok(v) }\n\
                  fn generic[E](r: Result[Int, E]) -> Result[Int, E] { let v = r?; Ok(v) }\n\
                  fn main() -> Int {\n\
                      let a = match mapped(0) { Ok(v) => v, Err(e) => e };\n\
                      let b = match matched(2) { Ok(v) => v, Err(e) => e };\n\
                      let c = match same(small(3)) { Ok(v) => v, Err(_) => 0 };\n\
                      let d = match aliased(Ok(4)) { Ok(v) => v, Err(e) => e };\n\
                      let e = match generic(small(5)) { Ok(v) => v, Err(_) => 0 };\n\
                      let f = |r: Result[Int, UInt8]| -> Result[Int, UInt8] { let v = r?; Ok(v) };\n\
                      let six: Result[Int, UInt8] = Ok(6);\n\
                      let g = match f(six) { Ok(v) => v, Err(_) => 0 };\n\
                      a + b + c + d + e + g\n\
                  }\n";
    let (front, path, _dir) = frontend_for_source(source);
    assert!(
        error_codes(&front).is_empty(),
        "{source}\n{:#?}",
        front.diagnostics
    );
    assert_eq!(codegen_error_codes(&front, &path), Vec::<String>::new());
}

#[test]
fn lets_typed_by_a_later_use_build() {
    // #513: an unannotated `let` whose initializer type has holes took its
    // type from a later use in `liyana check`, but code generation lowered the
    // initializer without that type: `vec.new_vec()` failed with `E5012`
    // (`aic_vec_new_intrinsic`) and every later use with `E5001`. The
    // checker now checks the initializer again with the fixed type, and
    // the driver writes the type into the binding.
    let cases = [
        // The program from the issue.
        "import std.vec;\nfn main() -> Int {\n    let v = vec.new_vec();\n    let w = vec.push(v, 42);\n    0\n}\n",
        // `Option`, `Result`, `Map` and user generic functions, structs and
        // enums.
        "fn take(o: Option[String]) -> Int { match o { Some(_) => 1, None => 0 } }\nfn main() -> Int {\n    let o = None;\n    take(o)\n}\n",
        "fn take(r: Result[Int, String]) -> Int { match r { Ok(v) => v, Err(_) => 0 } }\nfn main() -> Int {\n    let r = Ok(4);\n    take(r)\n}\n",
        "import std.map;\nfn main() -> Int {\n    let m = map.new_map();\n    let m2 = map.insert(m, \"a\", 41);\n    match map.get(m2, \"a\") { Some(x) => x + 1, None => 0 }\n}\n",
        "struct Pair[T] { a: T, b: T }\nfn make[T]() -> Option[T] { None }\nfn take(o: Option[Pair[Int]]) -> Int { match o { Some(p) => p.a, None => 5 } }\nfn main() -> Int {\n    let o = make();\n    take(o)\n}\n",
        "import std.vec;\nstruct Stack[T] { items: Vec[T] }\nfn empty[T]() -> Stack[T] { Stack { items: vec.new_vec() } }\nfn push_on[T](s: Stack[T], x: T) -> Stack[T] { Stack { items: vec.push(s.items, x) } }\nfn main() -> Int {\n    let s = empty();\n    let t = push_on(s, \"a\");\n    vec.vec_len(t.items)\n}\n",
        "enum Tree[T] { Leaf, Node(T) }\nfn leaf[T]() -> Tree[T] { Leaf }\nfn depth(t: Tree[String]) -> Int { match t { Leaf => 0, Node(_) => 1 } }\nfn main() -> Int {\n    let t = leaf();\n    depth(t)\n}\n",
        // Uses before the one that fixes the type, method calls, shadowing,
        // chains of bindings and a use in a loop body.
        "import std.vec;\nfn main() -> Int {\n    let v = vec.new_vec();\n    let n = vec.vec_len(v);\n    let v = vec.push(v, 1u8);\n    let w = v.push(2u8);\n    n + w.len()\n}\n",
        "fn take(o: Option[String]) -> Int { match o { Some(_) => 1, None => 0 } }\nfn main() -> Int {\n    let a = None;\n    let b = a;\n    take(b)\n}\n",
        "import std.vec;\nfn main() -> Int {\n    let mut v = vec.new_vec();\n    for i in 0..3 { v = vec.push(v, i); }\n    let w = vec.new_vec();\n    vec.vec_len(v) + vec.vec_len(vec.push(w, \"x\"))\n}\n",
        // A closure body and an `async fn` have their own bindings.
        "import std.vec;\nfn main() -> Int {\n    let f = |x: Int| -> Int {\n        let v = vec.new_vec();\n        vec.vec_len(vec.push(v, x))\n    };\n    f(1)\n}\n",
        "import std.vec;\nasync fn count() -> Int {\n    let v = vec.new_vec();\n    let w = vec.push(v, 42);\n    vec.vec_len(w)\n}\nfn main() -> Int { 0 }\n",
    ];
    for source in cases {
        let (front, path, _dir) = frontend_for_source(source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }
}

#[test]
fn payloads_typed_by_their_variant_build() {
    // The checker recorded the type of `map.new_map()` for code generation
    // only when the enum of the variant had type parameters. The build of the
    // others failed with `E5012` (`aic_map_new_intrinsic`).
    let types = "import std.map;\nimport std.set;\nimport std.vec;\nenum Session { Guest, User(String, Map[String, Int]) }\nenum Part { Tags(Map[String, Int]), Names(Vec[String]), Unique(Set[String]), Both(Vec[Int], Option[Int]), Of(Session) }\nenum Typed[T] { Item(T, Map[String, Int]), Only(Map[String, T]), First(Map[String, T], Int) }\nfn size(s: Session) -> Int { match s { User(_, tags) => map.size(tags), Guest => 0 } }\n";
    let bodies = [
        "let s = User(\"bob\", map.new_map()); size(s)",
        "let s = User((\"bob\", map.new_map())); size(s)",
        "let s = Session::User(\"bob\", map.new_map()); size(s)",
        "let s = Tags(map.new_map()); 0",
        "let s = Names(vec.new_vec()); 0",
        "let s = Names([]); 0",
        "let s = Unique(set.new_set()); 0",
        "let s = Both(vec.new_vec(), None()); 0",
        "let s = Both([], if true { None() } else { None() }); 0",
        "let s = Of(User(\"bob\", map.new_map())); 0",
        "let s = [User(\"bob\", map.new_map())]; vec.vec_len(s)",
        "let s = (1, User(\"bob\", map.new_map())); s.0",
        "let s = Some(User(\"bob\", map.new_map())); 0",
        "match User(\"bob\", map.new_map()) { User(_, tags) => map.size(tags), Guest => 0 }",
        "User(\"bob\", map.new_map()); 0",
        "let s = Item(1, map.new_map()); 0",
        "let s = Only::[Int](map.new_map()); 0",
        "let s = First::[Int](map.new_map(), 1); 0",
    ];
    for body in bodies {
        let source = format!("{types}fn main() -> Int {{ {body} }}\n");
        let (front, path, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).is_empty(),
            "{body}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{body}"
        );
    }
}

#[test]
fn lets_no_later_use_types_still_fail_check() {
    // A binding whose type nothing fixes is still `E1204` in `liyana check`;
    // before #513, a binding hidden by a new one of the same name before any
    // use passed the checker and failed the build with `E5012`.
    let cases = [
        ("import std.vec;\nfn main() -> Int {\n    let v = vec.new_vec();\n    0\n}\n", "E1204"),
        ("import std.vec;\nfn main() -> Int {\n    let v = vec.new_vec();\n    let v = 5;\n    v\n}\n", "E1204"),
        ("import std.vec;\nfn main() -> Int {\n    let v = vec.new_vec();\n    let f = |x: Int| -> Int { vec.vec_len(vec.push(v, x)) };\n    f(1)\n}\n", "E1204"),
        ("import std.vec;\nfn wrap[T](x: T) -> Vec[T] {\n    let v = vec.new_vec();\n    vec.push(v, x)\n}\nfn main() -> Int { 0 }\n", "E1204"),
        ("import std.vec;\nfn ints(v: Vec[Int]) -> Int { 0 }\nfn strs(v: Vec[String]) -> Int { 0 }\nfn main() -> Int {\n    let v = vec.new_vec();\n    ints(v) + strs(v)\n}\n", "E1214"),
    ];
    for (source, code) in cases {
        let (front, _path, _dir) = frontend_for_source(source);
        assert_eq!(error_codes(&front), vec![code.to_string()], "{source}");
    }
}

#[test]
fn bound_trait_methods_build_whatever_the_parameter_is_called() {
    // #514: a method of a bound trait type-checked only when the function's
    // type parameter had the trait's parameter name: with `trait Show[T]`,
    // `fn s[X: Show](y: X) -> Int { y.show() }` was `E1214` (`receiver for
    // 'Show::show' expected 'T', found 'X'`). Each program must now pass
    // `liyana check` and lower in code generation.
    const TRAITS: &str = "trait Show[T] { fn show(self: T) -> Int; }\n\
         trait Combine[T] { fn combine(self: T, other: T) -> T; fn wrap(self: T) -> Option[T]; }\n\
         struct Meter { value: Int }\n\
         impl Show[Int] { fn show(self: Int) -> Int { self } }\n\
         impl Show[Meter] { fn show(self: Meter) -> Int { self.value } }\n\
         impl Combine[Int] {\n\
             fn combine(self: Int, other: Int) -> Int { self + other }\n\
             fn wrap(self: Int) -> Option[Int] { Some(self) }\n\
         }\n\
         impl Combine[Meter] {\n\
             fn combine(self: Meter, other: Meter) -> Meter { Meter { value: self.value + other.value } }\n\
             fn wrap(self: Meter) -> Option[Meter] { Some(self) }\n\
         }\n";
    let bodies = [
        // The program from the issue.
        "fn s[X: Show](y: X) -> Int { y.show() }\nfn main() -> Int { s(1) }\n",
        // A `where` clause.
        "fn w[Item](y: Item) -> Int where Item: Show { y.show() }\nfn main() -> Int { w(Meter { value: 1 }) }\n",
        // Two parameters bound by one trait, and two bounds on one parameter.
        "fn two[A: Show, B: Show](a: A, b: B) -> Int { a.show() + b.show() }\nfn main() -> Int { two(1, Meter { value: 2 }) }\n",
        "fn both[V: Combine + Show, W: Show](v: V, w: W) -> Int {\n    let c = v.combine(v);\n    c.show() + w.show()\n}\nfn main() -> Int { both(Meter { value: 3 }, 4) }\n",
        // The trait's parameter in a parameter, a return and inside `Option`,
        // with the function's own `T` bound by another trait.
        "fn f[A: Combine, T: Show](a: A, t: T) -> Int {\n    let w: Option[A] = a.combine(a).wrap();\n    match w { Some(_) => t.show(), None => 0 }\n}\nfn main() -> Int { f(Meter { value: 1 }, 2) + f(3, Meter { value: 4 }) }\n",
        // Inherent impl methods with bounded method parameters.
        "struct Holder { base: Int }\nimpl Holder { fn total[Q: Show](self: Holder, q: Q) -> Int { self.base + q.show() } }\nstruct Wrap[E] { inner: E }\nimpl Wrap { fn shown[V: Show](self: Wrap[V]) -> Int { self.inner.show() } }\nfn main() -> Int { Holder { base: 1 }.total(2) + Wrap { inner: Meter { value: 3 } }.shown() }\n",
        // A closure and a loop in the generic body.
        "fn looped[Item: Combine + Show](x: Item) -> Int {\n    let f = |z: Item| -> Int { z.show() };\n    let mut total = 0;\n    for i in 0..2 { total = total + x.combine(x).show(); }\n    f(x) + total\n}\nfn main() -> Int { looped(Meter { value: 3 }) }\n",
    ];
    for body in bodies {
        let source = format!("{TRAITS}{body}");
        let (front, path, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }

    // A method that is on no bound of the parameter is still rejected.
    let source = format!(
        "{TRAITS}fn s[X: Combine](y: X) -> Int {{ y.show() }}\nfn main() -> Int {{ s(1) }}\n"
    );
    let (front, _path, _dir) = frontend_for_source(&source);
    assert_eq!(error_codes(&front), vec!["E1228".to_string()], "{source}");
}

#[test]
fn bounded_struct_and_enum_parameters_agree_between_check_and_build() {
    // #515: bounds on struct and enum parameters were parsed and ignored, so
    // `struct S[T: Nope]` and `S { v: 1 }` for `struct S[T: Show]` without
    // `impl Show[Int]` passed `liyana check`. Valid programs must pass `aic
    // check` and lower in code generation; invalid ones fail `liyana check`.
    const DECLS: &str = "trait Show[T] { fn show(self: T) -> Int; }\n\
         struct Meter { value: Int }\n\
         impl Show[Int] { fn show(self: Int) -> Int { self } }\n\
         impl Show[Meter] { fn show(self: Meter) -> Int { self.value } }\n\
         struct Holder[T: Show] { v: T }\n\
         struct Pair[T: Show](T, T);\n\
         enum Choice[T: Show] { One(T), Nothing }\n\
         fn inner[T: Show](y: T) -> Int { y.show() }\n";
    let valid = [
        // Literals, tuple structs and enum constructors with satisfied bounds.
        "fn main() -> Int {\n    let h = Holder { v: Meter { value: 3 } };\n    let p = Pair(1, 2);\n    let c = One(4);\n    let n: Choice[Meter] = Nothing;\n    h.v.value + p.0 + match c { One(x) => x, Nothing => 0 } + match n { One(m) => m.value, Nothing => 5 }\n}\n",
        // A bound method on a field, through a bounded function and an
        // `impl` method.
        "fn shown[T: Show](h: Holder[T]) -> Int { h.v.show() }\nimpl Holder { fn twice[T: Show](self: Holder[T]) -> Int { self.v.show() * 2 } }\nfn main() -> Int { shown(Holder { v: 1 }) + Holder { v: Meter { value: 2 } }.twice() }\n",
        // Bounded type parameters build bounded types and pass on to bounded
        // functions (inline and `where` bounds).
        "fn wrap[U: Show](x: U) -> Holder[U] { Holder { v: x } }\nfn outer[T: Show](y: T) -> Int { inner(y) }\nfn outer_where[Q](y: Q) -> Int where Q: Show { inner(y) + wrap(y).v.show() }\nfn main() -> Int { outer(1) + outer_where(Meter { value: 2 }) }\n",
        // A struct whose field applies another bounded type to its own
        // bounded parameter.
        "struct Outer[U: Show] { h: Holder[U], c: Choice[U] }\nfn main() -> Int {\n    let o = Outer { h: Holder { v: 1 }, c: One(2) };\n    o.h.v.show() + match o.c { One(x) => x.show(), Nothing => 0 }\n}\n",
    ];
    for body in valid {
        let source = format!("{DECLS}{body}");
        let (front, path, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }

    let invalid = [
        // The three programs from the issue.
        ("struct S[T: Nope] { v: T }\nfn main() -> Int { let s = S { v: 1 }; s.v }\n", vec!["E1259"]),
        ("enum E[T: Nope] { A(T), B }\nfn main() -> Int { 0 }\n", vec!["E1259"]),
        ("trait Shown[T] { fn shown(self: T) -> Int; }\nstruct S[T: Shown] { v: T }\nfn main() -> Int { let s = S { v: 1 }; s.v }\n", vec!["E1258"]),
        // Tuple struct, enum constructor and annotation.
        ("fn main() -> Int { let p = Pair(true, false); 0 }\n", vec!["E1258"]),
        ("fn main() -> Int { let c = One(\"x\"); 0 }\n", vec!["E1258"]),
        ("fn main() -> Int { let c: Choice[Bool] = Nothing; 0 }\n", vec!["E1258"]),
        // An unbounded type parameter, in a signature and in a call.
        ("fn wrap[U](x: U) -> Holder[U] { Holder { v: x } }\nfn main() -> Int { wrap(1).v }\n", vec!["E1258"]),
        ("fn outer[T](y: T) -> Int { inner(y) }\nfn main() -> Int { outer(1) }\n", vec!["E1258"]),
    ];
    for (body, codes) in invalid {
        let source = format!("{DECLS}{body}");
        let (front, _path, _dir) = frontend_for_source(&source);
        let expected = codes.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        assert_eq!(error_codes(&front), expected, "{source}");
    }
}

#[test]
fn integer_literals_above_int64_max_check_and_build_alike() {
    // #516: literals up to `UInt64`'s maximum and down to `Int64`'s minimum
    // were E0004 in the lexer. Every program `liyana check` accepts must lower;
    // a literal outside its type fails `liyana check` with a stable code.
    let valid = [
        "fn main() -> Int { let x: UInt64 = 18446744073709551615u64; 0 }\n",
        "fn main() -> Int { let x: USize = 9223372036854775808; 0 }\n",
        "fn main() -> Int { let m = -9223372036854775808i64; 0 }\n",
        "fn main() -> Int { let m: Int = -9223372036854775808; if m < 0 { 0 } else { 1 } }\n",
        "const TOP: UInt64 = 18446744073709551615;\nconst LOW: Int = -9223372036854775808;\nstruct Limits { top: UInt64 = 18446744073709551615, low: Int64 = -9223372036854775808i64 }\nfn main() -> Int { let l = Limits {}; if l.top == TOP && l.low == -9223372036854775808i64 && LOW < 0 { 0 } else { 1 } }\n",
        "fn top() -> UInt64 { 18446744073709551615 }\nfn pick(x: UInt64) -> Int { match x { 18446744073709551615 => 2, 9223372036854775808..=18446744073709551614 => 1, _ => 0 } }\nfn main() -> Int { pick(top()) + pick(9223372036854775808) }\n",
        "fn low(x: Int) -> Int { match x { -9223372036854775808 => 1, _ => 0 } }\nfn main() -> Int { low(-9223372036854775808) }\n",
        "fn half(x: UInt64) -> UInt64 requires x >= 9223372036854775808 { x / 2 }\nfn main() -> Int { if half(18446744073709551615) == 9223372036854775807 { 0 } else { 1 } }\n",
        "fn main() -> Int { let a: Int128 = -170141183460469231731687303715884105728; let b: UInt128 = 340282366920938463463374607431768211455; if a < 0 && b > 0 { 0 } else { 1 } }\n",
    ];
    for source in valid {
        let (front, path, _dir) = frontend_for_source(source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }

    let invalid = [
        ("fn main() -> Int { let x = 9223372036854775808; 0 }\n", "E1204"),
        ("fn main() -> Int { let x: UInt64 = 18446744073709551616; 0 }\n", "E1204"),
        ("fn main() -> Int { let x = 18446744073709551616u64; 0 }\n", "E1204"),
        ("fn main() -> Int { let x = 9223372036854775808i64; 0 }\n", "E1204"),
        ("fn main() -> Int { let x: Int = -9223372036854775809; 0 }\n", "E1204"),
        ("const C: UInt64 = 18446744073709551616;\nfn main() -> Int { 0 }\n", "E1204"),
        ("fn f(x: UInt64) -> Int { match x { 18446744073709551616 => 1, _ => 0 } }\nfn main() -> Int { f(1) }\n", "E1234"),
    ];
    for (source, code) in invalid {
        let (front, _path, _dir) = frontend_for_source(source);
        assert!(
            error_codes(&front).iter().any(|c| c == code),
            "{source}\n{:#?}",
            front.diagnostics
        );
    }
    let (front, _path, _dir) = frontend_for_source(
        "fn main() -> Int { let x = 340282366920938463463374607431768211456; 0 }\n",
    );
    assert!(
        error_codes(&front).iter().any(|c| c == "E0004"),
        "{:#?}",
        front.diagnostics
    );
}

#[test]
fn imports_sharing_a_last_segment_build_through_full_paths() {
    // `import a.util; import b.util;` used to fail `liyana check` with E2104
    // at the imports, whatever the calls were. Full-path calls now check
    // and build, also when both modules declare a function of the same
    // name and when the shared tail is a std module's (`std.vec`).
    let dir = tempfile::tempdir().expect("tempdir");
    let files = [
        (
            "main.aic",
            "import std.vec;\nimport app.vec;\nimport a.util;\nimport b.util;\n\nfn main() -> Int {\n    let v: Vec[Int] = std.vec.new_vec();\n    let w = std.vec.push(v, a.util.same());\n    std.vec.vec_len(w) + app.vec.extra() + b.util.same()\n}\n",
        ),
        ("a/util.aic", "module a.util;\n\npub fn same() -> Int {\n    1\n}\n"),
        ("b/util.aic", "module b.util;\n\npub fn same() -> Int {\n    2\n}\n"),
        ("app/vec.aic", "module app.vec;\n\npub fn extra() -> Int {\n    39\n}\n"),
    ];
    for (path, text) in files {
        let file = dir.path().join(path);
        fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
        fs::write(&file, text).expect("write module");
    }
    let path = dir.path().join("main.aic");
    let front = run_frontend(&path).expect("frontend");
    assert!(error_codes(&front).is_empty(), "{:#?}", front.diagnostics);
    assert_eq!(codegen_error_codes(&front, &path), Vec::<String>::new());

    // The short alias stays an error in `liyana check`, so it never reaches
    // code generation.
    fs::write(
        &path,
        "import a.util;\nimport b.util;\n\nfn main() -> Int {\n    util.same()\n}\n",
    )
    .expect("write main");
    let front = run_frontend(&path).expect("frontend");
    assert_eq!(error_codes(&front), vec!["E2104".to_string()]);
}

#[test]
fn a_path_that_names_no_function_value_is_an_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let module = "module a.util;\n\npub fn one() -> Int { 1 }\nfn hidden() -> Int { 1 }\npub fn same[T](x: T) -> T { x }\n";
    fs::create_dir_all(dir.path().join("a")).expect("mkdir");
    fs::write(dir.path().join("a/util.aic"), module).expect("write module");
    let path = dir.path().join("main.aic");
    let cases = [
        ("a.util.on", "E1208", "unknown symbol 'a.util.on'"),
        ("a.util", "E1208", "'a.util' is a module, not a value"),
        (
            "a.other.one",
            "E2102",
            "module qualifier 'a.other' is not imported",
        ),
        (
            "a.util.hidden",
            "E2102",
            "symbol 'a.util.hidden' is private",
        ),
        ("a.util.same", "E1282", "generic function 'same'"),
        (
            "a.util.one.name",
            "E1229",
            "field access requires struct type",
        ),
        ("other.one", "E1208", "unknown symbol 'other'"),
    ];
    for (value, code, message) in cases {
        let source =
            format!("import a.util;\n\nfn main() -> Int {{\n    let f = {value};\n    0\n}}\n");
        fs::write(&path, source).expect("write main");
        let front = run_frontend(&path).expect("frontend");
        assert_eq!(error_codes(&front), vec![code.to_string()], "{value}");
        let first = &front.diagnostics[0].message;
        assert!(first.starts_with(message), "{value}: {first}");
    }
}

#[test]
fn char_and_fixed_width_integer_ranges_check_and_build_alike() {
    // #518: `for c in 'a'..'c'` was E1230 (`Char + Int` in the counter
    // step), and a `Range[Char]` or `Range[UInt8]` value was E1214 plus
    // E1269 on the hidden `aic_for_iter_0`. Every program `liyana check`
    // accepts must lower; a range of values that cannot be counted fails
    // `liyana check` with a stable code.
    let valid = [
        "fn main() -> Int { let mut n = 0; for c in 'a'..'c' { n = n + 1; }; for c in 'a'..='z' { n = n + 1; }; n }\n",
        "import std.range;\nfn main() -> Int { let r = 'a'..'c'; for ch in r { () }; 0 }\n",
        "import std.range;\nfn main() -> Int { let r = 1u8..3u8; for b in r { () }; 0 }\n",
        "import std.range;\nfn letters(r: Range[Char]) -> Int { let mut n = 0; for c in r { n = n + 1; }; n }\nfn bytes() -> Range[UInt8] { 0u8..=255u8 }\nfn main() -> Int { let mut n = letters('a'..='c'); for b in bytes() { n = n + 1; }; n }\n",
        "fn main() -> Int { let mut n = 0; for b in 250u8..=255u8 { n = n + 1; }; for c in '\\u{D7FF}'..='\\u{E000}' { n = n + 1; }; for c in '\\u{10FFFE}'..='\\u{10FFFF}' { n = n + 1; }; n }\n",
        "import std.range;\nfn main() -> Int { let a = -2i8..=1i8; let b = 65534u16..=65535u16; let c = 0i32..3i32; let d = 18446744073709551614u64..=18446744073709551615u64; let e = 340282366920938463463374607431768211454u128..=340282366920938463463374607431768211455u128; let lo: ISize = -1; let hi: USize = 2; let z: USize = 0; let mut n = 0; for v in a { n = n + 1; }; for v in b { n = n + 1; }; for v in c { n = n + 1; }; for v in d { n = n + 1; }; for v in e { n = n + 1; }; for v in lo..=lo { n = n + 1; }; for v in z..hi { n = n + 1; }; n }\n",
        "total fn walk() -> Int { for c in 'a'..='z' { () }; for b in 0u8..=255u8 { () }; 0 }\nfn main() -> Int { walk() }\n",
        "import std.range;\nfn main() -> Int { let c = 'a'..'c'; let r = 1..3; let mut n = 0; for x in &c { n = n + 1; }; for i in &r { n = n + i; }; n }\n",
    ];
    for source in valid {
        let (front, path, _dir) = frontend_for_source(source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }

    let invalid = [
        ("fn main() -> Int { for x in 1.0..3.0 { () }; 0 }\n", "E1311"),
        ("fn main() -> Int { for s in \"a\"..\"c\" { () }; 0 }\n", "E1311"),
        ("import std.range;\nfn main() -> Int { let r = range.new_range(1.5, 2.5, false); for x in r { () }; 0 }\n", "E1228"),
        ("import std.range;\nfn f[T](r: Range[T]) -> Int { for x in r { () }; 0 }\nfn main() -> Int { 0 }\n", "E1228"),
    ];
    for (source, code) in invalid {
        let (front, _path, _dir) = frontend_for_source(source);
        let codes = error_codes(&front);
        assert!(
            codes.iter().any(|c| c == code),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert!(
            front
                .diagnostics
                .iter()
                .all(|d| !d.message.contains("aic_for_")),
            "{source}\n{:#?}",
            front.diagnostics
        );
    }
}

#[test]
fn underscore_discards_check_and_build_alike() {
    // #519: `let _ = e;` and `for _ in items` were E1031, and `for _` added
    // a cascading E1003. `_` binds no name: it cannot be read, repeated
    // discards do not clash, and a discarded local stays usable.
    let valid = [
        "fn f() -> Int { 1 }\nfn main() -> Int { let _ = f(); let _ = f(); let _: Int = f(); 0 }\n",
        "fn main() -> Int { for _ in 0..3 { }; for _ in 0..=3 { }; for _ in 'a'..'c' { }; 0 }\n",
        "import std.range;\nimport std.vec;\nfn main() -> Int { let r = 0..3; let b = 1u8..=3u8; let v: Vec[Int] = [1, 2]; let mut n = 0; for _ in r { n += 1; } for _ in b { n += 1; } for _ in v { for _ in &r { n += 1; } } n }\n",
        "struct P { x: Int, s: String }\nfn main() -> Int { let p = P { x: 1, s: \"a\" }; let _ = p; let _ = p.s; let _ = p; p.x }\n",
        "fn main() -> Int { let mut n = 1; let _ = &mut n; n = 2; let _ = &n; n = 3; n }\n",
        "import std.vec;\nfn main() -> Int { let v = []; let _ = v; let w: Vec[Int] = v; let _: Option[Int] = None; w.len() }\n",
        "fn f(c: Bool) -> Result[Int, Int] { let _ = (if c { Ok(1) } else { return Err(2); })?; let _ = loop { break 1; }; let _ = (); Ok(3) }\nfn main() -> Int { let _ = f(true); 0 }\n",
        "fn drain[T](x: T) -> () { let _ = x; }\nfn main() -> Int { drain(1); drain(\"a\"); let _ = |x: Int| -> Int { let _ = x; 1 }; 0 }\n",
        "total fn count() -> Int { for _ in 0..3 { let _ = 1; }; 0 }\nfn main() -> Int { count() }\n",
    ];
    for source in valid {
        let (front, path, _dir) = frontend_for_source(source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }

    let invalid = [
        ("fn main() -> Int { let _ = 1; let x = _; 0 }\n", "E1041"),
        ("fn main() -> Int { let mut _ = 1; 0 }\n", "E1031"),
        ("fn main() -> Int { let _: Int = \"a\"; 0 }\n", "E1204"),
        ("fn main() -> Int { let _ = None; 0 }\n", "E1204"),
        ("fn main() -> Int { let _ = missing(); 0 }\n", "E1218"),
        ("fn main() -> Int { for _ in 5 { }; 0 }\n", "E1228"),
        ("import std.fs;\nfn f(p: FileHandle) -> Result[Bool, FsError] effects { fs } capabilities { fs } { let q = p; let _ = p; file_close(q) }\nfn main() -> Int { 0 }\n", "E1277"),
    ];
    for (source, code) in invalid {
        let (front, _path, _dir) = frontend_for_source(source);
        assert_eq!(
            error_codes(&front),
            vec![code.to_string()],
            "{source}\n{:#?}",
            front.diagnostics
        );
    }
}

#[test]
fn closed_parser_gaps_check_and_build_alike() {
    // #520: `pub (Int, Int)` was E1090, braces in an assignment index E1030,
    // and `if x {}` E1029 because `x {}` was read as a struct literal.
    let valid = [
        "struct S(pub (Int, Int), pub(crate) (Int, Int), pub(crate) Int, pub ());\nfn main() -> Int { let s = S((1, 2), (3, 4), 5, ()); s.0.1 + s.1.0 + s.2 }\n",
        "struct W[T](pub (T, T));\nfn main() -> Int { let w = W((1, 2)); w.0.1 }\n",
        "import std.vec;\nfn main() -> Int { let mut v = [1, 2]; v[{0}] = 2; v[{0}] += 1; v[{ let i = 0; i + 1 }] = 4; v[if v[{0}] == 3 { 0 } else { 1 }] *= 2; v[0] }\n",
        "import std.vec;\nstruct Item { qty: Int, tags: Vec[Int] }\nfn main() -> Int { let mut v = [Item { qty: 1, tags: [1] }]; v[{0}].tags[{0}] = 3; v[{ 0 }].qty -= 1; v[0].qty }\n",
        "fn f(x: Bool) -> Int { if x {} 0 }\nfn main() -> Int { f(true) }\n",
        "fn f(x: Bool, y: Bool) -> () requires x { if y {} else if x {} else {} while y {} }\nfn g(x: Bool) -> () requires x ensures x {}\nfn main() -> Int { f(true, false); g(true); 0 }\n",
        "import std.vec;\nfn main() -> Int { let xs = [1]; let n = 2; let o: Option[Int] = None; for i in xs {} for i in 0..n {} if let Some(a) = o {} while let Some(a) = o {} 0 }\n",
        "struct F { on: Bool = true }\nfn main() -> Int { let f = F {}; if (F {}).on {} if match 1 { 1 => F {}, _ => f }.on { 1 } else { 0 } }\n",
    ];
    for source in valid {
        let (front, path, _dir) = frontend_for_source(source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }

    let invalid = [
        ("struct P { v: Int }\nimpl P { fn g(self x: Int) -> Int { self.v + x } }\nfn main() -> Int { let p = P { v: 1 }; p.g(2) }\n", "E1024"),
        ("trait T[A] { fn g(self: A x: Int) -> Int; }\nfn main() -> Int { 0 }\n", "E1024"),
        ("struct S(pub(crat) Int);\nfn main() -> Int { 0 }\n", "E1090"),
        ("import std.vec;\nfn main() -> Int { let mut v = [1]; v[{true}] = 2; 0 }\n", "E1297"),
        ("fn main() -> Int { let x = 1; if x {} 0 }\n", "E1219"),
        ("fn main() -> Int { let x = true; match x {} 0 }\n", "E1246"),
    ];
    for (source, code) in invalid {
        let (front, _path, _dir) = frontend_for_source(source);
        assert_eq!(
            error_codes(&front),
            vec![code.to_string()],
            "{source}\n{:#?}",
            front.diagnostics
        );
    }
}

#[test]
fn a_constructor_before_a_question_mark_has_the_error_type_of_the_function() {
    // Code generation took `Result[Int, Int]` for `Ok(4)` (`E5022`).
    let functions = [
        "fn f() -> Result[Int, String] { let v = Ok(4)?; Ok(v) }",
        "struct E { code: Int }\nfn f() -> Result[Int, E] { let v = Ok(4)?; Ok(v) }",
        "fn f() -> Result[Int, UInt8] { let v: Int = Ok(4)?; Ok(v) }",
        "fn f() -> Result[Int, String] { Ok(Ok(4)? * 2) }",
        "fn f() -> Result[Int, String] { let v = Ok(Ok(4)?)?; Ok(v) }",
        "fn f() -> Result[Int, String] { let v: Int = Err(\"bad\")?; Ok(v) }",
        "fn g[T](x: T) -> Result[T, String] { let v = Ok(x)?; Ok(v) }\nfn f() -> Result[Int, String] { g(4) }",
        "fn f() -> Result[Int, String] { let g = |x: Int| -> Result[Int, String] { let v = Ok(x)?; Ok(v) }; g(4) }",
    ];
    for function in functions {
        let source =
            format!("{function}\nfn main() -> Int {{ match f() {{ Ok(v) => v, Err(_) => 0 }} }}\n");
        let (front, path, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }
    let wrong =
        "fn f() -> Result[Int, String] { let v: Int = Err(4)?; Ok(v) }\nfn main() -> Int { 0 }\n";
    let (front, _path, _dir) = frontend_for_source(wrong);
    assert_eq!(error_codes(&front), ["E1262"], "{:#?}", front.diagnostics);
}

#[test]
fn an_impl_for_an_alias_is_one_for_its_type() {
    const SHOW: &str = "trait Show[T] { fn show(self: T) -> Int; }\nstruct S { n: Int }\n";
    let accepted = [
        // The method was stored under the name of the alias (`E1228`).
        "type A = S;\nimpl Show[A] { fn show(self: A) -> Int { self.n } }\nfn main() -> Int { let s = S { n: 4 }; s.show() }\n",
        // An alias of an alias, and the alias in the body.
        "type A = B;\ntype B = S;\nimpl Show[A] { fn show(self: S) -> Int { let same: A = self; same.n } }\nfn main() -> Int { S { n: 4 }.show() }\n",
        // A bound.
        "type A = S;\nimpl Show[A] { fn show(self: A) -> Int { self.n } }\nfn f[T: Show](x: T) -> Int { x.show() }\nfn main() -> Int { let a: A = S { n: 1 }; f(a) }\n",
        // A generic alias.
        "struct W[T] { v: T }\ntype P[T] = W[T];\nimpl Show[P[Int]] { fn show(self: P[Int]) -> Int { self.v } }\nfn main() -> Int { W { v: 2 }.show() }\n",
    ];
    for body in accepted {
        let source = format!("{SHOW}{body}");
        let (front, path, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }
    for (alias, name) in [("A", "S"), ("Float", "Float64")] {
        let twice = format!(
            "{SHOW}type A = S;\nimpl Show[{alias}] {{ fn show(self: {alias}) -> Int {{ 1 }} }}\nimpl Show[{name}] {{ fn show(self: {name}) -> Int {{ 2 }} }}\nfn main() -> Int {{ 0 }}\n"
        );
        let (front, _path, _dir) = frontend_for_source(&twice);
        assert!(
            error_codes(&front).contains(&"E1105".to_string()),
            "{twice}\n{:#?}",
            front.diagnostics
        );
    }
}

#[test]
fn an_alias_keeps_its_meaning_out_of_other_modules() {
    let accepted = [
        // `A`, `B` and `T` are type parameters in `std.concurrent`, which read
        // them as the aliases (`E1212`).
        "import std.concurrent;\nimport std.string;\nstruct S { n: Int }\ntype A = S;\ntype T = String;\nfn main() -> Int { let a: A = S { n: 1 }; let t: T = \"x\"; a.n + len(t) - len(t) }\n",
        // `MapEntry` is a struct of `std.map` (`E1250`).
        "import std.map;\ntype MapEntry = Int;\nfn main() -> Int {\n    let m: Map[String, Int] = map.new_map();\n    let e: MapEntry = 5;\n    e + map.entries(map.insert(m, \"a\", 1)).len\n}\n",
        // A type parameter of the program itself.
        "import std.string;\ntype T = String;\nfn same[T](x: T) -> T { x }\nfn main() -> Int { let s: T = \"ab\"; same(3) + len(s) }\n",
    ];
    for source in accepted {
        let (front, path, _dir) = frontend_for_source(source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }
    let refused = [
        // Messages name an alias as it is written, and a cycle is one error.
        ("type Name = String;\nfn main() -> Int { let n: Name = 1; 0 }\n", "E1204", "'Name'"),
        ("type A = B;\ntype B = A;\nfn main() -> Int { 0 }\n", "E1318", "'A'"),
        ("import std.map;\ntype MapEntry = Int;\nfn main() -> Int { let e: MapEntry[Int] = 5; e }\n", "E1250", "'MapEntry'"),
    ];
    for (source, code, text) in refused {
        let (front, _path, _dir) = frontend_for_source(source);
        let found = front
            .diagnostics
            .iter()
            .any(|it| it.code == code && it.message.contains(text));
        assert!(found, "{source}\n{:#?}", front.diagnostics);
    }
}

#[test]
fn values_become_trait_objects_inside_new_containers() {
    const SPEAK: &str = "import std.vec;\ntrait Speak { fn speak(self: Self) -> Int; }\nstruct Dog { n: Int }\nstruct Cat { n: Int }\nimpl Speak[Dog] { fn speak(self: Dog) -> Int { self.n } }\nimpl Speak[Cat] { fn speak(self: Cat) -> Int { self.n * 2 } }\nstruct Cell[T] { v: T }\nenum Pick[T] { One(T), Two(T, T) }\nfn first[T](a: T, b: T) -> T { a }\n";
    let accepted = [
        "fn main() -> Int { let v: Vec[dyn Speak] = [Dog { n: 1 }, Cat { n: 2 }]; v.len }\n",
        "fn all() -> Vec[dyn Speak] { [Cat { n: 2 }] }\nfn main() -> Int { all().len }\n",
        "fn count(v: Vec[dyn Speak]) -> Int { v.len }\nfn main() -> Int { count([Dog { n: 1 }, Dog { n: 2 }]) + count([]) }\n",
        "fn main() -> Int { let v: Vec[dyn Speak] = vec.push(vec.push(vec.new_vec(), Dog { n: 1 }), Cat { n: 2 }); v.len }\n",
        "fn main() -> Int { let v: Vec[Vec[dyn Speak]] = [[Dog { n: 1 }], []]; v.len }\n",
        "fn main() -> Int { let s: dyn Speak = first(Dog { n: 1 }, Cat { n: 2 }); s.speak() }\n",
        "fn main() -> Int { let c: Cell[dyn Speak] = Cell { v: Dog { n: 1 } }; c.v.speak() }\n",
        "fn main() -> Int { let t: (dyn Speak, Int) = (Dog { n: 1 }, 2); t.0.speak() + t.1 }\n",
        "fn main() -> Int { let p: Pick[dyn Speak] = Two(Dog { n: 1 }, Cat { n: 2 }); match p { One(a) => a.speak(), Two(a, b) => a.speak() + b.speak() } }\n",
        "fn get(ok: Bool) -> Result[dyn Speak, Int] { if ok { Ok(Dog { n: 1 }) } else { Err(1) } }\nfn main() -> Int { let o: Option[dyn Speak] = Some(Cat { n: 2 }); match o { Some(c) => c.speak(), None => match get(true) { Ok(d) => d.speak(), Err(e) => e } } }\n",
    ];
    for body in accepted {
        let source = format!("{SPEAK}{body}");
        let (front, path, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }
    // The parameters of a generic function that name no type parameter.
    const GENERIC: &str = "fn all[T](by: T, v: Vec[dyn Speak]) -> Int { let mut n = 0; for s in v { n = n + s.speak(); } n }\nfn one[T](by: T, o: Option[dyn Speak]) -> Int { match o { Some(s) => s.speak(), None => 0 } }\nfn sum[T](by: T, v: Vec[Int]) -> Int { v.len }\nfn num[T](by: T, o: Option[Int]) -> Int { match o { Some(n) => n, None => 0 } }\ntype Ints = Vec[Int];\nfn len[T](by: T, v: Ints) -> Int { v.len }\nfn last[T](by: T, v: Vec[T]) -> Int { v.len }\n";
    let calls = [
        "one(\"a\", Some(Dog { n: 1 })) + one(1, None())",
        "all(\"a\", [Dog { n: 1 }, Cat { n: 2 }]) + all(1, [Dog { n: 1 }, Dog { n: 2 }]) + all(1, [])",
        "all(\"a\", vec.new_vec()) + one(\"a\", vec.get([Dog { n: 1 }], 0))",
        // `E5012` as well, without a trait object.
        "sum(\"a\", vec.new_vec()) + sum(\"a\", []) + len(1, vec.new_vec()) + last(1u8, vec.new_vec())",
        "num(\"a\", Some(7i8))",
    ];
    for call in calls {
        let source = format!("{SPEAK}{GENERIC}fn main() -> Int {{ {call} }}\n");
        let (front, path, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }
    let refused = [
        // An existing container is not converted. These passed the check and
        // failed in code generation.
        ("fn main() -> Int { let dogs = [Dog { n: 1 }]; let v: Vec[dyn Speak] = dogs; v.len }\n", "E1204"),
        ("fn count(v: Option[dyn Speak]) -> Int { 1 }\nfn main() -> Int { let dog = Some(Dog { n: 1 }); count(dog) }\n", "E1214"),
        ("struct Home { pet: Option[dyn Speak] }\nfn main() -> Int { let dog = Some(Dog { n: 1 }); let h = Home { pet: dog }; 0 }\n", "E1226"),
        // A type without the trait.
        ("fn main() -> Int { let v: Vec[dyn Speak] = [Dog { n: 1 }, 5]; v.len }\n", "E1214"),
    ];
    for (index, (body, code)) in refused.into_iter().enumerate() {
        let source = format!("{SPEAK}{body}");
        let (front, _path, _dir) = frontend_for_source(&source);
        assert_eq!(
            error_codes(&front),
            vec![code.to_string()],
            "{source}\n{:#?}",
            front.diagnostics
        );
        let explains = |help: &String| help.contains("a container that exists is not converted");
        let is_explained = (front.diagnostics.iter()).any(|it| it.help.iter().any(explains));
        assert_eq!(
            is_explained,
            index < 3,
            "{source}\n{:#?}",
            front.diagnostics
        );
    }
}

#[test]
fn recursive_types_and_boxes_check_and_build() {
    // #473.
    const IMPORTS: &str = "import std.box;\nimport std.io;\nimport std.vec;\n";
    let valid = [
        // a list
        "enum List[T] { Nil, Cons(T, Box[List[T]]) }\nfn count[T](l: List[T]) -> Int { match l { Nil => 0, Cons(_, rest) => 1 + count(*rest) } }\nfn main() -> Int { count(Cons(\"a\", box.new_box(Nil()))) }\n",
        // an empty list whose type comes from the item before it, or from the result
        "enum List[T] { Nil, Cons(T, Box[List[T]]) }\nfn id[T](x: T) -> T { x }\nfn main() -> Int { let a = Cons(\"a\", box.new_box(Cons(\"b\", box.new_box(Nil())))); let b: List[Int] = id(Nil()); match a { Cons(_, rest) => match *rest { Nil => 1, _ => 2 }, Nil => match b { Nil => 3, _ => 4 } } }\n",
        "enum Rose[T] { Leaf, N(T, Vec[Rose[T]], Option[T]) }\nfn main() -> Int { let r = N(1.5, [], None()); match N(2.5, [r, Leaf()], None()) { N(_, kids, _) => vec.vec_len(kids), Leaf => 0 } }\n",
        // through a vector
        "struct Node { id: Int, kids: Vec[Node] }\nfn sum(n: Node) -> Int { let mut s = n.id; for k in n.kids { s = s + sum(k); }; s }\nfn main() -> Int { sum(Node { id: 1, kids: [Node { id: 2, kids: [] }] }) }\n",
        // two types
        "struct Dir { name: String, first: Option[Box[Entry]] }\nenum Entry { File(Int), Sub(Dir) }\nfn size(d: Dir) -> Int { match d.first { Some(File(n)) => n, Some(Sub(s)) => size(s), None => 0 } }\nfn main() -> Int { size(Dir { name: \"a\", first: Some(box.new_box(File(3))) }) }\n",
        // through a function
        "struct Step { next: Fn(Int) -> Option[Step] }\nfn end(n: Int) -> Option[Step] { None() }\nfn main() -> Int { let s = Step { next: end }; let next = s.next; match next(1) { Some(_) => 1, None => 0 } }\n",
        // a type with a parameter behind a box
        "struct Rose[T] { item: T, kids: Vec[Rose[T]], up: Option[Box[Rose[T]]] }\nfn main() -> Int { let r = Rose { item: 1.5, kids: [], up: None() }; let s = Rose { item: 2.5, kids: [r], up: Some(box.new_box(r)) }; vec.vec_len(s.kids) }\n",
        // contents that change
        "struct P { x: Int, tags: Vec[Int] }\nfn main() -> Int { let mut b = box.new_box(P { x: 1, tags: [1] }); let c = b; (*b).x += 4; (*b).tags[0] = 7; let old = *b; *b = P { x: 9, tags: [] }; old.x + (*c).x + (*b).x }\n",
        // a box in a box
        "fn main() -> Int { let b = box.new_box(box.new_box(Some(4))); let n = match b { Some(4) => 1, Some(k) => k, None => 0 }; match **b { Some(k) => k + n, None => 0 } }\n",
        // a star on the next line
        "fn main() -> Int { let mut b = box.new_box(1); if *b > 0 { *b = 5; }\n*b = *b * *b; while *b < 100 { *b += 40; }\n*b }\n",
    ];
    for source in valid {
        let source = format!("{IMPORTS}{source}");
        let (front, path, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }

    let invalid = [
        (
            "struct Node { v: Int, next: Option[Node] }\nfn main() -> Int { 0 }\n",
            "E1294",
            "`next: Option[Box[Node]]`",
        ),
        (
            "struct Node { v: (Int, Node) }\nfn main() -> Int { 0 }\n",
            "E1294",
            "`v: (Int, Box[Node])`",
        ),
        (
            "enum Tree { Leaf, Node(Tree, Tree) }\nfn main() -> Int { 0 }\n",
            "E1294",
            "`Node(Box[Tree], Box[Tree])`",
        ),
        (
            "enum List[T] { Nil, Cons(T, List[T]) }\nfn main() -> Int { 0 }\n",
            "E1294",
            "`Cons(T, Box[List[T]])`",
        ),
        (
            "struct Pair[T] { a: T, b: T }\nstruct Node { p: Pair[Node] }\nfn main() -> Int { 0 }\n",
            "E1294",
            "`p: Pair[Box[Node]]`",
        ),
        (
            "struct Grow[T] { item: T, next: Option[Box[Grow[Vec[T]]]] }\nfn main() -> Int { 0 }\n",
            "E1337",
            "same type parameters",
        ),
        (
            "enum Nest[T] { Flat(T), Deep(Vec[Nest[Option[T]]]) }\nfn main() -> Int { 0 }\n",
            "E1337",
            "same type parameters",
        ),
        (
            "fn main() -> Int { let n = 1; *n }\n",
            "E1338",
            "remove the `*`",
        ),
        (
            "fn main() -> Int { let mut n = 1; *n = 2; n }\n",
            "E1338",
            "remove the `*`",
        ),
        (
            "fn main() -> Int { let b = box.new_box(1); *b = 2; *b }\n",
            "E1266",
            "`let mut`",
        ),
        (
            "fn main() -> Int { let a = box.new_box(|x: Int| -> Int { x }); let b = a; if a == b { 1 } else { 0 } }\n",
            "E1291",
            "has no `Eq`",
        ),
        (
            "enum List { Nil, Cons(Int, Box[List]) }\nfn f(l: List) -> Int { match l { Nil => 0, Cons(_, Nil) => 1 } }\nfn main() -> Int { f(Nil()) }\n",
            "E1249",
            "missing variant arms",
        ),
    ];
    for (source, code, help) in invalid {
        let source = format!("{IMPORTS}{source}");
        let (front, _path, _dir) = frontend_for_source(&source);
        assert_eq!(
            error_codes(&front),
            vec![code.to_string()],
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert!(
            front
                .diagnostics
                .iter()
                .any(|diag| diag.help.iter().any(|text| text.contains(help))),
            "{source}\n{:#?}",
            front.diagnostics
        );
    }

    // Two types that contain each other are both reported.
    let (front, _path, _dir) = frontend_for_source(
        "struct A { b: Option[B] }\nstruct B { a: Result[A, Int] }\nfn main() -> Int { 0 }\n",
    );
    assert_eq!(error_codes(&front), ["E1294", "E1294"]);
}

#[test]
fn recursive_paths_keep_their_order_and_locations_when_a_wrapper_is_renamed() {
    for wrap in ["Carry", "Zed"] {
        let source = format!(
            "struct {wrap}[A, B] {{ kept: A, lost: B }}\n\
             struct Left {{ a: Right, b: Pair }}\n\
             struct Pair {{ next: {wrap}[Right, Left] }}\n\
             struct Right {{ p: Left }}\n\
             fn main() -> Int {{ 0 }}\n"
        );
        let (front, _, _dir) =
            support::library::driver::run_on_compiler_stack("recursive-names", || {
                frontend_for_source(&source)
            })
            .expect("compiler thread");
        assert_eq!(error_codes(&front), ["E1294", "E1294", "E1294"]);
        let expected = [
            (
                "Left",
                format!("Left.b: Pair -> Pair.next: {wrap}[Right, Left]"),
            ),
            (
                "Pair",
                format!("Pair.next: {wrap}[Right, Left] -> Left.b: Pair"),
            ),
            ("Right", "Right.p: Left -> Left.a: Right".to_string()),
        ];
        for (line, (name, path)) in expected.into_iter().enumerate() {
            let diag = &front.diagnostics[line];
            let span = &diag.spans[0];
            assert_eq!(
                &source[span.start..span.end],
                source.lines().nth(line + 1).unwrap()
            );
            assert_eq!(
                diag.message,
                format!(
                    "recursive type '{name}' has no finite size: it contains itself via {path}"
                )
            );
        }
    }
}

#[test]
fn the_right_side_of_a_logical_operator_is_checked_like_a_branch() {
    const PRELUDE: &str = "import std.concurrent;\nfn add(x: RefMut[Int]) -> Bool { true }\nfn see(x: Ref[Int]) -> Bool { true }\nfn done(tx: Sender[Int]) -> Bool effects { concurrency } capabilities { concurrency } { let _ = close_sender(tx); true }\n";
    let valid = [
        // the borrow of the left side has ended
        "fn main() -> Int { let mut n = 1; let r = add(&mut n) && add(&mut n) || see(&n); if r { 0 } else { 1 } }\n",
        // a right side without a value
        "fn f(x: Bool, n: Int) -> Int { x || return 1; x && loop { if n > 3 { return 2 } else { return 3 }; }; 4 }\nfn main() -> Int { f(true, 1) }\n",
        "fn main() -> Int { let mut i = 0; while true { i = i + 1; i < 5 || break; i > 2 && continue; }; i }\n",
        // a sender that only one path closes, and nobody uses later
        "fn main() -> Int effects { concurrency } capabilities { concurrency } { let ends: (Sender[Int], Receiver[Int]) = channel(); let tx = ends.0; let sent = send(tx, 1); false && { let _ = close_sender(tx); true }; 0 }\n",
    ];
    for source in valid {
        let source = format!("{PRELUDE}{source}");
        let (front, path, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).is_empty(),
            "{source}\n{:#?}",
            front.diagnostics
        );
        assert_eq!(
            codegen_error_codes(&front, &path),
            Vec::<String>::new(),
            "{source}"
        );
    }
    let invalid = [
        ("fn main() -> Int { let r = false && 1; 0 }\n", "E1233"),
        ("fn main() -> Int { let r = 1 && return 2; 0 }\n", "E1233"),
        // the effects of the right side count, also when it never runs
        (
            "fn quiet(tx: Sender[Int]) -> Bool { false && done(tx) }\nfn main() -> Int { 0 }\n",
            "E2001",
        ),
        (
            "fn main() -> Int { let r = true || { let late = 1; late > 0 }; late }\n",
            "E1208",
        ),
        (
            "fn main() -> Int effects { concurrency } capabilities { concurrency } { let ends: (Sender[Int], Receiver[Int]) = channel(); let tx = ends.0; true && { let _ = close_sender(tx); let again = send(tx, 2); true }; 0 }\n",
            "E1277",
        ),
        // a sender that one path closed
        (
            "fn main() -> Int effects { concurrency } capabilities { concurrency } { let ends: (Sender[Int], Receiver[Int]) = channel(); let tx = ends.0; let sent = send(tx, 1); false && { let _ = close_sender(tx); true }; let again = send(tx, 2); 0 }\n",
            "E1277",
        ),
    ];
    for (source, code) in invalid {
        let source = format!("{PRELUDE}{source}");
        let (front, _, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).iter().any(|found| found == code),
            "{source}\n{:#?}",
            front.diagnostics
        );
    }
}

#[test]
fn an_arm_for_many_variants_is_generated_once() {
    // #540: the code of an arm was generated again for each variant it matches.
    let variants = (0..70)
        .map(|n| format!("V{n}(String)"))
        .collect::<Vec<_>>()
        .join(", ");
    let some = (1..40)
        .map(|n| format!("V{n}(t)"))
        .collect::<Vec<_>>()
        .join(" | ");
    let bodies = [
        // A name or `_` for the whole value, and names in an or-pattern.
        "match v { V0(t) => t, other => mark(other) }".to_string(),
        "match v { V0(t) => t, _ => mark(v) }".to_string(),
        format!("match v {{ {some} => mark(V0(t)), _ => \"\" }}"),
        // An arm with a guard in front of arms for some variants, and after them.
        "match v { all if n == 1 => mark(all), V0(t) => t, V1(t) => t, _ => \"\" }".to_string(),
        "match v { V0(t) if n == 1 => t, V1(t) if n == 2 => t, V2(t) if n == 3 => t, rest => mark(rest) }"
            .to_string(),
        // An arm for both values of a `Bool`.
        "match n == 1 { true if n > 0 => \"\", _ => mark(v) }".to_string(),
        "match n == 1 { same => mark(v) }".to_string(),
        // One inside the other: the copies multiplied.
        "match v { a => match v { b => match v { c => match v { d => mark(d) } } } }".to_string(),
    ];
    for body in bodies {
        let source = format!(
            "enum Big {{ {variants} }}\nfn mark(b: Big) -> String {{ \"\" }}\nfn probe(v: Big, n: Int) -> String {{ {body} }}\nfn main() -> Int {{ let _ = probe(V0(\"\"), 1); 0 }}\n"
        );
        let (front, path, _dir) = frontend_for_source(&source);
        assert!(
            error_codes(&front).is_empty(),
            "{body}\n{:#?}",
            front.diagnostics
        );
        let ir = llvm_ir_for(&front, &path);
        // Its definition and one call.
        assert_eq!(ir.matches("@aic_mark(").count(), 2, "{body}");
    }
}
