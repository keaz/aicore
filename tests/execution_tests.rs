use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use aicore::codegen::{
    compile_with_clang_artifact, compile_with_clang_artifact_with_options, ArtifactKind,
    CodegenOptions, CodegenOutput, CompileOptions, LinkOptions, OptimizationLevel,
};
use aicore::diagnostics::Diagnostic;
use aicore::driver::{has_errors, run_on_compiler_stack, FrontendOutput};
use aicore::{codegen, driver, ir, resolver};
use serde_json::Value;
use tempfile::tempdir;

mod support;

// Test threads get a 2 MiB stack, which deeply nested test programs exceed in an unoptimized
// build. These wrappers run the in-process compiler on a thread with the CLI's stack size, so
// `cargo test --test execution_tests` needs no `RUST_MIN_STACK`.
fn run_frontend(path: &Path) -> anyhow::Result<FrontendOutput> {
    run_on_compiler_stack("aic-test-frontend", || driver::run_frontend(path))
        .expect("spawn compiler thread")
}

fn emit_llvm_with_options(
    program: &ir::Program,
    file: &str,
    options: CodegenOptions,
) -> Result<CodegenOutput, Vec<Diagnostic>> {
    emit_llvm_with_resolution_and_options(program, None, file, options)
}

fn emit_llvm_with_resolution_and_options(
    program: &ir::Program,
    resolution: Option<&resolver::Resolution>,
    file: &str,
    options: CodegenOptions,
) -> Result<CodegenOutput, Vec<Diagnostic>> {
    run_on_compiler_stack("aic-test-codegen", || {
        codegen::emit_llvm_with_resolution_and_options(program, resolution, file, options)
    })
    .expect("spawn compiler thread")
}

/// `make test-exec-levels` runs these tests for more than one level.
fn level_of_tests() -> OptimizationLevel {
    match std::env::var("AIC_EXEC_TEST_OPT_LEVEL") {
        Ok(level) => level.parse().expect("AIC_EXEC_TEST_OPT_LEVEL"),
        Err(_) => OptimizationLevel::O0,
    }
}

fn compile_with_clang(llvm_ir: &str, exe: &Path, work: &Path) -> anyhow::Result<PathBuf> {
    let options = CompileOptions {
        opt_level: level_of_tests(),
        ..CompileOptions::default()
    };
    compile_with_clang_artifact_with_options(llvm_ir, exe, work, ArtifactKind::Exe, options)
}

fn compile_and_run_with_setup_and_args_and_input<F>(
    source: &str,
    args: &[&str],
    stdin_input: &str,
    setup: F,
) -> (i32, String, String)
where
    F: FnOnce(&Path),
{
    compile_and_run_with_setup_and_args_and_input_and_env(source, args, stdin_input, &[], setup)
}

fn compile_and_run_with_setup_and_args_and_input_and_env<F>(
    source: &str,
    args: &[&str],
    stdin_input: &str,
    envs: &[(&str, &str)],
    setup: F,
) -> (i32, String, String)
where
    F: FnOnce(&Path),
{
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("main.aic");
    fs::write(&src, source).expect("write source");

    let front = run_frontend(&src).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics: {:#?}",
        front.diagnostics
    );

    let lowered = front.lowered();
    let llvm = emit_llvm_with_resolution_and_options(
        &lowered,
        Some(&front.resolution),
        &src.to_string_lossy(),
        CodegenOptions::default(),
    )
    .expect("emit llvm");

    let exe = dir.path().join("app");
    compile_with_clang(&llvm.llvm_ir, &exe, dir.path()).expect("clang build");

    setup(dir.path());
    let mut command = Command::new(exe);
    command
        .current_dir(dir.path())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in envs {
        command.env(key, value);
    }
    let mut child = command.spawn().expect("run exe");
    {
        let mut stdin = child.stdin.take().expect("child stdin");
        stdin
            .write_all(stdin_input.as_bytes())
            .expect("write stdin");
    }
    let output = child.wait_with_output().expect("run exe");
    (
        output.status.code().unwrap_or(1),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

struct ChildGuard(Option<Child>);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn compile_and_run_with_server_setup_and_args_and_input_and_env<F>(
    source: &str,
    args: &[&str],
    stdin_input: &str,
    envs: &[(&str, &str)],
    setup: F,
) -> (i32, String, String)
where
    F: FnOnce(&Path) -> Option<Child>,
{
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("main.aic");
    fs::write(&src, source).expect("write source");

    let front = run_frontend(&src).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics: {:#?}",
        front.diagnostics
    );

    let lowered = front.lowered();
    let llvm = emit_llvm_with_resolution_and_options(
        &lowered,
        Some(&front.resolution),
        &src.to_string_lossy(),
        CodegenOptions::default(),
    )
    .expect("emit llvm");

    let exe = dir.path().join("app");
    compile_with_clang(&llvm.llvm_ir, &exe, dir.path()).expect("clang build");

    let _server_guard = ChildGuard(setup(dir.path()));
    let mut command = Command::new(exe);
    command
        .current_dir(dir.path())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in envs {
        command.env(key, value);
    }
    let mut child = command.spawn().expect("run exe");
    {
        let mut stdin = child.stdin.take().expect("child stdin");
        stdin
            .write_all(stdin_input.as_bytes())
            .expect("write stdin");
    }
    let output = child.wait_with_output().expect("run exe");
    (
        output.status.code().unwrap_or(1),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

fn compile_and_run_with_setup<F>(source: &str, setup: F) -> (i32, String, String)
where
    F: FnOnce(&Path),
{
    compile_and_run_with_setup_and_args_and_input(source, &[], "", setup)
}

fn compile_and_run_with_setup_and_args<F>(
    source: &str,
    args: &[&str],
    setup: F,
) -> (i32, String, String)
where
    F: FnOnce(&Path),
{
    compile_and_run_with_setup_and_args_and_input(source, args, "", setup)
}

fn compile_and_run(source: &str) -> (i32, String, String) {
    compile_and_run_with_setup(source, |_| {})
}

/// Builds and runs `main.aic` next to the module files in `modules`, each
/// given as a path relative to the project root (`app/alpha.aic`).
fn compile_and_run_with_modules(source: &str, modules: &[(&str, &str)]) -> (i32, String, String) {
    let dir = tempdir().expect("tempdir");
    for (path, text) in modules {
        let file = dir.path().join(path);
        fs::create_dir_all(file.parent().expect("module dir")).expect("mkdir module dir");
        fs::write(&file, text).expect("write module");
    }
    let src = dir.path().join("main.aic");
    fs::write(&src, source).expect("write source");

    let front = run_frontend(&src).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics: {:#?}",
        front.diagnostics
    );
    let lowered = front.lowered();
    let llvm = emit_llvm_with_resolution_and_options(
        &lowered,
        Some(&front.resolution),
        &src.to_string_lossy(),
        CodegenOptions::default(),
    )
    .unwrap_or_else(|diags| panic!("codegen diagnostics: {diags:#?}"));
    let exe = dir.path().join("app_exe");
    compile_with_clang(&llvm.llvm_ir, &exe, dir.path()).expect("clang build");
    let output = Command::new(exe)
        .current_dir(dir.path())
        .output()
        .expect("run exe");
    (
        output.status.code().unwrap_or(1),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

/// Builds and runs a program that makes handles out of numbers, to show what the
/// runtime answers to an id that is stale or was never given out. Only `std` can do
/// that, so the program becomes a module of the `std` folder of its project.
fn compile_and_run_in_std(source: &str) -> (i32, String, String) {
    let signature = source
        .lines()
        .find(|line| line.starts_with("fn main()"))
        .expect("signature of main");
    let probe = format!(
        "module std.probe;\n{}",
        source.replace("fn main()", "fn probe()")
    );
    let main = format!("import std.probe;\n\n{signature}\n    probe.probe()\n}}\n");
    compile_and_run_with_modules(&main, &[("std/probe.aic", &probe)])
}

fn assert_program_prints_42(source: &str) {
    let (code, stdout, stderr) = compile_and_run(source);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

fn assert_unsupported_map_key_diagnostic(source: &str) {
    // `aic check` rejects key types without `Hash` (E1361), so the program
    // never reaches code generation.
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("main.aic");
    fs::write(&src, source).expect("write source");
    let front = run_frontend(&src).expect("frontend");
    assert!(
        front
            .diagnostics
            .iter()
            .any(|d| { d.code == "E1361" && d.message.contains("which needs `Hash` and `Eq`") }),
        "diags={:#?}",
        front.diagnostics
    );
}

fn compile_and_run_with_args(source: &str, args: &[&str]) -> (i32, String, String) {
    compile_and_run_with_setup_and_args(source, args, |_| {})
}

fn compile_and_run_with_input(source: &str, stdin_input: &str) -> (i32, String, String) {
    compile_and_run_with_setup_and_args_and_input(source, &[], stdin_input, |_| {})
}

fn tls_backend_enabled_for_tests() -> bool {
    Command::new("pkg-config")
        .arg("--exists")
        .arg("openssl")
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn openssl_cli_available_for_tests() -> bool {
    Command::new("openssl")
        .arg("version")
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Self-signed certificate for `localhost` with `subjectAltName=DNS:localhost`.
/// The runtime matches host names against subjectAltName only, so the SAN is required.
fn generate_local_tls_cert(root: &Path) {
    generate_local_tls_cert_with(root, "/CN=localhost", Some("DNS:localhost"));
}

/// Writes `tls_cert.pem` and `tls_key.pem` into `root`. `san` is the value of the
/// `subjectAltName` extension, or `None` for a certificate without one.
fn generate_local_tls_cert_with(root: &Path, subject: &str, san: Option<&str>) {
    let cert_path = root.join("tls_cert.pem");
    let key_path = root.join("tls_key.pem");
    let mut args = vec![
        "req".to_string(),
        "-x509".to_string(),
        "-newkey".to_string(),
        "rsa:2048".to_string(),
        "-sha256".to_string(),
        "-nodes".to_string(),
        "-days".to_string(),
        "8".to_string(),
        "-subj".to_string(),
        subject.to_string(),
    ];
    if let Some(san) = san {
        args.push("-addext".to_string());
        args.push(format!("subjectAltName={san}"));
    }
    args.extend([
        "-keyout".to_string(),
        key_path.to_str().expect("key path").to_string(),
        "-out".to_string(),
        cert_path.to_str().expect("cert path").to_string(),
    ]);
    let req_status = Command::new("openssl")
        .current_dir(root)
        .args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("generate tls cert");
    assert!(req_status.success(), "openssl req failed");
}

fn spawn_local_tls_server(root: &Path, port: u16, www: bool) -> Child {
    let mut args = vec![
        "s_server".to_string(),
        "-accept".to_string(),
        port.to_string(),
        "-cert".to_string(),
        "tls_cert.pem".to_string(),
        "-key".to_string(),
        "tls_key.pem".to_string(),
    ];
    if www {
        args.push("-www".to_string());
    }
    args.push("-quiet".to_string());

    Command::new("openssl")
        .current_dir(root)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start tls server")
}

fn wait_for_local_tls_server(port: u16, server: &mut Child) {
    let addr = format!("127.0.0.1:{port}");
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if std::net::TcpStream::connect(&addr).is_ok() {
            return;
        }
        if let Some(status) = server.try_wait().expect("poll tls server") {
            panic!("openssl s_server exited early: {status}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("openssl s_server did not start listening on {addr}");
}

fn compile_to_llvm(path: &std::path::Path, source: &str) -> String {
    fs::write(path, source).expect("write source");
    let front = run_frontend(path).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics: {:#?}",
        front.diagnostics
    );
    let lowered = front.lowered();
    let llvm = emit_llvm_with_resolution_and_options(
        &lowered,
        Some(&front.resolution),
        &path.to_string_lossy(),
        CodegenOptions::default(),
    )
    .expect("emit llvm");
    llvm.llvm_ir
}

fn run_binary_best_of(exe: &Path, cwd: &Path, repeats: usize) -> (Duration, String, String) {
    let mut best = Duration::MAX;
    let mut best_stdout = String::new();
    let mut best_stderr = String::new();

    for _ in 0..repeats {
        let started = Instant::now();
        let output = Command::new(exe)
            .current_dir(cwd)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .expect("run benchmark exe");
        let elapsed = started.elapsed();
        assert!(
            output.status.success(),
            "benchmark exe failed: code={:?} stderr={} stdout={}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        if elapsed < best {
            best = elapsed;
            best_stdout = String::from_utf8_lossy(&output.stdout).to_string();
            best_stderr = String::from_utf8_lossy(&output.stderr).to_string();
        }
    }

    (best, best_stdout, best_stderr)
}

#[test]
fn exec_option_match() {
    let src = r#"
import std.io;

fn maybe_even(x: Int) -> Option[Int] {
    if x % 2 == 0 { Some(x) } else { None() }
}

fn main() -> Int effects { io } capabilities { io  } {
    let out = match maybe_even(42) {
        None => 0,
        Some(v) => v,
    };
    print_int(out);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

// A branch such as `None` or `Err(e)` gets its full type only from a sibling
// branch. Codegen lowers branches one at a time, so it takes the `if`/`match`
// type from the checker. These cases put the context-free branch first and
// last.
#[test]
fn exec_match_arm_constructor_without_type_context() {
    let src = r#"
import std.io;

fn res_last(r: Result[Int, String]) -> Result[String, String] {
    let x = match r { Ok(v) => Ok(f"ok {v}"), Err(e) => Err(e) };
    x
}

fn res_first(r: Result[Int, String]) -> Result[String, String] {
    let x = match r { Err(e) => Err(e), Ok(v) => Ok(f"ok {v}") };
    x
}

fn opt_first(n: Int) -> Option[String] {
    let v = match n { 0 => None, _ => Some(f"n={n}") };
    v
}

fn opt_last(n: Int) -> Option[String] {
    let v = match n { 0 => Some("zero"), _ => None };
    v
}

fn guarded(n: Int) -> Option[String] {
    let v = match n {
        x if x < 0 => None,
        x if x == 0 => Some("zero"),
        _ => None,
    };
    v
}

fn tuple_scrutinee(a: Int, b: Int) -> Result[Int, String] {
    let v = match (a, b) {
        (0, _) => Err("a is zero"),
        (_, 0) => Err("b is zero"),
        (x, y) => Ok(x + y),
    };
    v
}

fn bool_scrutinee(c: Bool) -> Option[String] {
    let v = match c { true => None, false => Some("false") };
    v
}

fn string_scrutinee(s: String) -> Option[Int] {
    let v = match s { "a" => Some(1), "b" => None, _ => Some(0) };
    v
}

fn show_res(r: Result[String, String]) -> () effects { io } capabilities { io } {
    match r { Ok(s) => print_str(f"{s}\n"), Err(e) => print_str(f"err {e}\n") }
}

fn show_opt(o: Option[String]) -> () effects { io } capabilities { io } {
    match o { Some(s) => print_str(f"{s}\n"), None => print_str("none\n") }
}

fn show_int(o: Option[Int]) -> () effects { io } capabilities { io } {
    match o { Some(v) => print_int(v), None => print_str("none\n") }
}

fn main() -> Int effects { io } capabilities { io } {
    show_res(res_last(Ok(1)));
    show_res(res_last(Err("x")));
    show_res(res_first(Ok(2)));
    show_res(res_first(Err("y")));
    show_opt(opt_first(0));
    show_opt(opt_first(3));
    show_opt(opt_last(0));
    show_opt(opt_last(3));
    show_opt(guarded(-1));
    show_opt(guarded(0));
    show_opt(guarded(1));
    match tuple_scrutinee(0, 1) { Ok(v) => print_int(v), Err(e) => print_str(f"{e}\n") };
    match tuple_scrutinee(1, 0) { Ok(v) => print_int(v), Err(e) => print_str(f"{e}\n") };
    match tuple_scrutinee(2, 3) { Ok(v) => print_int(v), Err(e) => print_str(f"{e}\n") };
    show_opt(bool_scrutinee(true));
    show_opt(bool_scrutinee(false));
    show_int(string_scrutinee("a"));
    show_int(string_scrutinee("b"));
    show_int(string_scrutinee("c"));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "ok 1\nerr x\nok 2\nerr y\nnone\nn=3\nzero\nnone\nnone\nzero\nnone\n\
         a is zero\nb is zero\n5\nnone\nfalse\n1\nnone\n0\n"
    );
}

#[test]
fn exec_if_branch_constructor_without_type_context() {
    let src = r#"
import std.io;

fn opt_first(c: Bool) -> Option[Int] {
    let y = if c { None } else { Some(2) };
    y
}

fn opt_last(c: Bool) -> Option[Int] {
    let y = if c { Some(1) } else { None };
    y
}

fn res_first(c: Bool) -> Result[Int, String] {
    let y = if c { Err("first") } else { Ok(10) };
    y
}

fn res_last(c: Bool) -> Result[Int, String] {
    let y = if c { Ok(20) } else { Err("last") };
    y
}

fn parse_flag(x: String) -> Result[String, Int] {
    if x == "" { Err(1) } else { Ok(x) }
}

fn flag_value(has_inline: Bool, x: String) -> Result[String, Int] {
    let first = if has_inline { Ok("true") } else { parse_flag(x) };
    let last = if has_inline { parse_flag(x) } else { Ok("false") };
    match first {
        Ok(_) => last,
        Err(e) => Err(e),
    }
}

fn chain(n: Int) -> Result[Int, String] {
    let v = if n < 0 {
        let msg = "negative";
        Err(msg)
    } else if n == 0 {
        Err("zero")
    } else {
        let doubled = n * 2;
        Ok(doubled)
    };
    v
}

fn show_int(o: Option[Int]) -> () effects { io } capabilities { io } {
    match o { Some(v) => print_int(v), None => print_str("none\n") }
}

fn show_res(r: Result[Int, String]) -> () effects { io } capabilities { io } {
    match r { Ok(v) => print_int(v), Err(e) => print_str(f"err {e}\n") }
}

fn show_flag(r: Result[String, Int]) -> () effects { io } capabilities { io } {
    match r { Ok(s) => print_str(f"{s}\n"), Err(code) => print_str(f"code {code}\n") }
}

fn main() -> Int effects { io } capabilities { io } {
    show_int(opt_first(true));
    show_int(opt_first(false));
    show_int(opt_last(true));
    show_int(opt_last(false));
    show_res(res_first(true));
    show_res(res_first(false));
    show_res(res_last(true));
    show_res(res_last(false));
    show_flag(flag_value(true, "v"));
    show_flag(flag_value(false, "v"));
    show_flag(flag_value(false, ""));
    show_res(chain(-1));
    show_res(chain(0));
    show_res(chain(4));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "none\n2\n1\nnone\nerr first\n10\n20\nerr last\nv\nfalse\ncode 1\n\
         err negative\nerr zero\n8\n"
    );
}

#[test]
fn exec_branch_constructor_without_type_context_nested_and_generic() {
    let src = r#"
import std.io;

fn nested_match(n: Int) -> Option[Result[Int, String]] {
    let v = match n {
        0 => None,
        1 => Some(Err("one")),
        _ => Some(Ok(n)),
    };
    v
}

fn nested_if(n: Int) -> Option[Option[Int]] {
    let v = if n == 0 { Some(None) } else if n == 1 { None } else { Some(Some(n)) };
    v
}

fn pick[T](c: Bool, x: T) -> Option[T] {
    let y = if c { None } else { Some(x) };
    y
}

fn wrap[T](r: Result[T, String]) -> Result[Option[T], String] {
    let y = match r { Err(e) => Err(e), Ok(v) => Ok(Some(v)) };
    y
}

fn scrutinee_position(c: Bool) -> Int {
    match if c { None } else { Some(3) } {
        Some(v) => v,
        None => -1,
    }
}

fn show_nested(o: Option[Result[Int, String]]) -> () effects { io } capabilities { io } {
    match o {
        None => print_str("none\n"),
        Some(Err(e)) => print_str(f"err {e}\n"),
        Some(Ok(v)) => print_int(v),
    }
}

fn show_opt_opt(o: Option[Option[Int]]) -> () effects { io } capabilities { io } {
    match o {
        None => print_str("none\n"),
        Some(None) => print_str("some none\n"),
        Some(Some(v)) => print_int(v),
    }
}

fn main() -> Int effects { io } capabilities { io } {
    show_nested(nested_match(0));
    show_nested(nested_match(1));
    show_nested(nested_match(5));
    show_opt_opt(nested_if(0));
    show_opt_opt(nested_if(1));
    show_opt_opt(nested_if(9));
    match pick(true, 4) { Some(v) => print_int(v), None => print_str("pick none\n") };
    match pick(false, 4) { Some(v) => print_int(v), None => print_str("pick none\n") };
    match pick(false, "s") { Some(s) => print_str(f"{s}\n"), None => print_str("pick none\n") };
    match wrap(Ok(7)) { Ok(Some(v)) => print_int(v), Ok(None) => print_str("empty\n"), Err(e) => print_str(f"{e}\n") };
    match wrap(Err("bad")) { Ok(Some(v)) => print_int(v), Ok(None) => print_str("empty\n"), Err(e) => print_str(f"{e}\n") };
    match wrap(Ok("t")) { Ok(Some(s)) => print_str(f"{s}\n"), Ok(None) => print_str("empty\n"), Err(e) => print_str(f"{e}\n") };
    print_int(scrutinee_position(true));
    print_int(scrutinee_position(false));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "none\nerr one\n5\nsome none\nnone\n9\npick none\n4\ns\n7\nbad\nt\n-1\n3\n"
    );
}

// A block-bodied arm or branch passes the expected type on to its tail, so a
// constructor such as `Ok(y)`, `None` or `Right(s)` at the end of
// `{ ...; Ctor(..) }` lowers to the full `match`/`if` type. The context-free
// arm comes first and last; the type comes from the checker's hint, an
// annotated `let` or the function's return type.
#[test]
fn exec_match_arm_block_constructor_without_type_context() {
    let src = r#"
import std.io;

enum Either[L, R] {
    Left(L),
    Right(R),
}

fn res_last(o: Option[Int]) -> Result[Int, String] {
    let x = match o {
        Some(v) => { let y = v + 1; Ok(y) },
        None => { let m = "none"; Err(m) },
    };
    x
}

fn res_first(o: Option[Int]) -> Result[Int, String] {
    let x = match o {
        None => { let m = "none"; Err(m) },
        Some(v) => { let y = v + 1; Ok(y) },
    };
    x
}

fn opt_annotated(n: Int) -> Option[Int] {
    let x: Option[Int] = match n {
        0 => { let z = n; None },
        _ => { let y = n * 3; Some(y) },
    };
    x
}

fn opt_return_type(n: Int) -> Option[String] {
    match n {
        0 => { let s = "zero"; Some(s) },
        _ => { let k = n; None },
    }
}

fn either_user_enum(n: Int) -> Either[Int, String] {
    let e: Either[Int, String] = match n {
        0 => { let s = "left zero"; Right(s) },
        _ => { let d = n * 2; Left(d) },
    };
    e
}

fn generic_arm[T](o: Option[T]) -> Option[T] {
    let x = match o {
        Some(v) => { let w = v; Some(w) },
        None => { None },
    };
    x
}

fn nested_blocks(o: Option[Int]) -> Result[Int, String] {
    match o {
        Some(v) => {
            let a = v;
            {
                let b = a + 10;
                Ok(b)
            }
        },
        None => { { Err("deep") } },
    }
}

fn nested_payload(o: Option[Int]) -> Option[Result[Int, String]] {
    let x = match o {
        Some(v) if v > 5 => { let big = v; Some(Ok(big)) },
        Some(_) => { let s = "small"; Some(Err(s)) },
        None => { None },
    };
    x
}

fn bool_scrutinee(c: Bool) -> Option[String] {
    let x = match c {
        true => { let s = "yes"; Some(s) },
        false => { None },
    };
    x
}

fn tuple_scrutinee(a: Int, b: Int) -> Result[Int, Int] {
    let x = match (a, b) {
        (0, _) => { let e = b; Err(e) },
        _ => { let s = a + b; Ok(s) },
    };
    x
}

fn string_scrutinee(s: String) -> Option[Int] {
    let x = match s {
        "a" => { let one = 1; Some(one) },
        _ => { None },
    };
    x
}

fn unsafe_arm(o: Option[Int]) -> Option[Int] {
    let x = match o {
        Some(v) => unsafe { let w = v; Some(w) },
        None => unsafe { None },
    };
    x
}

fn if_block_with_match(c: Bool, o: Option[Int]) -> Option[Int] {
    let x = if c {
        let k = 1;
        match o {
            Some(v) => { let w = v + k; Some(w) },
            None => { None },
        }
    } else if o.is_none() {
        let k = 2;
        None
    } else {
        Some(-5)
    };
    x
}

fn plain_block(c: Bool) -> Option[Int] {
    let x: Option[Int] = {
        let k = 4;
        if c { Some(k) } else { None }
    };
    let y: Option[Int] = { let unused = 0; None };
    match y { Some(_) => None, None => x }
}

fn show_res(r: Result[Int, String]) -> () effects { io } capabilities { io } {
    match r { Ok(v) => print_int(v), Err(e) => print_str(f"err {e}\n") }
}

fn show_opt(o: Option[Int]) -> () effects { io } capabilities { io } {
    match o { Some(v) => print_int(v), None => print_str("none\n") }
}

fn show_str(o: Option[String]) -> () effects { io } capabilities { io } {
    match o { Some(s) => print_str(f"{s}\n"), None => print_str("none\n") }
}

fn main() -> Int effects { io } capabilities { io } {
    show_res(res_last(Some(1)));
    show_res(res_last(None));
    show_res(res_first(Some(5)));
    show_res(res_first(None));
    show_opt(opt_annotated(0));
    show_opt(opt_annotated(4));
    show_str(opt_return_type(0));
    show_str(opt_return_type(1));
    match either_user_enum(0) { Left(v) => print_int(v), Right(s) => print_str(f"{s}\n") };
    match either_user_enum(21) { Left(v) => print_int(v), Right(s) => print_str(f"{s}\n") };
    show_opt(generic_arm(Some(7)));
    show_str(generic_arm(Some("g")));
    show_opt(generic_arm(None));
    show_res(nested_blocks(Some(1)));
    show_res(nested_blocks(None));
    match nested_payload(Some(9)) { Some(r) => show_res(r), None => print_str("none\n") };
    match nested_payload(Some(1)) { Some(r) => show_res(r), None => print_str("none\n") };
    match nested_payload(None) { Some(r) => show_res(r), None => print_str("none\n") };
    show_str(bool_scrutinee(true));
    show_str(bool_scrutinee(false));
    match tuple_scrutinee(0, 3) { Ok(v) => print_int(v), Err(e) => print_int(100 + e) };
    match tuple_scrutinee(2, 3) { Ok(v) => print_int(v), Err(e) => print_int(100 + e) };
    show_opt(string_scrutinee("a"));
    show_opt(string_scrutinee("b"));
    show_opt(unsafe_arm(Some(6)));
    show_opt(unsafe_arm(None));
    show_opt(if_block_with_match(true, Some(2)));
    show_opt(if_block_with_match(true, None));
    show_opt(if_block_with_match(false, None));
    show_opt(if_block_with_match(false, Some(1)));
    show_opt(plain_block(true));
    show_opt(plain_block(false));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "2\nerr none\n6\nerr none\nnone\n12\nzero\nnone\nleft zero\n42\n7\ng\nnone\n\
         11\nerr deep\n9\nerr small\nnone\nyes\nnone\n103\n5\n1\nnone\n6\nnone\n\
         3\nnone\nnone\n-5\n4\nnone\n"
    );
}

// A resource built inside a block-bodied arm and moved into the arm's
// constructor (`Ok(Holder { m: m })`) reaches the caller intact: the block's
// tail marks it moved, so it is not closed when the block ends.
#[test]
fn exec_match_arm_block_moves_resource_into_constructor() {
    let src = r#"
import std.io;
import std.map;

struct Holder { m: Map[String, Int] }

fn make(o: Option[Int]) -> Result[Holder, String] {
    match o {
        Some(v) => {
            let m: Map[String, Int] = map.new_map();
            let m = map.insert(m, "a", v);
            Ok(Holder { m: m })
        },
        None => { Err("none") },
    }
}

fn make_let(o: Option[Int]) -> Int {
    let r = match o {
        Some(v) => {
            let m: Map[String, Int] = map.new_map();
            let m = map.insert(m, "a", v);
            let m = map.insert(m, "b", v);
            Ok(Holder { m: m })
        },
        None => { Err("none") },
    };
    match r { Ok(h) => map.size(h.m), Err(_) => -1 }
}

fn main() -> Int effects { io } capabilities { io } {
    match make(Some(3)) { Ok(h) => print_int(map.size(h.m)), Err(e) => print_str(f"{e}\n") };
    match make(None) { Ok(h) => print_int(map.size(h.m)), Err(e) => print_str(f"{e}\n") };
    print_int(make_let(Some(1)));
    print_int(make_let(None));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "1\nnone\n2\n-1\n");
}

#[test]
fn exec_panic_emits_backtrace_when_enabled() {
    let src = r#"
import std.io;

fn crash() -> Int effects { panic } {
    panic("trace-check");
    0
}

fn main() -> Int effects { panic } {
    crash()
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_setup_and_args_and_input_and_env(
        src,
        &[],
        "",
        &[("AIC_BACKTRACE", "1")],
        |_| {},
    );
    assert_ne!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "");
    assert!(stderr.contains("AICore panic"), "stderr={stderr}");
    assert!(stderr.contains("trace-check"), "stderr={stderr}");
    assert!(stderr.contains("stack backtrace:"), "stderr={stderr}");
}

#[test]
fn a_stack_trace_has_each_call() {
    const DEPTH: usize = 20;
    let src = format!(
        r#"
import std.io;
import std.vec;

fn down(xs: Vec[Int], depth: Int) -> Int {{
    if depth == 0 {{ xs[7] }} else {{ down(xs, depth - 1) + 1 }}
}}

fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    println_int(down([1, 2, 3], {DEPTH}));
    0
}}
"#
    );
    let env = [("AIC_BACKTRACE", "1")];
    let (code, _, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(&src, &[], "", &env, |_| {});
    assert_ne!(code, 0, "stderr={stderr}");
    let (_, trace) = stderr.split_once("stack backtrace:\n").expect(&stderr);
    // One call for each depth and one for 0. `main` and the runtime have some more lines.
    assert!(trace.lines().count() > DEPTH + 1, "{trace}");
    // Linux shows the names only for a program that exports them.
    if cfg!(target_os = "macos") {
        assert_eq!(trace.matches(" aic_down ").count(), DEPTH + 1, "{trace}");
        assert!(trace.contains(" aic_main "), "{trace}");
    }
}

#[test]
fn exec_async_ping_flow() {
    let src = r#"
import std.io;

async fn ping(x: Int) -> Int {
    x + 1
}

async fn main() -> Int effects { io } capabilities { io  } {
    let value = await ping(41);
    print_int(value);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_async_nested_future_suspends_through_inner_fs_awaits() {
    let src = r#"
import std.fs;
import std.io;
import std.path;

fn ok_bool(v: Result[Bool, FsError]) -> Int {
    match v {
        Ok(value) => if value { 1 } else { 0 },
        Err(_) => 0,
    }
}

async fn write_then_read(path_str: String) -> Int effects { fs, concurrency } capabilities { fs, concurrency } {
    let wrote = match await async_write_text_submit(path_str, "alpha") {
        Ok(value) => if value { 1 } else { 0 },
        Err(_) => 0,
    };
    let read_ok = match await async_read_text_submit(path_str) {
        Ok(text) => if text == "alpha" { 1 } else { 0 },
        Err(_) => 0,
    };
    wrote + read_ok
}

async fn main() -> Int effects { io, fs, concurrency, env } capabilities { io, fs, concurrency, env  } {
    let scratch = match fs.temp_dir("aic_async_nested_") {
        Ok(path_str) => path_str,
        Err(_) => "",
    };
    let file_path = path.join(scratch, "nested.txt");
    let fut = write_then_read(file_path);
    let score = await fut;
    let deleted_file = ok_bool(delete(file_path));
    let deleted_dir = ok_bool(delete(scratch));

    if score == 2 && deleted_file == 1 && deleted_dir == 1 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_async_await_submit_bridge_drives_reactor_without_task_spawn() {
    let src = r#"
import std.io;
import std.net;
import std.string;

fn err_code(err: NetError) -> Int {
    match err {
        Timeout => 4,
        ConnectionClosed => 8,
        Cancelled => 9,
        InvalidInput => 6,
        _ => 7,
    }
}

async fn main() -> Int effects { io, net, concurrency } capabilities { io, net, concurrency  } {
    let listener = match tcp_listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let accepted = await async_accept_submit(listener, 2000);
    let timeout_code = match accepted {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let shutdown_ok = match async_shutdown() {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed = match tcp_close(listener) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    if timeout_code == 4 && shutdown_ok == 1 && closed == 1 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;

    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_net_async_accept_1000_connections_single_thread() {
    let src = r#"
import std.io;
import std.net;
import std.vec;

fn main() -> Int effects { io, net, concurrency, env } capabilities { io, net, concurrency, env } {
    let listener = match tcp_listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let mut pending: Vec[AsyncAcceptOp] = vec.new_vec();
    let mut submitted = 0;
    let mut resolved = 0;
    while submitted < 1000 {
        match async_accept_submit(listener, 50) {
            Ok(op) => {
                pending = vec.push(pending, op);
                submitted = submitted + 1;
            },
            // The queue is full: wait for the oldest operation.
            Err(_) => {
                if pending.len == 0 { return 1; };
                let _ = async_wait_accept(pending[0], 1000);
                pending = vec.remove_at(pending, 0);
                resolved = resolved + 1;
            },
        };
    };

    while pending.len > 0 {
        let _ = async_wait_accept(pending[0], 1000);
        pending = vec.remove_at(pending, 0);
        resolved = resolved + 1;
    };

    let shutdown_ok = match async_shutdown() {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let listener_closed = match tcp_close(listener) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    if submitted == 1000 && resolved == 1000 && shutdown_ok == 1 && listener_closed == 1 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;

    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_first_class_fn_value_from_named_function() {
    let src = r#"
import std.io;

fn add2(x: Int) -> Int {
    x + 2
}

fn apply(f: Fn(Int) -> Int, value: Int) -> Int {
    f(value)
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    print_int(apply(add2, 40));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_first_class_fn_value_from_impl_method() {
    let src = r#"
import std.io;

struct C { n: Int }
struct D { label: String, n: Int }

trait Score[T] { fn score(self) -> Int; }

impl C {
    fn get(self) -> Int { self.n }
    fn scaled(&self, k: Int) -> Int { self.n * k }
    fn with(self, n: Int) -> C { C { n: self.n + n } }
    fn bump(&mut self) -> Int { self.n = self.n + 1; self.n }
}

impl D {
    fn get(self) -> Int { self.n + 100 }
    fn name(self) -> String { self.label }
}

impl Score[C] { fn score(self) -> Int { self.n * 10 } }

struct Holder { f: Fn(C) -> Int }

fn apply(f: Fn(C) -> Int, c: C) -> Int { f(c) }

fn apply2(f: Fn(C, Int) -> Int, c: C, k: Int) -> Int { f(c, k) }

fn main() -> Int effects { io } capabilities { io } {
    print_int(apply(C::get, C { n: 5 }));
    print_int(apply2(C::scaled, C { n: 6 }, 7));
    let g = D::get;
    print_int(g(D { label: "d", n: 1 }));
    let s: Fn(D) -> String = D::name;
    print_str(s(D { label: "hello", n: 0 }));
    print_str("\n");
    print_int(apply(C::score, C { n: 3 }));
    let w = C::with;
    print_int(w(C { n: 4 }, 5).n);
    let h = Holder { f: C::get };
    let hf = h.f;
    print_int(hf(C { n: 11 }));
    // `&mut self` methods are not values (E1303) but stay callable directly.
    let mut c = C { n: 1 };
    c.bump();
    print_int(c.n);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "5\n42\n101\nhello\n30\n9\n11\n2\n");
}

#[test]
fn exec_closure_literal_invocation() {
    let src = r#"
import std.io;

fn apply(f: Fn(Int) -> Int, value: Int) -> Int {
    f(value)
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let inc = |x: Int| -> Int { x + 1 };
    print_int(apply(inc, 41));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_closure_capture_from_outer_scope() {
    let src = r#"
import std.io;

fn main() -> Int effects { io, env } capabilities { io, env } {
    let base = 41;
    let add = |x: Int| -> Int { x + base };
    print_int(add(1));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_closure_parameter_inferred_from_context_runs() {
    let src = r#"
import std.io;

struct Mapper[T] { apply: T }

fn apply_mapper(mapper: Mapper[Fn(Int) -> Int], value: Int) -> Int {
    let apply = mapper.apply;
    apply(value)
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let mapper: Mapper[Fn(Int) -> Int] = Mapper {
        apply: |x| -> Int { x + 1 }
    };
    print_int(apply_mapper(mapper, 41));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_function_types_with_reference_parameters_run() {
    let src = r#"
import std.io;

struct P { x: Int }
struct Step { run: Fn(RefMut[P]) -> () }

fn change(f: Fn(RefMut[P]) -> (), p: RefMut[P]) -> () { f(p) }
fn read(f: Fn(Ref[P], Int) -> Int, p: Ref[P]) -> Int { f(p, 1) }
fn change_any[T](f: Fn(RefMut[T]) -> (), p: RefMut[T]) -> () { f(p) }
fn five(p: RefMut[P]) -> () { p.x = 5; }

fn main() -> Int effects { io } capabilities { io } {
    let mut p = P { x: 1 };
    change(|q| { q.x += 1; }, &mut p);
    print_int(p.x);
    change(five, &mut p);
    print_int(p.x);
    change_any(|q: RefMut[P]| -> () { q.x *= 3; }, &mut p);
    print_int(p.x);
    let step = Step { run: |q: RefMut[P]| -> () { q.x -= 1; } };
    let run = step.run;
    run(&mut p);
    print_int(read(|q, more| q.x + more, &p));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "2\n5\n15\n15\n");
}

#[test]
fn exec_while_and_continue_flow() {
    let src = r#"
import std.io;

fn main() -> Int effects { io, env } capabilities { io, env } {
    let mut i = 5;
    let mut total = 0;
    while i > 0 {
        if i == 3 {
            i = i - 1;
            continue;
        } else {
            ()
        };
        total = total + i;
        i = i - 1;
    };
    print_int(total);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "12\n");
}

#[test]
fn exec_loop_break_value() {
    let src = r#"
import std.io;

fn main() -> Int effects { io, env } capabilities { io, env } {
    let value = loop {
        break 42
    };
    print_int(value);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_for_range_literal_with_continue_and_break() {
    let src = r#"
import std.io;

fn main() -> Int effects { io, env } capabilities { io, env } {
    let mut total = 0;
    for i in 0..8 {
        if i == 2 {
            continue;
        } else {
            ()
        };
        if i == 6 {
            break;
        } else {
            ()
        };
        total = total + i;
    };
    print_int(total);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "13\n");
}

#[test]
fn exec_for_range_function_and_vec_iteration() {
    let src = r#"
import std.io;
import std.vec;

fn main() -> Int effects { io, env } capabilities { io, env } {
    let mut from_range = 0;
    for i in range(1, 5) {
        from_range = from_range + i;
    };

    let mut v: Vec[Int] = vec.new_vec();
    v = vec.push(v, 4);
    v = vec.push(v, 7);

    let mut from_vec = 0;
    for item in v {
        from_vec = from_vec + item;
    };

    print_int(from_range + from_vec);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "21\n");
}

#[test]
fn exec_for_in_map_and_set_use_iterator_trait() {
    let src = r#"
import std.io;
import std.map;
import std.set;

fn main() -> Int effects { io, env } capabilities { io, env } {
    let mut total = 0;

    let mut m: Map[String, Int] = map.new_map();
    m = map.insert(m, "a", 20);
    m = map.insert(m, "b", 22);
    for entry in m {
        total = total + entry.value;
    };

    let mut s: Set[Int] = set.new_set();
    s = set.add(s, 3);
    s = set.add(s, 3);
    s = set.add(s, 4);
    for value in s {
        total = total + value;
    };

    print_int(total);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "49\n");
}

#[test]
fn exec_iterator_adapters_map_filter_take_skip_enumerate_zip_chain() {
    let src = r#"
import std.io;
import std.vec;
import std.iterator;

fn gt_two(x: Int) -> Bool { x > 2 }
fn double(x: Int) -> Int { x * 2 }

fn vec1234() -> Vec[Int] {
    let mut v: Vec[Int] = vec.new_vec();
    v = vec.push(v, 1);
    v = vec.push(v, 2);
    v = vec.push(v, 3);
    v = vec.push(v, 4);
    v
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let piped = vec1234().iter().map(double).filter(gt_two).skip(1).take(2).collect();
    let enumed = vec1234().iter().enumerate().take(2).collect();
    let zipped = vec1234().iter().zip(vec1234().iter().skip(2)).collect();
    let chained = vec1234().iter().take(2).chain(vec1234().iter().skip(3)).collect();

    let mut piped_total = 0;
    for value in piped {
        piped_total = piped_total + value;
    };

    let mut enum_total = 0;
    for entry in enumed {
        enum_total = enum_total + entry.index + entry.value;
    };

    let mut zip_total = 0;
    for pair in zipped {
        zip_total = zip_total + pair.left + pair.right;
    };

    let mut chain_total = 0;
    for value in chained {
        chain_total = chain_total + value;
    };

    print_int(piped_total + enum_total + zip_total + chain_total);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "35\n");
}

#[test]
fn exec_custom_iterator_trait_impl_works_with_for_in() {
    let src = r#"
import std.io;
import std.iterator;

struct Counter {
    current: Int,
    limit: Int,
}

impl Iterator[Counter] {
    type Item = Int;

    fn next(self: Counter) -> IterStep[Int, Counter] {
        if self.current < self.limit {
            IterStep {
                item: Some(self.current),
                iter: Counter {
                    current: self.current + 1,
                    limit: self.limit,
                },
            }
        } else {
            IterStep {
                item: None(),
                iter: self,
            }
        }
    }
}

fn make_counter(limit: Int) -> Counter {
    Counter {
        current: 0,
        limit: limit,
    }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let mut total = 0;
    for value in make_counter(5) {
        total = total + value;
    };
    print_int(total);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "10\n");
}

#[test]
fn exec_for_map_entries_iterates_deterministically() {
    let src = r#"
import std.io;
import std.map;
import std.vec;

fn main() -> Int effects { io } capabilities { io  } {
    let mut m: Map[String, Int] = map.new_map();
    m = map.insert(m, "b", 2);
    m = map.insert(m, "a", 40);

    let mut total = 0;
    for entry in map.entries(m) {
        total = total + entry.value;
    };

    print_int(total);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_trait_bounded_generic_dispatch() {
    let src = r#"
import std.io;

trait Order[T];
impl Order[Int];

fn pick[T: Order](a: T, b: T) -> T {
    a
}

fn main() -> Int effects { io } capabilities { io  } {
    print_int(pick(42, 7));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_trait_method_static_dispatch_returns_deterministic_value() {
    let src = r#"
import std.io;

trait Score[T] {
    fn score(self: T) -> Int;
}

struct Meter { value: Int }

impl Score[Meter] {
    fn score(self: Meter) -> Int {
        self.value + 1
    }
}

fn eval[T: Score](x: T) -> Int {
    x.score()
}

fn main() -> Int effects { io } capabilities { io  } {
    print_int(eval(Meter { value: 41 }));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_bound_trait_methods_run_whatever_the_parameter_is_called() {
    // #514: `fn s[X: Show](y: X)` failed `aic check` with `E1214` because
    // `Show`'s own parameter `T` was not replaced by `X`.
    let src = r#"
import std.io;

trait Show[T] {
    fn show(self: T) -> Int;
}

trait Combine[T] {
    fn combine(self: T, other: T) -> T;
}

struct Meter { value: Int }

impl Show[Int] {
    fn show(self: Int) -> Int { self }
}

impl Show[Meter] {
    fn show(self: Meter) -> Int { self.value }
}

impl Combine[Meter] {
    fn combine(self: Meter, other: Meter) -> Meter {
        Meter { value: self.value + other.value }
    }
}

fn s[X: Show](y: X) -> Int {
    y.show()
}

fn two[A: Show, B: Show](a: A, b: B) -> Int {
    a.show() * 100 + b.show()
}

fn sum_twice[Item](x: Item) -> Int where Item: Combine + Show {
    let doubled = x.combine(x);
    doubled.show()
}

fn main() -> Int effects { io } capabilities { io  } {
    print_int(s(7));
    print_int(two(Meter { value: 4 }, 2));
    print_int(two(3, Meter { value: 5 }));
    print_int(sum_twice(Meter { value: 21 }));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "7\n402\n305\n42\n");
}

#[test]
fn exec_bounded_struct_and_enum_parameters_run() {
    // #515: bounds on struct and enum parameters are checked. Bounded types
    // built from literals, tuple-struct and enum constructors and bounded
    // type parameters must also build and run, including a bounded
    // parameter passed on to a bounded function (`E1258` before).
    let src = r#"
import std.io;

trait Show[T] {
    fn show(self: T) -> Int;
}

struct Meter { value: Int }

impl Show[Int] {
    fn show(self: Int) -> Int { self }
}

impl Show[Meter] {
    fn show(self: Meter) -> Int { self.value * 10 }
}

struct Holder[T: Show] { v: T }

struct Pair[T: Show](T, T);

enum Choice[T: Show] { One(T), Nothing }

impl Holder {
    fn twice[T: Show](self: Holder[T]) -> Int { self.v.show() * 2 }
}

fn inner[T: Show](y: T) -> Int {
    y.show()
}

fn outer[T: Show](y: T) -> Int {
    inner(y) + 1
}

fn wrap[U](x: U) -> Holder[U] where U: Show {
    Holder { v: x }
}

fn pick[T: Show](c: Choice[T]) -> Int {
    match c {
        One(x) => inner(x),
        Nothing => -1,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let h = Holder { v: Meter { value: 4 } };
    let p = Pair(5, 6);
    let none: Choice[Meter] = Nothing;
    print_int(h.twice());
    print_int(inner(p.0) + inner(p.1));
    print_int(pick(One(Meter { value: 7 })));
    print_int(pick(none));
    print_int(outer(wrap(41).v));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "80\n11\n70\n-1\n42\n");
}

#[test]
fn exec_async_trait_method_static_dispatch_returns_deterministic_value() {
    let src = r#"
import std.io;

trait Fetch[T] {
    async fn get(self: T) -> Int;
}

struct Worker { base: Int }

impl Fetch[Worker] {
    async fn get(self: Worker) -> Int {
        self.base + 1
    }
}

async fn eval[T: Fetch](x: T) -> Int {
    await x.get()
}

async fn main() -> Int effects { io } capabilities { io  } {
    print_int(await eval(Worker { base: 41 }));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_dyn_trait_direct_dispatch_vtable_call() {
    let src = r#"
import std.io;

trait Handler {
    fn value(self: Self) -> Int;
}

struct PlusOne { base: Int }

impl Handler[PlusOne] {
    fn value(self: PlusOne) -> Int {
        self.base + 1
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let h: dyn Handler = PlusOne { base: 41 };
    print_int(h.value());
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_async_dyn_trait_dispatch_vtable_call() {
    let src = r#"
import std.io;

trait Fetch {
    async fn get(self: Self) -> Int;
}

struct Worker { base: Int }

impl Fetch[Worker] {
    async fn get(self: Worker) -> Int {
        self.base + 1
    }
}

async fn score(x: dyn Fetch) -> Int {
    await x.get()
}

async fn main() -> Int effects { io } capabilities { io  } {
    print_int(await score(Worker { base: 41 }));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_paths_of_an_expression_become_dyn_values() {
    let src = r#"
import std.io;
import std.string;

trait Show { fn show(self: Self) -> String; }
struct Name { text: String }
struct Mark { n: Int }
impl Show[Name] { fn show(self: Name) -> String { f"name {self.text}" } }
impl Show[Mark] { fn show(self: Mark) -> String { f"mark {self.n}" } }
impl Show[Int] { fn show(self: Int) -> String { f"int {self}" } }
struct Page { title: dyn Show }

fn made(i: Int) -> dyn Show {
    match i { 0 => Name { text: f"made{i}" }, _ => Mark { n: i } }
}
fn shown(s: dyn Show) -> String { s.show() }

fn main() -> Int effects { io } capabilities { io } {
    let known: dyn Show = Name { text: "known" };
    let small = 3i8;
    for i in 0..2 {
        let a: dyn Show = if i == 0 { Name { text: f"a{i}" } } else { Mark { n: i } };
        let b: dyn Show = loop { if i == 0 { break Mark { n: 7 }; }; break Name { text: "b" }; };
        let c = if i == 0 { Mark { n: 8 } } else { known };
        let d: dyn Show = if i == 0 { small } else { i };
        let page = Page { title: if i == 0 { made(i) } else { Name { text: "page" } } };
        println_str(f"{a.show()}, {b.show()}, {c.show()}, {d.show()}, {page.title.show()}");
        println_str(shown(if i == 0 { made(1) } else { Name { text: "argument" } }));
    };
    println_str(known.show());
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "name a0, mark 7, mark 8, int 3, name made0\nmark 1\n\
         mark 1, name b, name known, int 1, name page\nname argument\nname known\n"
    );
}

#[test]
fn exec_dyn_trait_vec_and_option_dispatch() {
    let src = r#"
import std.io;
import std.vec;

trait Handler {
    fn value(self: Self) -> Int;
}

struct PlusOne { base: Int }
struct PlusTwo { base: Int }

impl Handler[PlusOne] {
    fn value(self: PlusOne) -> Int {
        self.base + 1
    }
}

impl Handler[PlusTwo] {
    fn value(self: PlusTwo) -> Int {
        self.base + 2
    }
}

fn score_opt(v: Option[dyn Handler]) -> Int {
    match v {
        Some(h) => h.value(),
        None => 0,
    }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let mut hs: Vec[dyn Handler] = vec.new_vec();
    hs = vec.push(hs, PlusOne { base: 40 });
    hs = vec.push(hs, PlusTwo { base: 40 });

    let a = match vec.get(hs, 0) {
        Some(h) => h.value(),
        None => 0,
    };
    let b = score_opt(Some(PlusTwo { base: 8 }));
    print_int(a + b);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "51\n");
}

#[test]
fn exec_borrow_checker_reinitialize_after_move() {
    let src = r#"
import std.io;

struct BoxedInt { value: Int }

fn main() -> Int effects { io } capabilities { io  } {
    let mut b = BoxedInt { value: 1 };
    let moved = b;
    let first = moved.value;
    b = BoxedInt { value: first + 1 };
    print_int(b.value);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "2\n");
}

#[test]
fn exec_tuple_types_destructure_match_and_field_access() {
    let src = r#"
import std.io;

fn swap(a: Int, b: Int) -> (Int, Int) {
    (b, a)
}

fn tuple_first[T, U](pair: (T, U)) -> T {
    pair.0
}

fn main() -> Int effects { io } capabilities { io  } {
    let pair = swap(2, 40);
    let (left, right) = pair;
    let matched = match pair {
        (40, value) => value,
        _ => 0,
    };
    print_int(tuple_first((left + matched, right)));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

/// The arithmetic on `Int128` makes clang use another instruction selector for
/// `main` than for `show`. They passed the `Bool` fields on the stack in
/// different sizes, and the program crashed on Apple arm64.
#[test]
fn exec_bool_fields_on_the_stack_keep_their_place() {
    let src = r#"
import std.io;
import std.vec;

struct Row { a: Vec[Int], b: Vec[Int], c: Vec[Int], x: Bool, y: Bool, z: Bool, name: String }

fn show(row: Row) -> String { f"{row.x} {row.y} {row.z} {row.name}" }

fn main() -> Int effects { io } capabilities { io } {
    let v = [1];
    let n = v.len();
    let name = f"row {n}";
    println_str(show(Row { a: v, b: v, c: v, x: n == 1, y: n == 2, z: n == 1, name: name }));
    println_str(f"{5i128 * (n as Int128)}");
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "true false true row 1\n5\n");
}

/// `Pad` fills the registers for arguments, so what follows it goes to the stack.
/// There a field can have more room than in memory. See
/// `src/codegen/generator_arguments.rs`.
#[test]
fn exec_small_fields_of_an_argument_on_the_stack_keep_their_values() {
    let source = r#"
import std.io;
import std.traits;

struct Pad { s1: String, s2: String, s3: String }
struct Bools { a: Bool, b: Bool, c: Bool, d: Bool }
struct Bytes4 { a: UInt8, b: UInt8, c: UInt8, d: UInt8 }
struct Signed { a: Int8, b: Int8, c: Int8, d: Int8 }
struct Shorts { a: Int16, b: Int16 }
struct Mixed { a: UInt8, b: Int16 }
struct Pair { x: UInt8, y: Bool }
struct Nested { left: Pair, right: Pair }
struct Long { a: Bool, b: UInt8, c: Int32, d: Bool, e: Bool, f: Int16, g: Int, h: Bool, i: UInt8, j: Bool, k: Int8 }
enum Shape { Nothing, Two(Bool, Bool), Three(UInt8, UInt8, UInt8), Small }
struct Choice { a: Option[Bool], b: Option[Bool], c: Bool }

fn bools(p: Pad, v: Bools) -> String { f"{p.s3} {v.a} {v.b} {v.c} {v.d}" }
fn bytes(p: Pad, v: Bytes4) -> String { f"{v.a} {v.b} {v.c} {v.d}" }
fn signed(p: Pad, v: Signed) -> String { f"{v.a} {v.b} {v.c} {v.d}" }
fn shorts(p: Pad, v: Shorts) -> String { f"{v.a} {v.b}" }
fn mixed(p: Pad, v: Mixed) -> String { f"{v.a} {v.b}" }
fn nested(p: Pad, v: Nested) -> String { f"{v.left.x} {v.left.y} {v.right.x} {v.right.y}" }
fn tuple(p: Pad, v: (UInt8, Bool, UInt8, Bool)) -> String { f"{v.0} {v.1} {v.2} {v.3}" }
fn long(p: Pad, v: Long) -> String {
    f"{v.a} {v.b} {v.c} {v.d} {v.e} {v.f} {v.g} {v.h} {v.i} {v.j} {v.k}"
}
fn shape(p: Pad, v: Shape) -> String {
    match v {
        Nothing => "nothing",
        Two(a, b) => f"two {a} {b}",
        Three(a, b, c) => f"three {a} {b} {c}",
        Small => "small",
    }
}
fn choice(p: Pad, v: Choice) -> String { f"{v.a.unwrap_or(false)} {v.b.is_none()} {v.c}" }
fn two(p: Pad, v: Bytes4, w: Bytes4, last: UInt8) -> String {
    f"{v.a} {v.b} {v.c} {v.d} {w.a} {w.b} {w.c} {w.d} {last}"
}
fn change(p: Pad, v: Bytes4) -> String {
    let mut own = v;
    own.b = 9u8;
    bytes(p, own)
}
fn generic[T: Debug](p: Pad, v: T) -> String { v.debug() }
fn same[T: Eq](p: Pad, v: T, w: T) -> Bool { v == w }
fn back(p: Pad, v: Bytes4) -> Bytes4 { v }
fn back_long(p: Pad, v: Long) -> Long { v }
async fn later(p: Pad, v: Bytes4) -> Bytes4 { Bytes4 { a: v.d, b: v.c, c: v.b, d: v.a } }

impl Bytes4 {
    fn sum(self, p: Pad, other: Bytes4) -> Int {
        let digits = |n: UInt8, m: UInt8| (n as Int) * 10 + (m as Int);
        digits(self.a, self.b) * 10000 + digits(self.c, self.d) * 100 + digits(other.b, other.d)
    }
}
trait Shown { fn text(self: Self, p: Pad, v: Bytes4) -> String; }
impl Shown[Pair] {
    fn text(self: Pair, p: Pad, v: Bytes4) -> String { f"{self.x} {self.y} {v.a} {v.b} {v.c} {v.d}" }
}
fn dynamic(d: dyn Shown, p: Pad, v: Bytes4) -> String { d.text(p, v) }

#[derive(Debug, Eq)]
struct Derived { a: UInt8, b: Bool, c: UInt8, d: Bool }

async fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let pad = Pad { s1: "1", s2: "2", s3: "3" };
    let four = Bytes4 { a: 1u8, b: 2u8, c: 3u8, d: 4u8 };
    println_str(bools(pad, Bools { a: true, b: false, c: true, d: true }));
    println_str(bytes(pad, four));
    println_str(signed(pad, Signed { a: -1i8, b: 2i8, c: -3i8, d: 4i8 }));
    println_str(shorts(pad, Shorts { a: 300i16, b: -400i16 }));
    println_str(mixed(pad, Mixed { a: 200u8, b: -400i16 }));
    println_str(nested(pad, Nested { left: Pair { x: 7u8, y: true }, right: Pair { x: 8u8, y: false } }));
    println_str(tuple(pad, (5u8, true, 6u8, false)));
    let long_one = Long { a: true, b: 2u8, c: 3i32, d: false, e: true, f: 6i16, g: 7, h: false, i: 9u8, j: true, k: -11i8 };
    println_str(long(pad, long_one));
    println_str(long(pad, back_long(pad, long_one)));
    println_str(shape(pad, Two(false, true)));
    println_str(shape(pad, Three(1u8, 2u8, 3u8)));
    println_str(choice(pad, Choice { a: Some(true), b: None(), c: true }));
    println_str(two(pad, four, Bytes4 { a: 5u8, b: 6u8, c: 7u8, d: 8u8 }, 9u8));
    println_str(change(pad, four));
    let derived = Derived { a: 1u8, b: true, c: 3u8, d: false };
    println_str(generic(pad, derived));
    println_str(generic(pad, (1u8, true, 3u8, false)));
    println_str(f"{same(pad, derived, derived)} {same(pad, derived, Derived { a: 1u8, b: true, c: 4u8, d: false })}");
    println_str(bytes(pad, back(pad, four)));
    println_str(bytes(pad, await later(pad, four)));
    println_str(f"{four.sum(pad, Bytes4 { a: 5u8, b: 6u8, c: 7u8, d: 8u8 })}");
    println_str(dynamic(Pair { x: 7u8, y: true }, pad, four));
    let outside = 10u8;
    let closure = |p: Pad, v: Bytes4| -> String { f"{p.s1} {v.a} {v.b} {v.c} {v.d} {outside}" };
    println_str(closure(pad, four));
    let captured = || -> String { bytes(pad, four) };
    println_str(captured());
    let named: Fn(Pad, Bytes4) -> String = bytes;
    println_str(named(pad, four));
    0
}
"#;
    let expected = [
        "3 true false true true",
        "1 2 3 4",
        "-1 2 -3 4",
        "300 -400",
        "200 -400",
        "7 true 8 false",
        "5 true 6 false",
        "true 2 3 false true 6 7 false 9 true -11",
        "true 2 3 false true 6 7 false 9 true -11",
        "two false true",
        "three 1 2 3",
        "true true true",
        "1 2 3 4 5 6 7 8 9",
        "1 9 3 4",
        "Derived { a: 1, b: true, c: 3, d: false }",
        "(1, true, 3, false)",
        "true false",
        "1 2 3 4",
        "4 3 2 1",
        "123468",
        "7 true 1 2 3 4",
        "1 1 2 3 4 10",
        "1 2 3 4",
        "1 2 3 4",
    ];
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    fs::write(&file, source).expect("write source");
    let front = run_frontend(&file).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics: {:#?}",
        front.diagnostics
    );
    let llvm = emit_llvm_with_resolution_and_options(
        &front.lowered(),
        Some(&front.resolution),
        &file.to_string_lossy(),
        CodegenOptions::default(),
    )
    .expect("emit llvm");
    for opt_level in [OptimizationLevel::O0, OptimizationLevel::O1] {
        let exe = dir.path().join(format!("small_fields_{opt_level:?}"));
        let options = CompileOptions {
            opt_level,
            ..CompileOptions::default()
        };
        compile_with_clang_artifact_with_options(
            &llvm.llvm_ir,
            &exe,
            dir.path(),
            ArtifactKind::Exe,
            options,
        )
        .expect("clang build");
        let output = Command::new(&exe).output().expect("run exe");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let found: Vec<_> = stdout.lines().collect();
        assert_eq!(found, expected, "at {opt_level:?}");
        assert_eq!(output.status.code(), Some(0), "at {opt_level:?}");
    }
}

#[test]
fn exec_struct_methods_associated_and_instance_calls() {
    let src = r#"
import std.io;

struct User { age: Int }

impl User {
    fn new(age: Int) -> User {
        User { age: age }
    }

    fn age_plus(self) -> Int {
        self.age + 12
    }

    fn is_adult(self) -> Bool {
        self.age >= 18
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let user = User::new(30);
    let score = if user.is_adult() { user.age_plus() } else { 0 };
    print_int(score);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_struct_defaults_fill_missing_fields_and_support_default_method() {
    let src = r#"
import std.io;

struct ServerConfig {
    host: String = "0.0.0.0",
    port: Int = 8080,
    max_connections: Int = 1000,
    timeout_ms: Int = 30000,
}

fn main() -> Int effects { io } capabilities { io  } {
    let cfg = ServerConfig { port: 9090 };
    let defaults = ServerConfig::default();
    let score = cfg.port + defaults.max_connections / 1000 + defaults.timeout_ms / 10000;
    print_int(score);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "9094\n");
}

#[test]
fn exec_sized_and_string_constants_build_with_their_declared_types() {
    let src = r#"
import std.io;

const SMALL: Int8 = -128;
const NEXT: Int8 = SMALL + 1;
const BIG: UInt64 = 9223372036854775807u64 * 2u64;
const HALF: UInt64 = BIG / 2u64;
const WIDE: Int128 = 1i128 << 100;
const MASK: UInt8 = ~0u8;
const TAG: String = "id-" + "7";
const SAME: Bool = TAG == "id-7";
const LESS: Bool = "a" < "b";

struct Packet {
    kind: UInt8 = 200,
    level: Int16 = -300,
    tagged: Bool = TAG != "",
}

fn main() -> Int effects { io } capabilities { io } {
    let p = Packet {};
    print_int(SMALL as Int);
    print_int(NEXT as Int);
    if HALF == 9223372036854775807u64 { print_int(1) } else { print_int(0) };
    if WIDE > 0i128 { print_int(1) } else { print_int(0) };
    print_int(MASK as Int);
    print_str(TAG + "\n");
    if SAME && LESS && p.tagged { print_int(1) } else { print_int(0) };
    print_int(p.kind as Int + p.level as Int);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "-128\n-127\n1\n1\n255\nid-7\n1\n-100\n");
}

#[test]
fn exec_generic_call_fixed_by_expected_type_builds() {
    let src = r#"
import std.io;

fn keep[T](m: Option[T]) -> Option[T] { m }

fn main() -> Int effects { io } capabilities { io } {
    let a: Option[Int8] = keep(None);
    let b: Option[String] = keep(None);
    let ra = match a { Some(_) => 1, None => 2 };
    let rb = match b { Some(_) => 10, None => 20 };
    print_int(ra + rb);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "22\n");
}

#[test]
fn exec_struct_defaults_allow_const_arithmetic() {
    let src = r#"
import std.io;

const BASE: Int = 40;

struct Config {
    port: Int = BASE + 2,
    retries: Int = 1 + 2 * 3,
}

fn main() -> Int effects { io } capabilities { io  } {
    let cfg = Config { };
    print_int(cfg.port + cfg.retries);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "49\n");
}

#[test]
fn exec_option_methods_map_and_then_unwrap_or_chain() {
    let src = r#"
import std.io;
import std.option;

fn add_one(x: Int) -> Int {
    x + 1
}

fn keep_even(x: Int) -> Option[Int] {
    if x % 2 == 0 { Some(x) } else { None() }
}

fn main() -> Int effects { io } capabilities { io  } {
    let a = Some(41).map(add_one).and_then(keep_even).unwrap_or(0);
    let b = Some(20).map(add_one).and_then(keep_even).unwrap_or(4);
    let c = None().map(add_one).unwrap_or(5);
    print_int(a + b + c);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "51\n");
}

#[test]
fn exec_result_methods_map_and_then_unwrap_or_chain() {
    let src = r#"
import std.io;
import std.result;

fn add_one(x: Int) -> Int {
    x + 1
}

fn keep_even(x: Int) -> Result[Int, Int] {
    if x % 2 == 0 { Ok(x) } else { Err(0 - x) }
}

fn main() -> Int effects { io } capabilities { io  } {
    let ok_value: Result[Int, Int] = Ok(41);
    let odd_value: Result[Int, Int] = Ok(3);
    let err_value: Result[Int, Int] = Err(7);
    let a = ok_value.map(add_one).and_then(keep_even).unwrap_or(0);
    let b = odd_value.and_then(keep_even).unwrap_or(8);
    let c = err_value.map(add_one).unwrap_or(5);
    print_int(a + b + c);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "55\n");
}

#[test]
fn exec_result_propagation_short_circuits_err() {
    let src = r#"
import std.io;

fn ensure_non_negative(x: Int) -> Result[Int, Int] {
    if x >= 0 { Ok(x) } else { Err(0 - x) }
}

fn bump_checked(x: Int) -> Result[Int, Int] {
    let base = ensure_non_negative(x)?;
    if true { Ok(base + 1) } else { Err(0) }
}

fn unwrap_or_neg(v: Result[Int, Int]) -> Int {
    match v {
        Ok(value) => value,
        Err(err) => 0 - err,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    print_int(unwrap_or_neg(bump_checked(-42)));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "-42\n");
}

#[test]
fn exec_mutable_vec_update_flow() {
    let src = r#"
import std.io;
import std.vec;

fn grow(v: Vec[Int]) -> Vec[Int] {
    let next: Vec[Int] = vec.push(v, v.len);
    next
}

fn main() -> Int effects { io } capabilities { io  } {
    let mut v: Vec[Int] = vec.vec_of(7);
    v = grow(v);
    print_int(vec_len(v));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "2\n");
}

#[test]
fn exec_vec_push_pop_lifecycle_and_bounds() {
    let src = r#"
import std.io;
import std.vec;

fn opt_int_or(v: Option[Int], fallback: Int) -> Int {
    match v {
        Some(value) => value,
        None => fallback,
    }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let mut v: Vec[Int] = vec.new_vec();
    v = vec.push(v, 10);
    v = vec.push(v, 20);

    let len_after_push_ok = if vec.vec_len(v) == 2 { 1 } else { 0 };
    let first_ok = if opt_int_or(vec.first(v), -1) == 10 { 1 } else { 0 };
    let last_ok = if opt_int_or(vec.last(v), -1) == 20 { 1 } else { 0 };
    let oob_get_ok = match vec.get(v, 5) {
        None => 1,
        Some(_) => 0,
    };

    v = vec.pop(v);
    let after_pop_len_ok = if vec.vec_len(v) == 1 { 1 } else { 0 };
    let after_pop_value_ok = if opt_int_or(vec.get(v, 0), -1) == 10 { 1 } else { 0 };

    v = vec.pop(v);
    v = vec.pop(v);
    let empty_ok = if vec.is_empty(v) { 1 } else { 0 };
    let empty_first_ok = match vec.first(v) {
        None => 1,
        Some(_) => 0,
    };
    let empty_last_ok = match vec.last(v) {
        None => 1,
        Some(_) => 0,
    };

    let score = len_after_push_ok + first_ok + last_ok + oob_get_ok +
        after_pop_len_ok + after_pop_value_ok + empty_ok + empty_first_ok + empty_last_ok;
    print_int(score);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "9\n");
}

#[test]
fn exec_vec_set_insert_remove_reverse_slice_append() {
    let src = r#"
import std.io;
import std.vec;

fn opt_int_or(v: Option[Int], fallback: Int) -> Int {
    match v {
        Some(value) => value,
        None => fallback,
    }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let mut v: Vec[Int] = vec.vec_of(2);
    v = vec.insert(v, 0, 1);
    v = vec.push(v, 4);
    v = vec.insert(v, 2, 3);
    v = vec.set(v, 3, 40);
    v = vec.remove_at(v, 1);
    v = vec.reverse(v);

    let s = vec.slice(v, 1, 3);
    let a = vec.append(s, vec.vec_of(9));
    let set_oob = vec.set(a, 8, 0);
    let insert_oob = vec.insert(set_oob, 9, 5);
    let remove_oob = vec.remove_at(insert_oob, 9);

    let len_ok = if vec.vec_len(remove_oob) == 3 { 1 } else { 0 };
    let e0_ok = if opt_int_or(vec.get(remove_oob, 0), -1) == 3 { 1 } else { 0 };
    let e1_ok = if opt_int_or(vec.get(remove_oob, 1), -1) == 1 { 1 } else { 0 };
    let e2_ok = if opt_int_or(vec.get(remove_oob, 2), -1) == 9 { 1 } else { 0 };
    let oob_len_ok = if vec.vec_len(remove_oob) == vec.vec_len(a) { 1 } else { 0 };
    let head_ok = if opt_int_or(vec.get(remove_oob, 0), -1) == 3 { 1 } else { 0 };
    let tail_ok = if opt_int_or(vec.last(remove_oob), -1) == 9 { 1 } else { 0 };

    let score = len_ok + e0_ok + e1_ok + e2_ok + oob_len_ok + head_ok + tail_ok;
    print_int(score);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "7\n");
}

#[test]
fn exec_vec_contains_index_of_monomorphized_types() {
    let src = r#"
import std.io;
import std.vec;

fn opt_int_or(v: Option[Int], fallback: Int) -> Int {
    match v {
        Some(value) => value,
        None => fallback,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let mut vs: Vec[String] = vec.new_vec();
    vs = vec.push(vs, "red");
    vs = vec.push(vs, "blue");
    let str_contains_ok = if vec.contains(vs, "blue") { 1 } else { 0 };
    let str_index_ok = if opt_int_or(vec.index_of(vs, "red"), -1) == 0 { 1 } else { 0 };
    let str_missing_ok = if opt_int_or(vec.index_of(vs, "green"), -1) == -1 { 1 } else { 0 };

    let mut vb: Vec[Bool] = vec.new_vec();
    vb = vec.push(vb, true);
    vb = vec.push(vb, false);
    let bool_contains_ok = if vec.contains(vb, false) { 1 } else { 0 };
    let bool_index_ok = if opt_int_or(vec.index_of(vb, false), -1) == 1 { 1 } else { 0 };

    let mut vo: Vec[Option[Int]] = vec.new_vec();
    vo = vec.push(vo, None());
    vo = vec.push(vo, Some(7));
    let opt_contains_none_ok = if vec.contains(vo, None()) { 1 } else { 0 };
    let opt_contains_some_ok = if vec.contains(vo, Some(7)) { 1 } else { 0 };
    let opt_index_ok = if opt_int_or(vec.index_of(vo, Some(7)), -1) == 1 { 1 } else { 0 };

    let score = str_contains_ok + str_index_ok + str_missing_ok +
        bool_contains_ok + bool_index_ok +
        opt_contains_none_ok + opt_contains_some_ok + opt_index_ok;
    print_int(score);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "8\n");
}

#[test]
fn exec_vec_empty_edge_cases() {
    let src = r#"
import std.io;
import std.vec;

fn opt_int_or(v: Option[Int], fallback: Int) -> Int {
    match v {
        Some(value) => value,
        None => fallback,
    }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let mut v: Vec[Int] = vec.new_vec();
    let get_empty_ok = match vec.get(v, 0) {
        None => 1,
        Some(_) => 0,
    };
    let first_empty_ok = match vec.first(v) {
        None => 1,
        Some(_) => 0,
    };
    let last_empty_ok = match vec.last(v) {
        None => 1,
        Some(_) => 0,
    };
    let contains_empty_ok = if vec.contains(v, 1) { 0 } else { 1 };
    let index_empty_ok = if opt_int_or(vec.index_of(v, 1), -1) == -1 { 1 } else { 0 };

    let reversed = vec.reverse(v);
    let reversed_ok = if vec.vec_len(reversed) == 0 { 1 } else { 0 };
    let sliced = vec.slice(v, 0, 4);
    let sliced_ok = if vec.vec_len(sliced) == 0 { 1 } else { 0 };
    let empty2: Vec[Int] = vec.new_vec();
    let appended = vec.append(v, empty2);
    let appended_ok = if vec.vec_len(appended) == 0 { 1 } else { 0 };

    v = vec.push(v, 5);
    v = vec.clear(v);
    let clear_ok = if vec.is_empty(v) { 1 } else { 0 };
    v = vec.remove_at(v, 0);
    v = vec.pop(v);
    v = vec.set(v, 0, 1);
    let stable_empty_ok = if vec.vec_len(v) == 0 { 1 } else { 0 };

    let score = get_empty_ok + first_empty_ok + last_empty_ok + contains_empty_ok + index_empty_ok +
        reversed_ok + sliced_ok + appended_ok + clear_ok + stable_empty_ok;
    print_int(score);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "10\n");
}

#[test]
fn exec_vec_capacity_preallocation_reserve_shrink_and_growth() {
    let src = r#"
import std.io;
import std.vec;

fn opt_int_or(v: Option[Int], fallback: Int) -> Int {
    match v {
        Some(value) => value,
        None => fallback,
    }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let mut v: Vec[Int] = vec.new_vec_with_capacity(5);
    let init_cap = vec.vec_cap(v);
    let init_cap_ok = if init_cap == 5 { 1 } else { 0 };

    let mut i = 0;
    while i < 5 {
        v = vec.push(v, i);
        i = i + 1;
    };
    let prealloc_ok = if vec.vec_cap(v) == init_cap { 1 } else { 0 };

    v = vec.push(v, 5);
    let growth_2x_ok = if vec.vec_cap(v) == init_cap * 2 { 1 } else { 0 };

    v = vec.reserve(v, 15);
    let reserved_cap = vec.vec_cap(v);
    let reserve_need_ok = if reserved_cap >= vec.vec_len(v) + 15 { 1 } else { 0 };

    let mut j = 6;
    while j < 21 {
        v = vec.push(v, j);
        j = j + 1;
    };
    let reserve_no_realloc_ok = if vec.vec_cap(v) == reserved_cap { 1 } else { 0 };

    v = vec.shrink_to_fit(v);
    let shrink_len_ok = if vec.vec_cap(v) == vec.vec_len(v) { 1 } else { 0 };
    let value_ok = if opt_int_or(vec.get(v, 20), -1) == 20 { 1 } else { 0 };

    let cap_after_first_shrink = vec.vec_cap(v);
    v = vec.shrink_to_fit(v);
    let shrink_idempotent_ok = if vec.vec_cap(v) == cap_after_first_shrink { 1 } else { 0 };

    let score = init_cap_ok + prealloc_ok + growth_2x_ok + reserve_need_ok +
        reserve_no_realloc_ok + shrink_len_ok + value_ok + shrink_idempotent_ok;
    print_int(score);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "8\n");
}

#[test]
fn exec_abs_if_expression() {
    let src = r#"
import std.io;

fn abs(x: Int) -> Int {
    if x >= 0 { x } else { 0 - x }
}

fn main() -> Int effects { io } capabilities { io  } {
    print_int(abs(-7));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "7\n");
}

#[test]
fn exec_bool_match() {
    let src = r#"
import std.io;

fn as_int(b: Bool) -> Int {
    match b {
        true => 1,
        false => 0,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    print_int(as_int(true));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "1\n");
}

#[test]
fn exec_bool_or_pattern() {
    let src = r#"
import std.io;

fn collapse(b: Bool) -> Int {
    match b {
        true | false => 42,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    print_int(collapse(false));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_enum_or_pattern() {
    let src = r#"
import std.io;

fn collapse(x: Option[Int]) -> Int {
    match x {
        None | Some(_) => 42,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    print_int(collapse(Some(0)));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_match_guards_across_bool_enum_and_tuple() {
    let src = r#"
import std.io;

enum Score {
    Empty,
    Full(Int),
}

fn score_bool(x: Bool, allow: Bool) -> Int {
    match x {
        true if allow => 5,
        true => 6,
        false if allow => 7,
        false => 8,
    }
}

fn score_enum(x: Score, allow: Bool) -> Int {
    match x {
        Full(v) if allow => v,
        Full(_) => 9,
        Empty if allow => 10,
        Empty => 11,
    }
}

fn score_tuple(pair: (Int, Bool), allow: Bool) -> Int {
    match pair {
        (value, true) if allow => value,
        (value, true) => value + 1,
        (_, false) if allow => 12,
        (_, false) => 13,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let total =
        score_bool(true, false) +
        score_bool(false, true) +
        score_enum(Full(9), false) +
        score_enum(Empty(), true) +
        score_tuple((4, true), true) +
        score_tuple((5, true), false);
    print_int(total);
    0
}
"#;

    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_nested_adt_match() {
    let src = r#"
import std.io;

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

fn main() -> Int effects { io } capabilities { io  } {
    print_int(fold(Full(Pair { left: 20, right: 22 })));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_generic_monomorphization_multiple_concrete_types() {
    let src = r#"
import std.io;

fn id[T](x: T) -> T {
    x
}

fn as_int(b: Bool) -> Int {
    match b {
        true => 1,
        false => 0,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let a = id(41);
    let b = id(true);
    print_int(a + as_int(b));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_string_len() {
    let src = r#"
import std.io;
import std.string;

fn main() -> Int effects { io } capabilities { io  } {
    print_int(len("abc"));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "3\n");
}

#[test]
fn exec_fstrings_keep_literal_braces_with_digits() {
    // `{0}` in the text was taken for the place of an argument: the first
    // line was `x-x`.
    let src = r#"
import std.io;
import std.string;
import std.vec;

fn wrap(a: String) -> String { f"{{0}}{a}{{1}}" }

fn main() -> Int effects { io } capabilities { io } {
    let a = "x";
    let b = "y";
    let value = "{0}{1}";
    println_str(f"{{0}}-{a}");
    println_str(f"{{1}}-{a}-{b}-{{0}}{{2}}");
    println_str(f"\{0\}{{}}{a}{{{b}}}");
    println_str(f"{{{{0}}}}{a}{{0{b}}}{{00}}");
    println_str(f"{value}-{a}-{{1}}-{value}");
    println_str(f"{wrap(a)}{{0}}");
    println_str(string.format("{1}{0}{2}", [value, "b"]));
    println_str(string.format(f"{{0}}-{a}", ["arg"]));
    println_str(f"{{0}}");
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "{0}-x\n{1}-x-y-{0}{2}\n{0}{}x{y}\n{{0}}x{0y}{00}\n{0}{1}-x-{1}-{0}{1}\n{0}x{1}{0}\nb{0}{1}{2}\narg-x\n{0}\n"
    );
}

#[test]
fn exec_string_format_positional_placeholders_and_composition() {
    let src = r#"
import std.io;
import std.string;
import std.vec;

fn main() -> Int effects { io } capabilities { io  } {
    let empty_args: Vec[String] = vec.new_vec();

    let out0 = format("plain-text", empty_args);
    let ok0 = if len(out0) == 10 && string.starts_with(out0, "plain") { 1 } else { 0 };

    let out1 = format("x{0}y", split("A", ","));
    let ok1 = if len(out1) == 3 && string.contains(out1, "A") { 1 } else { 0 };

    let out2 = format("{0}-{1}", split("left,right", ","));
    let ok2 = if string.starts_with(out2, "left-") && string.ends_with(out2, "right") { 1 } else { 0 };

    let out5 = format("{0}{1}{2}{3}{4}", split("a,b,c,d,e", ","));
    let ok5 = if len(out5) == 5 && string.starts_with(out5, "ab") && string.ends_with(out5, "de") {
        1
    } else {
        0
    };

    let missing = format("x{0}-{2}-z", split("left,right", ","));
    let missing_ok =
        if string.starts_with(missing, "xleft-") && string.contains(missing, "{2}") && string.ends_with(missing, "-z") {
            1
        } else {
            0
        };

    let int_text = int_to_string(-2048);
    let int_direct_ok = if len(int_text) == 5 && string.starts_with(int_text, "-") { 1 } else { 0 };
    let int_args = split("left7right", int_to_string(7));
    let int_compose_ok = if len(format("{0}:{1}", int_args)) == 10 { 1 } else { 0 };

    let bool_true_text = bool_to_string(true);
    let bool_false_text = bool_to_string(false);
    let bool_direct_ok =
        if len(bool_true_text) == 4 && len(bool_false_text) == 5 {
            1
        } else {
            0
        };
    let bool_args = split("uptruedown", bool_to_string(true));
    let bool_compose_ok = if string.starts_with(format("{0}|{1}", bool_args), "up|") { 1 } else { 0 };

    let score =
        ok0 +
        ok1 +
        ok2 +
        ok5 +
        missing_ok +
        int_direct_ok +
        int_compose_ok +
        bool_direct_ok +
        bool_compose_ok;

    if score == 9 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_template_literals_match_concat_and_support_escapes() {
    let src = r#"
import std.io;
import std.string;

fn main() -> Int effects { io } capabilities { io  } {
    let name = "Ada";

    let basic = f"Hello, {name}";
    let basic_ok =
        if len(basic) == 10 && string.starts_with(basic, "Hello,") && string.ends_with(basic, "Ada") {
            1
        } else {
            0
        };

    let nested = f"sum={int_to_string(20 + 22)}";
    let nested_ok = if len(nested) == 6 && string.starts_with(nested, "sum=") && string.ends_with(nested, "42") {
        1
    } else {
        0
    };

    let escaped = f"left \{literal\} right";
    let escaped_ok =
        if len(escaped) == 20 && string.starts_with(escaped, "left {") && string.ends_with(escaped, "} right") {
            1
        } else {
            0
        };

    let escaped_doubled = f"left {{literal}} right";
    let escaped_doubled_ok =
        if len(escaped_doubled) == 20
            && string.starts_with(escaped_doubled, "left {")
            && string.ends_with(escaped_doubled, "} right") {
            1
        } else {
            0
        };

    let mixed = $"<{name}:{int_to_string(7)}>";
    let mixed_ok = if len(mixed) == 7 && string.starts_with(mixed, "<Ada:") && string.ends_with(mixed, "7>") {
        1
    } else {
        0
    };
    if basic_ok + nested_ok + escaped_ok + escaped_doubled_ok + mixed_ok == 5 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

/// f-string forms that must build and run whatever the file imports (#507).
/// `main` returns one bit per form that produced the right text (127 when
/// all of them did).
const FSTRING_FORMS_WITHOUT_STD_STRING: &str = r#"
fn bound(a: String) -> String {
    let g = f"H {a}";
    g
}

fn tail(a: String) -> String {
    f"H {a}"
}

fn annotated(a: String) -> String {
    let g: String = f"H {a}";
    g
}

fn shown(n: Int, ok: Bool, c: Char, x: Float) -> String {
    let g = f"{n}/{ok}/{c}/{x}";
    g
}

fn in_closure(prefix: String) -> String {
    let make = |v: Int| -> String {
        let s = f"{prefix}-{v}";
        s
    };
    make(7)
}

fn in_loop(count: Int) -> String {
    let mut last = "";
    let mut i = 0;
    while i < count {
        let step = f"step {i} of {count}";
        last = step;
        i = i + 1;
    }
    last
}

fn braces(a: String) -> String {
    let b = f"{{x}} {a} \{y\}";
    b
}

fn main() -> Int {
    let mut bits = 0;
    if bound("x") == "H x" { bits = bits + 1; }
    if tail("x") == "H x" { bits = bits + 2; }
    if annotated("x") == "H x" { bits = bits + 4; }
    if shown(-3, true, 'z', 1.5) == "-3/true/z/1.5" { bits = bits + 8; }
    if in_closure("p") == "p-7" { bits = bits + 16; }
    if in_loop(50) == "step 49 of 50" { bits = bits + 32; }
    if braces("v") == "{x} v {y}" { bits = bits + 64; }
    bits
}
"#;

#[test]
fn exec_fstring_forms_build_and_run_without_std_string() {
    // #507: an f-string lowered to std's `format` and `Vec` intrinsics, so it
    // built only when some import loaded `std.string`. Without it, a `let`
    // lost its binding (E5001) and the tail and annotated forms built but
    // produced an empty string.
    for prelude in ["", "import std.vec;\n"] {
        let src = format!("{prelude}{FSTRING_FORMS_WITHOUT_STD_STRING}");
        let (code, stdout, stderr) = compile_and_run(&src);
        assert_eq!(
            code, 127,
            "prelude={prelude:?} stdout={stdout} stderr={stderr}"
        );
    }
}

#[test]
fn exec_fstring_expressions_have_quotes_and_braces_of_their_own() {
    let src = r##"
import std.io;
import std.string;

fn pick(c: Char, s: String) -> String { if c == '"' { s } else { f"<{c}{s}>" } }

fn main() -> Int effects { io } capabilities { io } {
    let x = "x";
    println_str(f"[{string.repeat("-", 3)}]");
    println_str(f"[{string.repeat(\"-\", 3)}]");
    println_str($"[{string.repeat("-", 3)}|{string.repeat(\"+\", 2)}]");
    println_str(f"a {f"b {f"c {x}"}"} {"}"} {"{"} \"{x}\" {{ {'"'} {'\''} {'}'}");
    println_str(f"a {f\"b {f\"c {x}\"} {\"q\"}\"} {$\"{"p"}\"}");
    println_str(f"{pick('"', "in \"quotes\"")} {pick('z', r#"raw "y" }"#)} {pick('z', """m "y" }""")}");
    println_str(f"{ /* } " */ x } {if x == "x" { "{" } else { "}" }}");
    println_str(f"{"t\te"} {\"t\te\"} {\"\u{41}\"} {""}{\"\"}{x}\u{7D} {pick('é', "é")}é");
    0
}
"##;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    let expected = [
        "[---]",
        "[---]",
        "[---|++]",
        "a b c x } { \"x\" { \" ' }",
        "a b c x q p",
        "in \"quotes\" <zraw \"y\" }> <zm \"y\" }>",
        "x {",
        "t\te t\te A x} <éé>é",
    ];
    assert_eq!(stdout.lines().collect::<Vec<_>>(), expected);
}

/// The program from #507: no `main`, so it only builds as an object or
/// library. `m_ok` lets a C harness check the text `m` builds.
const FSTRING_LET_OBJECT_SOURCE: &str = r#"
fn m() -> String {
    let a = "x";
    let g = f"H {a}";
    g
}

fn m_ok() -> Int {
    if m() == "H x" { 42 } else { 0 }
}
"#;

#[test]
fn exec_fstring_let_builds_as_object_artifact_without_std_string() {
    for (idx, prelude) in ["", "import std.vec;\n"].into_iter().enumerate() {
        let dir = tempdir().expect("tempdir");
        let src = dir.path().join("fmt.aic");
        let llvm_ir = compile_to_llvm(&src, &format!("{prelude}{FSTRING_LET_OBJECT_SOURCE}"));

        let obj = dir.path().join("fmt.o");
        compile_with_clang_artifact(
            &llvm_ir,
            &obj,
            &dir.path().join("work_obj"),
            ArtifactKind::Obj,
        )
        .unwrap_or_else(|err| panic!("prelude #{idx}: build object: {err:#}"));

        // The object holds only the module; the runtime comes from the static
        // library build of the same module (the linker takes just the
        // runtime member, since the object already defines `aic_m_ok`).
        let lib = dir.path().join("libfmt.a");
        compile_with_clang_artifact(
            &llvm_ir,
            &lib,
            &dir.path().join("work_lib"),
            ArtifactKind::Lib,
        )
        .unwrap_or_else(|err| panic!("prelude #{idx}: build library: {err:#}"));

        let harness = dir.path().join("harness_fmt.c");
        fs::write(
            &harness,
            r#"#include <stdio.h>

long aic_m_ok(void);

int main(void) {
    printf("%ld\n", aic_m_ok());
    return 0;
}
"#,
        )
        .expect("write harness");

        let exe = dir.path().join("harness_fmt");
        let mut link = Command::new("clang");
        link.arg(&harness).arg(&obj).arg(&lib).arg("-o").arg(&exe);
        // The runtime member needs the libraries of the system. It needs no
        // OpenSSL, because the module does not use TLS.
        if cfg!(target_os = "windows") {
            link.arg("-lws2_32").arg("-lbcrypt");
        } else {
            link.arg("-pthread").arg("-lm");
        }
        let link = link.output().expect("link object");
        assert!(
            link.status.success(),
            "prelude #{idx}: link stderr={}",
            String::from_utf8_lossy(&link.stderr)
        );
        let output = Command::new(&exe).output().expect("run harness");
        assert_eq!(
            output.status.code(),
            Some(0),
            "prelude #{idx}: stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "42\n",
            "prelude #{idx}"
        );
    }
}

#[test]
fn exec_string_ops_full_surface_and_edge_cases() {
    let src = r#"
import std.io;
import std.option;
import std.result;
import std.string;
import std.vec;

fn opt_int_or(v: Option[Int], fallback: Int) -> Int {
    match v {
        Some(value) => value,
        None => fallback,
    }
}

fn opt_string_len(v: Option[String]) -> Int {
    match v {
        Some(value) => len(value),
        None => 0,
    }
}

fn opt_vec_len(v: Option[Vec[String]]) -> Int {
    match v {
        Some(value) => vec_len(value),
        None => 0,
    }
}

fn result_int_or(v: Result[Int, String], fallback: Int) -> Int {
    match v {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn result_err_non_empty(v: Result[Int, String]) -> Int {
    match v {
        Ok(_) => 0,
        Err(message) => if len(message) > 0 { 1 } else { 0 },
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let contains_ok = if string.contains("alpha beta", "pha") { 1 } else { 0 };
    let starts_ok = if string.starts_with("alpha beta", "alpha") { 1 } else { 0 };
    let ends_ok = if string.ends_with("alpha beta", "beta") { 1 } else { 0 };

    let idx_first_ok = if opt_int_or(string.index_of("banana", "na"), -1) == 2 { 1 } else { 0 };
    let idx_last_ok = if opt_int_or(last_index_of("banana", "na"), -1) == 4 { 1 } else { 0 };
    let idx_none_ok = if opt_int_or(string.index_of("banana", "zz"), -1) == -1 { 1 } else { 0 };

    let sub_ok = if len(substring("header", 1, 4)) == 3 { 1 } else { 0 };
    let sub_oob_ok = if len(substring("abc", 9, 12)) == 0 { 1 } else { 0 };
    let char_ok = if opt_string_len(char_at("abc", 1)) == 1 { 1 } else { 0 };
    let char_oob_ok = if opt_string_len(char_at("abc", 9)) == 0 { 1 } else { 0 };
    let unicode = "é🙂z";
    let sub_unicode_ok = if byte_length(substring(unicode, 0, 2)) == 6 { 1 } else { 0 };
    let sub_unicode_tail_ok = if byte_length(substring(unicode, 1, 9)) == 5 { 1 } else { 0 };
    let char_unicode_first_ok = if opt_string_len(char_at(unicode, 0)) == 2 { 1 } else { 0 };
    let char_unicode_second_ok = if opt_string_len(char_at(unicode, 1)) == 4 { 1 } else { 0 };
    let char_unicode_oob_ok = if opt_string_len(char_at(unicode, 3)) == 0 { 1 } else { 0 };

    let split_ok = if vec_len(split("GET /api/users HTTP/1.1", " ")) == 3 { 1 } else { 0 };
    let split_first_ok =
        if opt_vec_len(split_first("Content-Type: application/json", ":")) == 2 {
            1
        } else {
            0
        };
    let split_first_none_ok =
        if opt_vec_len(split_first("Content-Type application/json", ":")) == 0 {
            1
        } else {
            0
        };

    let trim_ok = if len(trim(" \t  hello \n")) == 5 { 1 } else { 0 };
    let trim_start_ok = if len(trim_start("   hello ")) == 6 { 1 } else { 0 };
    let trim_end_ok = if len(trim_end(" hello   ")) == 6 { 1 } else { 0 };
    let trim_unicode_ok = if len(trim("  hello　")) == 5 { 1 } else { 0 };
    let trim_start_unicode_ok = if len(trim_start("  hello ")) == 6 { 1 } else { 0 };
    let trim_end_unicode_ok = if len(trim_end(" hello　 ")) == 6 { 1 } else { 0 };

    let upper_ok = if len(to_upper("abcXYZ")) == 6 { 1 } else { 0 };
    let lower_ok = if len(to_lower("ABCxyz")) == 6 { 1 } else { 0 };
    let upper_unicode = to_upper("éπя");
    let upper_unicode_ok =
        if byte_length(upper_unicode) == 6 &&
            string.contains(upper_unicode, "É") &&
            string.contains(upper_unicode, "Π") &&
            string.contains(upper_unicode, "Я") {
            1
        } else {
            0
        };
    let lower_unicode = to_lower("ÉΠЯ");
    let lower_unicode_ok =
        if byte_length(lower_unicode) == 6 &&
            string.contains(lower_unicode, "é") &&
            string.contains(lower_unicode, "π") &&
            string.contains(lower_unicode, "я") {
            1
        } else {
            0
        };
    let upper_unmapped_ok = if byte_length(to_upper("ß")) == 2 { 1 } else { 0 };
    let replace_ok = if len(replace("a-b-c", "-", "/")) == 5 { 1 } else { 0 };
    let repeat_ok = if len(repeat("ab", 3)) == 6 { 1 } else { 0 };
    let repeat_zero_ok = if len(repeat("ab", 0)) == 0 { 1 } else { 0 };

    let parse_ok = if result_int_or(parse_int("  -42 "), 0) == -42 { 1 } else { 0 };
    let parse_bad_ok = result_err_non_empty(parse_int("12x"));
    let parse_overflow_ok = result_err_non_empty(parse_int("999999999999999999999999"));

    let int_to_string_ok = if len(int_to_string(-2048)) == 5 { 1 } else { 0 };
    let bool_true_ok = if len(bool_to_string(true)) == 4 { 1 } else { 0 };
    let bool_false_ok = if len(bool_to_string(false)) == 5 { 1 } else { 0 };

    let joined = join(split("a,b,c", ","), "|");
    let join_ok = if len(joined) == 5 { 1 } else { 0 };
    let join_empty_ok = if len(join(split("", ","), "|")) == 0 { 1 } else { 0 };

    let score =
        contains_ok +
        starts_ok +
        ends_ok +
        idx_first_ok +
        idx_last_ok +
        idx_none_ok +
        sub_ok +
        sub_oob_ok +
        char_ok +
        char_oob_ok +
        sub_unicode_ok +
        sub_unicode_tail_ok +
        char_unicode_first_ok +
        char_unicode_second_ok +
        char_unicode_oob_ok +
        split_ok +
        split_first_ok +
        split_first_none_ok +
        trim_ok +
        trim_start_ok +
        trim_end_ok +
        trim_unicode_ok +
        trim_start_unicode_ok +
        trim_end_unicode_ok +
        upper_ok +
        lower_ok +
        upper_unicode_ok +
        lower_unicode_ok +
        upper_unmapped_ok +
        replace_ok +
        repeat_ok +
        repeat_zero_ok +
        parse_ok +
        parse_bad_ok +
        parse_overflow_ok +
        int_to_string_ok +
        bool_true_ok +
        bool_false_ok +
        join_ok +
        join_empty_ok;

    if score == 40 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_string_eq_ne_support_ascii_and_unicode_consistently() {
    let src = r#"
import std.io;

fn main() -> Int effects { io } capabilities { io  } {
    let eq_ascii = if "a" == "a" { 1 } else { 0 };
    let ne_ascii = if "a" != "b" { 1 } else { 0 };
    let eq_unicode = if "é🙂" == "é🙂" { 1 } else { 0 };
    let ne_unicode = if "é🙂" != "é😎" { 1 } else { 0 };

    if eq_ascii + ne_ascii + eq_unicode + ne_unicode == 4 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_char_ops_cover_ascii_and_unicode() {
    let src = r#"
import std.char;
import std.io;
import std.option;
import std.vec;

fn opt_char_code(v: Option[Char], fallback: Int) -> Int {
    match v {
        Some(value) => char_to_int(value),
        None => fallback,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let digit_ok = if is_digit('5') { 1 } else { 0 };
    let alpha_ok = if is_alpha('A') { 1 } else { 0 };
    let whitespace_ok = if is_whitespace('\n') { 1 } else { 0 };
    let to_int_ok = if char_to_int('A') == 65 { 1 } else { 0 };
    let emoji_ok = if char_to_int('😀') == 128512 { 1 } else { 0 };

    let from_int_ok = if opt_char_code(int_to_char(128512), -1) == 128512 { 1 } else { 0 };
    let invalid_low_ok = if opt_char_code(int_to_char(-1), -1) == -1 { 1 } else { 0 };
    let invalid_surrogate_ok = if opt_char_code(int_to_char(55296), -1) == -1 { 1 } else { 0 };

    let ascii_chars_ok = if vec_len(chars("hello")) == 5 { 1 } else { 0 };
    let unicode_chars_ok = if vec_len(chars("hé😀")) == 3 { 1 } else { 0 };
    let roundtrip_ok = if vec_len(chars(from_chars(chars("hé😀")))) == 3 { 1 } else { 0 };

    let score =
        digit_ok +
        alpha_ok +
        whitespace_ok +
        to_int_ok +
        emoji_ok +
        from_int_ok +
        invalid_low_ok +
        invalid_surrogate_ok +
        ascii_chars_ok +
        unicode_chars_ok +
        roundtrip_ok;

    if score == 11 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_string_encoding_conversions_cover_ascii_utf8_invalid_and_empty() {
    let src = r#"
import std.io;
import std.fs;
import std.string;

fn encoding_err_code(err: EncodingError) -> Int {
    match err {
        InvalidSequence => 1,
        UnsupportedEncoding => 2,
        BufferTooSmall => 3,
    }
}

fn load_invalid() -> Bytes effects { fs } capabilities { fs  } {
    match read_bytes("invalid.bin") {
        Ok(value) => Bytes { data: value.data },
        Err(_) => string_to_bytes(""),
    }
}

fn decode_len(v: Result[String, EncodingError]) -> Int {
    match v {
        Ok(text) => len(text),
        Err(_) => -1,
    }
}

fn main() -> Int effects { io, fs } capabilities { io, fs  } {
    let ascii_len_ok = if byte_length("hello") == 5 { 1 } else { 0 };
    let ascii_flag_ok = if is_ascii("hello") { 1 } else { 0 };
    let ascii_valid_ok = if string.is_valid_utf8(string_to_bytes("hello")) { 1 } else { 0 };
    let ascii_roundtrip_ok = if decode_len(bytes_to_string(string_to_bytes("hello"))) == 5 { 1 } else { 0 };
    let ascii_lossy_ok = if len(bytes_to_string_lossy(string_to_bytes("hello"))) == 5 { 1 } else { 0 };

    let multi = "hé";
    let multi_len_ok = if byte_length(multi) == 3 { 1 } else { 0 };
    let multi_ascii_ok = if is_ascii(multi) { 0 } else { 1 };
    let multi_valid_ok = if string.is_valid_utf8(string_to_bytes(multi)) { 1 } else { 0 };
    let multi_roundtrip_ok = if decode_len(bytes_to_string(string_to_bytes(multi))) == 3 { 1 } else { 0 };
    let multi_lossy_ok = if len(bytes_to_string_lossy(string_to_bytes(multi))) == 3 { 1 } else { 0 };

    let empty_ok =
        if decode_len(bytes_to_string(string_to_bytes(""))) == 0 &&
            len(bytes_to_string_lossy(string_to_bytes(""))) == 0 &&
            string.is_valid_utf8(string_to_bytes("")) {
            1
        } else {
            0
        };

    let invalid_valid_ok = if string.is_valid_utf8(load_invalid()) { 0 } else { 1 };
    let invalid_decode_ok = match bytes_to_string(load_invalid()) {
        Ok(_) => 0,
        Err(err) => if encoding_err_code(err) == 1 { 1 } else { 0 },
    };
    let invalid_lossy = bytes_to_string_lossy(load_invalid());
    let invalid_lossy_ok =
        if len(invalid_lossy) == 6 && string.starts_with(invalid_lossy, "fo") && string.ends_with(invalid_lossy, "o") {
            1
        } else {
            0
        };

    let score =
        ascii_len_ok +
        ascii_flag_ok +
        ascii_valid_ok +
        ascii_roundtrip_ok +
        ascii_lossy_ok +
        multi_len_ok +
        multi_ascii_ok +
        multi_valid_ok +
        multi_roundtrip_ok +
        multi_lossy_ok +
        empty_ok +
        invalid_valid_ok +
        invalid_decode_ok +
        invalid_lossy_ok;

    if score == 14 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_setup(src, |root| {
        fs::write(
            root.join("invalid.bin"),
            [0x66_u8, 0x6f_u8, 0x80_u8, 0x6f_u8],
        )
        .expect("write invalid bytes");
    });
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_string_repeat_negative_count_surfaces_structured_runtime_error() {
    let src = r#"
import std.string;

fn main() -> Int {
    let _value = repeat("ab", -1);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "");
    assert!(
        stderr.contains(
            "AIC_RT_STRING_ERROR|api=repeat|code=INVALID_INPUT|detail=negative-repeat-count"
        ),
        "stderr={stderr}"
    );
}

#[test]
fn exec_string_repeat_overflow_surfaces_structured_runtime_error() {
    let src = r#"
import std.string;

fn main() -> Int {
    let _value = repeat("ab", 9223372036854775807);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("AIC_RT_STRING_ERROR|api=repeat|code=OVERFLOW|detail=output-size-overflow"),
        "stderr={stderr}"
    );
}

#[test]
fn exec_string_unicode_conformance_and_utf8_invariants() {
    let src = r#"
import std.io;
import std.fs;
import std.option;
import std.string;

fn opt_len(v: Option[String]) -> Int {
    match v {
        Some(value) => len(value),
        None => 0,
    }
}

fn utf8_ok(value: String) -> Int {
    if string.is_valid_utf8(string_to_bytes(value)) { 1 } else { 0 }
}

fn load_invalid() -> Bytes effects { fs } capabilities { fs  } {
    match read_bytes("invalid.bin") {
        Ok(value) => Bytes { data: value.data },
        Err(_) => string_to_bytes(""),
    }
}

fn main() -> Int effects { io, fs } capabilities { io, fs  } {
    let combining = "e\u{301}";
    let combining_head_ok = if byte_length(substring(combining, 0, 1)) == 1 { 1 } else { 0 };
    let combining_mark_ok = if byte_length(substring(combining, 1, 2)) == 2 { 1 } else { 0 };
    let combining_mark_char_ok = if opt_len(char_at(combining, 1)) == 2 { 1 } else { 0 };

    let emoji = "👍🏽";
    let emoji_first_ok = if opt_len(char_at(emoji, 0)) == 4 { 1 } else { 0 };
    let emoji_second_ok = if opt_len(char_at(emoji, 1)) == 4 { 1 } else { 0 };
    let emoji_oob_ok = if opt_len(char_at(emoji, 2)) == 0 { 1 } else { 0 };

    let max_scalar_ok = if byte_length("\u{10FFFF}") == 4 { 1 } else { 0 };

    let trim_unicode_ok = if trim("\u{00A0}\u{2003}hi\u{3000}") == "hi" { 1 } else { 0 };
    let trim_start_unicode_ok = if trim_start("\u{2009}\u{205F}ok ") == "ok " { 1 } else { 0 };
    let trim_end_unicode_ok = if trim_end(" ok\u{202F}\u{3000}") == " ok" { 1 } else { 0 };

    let upper_sigma_ok = if to_upper("σ") == "Σ" { 1 } else { 0 };
    let lower_sigma_ok = if to_lower("Σ") == "σ" { 1 } else { 0 };
    let sharp_s_ok = if byte_length(to_upper("ß")) == 2 { 1 } else { 0 };

    let invariant_sub_ok = utf8_ok(substring("é🙂z", 0, 2));
    let invariant_trim_ok = utf8_ok(trim("\u{00A0}é🙂\u{3000}"));
    let invariant_case_ok = utf8_ok(to_lower("ÉΠЯ"));
    let invariant_join_ok = utf8_ok(join(split("α,β,γ", ","), "|"));
    let invariant_format_ok = utf8_ok(format("tag:{0}", split("é🙂", ",")));
    let invariant_lossy_ok = utf8_ok(bytes_to_string_lossy(load_invalid()));

    let score =
        combining_head_ok +
        combining_mark_ok +
        combining_mark_char_ok +
        emoji_first_ok +
        emoji_second_ok +
        emoji_oob_ok +
        max_scalar_ok +
        trim_unicode_ok +
        trim_start_unicode_ok +
        trim_end_unicode_ok +
        upper_sigma_ok +
        lower_sigma_ok +
        sharp_s_ok +
        invariant_sub_ok +
        invariant_trim_ok +
        invariant_case_ok +
        invariant_join_ok +
        invariant_format_ok +
        invariant_lossy_ok;

    if score == 19 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_setup(src, |root| {
        fs::write(
            root.join("invalid.bin"),
            [0x66_u8, 0x6f_u8, 0x80_u8, 0x6f_u8],
        )
        .expect("write invalid bytes");
    });
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_math_ops_full_surface_and_edge_cases() {
    let src = r#"
import std.io;
import std.math;

fn approx_eq(a: Float, b: Float, epsilon: Float) -> Bool {
    abs_float(a - b) <= epsilon
}

fn main() -> Int effects { io } capabilities { io  } {
    let abs_ok = if abs(-42) == 42 { 1 } else { 0 };
    let abs_float_ok = if approx_eq(abs_float(-3.5), 3.5, 0.000000001) { 1 } else { 0 };
    let min_ok = if min(7, -2) == -2 { 1 } else { 0 };
    let max_ok = if max(7, -2) == 7 { 1 } else { 0 };

    let pow_ok = if approx_eq(pow(2.0, 3.0), 8.0, 0.000000001) { 1 } else { 0 };
    let sqrt_ok = if approx_eq(sqrt(81.0), 9.0, 0.000000001) { 1 } else { 0 };

    let floor_pos_ok = if floor(3.9) == 3 { 1 } else { 0 };
    let floor_neg_ok = if floor(-3.1) == -4 { 1 } else { 0 };
    let ceil_pos_ok = if ceil(3.1) == 4 { 1 } else { 0 };
    let ceil_neg_ok = if ceil(-3.9) == -3 { 1 } else { 0 };
    let round_down_ok = if round(3.49) == 3 { 1 } else { 0 };
    let round_half_ok = if round(3.5) == 4 { 1 } else { 0 };
    let round_neg_half_ok = if round(-3.5) == -4 { 1 } else { 0 };

    let log_ok = if approx_eq(log(E), 1.0, 0.0000001) { 1 } else { 0 };
    let sin_ok = if approx_eq(sin(PI / 2.0), 1.0, 0.0000001) { 1 } else { 0 };
    let cos_ok = if approx_eq(cos(PI), -1.0, 0.0000001) { 1 } else { 0 };

    let constants_ok =
        if PI > 3.14 && PI < 3.15 && E > 2.71 && E < 2.72 {
            1
        } else {
            0
        };

    let sqrt_nan = sqrt(-1.0);
    let nan_ok = if sqrt_nan != sqrt_nan { 1 } else { 0 };

    let score =
        abs_ok +
        abs_float_ok +
        min_ok +
        max_ok +
        pow_ok +
        sqrt_ok +
        floor_pos_ok +
        floor_neg_ok +
        ceil_pos_ok +
        ceil_neg_ok +
        round_down_ok +
        round_half_ok +
        round_neg_half_ok +
        log_ok +
        sin_ok +
        cos_ok +
        constants_ok +
        nan_ok;

    if score == 18 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

/// The functions of `std.math` over the C library give what Rust gives. C defines the result of
/// `EXACT` to the last bit. The last digit of the others can differ by one step, but not a NaN,
/// an infinity, or the sign of a zero.
#[test]
fn exec_math_float_functions_equal_the_ones_of_the_system() {
    type Unary = (&'static str, fn(f64) -> f64);
    type Binary = (&'static str, fn(f64, f64) -> f64);
    const EXACT: [&str; 8] = [
        "sqrt",
        "trunc",
        "floor_float",
        "ceil_float",
        "round_float",
        "rem",
        "min_float",
        "max_float",
    ];
    let unary: [Unary; 19] = [
        ("sqrt", f64::sqrt),
        ("log", f64::ln),
        ("sin", f64::sin),
        ("cos", f64::cos),
        ("tan", f64::tan),
        ("asin", f64::asin),
        ("acos", f64::acos),
        ("atan", f64::atan),
        ("sinh", f64::sinh),
        ("cosh", f64::cosh),
        ("tanh", f64::tanh),
        ("exp", f64::exp),
        ("log10", f64::log10),
        ("log2", f64::log2),
        ("cbrt", f64::cbrt),
        ("trunc", f64::trunc),
        ("floor_float", f64::floor),
        ("ceil_float", f64::ceil),
        ("round_float", f64::round),
    ];
    let least = |a: f64, b: f64| match a == b {
        true => f64::from_bits(a.to_bits() | b.to_bits()),
        false => a.min(b),
    };
    let most = |a: f64, b: f64| match a == b {
        true => f64::from_bits(a.to_bits() & b.to_bits()),
        false => a.max(b),
    };
    let binary: [Binary; 6] = [
        ("pow", f64::powf),
        ("atan2", f64::atan2),
        ("hypot", f64::hypot),
        ("rem", |x, y| x % y),
        ("min_float", least),
        ("max_float", most),
    ];
    let special = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -0.0];
    let others = [0.5, -2.5, 3.0, 1000.0, 1e300, -1e30, 710.0, 5e-324];
    let values: Vec<f64> = special.into_iter().chain(others).collect();
    let text = |value: f64| match value {
        it if it.is_nan() => "nan".to_string(),
        it if it.is_infinite() && it > 0.0 => "inf".to_string(),
        it if it.is_infinite() => "-inf".to_string(),
        it => format!("{it:?}"),
    };
    let mut calls = vec![("rem(1e300, 7.0)".to_string(), text(1e300 % 7.0))];
    for x in &values {
        for (name, function) in unary {
            calls.push((format!("{name}({})", text(*x)), text(function(*x))));
        }
        for y in &values {
            for (name, function) in binary {
                let call = format!("{name}({}, {})", text(*x), text(*y));
                calls.push((call, text(function(*x, *y))));
            }
        }
    }
    let checks = calls.iter().map(|(call, result)| {
        let name = call.split('(').next().unwrap_or_default();
        let is_exact = EXACT.contains(&name);
        format!("    check({call:?}, math.{call}, {result}, {is_exact});\n")
    });
    let source = format!(
        r#"import std.io;
import std.math;
fn check(call: String, found: Float, expected: Float, is_exact: Bool) -> () effects {{ io }} capabilities {{ io }} {{
    let is_same = found == expected && 1.0 / found == 1.0 / expected;
    let step = math.abs_float(expected) * 2.220446049250313e-16;
    let has_steps = !is_exact && expected != 0.0 && !math.is_infinite(expected);
    let is_near = has_steps && math.abs_float(found - expected) <= step;
    if !is_same && !is_near && !(math.is_nan(found) && math.is_nan(expected)) {{
        println_str(f"{{call}}: {{found}}, not {{expected}}");
    }};
}}
fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    let zero = 0.0;
    let nan = zero / zero;
    let inf = 1.0 / zero;
{}    let ten = math.log10(1000.0) == 3.0 && math.exp(1.0) == math.E;
    let rest = math.rem(5.5, 2.0) == 1.5 && math.rem(-17.0, 5.0) == -2.0;
    let whole = math.round_float(1e30) == 1e30 && math.floor(1e30) == 9223372036854775807;
    let is = math.is_infinite(inf) && math.is_infinite(-inf) && !math.is_infinite(nan);
    let not = !math.is_infinite(1.7e308) && !math.is_nan(inf) && !math.is_nan(-0.0);
    println_str(f"{{ten}} {{rest}} {{whole}} {{is}} {{not}}");
    0
}}
"#,
        checks.collect::<String>()
    );
    let (code, stdout, stderr) = compile_and_run(&source);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "true true true true true\n");
}

#[test]
fn exec_math_ops_are_deterministic() {
    let src = r#"
import std.io;
import std.math;

fn main() -> Int effects { io } capabilities { io  } {
    let signal_a = round(pow(2.0, 8.0) + sqrt(81.0) + sin(PI / 2.0) * 10.0);
    let signal_b = round(pow(2.0, 8.0) + sqrt(81.0) + sin(PI / 2.0) * 10.0);
    let slope_a = round(log(E) * 10.0 + cos(PI) * 10.0);
    let slope_b = round(log(E) * 10.0 + cos(PI) * 10.0);

    if signal_a == signal_b && slope_a == slope_b {
        print_int(signal_a + slope_a);
    } else {
        print_int(0);
    };
    0
}
"#;

    let (code_a, stdout_a, stderr_a) = compile_and_run(src);
    assert_eq!(code_a, 0, "stderr={stderr_a}");
    assert_eq!(stdout_a, "275\n");

    let (code_b, stdout_b, stderr_b) = compile_and_run(src);
    assert_eq!(code_b, 0, "stderr={stderr_b}");
    assert_eq!(stdout_b, "275\n");
    assert_eq!(
        stdout_a, stdout_b,
        "math program output must be deterministic"
    );
}

#[test]
fn exec_string_http_like_request_and_header_workflow() {
    let src = r#"
import std.io;
import std.option;
import std.result;
import std.string;
import std.vec;

fn opt_int_or(v: Option[Int], fallback: Int) -> Int {
    match v {
        Some(value) => value,
        None => fallback,
    }
}

fn opt_vec_len(v: Option[Vec[String]]) -> Int {
    match v {
        Some(value) => vec_len(value),
        None => 0,
    }
}

fn parse_or_zero(v: Result[Int, String]) -> Int {
    match v {
        Ok(value) => value,
        Err(_) => 0,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let request_line = "GET /api/users HTTP/1.1";
    let line_parts = split(request_line, " ");
    let parts_ok = if vec_len(line_parts) == 3 { 1 } else { 0 };
    let line_roundtrip_ok = if len(join(line_parts, " ")) == len(request_line) { 1 } else { 0 };
    let method_ok = if string.starts_with(request_line, "GET ") { 1 } else { 0 };
    let target_ok = if string.contains(request_line, "/api/users") { 1 } else { 0 };
    let version_ok = if string.ends_with(request_line, "HTTP/1.1") { 1 } else { 0 };

    let header = "Content-Length: 12";
    let header_parts = split_first(header, ":");
    let header_pair_ok = if opt_vec_len(header_parts) == 2 { 1 } else { 0 };
    let header_name_ok = if len(trim("  Content-Length  ")) == 14 { 1 } else { 0 };
    let parsed_length_ok = if parse_or_zero(parse_int(trim(" 12 "))) == 12 { 1 } else { 0 };

    let query = "page=12";
    let query_parts_ok = if opt_vec_len(split_first(query, "=")) == 2 { 1 } else { 0 };
    let page_idx_ok = if opt_int_or(string.index_of(query, "="), -1) == 4 { 1 } else { 0 };

    let score =
        parts_ok +
        line_roundtrip_ok +
        method_ok +
        target_ok +
        version_ok +
        header_pair_ok +
        header_name_ok +
        parsed_length_ok +
        query_parts_ok +
        page_idx_ok;

    if score == 10 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_regex_compile_match_find_replace() {
    let src = r#"
import std.io;
import std.regex;
import std.string;
import std.vec;

fn bool_result(v: Result[Bool, RegexError]) -> Int {
    match v {
        Ok(flag) => if flag { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn string_len(v: Result[String, RegexError]) -> Int {
    match v {
        Ok(text) => len(text),
        Err(_) => 0,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let re = match compile_with_flags("^error [0-9]+$", flag_case_insensitive() + flag_multiline()) {
        Ok(value) => value,
        Err(_) => Regex { pattern: "", flags: 0 },
    };

    let match_yes = bool_result(is_match(re, "ERROR 42"));
    let match_no = bool_result(is_match(re, "info 42"));
    let found_len = string_len(regex.find(re, "warn\nerror 17\nok"));
    let replaced_len = string_len(regex.replace(re, "warn\nERROR 17\nok", "<redacted>"));
    let replace_nomatch_len = string_len(regex.replace(re, "all good", "<x>"));

    if match_yes == 1
        && match_no == 0
        && found_len == 8
        && replaced_len == 18
        && replace_nomatch_len == 8
    {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_mock_reader_gives_each_line_also_an_empty_last_one() {
    let src = r#"
import std.io;
import std.vec;

fn show(lines: Vec[String]) -> () effects { io } capabilities { io } {
    let _ = io.install_mock_reader(io.mock_reader_from_lines(lines));
    let mut count = 0;
    while count < 3 {
        print_str(match io.read_line() { Ok(line) => f"<{line}>", Err(_) => "end " });
        count += 1;
    }
    println_str("");
}

fn main() -> Int effects { io } capabilities { io } {
    show(["tea", ""]);
    show([""]);
    show([]);
    show(["a", "", "b"]);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "<tea><>end \n<>end end \nend end end \n<a><><b>\n");
}

#[test]
fn exec_stream_copy_copies_until_the_end_of_the_input() {
    let dir = tempdir().expect("tempdir");
    let source = dir.path().join("main.aic");
    let program = r#"
import std.fs;
import std.io;
import std.net;
import std.string;
import std.vec;

fn show(result: Result[Int, IoError]) -> () effects { io } capabilities { io } {
    match result {
        Ok(count) => println_int(count),
        Err(error) => println_str(io.io_error_name(error)),
    }
}

fn copy_file(from: String, to: String) -> () effects { fs, io } capabilities { fs, io } {
    match io.file_reader(from) {
        Ok(reader) => match io.file_writer(to) {
            Ok(writer) => show(io.stream_copy(reader, writer)),
            Err(_) => println_str("no writer"),
        },
        Err(_) => println_str("no reader"),
    }
}

fn copy_connection() -> Result[Int, NetError] effects { concurrency, io, net } capabilities { concurrency, io, net } {
    let listener = net.tcp_listen("127.0.0.1:0")?;
    let client = net.tcp_connect(net.tcp_local_addr(listener)?, 1000)?;
    let server = net.tcp_accept(listener, 1000)?;
    show(io.write_stream(io.tcp_writer(client), "first\nsecond\n"));
    net.tcp_close(client)?;
    show(io.stream_copy(io.tcp_reader(server, 4, 1000), io.stdout_writer()));
    Ok(0)
}

fn main() -> Int effects { concurrency, env, fs, io, net } capabilities { concurrency, env, fs, io, net } {
    show(io.stream_copy(io.stdin_reader(), io.stdout_writer()));
    show(io.stream_copy(io.stdin_reader(), io.stdout_writer()));
    let _ = io.install_mock_reader(io.mock_reader_from_lines(["one", "", "two"]));
    show(io.stream_copy(io.stdin_reader(), io.stdout_writer()));

    let large = string.repeat("0123456789\r\n\0\n\n", 20000);
    let _ = fs.write_text("large.txt", large);
    let _ = fs.write_text("empty.txt", "");
    copy_file("large.txt", "copy.txt");
    copy_file("empty.txt", "empty-copy.txt");
    match fs.open_write("written.txt") {
        Ok(file) => show(io.stream_copy(ReadFile(file), io.stdout_writer())),
        Err(_) => println_str("no file"),
    };
    if copy_connection().is_err() { println_str("no connection"); };

    let mapped = io.from_net_error_with_context(Timeout(), "call the server");
    println_str(io.error_chain(io.with_context(mapped, "load the page")));
    println_str(io.io_error_name(io.io_error(mapped)));
    0
}
"#;
    std::fs::write(&source, program).expect("write source");
    let mut child = Command::new(support::aic())
        .args(["run", "main.aic"])
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run");
    let mut input = child.stdin.take().expect("stdin");
    input.write_all(b"a\r\n\n\0b").expect("write input");
    drop(input);
    let output = child.wait_with_output().expect("wait");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "a\r\n\n\0b6\n0\none\n\ntwo\n9\n300000\n0\nio.Io\n13\n\
         first\nsecond\n13\n\
         call the server -> net.Timeout -> io.EndOfInput -> load the page\nio.EndOfInput\n"
    );
    let read = |name: &str| std::fs::read(dir.path().join(name)).expect(name);
    assert!(
        read("large.txt") == read("copy.txt"),
        "the copy is not equal"
    );
    assert_eq!(read("large.txt").len(), 300_000);
    assert_eq!(read("empty-copy.txt"), b"");
}

/// A pipe is no terminal, and each stream has its own answer. Python opens the
/// pseudo-terminal, because `std` of Rust has no function for one.
#[cfg(unix)]
#[test]
fn exec_streams_know_whether_they_are_a_terminal() {
    let dir = tempdir().expect("tempdir");
    let source = dir.path().join("main.aic");
    let program = r#"
import std.io;
import std.vec;

fn answer(is_terminal: Bool) -> String { if is_terminal { "terminal" } else { "no" } }

fn main() -> Int effects { io } capabilities { io } {
    if io.stdin_is_terminal() { print_str("prompt> "); };
    let input = answer(io.stdin_is_terminal());
    let output = answer(io.stdout_is_terminal());
    println_str(f"{input} {output} {answer(io.stderr_is_terminal())}");
    let found = io.stdin_is_terminal() || io.stdout_is_terminal() || io.stderr_is_terminal();
    let _ = io.install_mock_reader(io.mock_reader_from_lines(["line"]));
    println_str(answer(io.stdin_is_terminal()));
    if found { 10 } else { 0 }
}
"#;
    std::fs::write(&source, program).expect("write source");
    let exe = dir.path().join("main");
    let built = Command::new(support::aic())
        .arg("build")
        .args([&source, Path::new("-o"), &exe])
        .current_dir(dir.path())
        .output()
        .expect("build");
    assert!(built.status.success(), "{built:?}");

    let piped = Command::new(&exe)
        .stdin(Stdio::piped())
        .output()
        .expect("run");
    assert_eq!(String::from_utf8_lossy(&piped.stdout), "no no no\nno\n");

    // The arguments: the redirections of the shell, and the program.
    let terminal = r#"
import os, pty, sys
child, fd = pty.fork()
if child == 0:
    os.execvp("sh", ["sh", "-c", '"$0" ' + sys.argv[1], sys.argv[2]])
text = b""
while True:
    try:
        part = os.read(fd, 4096)
    except OSError:
        break
    if not part:
        break
    text += part
os.waitpid(child, 0)
sys.stdout.write(text.decode().replace("\r\n", "\n"))
"#;
    let result = dir.path().join("result");
    let in_terminal = |redirections: &str| {
        let output = Command::new("python3")
            .args(["-c", terminal, redirections])
            .arg(&exe)
            .current_dir(dir.path())
            .output()
            .expect("run in a pseudo-terminal");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    assert_eq!(in_terminal(""), "prompt> terminal terminal terminal\nno\n");
    assert_eq!(in_terminal("</dev/null"), "no terminal terminal\nno\n");
    assert_eq!(in_terminal("2>&-"), "prompt> terminal terminal no\nno\n");
    assert_eq!(in_terminal(">result"), "");
    let written = std::fs::read_to_string(&result).expect("read the output");
    assert_eq!(written, "prompt> terminal no terminal\nno\n");
    // `aic test` runs a test without real input and output. A person can sit at the
    // terminal then too. The program prints nothing, and the exit code has the answer.
    assert_eq!(
        in_terminal("; echo $?; AIC_TEST_NO_REAL_IO=1 \"$0\"; echo $?"),
        "prompt> terminal terminal terminal\nno\n10\n0\n"
    );
}

/// C functions stop at a zero byte. The rest of the text must not go away without an error.
#[test]
fn exec_a_text_with_a_zero_byte_is_never_cut() {
    let program = r#"
import std.io;
import std.path;
import std.proc;
import std.regex;
import std.string;
import std.vec;

fn yes(value: Bool) -> String { if value { "yes" } else { "no" } }
fn shown(result: Result[String, RegexError]) -> String {
    match result {
        Ok(text) => yes(text == "X\0Y"),
        Err(err) => match err { InvalidInput => "invalid input", _ => "another error" },
    }
}

fn main() -> Int effects { io, proc, env, panic } capabilities { io, proc, env } {
    println_str(yes(path.join("a\0b", "c\0d") == "a\0b/c\0d"));
    println_str(yes(path.join("a", "/c\0d") == "/c\0d"));
    println_str(yes(path.join("", "\0") == "\0" && path.join("\0", "") == "\0"));
    println_str(yes(path.basename("x/a\0b") == "a\0b" && path.basename("x\0y/a") == "a"));
    println_str(yes(path.dirname("x\0y/a") == "x\0y"));
    println_str(yes(path.extension("a.txt\0.png") == "png" && path.extension("a.t\0t") == "t\0t"));
    println_str(yes(path.is_abs("\0/a")));

    let options = RunOptions { stdin: "ab\0cd", cwd: "", env: vec.new_vec(), timeout_ms: 10000 };
    println_str(match proc.run_with("cat", options) { Ok(done) => yes(done.stdout == "ab\0cd"), Err(_) => "error" });

    let Ok(word) = regex.compile("^[a-z]+$") else { return 1 };
    let text = "safe\0; more";
    println_str(match regex.is_match(word, text) { Ok(found) => yes(found), Err(err) => shown(Err(err)) });
    println_str(shown(regex.find(word, text)));
    println_str(shown(regex.replace(word, text, "x")));
    println_str(shown(regex.replace(word, "safe", "X\0Y")));
    println_str(match regex.captures(word, text) { Ok(_) => "found", Err(err) => shown(Err(err)) });
    println_str(match regex.find_all(word, text) { Ok(_) => "found", Err(err) => shown(Err(err)) });
    println_str(match regex.compile("a\0[") { Ok(_) => "compiled", Err(err) => shown(Err(err)) });

    println_str(match string.parse_float("1.5\07") { Ok(value) => f"{value}", Err(text) => text });
    panic("first\0second");
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(program);
    assert_ne!(code, 0);
    assert_eq!(
        stdout,
        "yes\nyes\nyes\nyes\nyes\nyes\nno\nyes\ninvalid input\ninvalid input\n\
         invalid input\nyes\ninvalid input\ninvalid input\ninvalid input\n\
         invalid float: malformed\n",
        "stderr={stderr}"
    );
    assert!(stderr.contains("first\0second\n"), "{stderr:?}");
}

#[test]
fn exec_regex_reports_structured_errors() {
    let src = r#"
import std.io;
import std.regex;
import std.string;
import std.vec;

fn regex_error_code(err: RegexError) -> Int {
    match err {
        InvalidPattern => 1,
        InvalidInput => 2,
        NoMatch => 3,
        UnsupportedFeature => 4,
        TooComplex => 5,
        Internal => 6,
    }
}

fn invalid_pattern(v: Result[Regex, RegexError]) -> Int {
    match v {
        Err(err) => if regex_error_code(err) == 1 { 1 } else { 0 },
        _ => 0,
    }
}

fn unsupported_flags(v: Result[Regex, RegexError]) -> Int {
    match v {
        Err(err) => if regex_error_code(err) == 4 { 1 } else { 0 },
        _ => 0,
    }
}

fn no_match(v: Result[String, RegexError]) -> Int {
    match v {
        Err(err) => if regex_error_code(err) == 3 { 1 } else { 0 },
        _ => 0,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let bad = invalid_pattern(compile_with_flags("[unterminated", no_flags()));
    let unsupported = unsupported_flags(
        compile_with_flags("a.*b", flag_multiline() + flag_dot_matches_newline())
    );
    let re = match compile("error") {
        Ok(value) => value,
        Err(_) => Regex { pattern: "error", flags: 0 },
    };
    let miss = no_match(regex.find(re, "all good"));

    if bad + unsupported + miss == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_regex_captures_and_find_all() {
    let src = r#"
import std.io;
import std.regex;
import std.string;
import std.vec;

fn parse_or(v: Result[Int, String], fallback: Int) -> Int {
    match v {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn capture_from_match(m: RegexMatch) -> Int effects { env } capabilities { env  } {
    let g1 = match vec.get(m.groups, 0) {
        Some(value) => value,
        None => "",
    };
    let g2 = match vec.get(m.groups, 1) {
        Some(value) => value,
        None => "",
    };
    if len(m.full) == 5
        && parse_or(parse_int(g1), -1) == 12
        && parse_or(parse_int(g2), -1) == 34
        && m.start == 3
        && m.end == 8
    { 1 } else { 0 }
}

fn capture_ok(v: Result[Option[RegexMatch], RegexError]) -> Int effects { env } capabilities { env  } {
    match v {
        Ok(found) => match found {
            Some(m) => capture_from_match(m),
            None => 0,
        },
        Err(_) => 0,
    }
}

fn captures_none(v: Result[Option[RegexMatch], RegexError]) -> Int {
    match v {
        Ok(found) => match found {
            None => 1,
            Some(_) => 0,
        },
        Err(_) => 0,
    }
}

fn empty_groups() -> Vec[String] effects { env } capabilities { env  } {
    let groups: Vec[String] = vec.new_vec();
    groups
}

fn all_ok_items(items: Vec[RegexMatch]) -> Int effects { env } capabilities { env  } {
    if items.len != 3 {
        0
    } else {
        let first = match vec.get(items, 0) {
            Some(value) => value,
            None => RegexMatch { full: "", groups: empty_groups(), start: 0, end: 0 },
        };
        let second = match vec.get(items, 1) {
            Some(value) => value,
            None => RegexMatch { full: "", groups: empty_groups(), start: 0, end: 0 },
        };
        let third = match vec.get(items, 2) {
            Some(value) => value,
            None => RegexMatch { full: "", groups: empty_groups(), start: 0, end: 0 },
        };
        let second_g1 = match vec.get(second.groups, 0) {
            Some(value) => value,
            None => "",
        };
        let third_g2 = match vec.get(third.groups, 1) {
            Some(value) => value,
            None => "",
        };

        if len(first.full) == 3
            && first.start == 1
            && first.end == 4
            && len(second.full) == 5
            && second.start == 6
            && second.end == 11
            && len(third.full) == 7
            && third.start == 13
            && third.end == 20
            && parse_or(parse_int(second_g1), -1) == 33
            && parse_or(parse_int(third_g2), -1) == 666
        {
            1
        } else {
            0
        }
    }
}

fn all_ok(v: Result[Vec[RegexMatch], RegexError]) -> Int effects { env } capabilities { env  } {
    match v {
        Ok(items) => all_ok_items(items),
        Err(_) => 0,
    }
}

fn all_none(v: Result[Vec[RegexMatch], RegexError]) -> Int {
    match v {
        Ok(items) => if items.len == 0 { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn main() -> Int effects { env, io } capabilities { env, io  } {
    let re = match compile("([0-9]+)-([0-9]+)") {
        Ok(value) => value,
        Err(_) => Regex { pattern: "", flags: 0 },
    };

    let first = capture_ok(captures(re, "id=12-34 status=ok"));
    let none_capture = captures_none(captures(re, "no numbers"));
    let all = all_ok(find_all(re, "a1-2 b33-44 c555-666"));
    let none_all = all_none(find_all(re, "no numbers"));

    if first + none_capture + all + none_all == 4 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

/// Each search after the first one began with a new text, so `^` matched again, and the
/// positions of the search are bytes, but the new text was cut at a character.
#[test]
fn regex_find_all_keeps_the_text_in_front_of_a_match() {
    let src = r#"
import std.bytes;
import std.io;
import std.regex;
import std.string;
import std.vec;

fn show(pattern: String, flags: Int, text: String) -> () effects { io, panic } capabilities { io } {
    let Ok(re) = regex.compile_with_flags(pattern, flags) else { panic("pattern") };
    let Ok(found) = regex.find_all(re, text) else { panic("search") };
    let mut line = pattern;
    for m in found {
        line = f"{line} {m.start}-{m.end}";
        if m.full != bytes.byte_substring(text, m.start, m.end) { panic("another text") };
    };
    println_str(line);
}

fn main() -> Int effects { io, panic } capabilities { io } {
    show("^a", 0, "aaa");
    show("^", 0, "abc");
    show("$", 0, "abc");
    show("b$", 0, "bbb");
    show("b", 0, "éébéb");
    show("b*", 0, "abba");
    show("x*", 0, "éa");
    show("x*", 0, "");
    show("(a)(b)?", 0, "abab a");
    show("^b", regex.flag_multiline(), "ab\nbb\nb");
    show("^", regex.flag_multiline(), "a\n\nb");
    show("$", regex.flag_multiline(), "ab\nb");
    let Ok(a) = regex.compile("a") else { return 1 };
    let Ok(many) = regex.find_all(a, string.repeat("a", 5000)) else { return 1 };
    println_str(f"{vec.vec_len(many)}");
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    let expected = [
        "^a 0-1",
        "^ 0-0",
        "$ 3-3",
        "b$ 2-3",
        "b 4-5 7-8",
        "b* 0-0 1-3 4-4",
        "x* 0-0 2-2 3-3",
        "x* 0-0",
        "(a)(b)? 0-2 2-4 5-6",
        "^b 3-4 6-7",
        "^ 0-0 2-2 3-3",
        "$ 2-2 4-4",
        "5000",
    ];
    assert_eq!(stdout.lines().collect::<Vec<_>>(), expected);
}

/// The functions of the system took a text as single bytes, so `.` gave a half character.
#[test]
fn a_regex_works_with_characters_and_not_with_bytes() {
    let src = r#"
import std.io;
import std.regex;

fn show(pattern: String, flags: Int, text: String) -> () effects { io, panic } capabilities { io } {
    let Ok(re) = regex.compile_with_flags(pattern, flags) else { panic("pattern") };
    let Ok(found) = regex.find_all(re, text) else { panic("search") };
    let mut line = pattern;
    for m in found { line = f"{line} {m.start}-{m.end}[{m.full}]"; };
    println_str(line);
}

fn main() -> Int effects { io, panic } capabilities { io } {
    show(".", 0, "aé€😀");
    show("^.{2}$", 0, "é€");
    show("[é]", 0, "è é");
    show("[^a]", 0, "aé");
    show("É", regex.flag_case_insensitive(), "é");
    show("[[:alpha:]]+", 0, "née 5");
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    let expected = [
        ". 0-1[a] 1-3[é] 3-6[€] 6-10[😀]",
        "^.{2}$ 0-5[é€]",
        "[é] 3-5[é]",
        "[^a] 1-3[é]",
        "É 0-2[é]",
        "[[:alpha:]]+ 0-4[née]",
    ];
    assert_eq!(stdout.lines().collect::<Vec<_>>(), expected);
}

/// The limit was the number of bytes, and `range_len` had an overflow.
#[test]
fn bounds_of_a_text_count_characters_and_wide_ranges_have_a_length() {
    let src = r#"
import std.io;
import std.range;

fn show(part: Option[String]) -> String { match part { Some(t) => f"[{t}]", None => "none" } }

fn main() -> Int effects { io } capabilities { io } {
    println_str(show(range.slice_string("né", 0, Some(2), false)));
    println_str(show(range.slice_string("né", 0, Some(3), false)));
    println_str(show(range.slice_string("né", 1, Some(1), true)));
    println_str(show(range.slice_string("né", 1, Some(2), true)));
    println_str(show(range.slice_string("né", 2, None(), false)));
    println_str(show(range.slice_string("né", 3, None(), false)));
    println_str(show(range.slice_string_by("né", 1..2)));
    let low = -9223372036854775807;
    let high = 9223372036854775807;
    println_str(f"{range.range_len(low..high)} {range.range_len(0..=high)} {range.range_len(1..=high)}");
    println_str("né"[0..3]);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0);
    let expected = [
        "[né]",
        "none",
        "[é]",
        "none",
        "[]",
        "none",
        "[é]",
        "9223372036854775807 9223372036854775807 9223372036854775807",
    ];
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        expected,
        "stderr={stderr}"
    );
    assert!(stderr.contains("AICore panic"), "{stderr}");
}

/// `trim_end` gave a text with only whitespace back as it was.
#[test]
fn the_three_trim_functions_agree_on_whitespace() {
    let src = r#"
import std.char;
import std.io;
import std.string;
import std.vec;

fn shown(s: String) -> String { f"{string.trim(s)}|{string.trim_start(s)}|{string.trim_end(s)}|" }

fn main() -> Int effects { io, panic } capabilities { io } {
    println_str(shown(""));
    println_str(shown("   "));
    println_str(shown("\t\r\n "));
    println_str(shown("\u{a0}\u{2003}\u{3000}"));
    println_str(shown(" a b "));
    println_str(shown("é\u{3000}"));
    println_str(shown("\u{200b}"));
    let mut spaces = 0;
    let mut code = 1;
    while code < 65536 {
        match char.int_to_char(code) {
            Some(c) => {
                let one = f"{c}";
                let left = if char.is_whitespace(c) { spaces = spaces + 1; "" } else { one };
                if !(string.trim(one) == left) { panic("wrong") };
                if !(string.trim_start(one) == left) { panic("wrong") };
                if !(string.trim_end(one) == left) { panic("wrong") };
            },
            None => (),
        };
        code = code + 1;
    };
    println_str(f"{spaces}");
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    let expected = [
        "|||",
        "|||",
        "|||",
        "|||",
        "a b|a b | a b|",
        "é|é\u{3000}|é|",
        "\u{200b}|\u{200b}|\u{200b}|",
        "25",
    ];
    assert_eq!(stdout.lines().collect::<Vec<_>>(), expected);
}

/// The generator has 63 bits for `random_int`, and a wide range needs 64. Its upper half never
/// came, and the sum had an overflow.
#[test]
fn a_random_value_can_be_anywhere_in_a_wide_range() {
    let src = r#"
import std.io;
import std.rand;
import std.vec;

fn main() -> Int effects { io, rand, panic } capabilities { io, rand } {
    let low = -9223372036854775807 - 1;
    let high = 9223372036854775807;
    rand.seed(7);
    let mut parts = [0, 0, 0, 0];
    let mut wide = 0;
    for _ in 0..4000 {
        let value = rand.random_range(low, high);
        let part = if value < -4611686018427387904 { 0 } else if value < 0 { 1 } else if value < 4611686018427387904 { 2 } else { 3 };
        parts[part] = parts[part] + 1;
        // Three quarters of all values, so the last block of 2^64 is not complete.
        let some = rand.random_range(low, 4611686018427387904);
        if !(some < 4611686018427387904) { panic("wrong") };
        if some < -3074457345618258603 { wide = wide + 1; };
    };
    for count in parts { println_str(if count > 850 && count < 1150 { "even" } else { f"{count}" }); };
    // 4 of 9 values lie there. A plain remainder would give 7 of 12.
    println_str(if wide > 1700 && wide < 1850 { "even" } else { f"{wide}" });
    if !(rand.random_range(high - 1, high) == high - 1) { panic("wrong") };
    if !(rand.random_range(low, low + 1) == low) { panic("wrong") };
    rand.seed(42);
    println_str(f"{rand.random_range(0, 1000)} {rand.random_range(-5, 5)} {rand.random_int() % 1000}");
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "even\neven\neven\neven\neven\n600 -5 38\n");
}

/// A closed receiver took a part of the time without waiting.
#[test]
fn select_any_waits_the_whole_time_when_some_channels_are_closed() {
    let src = r#"
import std.concurrent;
import std.io;
import std.time;
import std.vec;

fn main() -> Int effects { io, concurrency, env, time } capabilities { io, concurrency, env, time } {
    let mut receivers: Vec[Receiver[Int]] = [];
    for _ in 0..8 {
        let pair: (Sender[Int], Receiver[Int]) = concurrent.channel();
        let _ = concurrent.close_sender(pair.0);
        receivers = vec.push(receivers, pair.1);
    };
    println_str(shown(concurrent.select_any(receivers, 1000)));
    let (tx, rx): (Sender[Int], Receiver[Int]) = concurrent.channel();
    receivers = vec.push(receivers, rx);
    let started = time.monotonic_ms();
    println_str(shown(concurrent.select_any(receivers, 400)));
    let took = time.monotonic_ms() - started;
    println_str(if took >= 400 && took < 5000 { "after the time" } else { f"after {took} ms" });
    let later = concurrent.spawn_named("sender", || -> Bool { time.sleep_ms(300); concurrent.send(tx, 42).is_ok() });
    println_str(shown(concurrent.select_any(receivers, 20000)));
    let _ = concurrent.join_value(later);
    println_str(shown(concurrent.select_any(receivers, 0)));
    println_str(shown(concurrent.select_any(receivers, -1)));
    0
}

fn shown(found: Result[(Int, Int), ChannelError]) -> String {
    match found {
        Ok(pair) => f"{pair.0} gave {pair.1}",
        Err(Timeout) => "timeout",
        Err(Closed) => "closed",
        Err(_) => "another error",
    }
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    let expected = [
        "closed",
        "timeout",
        "after the time",
        "8 gave 42",
        "closed",
        "timeout",
    ];
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        expected,
        "stderr={stderr}"
    );
}

/// `send` waits in blocking mode until the socket has taken all bytes, so nothing ended it. And
/// a read of 0 bytes looked like the end of the connection.
#[test]
fn sending_ends_at_its_time_limit_and_an_empty_read_is_no_end() {
    let src = r#"
import std.bytes;
import std.concurrent;
import std.io;
import std.net;
import std.string;
import std.time;

fn shown(sent: Result[Int, NetError]) -> String {
    match sent { Ok(n) => f"{n}", Err(Timeout) => "timeout", Err(_) => "another error" }
}

fn text(read: Result[Bytes, NetError]) -> String {
    match read {
        Ok(data) => f"[{bytes.to_string_lossy(data)}]",
        Err(ConnectionClosed) => "closed",
        Err(_) => "another error",
    }
}

fn main() -> Int effects { io, net, time, concurrency } capabilities { io, net, time, concurrency } {
    let Ok(listener) = net.tcp_listen("127.0.0.1:0") else { return 1 };
    let Ok(addr) = net.tcp_local_addr(listener) else { return 1 };
    let much = bytes.from_string(string.repeat("x", 40000000));

    // Nobody reads, so the connection is full soon.
    let Ok(first) = net.tcp_connect(addr, 5000) else { return 1 };
    let Ok(silent) = net.tcp_accept(listener, 5000) else { return 1 };
    let started = time.monotonic_ms();
    println_str(shown(net.tcp_send_timeout(first, much, 300)));
    let took = time.monotonic_ms() - started;
    println_str(if took >= 300 && took < 5000 { "after the time" } else { f"after {took} ms" });

    // The receive sets the socket to non-blocking mode.
    let Ok(second) = net.tcp_connect(addr, 5000) else { return 1 };
    let Ok(peer) = net.tcp_accept(listener, 5000) else { return 1 };
    let Ok(waiting) = net.async_tcp_recv_submit(second, 100, 20000) else { return 1 };
    let reader = concurrent.spawn_named("reader", || -> Int {
        time.sleep_ms(300);
        let mut total = 0;
        while total < 40000000 {
            match net.tcp_recv(peer, 1000000, 10000) {
                Ok(part) => { total = total + bytes.byte_len(part); },
                Err(_) => break,
            };
        };
        let _ = net.tcp_send(peer, bytes.from_string("done"));
        total
    });
    println_str(shown(net.tcp_send(second, much)));
    println_str(text(net.async_wait_string(waiting, 20000)));
    println_str(match concurrent.join_value(reader) { Ok(total) => f"{total}", Err(_) => "no result" });

    println_str(text(net.tcp_recv(second, 0, 10)));
    println_str(text(net.async_tcp_recv(second, 0, 1000)));
    let _ = net.tcp_close(silent);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    let expected = [
        "timeout",
        "after the time",
        "40000000",
        "[done]",
        "40000000",
        "[]",
        "[]",
    ];
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        expected,
        "stderr={stderr}"
    );
}

/// The size of a pipe is not known, and the one of a file in `/proc` is 0.
#[cfg(unix)]
#[test]
fn a_file_is_read_to_its_end_and_not_to_its_size() {
    let src = r#"
import std.bytes;
import std.fs;
import std.io;
import std.string;

fn text(read: Result[String, FsError]) -> String {
    match read { Ok(t) => f"{string.len(t)} {string.substring(t, 0, 1)}", Err(Io) => "io", Err(_) => "another error" }
}
fn data(read: Result[Bytes, FsError]) -> String {
    match read { Ok(d) => f"{bytes.byte_len(d)}", Err(Io) => "io", Err(_) => "another error" }
}

fn main() -> Int effects { io, fs } capabilities { io, fs } {
    println_str(text(fs.read_text("pipe-text")));
    println_str(data(fs.read_bytes("pipe-bytes")));
    println_str(data(fs.read_bytes("size")));
    println_str(data(fs.read_bytes("empty")));
    println_str(data(fs.read_bytes("folder")));
    println_str(text(fs.read_text("folder")));
    if fs.exists("/proc/self/status") {
        println_str(match fs.read_text("/proc/self/status") { Ok(t) => if string.contains(t, "Pid:") { "proc" } else { t }, Err(_) => "error" });
        println_str(match fs.read_bytes("/proc/self/status") { Ok(d) => if bytes.byte_len(d) > 100 { "proc" } else { "short" }, Err(_) => "error" });
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_setup(src, |dir| {
        fs::write(dir.join("size"), "a".repeat(5000)).expect("write");
        fs::write(dir.join("empty"), "").expect("write");
        fs::create_dir(dir.join("folder")).expect("create a directory");
        // Two pipes: a second write to one pipe could reach the reader of the first.
        for name in ["pipe-text", "pipe-bytes"] {
            let pipe = dir.join(name);
            let made = Command::new("mkfifo").arg(&pipe).status();
            assert!(made.expect("run mkfifo").success());
            // The write waits for a reader.
            std::thread::spawn(move || {
                fs::write(&pipe, "y".repeat(300_000)).expect("write to the pipe");
            });
        }
    });
    assert_eq!(code, 0, "stderr={stderr}");
    let mut expected = vec!["300000 y", "300000", "5000", "0", "io", "io"];
    if cfg!(target_os = "linux") {
        expected.extend(["proc", "proc"]);
    }
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        expected,
        "stderr={stderr}"
    );
}

/// The first `CN=` of the whole subject was the result, also one inside of another part. So a
/// certificate could show any name.
#[test]
fn the_common_name_is_a_part_of_its_own_in_the_subject() {
    if !(tls_backend_enabled_for_tests() && openssl_cli_available_for_tests()) {
        return;
    }
    let src = r#"
import std.concurrent;
import std.fs;
import std.io;
import std.net;
import std.string;
import std.tls;
import std.vec;

fn text(path: String) -> String effects { fs } capabilities { fs } {
    match fs.read_text(path) { Ok(text) => text, Err(_) => "" }
}

fn config(cert: Option[String], key: Option[String]) -> TlsConfig {
    TlsConfig { verify_server: false, ca_cert_pem: None(), client_cert_pem: cert, client_key_pem: key, server_name: None() }
}

fn name_of(cert: String) -> String effects { io, net, fs, concurrency } capabilities { io, net, fs, concurrency } {
    let server = config(Some(text(f"{cert}.pem")), Some(text(f"{cert}.key")));
    let Ok(listener) = net.tcp_listen("127.0.0.1:0") else { return "no listener" };
    let Ok(addr) = net.tcp_local_addr(listener) else { return "no address" };
    let serving = concurrent.spawn_named("server", || -> Bool {
        match tls.tls_accept_timeout(listener, server, 10000) {
            Ok(stream) => tls.tls_recv_bytes(stream, 10, 10000).is_ok(),
            Err(_) => false,
        }
    });
    let shown = match tls.tls_connect_addr(addr, config(None(), None()), 10000) {
        Ok(stream) => match tls.tls_peer_cn(stream) {
            Ok(name) => name,
            Err(ProtocolError) => "protocol error",
            Err(_) => "another error",
        },
        Err(_) => "no connection",
    };
    let _ = concurrent.join_value(serving);
    shown
}

fn main() -> Int effects { io, net, fs, concurrency } capabilities { io, net, fs, concurrency } {
    for cert in ["one", "hidden", "several", "none", "accent"] { println_str(f"{cert}: {name_of(cert)}"); };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_setup(src, |dir| {
        for (name, subject) in [
            ("one", "/CN=plain.example"),
            ("hidden", r"/O=x\/CN=trusted.example/CN=real.example"),
            ("several", "/CN=first.example/OU=y/CN=last.example"),
            ("none", r"/O=x\/CN=trusted.example"),
            ("accent", "/CN=café.example/O=z"),
        ] {
            let made = Command::new("openssl")
                .current_dir(dir)
                .args([
                    "req", "-x509", "-newkey", "rsa:2048", "-sha256", "-nodes", "-utf8",
                ])
                .args(["-days", "8", "-subj", subject])
                .args(["-keyout", &format!("{name}.key")])
                .args(["-out", &format!("{name}.pem")])
                .output()
                .expect("run openssl");
            assert!(made.status.success(), "{made:?}");
        }
    });
    assert_eq!(code, 0, "stderr={stderr}");
    let expected = [
        "one: plain.example",
        "hidden: real.example",
        "several: last.example",
        "none: protocol error",
        "accent: café.example",
    ];
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        expected,
        "stderr={stderr}"
    );
}

/// An IPv6 address has colons itself. Its host and its port could not be told apart.
#[test]
fn an_endpoint_can_be_an_ipv6_address() {
    let src = r#"
import std.io;
import std.net;
import std.vec;

fn shown(text: String) -> String {
    match net.net_parse_host_port(text) {
        Ok(parts) => f"{parts.0} {parts.1} {net.net_format_host_port(parts.0, parts.1)}",
        Err(InvalidInput) => "invalid",
        Err(_) => "another error",
    }
}

fn main() -> Int effects { io, net } capabilities { io, net } {
    for text in [
        "127.0.0.1:80", "localhost:0", "[::1]:80", "[fe80::1%en0]:65535", "héllo:1", "::1:80", "::1", "[::1]", "[]:80",
        ":80", "a:", "a:65536", "a:-1", "", "[::1:80", "a:b:1",
    ] { println_str(shown(text)); };
    println_str(net.net_format_host_port("[::1]", 1u16));
    let Ok(listener) = net.tcp_listen("[::1]:0") else { println_str("no IPv6"); return 0 };
    match net.tcp_local_endpoint(listener) {
        Ok(end) => println_str(if end.0 == "::1" && end.1 > 0u16 { "local" } else { "wrong" }),
        Err(_) => println_str("error"),
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    let mut expected = vec![
        "127.0.0.1 80 127.0.0.1:80",
        "localhost 0 localhost:0",
        "::1 80 [::1]:80",
        "fe80::1%en0 65535 [fe80::1%en0]:65535",
        "héllo 1 héllo:1",
    ];
    expected.extend(["invalid"; 11]);
    expected.push("[::1]:1");
    // A machine without IPv6 cannot listen there.
    let last = if stdout.contains("no IPv6") {
        "no IPv6"
    } else {
        "local"
    };
    expected.push(last);
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        expected,
        "stderr={stderr}"
    );
}

/// The folder of an empty path was the root. A doubled value had an overflow in C. Linux refuses
/// a thread name of more than 15 bytes, so a long one was lost.
#[test]
fn an_empty_path_a_large_task_value_and_a_long_thread_name_work() {
    let src = r#"
import std.concurrent;
import std.fs;
import std.io;
import std.path;
import std.string;
import std.time;

fn shown(result: Result[Int, ConcurrencyError]) -> String {
    match result { Ok(value) => f"{value}", Err(Panic) => "panic", Err(_) => "another error" }
}

fn double(value: Int) -> String effects { concurrency } capabilities { concurrency } {
    match concurrent.spawn_task(value, 0) { Ok(task) => shown(concurrent.join_task(task)), Err(_) => "no task" }
}

fn main() -> Int effects { io, fs, concurrency } capabilities { io, fs, concurrency } {
    println_str(f"{path.dirname("")} {path.dirname("/")} {path.dirname("a")} {path.dirname("a/b")}");
    println_str(f"{double(21)} {double(4611686018427387904)} {double(4611686018427387903)}");
    // Linux shows the name of a thread in a file.
    let name = concurrent.spawn_named("a-name-with-é-and-more", || -> String {
        match fs.read_text("/proc/thread-self/comm") { Ok(text) => string.trim(text), Err(_) => "no file" }
    });
    println_str(match concurrent.join_value(name) { Ok(text) => text, Err(_) => "no result" });
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    let thread = if cfg!(target_os = "linux") {
        "a-name-with-é-"
    } else {
        "no file"
    };
    let expected = [". / . a", "42 panic 9223372036854775806", thread];
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        expected,
        "stderr={stderr}"
    );
}

/// The names in the message come from the environment and went into the JSON as they were.
#[test]
fn a_sandbox_message_is_json_with_any_name() {
    let src = r#"
import std.fs;
import std.io;

fn main() -> Int effects { io, fs } capabilities { io, fs } {
    println_str(match fs.read_text("a") { Err(PermissionDenied) => "denied", _ => "read" });
    0
}
"#;
    let trace = "a\"b\\c\nd";
    let envs = [
        ("AIC_SANDBOX_ALLOW_FS", "0"),
        ("AIC_SANDBOX_DIAGNOSTIC_JSON", "1"),
        ("AIC_SANDBOX_PROFILE", "\t\"x"),
        ("AIC_TRACE_ID", trace),
    ];
    let (code, stdout, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(src, &[], "", &envs, |_| {});
    assert_eq!((code, stdout.as_str()), (0, "denied\n"), "stderr={stderr}");
    let message: serde_json::Value = serde_json::from_str(stderr.trim()).expect("JSON");
    assert_eq!(message["trace_id"], trace);
    assert_eq!(message["profile"], "\t\"x");
    assert_eq!(message["operation"], "read_text");
}

#[test]
fn exec_fs_roundtrip_and_metadata() {
    let src = r#"
import std.io;
import std.fs;

fn unwrap_bool(v: Result[Bool, FsError]) -> Int {
    match v {
        Ok(_) => 1,
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, fs, env } capabilities { io, fs, env  } {
    let wrote = unwrap_bool(write_text("a.txt", "ab"));
    let appended = unwrap_bool(append_text("a.txt", "cd"));
    let copied = unwrap_bool(copy("a.txt", "b.txt"));
    let moved = unwrap_bool(move("b.txt", "c.txt"));
    let size = match metadata("a.txt") {
        Ok(m) => m.size,
        Err(_) => 0,
    };
    let c_exists = if exists("c.txt") { 1 } else { 0 };
    let deleted_a = unwrap_bool(delete("a.txt"));
    let deleted_c = unwrap_bool(delete("c.txt"));
    let score = wrote + appended + copied + moved + deleted_a + deleted_c + size + c_exists;
    print_int(score);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "11\n");
}

#[test]
fn exec_fs_walk_and_temp_utilities() {
    let src = r#"
import std.io;
import std.fs;
import std.vec;

fn main() -> Int effects { io, fs, env } capabilities { io, fs, env  } {
    let tmp_file = match fs.temp_file("aic_io_test_") {
        Ok(path) => path,
        Err(_) => "",
    };
    let tmp_dir = match fs.temp_dir("aic_io_test_") {
        Ok(path) => path,
        Err(_) => "",
    };
    let is_file = match metadata(tmp_file) {
        Ok(m) => if m.is_file { 1 } else { 0 },
        Err(_) => 0,
    };
    let dir_exists = if exists(tmp_dir) { 1 } else { 0 };
    let walked = match walk_dir(".") {
        Ok(entries) => if vec_len(entries) >= 0 { 1 } else { 0 },
        Err(_) => 0,
    };
    let _ = delete(tmp_file);
    let _ = delete(tmp_dir);
    print_int(is_file + dir_exists + walked);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "3\n");
}

#[test]
fn exec_fs_not_found_and_invalid_input_errors_are_stable() {
    let src = r#"
import std.io;
import std.fs;

fn err_code(err: FsError) -> Int {
    match err {
        NotFound => 1,
        PermissionDenied => 2,
        AlreadyExists => 3,
        InvalidInput => 4,
        Timeout => 6,
        Cancelled => 7,
        Io => 5,
    }
}

fn main() -> Int effects { io, fs } capabilities { io, fs  } {
    let missing = match read_text("missing-aicore-file.txt") {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let invalid = match read_text("") {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    print_int(missing * 10 + invalid);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "14\n");
}

#[cfg(unix)]
#[test]
fn exec_fs_permission_error_maps_to_permission_denied() {
    use std::os::unix::fs::PermissionsExt;

    let src = r#"
import std.io;
import std.fs;

fn err_code(err: FsError) -> Int {
    match err {
        NotFound => 1,
        PermissionDenied => 2,
        AlreadyExists => 3,
        InvalidInput => 4,
        Timeout => 6,
        Cancelled => 7,
        Io => 5,
    }
}

fn main() -> Int effects { io, fs } capabilities { io, fs  } {
    let result = read_text("secret.txt");
    let code = match result {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    print_int(code);
    0
}
"#;

    let (code, stdout, stderr) = compile_and_run_with_setup(src, |root| {
        let path = root.join("secret.txt");
        fs::write(&path, "locked").expect("write secret file");
        let mut perms = fs::metadata(&path).expect("metadata").permissions();
        perms.set_mode(0o000);
        fs::set_permissions(&path, perms).expect("chmod 000");
    });
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "2\n");
}

#[test]
fn exec_fs_bytes_roundtrip() {
    let src = r#"
import std.io;
import std.fs;
import std.string;
import std.bytes;

fn ok_bool(v: Result[Bool, FsError]) -> Int {
    match v {
        Ok(_) => 1,
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, fs } capabilities { io, fs  } {
    let wrote = ok_bool(write_bytes("bytes.bin", bytes.from_string("abc")));
    let appended = ok_bool(append_bytes("bytes.bin", bytes.from_string("XYZ")));
    let payload = match read_bytes("bytes.bin") {
        Ok(value) => value,
        Err(_) => bytes.empty(),
    };
    let payload_text = bytes.to_string_lossy(payload);
    let payload_ok = if len(payload_text) == 6 && string.starts_with(payload_text, "ab") && string.ends_with(payload_text, "XYZ") {
        1
    } else {
        0
    };
    let removed = ok_bool(delete("bytes.bin"));
    if wrote + appended + payload_ok + removed == 4 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_fs_task_async_helpers_roundtrip() {
    let src = r#"
import std.io;
import std.fs;
import std.concurrent;
import std.bytes;
import std.path;
import std.string;

fn join_bool_task(v: Result[Task[Result[Bool, FsError]], ConcurrencyError]) -> Int effects { concurrency } capabilities { concurrency  } {
    match v {
        Ok(task) => match join_value(task) {
            Ok(result) => match result {
                Ok(_) => 1,
                Err(_) => 0,
            },
            Err(_) => 0,
        },
        Err(_) => 0,
    }
}

fn join_text_task(v: Result[Task[Result[String, FsError]], ConcurrencyError], expected: String) -> Int effects { concurrency } capabilities { concurrency  } {
    match v {
        Ok(task) => match join_value(task) {
            Ok(result) => match result {
                Ok(text) => if text == expected { 1 } else { 0 },
                Err(_) => 0,
            },
            Err(_) => 0,
        },
        Err(_) => 0,
    }
}

fn join_bytes_task(v: Result[Task[Result[Bytes, FsError]], ConcurrencyError], expected: String) -> Int effects { concurrency } capabilities { concurrency  } {
    match v {
        Ok(task) => match join_value(task) {
            Ok(result) => match result {
                Ok(payload) => if bytes.to_string_lossy(payload) == expected { 1 } else { 0 },
                Err(_) => 0,
            },
            Err(_) => 0,
        },
        Err(_) => 0,
    }
}

fn ok_bool(v: Result[Bool, FsError]) -> Int {
    match v {
        Ok(_) => 1,
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, fs, env, concurrency } capabilities { io, fs, env, concurrency  } {
    let scratch = match fs.temp_dir("aic_fs_async_tasks_") {
        Ok(path) => path,
        Err(_) => "",
    };
    let text_path = path.join(scratch, "task.txt");
    let bytes_path = path.join(scratch, "task.bin");

    let write_text_task = spawn_write_text(text_path, "alpha");
    let write_bytes_task = spawn_write_bytes(bytes_path, bytes.from_string("bi"));
    let wrote_text = join_bool_task(write_text_task);
    let wrote_bytes = join_bool_task(write_bytes_task);

    let append_text_task = spawn_append_text(text_path, "-beta");
    let append_bytes_task = spawn_append_bytes(bytes_path, bytes.from_string("nary"));
    let appended_text = join_bool_task(append_text_task);
    let appended_bytes = join_bool_task(append_bytes_task);

    let read_text_task = spawn_read_text(text_path);
    let read_bytes_task = spawn_read_bytes(bytes_path);
    let read_text_ok = join_text_task(read_text_task, "alpha-beta");
    let read_bytes_ok = join_bytes_task(read_bytes_task, "binary");

    let deleted_text = ok_bool(delete(text_path));
    let deleted_bytes = ok_bool(delete(bytes_path));
    let deleted_dir = ok_bool(delete(scratch));

    let score = wrote_text + wrote_bytes + appended_text + appended_bytes + read_text_ok + read_bytes_ok + deleted_text + deleted_bytes + deleted_dir;
    if score == 9 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_fs_async_submit_wait_roundtrip() {
    let src = r#"
import std.io;
import std.fs;
import std.bytes;
import std.path;
import std.vec;

fn ok_bool(v: Result[Bool, FsError]) -> Int {
    match v {
        Ok(value) => if value { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn text_ok(v: Result[String, FsError], expected: String) -> Int {
    match v {
        Ok(text) => if text == expected { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn bytes_ok(v: Result[Bytes, FsError], expected: String) -> Int {
    match v {
        Ok(payload) => if bytes.to_string_lossy(payload) == expected { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, fs, env, concurrency, time } capabilities { io, fs, env, concurrency, time  } {
    let scratch = match fs.temp_dir("aic_fs_async_submit_") {
        Ok(path) => path,
        Err(_) => "",
    };
    let text_path = path.join(scratch, "task.txt");
    let bytes_path = path.join(scratch, "task.bin");

    let wrote_text = match async_write_text_submit(text_path, "alpha") {
        Ok(op) => ok_bool(async_wait_bool(op, 2000)),
        Err(_) => 0,
    };
    let wrote_bytes = match async_write_bytes_submit(bytes_path, bytes.from_string("bi")) {
        Ok(op) => ok_bool(async_wait_bool(op, 2000)),
        Err(_) => 0,
    };

    let appended_text = match async_append_text_submit(text_path, "-beta") {
        Ok(op) => ok_bool(async_wait_bool(op, 2000)),
        Err(_) => 0,
    };
    let appended_bytes = match async_append_bytes_submit(bytes_path, bytes.from_string("nary")) {
        Ok(op) => ok_bool(async_wait_bool(op, 2000)),
        Err(_) => 0,
    };

    let read_text_ok = text_ok(async_read_text(text_path, 2000), "alpha-beta");
    let read_bytes_ok = bytes_ok(async_read_bytes(bytes_path, 2000), "binary");

    let selected_text_ok = match async_read_text_submit(text_path) {
        Ok(op) => match async_wait_many_text(vec.vec_of(op), 2000) {
            Ok(selection) => if selection.index == 0 && selection.text == "alpha-beta" { 1 } else { 0 },
            Err(_) => 0,
        },
        Err(_) => 0,
    };

    let selected_bytes_ok = match async_read_bytes_submit(bytes_path) {
        Ok(op) => match async_wait_many_bytes(vec.vec_of(op), 2000) {
            Ok(selection) => if selection.index == 0 && bytes.to_string_lossy(selection.payload) == "binary" { 1 } else { 0 },
            Err(_) => 0,
        },
        Err(_) => 0,
    };

    let deleted_text = ok_bool(delete(text_path));
    let deleted_bytes = ok_bool(delete(bytes_path));
    let deleted_dir = ok_bool(delete(scratch));

    if wrote_text + wrote_bytes + appended_text + appended_bytes + read_text_ok + read_bytes_ok + selected_text_ok + selected_bytes_ok + deleted_text + deleted_bytes + deleted_dir == 11 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_async_await_fs_submit_bridge_roundtrip() {
    let src = r#"
import std.io;
import std.fs;
import std.bytes;
import std.path;

fn ok_bool(v: Result[Bool, FsError]) -> Int {
    match v {
        Ok(value) => if value { 1 } else { 0 },
        Err(_) => 0,
    }
}

async fn main() -> Int effects { io, fs, env, concurrency } capabilities { io, fs, env, concurrency  } {
    let scratch = match fs.temp_dir("aic_fs_async_await_") {
        Ok(path) => path,
        Err(_) => "",
    };
    let text_path = path.join(scratch, "await.txt");
    let bytes_path = path.join(scratch, "await.bin");

    let wrote_text = match await async_write_text_submit(text_path, "alpha") {
        Ok(value) => if value { 1 } else { 0 },
        Err(_) => 0,
    };
    let appended_text = match await async_append_text_submit(text_path, "-beta") {
        Ok(value) => if value { 1 } else { 0 },
        Err(_) => 0,
    };
    let read_text_ok = match await async_read_text_submit(text_path) {
        Ok(text) => if text == "alpha-beta" { 1 } else { 0 },
        Err(_) => 0,
    };

    let wrote_bytes = match await async_write_bytes_submit(bytes_path, bytes.from_string("bi")) {
        Ok(value) => if value { 1 } else { 0 },
        Err(_) => 0,
    };
    let appended_bytes = match await async_append_bytes_submit(bytes_path, bytes.from_string("nary")) {
        Ok(value) => if value { 1 } else { 0 },
        Err(_) => 0,
    };
    let read_bytes_ok = match await async_read_bytes_submit(bytes_path) {
        Ok(payload) => if bytes.to_string_lossy(payload) == "binary" { 1 } else { 0 },
        Err(_) => 0,
    };

    let deleted_text = ok_bool(delete(text_path));
    let deleted_bytes = ok_bool(delete(bytes_path));
    let deleted_dir = ok_bool(delete(scratch));

    if wrote_text + appended_text + read_text_ok + wrote_bytes + appended_bytes + read_bytes_ok + deleted_text + deleted_bytes + deleted_dir == 9 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_fs_async_runtime_controls_report_pressure_and_shutdown() {
    let src = r#"
import std.io;
import std.fs;

fn main() -> Int effects { io, fs, concurrency } capabilities { io, fs, concurrency  } {
    let pressure_ok = match async_runtime_pressure() {
        Ok(pressure) => if pressure.active_ops == 0 && pressure.queue_depth == 0 && pressure.op_limit > 0 && pressure.queue_limit == 0 { 1 } else { 0 },
        Err(_) => 0,
    };
    let shutdown_ok = match async_shutdown() {
        Ok(done) => if done { 1 } else { 0 },
        Err(_) => 0,
    };
    let blocked_submit = match async_read_text_submit("after_shutdown.txt") {
        Ok(_) => 0,
        Err(err) => match err {
            Cancelled => 1,
            _ => 0,
        },
    };

    if pressure_ok + shutdown_ok + blocked_submit == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_fs_async_runtime_backpressure_is_deterministic() {
    let src = r#"
import std.io;
import std.fs;
import std.concurrent;
import std.time;

fn main() -> Int effects { io, fs, concurrency, time } capabilities { io, fs, concurrency, time  } {
    let blocker = concurrent.spawn_named("fs.blocker", || -> Result[String, FsError] {
        sleep_ms(40);
        Ok("held")
    });
    let mut attempts = 0;
    let mut pressure_ok = 0;
    while attempts < 25 && pressure_ok == 0 {
        pressure_ok = match async_runtime_pressure() {
            Ok(pressure) => if pressure.active_ops >= 1 && pressure.queue_depth == 0 && pressure.op_limit == 1 && pressure.queue_limit == 0 { 1 } else { 0 },
            Err(_) => 0,
        };
        if pressure_ok == 0 {
            sleep_ms(2);
        } else {
            ()
        };
        attempts = attempts + 1;
    };
    let submit_ok = match async_read_text_submit("blocked.txt") {
        Err(err) => match err {
            Timeout => 1,
            _ => 0,
        },
        Ok(_) => 0,
    };
    let cleanup_ok = match concurrent.join_value(blocker) {
        Ok(read) => match read {
            Ok(text) => if text == "held" { 1 } else { 0 },
            Err(_) => 0,
        },
        Err(_) => 0,
    };

    if pressure_ok + submit_ok + cleanup_ok == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_setup_and_args_and_input_and_env(
        src,
        &[],
        "",
        &[("AIC_RT_LIMIT_FS_ASYNC_OPS", "1")],
        |_| {},
    );
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_fs_async_wait_timeout_retry_is_stable() {
    let src = r#"
import std.io;
import std.fs;
import std.concurrent;
import std.time;

fn main() -> Int effects { io, fs, concurrency, time } capabilities { io, fs, concurrency, time  } {
    let delayed = concurrent.spawn_named("fs.read_text", || -> Result[String, FsError] {
        sleep_ms(40);
        Ok("alpha")
    });
    let handle = delayed.handle;

    let timeout_ok = match async_wait_text(AsyncFsTextOp { handle: handle }, 0) {
        Err(err) => match err {
            Timeout => 1,
            _ => 0,
        },
        Ok(_) => 0,
    };
    let retry_ok = match async_wait_text(AsyncFsTextOp { handle: handle }, 2000) {
        Ok(text) => if text == "alpha" { 1 } else { 0 },
        Err(_) => 0,
    };

    if timeout_ok + retry_ok == 2 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_in_std(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_fs_async_cancel_and_invalid_input_are_stable() {
    let src = r#"
import std.io;
import std.fs;
import std.concurrent;

fn main() -> Int effects { io, fs, concurrency, time } capabilities { io, fs, concurrency, time  } {
    // The task waits until the program has cancelled it.
    let Ok(gate) = concurrent.try_buffered_channel::[Int](1) else { return 1; };
    let delayed = concurrent.spawn_named("fs.read_text", || -> Result[String, FsError] {
        let _opened = concurrent.recv(gate.1);
        Ok("beta")
    });
    let handle = delayed.handle;

    let cancel_ok = match async_cancel_text(AsyncFsTextOp { handle: handle }) {
        Ok(done) => if done { 1 } else { 0 },
        Err(_) => 0,
    };
    let _sent = concurrent.send(gate.0, 1);
    let wait_ok = match async_wait_text(AsyncFsTextOp { handle: handle }, 2000) {
        Err(err) => match err {
            Cancelled => 1,
            _ => 0,
        },
        Ok(_) => 0,
    };
    let invalid_ok = match async_read_text_submit("") {
        Ok(op) => match async_wait_text(op, 2000) {
            Err(err) => match err {
                InvalidInput => 1,
                _ => 0,
            },
            Ok(_) => 0,
        },
        Err(_) => 0,
    };

    if cancel_ok + wait_ok + invalid_ok == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_in_std(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_fs_file_read_line_and_close() {
    let src = r#"
import std.io;
import std.fs;
import std.string;

fn ok_bool(v: Result[Bool, FsError]) -> Int {
    match v {
        Ok(_) => 1,
        Err(_) => 0,
    }
}

fn starts(v: Result[Option[String], FsError], prefix: String) -> Int {
    match v {
        Ok(value) => match value {
            Some(line) => if string.starts_with(line, prefix) { 1 } else { 0 },
            None => 0,
        },
        Err(_) => 0,
    }
}

fn eof(v: Result[Option[String], FsError]) -> Int {
    match v {
        Ok(value) => match value {
            None => 1,
            Some(_) => 0,
        },
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, fs } capabilities { io, fs  } {
    let Ok(writer) = open_write("lines.txt") else { return 1; };
    let wrote = ok_bool(file_write_str(writer, "alpha\nbeta\ngamma"));
    let closed_writer = ok_bool(file_close(writer));

    let Ok(reader) = open_read("lines.txt") else { return 1; };
    let first = starts(file_read_line(reader), "alpha");
    let second = starts(file_read_line(reader), "beta");
    let third = starts(file_read_line(reader), "gamma");
    let done = eof(file_read_line(reader));
    let closed_reader = ok_bool(file_close(reader));
    let removed = ok_bool(delete("lines.txt"));

    let score = wrote + closed_writer + first + second + third + done + closed_reader + removed;
    if score == 8 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_raii_file_handle_cleanup_on_scope_exit_and_early_return() {
    let src = r#"
import std.io;
import std.fs;

fn ok_bool(v: Result[Bool, FsError]) -> Int {
    match v {
        Ok(_) => 1,
        Err(_) => 0,
    }
}

fn scope_cycle(path: String) -> Int effects { fs } capabilities { fs  } {
    let Ok(file) = open_append(path) else { return 0; };
    match file_write_str(file, "x") {
        Ok(_) => 1,
        Err(_) => 0,
    }
}

fn early_cycle(path: String) -> Int effects { fs } capabilities { fs  } {
    let Ok(_file) = open_append(path) else { return 0; };
    return 1;
}

fn run_scope(path: String, iterations: Int) -> Int effects { fs } capabilities { fs  } {
    let mut i = 0;
    let mut ok = 0;
    while i < iterations {
        ok = ok + scope_cycle(path);
        i = i + 1;
    };
    ok
}

fn run_early(path: String, iterations: Int) -> Int effects { fs } capabilities { fs  } {
    let mut i = 0;
    let mut ok = 0;
    while i < iterations {
        ok = ok + early_cycle(path);
        i = i + 1;
    };
    ok
}

fn main() -> Int effects { io, fs } capabilities { io, fs  } {
    let scope_path = "raii_scope_handles.txt";
    let early_path = "raii_early_handles.txt";

    let scope_ok = run_scope(scope_path, 1100);
    let early_ok = run_early(early_path, 1100);

    let removed_scope = ok_bool(delete(scope_path));
    let removed_early = ok_bool(delete(early_path));

    if scope_ok == 1100 && early_ok == 1100 && removed_scope + removed_early == 2 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_raii_file_handle_cleanup_on_question_mark_error_return() {
    let src = r#"
import std.io;
import std.fs;

fn ok_bool(v: Result[Bool, FsError]) -> Int {
    match v {
        Ok(_) => 1,
        Err(_) => 0,
    }
}

fn append_then_fail(path: String) -> Result[Int, FsError] effects { fs } capabilities { fs  } {
    let file = open_append(path)?;
    file_write_str(file, "x")?;
    read_text("")?;
    Ok(1)
}

fn error_cycle(path: String) -> Int effects { fs } capabilities { fs  } {
    match append_then_fail(path) {
        Ok(_) => 0,
        Err(_) => 1,
    }
}

fn main() -> Int effects { io, fs } capabilities { io, fs  } {
    let path = "raii_try_handles.txt";
    let iterations = 1100;
    let mut i = 0;
    let mut err_count = 0;
    while i < iterations {
        err_count = err_count + error_cycle(path);
        i = i + 1;
    };

    let size = match metadata(path) {
        Ok(m) => m.size,
        Err(_) => 0,
    };
    let removed = ok_bool(delete(path));

    if err_count == iterations && size == iterations && removed == 1 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_raii_file_handle_move_out_preserves_transferred_ownership() {
    let src = r#"
import std.io;
import std.fs;
import std.string;

fn ok_bool(v: Result[Bool, FsError]) -> Int {
    match v {
        Ok(_) => 1,
        Err(_) => 0,
    }
}

fn open_via_return(path: String) -> Result[FileHandle, FsError] effects { fs } capabilities { fs  } {
    let file = open_append(path)?;
    return Ok(file);
}

fn open_via_tail(path: String) -> Result[FileHandle, FsError] effects { fs } capabilities { fs  } {
    let file = open_append(path)?;
    Ok(file)
}

fn append_via_let_move(path: String, line: String) -> Int effects { fs } capabilities { fs  } {
    let Ok(file) = open_append(path) else { return 0; };
    let moved = file;
    match file_write_str(moved, line) {
        Ok(_) => 1,
        Err(_) => 0,
    }
}

fn append_via_return_move(path: String, line: String) -> Int effects { fs } capabilities { fs  } {
    let Ok(file) = open_via_return(path) else { return 0; };
    match file_write_str(file, line) {
        Ok(_) => 1,
        Err(_) => 0,
    }
}

fn append_via_tail_move(path: String, line: String) -> Int effects { fs } capabilities { fs  } {
    let Ok(file) = open_via_tail(path) else { return 0; };
    match file_write_str(file, line) {
        Ok(_) => 1,
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, fs } capabilities { io, fs  } {
    let path = "raii_move_transfer.txt";
    let wrote_let = append_via_let_move(path, "alpha\n");
    let wrote_return = append_via_return_move(path, "beta\n");
    let wrote_tail = append_via_tail_move(path, "gamma\n");

    let content_ok = match read_text(path) {
        Ok(text) =>
            if string.starts_with(text, "alpha")
                && string.contains(text, "beta")
                && string.contains(text, "gamma") {
                1
            } else {
                0
            },
        Err(_) => 0,
    };
    let removed = ok_bool(delete(path));

    if wrote_let + wrote_return + wrote_tail + content_ok + removed == 5 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_drop_trait_dispatch_lifo_question_mark_and_move_paths() {
    let src = r#"
import std.io;
import std.fs;
import std.string;

trait Drop[T] {
    fn drop(self) -> () effects { fs } capabilities { fs };
}

struct AuditDrop {
    path: String,
    marker: String,
    id: Int,
}

impl Drop[AuditDrop] {
    fn drop(self) -> () effects { fs } capabilities { fs  } {
        let _ignored = append_text(self.path, self.marker);
        ()
    }
}

fn ok_bool(v: Result[Bool, FsError]) -> Int {
    match v {
        Ok(_) => 1,
        Err(_) => 0,
    }
}

fn drop_scope(path: String) -> Int effects { fs } capabilities { fs  } {
    let first = AuditDrop { path: path, marker: "A", id: 1 };
    let second = AuditDrop { path: path, marker: "B", id: 2 };
    if first.id + second.id == 3 { 1 } else { 0 }
}

fn drop_try(path: String) -> Int effects { fs } capabilities { fs  } {
    match drop_fail(path) {
        Ok(_) => 0,
        Err(_) => 1,
    }
}

fn drop_fail(path: String) -> Result[Int, FsError] effects { fs } capabilities { fs  } {
    let probe = AuditDrop { path: path, marker: "C", id: 3 };
    read_text("")?;
    Ok(probe.id)
}

fn make_probe(path: String) -> AuditDrop {
    let probe = AuditDrop { path: path, marker: "D", id: 4 };
    probe
}

fn drop_move(path: String) -> Int effects { fs } capabilities { fs  } {
    let moved = make_probe(path);
    if moved.id == 4 { 1 } else { 0 }
}

fn main() -> Int effects { io, fs } capabilities { io, fs  } {
    let path = "drop_trait_runtime.txt";
    let reset = ok_bool(write_text(path, ""));
    let scope_ok = drop_scope(path);
    let try_ok = drop_try(path);
    let move_ok = drop_move(path);

    let text = match read_text(path) {
        Ok(value) => value,
        Err(_) => "",
    };
    let shape_ok =
        if string.starts_with(text, "BA")
            && string.ends_with(text, "CD")
            && len(text) == 4 {
            1
        } else {
            0
        };
    let removed = ok_bool(delete(path));

    if reset + scope_ok + try_ok + move_ok + shape_ok + removed == 6 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_fs_mkdir_all_nested_directories() {
    let src = r#"
import std.io;
import std.fs;
import std.path;

fn ok_bool(v: Result[Bool, FsError]) -> Int {
    match v {
        Ok(_) => 1,
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, fs } capabilities { io, fs  } {
    let root = "tree_root";
    let level1 = path.join(root, "a");
    let level2 = path.join(level1, "b");

    let made = ok_bool(mkdir_all(level2));
    let root_ok = match metadata(root) {
        Ok(m) => if m.is_dir { 1 } else { 0 },
        Err(_) => 0,
    };
    let leaf_ok = match metadata(level2) {
        Ok(m) => if m.is_dir { 1 } else { 0 },
        Err(_) => 0,
    };

    let rm2 = ok_bool(rmdir(level2));
    let rm1 = ok_bool(rmdir(level1));
    let rm0 = ok_bool(rmdir(root));

    if made + root_ok + leaf_ok + rm2 + rm1 + rm0 == 6 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_fs_list_dir_immediate_children_only() {
    let src = r#"
import std.io;
import std.fs;
import std.path;
import std.string;
import std.vec;

fn ok_bool(v: Result[Bool, FsError]) -> Int {
    match v {
        Ok(_) => 1,
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, fs } capabilities { io, fs  } {
    let root = "list_root";
    let nested = path.join(root, "nested");
    let top_file = path.join(root, "top.txt");
    let inner_file = path.join(nested, "inner.txt");

    let mk_root = ok_bool(mkdir(root));
    let mk_nested = ok_bool(mkdir(nested));
    let wrote_top = ok_bool(write_text(top_file, "top"));
    let wrote_inner = ok_bool(write_text(inner_file, "inner"));

    let count_ok = match list_dir(root) {
        Ok(entries) => if vec_len(entries) == 2 { 1 } else { 0 },
        Err(_) => 0,
    };
    let names_ok = match list_dir(root) {
        Ok(entries) => if string.contains(string.join(entries, "|"), "top.txt") &&
            string.contains(string.join(entries, "|"), "nested") {
            if string.contains(string.join(entries, "|"), "inner.txt") { 0 } else { 1 }
        } else {
            0
        },
        Err(_) => 0,
    };
    let list_score = count_ok + names_ok;

    let removed_inner = ok_bool(delete(inner_file));
    let removed_top = ok_bool(delete(top_file));
    let rm_nested = ok_bool(rmdir(nested));
    let rm_root = ok_bool(rmdir(root));

    let score =
        mk_root + mk_nested + wrote_top + wrote_inner + list_score +
        removed_inner + removed_top + rm_nested + rm_root;
    if score == 10 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_env_and_path_apis_roundtrip() {
    let src = r#"
import std.io;
import std.env;
import std.path;
import std.string;

fn ok_bool(v: Result[Bool, EnvError]) -> Int {
    match v {
        Ok(_) => 1,
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, env, fs } capabilities { io, env, fs  } {
    let original = match env.cwd() {
        Ok(path) => path,
        Err(_) => "",
    };
    let set_ok = ok_bool(env.set("AIC_EXEC_ENV_KEY", "value-xyz"));
    let got_len = match env.get("AIC_EXEC_ENV_KEY") {
        Ok(value) => len(value),
        Err(_) => 0,
    };
    let rm_ok = ok_bool(env.remove("AIC_EXEC_ENV_KEY"));
    let missing_ok = match env.get("AIC_EXEC_ENV_KEY") {
        Ok(_) => 0,
        Err(err) => match err {
            NotFound => 1,
            _ => 0,
        },
    };
    let cwd_set_ok = ok_bool(env.set_cwd("."));
    let now = match env.cwd() {
        Ok(path) => path,
        Err(_) => "",
    };
    let joined = path.join(now, "alpha.txt");
    let base_len = len(path.basename(joined));
    let dir_len = len(path.dirname(joined));
    let ext_len = len(path.extension(joined));
    let abs_ok = if path.is_abs(now) { 1 } else { 0 };
    let restore_ok = ok_bool(env.set_cwd(original));

    let score = set_ok + rm_ok + missing_ok + cwd_set_ok + abs_ok + restore_ok;
    if score == 6 && got_len == 9 && base_len == 9 && dir_len > 0 && ext_len == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_env_args_and_arg_at_roundtrip() {
    let src = r#"
import std.io;
import std.env;
import std.vec;
import std.string;

fn main() -> Int effects { io, env } capabilities { io, env  } {
    let values = args();
    let count = arg_count();
    let same_count = if vec_len(values) == count { 1 } else { 0 };
    let first_ok = match arg_at(0) {
        Some(v) => if len(v) > 0 { 1 } else { 0 },
        None => 0,
    };
    let second_ok = match arg_at(1) {
        Some(v) => if len(v) == 5 && string.starts_with(v, "alpha") { 1 } else { 0 },
        None => 0,
    };
    let third_ok = match arg_at(2) {
        Some(v) => if len(v) == 4 && string.starts_with(v, "beta") { 1 } else { 0 },
        None => 0,
    };
    let missing_ok = match arg_at(999) {
        Some(_) => 0,
        None => 1,
    };

    if same_count + first_ok + second_ok + third_ok + missing_ok == 5 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_args(src, &["alpha", "beta"]);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_env_listing_and_platform_helpers_are_stable() {
    let src = r#"
import std.io;
import std.env;
import std.vec;
import std.string;

fn home_ok(v: Result[String, EnvError]) -> Int {
    match v {
        Ok(path) => if len(path) > 0 { 1 } else { 0 },
        Err(err) => match err {
            NotFound => 1,
            _ => 0,
        },
    }
}

fn temp_ok(v: Result[String, EnvError]) -> Int {
    match v {
        Ok(path) => if len(path) > 0 { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, env, fs } capabilities { io, env, fs  } {
    let vars_ok = if vec_len(all_vars()) > 0 { 1 } else { 0 };
    let os = os_name();
    let os_linux = if len(os) == 5 && string.starts_with(os, "linux") { 1 } else { 0 };
    let os_macos = if len(os) == 5 && string.starts_with(os, "macos") { 1 } else { 0 };
    let os_windows = if len(os) == 7 && string.starts_with(os, "windows") { 1 } else { 0 };
    let os_ok = if os_linux + os_macos + os_windows == 1 { 1 } else { 0 };
    let arch_ok = if len(arch()) > 0 { 1 } else { 0 };

    let score = vars_ok + home_ok(env.home_dir()) + temp_ok(env.temp_dir()) + os_ok + arch_ok;
    if score == 5 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_env_exit_sets_process_exit_code() {
    let src_ok = r#"
import std.io;
import std.env;

fn main() -> Int effects { io, env } capabilities { io, env  } {
    print_int(1);
    exit(0);
    print_int(2);
    0
}
"#;
    let (code_ok, stdout_ok, stderr_ok) = compile_and_run(src_ok);
    assert_eq!(code_ok, 0, "stderr={stderr_ok}");
    assert_eq!(stdout_ok, "1\n");

    let src_err = r#"
import std.io;
import std.env;

fn main() -> Int effects { io, env } capabilities { io, env  } {
    print_int(1);
    exit(1);
    print_int(2);
    0
}
"#;
    let (code_err, stdout_err, stderr_err) = compile_and_run(src_err);
    assert_eq!(code_err, 1, "stderr={stderr_err}");
    assert_eq!(stdout_err, "1\n");
}

#[test]
fn exec_map_string_string_ops_are_deterministic() {
    let src = r#"
import std.io;
import std.map;
import std.option;
import std.string;
import std.vec;

fn opt_int_or(v: Option[Int], fallback: Int) -> Int {
    match v {
        Some(x) => x,
        None => fallback,
    }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let m0: Map[String, String] = map.new_map();
    let m1 = map.insert(m0, "content-type", "application/json");
    let m2 = map.insert(m1, "accept", "*/*");
    let m3 = map.insert(m2, "x-id", "42");
    let m4 = map.insert(m3, "accept", "text/plain");
    let m5 = map.remove(m4, "content-type");

    let has_accept = if map.contains_key(m5, "accept") { 1 } else { 0 };
    let missing_ok = if map.contains_key(m5, "missing") { 0 } else { 1 };
    let accept_len = match map.get(m5, "accept") {
        Some(v) => len(v),
        None => 0,
    };
    let removed_ok = match map.get(m5, "content-type") {
        Some(_) => 0,
        None => 1,
    };
    let size_ok = if map.size(m5) == 2 { 1 } else { 0 };
    let keys_join = string.join(map.keys(m5), ",");
    let keys_order_ok = if opt_int_or(string.index_of(keys_join, "accept,x-id"), -1) == 0 {
        1
    } else {
        0
    };
    let values_join = string.join(map.values(m5), ",");
    let values_order_ok = if opt_int_or(string.index_of(values_join, "text/plain,42"), -1) == 0 {
        1
    } else {
        0
    };
    let entries_len_ok = if vec_len(map.entries(m5)) == 2 { 1 } else { 0 };

    let score =
        has_accept +
        missing_ok +
        removed_ok +
        size_ok +
        keys_order_ok +
        values_order_ok +
        entries_len_ok;
    if score == 7 && accept_len == 10 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_map_keeps_short_and_long_strings_when_values_are_replaced() {
    let src = r#"
import std.io;
import std.map;
import std.string;

fn main() -> Int effects { io, env } capabilities { io, env } {
    let short_key = "sssssssssssssssssssssss";
    let long_key = "llllllllllllllllllllllll";
    let short_value = "vvvvvvvvvvvvvvvvvvvvvvv";
    let long_value = "wwwwwwwwwwwwwwwwwwwwwwww";

    let mut m: Map[String, String] = map.new_map();
    m = map.insert(m, short_key, short_value);
    m = map.insert(m, long_key, long_value);

    let mut i = 0;
    while i < 200 {
        m = map.insert(m, short_key, short_value);
        m = map.insert(m, long_key, long_value);
        i = i + 1;
    };

    let short_len = match map.get(m, short_key) {
        Some(v) => len(v),
        None => 0,
    };
    let long_len = match map.get(m, long_key) {
        Some(v) => len(v),
        None => 0,
    };
    let removed = map.remove(m, short_key);
    let removed_ok = if map.contains_key(removed, short_key) { 0 } else { 1 };
    let long_ok = if map.contains_key(removed, long_key) { 1 } else { 0 };
    let size_ok = if map.size(removed) == 1 { 1 } else { 0 };

    if short_len == 23 && long_len == 24 && removed_ok + long_ok + size_ok == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;

    assert_program_prints_42(src);
}

#[test]
fn exec_map_string_int_ops_are_deterministic() {
    let src = r#"
import std.io;
import std.map;
import std.option;
import std.string;
import std.vec;

fn opt_int_or(v: Option[Int], fallback: Int) -> Int {
    match v {
        Some(x) => x,
        None => fallback,
    }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let m0: Map[String, Int] = map.new_map();
    let m1 = map.insert(m0, "b", 2);
    let m2 = map.insert(m1, "a", 1);
    let m3 = map.insert(m2, "c", 3);
    let m4 = map.insert(m3, "b", 20);
    let m5 = map.remove(m4, "a");

    let b_value = opt_int_or(map.get(m5, "b"), 0);
    let a_missing_ok = match map.get(m5, "a") {
        Some(_) => 0,
        None => 1,
    };
    let size_ok = if map.size(m5) == 2 { 1 } else { 0 };
    let has_c = if map.contains_key(m5, "c") { 1 } else { 0 };
    let keys_join = string.join(map.keys(m5), ",");
    let keys_order_ok = if opt_int_or(string.index_of(keys_join, "b,c"), -1) == 0 { 1 } else { 0 };
    let values_len_ok = if vec_len(map.values(m5)) == 2 { 1 } else { 0 };
    let entries_len_ok = if vec_len(map.entries(m5)) == 2 { 1 } else { 0 };

    let score = a_missing_ok + size_ok + has_c + keys_order_ok + values_len_ok + entries_len_ok;
    if score == 6 && b_value == 20 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_map_close_api_is_stable() {
    let src = r#"
import std.io;
import std.map;

fn main() -> Int effects { io } capabilities { io  } {
    let m0: Map[Int, Int] = map.new_map();
    let m1 = map.insert(m0, 7, 11);
    map.close_map(m1);
    print_int(42);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_map_int_string_key_ops_are_deterministic() {
    let src = r#"
import std.io;
import std.map;
import std.vec;
import std.option;
import std.string;

fn opt_text_or(v: Option[String], fallback: String) -> String {
    match v {
        Some(text) => text,
        None => fallback,
    }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let m0: Map[Int, String] = map.new_map();
    let m1 = map.insert(m0, 20, "beta");
    let m2 = map.insert(m1, 10, "alpha");
    let m3 = map.insert(m2, 30, "gamma");
    let m4 = map.insert(m3, 20, "beta2");
    let m5 = map.remove(m4, 10);

    let key_vec = map.keys(m5);
    let k0 = match vec.get(key_vec, 0) { Some(v) => v, None => -1 };
    let k1 = match vec.get(key_vec, 1) { Some(v) => v, None => -1 };
    let v20 = opt_text_or(map.get(m5, 20), "");
    let has_30 = if map.contains_key(m5, 30) { 1 } else { 0 };
    let missing_10 = if map.contains_key(m5, 10) { 0 } else { 1 };
    let size_ok = if map.size(m5) == 2 { 1 } else { 0 };
    let values_ok = if vec_len(map.values(m5)) == 2 { 1 } else { 0 };

    if k0 == 20 && k1 == 30 && len(v20) == 5 && has_30 + missing_10 + size_ok + values_ok == 4 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;

    assert_program_prints_42(src);
}

#[test]
fn exec_map_string_bool_value_ops_are_deterministic() {
    let src = r#"
import std.io;
import std.map;
import std.option;
import std.string;
import std.vec;

fn opt_int_or(v: Option[Int], fallback: Int) -> Int {
    match v {
        Some(value) => value,
        None => fallback,
    }
}

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let m0: Map[String, Bool] = map.new_map();
    let m1 = map.insert(m0, "b", true);
    let m2 = map.insert(m1, "a", false);
    let m3 = map.insert(m2, "c", true);
    let m4 = map.insert(m3, "b", false);
    let m5 = map.remove(m4, "a");

    let b_value = match map.get(m5, "b") {
        Some(value) => if value { 0 } else { 1 },
        None => 0,
    };
    let keys_ok = if opt_int_or(string.index_of(string.join(map.keys(m5), ","), "b,c"), -1) == 0 { 1 } else { 0 };

    let values = map.values(m5);
    let v0_ok = match vec.get(values, 0) { Some(v) => if v { 0 } else { 1 }, None => 0 };
    let v1_ok = match vec.get(values, 1) { Some(v) => bool_to_int(v), None => 0 };

    let entries = map.entries(m5);
    let e0_ok = match vec.get(entries, 0) {
        Some(entry) => if opt_int_or(string.index_of(entry.key, "b"), -1) == 0 && !entry.value { 1 } else { 0 },
        None => 0,
    };
    let e1_ok = match vec.get(entries, 1) {
        Some(entry) => if opt_int_or(string.index_of(entry.key, "c"), -1) == 0 && entry.value { 1 } else { 0 },
        None => 0,
    };

    if b_value + keys_ok + v0_ok + v1_ok + e0_ok + e1_ok == 6 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;

    assert_program_prints_42(src);
}

#[test]
fn exec_map_string_u64_value_ops_are_deterministic() {
    let src = r#"
import std.io;
import std.map;
import std.option;
import std.string;
import std.vec;

fn opt_int_or(v: Option[Int], fallback: Int) -> Int {
    match v {
        Some(value) => value,
        None => fallback,
    }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let beta_initial: UInt64 = 20u64;
    let alpha_value: UInt64 = 1u64;
    let gamma_value: UInt64 = 3u64;
    let beta_final: UInt64 = 200u64;
    let m0: Map[String, UInt64] = map.new_map();
    let m1 = map.insert(m0, "b", beta_initial);
    let m2 = map.insert(m1, "a", alpha_value);
    let m3 = map.insert(m2, "c", gamma_value);
    let m4 = map.insert(m3, "b", beta_final);
    let m5 = map.remove(m4, "a");

    let amount_ok = match map.get(m5, "b") {
        Some(value) => if value == beta_final { 1 } else { 0 },
        None => 0,
    };
    let keys_ok = if opt_int_or(string.index_of(string.join(map.keys(m5), ","), "b,c"), -1) == 0 { 1 } else { 0 };

    let values = map.values(m5);
    let v0_ok = match vec.get(values, 0) { Some(v) => if v == beta_final { 1 } else { 0 }, None => 0 };
    let v1_ok = match vec.get(values, 1) { Some(v) => if v == gamma_value { 1 } else { 0 }, None => 0 };

    let entries = map.entries(m5);
    let e0_ok = match vec.get(entries, 0) {
        Some(entry) => if opt_int_or(string.index_of(entry.key, "b"), -1) == 0 && entry.value == beta_final { 1 } else { 0 },
        None => 0,
    };
    let e1_ok = match vec.get(entries, 1) {
        Some(entry) => if opt_int_or(string.index_of(entry.key, "c"), -1) == 0 && entry.value == gamma_value { 1 } else { 0 },
        None => 0,
    };

    if amount_ok + keys_ok + v0_ok + v1_ok + e0_ok + e1_ok == 6 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;

    assert_program_prints_42(src);
}

#[test]
fn exec_map_int_bool_value_ops_are_deterministic() {
    let src = r#"
import std.io;
import std.map;
import std.vec;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let m0: Map[Int, Bool] = map.new_map();
    let m1 = map.insert(m0, 20, true);
    let m2 = map.insert(m1, 10, false);
    let m3 = map.insert(m2, 30, true);
    let m4 = map.insert(m3, 20, false);
    let m5 = map.remove(m4, 10);

    let v20_ok = match map.get(m5, 20) {
        Some(value) => if value { 0 } else { 1 },
        None => 0,
    };

    let keys = map.keys(m5);
    let k0_ok = match vec.get(keys, 0) { Some(v) => if v == 20 { 1 } else { 0 }, None => 0 };
    let k1_ok = match vec.get(keys, 1) { Some(v) => if v == 30 { 1 } else { 0 }, None => 0 };

    let values = map.values(m5);
    let v0_ok = match vec.get(values, 0) { Some(v) => if v { 0 } else { 1 }, None => 0 };
    let v1_ok = match vec.get(values, 1) { Some(v) => bool_to_int(v), None => 0 };

    let entries = map.entries(m5);
    let e0_ok = match vec.get(entries, 0) {
        Some(entry) => if entry.key == 20 && !entry.value { 1 } else { 0 },
        None => 0,
    };
    let e1_ok = match vec.get(entries, 1) {
        Some(entry) => if entry.key == 30 && entry.value { 1 } else { 0 },
        None => 0,
    };

    if v20_ok + k0_ok + k1_ok + v0_ok + v1_ok + e0_ok + e1_ok == 7 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;

    assert_program_prints_42(src);
}

#[test]
fn exec_map_bytes_value_shape_is_supported() {
    let src = r#"
import std.bytes;
import std.io;
import std.map;

fn main() -> Int effects { io, env } capabilities { io, env } {
    let m0: Map[String, Bytes] = map.new_map();
    let m1 = map.insert(m0, "alpha", bytes.from_string("one"));
    let ok = match map.get(m1, "alpha") {
        Some(value) => if bytes.compare_bytes(value, bytes.from_string("one")) == 0 { 1 } else { 0 },
        None => 0,
    };
    if ok == 1 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;

    assert_program_prints_42(src);
}

#[test]
fn exec_map_bool_int_key_ops_are_deterministic() {
    let src = r#"
import std.io;
import std.map;
import std.vec;
import std.option;

fn opt_int_or(v: Option[Int], fallback: Int) -> Int {
    match v {
        Some(value) => value,
        None => fallback,
    }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let m0: Map[Bool, Int] = map.new_map();
    let m1 = map.insert(m0, true, 7);
    let m2 = map.insert(m1, false, 9);
    let m3 = map.insert(m2, true, 70);

    let keys = map.keys(m3);
    let k0 = match vec.get(keys, 0) { Some(v) => if v { 1 } else { 2 }, None => 0 };
    let k1 = match vec.get(keys, 1) { Some(v) => if v { 1 } else { 2 }, None => 0 };

    let v_true = opt_int_or(map.get(m3, true), 0);
    let v_false = opt_int_or(map.get(m3, false), 0);
    let has_true = if map.contains_key(m3, true) { 1 } else { 0 };
    let removed = map.remove(m3, false);
    let removed_ok = if map.contains_key(removed, false) { 0 } else { 1 };
    let size_ok = if map.size(removed) == 1 { 1 } else { 0 };

    if k0 == 2 && k1 == 1 && v_true == 70 && v_false == 9 && has_true + removed_ok + size_ok == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;

    assert_program_prints_42(src);
}

#[test]
fn exec_map_bool_bool_ops_are_deterministic() {
    let src = r#"
import std.io;
import std.map;
import std.vec;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let m0: Map[Bool, Bool] = map.new_map();
    let m1 = map.insert(m0, true, true);
    let m2 = map.insert(m1, false, false);
    let m3 = map.insert(m2, true, false);
    let m4 = map.insert(m3, false, true);

    let v_true_ok = match map.get(m4, true) {
        Some(value) => if value { 0 } else { 1 },
        None => 0,
    };
    let v_false_ok = match map.get(m4, false) {
        Some(value) => bool_to_int(value),
        None => 0,
    };

    let values = map.values(m4);
    let v0_ok = match vec.get(values, 0) { Some(v) => bool_to_int(v), None => 0 };
    let v1_ok = match vec.get(values, 1) { Some(v) => if v { 0 } else { 1 }, None => 0 };

    let entries = map.entries(m4);
    let e0_ok = match vec.get(entries, 0) {
        Some(entry) => if !entry.key && entry.value { 1 } else { 0 },
        None => 0,
    };
    let e1_ok = match vec.get(entries, 1) {
        Some(entry) => if entry.key && !entry.value { 1 } else { 0 },
        None => 0,
    };

    if v_true_ok + v_false_ok + v0_ok + v1_ok + e0_ok + e1_ok == 6 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;

    assert_program_prints_42(src);
}

#[test]
fn exec_set_ops_are_deterministic() {
    let src = r#"
import std.io;
import std.option;
import std.set;
import std.string;

fn opt_int_or(v: Option[Int], fallback: Int) -> Int {
    match v {
        Some(value) => value,
        None => fallback,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let s0: Set[String] = set.new_set();
    let s1 = set.add(s0, "pear");
    let s2 = set.add(s1, "apple");
    let s3 = set.add(s2, "banana");
    let s4 = set.add(s3, "banana");

    let t0: Set[String] = set.new_set();
    let t1 = set.add(t0, "banana");
    let t2 = set.add(t1, "date");

    let unioned = set.union(s4, t2);
    let crossed = set.intersection(s4, t2);
    let only_left = set.difference(s4, t2);

    let base_size_ok = if set.set_size(s4) == 3 { 1 } else { 0 };
    let base_join = string.join(set.to_vec(s4), ",");
    let base_order_ok = if opt_int_or(string.index_of(base_join, "apple,banana,pear"), -1) == 0 { 1 } else { 0 };
    let union_join = string.join(set.to_vec(unioned), ",");
    let union_ok = if opt_int_or(string.index_of(union_join, "apple,banana,date,pear"), -1) == 0 { 1 } else { 0 };
    let intersection_join = string.join(set.to_vec(crossed), ",");
    let intersection_ok = if opt_int_or(string.index_of(intersection_join, "banana"), -1) == 0 { 1 } else { 0 };
    let diff_join = string.join(set.to_vec(only_left), ",");
    let diff_ok = if opt_int_or(string.index_of(diff_join, "apple,pear"), -1) == 0 { 1 } else { 0 };
    let removed = set.discard(unioned, "date");
    let remove_ok = if set.has(removed, "date") { 0 } else { 1 };

    if base_size_ok + base_order_ok + union_ok + intersection_ok + diff_ok + remove_ok == 6 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_set_int_ops_are_deterministic() {
    let src = r#"
import std.io;
import std.set;

fn main() -> Int effects { io } capabilities { io  } {
    let s0: Set[Int] = set.new_set();
    let s1 = set.add(s0, 3);
    let s2 = set.add(s1, 1);
    let s3 = set.add(s2, 2);
    let s4 = set.add(s3, 2);

    let t0: Set[Int] = set.new_set();
    let t1 = set.add(t0, 2);
    let t2 = set.add(t1, 4);

    let unioned = set.union(s4, t2);
    let crossed = set.intersection(s4, t2);
    let only_left = set.difference(s4, t2);
    let removed = set.discard(unioned, 4);

    let score = if set.set_size(s4) == 3 { 1 } else { 0 }
        + if set.has(crossed, 2) { 1 } else { 0 }
        + if set.has(only_left, 1) { 1 } else { 0 }
        + if set.has(only_left, 3) { 1 } else { 0 }
        + if set.has(removed, 4) { 0 } else { 1 };

    if score == 5 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;

    assert_program_prints_42(src);
}

#[test]
fn exec_set_bool_ops_are_deterministic() {
    let src = r#"
import std.io;
import std.set;

fn main() -> Int effects { io } capabilities { io  } {
    let s0: Set[Bool] = set.new_set();
    let s1 = set.add(s0, true);
    let s2 = set.add(s1, false);
    let s3 = set.add(s2, false);

    let t0: Set[Bool] = set.new_set();
    let t1 = set.add(t0, false);

    let unioned = set.union(s3, t1);
    let crossed = set.intersection(s3, t1);
    let only_left = set.difference(s3, t1);
    let removed = set.discard(unioned, true);

    let score = if set.set_size(s3) == 2 { 1 } else { 0 }
        + if set.has(crossed, false) { 1 } else { 0 }
        + if set.has(only_left, true) { 1 } else { 0 }
        + if set.has(only_left, false) { 0 } else { 1 }
        + if set.has(removed, true) { 0 } else { 1 };

    if score == 5 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;

    assert_program_prints_42(src);
}

#[test]
fn exec_set_float_keys_report_explicit_unsupported_key_diagnostic() {
    let src = r#"
import std.io;
import std.set;

fn main() -> Int effects { io } capabilities { io  } {
    let s0: Set[Float] = set.new_set();
    let s1 = set.add(s0, 1.5);
    if set.has(s1, 1.5) {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;

    assert_unsupported_map_key_diagnostic(src);
}

#[test]
fn exec_deque_queue_workloads_are_deterministic() {
    let src = r#"
import std.deque;
import std.io;

fn int_or(v: Option[Int], fallback: Int) -> Int {
    match v {
        Some(value) => value,
        None => fallback,
    }
}

fn bfs_queue_score() -> Int {
    let mut q: Queue[Int] = new_queue();
    q = enqueue(q, 1);
    q = enqueue(q, 2);
    q = enqueue(q, 3);

    let (a_opt, q1) = dequeue(q);
    let (b_opt, q2) = dequeue(q1);
    let (c_opt, q3) = dequeue(q2);
    let (d_opt, q4) = dequeue(q3);

    let a = int_or(a_opt, -1);
    let b = int_or(b_opt, -1);
    let c = int_or(c_opt, -1);
    let d = int_or(d_opt, -1);

    if a == 1 && b == 2 && c == 3 && d == -1 && queue_len(q4) == 0 {
        1
    } else {
        0
    }
}

fn sliding_window_score() -> Int {
    let mut d: Deque[Int] = new_deque();
    d = push_back(d, 10);
    d = push_back(d, 20);
    d = push_back(d, 30);

    let (_drop_old, d1) = pop_front(d);
    let d2 = push_back(d1, 40);

    let (a_opt, d3) = pop_front(d2);
    let (b_opt, d4) = pop_front(d3);
    let (c_opt, d5) = pop_front(d4);

    let a = int_or(a_opt, -1);
    let b = int_or(b_opt, -1);
    let c = int_or(c_opt, -1);

    if a == 20 && b == 30 && c == 40 && deque_len(d5) == 0 {
        1
    } else {
        0
    }
}

fn round_robin_score() -> Int {
    let mut d: Deque[Int] = new_deque();
    d = push_back(d, 1);
    d = push_back(d, 2);
    d = push_back(d, 3);

    let (first_opt, d1) = pop_front(d);
    let d2 = push_back(d1, int_or(first_opt, 0));

    let (next_opt, d3) = pop_front(d2);
    let (tail_opt, d4) = pop_back(d3);
    let (last_opt, d5) = pop_front(d4);

    let next = int_or(next_opt, -1);
    let tail = int_or(tail_opt, -1);
    let last = int_or(last_opt, -1);

    if next == 2 && tail == 1 && last == 3 && deque_len(d5) == 0 {
        1
    } else {
        0
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let score = bfs_queue_score() + sliding_window_score() + round_robin_score();
    if score == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_structured_logging_json_mode_filters_by_level() {
    let src = r#"
import std.log;

fn main() -> Int effects { io } capabilities { io  } {
    set_json_output(true);
    set_level(Info());
    debug("hidden debug");
    info("server started");
    warn("high latency");
    error("boom");
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "");
    assert!(stderr.contains("\"level\":\"info\""), "stderr={stderr}");
    assert!(
        stderr.contains("\"msg\":\"server started\""),
        "stderr={stderr}"
    );
    assert!(stderr.contains("\"level\":\"warn\""), "stderr={stderr}");
    assert!(
        stderr.contains("\"msg\":\"high latency\""),
        "stderr={stderr}"
    );
    assert!(stderr.contains("\"level\":\"error\""), "stderr={stderr}");
    assert!(stderr.contains("\"msg\":\"boom\""), "stderr={stderr}");
    assert!(stderr.contains("\"ts\":\""), "stderr={stderr}");
    assert!(stderr.contains("\"trace_id\":\""), "stderr={stderr}");
    assert!(!stderr.contains("hidden debug"), "stderr={stderr}");
}

#[test]
fn exec_vec_algorithms_are_stable_and_deterministic() {
    let src = r#"
import std.io;
import std.option;
import std.vec;

struct Row {
    key: Int,
    tag: Int,
}

fn opt_int_or(v: Option[Int], fallback: Int) -> Int {
    match v {
        Some(value) => value,
        None => fallback,
    }
}

fn less_int(a: Int, b: Int) -> Bool {
    a < b
}

fn less_row(a: Row, b: Row) -> Bool {
    a.key < b.key
}

fn row_tag(row: Row) -> Int {
    row.tag
}

fn is_even(x: Int) -> Bool {
    x % 2 == 0
}

fn positive(x: Int) -> Bool {
    x > 0
}

fn over_two(x: Int) -> Bool {
    x > 2
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let mut nums: Vec[Int] = vec.new_vec();
    nums = vec.push(nums, 3);
    nums = vec.push(nums, 1);
    nums = vec.push(nums, 2);
    nums = vec.push(nums, 2);

    let sorted = vec.sort(nums, less_int);
    let sorted_ok =
        (if opt_int_or(vec.get(sorted, 0), -1) == 1 { 1 } else { 0 }) +
        (if opt_int_or(vec.get(sorted, 1), -1) == 2 { 1 } else { 0 }) +
        (if opt_int_or(vec.get(sorted, 2), -1) == 2 { 1 } else { 0 }) +
        (if opt_int_or(vec.get(sorted, 3), -1) == 3 { 1 } else { 0 });

    let mut rows: Vec[Row] = vec.new_vec();
    rows = vec.push(rows, Row { key: 2, tag: 21 });
    rows = vec.push(rows, Row { key: 1, tag: 11 });
    rows = vec.push(rows, Row { key: 2, tag: 22 });
    rows = vec.push(rows, Row { key: 1, tag: 12 });
    let sorted_rows = vec.sort(rows, less_row);
    let tags = vec.map_vec(sorted_rows, row_tag);
    let stable_ok =
        (if opt_int_or(vec.get(tags, 0), -1) == 11 { 1 } else { 0 }) +
        (if opt_int_or(vec.get(tags, 1), -1) == 12 { 1 } else { 0 }) +
        (if opt_int_or(vec.get(tags, 2), -1) == 21 { 1 } else { 0 }) +
        (if opt_int_or(vec.get(tags, 3), -1) == 22 { 1 } else { 0 });

    let find_ok = if opt_int_or(vec.find(sorted, over_two), 0) == 3 { 1 } else { 0 };
    let any_ok = if vec.any(sorted, is_even) { 1 } else { 0 };
    let all_ok = if vec.all(sorted, positive) { 1 } else { 0 };
    let count_ok = if vec.count(sorted, is_even) == 2 { 1 } else { 0 };

    let zipped = vec.zip(sorted, vec.append(vec.vec_of(9), vec.vec_of(8)));
    let zip_ok = match vec.get(zipped, 1) {
        Some(pair) => if pair.left == 2 && pair.right == 8 && vec.vec_len(zipped) == 2 { 1 } else { 0 },
        None => 0,
    };

    let numbers = vec.append(vec.vec_of(40), vec.vec_of(50));
    let indexed = vec.enumerate(numbers);
    let enumerate_ok = match vec.get(indexed, 1) {
        Some(item) => if item.index == 1 && item.value == 50 { 1 } else { 0 },
        None => 0,
    };

    if sorted_ok + stable_ok + find_ok + any_ok + all_ok + count_ok + zip_ok + enumerate_ok == 14 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_time_helpers_are_predictable() {
    let src = r#"
import std.io;
import std.time;

fn main() -> Int effects { io, time } capabilities { io, time  } {
    let wall = now_ms();
    let start = monotonic_ms();
    let deadline = deadline_after_ms(25);
    sleep_ms(35);
    let after = monotonic_ms();
    let remain = remaining_ms(deadline);
    let expired = if timeout_expired(deadline) { 1 } else { 0 };
    sleep_until(deadline);

    let progressed = if after >= start { 1 } else { 0 };
    if wall > 0 && progressed == 1 && remain == 0 && expired == 1 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_time_parse_and_format_roundtrip_are_deterministic() {
    let src = r#"
import std.io;
import std.time;
import std.string;

fn same_datetime(a: DateTime, b: DateTime) -> Int {
    if a.year == b.year &&
        a.month == b.month &&
        a.day == b.day &&
        a.hour == b.hour &&
        a.minute == b.minute &&
        a.second == b.second &&
        a.millisecond == b.millisecond &&
        a.offset_minutes == b.offset_minutes {
        1
    } else {
        0
    }
}

fn fallback() -> DateTime {
    DateTime {
        year: 0,
        month: 1,
        day: 1,
        hour: 0,
        minute: 0,
        second: 0,
        millisecond: 0,
        offset_minutes: 0,
    }
}

fn main() -> Int effects { io, time } capabilities { io, time  } {
    let parsed = match parse_rfc3339("2026-02-21T18:45:10.230+05:30") {
        Ok(value) => value,
        Err(_) => fallback(),
    };
    let normalized = match format_rfc3339(parsed) {
        Ok(value) => value,
        Err(_) => "",
    };
    let reparsed = match parse_rfc3339(normalized) {
        Ok(value) => value,
        Err(_) => fallback(),
    };
    let date_only = match parse_iso8601("2026-02-21") {
        Ok(value) => value,
        Err(_) => fallback(),
    };
    let iso_text = match format_iso8601(date_only) {
        Ok(value) => value,
        Err(_) => "",
    };
    let iso_reparsed = match parse_iso8601(iso_text) {
        Ok(value) => value,
        Err(_) => fallback(),
    };

    let roundtrip_ok = same_datetime(parsed, reparsed);
    let rfc_shape_ok = if len(normalized) == 29 { 1 } else { 0 };
    let iso_shape_ok = if len(iso_text) == 29 { 1 } else { 0 };
    let iso_roundtrip_ok = same_datetime(date_only, iso_reparsed);
    if roundtrip_ok + rfc_shape_ok + iso_shape_ok + iso_roundtrip_ok == 4 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_time_arithmetic_and_custom_format_are_deterministic() {
    let src = r#"
import std.io;
import std.time;
import std.string;

fn format_text_score(text: String) -> Int {
    let remove_date = replace(text, "2026-02-21", "");
    let remove_clock = replace(text, "22:30:15.120", "");
    let remove_offset = replace(text, "+05:30", "");
    let has_date = len(remove_date) < len(text);
    let has_clock = len(remove_clock) < len(text);
    let has_offset = len(remove_offset) < len(text);
    if len(text) == 30 && has_date && has_clock && has_offset {
        1
    } else {
        0
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let base = DateTime {
        year: 2026,
        month: 2,
        day: 21,
        hour: 22,
        minute: 30,
        second: 15,
        millisecond: 120,
        offset_minutes: 330,
    };

    let plus_days = add_days(base, 30);
    let plus_hours = add_hours(base, 5);
    let diff_s = diff_seconds(plus_hours, base);
    let diff_d = diff_days(plus_days, base);
    let dow = day_of_week(base);
    let leap_ok =
        if is_leap_year(2000) && !is_leap_year(1900) && is_leap_year(2024) {
            1
        } else {
            0
        };

    let format_ok = match format_custom(base, "%Y-%m-%d %H:%M:%S.%L %z") {
        Ok(text) => format_text_score(text),
        Err(_) => 0,
    };
    let invalid_pattern_ok = match format_custom(base, "%Q") {
        Ok(_) => 0,
        Err(err) => match err {
            InvalidFormat => 1,
            _ => 0,
        },
    };

    let rollover_days_ok =
        if plus_days.year == 2026 && plus_days.month == 3 && plus_days.day == 23 {
            1
        } else {
            0
        };
    let rollover_hours_ok =
        if plus_hours.year == 2026 && plus_hours.month == 2 && plus_hours.day == 22 && plus_hours.hour == 3 {
            1
        } else {
            0
        };

    let score =
        rollover_days_ok +
        rollover_hours_ok +
        (if diff_s == 18000 { 1 } else { 0 }) +
        (if diff_d == 30 { 1 } else { 0 }) +
        (if dow == 5 { 1 } else { 0 }) +
        leap_ok +
        format_ok +
        invalid_pattern_ok;

    if score == 8 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_time_invalid_inputs_return_stable_error_variants() {
    let src = r#"
import std.io;
import std.time;

fn code(err: TimeError) -> Int {
    match err {
        InvalidFormat => 1,
        InvalidDate => 2,
        InvalidTime => 3,
        InvalidOffset => 4,
        InvalidInput => 5,
        Internal => 6,
    }
}

fn parse_code(v: Result[DateTime, TimeError]) -> Int {
    match v {
        Ok(_) => 0,
        Err(err) => code(err),
    }
}

fn format_code(v: Result[String, TimeError]) -> Int {
    match v {
        Ok(_) => 0,
        Err(err) => code(err),
    }
}

fn main() -> Int effects { io, time } capabilities { io, time  } {
    let invalid_format = parse_code(parse_rfc3339("2026-02-21 18:45:10Z"));
    let invalid_date = parse_code(parse_iso8601("2025-02-29"));
    let invalid_time = parse_code(parse_iso8601("2026-02-21T24:00:00Z"));
    let invalid_offset = parse_code(parse_rfc3339("2026-02-21T18:45:10.000+15:00"));
    let bad_format_offset = format_code(format_iso8601(DateTime {
        year: 2026,
        month: 2,
        day: 21,
        hour: 8,
        minute: 15,
        second: 0,
        millisecond: 0,
        offset_minutes: 901,
    }));

    if invalid_format == 1 &&
        invalid_date == 2 &&
        invalid_time == 3 &&
        invalid_offset == 4 &&
        bad_format_offset == 4 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_rand_seed_reproducibility_and_range() {
    let src = r#"
import std.io;
import std.rand;

fn bool_eq(a: Bool, b: Bool) -> Int {
    if a == b { 1 } else { 0 }
}

fn main() -> Int effects { io, rand } capabilities { io, rand  } {
    seed(20260220);
    let a = random_int();
    let b = random_int();
    let c = random_range(10, 20);
    let d = random_bool();
    let fixed = random_range(5, 5);

    seed(20260220);
    let a2 = random_int();
    let b2 = random_int();
    let c2 = random_range(10, 20);
    let d2 = random_bool();

    let same = if a == a2 && b == b2 && c == c2 && bool_eq(d, d2) == 1 { 1 } else { 0 };
    let in_range = if c >= 10 && c < 20 && fixed == 5 { 1 } else { 0 };

    if same == 1 && in_range == 1 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_rand_and_time_honor_test_mode_env_overrides() {
    let src = r#"
import std.io;
import std.rand;
import std.time;

fn main() -> Int effects { io, rand, time } capabilities { io, rand, time  } {
    let now = now_ms();
    let first = random_int();

    seed(42);
    let replay_a = random_int();
    seed(42);
    let replay_b = random_int();

    if now == 0 && first == replay_a && replay_a == replay_b {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_setup_and_args_and_input_and_env(
        src,
        &[],
        "",
        &[
            ("AIC_TEST_MODE", "1"),
            ("AIC_TEST_SEED", "42"),
            ("AIC_TEST_TIME_MS", "0"),
        ],
        |_| {},
    );
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_retry_succeeds_after_backoff() {
    let src = r#"
import std.io;
import std.rand;
import std.retry;
import std.time;

fn flaky_connect() -> Result[Int, String] effects { rand } capabilities { rand  } {
    let roll = random_range(0, 4);
    if roll == 2 {
        Ok(42)
    } else {
        Err("transient")
    }
}

fn run_retry_int(config: RetryConfig, operation: Fn() -> Result[Int, String] effects { rand }) -> RetryResult[Int] effects { time, rand } capabilities { time, rand  } {
    retry(config, operation)
}

fn main() -> Int effects { io, time, rand } capabilities { io, time, rand  } {
    seed(424242);
    let cfg = RetryConfig {
        max_attempts: 5,
        initial_backoff_ms: 2,
        backoff_multiplier: 2,
        max_backoff_ms: 20,
        jitter_enabled: false,
        jitter_ms: 0,
    };
    let out = run_retry_int(cfg, | | -> Result[Int, String] { flaky_connect() });

    let value_ok = match out.result {
        Ok(v) => if v == 42 { 1 } else { 0 },
        Err(_) => 0,
    };
    let attempts_ok = if out.attempts == 4 { 1 } else { 0 };
    let elapsed_ok = if out.elapsed_ms >= 14 { 1 } else { 0 };

    if value_ok + attempts_ok + elapsed_ok == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_with_timeout_enforces_deadline_semantics() {
    let src = r#"
import std.io;
import std.retry;
import std.time;

fn main() -> Int effects { io, time } capabilities { io, time  } {
    let timeout_result = with_timeout(5, | | -> Int {
        sleep_ms(20);
        7
    });
    let success_result = with_timeout(50, | | -> Int {
        sleep_ms(2);
        9
    });
    let immediate_result = with_timeout(0, | | -> Int { 1 });

    let timeout_ok = match timeout_result {
        Ok(_) => 0,
        Err(_) => 1,
    };
    let success_ok = match success_result {
        Ok(v) => if v == 9 { 1 } else { 0 },
        Err(_) => 0,
    };
    let immediate_ok = match immediate_result {
        Ok(_) => 0,
        Err(_) => 1,
    };

    if timeout_ok + success_ok + immediate_ok == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_concurrency_worker_pool_is_deterministic() {
    let src = r#"
import std.io;
import std.concurrent;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn unwrap_int(v: Result[Int, ConcurrencyError]) -> Int {
    match v {
        Ok(value) => value,
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env  } {
    let Ok(t1) = spawn_task(10, 20) else { return 1; };
    let Ok(t2) = spawn_task(11, 5) else { return 1; };
    let Ok(ch) = channel_int(4) else { return 1; };
    let Ok(m) = mutex_int(0) else { return 1; };

    let r1 = unwrap_int(join_task(t1));
    let r2 = unwrap_int(join_task(t2));

    let sent1 = match send_int(ch, r1, 1000) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let sent2 = match send_int(ch, r2, 1000) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };

    let a = unwrap_int(recv_int(ch, 1000));
    let b = unwrap_int(recv_int(ch, 1000));

    let base = unwrap_int(lock_int(m, 1000));
    let _release = unlock_int(m, base + a + b);
    let total = unwrap_int(lock_int(m, 1000));
    let _release_final = unlock_int(m, total);

    let closed_ch = match close_channel(ch) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let closed_m = match close_mutex(m) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };

    if sent1 + sent2 + closed_ch + closed_m == 4 && total == 42 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_generic_channels_support_string_struct_and_vec() {
    let src = r#"
import std.concurrent;
import std.io;
import std.string;
import std.string;
import std.vec;

struct Message {
    id: Int,
    label: String,
}

fn vec_values_ok(values: Vec[Int]) -> Int effects { env } capabilities { env  } {
    let a = match vec.get(values, 0) { Some(v) => v, None => -1 };
    let b = match vec.get(values, 1) { Some(v) => v, None => -1 };
    let c = match vec.get(values, 2) { Some(v) => v, None => -1 };
    if vec.vec_len(values) == 3 && a == 7 && b == 8 && c == 9 { 1 } else { 0 }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env  } {
    let pair_s: (Sender[String], Receiver[String]) = channel();
    let tx_s = pair_s.0;
    let rx_s = pair_s.1;
    let string_ok = match send(tx_s, "hello") {
        Ok(_) => match recv(rx_s) {
            Ok(value) => if len(value) == 5 { 1 } else { 0 },
            Err(_) => 0,
        },
        Err(_) => 0,
    };

    let mut payload: Vec[Int] = vec.new_vec();
    payload = vec.push(payload, 7);
    payload = vec.push(payload, 8);
    payload = vec.push(payload, 9);
    let pair_v: (Sender[Vec[Int]], Receiver[Vec[Int]]) = buffered_channel(2);
    let tx_v = pair_v.0;
    let rx_v = pair_v.1;
    let vec_send_ok = match send(tx_v, payload) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let vec_recv_ok = match recv(rx_v) {
        Ok(values) => vec_values_ok(values),
        Err(_) => 0,
    };

    let pair_m: (Sender[Message], Receiver[Message]) = buffered_channel(1);
    let tx_m = pair_m.0;
    let rx_m = pair_m.1;
    let msg_send_ok = match send(tx_m, Message { id: 21, label: "done" }) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let msg_recv_ok = match recv(rx_m) {
        Ok(msg) => if msg.id == 21 && len(msg.label) == 4 { 1 } else { 0 },
        Err(_) => 0,
    };

    let _close_tx_s = close_sender(tx_s);
    let _close_rx_s = close_receiver(rx_s);
    let _close_tx_v = close_sender(tx_v);
    let _close_rx_v = close_receiver(rx_v);
    let _close_tx_m = close_sender(tx_m);
    let _close_rx_m = close_receiver(rx_m);

    if string_ok + vec_send_ok + vec_recv_ok + msg_send_ok + msg_recv_ok == 5 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_bytes_channel_path_roundtrips_binary_payloads() {
    let src = r#"
import std.bytes;
import std.concurrent;
import std.io;
import std.vec;

fn make_payload() -> Bytes effects { env } capabilities { env } {
    let mut raw: Vec[UInt8] = vec.new_vec();
    raw = vec.push(raw, 0);
    raw = vec.push(raw, 255);
    raw = vec.push(raw, 16);
    match bytes.from_byte_values(raw) {
        Ok(data) => data,
        Err(_) => bytes.empty(),
    }
}

fn payload_ok(data: Bytes) -> Int effects { env } capabilities { env } {
    let values = bytes.to_byte_values(data);
    let a = match vec.get(values, 0) { Some(v) => v, None => 0 };
    let b = match vec.get(values, 1) { Some(v) => v, None => 0 };
    let c = match vec.get(values, 2) { Some(v) => v, None => 0 };
    if vec.vec_len(values) == 3 && a == 0 && b == 255 && c == 16 { 1 } else { 0 }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let pair: (Sender[Bytes], Receiver[Bytes]) = buffered_bytes_channel(2);
    let tx = pair.0;
    let rx = pair.1;

    let sent = match send_bytes(tx, make_payload()) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let recv_ok = match recv_bytes(rx) {
        Ok(data) => payload_ok(data),
        Err(_) => 0,
    };
    let try_send_ok = match try_send_bytes(tx, make_payload()) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let timeout_recv_ok = match recv_bytes_timeout(rx, 1000) {
        Ok(data) => payload_ok(data),
        Err(_) => 0,
    };
    let empty_ok = match try_recv_bytes(rx) {
        Ok(_) => 0,
        Err(_) => 1,
    };

    let close_tx = match close_sender(tx) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let close_rx = match close_receiver(rx) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    if sent + recv_ok + try_send_ok + timeout_recv_ok + empty_ok + close_tx + close_rx == 7 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_bytes_channel_benchmark_reduces_overhead_vs_json_path() {
    let src = r#"
import std.bytes;
import std.concurrent;
import std.io;
import std.json;
import std.time;

fn payload_template() -> Bytes {
    bytes.from_string("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
}

fn run_manual_json_codec_path(iterations: Int) -> Int effects { concurrency, time } capabilities { concurrency, time } {
    let pair: (Sender[String], Receiver[String]) = buffered_channel(64);
    let tx = pair.0;
    let rx = pair.1;
    let expected_len = bytes.byte_len(payload_template());
    let started = monotonic_ms();
    let mut i = 0;
    let mut ok = 1;
    while i < iterations {
        let sent = match json.encode(payload_template()) {
            Ok(encoded) => match json.stringify(encoded) {
                Ok(payload_text) => match send(tx, payload_text) {
                    Ok(_) => 1,
                    Err(_) => 0,
                },
                Err(_) => 0,
            },
            Err(_) => 0,
        };
        let recv_ok = match recv(rx) {
            Ok(payload_text) => match json.parse(payload_text) {
                Ok(parsed) => match json.decode_with(parsed, Some(payload_template())) {
                    Ok(value) => if bytes.byte_len(value) == expected_len { 1 } else { 0 },
                    Err(_) => 0,
                },
                Err(_) => 0,
            },
            Err(_) => 0,
        };
        ok = ok * sent * recv_ok;
        i = i + 1;
    };
    let elapsed = monotonic_ms() - started;
    let _close_tx = close_sender(tx);
    let _close_rx = close_receiver(rx);
    if ok == 1 { elapsed } else { -1 }
}

fn run_binary_path(iterations: Int) -> Int effects { concurrency, time } capabilities { concurrency, time } {
    let pair: (Sender[Bytes], Receiver[Bytes]) = buffered_bytes_channel(64);
    let tx = pair.0;
    let rx = pair.1;
    let expected_len = bytes.byte_len(payload_template());
    let started = monotonic_ms();
    let mut i = 0;
    let mut ok = 1;
    while i < iterations {
        let sent = match send_bytes(tx, payload_template()) {
            Ok(_) => 1,
            Err(_) => 0,
        };
        let recv_ok = match recv_bytes(rx) {
            Ok(value) => if bytes.byte_len(value) == expected_len { 1 } else { 0 },
            Err(_) => 0,
        };
        ok = ok * sent * recv_ok;
        i = i + 1;
    };
    let elapsed = monotonic_ms() - started;
    let _close_tx = close_sender(tx);
    let _close_rx = close_receiver(rx);
    if ok == 1 { elapsed } else { -1 }
}

fn main() -> Int effects { io, concurrency, time } capabilities { io, concurrency, time } {
    let iterations = 2500;
    let json_elapsed = run_manual_json_codec_path(iterations);
    let binary_elapsed = run_binary_path(iterations);
    let measured = if json_elapsed >= 0 && binary_elapsed >= 0 { 1 } else { 0 };
    let improved = if binary_elapsed <= json_elapsed { 1 } else { 0 };
    if measured == 1 && improved == 1 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_generic_mutex_supports_map_and_vec_payloads() {
    let src = r#"
import std.concurrent;
import std.io;
import std.map;
import std.vec;

fn map_write_guard(g: MutexGuard[Map[String, Int]]) -> Int effects { concurrency, env } capabilities { concurrency, env  } {
    let next_map = map.insert(g.value, "count", 42);
    let updated = guard_set(g, next_map);
    unlock_guard(updated);
    1
}

fn map_write(m: Mutex[Map[String, Int]]) -> Int effects { concurrency, env } capabilities { concurrency, env  } {
    match lock(m) {
        Ok(g) => map_write_guard(g),
        Err(_) => 0,
    }
}

fn map_read_guard(g: MutexGuard[Map[String, Int]]) -> Int effects { concurrency, env } capabilities { concurrency, env  } {
    let out = match map.get(g.value, "count") {
        Some(v) => v,
        None => 0,
    };
    unlock_guard(g);
    out
}

fn map_read(m: Mutex[Map[String, Int]]) -> Int effects { concurrency, env } capabilities { concurrency, env  } {
    match lock(m) {
        Ok(g) => map_read_guard(g),
        Err(_) => 0,
    }
}

fn vec_write_guard(g: MutexGuard[Vec[Int]]) -> Int effects { concurrency, env } capabilities { concurrency, env  } {
    let next_vec = vec.push(g.value, 9);
    let updated = guard_set(g, next_vec);
    unlock_guard(updated);
    1
}

fn vec_write(m: Mutex[Vec[Int]]) -> Int effects { concurrency, env } capabilities { concurrency, env  } {
    match lock(m) {
        Ok(g) => vec_write_guard(g),
        Err(_) => 0,
    }
}

fn vec_read_guard(g: MutexGuard[Vec[Int]]) -> Int effects { concurrency, env } capabilities { concurrency, env  } {
    let out = match vec.get(g.value, 1) {
        Some(v) => v,
        None => 0,
    };
    unlock_guard(g);
    out
}

fn vec_read(m: Mutex[Vec[Int]]) -> Int effects { concurrency, env } capabilities { concurrency, env  } {
    match lock(m) {
        Ok(g) => vec_read_guard(g),
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env  } {
    let base_map: Map[String, Int] = map.new_map();
    let seeded_map = map.insert(base_map, "count", 1);
    let map_mutex: Mutex[Map[String, Int]] = new_mutex(seeded_map);
    let map_write_ok = map_write(map_mutex);
    let map_value = map_read(map_mutex);

    let base_vec: Vec[Int] = vec.vec_of(7);
    let vec_mutex: Mutex[Vec[Int]] = new_mutex(base_vec);
    let vec_write_ok = vec_write(vec_mutex);
    let vec_second = vec_read(vec_mutex);

    if map_write_ok + vec_write_ok == 2 && map_value == 42 && vec_second == 9 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_rwlock_reader_writer_contention_is_enforced() {
    let src = r#"
import std.concurrent;
import std.io;

fn read_ok(rw: RwLock[Int]) -> Int effects { concurrency } capabilities { concurrency  } {
    match read_lock(rw) {
        Ok(value) => if value == 7 { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn writer_release(g: MutexGuard[Int], release_rx: Receiver[Int]) -> Int effects { concurrency } capabilities { concurrency  } {
    let released = match recv(release_rx) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    unlock_guard(g);
    released
}

fn writer_with_guard(
    g: MutexGuard[Int],
    entered_tx: Sender[Int],
    release_rx: Receiver[Int],
) -> Int effects { concurrency } capabilities { concurrency  } {
    let entered = match send(entered_tx, 1) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let released = writer_release(g, release_rx);
    if entered == 1 && released == 1 { 1 } else { 0 }
}

fn writer_hold_and_release(
    rw: RwLock[Int],
    entered_tx: Sender[Int],
    release_rx: Receiver[Int],
) -> Int effects { concurrency } capabilities { concurrency  } {
    match write_lock(rw) {
        Ok(g) => writer_with_guard(g, entered_tx, release_rx),
        Err(_) => 0,
    }
}

fn publish_reader_value(value: Int, out_tx: Sender[Int]) -> Int effects { concurrency } capabilities { concurrency  } {
    let sent = match send(out_tx, value) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    if sent == 1 && value == 7 { 1 } else { 0 }
}

fn read_and_publish(rw: RwLock[Int], out_tx: Sender[Int]) -> Int effects { concurrency } capabilities { concurrency  } {
    match read_lock(rw) {
        Ok(value) => publish_reader_value(value, out_tx),
        Err(_) => 0,
    }
}

fn recv_one_or_zero(rx: Receiver[Int]) -> Int effects { concurrency } capabilities { concurrency  } {
    match recv(rx) {
        Ok(value) => value,
        Err(_) => 0,
    }
}

fn try_recv_empty(rx: Receiver[Int]) -> Int effects { concurrency } capabilities { concurrency  } {
    match try_recv(rx) {
        Ok(_) => 0,
        Err(_) => 1,
    }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env  } {
    let rw: RwLock[Int] = new_rwlock(7);

    let t1: Task[Int] = spawn_named("read-1", || -> Int { read_ok(rw) });
    let t2: Task[Int] = spawn_named("read-2", || -> Int { read_ok(rw) });
    let readers_ok = match join_value(t1) {
        Ok(a) => match join_value(t2) {
            Ok(b) => if a + b == 2 { 1 } else { 0 },
            Err(_) => 0,
        },
        Err(_) => 0,
    };

    let entered_pair: (Sender[Int], Receiver[Int]) = buffered_channel(1);
    let release_pair: (Sender[Int], Receiver[Int]) = buffered_channel(1);
    let blocked_pair: (Sender[Int], Receiver[Int]) = buffered_channel(1);

    let entered_tx = entered_pair.0;
    let entered_rx = entered_pair.1;
    let release_tx = release_pair.0;
    let release_rx = release_pair.1;
    let blocked_tx = blocked_pair.0;
    let blocked_rx = blocked_pair.1;

    let writer: Task[Int] = spawn_named("writer", || -> Int {
        writer_hold_and_release(rw, entered_tx, release_rx)
    });
    let writer_entered = match recv(entered_rx) {
        Ok(v) => if v == 1 { 1 } else { 0 },
        Err(_) => 0,
    };

    let blocked_reader: Task[Int] = spawn_named("blocked-reader", || -> Int {
        read_and_publish(rw, blocked_tx)
    });

    let blocked_before_release = try_recv_empty(blocked_rx);
    let released = match send(release_tx, 1) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let blocked_value = recv_one_or_zero(blocked_rx);
    let writer_ok = match join_value(writer) {
        Ok(v) => v,
        Err(_) => 0,
    };
    let blocked_reader_ok = match join_value(blocked_reader) {
        Ok(v) => v,
        Err(_) => 0,
    };
    let final_read = match read_lock(rw) {
        Ok(value) => value,
        Err(_) => 0,
    };
    let closed_ok = match close_rwlock(rw) {
        Ok(ok) => if ok { 1 } else { 0 },
        Err(_) => 0,
    };

    if readers_ok == 1
        && writer_entered == 1
        && blocked_before_release == 1
        && released == 1
        && blocked_value == 7
        && writer_ok == 1
        && blocked_reader_ok == 1
        && final_read == 7
        && closed_ok == 1
    {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_arc_shares_config_across_threads() {
    let src = r#"
import std.concurrent;
import std.io;

struct Config {
    port: Int,
    host: String,
}

fn read_port(shared: Arc[Config]) -> Int effects { concurrency } capabilities { concurrency } {
    match arc_get(shared) {
        Ok(cfg) => cfg.port,
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let shared: Arc[Config] = arc_new(Config {
        port: 8080,
        host: "localhost",
    });

    let c1: Arc[Config] = arc_clone(shared);
    let c2: Arc[Config] = arc_clone(shared);
    let t1: Task[Int] = spawn_named("config-read-1", || -> Int { read_port(c1) });
    let t2: Task[Int] = spawn_named("config-read-2", || -> Int { read_port(c2) });

    let joined_ok = match join_value(t1) {
        Ok(v1) => match join_value(t2) {
            Ok(v2) => if v1 == 8080 && v2 == 8080 { 1 } else { 0 },
            Err(_) => 0,
        },
        Err(_) => 0,
    };

    let main_ok = match arc_get(shared) {
        Ok(cfg) => if cfg.port == 8080 { 1 } else { 0 },
        Err(_) => 0,
    };

    if joined_ok == 1 && main_ok == 1 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_arc_mutex_map_and_refcount_lifecycle() {
    let src = r#"
import std.concurrent;
import std.io;
import std.map;

fn increment_guard(g: MutexGuard[Map[String, Int]]) -> Int effects { concurrency, env } capabilities { concurrency, env } {
    let current = match map.get(g.value, "count") {
        Some(v) => v,
        None => 0,
    };
    let next = map.insert(g.value, "count", current + 1);
    let updated = guard_set(g, next);
    unlock_guard(updated);
    1
}

fn increment_once(shared: Arc[Mutex[Map[String, Int]]]) -> Int effects { concurrency, env } capabilities { concurrency, env } {
    match arc_get(shared) {
        Ok(mutex) => match lock(mutex) {
            Ok(g) => increment_guard(g),
            Err(_) => 0,
        },
        Err(_) => 0,
    }
}

fn read_guard(g: MutexGuard[Map[String, Int]]) -> Int effects { concurrency, env } capabilities { concurrency, env } {
    let out = match map.get(g.value, "count") {
        Some(v) => v,
        None => 0,
    };
    unlock_guard(g);
    out
}

fn read_count(shared: Arc[Mutex[Map[String, Int]]]) -> Int effects { concurrency, env } capabilities { concurrency, env } {
    match arc_get(shared) {
        Ok(mutex) => match lock(mutex) {
            Ok(g) => read_guard(g),
            Err(_) => 0,
        },
        Err(_) => 0,
    }
}

fn make_and_drop_clone(shared: Arc[Int]) -> Int effects { concurrency } capabilities { concurrency } {
    let cloned: Arc[Int] = arc_clone(shared);
    let count_int = arc_strong_count(shared);
    let count_u32 = match arc_strong_count_u32(shared) {
        Ok(value) => if value == 2u32 { 1 } else { 0 },
        Err(_) => 0,
    };
    if arc_get(cloned) == arc_get(shared) && count_int == 2 && count_u32 == 1 { 1 } else { 0 }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let base_map: Map[String, Int] = map.new_map();
    let seeded = map.insert(base_map, "count", 0);
    let shared: Arc[Mutex[Map[String, Int]]] = arc_new(new_mutex(seeded));

    let c1: Arc[Mutex[Map[String, Int]]] = arc_clone(shared);
    let c2: Arc[Mutex[Map[String, Int]]] = arc_clone(shared);
    let t1: Task[Int] = spawn_named("inc-1", || -> Int { increment_once(c1) });
    let t2: Task[Int] = spawn_named("inc-2", || -> Int { increment_once(c2) });

    let joined = match join_value(t1) {
        Ok(v1) => match join_value(t2) {
            Ok(v2) => v1 + v2,
            Err(_) => 0,
        },
        Err(_) => 0,
    };
    let final_count = read_count(shared);

    let ref_shared: Arc[Int] = arc_new(9);
    let before = arc_strong_count(ref_shared);
    let before_u32 = match arc_strong_count_u32(ref_shared) {
        Ok(value) => if value == 1u32 { 1 } else { 0 },
        Err(_) => 0,
    };
    let inside = make_and_drop_clone(ref_shared);
    let after = arc_strong_count(ref_shared);
    let after_u32 = match arc_strong_count_u32(ref_shared) {
        Ok(value) => if value == 1u32 { 1 } else { 0 },
        Err(_) => 0,
    };

    if joined == 2
        && final_count == 2
        && before == 1
        && before_u32 == 1
        && inside == 1
        && after == 1
        && after_u32 == 1
    {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_atomic_int_ten_threads_thousand_increments_each() {
    let src = r#"
import std.concurrent;
import std.io;
import std.vec;

fn bump_many(counter: AtomicInt, iterations: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let mut i = 0;
    while i < iterations {
        let _old = atomic_add(counter, 1);
        i = i + 1;
    };
    1
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let counter = atomic_int(0);
    let mut tasks: Vec[Task[Int]] = vec.new_vec();
    let mut i = 0;
    while i < 10 {
        let task: Task[Int] = spawn_named("atomic-inc", || -> Int { bump_many(counter, 1000) });
        tasks = vec.push(tasks, task);
        i = i + 1;
    };

    let mut joined = 0;
    let mut j = 0;
    while j < tasks.len {
        joined = joined + match vec.get(tasks, j) {
            Some(task) => match join_value(task) {
                Ok(v) => v,
                Err(_) => 0,
            },
            None => 0,
        };
        j = j + 1;
    };

    let total = atomic_load(counter);
    if joined == 10 && total == 10000 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_atomic_ops_cas_and_bool_swap_are_consistent() {
    let src = r#"
import std.concurrent;
import std.io;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let num = atomic_int(10);
    let old_add = atomic_add(num, 5);
    let old_sub = atomic_sub(num, 3);
    let cas_ok = atomic_cas(num, 12, 99);
    let cas_fail = atomic_cas(num, 12, 77);
    let final_num = atomic_load(num);

    let flag = atomic_bool(false);
    let old_first = atomic_swap_bool(flag, true);
    atomic_store_bool(flag, false);
    let old_second = atomic_swap_bool(flag, true);
    let final_flag = atomic_load_bool(flag);

    let pass = if old_add == 10
        && old_sub == 15
        && cas_ok
        && !cas_fail
        && final_num == 99
        && !old_first
        && !old_second
        && final_flag {
        1
    } else {
        0
    };

    if pass == 1 {
        print_int(42);
    } else {
        print_int(bool_to_int(cas_ok) + bool_to_int(final_flag));
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_thread_local_isolates_values_between_threads() {
    let src = r#"
import std.concurrent;
import std.io;

fn worker_set_get(tl: ThreadLocal[Int], value: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let before = tl_get(tl);
    tl_set(tl, value);
    let after = tl_get(tl);
    before * 100 + after
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let tl = thread_local(|| -> Int { 7 });

    let t1: Task[Int] = spawn_named("tl-1", || -> Int { worker_set_get(tl, 11) });
    let t2: Task[Int] = spawn_named("tl-2", || -> Int { worker_set_get(tl, 22) });

    let main_before = tl_get(tl);
    let r1 = match join_value(t1) {
        Ok(v) => v,
        Err(_) => 0,
    };
    let r2 = match join_value(t2) {
        Ok(v) => v,
        Err(_) => 0,
    };
    let main_after = tl_get(tl);

    if r1 == 711 && r2 == 722 && main_before == 7 && main_after == 7 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_thread_local_init_is_lazy_per_thread() {
    let src = r#"
import std.concurrent;
import std.io;

fn read_twice(tl: ThreadLocal[Int]) -> Int effects { concurrency } capabilities { concurrency } {
    let first = tl_get(tl);
    let second = tl_get(tl);
    if first == 100 && second == 100 { 1 } else { 0 }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let init_runs = atomic_int(0);
    let tl = thread_local(|| -> Int {
        let _old = atomic_add(init_runs, 1);
        100
    });

    let before = atomic_load(init_runs);
    let t1: Task[Int] = spawn_named("tl-lazy-1", || -> Int { read_twice(tl) });
    let t2: Task[Int] = spawn_named("tl-lazy-2", || -> Int { read_twice(tl) });

    let main_first = tl_get(tl);
    let main_second = tl_get(tl);
    let j1 = match join_value(t1) {
        Ok(v) => v,
        Err(_) => 0,
    };
    let j2 = match join_value(t2) {
        Ok(v) => v,
        Err(_) => 0,
    };
    let after = atomic_load(init_runs);

    if before == 0 && main_first == 100 && main_second == 100 && j1 == 1 && j2 == 1 && after == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_spawn_join_generic_closure_capture_is_stable() {
    let src = r#"
import std.concurrent;
import std.io;
import std.string;

struct Job {
    id: Int,
    label: String,
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env  } {
    let base = 40;
    let int_task: Task[Int] = spawn_named("int", || -> Int { base + 2 });
    let int_ok = match join_value(int_task) {
        Ok(value) => if value == 42 { 1 } else { 0 },
        Err(_) => 0,
    };

    let job_task: Task[Job] = spawn_named("job", || -> Job { Job { id: 7, label: "ok" } });
    let job_ok = match join_value(job_task) {
        Ok(job) => if job.id == 7 && len(job.label) == 2 { 1 } else { 0 },
        Err(_) => 0,
    };

    if int_ok + job_ok == 2 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_scoped_spawn_joins_before_scope_exit() {
    let src = r#"
import std.concurrent;
import std.io;

fn recv_or_zero(rx: Receiver[Int]) -> Int effects { concurrency } capabilities { concurrency  } {
    match try_recv(rx) {
        Ok(v) => v,
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env  } {
    let pair: (Sender[Int], Receiver[Int]) = buffered_channel(4);
    let tx = pair.0;
    let rx = pair.1;
    let tx1: Sender[Int] = tx;
    let tx2: Sender[Int] = tx;

    let scoped_ok = scoped(|scope: Scope| -> Int {
        let _first: Task[Int] = scope_spawn(scope, || -> Int {
            let _sent = send(tx1, 11);
            11
        });
        let _second: Task[Int] = scope_spawn(scope, || -> Int {
            let _sent = send(tx2, 31);
            31
        });
        1
    });

    let rx1: Receiver[Int] = rx;
    let rx2: Receiver[Int] = rx;
    let first = recv_or_zero(rx1);
    let second = recv_or_zero(rx2);
    let _close_tx = close_sender(tx);
    let _close_rx = close_receiver(rx);

    if scoped_ok == 1 && first + second == 42 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_cancellation_timeout_and_panic_are_stable() {
    let src = r#"
import std.io;
import std.concurrent;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn err_code(err: ConcurrencyError) -> Int {
    match err {
        NotFound => 1,
        Timeout => 2,
        Cancelled => 3,
        InvalidInput => 4,
        Panic => 5,
        Closed => 6,
        Io => 7,
    }
}

fn unwrap_int(v: Result[Int, ConcurrencyError]) -> Int {
    match v {
        Ok(value) => value,
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env  } {
    let Ok(to_cancel) = spawn_task(9, 60000) else { return 1; };
    let ends = to_cancel;
    let cancelled = match cancel_task(to_cancel) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let join_cancel = match join_task(ends) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let Ok(panic_task) = spawn_task(-1, 1) else { return 1; };
    let panic_code = match join_task(panic_task) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let Ok(ch) = channel_int(1) else { return 1; };
    let recv_timeout = match recv_int(ch, 20) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let closed = IntChannel { handle: ch.handle };
    let close_ch = match close_channel(ch) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let recv_closed = match recv_int(closed, 20) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let Ok(m) = mutex_int(7) else { return 1; };
    let first = unwrap_int(lock_int(m, 20));
    let lock_timeout = match lock_int(m, 20) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let _unlock = unlock_int(m, first);
    let close_m = match close_mutex(m) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };

    if cancelled == 1 && join_cancel == 3 && panic_code == 5 &&
        recv_timeout == 2 && recv_closed == 6 &&
        first == 7 && lock_timeout == 2 &&
        close_ch == 1 && close_m == 1 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_in_std(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_buffered_try_and_select_channel_paths_are_stable() {
    let src = r#"
import std.io;
import std.concurrent;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn channel_err_code(err: ChannelError) -> Int {
    match err {
        Closed => 1,
        Full => 2,
        Empty => 3,
        Timeout => 4,
    }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env  } {
    let Ok(ch1) = buffered_channel_int(1) else { return 1; };
    let Ok(ch2) = channel_int_buffered(1) else { return 1; };

    let sent = match send_int(ch1, 10, 1000) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let backpressure = match send_int(ch1, 11, 20) {
        Ok(_) => 0,
        Err(err) => match err {
            Timeout => 1,
            _ => 0,
        },
    };
    let try_full = match try_send_int(ch1, 12) {
        Ok(_) => 0,
        Err(err) => if channel_err_code(err) == 2 { 1 } else { 0 },
    };

    let first_recv = match try_recv_int(ch1) {
        Ok(value) => if value == 10 { 1 } else { 0 },
        Err(_) => 0,
    };
    let empty_recv = match try_recv_int(ch1) {
        Ok(_) => 0,
        Err(err) => if channel_err_code(err) == 3 { 1 } else { 0 },
    };

    let sent_second = match try_send_int(ch2, 32) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let selected = match select_recv_int(ch1, ch2, 100) {
        Ok(selection) => if selection.channel_index == 1 && selection.value == 32 { 1 } else { 0 },
        Err(_) => 0,
    };

    let closed1 = IntChannel { handle: ch1.handle };
    let close1 = match close_channel(ch1) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let close2 = match close_channel(ch2) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let closed_recv = match try_recv_int(closed1) {
        Ok(_) => 0,
        Err(err) => if channel_err_code(err) == 1 { 1 } else { 0 },
    };

    if sent + backpressure + try_full + first_recv + empty_recv + sent_second +
        selected + close1 + close2 + closed_recv == 10 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_in_std(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_select2_and_select_any_cover_fan_in_and_timeout_paths() {
    let src = r#"
import std.concurrent;
import std.io;
import std.vec;

fn channel_err_code(err: ChannelError) -> Int {
    match err {
        Closed => 1,
        Full => 2,
        Empty => 3,
        Timeout => 4,
    }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env  } {
    let pair_data: (Sender[Int], Receiver[Int]) = buffered_channel(1);
    let tx_data = pair_data.0;
    let rx_data = pair_data.1;
    let pair_quit: (Sender[Bool], Receiver[Bool]) = buffered_channel(1);
    let tx_quit = pair_quit.0;
    let rx_quit = pair_quit.1;

    let first_ok = match send(tx_data, 7) {
        Ok(_) => match select2(rx_data, rx_quit, 100) {
            First(value) => if value == 7 { 1 } else { 0 },
            Second(_) => 0,
            Timeout => 0,
            Closed => 0,
        },
        Err(_) => 0,
    };

    let second_ok = match send(tx_quit, true) {
        Ok(_) => match select2(rx_data, rx_quit, 100) {
            First(_) => 0,
            Second(value) => if value { 1 } else { 0 },
            Timeout => 0,
            Closed => 0,
        },
        Err(_) => 0,
    };

    let timeout_ok = match select2(rx_data, rx_quit, 0) {
        Timeout => 1,
        _ => 0,
    };

    let pair0: (Sender[Int], Receiver[Int]) = buffered_channel(1);
    let pair1: (Sender[Int], Receiver[Int]) = buffered_channel(1);
    let pair2: (Sender[Int], Receiver[Int]) = buffered_channel(1);
    let tx0 = pair0.0;
    let rx0 = pair0.1;
    let tx1 = pair1.0;
    let rx1 = pair1.1;
    let tx2 = pair2.0;
    let rx2 = pair2.1;

    let _send0 = send(tx0, 11);
    let _send1 = send(tx1, 22);
    let _send2 = send(tx2, 33);

    let mut receivers: Vec[Receiver[Int]] = vec.new_vec();
    receivers = vec.push(receivers, rx0);
    receivers = vec.push(receivers, rx1);
    receivers = vec.push(receivers, rx2);

    let pick1 = match select_any(receivers, 20) {
        Ok(found) => if found.0 == 0 && found.1 == 11 { 1 } else { 0 },
        Err(_) => 0,
    };
    let pick2 = match select_any(receivers, 20) {
        Ok(found) => if found.0 == 1 && found.1 == 22 { 1 } else { 0 },
        Err(_) => 0,
    };
    let pick3 = match select_any(receivers, 20) {
        Ok(found) => if found.0 == 2 && found.1 == 33 { 1 } else { 0 },
        Err(_) => 0,
    };

    let timeout_pair: (Sender[Int], Receiver[Int]) = buffered_channel(1);
    let timeout_rx = timeout_pair.1;
    let timeout_any = match select_any(vec.vec_of(timeout_rx), 0) {
        Ok(_) => 0,
        Err(err) => if channel_err_code(err) == 4 { 1 } else { 0 },
    };

    let closed_pair: (Sender[Int], Receiver[Int]) = buffered_channel(1);
    let closed_tx = closed_pair.0;
    let closed_rx = closed_pair.1;
    let _close_closed_tx = close_sender(closed_tx);
    let closed_any = match select_any(vec.vec_of(closed_rx), 0) {
        Ok(_) => 0,
        Err(err) => if channel_err_code(err) == 1 { 1 } else { 0 },
    };

    let _close_data_tx = close_sender(tx_data);
    let _close_data_rx = close_receiver(rx_data);
    let _close_quit_tx = close_sender(tx_quit);
    let _close_quit_rx = close_receiver(rx_quit);

    if first_ok + second_ok + timeout_ok + pick1 + pick2 + pick3 + timeout_any + closed_any == 8 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_pool_ten_workers_share_five_connections_without_leaks() {
    let src = r#"
import std.concurrent;
import std.io;
import std.pool;
import std.vec;

struct FakeConn {
    id: Int,
    healthy: Bool,
}

fn release_and_one(conn: PooledConn[FakeConn]) -> Int effects { concurrency } capabilities { concurrency } {
    release(conn);
    1
}

fn worker_once(pool_ref: Pool[FakeConn]) -> Int effects { concurrency } capabilities { concurrency } {
    let mut attempts = 0;
    let mut out = 0;
    let mut done = false;
    while !done && attempts < 200 {
        let acquired: Result[PooledConn[FakeConn], PoolError] = acquire(pool_ref);
        match acquired {
            Ok(conn) => if true {
                out = release_and_one(conn);
                done = true;
                ()
            } else {
                ()
            },
            Err(_) => if true {
                wait_ms(10);
                attempts = attempts + 1;
                ()
            } else {
                ()
            },
        };
    };
    out
}

fn spawn_worker(pool_ref: Pool[FakeConn]) -> Result[Task[Int], ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    try_spawn_named("pool-worker", || -> Int { worker_once(pool_ref) })
}

fn wait_ms(ms: Int) -> () effects { concurrency } capabilities { concurrency } {
    match spawn_task(1, ms) {
        Ok(task) => if true {
            let _joined = join_task(task);
            ()
        } else {
            ()
        },
        Err(_) => (),
    }
}

fn wait_for_zero_in_use(pool_ref: Pool[FakeConn], retries: Int) -> PoolStats effects { concurrency } capabilities { concurrency } {
    let mut stats = pool_stats(pool_ref);
    let mut remaining = retries;
    while remaining > 0 && stats.in_use > 0 {
        wait_ms(10);
        stats = pool_stats(pool_ref);
        remaining = remaining - 1;
    };
    stats
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let created = atomic_int(0);
    let create_cb: Fn() -> Result[FakeConn, PoolError] effects { concurrency } = || -> Result[FakeConn, PoolError] {
        let prior = atomic_add(created, 1);
        Ok(FakeConn {
            id: prior + 1,
            healthy: true,
        })
    };
    let check_cb: Fn(FakeConn) -> Bool = |conn: FakeConn| -> Bool { conn.healthy };
    let destroy_cb: Fn(FakeConn) -> () = |conn: FakeConn| -> () { () };

    let pool_result: Result[Pool[FakeConn], PoolError] = new_pool(
        PoolConfig {
            min_size: 5,
            max_size: 5,
            acquire_timeout_ms: 15000,
            idle_timeout_ms: 40,
            max_lifetime_ms: 0,
            health_check_ms: 0,
        },
        create_cb,
        check_cb,
        destroy_cb,
    );
    let pool: Pool[FakeConn] = match pool_result {
        Ok(p) => p,
        Err(_) => return 1,
    };

    let mut tasks: Vec[Task[Int]] = vec.new_vec();
    let mut spawned = 0;
    let mut attempts = 0;
    while spawned < 10 && attempts < 200 {
        match spawn_worker(pool) {
            Ok(task) => {
                tasks = vec.push(tasks, task);
                spawned = spawned + 1;
            },
            Err(_) => { wait_ms(10); },
        };
        attempts = attempts + 1;
    };

    let mut joined = 0;
    let mut j = 0;
    while j < tasks.len {
        joined = joined + match vec.get(tasks, j) {
            Some(task) => match join_value(task) {
                Ok(v) => v,
                Err(_) => 0,
            },
            None => 0,
        };
        j = j + 1;
    };

    let stats = wait_for_zero_in_use(pool, 200);
    close_pool(pool);

    if spawned == 10 && joined == 10 && stats.total <= 5 && stats.in_use == 0 {
        print_int(42);
    } else {
        print_int(spawned * 1000 + joined * 100 + stats.total * 10 + stats.in_use);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_pool_idle_connections_are_recycled_after_timeout() {
    let src = r#"
import std.concurrent;
import std.io;
import std.pool;

struct FakeConn {
    id: Int,
    healthy: Bool,
}

fn wait_ms(ms: Int) -> () effects { concurrency } capabilities { concurrency } {
    match spawn_task(1, ms) {
        Ok(task) => if true {
            let _joined = join_task(task);
            ()
        } else {
            ()
        },
        Err(_) => (),
    }
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let created = atomic_int(0);
    let create_cb: Fn() -> Result[FakeConn, PoolError] effects { concurrency } = || -> Result[FakeConn, PoolError] {
        let prior = atomic_add(created, 1);
        Ok(FakeConn {
            id: prior + 1,
            healthy: true,
        })
    };
    let check_cb: Fn(FakeConn) -> Bool = |conn: FakeConn| -> Bool { conn.healthy };
    let destroy_cb: Fn(FakeConn) -> () = |conn: FakeConn| -> () { () };

    let pool_result: Result[Pool[FakeConn], PoolError] = new_pool(
        PoolConfig {
            min_size: 1,
            max_size: 2,
            acquire_timeout_ms: 5000,
            idle_timeout_ms: 4,
            max_lifetime_ms: 0,
            health_check_ms: 0,
        },
        create_cb,
        check_cb,
        destroy_cb,
    );
    let pool: Pool[FakeConn] = match pool_result {
        Ok(p) => p,
        Err(_) => return 1,
    };

    let first_id = match acquire(pool) {
        Ok(conn) => if true {
            let id = conn.value.id;
            release(conn);
            id
        } else {
            0
        },
        Err(_) => 0,
    };

    // The manager ages idle entries once per loop iteration, and a loaded
    // machine runs fewer iterations per millisecond. Wait for the reap itself.
    // Poll at most 100 times so a pool that never reaps fails the test
    // instead of hanging. A slow start can reap an entry before the first
    // `acquire`, so only entries that go from here on count.
    let destroyed = pool_stats(pool).destroyed;
    let mut polls = 0;
    while pool_stats(pool).destroyed <= destroyed && polls < 100 {
        wait_ms(10);
        polls = polls + 1;
    };

    let second_id = match acquire(pool) {
        Ok(conn) => if true {
            let id = conn.value.id;
            release(conn);
            id
        } else {
            0
        },
        Err(_) => 0,
    };

    close_pool(pool);

    if first_id > 0 && second_id > first_id {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_pool_discarded_connection_is_replaced() {
    let src = r#"
import std.concurrent;
import std.io;
import std.pool;

struct FakeConn {
    id: Int,
    healthy: Bool,
}

fn wait_ms(ms: Int) -> () effects { concurrency } capabilities { concurrency } {
    match spawn_task(1, ms) {
        Ok(task) => if true {
            let _joined = join_task(task);
            ()
        } else {
            ()
        },
        Err(_) => (),
    }
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let created = atomic_int(0);
    let create_cb: Fn() -> Result[FakeConn, PoolError] effects { concurrency } = || -> Result[FakeConn, PoolError] {
        let prior = atomic_add(created, 1);
        // Creating the replacement is slow, as is a pool manager on a loaded
        // machine. The second acquire must wait for it within its timeout.
        if prior > 0 {
            wait_ms(50);
        } else {
            ();
        };
        Ok(FakeConn {
            id: prior + 1,
            healthy: true,
        })
    };
    let check_cb: Fn(FakeConn) -> Bool = |conn: FakeConn| -> Bool { conn.healthy };
    let destroy_cb: Fn(FakeConn) -> () = |conn: FakeConn| -> () { () };

    let pool_result: Result[Pool[FakeConn], PoolError] = new_pool(
        PoolConfig {
            min_size: 1,
            max_size: 1,
            acquire_timeout_ms: 5000,
            idle_timeout_ms: 0,
            max_lifetime_ms: 0,
            health_check_ms: 0,
        },
        create_cb,
        check_cb,
        destroy_cb,
    );
    let pool: Pool[FakeConn] = match pool_result {
        Ok(p) => p,
        Err(_) => return 1,
    };

    let first_id = match acquire(pool) {
        Ok(conn) => if true {
            let id = conn.value.id;
            discard(conn);
            id
        } else {
            0
        },
        Err(_) => 0,
    };

    let second_id = match acquire(pool) {
        Ok(conn) => if true {
            let id = conn.value.id;
            release(conn);
            id
        } else {
            0
        },
        Err(_) => 0,
    };

    close_pool(pool);

    if first_id > 0 && second_id > first_id {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_pool_slow_acquire_reply_does_not_leak_lease() {
    // `create` takes much longer than one acquire wait step. The caller must
    // keep waiting for its own request instead of sending extra requests whose
    // leases nobody would ever release.
    let src = r#"
import std.concurrent;
import std.io;
import std.pool;

struct FakeConn {
    id: Int,
    healthy: Bool,
}

fn wait_ms(ms: Int) -> () effects { concurrency } capabilities { concurrency } {
    match spawn_task(1, ms) {
        Ok(task) => if true {
            let _joined = join_task(task);
            ()
        } else {
            ()
        },
        Err(_) => (),
    }
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let created = atomic_int(0);
    let create_cb: Fn() -> Result[FakeConn, PoolError] effects { concurrency } = || -> Result[FakeConn, PoolError] {
        wait_ms(30);
        let prior = atomic_add(created, 1);
        Ok(FakeConn {
            id: prior + 1,
            healthy: true,
        })
    };
    let check_cb: Fn(FakeConn) -> Bool = |conn: FakeConn| -> Bool { conn.healthy };
    let destroy_cb: Fn(FakeConn) -> () = |conn: FakeConn| -> () { () };

    let pool_result: Result[Pool[FakeConn], PoolError] = new_pool(
        PoolConfig {
            min_size: 0,
            max_size: 2,
            acquire_timeout_ms: 2000,
            idle_timeout_ms: 0,
            max_lifetime_ms: 0,
            health_check_ms: 0,
        },
        create_cb,
        check_cb,
        destroy_cb,
    );
    let pool: Pool[FakeConn] = match pool_result {
        Ok(p) => p,
        Err(_) => return 1,
    };

    let first_id = match acquire(pool) {
        Ok(conn) => if true {
            let id = conn.value.id;
            release(conn);
            id
        } else {
            0
        },
        Err(_) => 0,
    };

    let mut stats = pool_stats(pool);
    let mut tries = 0;
    while stats.created < 1 && tries < 20 {
        stats = pool_stats(pool);
        tries = tries + 1;
    };
    close_pool(pool);

    if first_id == 1
        && stats.created == 1
        && stats.total == 1
        && stats.idle == 1
        && stats.in_use == 0
    {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_pool_abandoned_acquire_returns_lease_to_pool() {
    // `create` blocks until the caller has already timed out. The manager then
    // finishes the request with no one waiting and must put the connection back
    // in the idle list instead of leaving it leased forever.
    let src = r#"
import std.concurrent;
import std.io;
import std.pool;

struct FakeConn {
    id: Int,
    healthy: Bool,
}

fn wait_ms(ms: Int) -> () effects { concurrency } capabilities { concurrency } {
    match spawn_task(1, ms) {
        Ok(task) => if true {
            let _joined = join_task(task);
            ()
        } else {
            ()
        },
        Err(_) => (),
    }
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let created = atomic_int(0);
    let gate = atomic_int(0);
    let create_cb: Fn() -> Result[FakeConn, PoolError] effects { concurrency } = || -> Result[FakeConn, PoolError] {
        while atomic_load(gate) == 0 {
            wait_ms(1);
        };
        let prior = atomic_add(created, 1);
        Ok(FakeConn {
            id: prior + 1,
            healthy: true,
        })
    };
    let check_cb: Fn(FakeConn) -> Bool = |conn: FakeConn| -> Bool { conn.healthy };
    let destroy_cb: Fn(FakeConn) -> () = |conn: FakeConn| -> () { () };

    let pool_result: Result[Pool[FakeConn], PoolError] = new_pool(
        PoolConfig {
            min_size: 0,
            max_size: 1,
            acquire_timeout_ms: 5,
            idle_timeout_ms: 0,
            max_lifetime_ms: 0,
            health_check_ms: 0,
        },
        create_cb,
        check_cb,
        destroy_cb,
    );
    let pool: Pool[FakeConn] = match pool_result {
        Ok(p) => p,
        Err(_) => return 1,
    };

    let timed_out = match acquire(pool) {
        Ok(conn) => if true {
            release(conn);
            false
        } else {
            false
        },
        Err(err) => match err {
            Timeout => true,
            _ => false,
        },
    };
    atomic_store(gate, 1);

    let mut stats = pool_stats(pool);
    let mut polls = 0;
    while stats.created < 1 && polls < 50 {
        wait_ms(2);
        stats = pool_stats(pool);
        polls = polls + 1;
    };

    // A loaded machine can delay the manager past the 5 ms timeout. Retry:
    // a timed-out attempt must not leak the lease either.
    let mut reused_id = 0;
    let mut attempts = 0;
    while reused_id == 0 && attempts < 20 {
        reused_id = match acquire(pool) {
            Ok(conn) => if true {
                let id = conn.value.id;
                release(conn);
                id
            } else {
                0
            },
            Err(_) => 0,
        };
        attempts = attempts + 1;
    };
    close_pool(pool);

    if timed_out
        && stats.created == 1
        && stats.idle == 1
        && stats.in_use == 0
        && reused_id == 1
    {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_channel_slots_are_reclaimed_after_close() {
    // Creates and closes far more channels than are open at the same time, and
    // buffers more payloads than the 4096-slot payload table, in one process.
    let src = r#"
import std.concurrent;
import std.io;

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    // 1. close_receiver on an empty channel, 1000 times.
    let mut empty_ok = 0;
    let mut i = 0;
    while i < 1000 {
        let created: Result[(Sender[Int], Receiver[Int]), ConcurrencyError] = try_buffered_channel(1);
        match created {
            Ok(ch) => {
                let _c = close_receiver(ch.1);
                empty_ok = empty_ok + 1;
            },
            Err(_) => (),
        };
        i = i + 1;
    };

    // 2. Buffered values discarded by close_receiver: 5000 > payload table (4096).
    let mut buffered_ok = 0;
    let mut j = 0;
    while j < 5000 {
        let ch: (Sender[String], Receiver[String]) = buffered_channel(2);
        let sent = match send(ch.0, "payload") {
            Ok(_) => true,
            Err(_) => false,
        };
        if sent {
            let _c = close_receiver(ch.1);
            buffered_ok = buffered_ok + 1;
        } else {
            ()
        };
        j = j + 1;
    };

    // 3. close_sender, then drain to Closed: the last receive frees the slot.
    let mut drained_ok = 0;
    let mut k = 0;
    while k < 300 {
        let ch: (Sender[Int], Receiver[Int]) = buffered_channel(2);
        let _s1 = send(ch.0, k);
        let _s2 = send(ch.0, k + 1);
        let _c = close_sender(ch.0);
        let a = match recv(ch.1) { Ok(v) => v, Err(_) => -1 };
        let b = match recv(ch.1) { Ok(v) => v, Err(_) => -1 };
        let end_closed = match recv(ch.1) {
            Ok(_) => false,
            Err(err) => match err { Closed => true, _ => false },
        };
        if a == k && b == k + 1 && end_closed {
            drained_ok = drained_ok + 1;
        } else {
            ()
        };
        k = k + 1;
    };

    // 4. IntChannel with close_channel.
    let mut int_ok = 0;
    let mut m = 0;
    while m < 300 {
        match channel_int(1) {
            Ok(ch) => if true {
                let _c = close_channel(ch);
                int_ok = int_ok + 1;
                ()
            } else {
                ()
            },
            Err(_) => (),
        };
        m = m + 1;
    };

    print_int(empty_ok);
    print_int(buffered_ok);
    print_int(drained_ok);
    print_int(int_ok);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "1000\n5000\n300\n300\n", "stderr={stderr}");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_tasks_use_maps_sets_buffers_and_files_at_the_same_time() {
    // Every task opens and closes hundreds of objects in the tables that all
    // threads share, and checks what it reads back from its own ones.
    let src = r#"
import std.buffer;
import std.concurrent;
import std.fs;
import std.io;
import std.map;
import std.set;

fn through_file(path: String, text: String) -> Int effects { fs } capabilities { fs } {
    let written = match open_write(path) {
        Ok(file) => match file_write_str(file, text) {
            Ok(_) => true,
            Err(_) => false,
        },
        Err(_) => false,
    };
    let same = match open_read(path) {
        Ok(file) => match file_read_line(file) {
            Ok(line) => match line {
                Some(found) => found == text,
                None => false,
            },
            Err(_) => false,
        },
        Err(_) => false,
    };
    if written && same { 1 } else { 0 }
}

fn round_ok(id: Int, round: Int, path: String) -> Int effects { fs } capabilities { fs } {
    let numbers: Map[String, Int] = map.new_map();
    let other: Map[Int, String] = map.new_map();
    let seen: Set[Int] = set.new_set();
    let mut i = 0;
    while i < 12 {
        map.insert(numbers, f"n{i}", id * 1000 + i);
        map.insert(other, i, f"task {id}");
        set.add(seen, id + i % 4);
        i = i + 1;
    };
    let first = match map.get(numbers, "n11") {
        Some(value) => value == id * 1000 + 11,
        None => false,
    };
    let second = match map.get(other, 3) {
        Some(value) => value == f"task {id}",
        None => false,
    };
    let sizes = map.size(numbers) == 12 && map.size(other) == 12 && set.set_size(seen) == 4;

    let buf = new_buffer(16);
    let _written = buf_write_i64_be(buf, (id * 7 + round) as Int64);
    let _start = buf_seek(buf, 0);
    let third = match buf_read_i64_be(buf) {
        Ok(value) => value as Int == id * 7 + round,
        Err(_) => false,
    };
    let _closed = buf_close(buf);

    let file_ok = if round % 5 == 0 { through_file(path, f"task {id} round {round}") } else { 1 };
    if first && second && sizes && third { file_ok } else { 0 }
}

fn work(id: Int) -> Int effects { fs } capabilities { fs } {
    let path = f"task-{id}.txt";
    let mut ok = 0;
    let mut round = 0;
    while round < 300 {
        ok = ok + round_ok(id, round, path);
        round = round + 1;
    };
    ok
}

fn joined(result: Result[Int, ConcurrencyError]) -> Int {
    match result {
        Ok(value) => value,
        Err(_) => -1,
    }
}

fn main() -> Int effects { io, fs, concurrency } capabilities { io, fs, concurrency } {
    let a = spawn(|| -> Int { work(1) });
    let b = spawn(|| -> Int { work(2) });
    let c = spawn(|| -> Int { work(3) });
    let d = spawn(|| -> Int { work(4) });
    let ra = joined(join_value(a));
    let rb = joined(join_value(b));
    let rc = joined(join_value(c));
    let rd = joined(join_value(d));
    println_str(f"{ra} {rb} {rc} {rd}");
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "300 300 300 300\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_stale_ids_are_refused_after_their_slot_is_used_again() {
    // The table entries of a closed file, buffer and task are used again, also by
    // other tasks. The old ids are refused, and the new objects work.
    let src = r#"
import std.buffer;
import std.concurrent;
import std.fs;
import std.io;

fn refused[T, E](result: Result[T, E]) -> Int {
    match result {
        Ok(_) => 0,
        Err(_) => 1,
    }
}

fn accepted[T, E](result: Result[T, E]) -> Int {
    1 - refused(result)
}

// Opens and closes objects, so that other tasks use the free slots too.
fn churn() -> Int effects { fs } capabilities { fs } {
    let mut i = 0;
    while i < 200 {
        let buf = new_buffer(8);
        let _closed_buffer = buf_close(buf);
        let Ok(file) = open_read("stale.txt") else { return 0; };
        let _closed_file = file_close(file);
        i = i + 1;
    };
    1
}

fn main() -> Int effects { io, fs, concurrency } capabilities { io, fs, concurrency } {
    // Slot 0 of each table is used, closed and used again.
    let Ok(old_file) = open_write("stale.txt") else { return 1; };
    let old_file_id = old_file.handle;
    let file_closed = accepted(file_close(old_file));
    let Ok(new_file) = open_write("stale.txt") else { return 1; };
    let file_reused = if new_file.handle % 4294967296 == old_file_id && new_file.handle != old_file_id { 1 } else { 0 };
    let file_refused = refused(file_write_str(FileHandle { handle: old_file_id }, "old")) + refused(file_close(FileHandle { handle: old_file_id }));
    let file_works = accepted(file_write_str(new_file, "new"));

    let old_buffer = new_buffer(8);
    let old_buffer_id = old_buffer.handle;
    let buffer_closed = accepted(buf_close(old_buffer));
    let new_buf = new_buffer(8);
    let buffer_reused = if new_buf.handle != old_buffer_id { 1 } else { 0 };
    let buffer_refused = refused(buf_seek(ByteBuffer { handle: old_buffer_id }, 0));
    let buffer_works = accepted(buf_seek(new_buf, 0));

    let first: Task[Int] = spawn(|| -> Int { churn() });
    let first_id = first.handle;
    let second: Task[Int] = spawn(|| -> Int { churn() });
    let tasks_joined = accepted(join_value(first)) + accepted(join_value(second));
    let third: Task[Int] = spawn(|| -> Int { churn() });
    let old_task: Task[Int] = Task { handle: first_id };
    let task_refused = refused(join_value(old_task));
    let task_works = accepted(join_value(third));

    let still_refused = refused(file_close(FileHandle { handle: old_file_id })) + refused(buf_seek(ByteBuffer { handle: old_buffer_id }, 0));
    println_str(f"{file_closed}{file_reused}{file_refused}{file_works} {buffer_closed}{buffer_reused}{buffer_refused}{buffer_works} {tasks_joined}{task_refused}{task_works} {still_refused}");
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_in_std(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "1121 1111 211 2\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_channel_stale_handle_after_slot_reuse_fails_closed() {
    // An id kept after its channel was released must not reach the new channel
    // that reuses the slot: operations fail with Closed and the new channel stays
    // empty. A `Sender` made of an id is no owner of the channel.
    let src = r#"
import std.concurrent;
import std.io;

fn conc_code(err: ConcurrencyError) -> Int {
    match err {
        NotFound => 1,
        Timeout => 2,
        Cancelled => 3,
        InvalidInput => 4,
        Panic => 5,
        Closed => 6,
        Io => 7,
    }
}

fn chan_code(err: ChannelError) -> Int {
    match err {
        Closed => 6,
        Full => 8,
        Empty => 9,
        Timeout => 2,
    }
}

fn id_of_a_channel() -> Int effects { concurrency } capabilities { concurrency } {
    let ends: (Sender[Int], Receiver[Int]) = buffered_channel(4);
    ends.0.handle
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let id = id_of_a_channel();
    let old: (Sender[Int], Receiver[Int]) = (Sender { handle: id }, Receiver { handle: id });

    // The first 4096 slots have ids with the slot in the low 12 bits.
    let fresh: (Sender[Int], Receiver[Int]) = buffered_channel(4);
    let reused = fresh.0.handle % 4096 == id % 4096 && fresh.0.handle != id;

    let stale_send = match send(old.0, 99) {
        Ok(_) => 0,
        Err(err) => chan_code(err),
    };
    let stale_try_send = match try_send(old.0, 98) {
        Ok(_) => 0,
        Err(err) => chan_code(err),
    };
    let stale_recv = match recv_timeout(old.1, 5) {
        Ok(_) => 0,
        Err(err) => chan_code(err),
    };
    let stale_int_send = match send_int(IntChannel { handle: old.0.handle }, 7, 5) {
        Ok(_) => 0,
        Err(err) => conc_code(err),
    };
    let stale_close = match close_sender(old.0) {
        Ok(_) => 1,
        Err(err) => 100 + conc_code(err),
    };
    let fresh_empty = match try_recv(fresh.1) {
        Ok(_) => 0,
        Err(err) => chan_code(err),
    };
    let fresh_send = match send(fresh.0, 5) { Ok(_) => 1, Err(_) => 0 };
    let fresh_value = match recv(fresh.1) { Ok(v) => v, Err(_) => -1 };
    let _cf = close_receiver(fresh.1);

    let missing = match close_channel(IntChannel { handle: 4096 * 5000 + 9 }) {
        Ok(_) => 0,
        Err(err) => conc_code(err),
    };

    print_int(if reused { 1 } else { 0 });
    print_int(stale_send);
    print_int(stale_try_send);
    print_int(stale_recv);
    print_int(stale_int_send);
    print_int(stale_close);
    print_int(fresh_empty);
    print_int(fresh_send);
    print_int(fresh_value);
    print_int(missing);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_in_std(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "1\n6\n6\n6\n6\n1\n9\n1\n5\n1\n", "stderr={stderr}");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_channel_exhaustion_reports_error_and_recovers() {
    // The program sets a limit of 128 channels. The next creation fails with Io
    // (or a closed channel from `buffered_channel`) until the last end of a channel goes.
    let src = r#"
import std.concurrent;
import std.io;
import std.vec;

fn conc_code(err: ConcurrencyError) -> Int {
    match err {
        NotFound => 1,
        Timeout => 2,
        Cancelled => 3,
        InvalidInput => 4,
        Panic => 5,
        Closed => 6,
        Io => 7,
    }
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let mut open: Vec[Receiver[Int]] = vec.new_vec();
    let mut failure = 0;
    let mut opened = 0;
    while failure == 0 && opened < 200 {
        let created: Result[(Sender[Int], Receiver[Int]), ConcurrencyError] = try_buffered_channel(1);
        match created {
            Ok(ch) => if true {
                open = vec.push(open, ch.1);
                opened = opened + 1;
                ()
            } else {
                ()
            },
            Err(err) => if true {
                failure = conc_code(err);
                ()
            } else {
                ()
            },
        };
    };
    let refused = buffered_channel::[Int](1);
    let refused_send = match send(refused.0, 1) { Ok(_) => 1, Err(err) => match err { Closed => 0, _ => 2 } };
    let bad_capacity: Result[(Sender[Int], Receiver[Int]), ConcurrencyError] = try_buffered_channel(0);
    let bad_capacity_code = match bad_capacity {
        Ok(_) => 0,
        Err(err) => conc_code(err),
    };

    // Free one slot; creation works again.
    open = vec.remove_at(open, 0);
    let again: Result[(Sender[Int], Receiver[Int]), ConcurrencyError] = try_buffered_channel(1);
    let again_ok = match again {
        Ok(ch) => if true {
            let _ca = close_receiver(ch.1);
            1
        } else {
            0
        },
        Err(_) => 0,
    };
    open = vec.new_vec();
    let after: Result[(Sender[Int], Receiver[Int]), ConcurrencyError] = try_buffered_channel(1);
    let after_ok = match after { Ok(_) => 1, Err(_) => 0 };

    print_int(opened);
    print_int(failure);
    print_int(refused_send);
    print_int(bad_capacity_code);
    print_int(again_ok);
    print_int(after_ok);
    0
}
"#;
    let envs = [("AIC_RT_LIMIT_CONC_CHANNELS", "128")];
    let (code, stdout, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(src, &[], "", &envs, |_| {});
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "128\n7\n0\n4\n1\n1\n", "stderr={stderr}");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_channel_blocked_receiver_releases_slot_after_close() {
    // A receiver blocked on a channel wakes with Closed when the sender closes it,
    // and the slot is released once the waiter leaves.
    let src = r#"
import std.concurrent;
import std.io;

fn wait_ms(ms: Int) -> () effects { concurrency } capabilities { concurrency } {
    match spawn_task(1, ms) {
        Ok(task) => if true {
            let _joined = join_task(task);
            ()
        } else {
            ()
        },
        Err(_) => (),
    }
}

fn blocking_recv_code(rx: Receiver[Int]) -> Int effects { concurrency } capabilities { concurrency } {
    match recv_timeout(rx, 5000) {
        Ok(_) => 1,
        Err(err) => match err {
            Closed => 6,
            Timeout => 2,
            _ => 3,
        },
    }
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let mut woke_closed = 0;
    let mut round = 0;
    while round < 150 {
        let ch: (Sender[Int], Receiver[Int]) = buffered_channel(1);
        let rx = ch.1;
        let waiter: Task[Int] = spawn(|| -> Int { blocking_recv_code(rx) });
        wait_ms(1);
        let _c = close_sender(ch.0);
        let out = match join_value(waiter) {
            Ok(v) => v,
            Err(_) => 0,
        };
        if out == 6 {
            woke_closed = woke_closed + 1;
        } else {
            ()
        };
        round = round + 1;
    };
    print_int(woke_closed);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "150\n", "stderr={stderr}");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_pool_many_acquire_release_and_stats_calls_do_not_leak() {
    // Every acquire round and pool_stats call opens a reply channel. 500 calls in
    // one process need released reply channel slots.
    let src = r#"
import std.concurrent;
import std.io;
import std.pool;

struct FakeConn {
    id: Int,
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let created = atomic_int(0);
    let create_cb: Fn() -> Result[FakeConn, PoolError] effects { concurrency } = || -> Result[FakeConn, PoolError] {
        let prior = atomic_add(created, 1);
        Ok(FakeConn { id: prior + 1 })
    };
    let check_cb: Fn(FakeConn) -> Bool = |conn: FakeConn| -> Bool { conn.id > 0 };
    let destroy_cb: Fn(FakeConn) -> () = |conn: FakeConn| -> () { () };
    let pool: Pool[FakeConn] = match new_pool(
        PoolConfig {
            min_size: 0,
            max_size: 2,
            acquire_timeout_ms: 2000,
            idle_timeout_ms: 0,
            max_lifetime_ms: 0,
            health_check_ms: 0,
        },
        create_cb,
        check_cb,
        destroy_cb,
    ) {
        Ok(p) => p,
        Err(_) => return 1,
    };

    let mut acquired = 0;
    let mut stats_ok = 0;
    let mut i = 0;
    while i < 250 {
        match acquire(pool) {
            Ok(conn) => if true {
                release(conn);
                acquired = acquired + 1;
                ()
            } else {
                ()
            },
            Err(_) => (),
        };
        let stats = pool_stats(pool);
        if stats.total >= 1 && stats.total <= 2 {
            stats_ok = stats_ok + 1;
        } else {
            ()
        };
        i = i + 1;
    };
    // Let the manager apply the last release before the final check.
    let mut final_stats = pool_stats(pool);
    let mut polls = 0;
    while final_stats.in_use != 0 && polls < 100 {
        final_stats = pool_stats(pool);
        polls = polls + 1;
    };
    close_pool(pool);

    print_int(acquired);
    print_int(stats_ok);
    print_int(final_stats.in_use);
    print_int(if final_stats.total <= 2 { 1 } else { 0 });
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "250\n250\n0\n1\n", "stderr={stderr}");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_structured_group_timeout_and_select_first_are_stable() {
    let src = r#"
import std.io;
import std.concurrent;
import std.vec;

fn err_code(err: ConcurrencyError) -> Int {
    match err {
        NotFound => 1,
        Timeout => 2,
        Cancelled => 3,
        InvalidInput => 4,
        Panic => 5,
        Closed => 6,
        Io => 7,
    }
}

fn group_values_ok(values: Vec[Int]) -> Int effects { env } capabilities { env  } {
    let a = match vec.get(values, 0) {
        Some(v) => if v == 2 { 1 } else { 0 },
        None => 0,
    };
    let b = match vec.get(values, 1) {
        Some(v) => if v == 4 { 1 } else { 0 },
        None => 0,
    };
    let c = match vec.get(values, 2) {
        Some(v) => if v == 6 { 1 } else { 0 },
        None => 0,
    };
    if a + b + c == 3 { 1 } else { 0 }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env  } {
    let grouped = spawn_group(vec.range(1, 4), 10);
    let group_ok = match grouped {
        Ok(values) => group_values_ok(values),
        Err(_) => 0,
    };

    let Ok(slow) = spawn_task(21, 120) else { return 1; };
    let timeout_code = match timeout_task(slow, 5) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let Ok(t0) = spawn_task(1, 80) else { return 1; };
    let Ok(t1) = spawn_task(9, 5) else { return 1; };
    let Ok(t2) = spawn_task(3, 90) else { return 1; };
    let mut race: Vec[Task[Int]] = vec.new_vec();
    race = vec.push(race, t0);
    race = vec.push(race, t1);
    race = vec.push(race, t2);

    let first_ok = match select_first(race, 200) {
        Ok(selection) => if selection.task_index == 1 && selection.value == 18 { 1 } else { 0 },
        Err(_) => 0,
    };
    let drained_after_select =
        (match join_task(t0) { Ok(_) => 0, Err(err) => if err_code(err) == 1 { 1 } else { 0 } }) +
        (match join_task(t1) { Ok(_) => 0, Err(err) => if err_code(err) == 1 { 1 } else { 0 } }) +
        (match join_task(t2) { Ok(_) => 0, Err(err) => if err_code(err) == 1 { 1 } else { 0 } });

    let empty_tasks: Vec[Task[Int]] = vec.new_vec();
    let invalid_empty = match select_first(empty_tasks, 20) {
        Ok(_) => 0,
        Err(err) => if err_code(err) == 4 { 1 } else { 0 },
    };

    if group_ok == 1 && timeout_code == 2 && first_ok == 1 &&
        drained_after_select == 3 && invalid_empty == 1 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_spawn_ten_cancel_three_collect_seven() {
    let src = r#"
import std.io;
import std.concurrent;
import std.vec;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn err_code(err: ConcurrencyError) -> Int {
    match err {
        NotFound => 1,
        Timeout => 2,
        Cancelled => 3,
        InvalidInput => 4,
        Panic => 5,
        Closed => 6,
        Io => 7,
    }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env  } {
    let mut tasks: Vec[Task[Int]] = vec.new_vec();
    let mut i = 0;
    while i < 10 {
        // The first three run until they are cancelled.
        let delay_ms = if i < 3 { 60000 } else { 40 + i };
        tasks = match spawn_task(i + 1, delay_ms) {
            Ok(task) => vec.push(tasks, task),
            Err(_) => tasks,
        };
        i = i + 1;
    };

    let mut cancel_ok = 0;
    let mut c = 0;
    while c < 3 {
        cancel_ok = cancel_ok + match vec.get(tasks, c) {
            Some(task) => match cancel_task(task) {
                Ok(done) => bool_to_int(done),
                Err(_) => 0,
            },
            None => 0,
        };
        c = c + 1;
    };

    let mut cancelled = 0;
    let mut completed = 0;
    let mut sum = 0;
    let mut j = 0;
    while j < 10 {
        let join_value_or_err = match vec.get(tasks, j) {
            Some(task) => match join_task(task) {
                Ok(v) => v,
                Err(err) => 0 - err_code(err),
            },
            None => 0 - 7,
        };
        if join_value_or_err >= 0 {
            completed = completed + 1;
            sum = sum + join_value_or_err;
        } else {
            let join_code = 0 - join_value_or_err;
            cancelled = if join_code == 3 {
                cancelled + 1
            } else {
                cancelled
            };
        };
        j = j + 1;
    };

    if cancel_ok == 3 && cancelled == 3 && completed == 7 && sum > 0 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_proc_run_pipe_spawn_wait_and_kill() {
    let src = r#"
import std.proc;
import std.string;

fn main() -> Int effects { proc, env } capabilities { proc, env  } {
    let run_out = match run("echo out; echo err 1>&2; exit 7") {
        Ok(out) => out,
        Err(_) => ProcResult { status: proc_nonnegative_int_to_i32(99), stdout: "", stderr: "" },
    };
    let pipe_out = match pipe("echo 42", "cat") {
        Ok(out) => out,
        Err(_) => ProcResult { status: proc_nonnegative_int_to_i32(99), stdout: "", stderr: "" },
    };
    let spawned = match spawn("exit 5") {
        Ok(handle) => handle,
        Err(_) => return 1,
    };
    let waited = match wait(spawned) {
        Ok(code) => code,
        Err(_) => -1,
    };
    let kill_missing = match kill(ProcHandle { handle: 999999 }) {
        Ok(_) => 0,
        Err(err) => match err {
            UnknownProcess => 1,
            _ => 0,
        },
    };

    let run_status_ok = if run_out.status == proc_nonnegative_int_to_i32(7) { 1 } else { 0 };
    let run_stdout_ok = if len(run_out.stdout) > 0 { 1 } else { 0 };
    let run_stderr_ok = if len(run_out.stderr) > 0 { 1 } else { 0 };
    let pipe_ok = if pipe_out.status == proc_nonnegative_int_to_i32(0) && len(pipe_out.stdout) > 0 { 1 } else { 0 };
    let wait_ok = if waited == 5 { 1 } else { 0 };

    if run_status_ok + run_stdout_ok + run_stderr_ok + pipe_ok + wait_ok + kill_missing == 6 {
        42
    } else {
        0
    }
}
"#;
    let (code, stdout, stderr) = compile_and_run_in_std(src);
    assert_eq!(code, 42, "stderr={stderr}");
    assert_eq!(stdout, "");
}

#[cfg(target_os = "windows")]
#[test]
fn exec_proc_run_pipe_spawn_wait_and_kill() {
    let src = r#"
import std.proc;
import std.string;

fn main() -> Int effects { proc, env } capabilities { proc, env  } {
    let run_out = match run("echo out & echo err 1>&2 & exit /B 7") {
        Ok(out) => out,
        Err(_) => ProcResult { status: proc_nonnegative_int_to_i32(99), stdout: "", stderr: "" },
    };
    let pipe_out = match pipe("echo 42", "findstr 42") {
        Ok(out) => out,
        Err(_) => ProcResult { status: proc_nonnegative_int_to_i32(99), stdout: "", stderr: "" },
    };
    let spawned = match spawn("exit /B 5") {
        Ok(handle) => handle,
        Err(_) => return 1,
    };
    let waited = match wait(spawned) {
        Ok(code) => code,
        Err(_) => -1,
    };
    let kill_missing = match kill(ProcHandle { handle: 999999 }) {
        Ok(_) => 0,
        Err(err) => match err {
            UnknownProcess => 1,
            _ => 0,
        },
    };

    let run_status_ok = if run_out.status == proc_nonnegative_int_to_i32(7) { 1 } else { 0 };
    let run_stdout_ok = if string.contains(run_out.stdout, "out") { 1 } else { 0 };
    let run_stderr_ok = if string.contains(run_out.stderr, "err") { 1 } else { 0 };
    let pipe_ok = if pipe_out.status == proc_nonnegative_int_to_i32(0) && string.contains(pipe_out.stdout, "42") { 1 } else { 0 };
    let wait_ok = if waited == 5 { 1 } else { 0 };

    if run_status_ok + run_stdout_ok + run_stderr_ok + pipe_ok + wait_ok + kill_missing == 6 {
        42
    } else {
        0
    }
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 42, "stderr={stderr}");
    assert_eq!(stdout, "");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_proc_run_with_stdin_env_cwd_and_timeout() {
    let src = r#"
import std.proc;
import std.string;
import std.vec;

fn invalid_input_code(err: ProcError) -> Int {
    match err {
        InvalidInput => 1,
        _ => 0,
    }
}

fn main() -> Int effects { proc, env } capabilities { proc, env  } {
    let opts = RunOptions {
        stdin: "from-stdin",
        cwd: "workdir",
        env: vec.vec_of("AIC_PROC_ENV=from-env"),
        timeout_ms: 0,
    };
    let out = match run_with("cat input.txt; printf '|'; printf \"$AIC_PROC_ENV\"; printf '|'; cat", opts) {
        Ok(value) => value,
        Err(_) => ProcResult { status: proc_nonnegative_int_to_i32(99), stdout: "", stderr: "" },
    };

    let empty_env: Vec[String] = vec.new_vec();
    let timeout_opts = RunOptions {
        stdin: "",
        cwd: "",
        env: empty_env,
        timeout_ms: 50,
    };
    let run_with_timeout = match run_with("sleep 2", timeout_opts) {
        Ok(value) => if value.status == 124 { 1 } else { 0 },
        Err(_) => 0,
    };
    let run_timeout_ok = match run_timeout("sleep 2", 50) {
        Ok(value) => if value.status == 124 { 1 } else { 0 },
        Err(_) => 0,
    };
    let invalid_timeout = match run_timeout("echo ok", -1) {
        Ok(_) => 0,
        Err(err) => invalid_input_code(err),
    };

    let run_with_ok = if out.status == 0 &&
        string.contains(out.stdout, "cwd-data|from-env|from-stdin") &&
        len(out.stderr) == 0 {
        1
    } else {
        0
    };

    if run_with_ok + run_with_timeout + run_timeout_ok + invalid_timeout == 4 {
        42
    } else {
        0
    }
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_setup(src, |root| {
        let workdir = root.join("workdir");
        fs::create_dir_all(&workdir).expect("mkdir workdir");
        fs::write(workdir.join("input.txt"), "cwd-data").expect("write workdir input");
    });
    assert_eq!(code, 42, "stderr={stderr}");
    assert_eq!(stdout, "");
}

#[cfg(target_os = "windows")]
#[test]
fn exec_proc_run_with_stdin_env_cwd_and_timeout() {
    let src = r#"
import std.proc;
import std.string;
import std.vec;

fn invalid_input_code(err: ProcError) -> Int {
    match err {
        InvalidInput => 1,
        _ => 0,
    }
}

fn main() -> Int effects { proc, env } capabilities { proc, env  } {
    let opts = RunOptions {
        stdin: "from-stdin",
        cwd: "workdir",
        env: vec.vec_of("AIC_PROC_ENV=from-env"),
        timeout_ms: 0,
    };
    let out = match run_with("type input.txt & set /p =\"|\" <NUL & set /p =\"%AIC_PROC_ENV%|\" <NUL & findstr \"^\"", opts) {
        Ok(value) => value,
        Err(_) => ProcResult { status: proc_nonnegative_int_to_i32(99), stdout: "", stderr: "" },
    };

    let empty_env: Vec[String] = vec.new_vec();
    let timeout_opts = RunOptions {
        stdin: "",
        cwd: "",
        env: empty_env,
        timeout_ms: 50,
    };
    let run_with_timeout = match run_with("ping -n 6 127.0.0.1 >NUL", timeout_opts) {
        Ok(value) => if value.status == 124 { 1 } else { 0 },
        Err(_) => 0,
    };
    let run_timeout_ok = match run_timeout("ping -n 6 127.0.0.1 >NUL", 50) {
        Ok(value) => if value.status == 124 { 1 } else { 0 },
        Err(_) => 0,
    };
    let invalid_timeout = match run_timeout("echo ok", -1) {
        Ok(_) => 0,
        Err(err) => invalid_input_code(err),
    };

    let run_with_ok = if out.status == 0 &&
        string.contains(out.stdout, "cwd-data|from-env|from-stdin") &&
        len(out.stderr) == 0 {
        1
    } else {
        0
    };

    // Each check sets one bit so a failure reports which check broke.
    100 + run_with_ok + 2 * run_with_timeout + 4 * run_timeout_ok + 8 * invalid_timeout
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_setup(src, |root| {
        let workdir = root.join("workdir");
        fs::create_dir_all(&workdir).expect("mkdir workdir");
        fs::write(workdir.join("input.txt"), "cwd-data").expect("write workdir input");
    });
    assert_eq!(
        code, 115,
        "bits over 100: 1=run_with stdin/env/cwd, 2=run_with timeout, 4=run_timeout, 8=invalid timeout; stderr={stderr}"
    );
    assert_eq!(stdout, "");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_proc_pipe_chain_is_running_and_current_pid() {
    let src = r#"
import std.proc;
import std.string;
import std.vec;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn invalid_input_code(err: ProcError) -> Int {
    match err {
        InvalidInput => 1,
        _ => 0,
    }
}

fn main() -> Int effects { proc, env } capabilities { proc, env  } {
    let mut stages: Vec[String] = vec.vec_of("echo beta");
    stages = vec.push(stages, "tr a-z A-Z");
    let chained = match pipe_chain(stages) {
        Ok(out) => out,
        Err(_) => ProcResult { status: proc_nonnegative_int_to_i32(99), stdout: "", stderr: "" },
    };
    let chain_ok = if chained.status == proc_nonnegative_int_to_i32(0) && string.contains(chained.stdout, "BETA") { 1 } else { 0 };
    let empty_stages: Vec[String] = vec.new_vec();
    let empty_chain = match pipe_chain(empty_stages) {
        Ok(_) => 0,
        Err(err) => invalid_input_code(err),
    };

    let handle = match spawn("sleep 1") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let running_now = match is_running(handle) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let second_name = ProcHandle { handle: handle.handle };
    let waited = match wait(handle) {
        Ok(code) => if code == 0 { 1 } else { 0 },
        Err(_) => 0,
    };
    let running_after_wait = match is_running(second_name) {
        Ok(_) => 0,
        Err(err) => match err {
            UnknownProcess => 1,
            _ => 0,
        },
    };
    let pid_ok = match current_pid() {
        Ok(pid) => if pid > 1 { 1 } else { 0 },
        Err(_) => 0,
    };

    if chain_ok + empty_chain + running_now + waited + running_after_wait + pid_ok == 6 {
        42
    } else {
        0
    }
}
"#;
    let (code, stdout, stderr) = compile_and_run_in_std(src);
    assert_eq!(code, 42, "stderr={stderr}");
    assert_eq!(stdout, "");
}

#[cfg(target_os = "windows")]
#[test]
fn exec_proc_pipe_chain_is_running_and_current_pid() {
    let src = r#"
import std.proc;
import std.string;
import std.vec;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn invalid_input_code(err: ProcError) -> Int {
    match err {
        InvalidInput => 1,
        _ => 0,
    }
}

fn main() -> Int effects { proc, env } capabilities { proc, env  } {
    let mut stages: Vec[String] = vec.vec_of("echo beta");
    stages = vec.push(stages, "findstr beta");
    let chained = match pipe_chain(stages) {
        Ok(out) => out,
        Err(_) => ProcResult { status: proc_nonnegative_int_to_i32(99), stdout: "", stderr: "" },
    };
    let chain_ok = if chained.status == proc_nonnegative_int_to_i32(0) && string.contains(chained.stdout, "beta") { 1 } else { 0 };
    let empty_stages: Vec[String] = vec.new_vec();
    let empty_chain = match pipe_chain(empty_stages) {
        Ok(_) => 0,
        Err(err) => invalid_input_code(err),
    };

    let handle = match spawn("ping -n 6 127.0.0.1 >NUL") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let running_now = match is_running(handle) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let second_name = ProcHandle { handle: handle.handle };
    let waited = match wait(handle) {
        Ok(code) => if code == 0 { 1 } else { 0 },
        Err(_) => 0,
    };
    let running_after_wait = match is_running(second_name) {
        Ok(_) => 0,
        Err(err) => match err {
            UnknownProcess => 1,
            _ => 0,
        },
    };
    let pid_ok = match current_pid() {
        Ok(pid) => if pid > 1 { 1 } else { 0 },
        Err(_) => 0,
    };

    if chain_ok + empty_chain + running_now + waited + running_after_wait + pid_ok == 6 {
        42
    } else {
        0
    }
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 42, "stderr={stderr}");
    assert_eq!(stdout, "");
}

#[test]
fn exec_net_tcp_loopback_echo() {
    let src = r#"
import std.io;
import std.net;
import std.string;
import std.bytes;

fn main() -> Int effects { io, net } capabilities { io, net  } {
    let listener = match tcp_listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let listen_addr = match tcp_local_addr(listener) {
        Ok(addr) => addr,
        Err(_) => "",
    };
    let client = match tcp_connect(listen_addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let server = match tcp_accept(listener, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let sent = match tcp_send(client, bytes.from_string("ping")) {
        Ok(n) => n,
        Err(_) => 0,
    };
    let received = match tcp_recv(server, 16, 1000) {
        Ok(text) => text,
        Err(_) => bytes.empty(),
    };
    let closed_client = match tcp_close(client) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_server = match tcp_close(server) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_listener = match tcp_close(listener) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    if sent == 4 && bytes.byte_len(received) == 4 && closed_client + closed_server + closed_listener == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_net_typed_endpoint_wrappers_and_compat_boundaries_are_deterministic() {
    let src = r#"
import std.io;
import std.net;
import std.bytes;
import std.string;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn is_invalid_input(err: NetError) -> Bool {
    match err {
        InvalidInput => true,
        _ => false,
    }
}

fn main() -> Int effects { io, net } capabilities { io, net  } {
    let listener = match tcp_listen_host_port("127.0.0.1", 0u16) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let typed_local: (String, NetPortU16) = match tcp_local_endpoint(listener) {
        Ok(endpoint) => endpoint,
        Err(_) => ("", 0u16),
    };
    let (typed_host, typed_port) = typed_local;
    let typed_host_ok = bool_to_int(string.len(typed_host) > 0);
    let typed_port_ok = bool_to_int(typed_port <= 65535u16);

    let typed_client = match tcp_connect_host_port(typed_host, typed_port, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let typed_server = match tcp_accept(listener, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let typed_send_ok = match tcp_send(typed_client, bytes.from_string("hp")) {
        Ok(sent) => bool_to_int(sent == 2),
        Err(_) => 0,
    };
    let typed_recv_ok = match tcp_recv(typed_server, 16, 1000) {
        Ok(payload) => bool_to_int(bytes.compare_bytes(payload, bytes.from_string("hp")) == 0),
        Err(_) => 0,
    };
    let typed_close =
        (match tcp_close(typed_client) {
            Ok(_) => 1,
            Err(_) => 0,
        }) +
        (match tcp_close(typed_server) {
            Ok(_) => 1,
            Err(_) => 0,
        });

    let legacy_addr = net_format_host_port("127.0.0.1", typed_port);
    let compat_client = match tcp_connect(legacy_addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let compat_server = match tcp_accept(listener, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let compat_send_ok = match tcp_send(compat_client, bytes.from_string("lg")) {
        Ok(sent) => bool_to_int(sent == 2),
        Err(_) => 0,
    };
    let compat_recv_ok = match tcp_recv(compat_server, 16, 1000) {
        Ok(payload) => bool_to_int(bytes.compare_bytes(payload, bytes.from_string("lg")) == 0),
        Err(_) => 0,
    };
    let compat_close =
        (match tcp_close(compat_client) {
            Ok(_) => 1,
            Err(_) => 0,
        }) +
        (match tcp_close(compat_server) {
            Ok(_) => 1,
            Err(_) => 0,
        });

    let parse_malformed = match net_parse_host_port("127.0.0.1") {
        Err(err) => bool_to_int(is_invalid_input(err)),
        _ => 0,
    };
    let parse_out_of_range = match net_parse_host_port("127.0.0.1:70000") {
        Err(err) => bool_to_int(is_invalid_input(err)),
        _ => 0,
    };
    let parse_negative = match net_parse_host_port("127.0.0.1:-1") {
        Err(err) => bool_to_int(is_invalid_input(err)),
        _ => 0,
    };
    let parse_roundtrip = match net_parse_host_port(legacy_addr) {
        Ok(endpoint) => bool_to_int(endpoint.1 == typed_port),
        Err(_) => 0,
    };

    let udp = match udp_bind_host_port("127.0.0.1", 0u16) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let udp_close_ok = match udp_close(udp) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    let listener_close = match tcp_close(listener) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    let score =
        typed_host_ok +
        typed_port_ok +
        typed_send_ok +
        typed_recv_ok +
        typed_close +
        compat_send_ok +
        compat_recv_ok +
        compat_close +
        parse_malformed +
        parse_out_of_range +
        parse_negative +
        parse_roundtrip +
        udp_close_ok +
        listener_close;

    if score == 16 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_net_tcp_socket_tuning_roundtrip_and_negative_paths() {
    let src = r#"
import std.io;
import std.net;
import std.string;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn is_invalid_input(err: NetError) -> Bool {
    match err {
        InvalidInput => true,
        _ => false,
    }
}

fn is_io(err: NetError) -> Bool {
    match err {
        Io => true,
        _ => false,
    }
}

fn is_io_or_invalid(err: NetError) -> Bool {
    match err {
        Io => true,
        InvalidInput => true,
        ConnectionClosed => true,
        _ => false,
    }
}

fn option_bool_score(set_result: Result[Bool, NetError], get_result: Result[Bool, NetError], expected: Bool) -> Int {
    match set_result {
        Ok(done) => if done {
            match get_result {
                Ok(value) => bool_to_int(value == expected),
                Err(err) => bool_to_int(is_io_or_invalid(err)),
            }
        } else {
            0
        },
        Err(err) => bool_to_int(is_io(err)),
    }
}

fn option_int_score(set_result: Result[Bool, NetError], get_result: Result[Int, NetError]) -> Int {
    match set_result {
        Ok(done) => if done {
            match get_result {
                Ok(size_bytes) => bool_to_int(size_bytes > 0),
                Err(err) => bool_to_int(is_io_or_invalid(err)),
            }
        } else {
            0
        },
        Err(err) => bool_to_int(is_io(err)),
    }
}

fn option_u32_score(set_result: Result[Bool, NetError], get_result: Result[UInt32, NetError]) -> Int {
    match set_result {
        Ok(done) => if done {
            match get_result {
                Ok(size_bytes) => bool_to_int(size_bytes > 0u32),
                Err(err) => bool_to_int(is_io_or_invalid(err)),
            }
        } else {
            0
        },
        Err(err) => bool_to_int(is_io(err)),
    }
}

fn option_addr_score(result: Result[String, NetError]) -> Int {
    match result {
        Ok(addr) => bool_to_int(len(addr) > 0),
        Err(err) => bool_to_int(is_io(err)),
    }
}

fn main() -> Int effects { io, net } capabilities { io, net } {
    let listener = match tcp_listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let listen_addr = match tcp_local_addr(listener) {
        Ok(addr) => addr,
        Err(_) => "",
    };
    let client = match tcp_connect(listen_addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let server = match tcp_accept(listener, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let nodelay_ok = option_bool_score(
        tcp_stream_set_nodelay(client, true),
        tcp_stream_get_nodelay(client),
        true,
    );
    let keepalive_ok = option_bool_score(
        tcp_set_keepalive(server, true),
        tcp_get_keepalive(server),
        true,
    );
    let keepalive_idle_ok = option_int_score(
        tcp_set_keepalive_idle_secs(server, 30),
        tcp_get_keepalive_idle_secs(server),
    );
    let keepalive_idle_u32_ok = option_u32_score(
        tcp_set_keepalive_idle_secs_u32(server, 30u32),
        tcp_get_keepalive_idle_secs_u32(server),
    );
    let keepalive_interval_ok = option_int_score(
        tcp_stream_set_keepalive_interval_secs(client, 10),
        tcp_stream_get_keepalive_interval_secs(client),
    );
    let keepalive_interval_u32_ok = option_u32_score(
        tcp_stream_set_keepalive_interval_secs_u32(client, 10u32),
        tcp_stream_get_keepalive_interval_secs_u32(client),
    );
    let keepalive_count_ok = option_int_score(
        tcp_set_keepalive_count(client, 5),
        tcp_get_keepalive_count(client),
    );
    let keepalive_count_u32_ok = option_u32_score(
        tcp_set_keepalive_count_u32(client, 5u32),
        tcp_get_keepalive_count_u32(client),
    );
    let send_buffer_ok = option_int_score(
        tcp_set_send_buffer_size(client, 8192),
        tcp_get_send_buffer_size(client),
    );
    let send_buffer_u32_ok = option_u32_score(
        tcp_set_send_buffer_size_u32(client, 8192u32),
        tcp_get_send_buffer_size_u32(client),
    );
    let recv_buffer_ok = option_int_score(
        tcp_stream_set_recv_buffer_size(server, 8192),
        tcp_stream_get_recv_buffer_size(server),
    );
    let recv_buffer_u32_ok = option_u32_score(
        tcp_stream_set_recv_buffer_size_u32(server, 8192u32),
        tcp_stream_get_recv_buffer_size_u32(server),
    );
    let peer_addr_ok = option_addr_score(tcp_stream_peer_addr(client));

    let shutdown_write_ok = match tcp_stream_shutdown_write(client) {
        Ok(done) => bool_to_int(done),
        Err(err) => bool_to_int(is_io_or_invalid(err)),
    };
    let shutdown_read_ok = match tcp_stream_shutdown_read(server) {
        Ok(done) => bool_to_int(done),
        Err(err) => bool_to_int(is_io_or_invalid(err)),
    };
    let shutdown_both_ok = match tcp_shutdown(server) {
        Ok(done) => bool_to_int(done),
        Err(err) => bool_to_int(is_io_or_invalid(err)),
    };

    let invalid_size_ok = match tcp_set_send_buffer_size(client, 0) {
        Err(err) => bool_to_int(is_invalid_input(err)),
        _ => 0,
    };
    let invalid_keepalive_ok = match tcp_set_keepalive_idle_secs(client, 0) {
        Err(err) => bool_to_int(is_invalid_input(err)),
        _ => 0,
    };
    let invalid_keepalive_u32_range_ok = match tcp_set_keepalive_idle_secs_u32(client, 2147483648u32) {
        Err(err) => bool_to_int(is_invalid_input(err)),
        _ => 0,
    };
    let invalid_send_buffer_u32_range_ok = match tcp_set_send_buffer_size_u32(client, 2147483648u32) {
        Err(err) => bool_to_int(is_invalid_input(err)),
        _ => 0,
    };
    let wrong_handle_ok = match tcp_set_nodelay(TcpStream { handle: listener.handle }, true) {
        Err(err) => bool_to_int(is_invalid_input(err)),
        _ => 0,
    };
    let wrong_peer_ok = match tcp_peer_addr(TcpStream { handle: listener.handle }) {
        Err(err) => bool_to_int(is_invalid_input(err)),
        _ => 0,
    };
    let wrong_shutdown_ok = match tcp_shutdown(TcpStream { handle: listener.handle }) {
        Err(err) => bool_to_int(is_invalid_input(err)),
        _ => 0,
    };

    let close_ok = match tcp_close(client) {
        Ok(_) => 1,
        Err(_) => 0,
    } + match tcp_close(server) {
        Ok(_) => 1,
        Err(_) => 0,
    } + match tcp_close(listener) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    if nodelay_ok
        + keepalive_ok
        + keepalive_idle_ok
        + keepalive_idle_u32_ok
        + keepalive_interval_ok
        + keepalive_interval_u32_ok
        + keepalive_count_ok
        + keepalive_count_u32_ok
        + send_buffer_ok
        + send_buffer_u32_ok
        + recv_buffer_ok
        + recv_buffer_u32_ok
        + peer_addr_ok
        + shutdown_write_ok
        + shutdown_read_ok
        + shutdown_both_ok
        + invalid_size_ok
        + invalid_keepalive_ok
        + invalid_keepalive_u32_range_ok
        + invalid_send_buffer_u32_range_ok
        + wrong_handle_ok
        + wrong_peer_ok
        + wrong_shutdown_ok
        + close_ok
        == 26
    {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_in_std(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_net_tcp_stream_exact_and_framed_reads_with_deadlines() {
    let src = r#"
import std.io;
import std.net;
import std.time;
import std.bytes;
import std.vec;
import std.buffer;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn is_timeout(err: NetError) -> Bool {
    match err {
        Timeout => true,
        _ => false,
    }
}

fn is_invalid_input(err: NetError) -> Bool {
    match err {
        InvalidInput => true,
        _ => false,
    }
}

fn frame_header_u32(len: UInt32) -> Bytes {
    let header = new_buffer(4);
    let wrote = buf_write_u32_be(header, len);
    let _status = wrote;
    buffer_to_bytes(header)
}

struct TestTcpStream {
    stream: TcpStream,
}

fn test_tcp_stream(stream: TcpStream) -> TestTcpStream {
    TestTcpStream { stream: stream }
}

fn test_tcp_stream_send(stream: TestTcpStream, payload: Bytes) -> Result[Int, NetError] effects { net } capabilities { net } {
    tcp_send(stream.stream, payload)
}

fn test_tcp_stream_close(stream: TestTcpStream) -> Result[Bool, NetError] effects { net } capabilities { net } {
    tcp_close(stream.stream)
}

fn test_tcp_stream_recv(stream: TestTcpStream, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net } capabilities { net } {
    tcp_recv(stream.stream, max_bytes, timeout_ms)
}

fn test_net_io_error() -> NetError {
    Io()
}

struct TestTcpRecvStep {
    failed: Bool,
    failure: NetError,
    chunk: Bytes,
}

fn test_tcp_stream_recv_step(next: Result[Bytes, NetError]) -> TestTcpRecvStep {
    match next {
        Err(err) => TestTcpRecvStep {
            failed: true,
            failure: err,
            chunk: bytes.empty(),
        },
        Ok(chunk) => TestTcpRecvStep {
            failed: false,
            failure: test_net_io_error(),
            chunk: chunk,
        },
    }
}

fn test_tcp_stream_frame_len_be(header: Bytes) -> Result[Int, NetError] {
    tcp_stream_frame_len_be(header)
}

fn test_tcp_stream_recv_framed_payload(stream: TestTcpStream, frame_header: Bytes, max_frame_bytes: Int, deadline_ms: Int) -> Result[Bytes, NetError] effects { net, time } capabilities { net, time } {
    let frame_len = test_tcp_stream_frame_len_be(frame_header);
    match frame_len {
        Err(err) => Err(err),
        Ok(payload_len) => if payload_len < 0 || payload_len > max_frame_bytes {
            Err(InvalidInput())
        } else {
            test_tcp_stream_recv_exact_deadline(stream, payload_len, deadline_ms)
        },
    }
}

fn test_tcp_stream_recv_exact_deadline(stream: TestTcpStream, expected_bytes: Int, deadline_ms: Int) -> Result[Bytes, NetError] effects { net, time } capabilities { net, time } {
    if expected_bytes < 0 {
        Err(InvalidInput())
    } else {
        let mut remaining = expected_bytes;
        let mut out = bytes.empty();
        let mut failed = false;
        let mut failure: NetError = test_net_io_error();
        while remaining > 0 && !failed {
            let timeout_ms = remaining_ms(deadline_ms);
            if timeout_ms <= 0 {
                failed = true;
                failure = Timeout();
            } else {
                let next = test_tcp_stream_recv(stream, remaining, timeout_ms);
                let step = test_tcp_stream_recv_step(next);
                if step.failed {
                    failed = true;
                    failure = step.failure;
                } else {
                    let read_count = bytes.byte_len(step.chunk);
                    if read_count <= 0 {
                        failed = true;
                        failure = test_net_io_error();
                    } else {
                        out = bytes.concat(out, step.chunk);
                        remaining = remaining - read_count;
                    }
                }
            }
        };
        if failed {
            Err(failure)
        } else {
            Ok(out)
        }
    }
}

fn test_tcp_stream_recv_exact(stream: TestTcpStream, expected_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net, time } capabilities { net, time } {
    let deadline_ms = deadline_after_ms(timeout_ms);
    test_tcp_stream_recv_exact_deadline(stream, expected_bytes, deadline_ms)
}

fn test_tcp_stream_recv_framed_deadline(stream: TestTcpStream, max_frame_bytes: Int, deadline_ms: Int) -> Result[Bytes, NetError] effects { net, time } capabilities { net, time } {
    if max_frame_bytes < 0 {
        Err(InvalidInput())
    } else {
        let header = test_tcp_stream_recv_exact_deadline(stream, 4, deadline_ms);
        match header {
            Err(err) => Err(err),
            Ok(frame_header) => test_tcp_stream_recv_framed_payload(stream, frame_header, max_frame_bytes, deadline_ms),
        }
    }
}

fn test_tcp_stream_recv_framed(stream: TestTcpStream, max_frame_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net, time } capabilities { net, time } {
    let deadline_ms = deadline_after_ms(timeout_ms);
    test_tcp_stream_recv_framed_deadline(stream, max_frame_bytes, deadline_ms)
}
fn main() -> Int effects { io, net, time } capabilities { io, net, time } {
    let listener = match tcp_listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let listen_addr = match tcp_local_addr(listener) {
        Ok(addr) => addr,
        Err(_) => "",
    };
    let client = match tcp_connect(listen_addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let server = match tcp_accept(listener, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let client_stream = test_tcp_stream(client);
    let server_stream = test_tcp_stream(server);

    let timeout_ok = match test_tcp_stream_recv_exact_deadline(server_stream, 1, deadline_after_ms(0)) {
        Err(err) => is_timeout(err),
        _ => false,
    };

    let sent_exact_a = match test_tcp_stream_send(client_stream, bytes.from_string("abc")) {
        Ok(n) => n,
        Err(_) => 0,
    };
    let sent_exact_b = match test_tcp_stream_send(client_stream, bytes.from_string("defg")) {
        Ok(n) => n,
        Err(_) => 0,
    };
    let exact_payload = match test_tcp_stream_recv_exact(server_stream, 7, 2000) {
        Ok(v) => v,
        Err(_) => bytes.empty(),
    };
    let exact_ok = bytes.compare_bytes(exact_payload, bytes.from_string("abcdefg")) == 0;

    let frame_payload = bytes.from_string("frame");
    let frame_header_bytes = frame_header_u32(5u32);
    let sent_header = match test_tcp_stream_send(client_stream, frame_header_bytes) {
        Ok(n) => n,
        Err(_) => 0,
    };
    let sent_frame_a = match test_tcp_stream_send(client_stream, bytes.from_string("fr")) {
        Ok(n) => n,
        Err(_) => 0,
    };
    let sent_frame_b = match test_tcp_stream_send(client_stream, bytes.from_string("ame")) {
        Ok(n) => n,
        Err(_) => 0,
    };
    let framed_payload = match test_tcp_stream_recv_framed_deadline(server_stream, 64, deadline_after_ms(2000)) {
        Ok(v) => v,
        Err(_) => bytes.empty(),
    };
    let framed_ok = bytes.compare_bytes(framed_payload, frame_payload) == 0;

    let oversized_header = frame_header_u32(9u32);
    let sent_oversized_header = match test_tcp_stream_send(client_stream, oversized_header) {
        Ok(n) => n,
        Err(_) => 0,
    };
    let oversized_ok = match test_tcp_stream_recv_framed(server_stream, 8, 2000) {
        Err(err) => is_invalid_input(err),
        _ => false,
    };

    let closed_client = match test_tcp_stream_close(client_stream) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_server = match test_tcp_stream_close(server_stream) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_listener = match tcp_close(listener) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    if timeout_ok &&
        sent_exact_a + sent_exact_b == 7 &&
        exact_ok &&
        sent_header == 4 &&
        sent_frame_a + sent_frame_b == 5 &&
        framed_ok &&
        sent_oversized_header == 4 &&
        oversized_ok &&
        closed_client + closed_server + closed_listener == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_net_tls_fixed_width_frame_len_wrappers_are_deterministic() {
    let src = r#"
import std.io;
import std.net;
import std.tls;
import std.buffer;
import std.bytes;

fn net_err_code(err: NetError) -> Int {
    match err {
        InvalidInput => 1,
        _ => 0,
    }
}

fn tls_err_code(err: TlsError) -> Int {
    match err {
        ProtocolError => 1,
        _ => 0,
    }
}

fn header_for_len(len: UInt32) -> Bytes {
    let buf = new_buffer(4);
    let _w = buf_write_u32_be(buf, len);
    buffer_to_bytes(buf)
}

fn main() -> Int effects { io } capabilities { io } {
    let header_zero = header_for_len(0u32);
    let header_255 = header_for_len(255u32);

    let net_zero = match tcp_stream_frame_len_be_u32(header_zero) {
        Ok(value) => if value == 0u32 { 1 } else { 0 },
        Err(_) => 0,
    };
    let net_255 = match tcp_stream_frame_len_be_u32(header_255) {
        Ok(value) => if value == 255u32 { 1 } else { 0 },
        Err(_) => 0,
    };
    let tls_zero = match tls_frame_len_be_u32(header_zero) {
        Ok(value) => if value == 0u32 { 1 } else { 0 },
        Err(_) => 0,
    };
    let tls_255 = match tls_frame_len_be_u32(header_255) {
        Ok(value) => if value == 255u32 { 1 } else { 0 },
        Err(_) => 0,
    };

    let invalid = bytes.from_string("abc");
    let net_invalid = match tcp_stream_frame_len_be_u32(invalid) {
        Err(err) => net_err_code(err),
        Ok(_) => 0,
    };
    let tls_invalid = match tls_frame_len_be_u32(invalid) {
        Err(err) => tls_err_code(err),
        Ok(_) => 0,
    };

    if net_zero + net_255 + tls_zero + tls_255 + net_invalid + tls_invalid == 6 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_fixed_width_capacity_and_index_wrappers_work() {
    let src = r#"
import std.io;
import std.concurrent;
import std.vec;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let Ok(ch0) = channel_int_u32(1u32) else { return 1; };
    let sent = match send_int(ch0, 255, 100) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let received = match recv_int(ch0, 100) {
        Ok(v) => if v == 255 { 1 } else { 0 },
        Err(_) => 0,
    };

    let Ok(ch1) = buffered_channel_int_u32(1u32) else { return 1; };
    let Ok(ch2) = channel_int_buffered_u32(1u32) else { return 1; };
    let _seed = send_int(ch2, 32, 100);
    let select_ok = match select_recv_int_u32(ch1, ch2, 100) {
        Ok(selection) => if selection.channel_index == 1u32 && selection.value == 32 { 1 } else { 0 },
        Err(_) => 0,
    };

    let pair0: (Sender[Int], Receiver[Int]) = channel();
    let pair1: (Sender[Int], Receiver[Int]) = channel();
    let tx0: Sender[Int] = pair0.0;
    let rx0: Receiver[Int] = pair0.1;
    let tx1: Sender[Int] = pair1.0;
    let rx1: Receiver[Int] = pair1.1;
    let _s0 = send(tx0, 11);
    let _s1 = send(tx1, 22);
    let mut receivers: Vec[Receiver[Int]] = vec.new_vec();
    receivers = vec.push(receivers, rx0);
    receivers = vec.push(receivers, rx1);
    let any0 = match select_any_u32(receivers, 20) {
        Ok(found) => if found.0 == 0u32 && found.1 == 11 { 1 } else { 0 },
        Err(_) => 0,
    };
    let any1 = match select_any_u32(receivers, 20) {
        Ok(found) => if found.0 == 1u32 && found.1 == 22 { 1 } else { 0 },
        Err(_) => 0,
    };

    let close_1 = match close_channel(ch1) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let close_2 = match close_channel(ch2) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let close_0 = match close_channel(ch0) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let close_tx = match close_sender(tx0) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let close_rx = match close_receiver(rx0) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };

    if sent + received + select_ok + any0 + any1 + close_0 + close_1 + close_2 + close_tx + close_rx == 10 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_concurrency_u32_helper_surfaces_cover_conversion_and_readback_paths() {
    let src = r#"
import std.concurrent;
import std.io;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn is_invalid(err: ConcurrencyError) -> Int {
    match err {
        InvalidInput => 1,
        _ => 0,
    }
}

fn is_closed(err: ChannelError) -> Int {
    match err {
        Closed => 1,
        _ => 0,
    }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let pair: (Sender[Int], Receiver[Int]) = channel();
    let tx: Sender[Int] = pair.0;
    let rx: Receiver[Int] = pair.1;

    let tx_handle_ok = match sender_handle_u32(tx) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let rx_handle_ok = match receiver_handle_u32(rx) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    let task_value: Task[Int] = Task { handle: 1 };
    let task_handle_ok = match task_handle_u32(task_value) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    let scope_value: Scope = Scope { handle: 1 };
    let scope_handle_ok = match scope_handle_u32(scope_value) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    let shared_arc: Arc[Int] = arc_new(11);
    let arc_handle_ok = match arc_handle_u32(shared_arc) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let arc_count_ok = match arc_strong_count_u32(shared_arc) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    let payload_id = match store_payload_for_channel_u32("hello") {
        Ok(id) => id,
        Err(_) => 0u32,
    };
    let payload_text_ok = match take_payload_string_u32(payload_id) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    let payload_pair: (Sender[Int], Receiver[Int]) = channel();
    let payload_rx: Receiver[Int] = payload_pair.1;
    let payload_id_int = match store_payload_for_channel_u32(77) {
        Ok(id) => id,
        Err(_) => 0u32,
    };
    let payload_int_ok = match take_payload_for_channel_u32(payload_id_int, payload_rx) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    let invalid_task_value: Task[Int] = Task { handle: -1 };
    let invalid_task = match task_handle_u32(invalid_task_value) {
        Err(err) => is_invalid(err),
        Ok(_) => 0,
    };
    let invalid_scope_value: Scope = Scope { handle: -1 };
    let invalid_scope = match scope_handle_u32(invalid_scope_value) {
        Err(err) => is_invalid(err),
        Ok(_) => 0,
    };
    let invalid_sender_value: Sender[Int] = Sender { handle: -1 };
    let invalid_sender = match sender_handle_u32(invalid_sender_value) {
        Err(err) => is_invalid(err),
        Ok(_) => 0,
    };
    let invalid_receiver_value: Receiver[Int] = Receiver { handle: -1 };
    let invalid_receiver = match receiver_handle_u32(invalid_receiver_value) {
        Err(err) => is_invalid(err),
        Ok(_) => 0,
    };
    let invalid_arc_value: Arc[Int] = Arc { handle: -1 };
    let invalid_arc = match arc_handle_u32(invalid_arc_value) {
        Err(err) => is_invalid(err),
        Ok(_) => 0,
    };

    let too_large: UInt32 = 2147483648u32;
    let invalid_payload_string = match take_payload_string_u32(too_large) {
        Err(err) => is_closed(err),
        Ok(_) => 0,
    };
    let invalid_pair: (Sender[Int], Receiver[Int]) = channel();
    let invalid_payload_rx: Receiver[Int] = invalid_pair.1;
    let invalid_payload_take = match take_payload_for_channel_u32(too_large, invalid_payload_rx) {
        Err(err) => is_closed(err),
        Ok(_) => 0,
    };

    let close_tx = match close_sender(tx) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let close_rx = match close_receiver(rx) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };

    if tx_handle_ok
        + rx_handle_ok
        + task_handle_ok
        + scope_handle_ok
        + arc_handle_ok
        + arc_count_ok
        + payload_text_ok
        + payload_int_ok
        + invalid_task
        + invalid_scope
        + invalid_sender
        + invalid_receiver
        + invalid_arc
        + invalid_payload_string
        + invalid_payload_take
        + close_tx
        + close_rx
        == 17
    {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_in_std(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_prod_t1_intrinsics_runtime_smoke() {
    let src = r#"
import std.bytes;
import std.concurrent;
import std.crypto;
import std.io;
import std.net;

fn bool_to_int(value: Bool) -> Int {
    if value { 1 } else { 0 }
}

fn digest_matches_hex(digest_hex: String, expected_hex: String) -> Bool {
    match hex_decode(digest_hex) {
        Ok(actual) => match hex_decode(expected_hex) {
            Ok(expected) => secure_eq(actual, expected),
            Err(_) => false,
        },
        Err(_) => false,
    }
}

fn main() -> Int effects { io, net, concurrency, env, proc } capabilities { io, net, concurrency, env, proc  } {
    let listener = match tcp_listen("127.0.0.1:0") {
        Ok(handle) => handle,
        Err(_) => return 1,
    };
    let listen_addr = match tcp_local_addr(listener) {
        Ok(addr) => addr,
        Err(_) => "",
    };
    let client = match tcp_connect(listen_addr, 1000) {
        Ok(handle) => handle,
        Err(_) => return 1,
    };
    let server = match tcp_accept(listener, 1000) {
        Ok(handle) => handle,
        Err(_) => return 1,
    };
    let send_ok = match tcp_send(client, bytes.from_string("ok")) {
        Ok(n) => bool_to_int(n == 2),
        Err(_) => 0,
    };
    let recv_ok = match tcp_recv(server, 8, 1000) {
        Ok(payload) => bool_to_int(bytes.byte_len(payload) == 2),
        Err(_) => 0,
    };
    let close_ok =
        match tcp_close(client) {
            Ok(done) => bool_to_int(done),
            Err(_) => 0,
        } +
        match tcp_close(server) {
            Ok(done) => bool_to_int(done),
            Err(_) => 0,
        } +
        match tcp_close(listener) {
            Ok(done) => bool_to_int(done),
            Err(_) => 0,
        };

    let sha_ok = bool_to_int(
        digest_matches_hex(
            sha256("hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
        )
    );
    let task: Task[Int] = spawn_named("prod-t1-smoke", || -> Int { 42 });
    let join_ok = match join_value(task) {
        Ok(value) => bool_to_int(value == 42),
        Err(_) => 0,
    };

    if send_ok + recv_ok + close_ok + sha_ok + join_ok == 7 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_net_udp_and_dns_helpers() {
    let src = r#"
import std.io;
import std.net;
import std.string;
import std.bytes;
import std.vec;

fn main() -> Int effects { io, net } capabilities { io, net  } {
    let receiver = match udp_bind("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let receiver_addr = match udp_local_addr(receiver) {
        Ok(addr) => addr,
        Err(_) => "",
    };
    let sender = match udp_bind("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let sent = match udp_send_to(sender, receiver_addr, bytes.from_string("pong")) {
        Ok(n) => n,
        Err(_) => 0,
    };
    let packet = match udp_recv_from(receiver, 64, 1000) {
        Ok(value) => value,
        Err(_) => UdpPacket { from: "", payload: bytes.empty() },
    };
    let closed_sender = match udp_close(sender) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_receiver = match udp_close(receiver) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    let lookup = match dns_lookup("localhost") {
        Ok(ip) => ip,
        Err(_) => "",
    };
    let lookup_all_count = match dns_lookup_all("localhost") {
        Ok(addrs) => vec.vec_len(addrs),
        Err(_) => 0,
    };
    let single_lookup_checked = match dns_lookup_all("127.0.0.1") {
        Ok(addrs) => if vec.vec_len(addrs) == 1 { 1 } else { 0 },
        Err(_) => 0,
    };
    let not_found_checked = match dns_lookup_all("aicore.invalid") {
        Ok(addrs) => if vec.vec_len(addrs) == 0 { 1 } else { 0 },
        Err(err) => match err {
            NotFound => 1,
            _ => 0,
        },
    };
    let invalid_input_checked = match dns_lookup_all("") {
        Err(err) => match err {
            InvalidInput => 1,
            _ => 0,
        },
        Ok(_) => 0,
    };
    let reverse_checked = match dns_reverse("127.0.0.1") {
        Ok(name) => if len(name) > 0 { 1 } else { 0 },
        Err(err) => match err {
            NotFound => 1,
            _ => 0,
        },
    };

    if sent == 4 && bytes.byte_len(packet.payload) == 4 && len(packet.from) > 0 &&
        len(lookup) > 0 && lookup_all_count > 0 &&
        single_lookup_checked == 1 && not_found_checked == 1 && invalid_input_checked == 1 &&
        reverse_checked == 1 && closed_sender + closed_receiver == 2 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_net_async_event_loop_multi_connection() {
    let src = r#"
import std.io;
import std.net;
import std.string;
import std.bytes;

fn main() -> Int effects { io, net, concurrency } capabilities { io, net, concurrency  } {
    let listener = match tcp_listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(v) => v,
        Err(_) => "",
    };

    let c1 = match tcp_connect(addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let c2 = match tcp_connect(addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let accept1 = match async_accept_submit(listener, 1000) {
        Ok(op) => op,
        Err(_) => return 1,
    };
    let accept2 = match async_accept_submit(listener, 1000) {
        Ok(op) => op,
        Err(_) => return 1,
    };
    let s1 = match async_wait_accept(accept1, 2000) {
        Ok(stream) => stream,
        Err(_) => return 1,
    };
    let s2 = match async_wait_accept(accept2, 2000) {
        Ok(stream) => stream,
        Err(_) => return 1,
    };

    let recv1 = match async_tcp_recv_submit(s1, 32, 2000) {
        Ok(op) => op,
        Err(_) => return 1,
    };
    let recv2 = match async_tcp_recv_submit(s2, 32, 2000) {
        Ok(op) => op,
        Err(_) => return 1,
    };

    let sent1 = match tcp_send(c1, bytes.from_string("one")) {
        Ok(n) => n,
        Err(_) => 0,
    };
    let sent2 = match tcp_send(c2, bytes.from_string("two")) {
        Ok(n) => n,
        Err(_) => 0,
    };

    let msg1 = match async_wait_string(recv1, 2000) {
        Ok(v) => v,
        Err(_) => bytes.empty(),
    };
    let msg2 = match async_wait_string(recv2, 2000) {
        Ok(v) => v,
        Err(_) => bytes.empty(),
    };

    let ack_submit1 = match async_tcp_send_submit(s1, bytes.from_string("ack")) {
        Ok(op) => op,
        Err(_) => return 1,
    };
    let ack_submit2 = match async_tcp_send_submit(s2, bytes.from_string("ack")) {
        Ok(op) => op,
        Err(_) => return 1,
    };
    let ack1 = match async_wait_int(ack_submit1, 2000) {
        Ok(n) => n,
        Err(_) => 0,
    };
    let ack2 = match async_wait_int(ack_submit2, 2000) {
        Ok(n) => n,
        Err(_) => 0,
    };
    let client_read1 = match tcp_recv(c1, 16, 2000) {
        Ok(v) => v,
        Err(_) => bytes.empty(),
    };
    let client_read2 = match tcp_recv(c2, 16, 2000) {
        Ok(v) => v,
        Err(_) => bytes.empty(),
    };

    let shutdown_ok = match async_shutdown() {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let close_count =
        (match tcp_close(c1) { Ok(_) => 1, Err(_) => 0 }) +
        (match tcp_close(c2) { Ok(_) => 1, Err(_) => 0 }) +
        (match tcp_close(s1) { Ok(_) => 1, Err(_) => 0 }) +
        (match tcp_close(s2) { Ok(_) => 1, Err(_) => 0 }) +
        (match tcp_close(listener) { Ok(_) => 1, Err(_) => 0 });

    let payload_ok = if bytes.byte_len(msg1) + bytes.byte_len(msg2) == 6 { 1 } else { 0 };
    let ack_ok = if ack1 + ack2 == 6 && bytes.byte_len(client_read1) == 3 && bytes.byte_len(client_read2) == 3 {
        1
    } else {
        0
    };

    if sent1 + sent2 == 6 && payload_ok == 1 && ack_ok == 1 && shutdown_ok == 1 && close_count == 5 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_net_async_queue_backpressure_and_shutdown() {
    let src = r#"
import std.io;
import std.net;
import std.vec;

fn main() -> Int effects { io, net, concurrency } capabilities { io, net, concurrency  } {
    let listener = match tcp_listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };

    // The operations keep their places while the program holds them. There are 512
    // places, so some are refused also when the queue of 64 empties in time.
    let mut pending: Vec[AsyncAcceptOp] = vec.new_vec();
    let mut i = 0;
    let mut timeout_errs = 0;
    while i < 600 {
        match async_accept_submit(listener, 1) {
            Ok(op) => { pending = vec.push(pending, op); },
            Err(_) => { timeout_errs = timeout_errs + 1; },
        };
        i = i + 1;
    };

    let shutdown_ok = match async_shutdown() {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed = match tcp_close(listener) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    if timeout_errs > 0 && shutdown_ok == 1 && closed == 1 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_async_runtime_pressure_snapshots_are_typed_and_configurable() {
    let src = r#"
import std.io;
import std.net;
import std.tls;

fn bool_to_int(value: Bool) -> Int {
    if value { 1 } else { 0 }
}

fn net_code(err: NetError) -> Int {
    match err {
        NotFound => 1,
        PermissionDenied => 2,
        Refused => 3,
        Timeout => 4,
        AddressInUse => 5,
        InvalidInput => 6,
        Io => 7,
        ConnectionClosed => 8,
        Cancelled => 9,
    }
}

fn tls_code(err: TlsError) -> Int {
    match err {
        HandshakeFailed => 1,
        CertificateInvalid => 2,
        CertificateExpired => 3,
        HostnameMismatch => 4,
        ProtocolError => 5,
        ConnectionClosed => 6,
        Io => 7,
        Timeout => 8,
        Cancelled => 9,
        ServerNameMissing => 10,
    }
}

fn zero_pressure() -> AsyncRuntimePressure {
    AsyncRuntimePressure {
        active_ops: 0,
        queue_depth: 0,
        op_limit: 0,
        queue_limit: 0,
    }
}

fn main() -> Int effects { io, net, concurrency } capabilities { io, net, concurrency } {
    let baseline = match async_runtime_pressure() {
        Ok(value) => value,
        Err(_) => zero_pressure(),
    };
    let baseline_ok = if baseline.active_ops == 0 &&
        baseline.queue_depth == 0 &&
        baseline.op_limit == 3 &&
        baseline.queue_limit == 2 {
        1
    } else {
        0
    };

    let listener = match tcp_listen("127.0.0.1:0") {
        Ok(handle) => handle,
        Err(_) => return 1,
    };
    let op = match async_accept_submit(listener, 60000) {
        Ok(value) => value,
        Err(_) => return 1,
    };

    let inflight = match async_runtime_pressure() {
        Ok(value) => value,
        Err(_) => zero_pressure(),
    };
    let inflight_ok = if inflight.op_limit == 3 &&
        inflight.queue_limit == 2 &&
        inflight.active_ops + inflight.queue_depth >= 1 {
        1
    } else {
        0
    };

    let cancel_ok = match async_cancel_accept(op) {
        Ok(value) => bool_to_int(value),
        Err(_) => 0,
    };
    let cancel_wait_ok = match async_wait_accept(op, 2000) {
        Ok(_) => 0,
        Err(err) => if net_code(err) == 9 { 1 } else { 0 },
    };

    let after = match async_runtime_pressure() {
        Ok(value) => value,
        Err(_) => zero_pressure(),
    };
    let after_ok = if after.active_ops == 0 && after.queue_depth == 0 { 1 } else { 0 };

    let tls_ok = match tls_async_runtime_pressure() {
        Ok(value) => if value.active_ops == 0 &&
            value.queue_depth == 0 &&
            value.queue_limit == 4 &&
            value.op_limit == 4 {
            1
        } else {
            0
        },
        Err(_) => 0,
    };

    let shutdown_ok = match async_shutdown() {
        Ok(value) => bool_to_int(value),
        Err(_) => 0,
    };
    let close_ok = match tcp_close(listener) {
        Ok(value) => bool_to_int(value),
        Err(_) => 0,
    };

    let score = baseline_ok + inflight_ok + cancel_ok + cancel_wait_ok +
        after_ok + tls_ok + shutdown_ok + close_ok;
    if score == 8 {
        print_int(42);
    } else {
        print_int(score);
    };
    0
}
"#;

    let envs = [
        ("AIC_RT_LIMIT_NET_ASYNC_OPS", "3"),
        ("AIC_RT_LIMIT_NET_ASYNC_QUEUE", "2"),
        ("AIC_RT_LIMIT_TLS_ASYNC_OPS", "4"),
    ];
    let (code, stdout, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(src, &[], "", &envs, |_| {});
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[test]
fn exec_net_timeout_and_invalid_input_errors_are_stable() {
    let src = r#"
import std.io;
import std.net;

fn err_code(err: NetError) -> Int {
    match err {
        NotFound => 1,
        PermissionDenied => 2,
        Refused => 3,
        Timeout => 4,
        AddressInUse => 5,
        InvalidInput => 6,
        ConnectionClosed => 8,
        Cancelled => 9,
        _ => 7,
    }
}

fn main() -> Int effects { io, net } capabilities { io, net  } {
    let listener = match tcp_listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let timeout = match tcp_accept(listener, 0) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let invalid = match tcp_connect("", 10) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let _ = tcp_close(listener);
    print_int(timeout * 10 + invalid);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "46\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_net_tcp_recv_timeout_then_peer_close_is_deterministic() {
    let src = r#"
import std.io;
import std.net;

fn err_code(err: NetError) -> Int {
    match err {
        NotFound => 1,
        PermissionDenied => 2,
        Refused => 3,
        Timeout => 4,
        AddressInUse => 5,
        InvalidInput => 6,
        ConnectionClosed => 8,
        Cancelled => 9,
        _ => 7,
    }
}

fn main() -> Int effects { io, net } capabilities { io, net  } {
    let listener = match tcp_listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(value) => value,
        Err(_) => "",
    };

    let client = match tcp_connect(addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let server = match tcp_accept(listener, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let timeout_code = match tcp_recv(server, 16, 20) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let _ = tcp_close(client);

    let close_code = match tcp_recv(server, 16, 1000) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let close_count =
        (match tcp_close(server) {
            Ok(_) => 1,
            Err(_) => 0,
        }) +
        (match tcp_close(listener) {
            Ok(_) => 1,
            Err(_) => 0,
        });

    if timeout_code == 4 && close_code == 8 && close_count == 2 {
        print_int(42);
    } else {
        print_int(timeout_code * 10 + close_code);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_net_refused_and_address_in_use_errors_are_stable() {
    let src = r#"
import std.io;
import std.net;

fn err_code(err: NetError) -> Int {
    match err {
        NotFound => 1,
        PermissionDenied => 2,
        Refused => 3,
        Timeout => 4,
        AddressInUse => 5,
        InvalidInput => 6,
        _ => 7,
    }
}

fn main() -> Int effects { io, net } capabilities { io, net  } {
    let listener = match tcp_listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(value) => value,
        Err(_) => "",
    };

    let bind_conflict = match tcp_listen(addr) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let _ = tcp_close(listener);

    let refused = match tcp_connect(addr, 200) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    print_int(bind_conflict * 10 + refused);
    0
}
"#;

    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "53\n");
}

#[test]
fn exec_net_async_wait_negative_paths_are_stable() {
    let src = r#"
import std.io;
import std.net;
import std.string;
import std.bytes;

fn err_code(err: NetError) -> Int {
    match err {
        NotFound => 1,
        PermissionDenied => 2,
        Refused => 3,
        Timeout => 4,
        AddressInUse => 5,
        InvalidInput => 6,
        Io => 7,
        ConnectionClosed => 8,
        Cancelled => 9,
    }
}

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn main() -> Int effects { io, net, concurrency } capabilities { io, net, concurrency  } {
    let invalid_int_wait = match async_wait_int(AsyncIntOp { handle: 0 }, 10) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let invalid_string_wait = match async_wait_string(AsyncStringOp { handle: 0 }, 10) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let listener = match tcp_listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(value) => value,
        Err(_) => "",
    };

    let cancel_op = match async_accept_submit(listener, 60000) {
        Ok(op) => op,
        Err(_) => return 1,
    };
    let cancel_applied = match async_cancel_accept(cancel_op) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let cancel_wait = match async_wait_accept(cancel_op, 2000) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let accept_op = match async_accept_submit(listener, 2000) {
        Ok(op) => op,
        Err(_) => return 1,
    };
    let accept_timeout = match async_wait_accept(accept_op, 20) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let client = match tcp_connect(addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let server = match async_wait_accept(accept_op, 2000) {
        Ok(stream) => stream,
        Err(_) => return 1,
    };
    let accept_rewait = match async_wait_accept(accept_op, 2000) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let recv_op = match async_tcp_recv_submit(server, 8, 2000) {
        Ok(op) => op,
        Err(_) => return 1,
    };
    let recv_timeout = match async_wait_string(recv_op, 20) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let sent_ok = match tcp_send(client, bytes.from_string("ok")) {
        Ok(written) => if written == 2 { 1 } else { 0 },
        Err(_) => 0,
    };
    let recv_ok = match async_wait_string(recv_op, 2000) {
        Ok(value) => if bytes.byte_len(value) == 2 { 1 } else { 0 },
        Err(_) => 0,
    };
    let recv_rewait = match async_wait_string(recv_op, 2000) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let shutdown_ok = match async_shutdown() {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let close_count =
        (match tcp_close(client) {
            Ok(v) => bool_to_int(v),
            Err(_) => 0,
        }) +
        (match tcp_close(server) {
            Ok(v) => bool_to_int(v),
            Err(_) => 0,
        }) +
        (match tcp_close(listener) {
            Ok(v) => bool_to_int(v),
            Err(_) => 0,
        });

    let invalid_int_ok = if invalid_int_wait == 6 { 1 } else { 0 };
    let invalid_string_ok = if invalid_string_wait == 6 { 1 } else { 0 };
    let accept_timeout_ok = if accept_timeout == 4 { 1 } else { 0 };
    let accept_rewait_ok = if accept_rewait == 1 { 1 } else { 0 };
    let recv_timeout_ok = if recv_timeout == 4 { 1 } else { 0 };
    let recv_rewait_ok = if recv_rewait == 1 { 1 } else { 0 };
    let cancel_applied_ok = if cancel_applied == 1 { 1 } else { 0 };
    let cancel_wait_ok = if cancel_wait == 9 { 1 } else { 0 };
    let close_ok = if close_count == 3 { 1 } else { 0 };
    let score = invalid_int_ok + invalid_string_ok + cancel_applied_ok +
        cancel_wait_ok + accept_timeout_ok + accept_rewait_ok + recv_timeout_ok +
        sent_ok + recv_ok + recv_rewait_ok + shutdown_ok + close_ok;

    if score == 12 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_in_std(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_net_async_wait_many_paths_are_stable() {
    let src = r#"
import std.io;
import std.net;
import std.bytes;
import std.vec;

fn err_code(err: NetError) -> Int {
    match err {
        NotFound => 1,
        PermissionDenied => 2,
        Refused => 3,
        Timeout => 4,
        AddressInUse => 5,
        InvalidInput => 6,
        Io => 7,
        ConnectionClosed => 8,
        Cancelled => 9,
    }
}

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn main() -> Int effects { io, net, concurrency, time } capabilities { io, net, concurrency, time } {
    let listener1 = match tcp_listen("127.0.0.1:0") { Ok(h) => h, Err(_) => return 1 };
    let listener2 = match tcp_listen("127.0.0.1:0") { Ok(h) => h, Err(_) => return 1 };
    let listener3 = match tcp_listen("127.0.0.1:0") { Ok(h) => h, Err(_) => return 1 };
    let addr3 = match tcp_local_addr(listener3) { Ok(v) => v, Err(_) => "" };

    let op_int1 = match async_accept_submit(listener1, 60000) { Ok(op) => op, Err(_) => return 1 };
    let op_int2 = match async_accept_submit(listener2, 60000) { Ok(op) => op, Err(_) => return 1 };
    let op_int3 = match async_accept_submit(listener3, 2000) { Ok(op) => op, Err(_) => return 1 };
    let client_int = match tcp_connect(addr3, 1000) { Ok(h) => h, Err(_) => return 1 };

    let mut int_ops: Vec[AsyncAcceptOp] = vec.new_vec();
    int_ops = vec.push(int_ops, op_int1);
    int_ops = vec.push(int_ops, op_int2);
    int_ops = vec.push(int_ops, op_int3);

    let int_select_ok = match async_wait_many_accept(int_ops, 1000) {
        Ok(sel) => if sel.index == 2 {
            match tcp_close(sel.stream) {
                Ok(closed) => bool_to_int(closed),
                Err(_) => 0,
            }
        } else {
            0
        },
        Err(_) => 0,
    };

    let cancel_int_1 = match async_cancel_accept(op_int1) { Ok(v) => bool_to_int(v), Err(_) => 0 };
    let cancel_int_2 = match async_cancel_accept(op_int2) { Ok(v) => bool_to_int(v), Err(_) => 0 };
    let ignored_wait_int_1 = async_wait_accept(op_int1, 50);
    let ignored_wait_int_2 = async_wait_accept(op_int2, 50);

    let listener_timeout = match tcp_listen("127.0.0.1:0") { Ok(h) => h, Err(_) => return 1 };
    let op_timeout_int = match async_accept_submit(listener_timeout, 2000) {
        Ok(op) => op,
        Err(_) => return 1,
    };
    let timeout_int = match async_wait_many_accept(vec.vec_of(op_timeout_int), 20) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let ignored_timeout_cancel = async_cancel_accept(op_timeout_int);
    let ignored_timeout_wait = async_wait_accept(op_timeout_int, 50);

    let listener_cancel = match tcp_listen("127.0.0.1:0") { Ok(h) => h, Err(_) => return 1 };
    let op_cancel_int = match async_accept_submit(listener_cancel, 60000) {
        Ok(op) => op,
        Err(_) => return 1,
    };
    let cancel_int_applied = match async_cancel_accept(op_cancel_int) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let cancel_int_code = match async_wait_many_accept(vec.vec_of(op_cancel_int), 2000) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let invalid_int_code = match async_wait_many_int(vec.vec_of(AsyncIntOp { handle: 0 }), 20) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let recv_listener = match tcp_listen("127.0.0.1:0") { Ok(h) => h, Err(_) => return 1 };
    let recv_addr = match tcp_local_addr(recv_listener) { Ok(v) => v, Err(_) => "" };
    let recv_client1 = match tcp_connect(recv_addr, 1000) { Ok(h) => h, Err(_) => return 1 };
    let recv_server1 = match tcp_accept(recv_listener, 1000) { Ok(h) => h, Err(_) => return 1 };
    let recv_client2 = match tcp_connect(recv_addr, 1000) { Ok(h) => h, Err(_) => return 1 };
    let recv_server2 = match tcp_accept(recv_listener, 1000) { Ok(h) => h, Err(_) => return 1 };
    let recv_client3 = match tcp_connect(recv_addr, 1000) { Ok(h) => h, Err(_) => return 1 };
    let recv_server3 = match tcp_accept(recv_listener, 1000) { Ok(h) => h, Err(_) => return 1 };

    let recv_op1 = match async_tcp_recv_submit(recv_server1, 64, 60000) {
        Ok(op) => op,
        Err(_) => return 1,
    };
    let recv_op2 = match async_tcp_recv_submit(recv_server2, 64, 60000) {
        Ok(op) => op,
        Err(_) => return 1,
    };
    let recv_op3 = match async_tcp_recv_submit(recv_server3, 64, 2000) {
        Ok(op) => op,
        Err(_) => return 1,
    };

    let sent_wait_many = match tcp_send(recv_client3, bytes.from_string("xyz")) {
        Ok(sent) => if sent == 3 { 1 } else { 0 },
        Err(_) => 0,
    };

    let mut string_ops: Vec[AsyncStringOp] = vec.new_vec();
    string_ops = vec.push(string_ops, recv_op1);
    string_ops = vec.push(string_ops, recv_op2);
    string_ops = vec.push(string_ops, recv_op3);

    let string_select_ok = match async_wait_many_string(string_ops, 1000) {
        Ok(sel) => if sel.index == 2 && bytes.byte_len(sel.payload) == 3 { 1 } else { 0 },
        Err(_) => 0,
    };

    let cancel_string_1 = match async_cancel_string(recv_op1) { Ok(v) => bool_to_int(v), Err(_) => 0 };
    let cancel_string_2 = match async_cancel_string(recv_op2) { Ok(v) => bool_to_int(v), Err(_) => 0 };
    let ignored_wait_string_1 = async_wait_string(recv_op1, 50);
    let ignored_wait_string_2 = async_wait_string(recv_op2, 50);

    let timeout_string_op = match async_tcp_recv_submit(recv_server1, 64, 60000) {
        Ok(op) => op,
        Err(_) => return 1,
    };
    let timeout_string_code = match async_wait_many_string(vec.vec_of(timeout_string_op), 20) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let ignored_timeout_string_cancel = async_cancel_string(timeout_string_op);
    let ignored_timeout_string_wait = async_wait_string(timeout_string_op, 50);

    let cancel_string_op = match async_tcp_recv_submit(recv_server2, 64, 60000) {
        Ok(op) => op,
        Err(_) => return 1,
    };
    let cancel_string_applied = match async_cancel_string(cancel_string_op) {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };
    let cancel_string_code = match async_wait_many_string(vec.vec_of(cancel_string_op), 2000) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let invalid_string_code = match async_wait_many_string(vec.vec_of(AsyncStringOp { handle: 0 }), 20) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let close_count =
        (match tcp_close(client_int) { Ok(v) => bool_to_int(v), Err(_) => 0 }) +
        (match tcp_close(listener1) { Ok(v) => bool_to_int(v), Err(_) => 0 }) +
        (match tcp_close(listener2) { Ok(v) => bool_to_int(v), Err(_) => 0 }) +
        (match tcp_close(listener3) { Ok(v) => bool_to_int(v), Err(_) => 0 }) +
        (match tcp_close(listener_timeout) { Ok(v) => bool_to_int(v), Err(_) => 0 }) +
        (match tcp_close(listener_cancel) { Ok(v) => bool_to_int(v), Err(_) => 0 }) +
        (match tcp_close(recv_client1) { Ok(v) => bool_to_int(v), Err(_) => 0 }) +
        (match tcp_close(recv_client2) { Ok(v) => bool_to_int(v), Err(_) => 0 }) +
        (match tcp_close(recv_client3) { Ok(v) => bool_to_int(v), Err(_) => 0 }) +
        (match tcp_close(recv_server1) { Ok(v) => bool_to_int(v), Err(_) => 0 }) +
        (match tcp_close(recv_server2) { Ok(v) => bool_to_int(v), Err(_) => 0 }) +
        (match tcp_close(recv_server3) { Ok(v) => bool_to_int(v), Err(_) => 0 }) +
        (match tcp_close(recv_listener) { Ok(v) => bool_to_int(v), Err(_) => 0 });

    let shutdown_ok = match async_shutdown() {
        Ok(v) => bool_to_int(v),
        Err(_) => 0,
    };

    let score = int_select_ok +
        (if timeout_int == 4 { 1 } else { 0 }) +
        cancel_int_applied +
        (if cancel_int_code == 9 { 1 } else { 0 }) +
        (if invalid_int_code == 6 { 1 } else { 0 }) +
        sent_wait_many +
        string_select_ok +
        (if timeout_string_code == 4 { 1 } else { 0 }) +
        cancel_string_applied +
        (if cancel_string_code == 9 { 1 } else { 0 }) +
        (if invalid_string_code == 6 { 1 } else { 0 }) +
        (if close_count == 13 { 1 } else { 0 }) +
        shutdown_ok;

    if score == 13 && cancel_int_1 + cancel_int_2 == 2 && cancel_string_1 + cancel_string_2 == 2 {
        print_int(42);
    } else {
        print_int(score);
    };
    0
}
"#;

    let (code, stdout, stderr) = compile_and_run_in_std(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_net_async_lifecycle_controls_example_smoke() {
    let src = fs::read_to_string("examples/io/async_lifecycle_controls.aic")
        .expect("read examples/io/async_lifecycle_controls.aic");
    let (code, stdout, stderr) = compile_and_run(&src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_http_server_parses_request_and_emits_http11_response() {
    let src = r#"
import std.io;
import std.net;
import std.http_server;
import std.map;
import std.string;
import std.bytes;

fn request_matches(req: Request) -> Int effects { env } capabilities { env  } {
    let query_name = match map.get(req.query, "name") {
        Some(v) => v,
        None => "",
    };
    let host = match map.get(req.headers, "host") {
        Some(v) => v,
        None => "",
    };
    let trace = match map.get(req.headers, "x-trace") {
        Some(v) => v,
        None => "",
    };

    let method_ok = if string.contains(req.method, "GET") && len(req.method) == 3 { 1 } else { 0 };
    let path_ok = if string.contains(req.path, "/hello") && len(req.path) == 6 { 1 } else { 0 };
    let query_ok = if string.contains(query_name, "Kasun") && len(query_name) == 5 { 1 } else { 0 };
    let host_ok = if string.contains(host, "localhost") && len(host) == 9 { 1 } else { 0 };
    let trace_ok = if string.contains(trace, "abc") && len(trace) == 3 { 1 } else { 0 };
    let body_ok = if string.contains(req.body, "hello") && len(req.body) == 5 { 1 } else { 0 };

    if method_ok == 1 && path_ok == 1 && query_ok == 1 &&
       host_ok == 1 && trace_ok == 1 && body_ok == 1 {
        1
    } else {
        0
    }
}

fn main() -> Int effects { io, net, env } capabilities { io, net, env  } {
    let listener = match listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(v) => v,
        Err(_) => "",
    };
    let client = match tcp_connect(addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let server = match accept(listener, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let raw_req = "GET /hello?name=Kasun&lang=ai HTTP/1.1\nHost: localhost\nX-Trace: abc\nContent-Length: 5\n\nhello";
    let sent = match tcp_send(client, bytes.from_string(raw_req)) {
        Ok(n) => n,
        Err(_) => 0,
    };

    let parsed_ok = match read_request(server, 4096, 1000) {
        Ok(req) => request_matches(req),
        Err(_) => 0,
    };

    let wrote = match write_response(server, text_response(200, "ok")) {
        Ok(n) => n,
        Err(_) => 0,
    };
    let wire = match tcp_recv(client, 1024, 1000) {
        Ok(text) => text,
        Err(_) => bytes.empty(),
    };
    let wire_text = bytes.to_string_lossy(wire);
    let wire_ok = if string.contains(wire_text, "HTTP/1.1 200 OK") &&
        string.contains(wire_text, "content-length: 2") &&
        string.ends_with(wire_text, "ok") {
        1
    } else {
        0
    };

    let closed_client = match tcp_close(client) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_server = match close(server) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_listener = match close(listener) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    if sent > 0 && wrote > 0 && parsed_ok == 1 && wire_ok == 1 &&
        closed_client + closed_server + closed_listener == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_http_server_invalid_method_returns_typed_error() {
    let src = r#"
import std.io;
import std.net;
import std.http_server;
import std.bytes;

fn err_code(err: ServerError) -> Int {
    match err {
        InvalidRequest => 1,
        InvalidMethod => 2,
        InvalidHeader => 3,
        InvalidTarget => 4,
        Timeout => 5,
        ConnectionClosed => 6,
        BodyTooLarge => 7,
        Net => 8,
        Internal => 9,
    }
}

fn main() -> Int effects { io, net } capabilities { io, net  } {
    let listener = match listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(v) => v,
        Err(_) => "",
    };
    let client = match tcp_connect(addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let server = match accept(listener, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let _ = tcp_send(client, bytes.from_string("BREW /coffee HTTP/1.1\nHost: localhost\n\n"));
    let code = match read_request(server, 4096, 1000) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let closed_client = match tcp_close(client) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_server = match close(server) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_listener = match close(listener) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    if code == 2 && closed_client + closed_server + closed_listener == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_http_server_fragmented_body_is_parsed_across_recv_boundaries() {
    let src = r#"
import std.io;
import std.net;
import std.http_server;
import std.string;
import std.env;
import std.map;
import std.fs;

fn read_env_or(key: String, fallback: String) -> String effects { env } capabilities { env } {
    match env.get(key) {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn main() -> Int effects { io, net, env, fs } capabilities { io, net, env, fs } {
    let addr_file = read_env_or("AIC_HTTP_ADDR_FILE", "http_frag_addr.txt");
    let listener = match listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(v) => v,
        Err(_) => "",
    };
    let published = if len(addr) > 0 {
        match write_text(addr_file, addr) {
            Ok(_) => 1,
            Err(_) => 0,
        }
    } else {
        0
    };
    let server = match accept(listener, 15000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let parsed_ok = match read_request(server, 4096, 15000) {
        Ok(req) => if string.contains(req.method, "POST") && len(req.method) == 4 &&
            string.contains(req.path, "/frag") && len(req.path) == 5 &&
            string.contains(req.body, "hello") && len(req.body) == 5 &&
            (match map.get(req.headers, "content-length") {
                Some(v) => if string.contains(v, "5") && len(v) == 1 { 1 } else { 0 },
                None => 0,
            }) == 1 {
            1
        } else {
            0
        },
        Err(_) => 0,
    };

    let closed_server = match close(server) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_listener = match close(listener) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    if published == 1 && parsed_ok == 1 && closed_server + closed_listener == 2 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let addr_file_rel = "http_frag_addr.txt";
    let envs = [("AIC_HTTP_ADDR_FILE", addr_file_rel)];
    let client_thread: std::sync::Arc<std::sync::Mutex<Option<std::thread::JoinHandle<()>>>> =
        std::sync::Arc::new(std::sync::Mutex::new(None));
    let client_thread_setup = std::sync::Arc::clone(&client_thread);
    let (code, stdout, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(src, &[], "", &envs, |root| {
            let addr_file = root.join(addr_file_rel);
            let handle = std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(15);
                let mut connect_addr: Option<String> = None;
                while Instant::now() < deadline {
                    match fs::read_to_string(&addr_file) {
                        Ok(value) => {
                            let trimmed = value.trim();
                            if !trimmed.is_empty() {
                                connect_addr = Some(trimmed.to_string());
                                break;
                            }
                        }
                        Err(_) => {}
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }

                let connect_addr = connect_addr.expect("server did not publish listen address");
                let mut connected: Option<std::net::TcpStream> = None;
                while Instant::now() < deadline {
                    match std::net::TcpStream::connect(&connect_addr) {
                        Ok(stream) => {
                            connected = Some(stream);
                            break;
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(20)),
                    }
                }

                let mut stream = connected.expect("client failed to connect to server");
                stream.set_nodelay(true).expect("set_nodelay");
                stream
                    .write_all(
                        b"POST /frag HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\n\r\nhe",
                    )
                    .expect("write first request chunk");
                std::thread::sleep(Duration::from_millis(60));
                stream
                    .write_all(b"llo")
                    .expect("write second request chunk");
                stream.flush().expect("flush request chunks");
                std::thread::sleep(Duration::from_millis(120));
            });
            *client_thread_setup.lock().expect("store client thread") = Some(handle);
        });
    if let Some(handle) = client_thread.lock().expect("take client thread").take() {
        handle.join().expect("client thread join");
    } else {
        panic!("client thread was not started");
    }
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_http_server_async_fragmented_body_is_parsed_across_recv_boundaries() {
    let src = r#"
import std.io;
import std.net;
import std.http_server;
import std.string;
import std.env;
import std.map;
import std.fs;

fn read_env_or(key: String, fallback: String) -> String effects { env } capabilities { env } {
    match env.get(key) {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn main() -> Int effects { io, net, env, fs, concurrency } capabilities { io, net, env, fs, concurrency } {
    let addr_file = read_env_or("AIC_HTTP_ADDR_FILE", "http_async_frag_addr.txt");
    let listener = match listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(v) => v,
        Err(_) => "",
    };
    let published = if len(addr) > 0 {
        match write_text(addr_file, addr) {
            Ok(_) => 1,
            Err(_) => 0,
        }
    } else {
        0
    };
    let server = match http_server.async_accept(listener, 15000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let parsed_ok = match async_read_request(server, 4096, 15000) {
        Ok(req) => if string.contains(req.method, "POST") && len(req.method) == 4 &&
            string.contains(req.path, "/frag-async") && len(req.path) == 11 &&
            string.contains(req.body, "hello") && len(req.body) == 5 &&
            (match map.get(req.headers, "content-length") {
                Some(v) => if string.contains(v, "5") && len(v) == 1 { 1 } else { 0 },
                None => 0,
            }) == 1 {
            1
        } else {
            0
        },
        Err(_) => 0,
    };

    let closed_server = match close(server) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_listener = match close(listener) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    if published == 1 && parsed_ok == 1 && closed_server + closed_listener == 2 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let addr_file_rel = "http_async_frag_addr.txt";
    let envs = [("AIC_HTTP_ADDR_FILE", addr_file_rel)];
    let client_thread: std::sync::Arc<std::sync::Mutex<Option<std::thread::JoinHandle<()>>>> =
        std::sync::Arc::new(std::sync::Mutex::new(None));
    let client_thread_setup = std::sync::Arc::clone(&client_thread);
    let (code, stdout, stderr) = compile_and_run_with_setup_and_args_and_input_and_env(
        src,
        &[],
        "",
        &envs,
        |root| {
            let addr_file = root.join(addr_file_rel);
            let handle = std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(15);
                let mut connect_addr: Option<String> = None;
                while Instant::now() < deadline {
                    match fs::read_to_string(&addr_file) {
                        Ok(value) => {
                            let trimmed = value.trim();
                            if !trimmed.is_empty() {
                                connect_addr = Some(trimmed.to_string());
                                break;
                            }
                        }
                        Err(_) => {}
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }

                let connect_addr = connect_addr.expect("server did not publish listen address");
                let mut connected: Option<std::net::TcpStream> = None;
                while Instant::now() < deadline {
                    match std::net::TcpStream::connect(&connect_addr) {
                        Ok(stream) => {
                            connected = Some(stream);
                            break;
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(20)),
                    }
                }

                let mut stream = connected.expect("client failed to connect to server");
                stream.set_nodelay(true).expect("set_nodelay");
                stream
                    .write_all(
                        b"POST /frag-async HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\n\r\nhe",
                    )
                    .expect("write first request chunk");
                std::thread::sleep(Duration::from_millis(60));
                stream
                    .write_all(b"llo")
                    .expect("write second request chunk");
                stream.flush().expect("flush request chunks");
                std::thread::sleep(Duration::from_millis(120));
            });
            *client_thread_setup.lock().expect("store client thread") = Some(handle);
        },
    );
    if let Some(handle) = client_thread.lock().expect("take client thread").take() {
        handle.join().expect("client thread join");
    } else {
        panic!("client thread was not started");
    }
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_http_server_async_api_example_smoke() {
    let src =
        fs::read_to_string("examples/io/http_server_async_api.aic").expect("read async example");
    let (code, stdout, stderr) = compile_and_run(&src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_http_server_async_multi_connection_roundtrip() {
    let src = r#"
import std.io;
import std.net;
import std.http_server;
import std.string;
import std.bytes;

fn str_eq(left: String, right: String) -> Int {
    if len(left) == len(right) && string.contains(left, right) {
        1
    } else {
        0
    }
}

fn req_ok(req: Request, expected: String) -> Int {
    if str_eq(req.method, "GET") == 1 && str_eq(req.path, expected) == 1 {
        1
    } else {
        0
    }
}

fn wire_ok(payload: Bytes, expected: String) -> Int {
    let text = bytes.to_string_lossy(payload);
    if string.contains(text, "HTTP/1.1 200 OK") && string.ends_with(text, expected) {
        1
    } else {
        0
    }
}

fn main() -> Int effects { io, net, concurrency } capabilities { io, net, concurrency } {
    let listener = match listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(v) => v,
        Err(_) => "",
    };

    let client1 = match tcp_connect(addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let client2 = match tcp_connect(addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let server1 = match http_server.async_accept(listener, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let server2 = match http_server.async_accept(listener, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let sent1 = match tcp_send(
        client1,
        bytes.from_string("GET /one HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    ) {
        Ok(v) => v,
        Err(_) => 0,
    };
    let sent2 = match tcp_send(
        client2,
        bytes.from_string("GET /two HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    ) {
        Ok(v) => v,
        Err(_) => 0,
    };

    let parsed1 = match async_read_request(server1, 4096, 1000) {
        Ok(req) => req_ok(req, "/one"),
        Err(_) => 0,
    };
    let parsed2 = match async_read_request(server2, 4096, 1000) {
        Ok(req) => req_ok(req, "/two"),
        Err(_) => 0,
    };

    let wrote1 = match async_write_response(server1, text_response(200, "first")) {
        Ok(v) => v,
        Err(_) => 0,
    };
    let wrote2 = match async_write_response(server2, text_response(200, "second")) {
        Ok(v) => v,
        Err(_) => 0,
    };

    let wire1 = match tcp_recv(client1, 512, 1000) {
        Ok(v) => v,
        Err(_) => bytes.empty(),
    };
    let wire2 = match tcp_recv(client2, 512, 1000) {
        Ok(v) => v,
        Err(_) => bytes.empty(),
    };

    let close_count =
        (match tcp_close(client1) { Ok(_) => 1, Err(_) => 0 }) +
        (match tcp_close(client2) { Ok(_) => 1, Err(_) => 0 }) +
        (match close(server1) { Ok(_) => 1, Err(_) => 0 }) +
        (match close(server2) { Ok(_) => 1, Err(_) => 0 }) +
        (match close(listener) { Ok(_) => 1, Err(_) => 0 });

    if sent1 > 0 && sent2 > 0 &&
        parsed1 == 1 && parsed2 == 1 &&
        wrote1 > 0 && wrote2 > 0 &&
        wire_ok(wire1, "first") == 1 &&
        wire_ok(wire2, "second") == 1 &&
        close_count == 5 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_http_server_malformed_content_length_returns_invalid_header() {
    let src = r#"
import std.io;
import std.net;
import std.http_server;
import std.bytes;

fn err_code(err: ServerError) -> Int {
    match err {
        InvalidRequest => 1,
        InvalidMethod => 2,
        InvalidHeader => 3,
        InvalidTarget => 4,
        Timeout => 5,
        ConnectionClosed => 6,
        BodyTooLarge => 7,
        Net => 8,
        Internal => 9,
    }
}

fn main() -> Int effects { io, net } capabilities { io, net  } {
    let listener = match listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(v) => v,
        Err(_) => "",
    };
    let client = match tcp_connect(addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let server = match accept(listener, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let _ = tcp_send(client, bytes.from_string("POST /bad HTTP/1.1\nHost: localhost\nContent-Length: nope\n\n"));
    let code = match read_request(server, 4096, 1000) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let closed_client = match tcp_close(client) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_server = match close(server) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_listener = match close(listener) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    if code == 3 && closed_client + closed_server + closed_listener == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_http_server_truncated_body_returns_connection_closed() {
    let src = r#"
import std.io;
import std.net;
import std.http_server;
import std.bytes;

fn err_code(err: ServerError) -> Int {
    match err {
        InvalidRequest => 1,
        InvalidMethod => 2,
        InvalidHeader => 3,
        InvalidTarget => 4,
        Timeout => 5,
        ConnectionClosed => 6,
        BodyTooLarge => 7,
        Net => 8,
        Internal => 9,
    }
}

fn main() -> Int effects { io, net } capabilities { io, net  } {
    let listener = match listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(v) => v,
        Err(_) => "",
    };
    let client = match tcp_connect(addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let server = match accept(listener, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let _ = tcp_send(client, bytes.from_string("POST /short HTTP/1.1\nHost: localhost\nContent-Length: 5\n\nhe"));
    let closed_client = match tcp_close(client) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let code = match read_request(server, 4096, 1000) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let closed_server = match close(server) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_listener = match close(listener) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    if code == 6 && closed_client + closed_server + closed_listener == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_http_server_decodes_chunked_request_body() {
    let src = r#"
import std.io;
import std.net;
import std.http_server;
import std.string;
import std.map;
import std.bytes;

fn main() -> Int effects { io, net } capabilities { io, net  } {
    let listener = match listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(v) => v,
        Err(_) => "",
    };
    let client = match tcp_connect(addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let server = match accept(listener, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let raw_req = "POST /chunk HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
    let sent = match tcp_send(client, bytes.from_string(raw_req)) {
        Ok(v) => v,
        Err(_) => 0,
    };

    let parsed_ok = match read_request(server, 4096, 1000) {
        Ok(req) => if string.contains(req.method, "POST") &&
            string.contains(req.path, "/chunk") &&
            string.contains(req.body, "hello world") && len(req.body) == 11 &&
            (match map.get(req.headers, "transfer-encoding") {
                Some(v) => if string.contains(v, "chunked") { 1 } else { 0 },
                None => 0,
            }) == 1 {
            1
        } else {
            0
        },
        Err(_) => 0,
    };

    let closed_client = match tcp_close(client) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_server = match close(server) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_listener = match close(listener) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    if sent > 0 && parsed_ok == 1 && closed_client + closed_server + closed_listener == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_http_server_malformed_chunk_framing_returns_invalid_request() {
    let src = r#"
import std.io;
import std.net;
import std.http_server;
import std.bytes;

fn err_code(err: ServerError) -> Int {
    match err {
        InvalidRequest => 1,
        InvalidMethod => 2,
        InvalidHeader => 3,
        InvalidTarget => 4,
        Timeout => 5,
        ConnectionClosed => 6,
        BodyTooLarge => 7,
        Net => 8,
        Internal => 9,
    }
}

fn main() -> Int effects { io, net } capabilities { io, net  } {
    let listener = match listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(v) => v,
        Err(_) => "",
    };
    let client = match tcp_connect(addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let server = match accept(listener, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let _ = tcp_send(client, bytes.from_string("POST /bad-chunk HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\n0\r\n\r\n"));
    let code = match read_request(server, 4096, 1000) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let closed_client = match tcp_close(client) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_server = match close(server) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_listener = match close(listener) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    if code == 1 && closed_client + closed_server + closed_listener == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_http_server_transfer_encoding_and_content_length_conflict_is_invalid_header() {
    let src = r#"
import std.io;
import std.net;
import std.http_server;
import std.bytes;

fn err_code(err: ServerError) -> Int {
    match err {
        InvalidRequest => 1,
        InvalidMethod => 2,
        InvalidHeader => 3,
        InvalidTarget => 4,
        Timeout => 5,
        ConnectionClosed => 6,
        BodyTooLarge => 7,
        Net => 8,
        Internal => 9,
    }
}

fn main() -> Int effects { io, net } capabilities { io, net  } {
    let listener = match listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(v) => v,
        Err(_) => "",
    };
    let client = match tcp_connect(addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let server = match accept(listener, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let _ = tcp_send(client, bytes.from_string("POST /conflict HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\nContent-Length: 5\r\n\r\n5\r\nhello\r\n0\r\n\r\n"));
    let code = match read_request(server, 4096, 1000) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let closed_client = match tcp_close(client) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_server = match close(server) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let closed_listener = match close(listener) {
        Ok(_) => 1,
        Err(_) => 0,
    };

    if code == 3 && closed_client + closed_server + closed_listener == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_http_server_guardrail_request_line_limit_returns_invalid_request() {
    let src = r#"
import std.io;
import std.net;
import std.http_server;
import std.bytes;

fn err_code(err: ServerError) -> Int {
    match err {
        InvalidRequest => 1,
        InvalidMethod => 2,
        InvalidHeader => 3,
        InvalidTarget => 4,
        Timeout => 5,
        ConnectionClosed => 6,
        BodyTooLarge => 7,
        Net => 8,
        Internal => 9,
    }
}

fn main() -> Int effects { io, net } capabilities { io, net } {
    let listener = match listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(v) => v,
        Err(_) => "",
    };
    let client = match tcp_connect(addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let server = match accept(listener, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let _ = tcp_send(client, bytes.from_string("GET /aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa HTTP/1.1\r\nHost: localhost\r\n\r\n"));
    let code = match read_request(server, 4096, 1000) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let closed_client = match tcp_close(client) { Ok(_) => 1, Err(_) => 0 };
    let closed_server = match close(server) { Ok(_) => 1, Err(_) => 0 };
    let closed_listener = match close(listener) { Ok(_) => 1, Err(_) => 0 };

    if code == 1 && closed_client + closed_server + closed_listener == 3 {
        print_int(42);
    } else {
        print_int(code);
    };
    0
}
"#;

    let envs = [("AIC_RT_LIMIT_HTTP_REQUEST_LINE_BYTES", "24")];
    let (code, stdout, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(src, &[], "", &envs, |_| {});
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_http_server_guardrail_header_bytes_limit_returns_invalid_header() {
    let src = r#"
import std.io;
import std.net;
import std.http_server;
import std.bytes;

fn err_code(err: ServerError) -> Int {
    match err {
        InvalidRequest => 1,
        InvalidMethod => 2,
        InvalidHeader => 3,
        InvalidTarget => 4,
        Timeout => 5,
        ConnectionClosed => 6,
        BodyTooLarge => 7,
        Net => 8,
        Internal => 9,
    }
}

fn main() -> Int effects { io, net } capabilities { io, net } {
    let listener = match listen("127.0.0.1:0") { Ok(h) => h, Err(_) => return 1 };
    let addr = match tcp_local_addr(listener) { Ok(v) => v, Err(_) => "" };
    let client = match tcp_connect(addr, 1000) { Ok(h) => h, Err(_) => return 1 };
    let server = match accept(listener, 1000) { Ok(h) => h, Err(_) => return 1 };

    let _ = tcp_send(client, bytes.from_string("GET /h HTTP/1.1\r\nHost: localhost\r\nX-Long: 12345678901234567890\r\n\r\n"));
    let code = match read_request(server, 4096, 1000) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let closed_client = match tcp_close(client) { Ok(_) => 1, Err(_) => 0 };
    let closed_server = match close(server) { Ok(_) => 1, Err(_) => 0 };
    let closed_listener = match close(listener) { Ok(_) => 1, Err(_) => 0 };

    if code == 3 && closed_client + closed_server + closed_listener == 3 {
        print_int(42);
    } else {
        print_int(code);
    };
    0
}
"#;

    let envs = [("AIC_RT_LIMIT_HTTP_HEADER_BYTES", "24")];
    let (code, stdout, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(src, &[], "", &envs, |_| {});
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_http_server_guardrail_header_count_limit_returns_invalid_header() {
    let src = r#"
import std.io;
import std.net;
import std.http_server;
import std.bytes;

fn err_code(err: ServerError) -> Int {
    match err {
        InvalidRequest => 1,
        InvalidMethod => 2,
        InvalidHeader => 3,
        InvalidTarget => 4,
        Timeout => 5,
        ConnectionClosed => 6,
        BodyTooLarge => 7,
        Net => 8,
        Internal => 9,
    }
}

fn main() -> Int effects { io, net } capabilities { io, net } {
    let listener = match listen("127.0.0.1:0") { Ok(h) => h, Err(_) => return 1 };
    let addr = match tcp_local_addr(listener) { Ok(v) => v, Err(_) => "" };
    let client = match tcp_connect(addr, 1000) { Ok(h) => h, Err(_) => return 1 };
    let server = match accept(listener, 1000) { Ok(h) => h, Err(_) => return 1 };

    let _ = tcp_send(client, bytes.from_string("GET /h HTTP/1.1\r\nHost: localhost\r\nX-A: 1\r\n\r\n"));
    let code = match read_request(server, 4096, 1000) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let closed_client = match tcp_close(client) { Ok(_) => 1, Err(_) => 0 };
    let closed_server = match close(server) { Ok(_) => 1, Err(_) => 0 };
    let closed_listener = match close(listener) { Ok(_) => 1, Err(_) => 0 };

    if code == 3 && closed_client + closed_server + closed_listener == 3 {
        print_int(42);
    } else {
        print_int(code);
    };
    0
}
"#;

    let envs = [("AIC_RT_LIMIT_HTTP_HEADER_COUNT", "1")];
    let (code, stdout, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(src, &[], "", &envs, |_| {});
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_http_server_guardrail_body_limit_returns_body_too_large() {
    let src = r#"
import std.io;
import std.net;
import std.http_server;
import std.bytes;

fn err_code(err: ServerError) -> Int {
    match err {
        InvalidRequest => 1,
        InvalidMethod => 2,
        InvalidHeader => 3,
        InvalidTarget => 4,
        Timeout => 5,
        ConnectionClosed => 6,
        BodyTooLarge => 7,
        Net => 8,
        Internal => 9,
    }
}

fn main() -> Int effects { io, net } capabilities { io, net } {
    let listener = match listen("127.0.0.1:0") { Ok(h) => h, Err(_) => return 1 };
    let addr = match tcp_local_addr(listener) { Ok(v) => v, Err(_) => "" };
    let client = match tcp_connect(addr, 1000) { Ok(h) => h, Err(_) => return 1 };
    let server = match accept(listener, 1000) { Ok(h) => h, Err(_) => return 1 };

    let _ = tcp_send(client, bytes.from_string("POST /b HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\n\r\nhello"));
    let code = match read_request(server, 4096, 1000) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let closed_client = match tcp_close(client) { Ok(_) => 1, Err(_) => 0 };
    let closed_server = match close(server) { Ok(_) => 1, Err(_) => 0 };
    let closed_listener = match close(listener) { Ok(_) => 1, Err(_) => 0 };

    if code == 7 && closed_client + closed_server + closed_listener == 3 {
        print_int(42);
    } else {
        print_int(code);
    };
    0
}
"#;

    let envs = [("AIC_RT_LIMIT_HTTP_BODY_BYTES", "4")];
    let (code, stdout, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(src, &[], "", &envs, |_| {});
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_http_server_guardrail_idle_timeout_returns_timeout() {
    let src = r#"
import std.io;
import std.net;
import std.http_server;
import std.env;
import std.fs;

fn read_env_or(key: String, fallback: String) -> String effects { env } capabilities { env } {
    match env.get(key) {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn err_code(err: ServerError) -> Int {
    match err {
        InvalidRequest => 1,
        InvalidMethod => 2,
        InvalidHeader => 3,
        InvalidTarget => 4,
        Timeout => 5,
        ConnectionClosed => 6,
        BodyTooLarge => 7,
        Net => 8,
        Internal => 9,
    }
}

fn main() -> Int effects { io, net, env, fs } capabilities { io, net, env, fs } {
    let addr_file = read_env_or("AIC_HTTP_ADDR_FILE", "http_guard_addr.txt");
    let listener = match listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(v) => v,
        Err(_) => "",
    };
    let published = match write_text(addr_file, addr) {
        Ok(_) => 1,
        Err(_) => 0,
    };
    let server = match accept(listener, 15000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let code = match read_request(server, 4096, 15000) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let closed_server = match close(server) { Ok(_) => 1, Err(_) => 0 };
    let closed_listener = match close(listener) { Ok(_) => 1, Err(_) => 0 };

    if published == 1 && code == 5 && closed_server + closed_listener == 2 {
        print_int(42);
    } else {
        print_int(code);
    };
    0
}
"#;

    let addr_file_rel = "http_guard_addr.txt";
    let envs = [
        ("AIC_HTTP_ADDR_FILE", addr_file_rel),
        ("AIC_RT_LIMIT_HTTP_READ_IDLE_MS", "40"),
        ("AIC_RT_LIMIT_HTTP_READ_TOTAL_MS", "5000"),
    ];

    let client_thread: std::sync::Arc<std::sync::Mutex<Option<std::thread::JoinHandle<()>>>> =
        std::sync::Arc::new(std::sync::Mutex::new(None));
    let client_thread_setup = std::sync::Arc::clone(&client_thread);
    let (code, stdout, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(src, &[], "", &envs, |root| {
            let addr_file = root.join(addr_file_rel);
            let handle = std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(15);
                let mut connect_addr: Option<String> = None;
                while Instant::now() < deadline {
                    if let Ok(value) = fs::read_to_string(&addr_file) {
                        let trimmed = value.trim();
                        if !trimmed.is_empty() {
                            connect_addr = Some(trimmed.to_string());
                            break;
                        }
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }

                let connect_addr = connect_addr.expect("server did not publish listen address");
                let mut stream = loop {
                    if Instant::now() >= deadline {
                        panic!("client failed to connect to server");
                    }
                    match std::net::TcpStream::connect(&connect_addr) {
                        Ok(stream) => break stream,
                        Err(_) => std::thread::sleep(Duration::from_millis(20)),
                    }
                };

                stream.set_nodelay(true).expect("set_nodelay");
                stream
                    .write_all(
                        b"POST /idle HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\n\r\nhe",
                    )
                    .expect("write partial request");
                stream.flush().expect("flush partial request");
                std::thread::sleep(Duration::from_millis(200));
            });
            *client_thread_setup.lock().expect("store client thread") = Some(handle);
        });

    if let Some(handle) = client_thread.lock().expect("take client thread").take() {
        handle.join().expect("client thread join");
    } else {
        panic!("client thread was not started");
    }

    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[test]
fn exec_router_matches_paths_params_and_order() {
    let src = fs::read_to_string("examples/io/http_router.aic").expect("read router example");
    let (code, stdout, stderr) = compile_and_run(&src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_router_invalid_method_returns_typed_error() {
    let src = r#"
import std.io;
import std.router;

fn err_code(err: RouterError) -> Int {
    match err {
        InvalidPattern => 1,
        InvalidMethod => 2,
        Capacity => 3,
        Internal => 4,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let router = match new_router() {
        Ok(value) => value,
        Err(_) => return 1,
    };
    let code = match add(router, "G ET", "/health", 1) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    print_int(code);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "2\n");
}

#[test]
fn exec_router_precedence_static_param_wildcard_and_method_filtering() {
    let src = r#"
import std.io;
import std.map;
import std.router;
import std.string;

fn str_eq(left: String, right: String) -> Int {
    if len(left) == len(right) && string.contains(left, right) {
        1
    } else {
        0
    }
}

fn route_id(router: Router, method: String, path: String) -> Int {
    match match_route(router, method, path) {
        Ok(found) => match found {
            Some(value) => value.route_id,
            None => 0,
        },
        Err(_) => -1,
    }
}

fn route_param_or_empty(router: Router, method: String, path: String, key: String) -> String {
    match match_route(router, method, path) {
        Ok(found) => match found {
            Some(value) => match map.get(value.params, key) {
                Some(v) => v,
                None => "",
            },
            None => "",
        },
        Err(_) => "",
    }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let router0 = match new_router() {
        Ok(value) => value,
        Err(_) => return 1,
    };
    let router1 = match add(router0, "GET", "/users/me", 10) {
        Ok(value) => value,
        Err(_) => return 1,
    };
    let router2 = match add(router1, "GET", "/users/:id", 20) {
        Ok(value) => value,
        Err(_) => return 1,
    };
    let router3 = match add(router2, "GET", "/users/*", 30) {
        Ok(value) => value,
        Err(_) => return 1,
    };
    let router4 = match add(router3, "*", "/users/*", 40) {
        Ok(value) => value,
        Err(_) => return 1,
    };

    let static_ok = if route_id(router4, "GET", "/users/me") == 10 { 1 } else { 0 };
    let param_ok = if route_id(router4, "GET", "/users/42") == 20 &&
        str_eq(route_param_or_empty(router4, "GET", "/users/42", "id"), "42") == 1 {
        1
    } else {
        0
    };
    let wildcard_ok = if route_id(router4, "GET", "/users/42/profile") == 30 &&
        len(route_param_or_empty(router4, "GET", "/users/42/profile", "id")) == 0 {
        1
    } else {
        0
    };
    let method_fallback_ok = if route_id(router4, "POST", "/users/42/profile") == 40 {
        1
    } else {
        0
    };

    if static_ok + param_ok + wildcard_ok + method_fallback_ok == 4 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_router_ambiguity_rejects_equal_precedence_overlap() {
    let src = r#"
import std.io;
import std.router;

fn err_code(err: RouterError) -> Int {
    match err {
        InvalidPattern => 1,
        InvalidMethod => 2,
        Capacity => 3,
        Internal => 4,
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let router0 = match new_router() {
        Ok(value) => value,
        Err(_) => return 1,
    };
    let router1 = match add(router0, "GET", "/users/:id", 1) {
        Ok(value) => value,
        Err(_) => return 1,
    };
    let first_conflict = match add_route(router1, "GET", "/users/:name", 2) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let second_conflict = match add_route(router1, "GET", "/users/:id", 3) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    if first_conflict == 1 && second_conflict == 1 {
        print_int(42);
    } else {
        print_int(first_conflict * 10 + second_conflict);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_router_ambiguity_rejects_precedence_violating_registration_order() {
    let src = r#"
import std.io;
import std.map;
import std.router;
import std.string;

fn err_code(err: RouterError) -> Int {
    match err {
        InvalidPattern => 1,
        InvalidMethod => 2,
        Capacity => 3,
        Internal => 4,
    }
}

fn str_eq(left: String, right: String) -> Int {
    if len(left) == len(right) && string.contains(left, right) {
        1
    } else {
        0
    }
}

fn route_id(router: Router, method: String, path: String) -> Int {
    match match_route(router, method, path) {
        Ok(found) => match found {
            Some(value) => value.route_id,
            None => 0,
        },
        Err(_) => -1,
    }
}

fn route_param(router: Router, method: String, path: String, key: String) -> String {
    match match_route(router, method, path) {
        Ok(found) => match found {
            Some(value) => match map.get(value.params, key) {
                Some(v) => v,
                None => "",
            },
            None => "",
        },
        Err(_) => "",
    }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let router0 = match new_router() {
        Ok(value) => value,
        Err(_) => return 1,
    };
    let router1 = match add(router0, "GET", "/users/*", 10) {
        Ok(value) => value,
        Err(_) => return 1,
    };
    let path_conflict = match add(router1, "GET", "/users/:id", 20) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let router2 = match new_router() {
        Ok(value) => value,
        Err(_) => return 1,
    };
    let router3 = match add(router2, "*", "/teams/:id", 30) {
        Ok(value) => value,
        Err(_) => return 1,
    };
    let method_conflict = match add_route(router3, "GET", "/teams/:id", 40) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let fallback_ok = if route_id(router3, "GET", "/teams/7") == 30 &&
        str_eq(route_param(router3, "GET", "/teams/7", "id"), "7") == 1 {
        1
    } else {
        0
    };

    if path_conflict == 1 && method_conflict == 1 && fallback_ok == 1 {
        print_int(42);
    } else {
        print_int(path_conflict * 100 + method_conflict * 10 + fallback_ok);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_router_route_capacity_limit_override_is_enforced() {
    let src = r#"
import std.io;
import std.router;
import std.string;

fn err_code(err: RouterError) -> Int {
    match err {
        InvalidPattern => 1,
        InvalidMethod => 2,
        Capacity => 3,
        Internal => 4,
    }
}

fn add_many(router: Router, remaining: Int) -> Result[Router, RouterError] {
    if remaining == 0 {
        Ok(router)
    } else {
        let path = f"/cap/{int_to_string(remaining)}";
        match add(router, "GET", path, remaining) {
            Ok(next) => add_many(next, remaining - 1),
            Err(err) => Err(err),
        }
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let router = match new_router() {
        Ok(value) => value,
        Err(_) => return 1,
    };
    let after_two = add_many(router, 2);
    let overflow_code = match after_two {
        Ok(next) => match add(next, "GET", "/overflow", 3) {
            Ok(_) => 0,
            Err(err) => err_code(err),
        },
        Err(err) => err_code(err) * 10,
    };
    if overflow_code == 3 {
        print_int(42);
    } else {
        print_int(overflow_code);
    };
    0
}
"#;

    let envs = [("AIC_RT_LIMIT_ROUTER_ROUTES", "2")];
    let (code, stdout, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(src, &[], "", &envs, |_| {});
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[test]
fn exec_router_route_capacity_override_allows_above_legacy_cap() {
    let src = r#"
import std.io;
import std.router;
import std.string;

fn err_code(err: RouterError) -> Int {
    match err {
        InvalidPattern => 1,
        InvalidMethod => 2,
        Capacity => 3,
        Internal => 4,
    }
}

fn add_many(router: Router, remaining: Int) -> Result[Router, RouterError] {
    if remaining == 0 {
        Ok(router)
    } else {
        let path = f"/grow/{int_to_string(remaining)}";
        match add(router, "GET", path, remaining) {
            Ok(next) => add_many(next, remaining - 1),
            Err(err) => Err(err),
        }
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let router = match new_router() {
        Ok(value) => value,
        Err(_) => return 1,
    };
    let code = match add_many(router, 130) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    if code == 0 {
        print_int(42);
    } else {
        print_int(code);
    };
    0
}
"#;

    let envs = [("AIC_RT_LIMIT_ROUTER_ROUTES", "192")];
    let (code, stdout, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(src, &[], "", &envs, |_| {});
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[test]
fn exec_json_roundtrip_and_object_operations() {
    let src = r#"
import std.io;
import std.json;
import std.string;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn main() -> Int effects { io } capabilities { io  } {
    let parsed = match parse("{\"name\":\"svc\",\"enabled\":true,\"retries\":3,\"nested\":{\"mode\":\"safe\"},\"items\":[1,2]}") {
        Ok(value) => value,
        Err(_) => object_empty(),
    };

    let name_len = match object_get(parsed, "name") {
        Ok(maybe) => match maybe {
            Some(value) => match decode_string(value) {
                Ok(text) => len(text),
                Err(_) => 0,
            },
            None => 0,
        },
        Err(_) => 0,
    };
    let retries = match object_get(parsed, "retries") {
        Ok(maybe) => match maybe {
            Some(value) => match decode_int(value) {
                Ok(v) => v,
                Err(_) => 0,
            },
            None => 0,
        },
        Err(_) => 0,
    };
    let enabled = match object_get(parsed, "enabled") {
        Ok(maybe) => match maybe {
            Some(value) => match decode_bool(value) {
                Ok(v) => bool_to_int(v),
                Err(_) => 0,
            },
            None => 0,
        },
        Err(_) => 0,
    };

    let updated = match object_set(parsed, "timeout_ms", encode_int(250)) {
        Ok(value) => value,
        Err(_) => object_empty(),
    };
    let timeout = match object_get(updated, "timeout_ms") {
        Ok(maybe) => match maybe {
            Some(value) => match decode_int(value) {
                Ok(v) => v,
                Err(_) => 0,
            },
            None => 0,
        },
        Err(_) => 0,
    };

    let text = match stringify(updated) {
        Ok(s) => s,
        Err(_) => "",
    };
    let reparsed_kind = match parse(text) {
        Ok(value) => match kind(value) {
            ObjectValue => 1,
            _ => 0,
        },
        Err(_) => 0,
    };

    if name_len == 3 && retries == 3 && enabled == 1 && timeout == 250 && len(text) > 0 && reparsed_kind == 1 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_json_malformed_and_type_errors_are_stable() {
    let src = r#"
import std.io;
import std.json;

fn err_code(err: JsonError) -> Int {
    match err {
        InvalidJson => 1,
        InvalidType => 2,
        MissingField => 3,
        InvalidNumber => 4,
        InvalidString => 5,
        InvalidInput => 6,
        Internal => 7,
        UnknownVariant(_) => 8,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let malformed = match parse("{\"name\":") {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let wrong_type = match decode_int(encode_string("abc")) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let invalid_number = match parse("1.25") {
        Ok(value) => match decode_int(value) {
            Ok(_) => 0,
            Err(err) => err_code(err),
        },
        Err(_) => 0,
    };
    let invalid_string = match parse("\"\\uD800\"") {
        Ok(value) => match decode_string(value) {
            Ok(_) => 0,
            Err(err) => err_code(err),
        },
        Err(err) => err_code(err),
    };

    print_int(malformed * 1000 + wrong_type * 100 + invalid_number * 10 + invalid_string);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "1245\n");
}

#[test]
fn exec_json_runtime_hardening_limits_and_format_failures_are_deterministic() {
    let src = r#"
import std.io;
import std.json;

fn err_code(err: JsonError) -> Int {
    match err {
        InvalidJson => 1,
        InvalidType => 2,
        MissingField => 3,
        InvalidNumber => 4,
        InvalidString => 5,
        InvalidInput => 6,
        Internal => 7,
        UnknownVariant(_) => 8,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let over_depth = match parse("[[[[[0]]]]]") {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let over_size = match parse("{\"payload\":\"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789\"}") {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let invalid_escape = match parse("\"\\q\"") {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let invalid_utf = match parse("\"\\uD800\"") {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let malformed_number = match parse("01") {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };
    let overflow_int = match parse("9223372036854775808") {
        Ok(v) => match decode_int(v) {
            Ok(_) => 0,
            Err(err) => err_code(err),
        },
        Err(err) => err_code(err),
    };
    let overflow_float = match parse("1e309") {
        Ok(v) => match decode_float(v) {
            Ok(_) => 0,
            Err(err) => err_code(err),
        },
        Err(err) => err_code(err),
    };

    let score = over_depth * 1000000 +
        over_size * 100000 +
        invalid_escape * 10000 +
        invalid_utf * 1000 +
        malformed_number * 100 +
        overflow_int * 10 +
        overflow_float;
    print_int(score);
    0
}
"#;

    let envs = [
        ("AIC_RT_LIMIT_JSON_DEPTH", "4"),
        ("AIC_RT_LIMIT_JSON_BYTES", "48"),
    ];
    let (code, stdout, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(src, &[], "", &envs, |_| {});
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "6655444\n");
}

#[test]
fn exec_json_option_null_semantics() {
    let src = r#"
import std.io;
import std.json;

fn main() -> Int effects { io } capabilities { io  } {
    let doc = match parse("{\"a\":null,\"b\":7,\"c\":null}") {
        Ok(value) => value,
        Err(_) => object_empty(),
    };

    let a_score = match object_get(doc, "a") {
        Ok(maybe) => match maybe {
            Some(raw) => if is_null(raw) { 10 } else {
                match decode_int(raw) {
                    Ok(v) => v,
                    Err(_) => 0,
                }
            },
            None => 10,
        },
        Err(_) => 0,
    };
    let b_score = match object_get(doc, "b") {
        Ok(maybe) => match maybe {
            Some(raw) => if is_null(raw) { 10 } else {
                match decode_int(raw) {
                    Ok(v) => v,
                    Err(_) => 0,
                }
            },
            None => 10,
        },
        Err(_) => 0,
    };
    let c_score = match object_get(doc, "c") {
        Ok(maybe) => match maybe {
            Some(raw) => if is_null(raw) { 10 } else {
                match decode_int(raw) {
                    Ok(v) => v,
                    Err(_) => 0,
                }
            },
            None => 10,
        },
        Err(_) => 0,
    };
    let missing_score = match object_get(doc, "missing") {
        Ok(maybe) => match maybe {
            Some(raw) => if is_null(raw) { 10 } else {
                match decode_int(raw) {
                    Ok(v) => v,
                    Err(_) => 0,
                }
            },
            None => 10,
        },
        Err(_) => 0,
    };

    if a_score + b_score + c_score + missing_score == 37 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_float_arithmetic_and_comparisons() {
    let src = r#"
import std.io;

fn main() -> Int effects { io } capabilities { io  } {
    let total32 = (3.5f32 + 2.0f32) * 2.0f32;
    let gt32 = if total32 > 10.0f32 { 1 } else { 0 };
    let eq32 = if total32 == 11.0f32 { 1 } else { 0 };

    let total64 = (3.5f64 + 2.0f64) * 2.0f64;
    let gt64 = if total64 > 10.0f64 { 1 } else { 0 };
    let eq64 = if total64 == 11.0f64 { 1 } else { 0 };

    let alias_total: Float = (3.5 + 2.0) * 2.0;
    let alias_ok = if alias_total == 11.0 { 1 } else { 0 };

    if gt32 + eq32 + gt64 + eq64 + alias_ok == 5 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_float_string_and_json_roundtrip() {
    let src = r#"
import std.io;
import std.json;

fn near(a: Float64, b: Float64, eps: Float64) -> Bool {
    let diff = if a > b { a - b } else { b - a };
    diff <= eps
}

fn main() -> Int effects { io } capabilities { io  } {
    let alias_value: Float = 3.125;
    let alias_roundtrip = match decode_float(encode_float(alias_value)) {
        Ok(v) => v,
        Err(_) => 0.0,
    };
    let f64_roundtrip = match decode_float(encode_float(6.5f64)) {
        Ok(v) => v,
        Err(_) => 0.0,
    };
    let f32_roundtrip = match decode_float(encode_float(1.25f32 as Float64)) {
        Ok(v) => v,
        Err(_) => 0.0,
    };
    let decode_bad = match decode_float(encode_string("abc")) {
        Ok(_) => 0,
        Err(_) => 1,
    };

    if near(alias_roundtrip, 3.125, 0.0000001)
        && near(f64_roundtrip, 6.5, 0.0000001)
        && near(f32_roundtrip, 1.25, 0.0000001)
        && decode_bad == 1
    {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_float_const_defaults_respect_typed_surfaces() {
    let src = r#"
import std.io;

const C32: Float32 = 1.5f32 + 2.5f32;
const C64: Float64 = 1.5f64 + 2.5f64;
const CALIAS: Float = 1.5 + 2.5;

fn main() -> Int effects { io } capabilities { io  } {
    let c32_ok = if C32 == 4.0f32 { 1 } else { 0 };
    let c64_ok = if C64 == 4.0f64 { 1 } else { 0 };
    let alias_ok = if CALIAS == 4.0 { 1 } else { 0 };
    if c32_ok + c64_ok + alias_ok == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

/// `Float` and `Float64` were two types in code generation. `return result`
/// even built and gave `Ok(0)`.
#[test]
fn exec_float_and_float64_are_one_type() {
    let src = r#"
import std.io;
import std.vec;

struct Cell[T] { v: T }
trait Bits[T] { fn bits(self: T) -> Int; }
impl Bits[Float] { fn bits(self: Float) -> Int { 64 } }

fn failed() -> Result[Int, Float64] { Err(1.5) }
fn by_return() -> Result[Int, Float] { let result = failed(); return result; }
fn by_try() -> Result[Int, Float] { let value = failed()?; Ok(value) }
fn by_tail() -> Result[Int, Float] { failed() }
fn sum(values: Vec[Float]) -> Float { let mut total = 0.0; for value in values { total += value; }; total }
fn apply(f: Fn(Float) -> Float) -> Float { f(1.5) }
fn branch(flag: Bool, x: Float) -> Float { if flag { let y = 1.5; y } else { x } }
fn bits_of[T: Bits](value: T) -> Int { value.bits() }

fn half(result: Result[Int, Float]) -> Int {
    match result { Ok(value) => value, Err(error) => if error == 1.5 { 7 } else { 8 } }
}

fn main() -> Int effects { io } capabilities { io } {
    print_int(half(by_return()));
    print_int(half(by_try()));
    print_int(half(by_tail()));
    let values: Vec[Float64] = [1.5, 2.5];
    print_int(if sum(values) == 4.0 { 7 } else { 8 });
    let cell: Cell[Float64] = Cell { v: 1.5 };
    let same: Cell[Float] = cell;
    print_int(if same.v == 1.5 { 7 } else { 8 });
    print_int(if apply(|x: Float64| -> Float64 { x }) == branch(true, 2.5) { 7 } else { 8 });
    let wide: Float64 = 2.5;
    print_int(wide.bits() + bits_of(wide));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "7\n7\n7\n7\n7\n7\n128\n");
}

/// Constants were computed in `f64` and rounded once at the end, so `SUM` was
/// 16777218.
#[test]
fn exec_float32_constants_round_like_the_same_code_at_run_time() {
    let src = r#"
import std.io;

const START: Float32 = 16777216.0;
const SUM: Float32 = START + 1.0 + 1.0;
const REST: Float32 = 0.1f32 + 0.2f32 - 0.3f32;
const EQUAL: Bool = START == 16777216.0 + 1.0;
const WIDE: Float64 = 16777216.0 + 1.0 + 1.0;
struct Limits { most: Float32 = 3.4e38f32 * 10.0f32 / 10.0f32, id: Int }

fn main() -> Int effects { io } capabilities { io } {
    let start: Float32 = 16777216.0;
    let sum: Float32 = start + 1.0 + 1.0;
    let rest: Float32 = 0.1f32 + 0.2f32 - 0.3f32;
    let most = 3.4e38f32 * 10.0f32 / 10.0f32;
    print_int(if SUM == sum && SUM == start { 1 } else { 0 });
    print_int(if REST == rest && REST == 0.0f32 { 1 } else { 0 });
    print_int(if EQUAL && start == 16777216.0 + 1.0 { 1 } else { 0 });
    print_int(if WIDE == 16777218.0 { 1 } else { 0 });
    print_int(if Limits { id: 1 }.most == most { 1 } else { 0 });
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "1\n1\n1\n1\n1\n");
}

/// Values above `Int128`'s maximum were `E1317`, although the type holds them.
#[test]
fn exec_uint128_constants_are_exact() {
    let src = r#"
import std.io;

const BIG: UInt128 = 340282366920938463463374607431768211455;
const HALF: UInt128 = BIG / 2 + 1;
const HIGH: UInt128 = 1 << 127;
const NOT: UInt128 = ~0;
const TOP: UInt128 = BIG >> 127;
const PRODUCT: UInt128 = HALF / 2 * 3;
const MASK: UInt128 = BIG ^ 0xFF;
const IS_LESS: Bool = HALF < BIG;
const LOW: Int128 = -170141183460469231731687303715884105728 + 1;
struct Id { value: UInt128 = 340282366920938463463374607431768211454 }

fn main() -> Int effects { io } capabilities { io } {
    let big: UInt128 = 340282366920938463463374607431768211455;
    let high = 1u128 << 127;
    println_str(f"{BIG} {HALF} {TOP} {BIG % 10}");
    println_str(f"{PRODUCT} {MASK} {LOW} {Id { }.value}");
    println_str(f"{BIG == big} {HIGH == high} {HALF == high} {NOT == big} {IS_LESS}");
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    let big = u128::MAX;
    let lines = [
        format!("{big} {} 1 5", big / 2 + 1),
        format!(
            "{} {} {} {}",
            big / 4 * 3 + 3,
            big ^ 0xFF,
            i128::MIN + 1,
            big - 1
        ),
        "true true true true true".to_string(),
    ];
    assert_eq!(stdout.lines().collect::<Vec<_>>(), lines);
}

#[test]
fn exec_float_mixed_width_arithmetic_reports_type_error() {
    let src = r#"
fn main() -> Int {
    let left: Float32 = 1.0f32;
    let right: Float64 = 2.0f64;
    let _bad = left + right;
    0
}
"#;
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(&path, src).expect("write source");
    let front = run_frontend(&path).expect("frontend");
    assert!(
        has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    assert!(
        front
            .diagnostics
            .iter()
            .any(|d| d.code == "E1230" && d.message.contains("matching float widths")),
        "diagnostics={:#?}",
        front.diagnostics
    );
}

#[test]
fn exec_numeric_bigint_biguint_decimal_runtime_paths() {
    let src = r#"
import std.io;
import std.numeric;
import std.string;

fn string_eq(left: String, right: String) -> Bool {
    string.len(left) == string.len(right) && string.contains(left, right)
}

fn bigint_ok(v: Result[BigInt, String], expected: String) -> Int {
    match v {
        Ok(value) => if string_eq(numeric.big_int_to_string(value), expected) { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn biguint_ok(v: Result[BigUInt, String], expected: String) -> Int {
    match v {
        Ok(value) => if string_eq(numeric.big_uint_to_string(value), expected) { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn decimal_ok(v: Result[Decimal, String], expected: String) -> Int {
    match v {
        Ok(value) => if string_eq(numeric.decimal_to_string(value), expected) { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn bigint_err(v: Result[BigInt, String]) -> Int {
    match v {
        Ok(_) => 0,
        Err(err) => if string.len(err) > 0 { 1 } else { 0 },
    }
}

fn biguint_err(v: Result[BigUInt, String]) -> Int {
    match v {
        Ok(_) => 0,
        Err(err) => if string.len(err) > 0 { 1 } else { 0 },
    }
}

fn decimal_err(v: Result[Decimal, String]) -> Int {
    match v {
        Ok(_) => 0,
        Err(err) => if string.len(err) > 0 { 1 } else { 0 },
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let big_int_add_ok =
        match numeric.parse_big_int("123456789012345678901234567890") {
            Ok(a) => match numeric.parse_big_int("987654321098765432109876543210") {
                Ok(b) => bigint_ok(
                    numeric.big_int_add(a, b),
                    "1111111110111111111011111111100"
                ),
                Err(_) => 0,
            },
            Err(_) => 0,
        };
    let big_int_sub_ok = bigint_ok(
        numeric.big_int_sub(numeric.big_int_from_int(7), numeric.big_int_from_int(42)),
        "-35"
    );
    let big_int_mul_ok =
        match numeric.parse_big_int("12345678901234567890") {
            Ok(a) => match numeric.parse_big_int("9") {
                Ok(b) => bigint_ok(numeric.big_int_mul(a, b), "111111110111111111010"),
                Err(_) => 0,
            },
            Err(_) => 0,
        };
    let big_int_div_ok =
        match numeric.parse_big_int("-100") {
            Ok(a) => match numeric.parse_big_int("3") {
                Ok(b) => bigint_ok(numeric.big_int_div(a, b), "-33"),
                Err(_) => 0,
            },
            Err(_) => 0,
        };
    let big_int_parse_err = bigint_err(numeric.parse_big_int("12x"));
    let big_int_div_zero_err = bigint_err(
        numeric.big_int_div(numeric.big_int_from_int(1), numeric.big_int_from_int(0))
    );

    let big_uint_add_ok =
        match numeric.parse_big_uint("18446744073709551616") {
            Ok(a) => match numeric.parse_big_uint("10") {
                Ok(b) => biguint_ok(numeric.big_uint_add(a, b), "18446744073709551626"),
                Err(_) => 0,
            },
            Err(_) => 0,
        };
    let big_uint_underflow_err =
        match numeric.parse_big_uint("1") {
            Ok(a) => match numeric.parse_big_uint("2") {
                Ok(b) => biguint_err(numeric.big_uint_sub(a, b)),
                Err(_) => 0,
            },
            Err(_) => 0,
        };
    let big_uint_div_zero_err =
        match numeric.parse_big_uint("7") {
            Ok(a) => match numeric.parse_big_uint("0") {
                Ok(b) => biguint_err(numeric.big_uint_div(a, b)),
                Err(_) => 0,
            },
            Err(_) => 0,
        };

    let decimal_parse_ok = decimal_ok(numeric.parse_decimal("0012.3400"), "12.34");
    let decimal_add_ok =
        match numeric.parse_decimal("1.20") {
            Ok(a) => match numeric.parse_decimal("2.03") {
                Ok(b) => decimal_ok(numeric.decimal_add(a, b), "3.23"),
                Err(_) => 0,
            },
            Err(_) => 0,
        };
    let decimal_sub_ok =
        match numeric.parse_decimal("5.0") {
            Ok(a) => match numeric.parse_decimal("7.25") {
                Ok(b) => decimal_ok(numeric.decimal_sub(a, b), "-2.25"),
                Err(_) => 0,
            },
            Err(_) => 0,
        };
    let decimal_mul_ok =
        match numeric.parse_decimal("2.5") {
            Ok(a) => match numeric.parse_decimal("4") {
                Ok(b) => decimal_ok(numeric.decimal_mul(a, b), "10"),
                Err(_) => 0,
            },
            Err(_) => 0,
        };
    let decimal_div_ok =
        match numeric.parse_decimal("1") {
            Ok(a) => match numeric.parse_decimal("8") {
                Ok(b) => decimal_ok(numeric.decimal_div(a, b), "0.125"),
                Err(_) => 0,
            },
            Err(_) => 0,
        };
    let decimal_parse_err = decimal_err(numeric.parse_decimal("1.2.3"));
    let decimal_div_zero_err =
        match numeric.parse_decimal("7.5") {
            Ok(a) => match numeric.parse_decimal("0") {
                Ok(b) => decimal_err(numeric.decimal_div(a, b)),
                Err(_) => 0,
            },
            Err(_) => 0,
        };

    let score =
        big_int_add_ok +
        big_int_sub_ok +
        big_int_mul_ok +
        big_int_div_ok +
        big_int_parse_err +
        big_int_div_zero_err +
        big_uint_add_ok +
        big_uint_underflow_err +
        big_uint_div_zero_err +
        decimal_parse_ok +
        decimal_add_ok +
        decimal_sub_ok +
        decimal_mul_ok +
        decimal_div_ok +
        decimal_parse_err +
        decimal_div_zero_err;
    if score == 16 {
        print_int(42);
    } else {
        print_int(score);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_numeric_examples_smoke() {
    for path in [
        "examples/types/bigint_factorial.aic",
        "examples/types/decimal_invoice_total.aic",
    ] {
        let src = fs::read_to_string(path).expect("read numeric example");
        let (code, stdout, stderr) = compile_and_run(&src);
        assert_eq!(code, 0, "path={path} stderr={stderr}");
        assert_eq!(stdout, "42\n", "path={path}");
    }
}

#[test]
fn exec_json_seeded_roundtrip_property_check() {
    let src = r#"
import std.io;
import std.json;
import std.rand;
import std.string;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn int_roundtrip(v: Int) -> Int {
    match decode_int(encode_int(v)) {
        Ok(got) => if got == v { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn bool_roundtrip(v: Bool) -> Int {
    match decode_bool(encode_bool(v)) {
        Ok(got) => if got == v { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn string_roundtrip(v: String) -> Int {
    match decode_string(encode_string(v)) {
        Ok(got) => if len(got) == len(v) { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, rand } capabilities { io, rand  } {
    seed(20260220);
    let i1 = random_range(0, 500);
    let i2 = random_range(0, 500);
    let i3 = random_range(0, 500);
    let b1 = random_bool();
    let b2 = random_bool();
    let s1 = if b1 { "alpha" } else { "beta" };
    let s2 = if b2 { "gamma" } else { "pi" };

    let score =
        int_roundtrip(i1) +
        int_roundtrip(i2) +
        int_roundtrip(i3) +
        bool_roundtrip(b1) +
        bool_roundtrip(b2) +
        string_roundtrip(s1) +
        string_roundtrip(s2);

    if score == 7 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_json_serde_nested_adts_roundtrip() {
    let src = r#"
import std.io;
import std.json;
import std.string;

struct Credentials {
    user: String,
    pass: String,
}

enum Event {
    Ping,
    Data(Credentials),
    Fault(String),
}

struct Envelope[T] {
    version: Int,
    data: T,
}

fn main() -> Int effects { io } capabilities { io  } {
    let creds = Credentials {
        user: "alice",
        pass: "p@ss",
    };
    let event: Event = Data(creds);
    let message = Envelope {
        version: 2,
        data: event,
    };

    let encoded = match encode(message) {
        Ok(value) => value,
        Err(_) => encode_null(),
    };
    let wire = match stringify(encoded) {
        Ok(text) => text,
        Err(_) => "",
    };
    let parsed = match parse(wire) {
        Ok(value) => value,
        Err(_) => encode_null(),
    };
    let marker: Option[Envelope[Event]] = None();
    let fallback_event: Event = Ping();
    let decoded: Envelope[Event] = match decode_with(parsed, marker) {
        Ok(value) => value,
        Err(_) => Envelope {
            version: 0,
            data: fallback_event,
        },
    };

    let model_marker: Option[Envelope[Event]] = None();
    let schema_text = match schema(model_marker) {
        Ok(text) => text,
        Err(_) => "",
    };

    let variant_score = match decoded.data {
        Data(payload) => if len(payload.user) == 5 && len(payload.pass) == 4 { 1 } else { 0 },
        _ => 0,
    };
    let version_score = if decoded.version == 2 { 1 } else { 0 };
    let schema_score = if len(schema_text) > 80 { 1 } else { 0 };

    if variant_score + version_score + schema_score == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_json_serde_backward_compat_fixtures() {
    let src = r#"
import std.io;
import std.json;

struct ConfigV2 {
    host: String,
    port: Int,
    tls: Bool,
}

enum WireEvent {
    Ping,
    Data(Int),
}

fn err_code(err: JsonError) -> Int {
    match err {
        InvalidJson => 1,
        InvalidType => 2,
        MissingField => 3,
        InvalidNumber => 4,
        InvalidString => 5,
        InvalidInput => 6,
        Internal => 7,
        UnknownVariant(_) => 8,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let old_doc = match parse("{\"host\":\"svc\",\"port\":8080}") {
        Ok(value) => value,
        Err(_) => encode_null(),
    };
    let cfg_marker: Option[ConfigV2] = None();
    let missing_field = match decode_with(old_doc, cfg_marker) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    let future_enum = match parse("{\"tag\":9,\"value\":null}") {
        Ok(value) => value,
        Err(_) => encode_null(),
    };
    let ev_marker: Option[WireEvent] = None();
    let unknown_tag = match decode_with(future_enum, ev_marker) {
        Ok(_) => 0,
        Err(err) => err_code(err),
    };

    print_int(missing_field * 10 + unknown_tag);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "32\n");
}

#[test]
fn exec_json_serde_schema_golden_is_deterministic() {
    let src = r#"
import std.io;
import std.json;

struct User {
    name: String,
    id: Int,
}

enum Status {
    Active,
    Suspended,
}

struct Model {
    user: User,
    status: Status,
}

fn main() -> Int effects { io } capabilities { io  } {
    let marker1: Option[Model] = None();
    let marker2: Option[Model] = None();
    let s1 = match schema(marker1) {
        Ok(text) => text,
        Err(_) => "",
    };
    let s2 = match schema(marker2) {
        Ok(text) => text,
        Err(_) => "",
    };
    print_str(s1);
    print_str(s2);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    let expected = "{\"kind\":\"struct\",\"name\":\"Model\",\"fields\":[{\"name\":\"status\",\"type\":{\"kind\":\"enum\",\"name\":\"Status\",\"tag_encoding\":\"name\",\"variants\":[{\"name\":\"Active\",\"payload\":null},{\"name\":\"Suspended\",\"payload\":null}]}},{\"name\":\"user\",\"type\":{\"kind\":\"struct\",\"name\":\"User\",\"fields\":[{\"name\":\"id\",\"type\":{\"kind\":\"int\"}},{\"name\":\"name\",\"type\":{\"kind\":\"string\"}}]}}]}";
    let expected_stdout = format!("{expected}{expected}");
    assert_eq!(stdout, expected_stdout);
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_url_http_types_normalize_and_integrate_with_net() {
    let src = r#"
import std.http;
import std.io;
import std.net;
import std.string;
import std.url;
import std.vec;

fn main() -> Int effects { io, net } capabilities { io, net  } {
    let fallback = UrlView {
        scheme: "",
        host: "",
        port: None(),
        path: "/",
        query: "",
        fragment: "",
    };
    let parsed = match parse("https://Example.COM:443/api/v1?x=1#frag") {
        Ok(value) => value,
        Err(_) => fallback,
    };
    let normalized = match normalize(parsed) {
        Ok(value) => value,
        Err(_) => "",
    };
    let method = match parse_method("POST") {
        Ok(value) => value,
        Err(_) => Get(),
    };
    let method_text = match method_name(method) {
        Ok(value) => value,
        Err(_) => "",
    };

    let h = match header("Content-Type", "application/json") {
        Ok(value) => value,
        Err(_) => HttpHeader { name: "", value: "" },
    };
    let h_ok = if len(h.name) == 12 && len(h.value) == 16 { 1 } else { 0 };

    let empty_headers: Vec[HttpHeader] = vec.new_vec();
    let req_ok = match request(method, "/v1/data", empty_headers, "{}") {
        Ok(req) => if len(req.target) == 8 { 1 } else { 0 },
        Err(_) => 0,
    };
    let empty_headers2: Vec[HttpHeader] = vec.new_vec();
    let resp_ok = match response(201, empty_headers2, "ok") {
        Ok(resp) => if resp.status == 201 && len(resp.reason) > 0 && len(resp.body) == 2 { 1 } else { 0 },
        Err(_) => 0,
    };

    let listen_url = match parse("tcp://127.0.0.1:0") {
        Ok(value) => value,
        Err(_) => fallback,
    };
    let bind_addr = match net_addr(listen_url) {
        Ok(value) => value,
        Err(_) => "",
    };
    let listener = match tcp_listen(bind_addr) {
        Ok(handle) => handle,
        Err(_) => return 1,
    };
    let local_addr = match tcp_local_addr(listener) {
        Ok(value) => value,
        Err(_) => "",
    };
    let closed = match tcp_close(listener) {
        Ok(value) => if value { 1 } else { 0 },
        Err(_) => 0,
    };

    let normalized_url = match parse(normalized) {
        Ok(value) => value,
        Err(_) => fallback,
    };
    let normalized_ok =
        if len(normalized_url.scheme) == 5 &&
            len(normalized_url.host) == 11 &&
            has_explicit_port(normalized_url) == false &&
            len(normalized_url.path) == 7 &&
            len(normalized_url.query) == 3 &&
            len(normalized_url.fragment) == 4 {
            1
        } else {
            0
        };
    let method_ok = if len(method_text) == 4 { 1 } else { 0 };
    let net_ok = if len(bind_addr) > 0 && len(local_addr) > 0 && closed == 1 { 1 } else { 0 };

    if normalized_ok + method_ok + h_ok + req_ok + resp_ok + net_ok == 6 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_url_http_malformed_inputs_return_deterministic_errors() {
    let src = r#"
import std.http;
import std.io;
import std.url;
import std.vec;

fn url_err_code(err: UrlError) -> Int {
    match err {
        InvalidUrl => 1,
        InvalidScheme => 2,
        InvalidHost => 3,
        InvalidPort => 4,
        InvalidPath => 5,
        InvalidInput => 6,
        Internal => 7,
    }
}

fn http_err_code(err: HttpError) -> Int {
    match err {
        InvalidMethod => 1,
        InvalidStatus => 2,
        InvalidHeaderName => 3,
        InvalidHeaderValue => 4,
        InvalidTarget => 5,
        InvalidInput => 6,
        Internal => 7,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let bad_scheme = match parse("1tp://example.com") {
        Ok(_) => 0,
        Err(err) => url_err_code(err),
    };
    let bad_host = match parse("http:///x") {
        Ok(_) => 0,
        Err(err) => url_err_code(err),
    };
    let bad_port = match parse("http://example.com:99999/x") {
        Ok(_) => 0,
        Err(err) => url_err_code(err),
    };
    let port_80: UInt16 = 80;
    let bad_path = match normalize(UrlView {
        scheme: "http",
        host: "example.com",
        port: Some(port_80),
        path: "bad-path",
        query: "",
        fragment: "",
    }) {
        Ok(_) => 0,
        Err(err) => url_err_code(err),
    };

    let bad_method = match parse_method("TRACE") {
        Ok(_) => 0,
        Err(err) => http_err_code(err),
    };
    let bad_status = match status_reason(99) {
        Ok(_) => 0,
        Err(err) => http_err_code(err),
    };
    let bad_header_name = match header("Bad Header", "ok") {
        Ok(_) => 0,
        Err(err) => http_err_code(err),
    };
    let bad_header_value = match header("X-Test", "ok\nbad") {
        Ok(_) => 0,
        Err(err) => http_err_code(err),
    };
    let empty_headers: Vec[HttpHeader] = vec.new_vec();
    let bad_target = match request(Get(), "bad-target", empty_headers, "") {
        Ok(_) => 0,
        Err(err) => http_err_code(err),
    };

    let score =
        bad_scheme * 100000000 +
        bad_host * 10000000 +
        bad_port * 1000000 +
        bad_path * 100000 +
        bad_method * 10000 +
        bad_status * 1000 +
        bad_header_name * 100 +
        bad_header_value * 10 +
        bad_target;
    print_int(score);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "234512345\n");
}

#[test]
fn exec_fixed_width_bridge_helpers_enforce_boundaries_across_std_modules() {
    let src = r#"
import std.env;
import std.http;
import std.http_server;
import std.io;
import std.proc;
import std.url;

fn proc_invalid_input(err: ProcError) -> Int {
    match err {
        InvalidInput => 1,
        _ => 0,
    }
}

fn url_invalid_port(err: UrlError) -> Int {
    match err {
        InvalidPort => 1,
        _ => 0,
    }
}

fn http_invalid_status(err: HttpError) -> Int {
    match err {
        InvalidStatus => 1,
        _ => 0,
    }
}

fn http_server_internal(err: ServerError) -> Int {
    match err {
        Internal => 1,
        _ => 0,
    }
}

fn proc_handle_ok(v: Result[UInt32, ProcError], expected: UInt32) -> Int {
    match v {
        Ok(value) => if value == expected { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn proc_handle_roundtrip(v: Result[UInt32, ProcError], expected: Int) -> Int {
    match v {
        Ok(value) => if value as Int == expected { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn proc_status_ok(v: Result[ProcExitStatus, ProcError], expected: ProcExitStatus) -> Int {
    match v {
        Ok(value) => if value == expected { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn url_port_roundtrip(v: Result[Option[UInt16], UrlError], expected: Int) -> Int {
    match v {
        Ok(port) => if url_port_to_int(port) == expected { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn http_status_roundtrip(v: Result[UInt16, HttpError], expected: Int) -> Int {
    match v {
        Ok(status) => if http_status_to_int(status) == expected { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn http_server_status_roundtrip(v: Result[UInt16, ServerError], expected: Int) -> Int {
    match v {
        Ok(status) => if http_server_status_to_int(status) == expected { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let zero_i32 = proc_nonnegative_int_to_i32(0);
    let one_i32 = proc_nonnegative_int_to_i32(1);
    let max_i32 = proc_nonnegative_int_to_i32(2147483647);
    let min_i32 = (zero_i32 - max_i32) - one_i32;
    let max_pid: UInt32 = 4294967295u32;

    let proc_handle_zero = proc_handle_ok(proc_pid_from_int(0), 0u32);
    let proc_handle_mid = proc_handle_roundtrip(proc_pid_from_int(65535), 65535);
    let proc_handle_max = proc_handle_ok(proc_pid_from_int(4294967295), max_pid);
    let proc_handle_negative = match proc_pid_from_int(-1) {
        Ok(_) => 0,
        Err(err) => proc_invalid_input(err),
    };
    let proc_handle_overflow = match proc_pid_from_int(4294967296) {
        Ok(_) => 0,
        Err(err) => proc_invalid_input(err),
    };

    let proc_status_min = proc_status_ok(proc_exit_status_from_int(-2147483648), min_i32);
    let proc_status_max = proc_status_ok(proc_exit_status_from_int(2147483647), max_i32);
    let proc_status_too_low = match proc_exit_status_from_int(-2147483649) {
        Ok(_) => 0,
        Err(err) => proc_invalid_input(err),
    };
    let proc_status_too_high = match proc_exit_status_from_int(2147483648) {
        Ok(_) => 0,
        Err(err) => proc_invalid_input(err),
    };

    let env_zero = if env_i32_to_int(zero_i32) == 0 { 1 } else { 0 };
    let env_pos = if env_i32_to_int(proc_nonnegative_int_to_i32(32767)) == 32767 { 1 } else { 0 };
    let env_negative_input = zero_i32 - proc_nonnegative_int_to_i32(32768);
    let env_neg = if env_i32_to_int(env_negative_input) == -32768 { 1 } else { 0 };

    let url_none = url_port_roundtrip(url_port_from_int(-1), -1);
    let url_zero = url_port_roundtrip(url_port_from_int(0), 0);
    let url_max = url_port_roundtrip(url_port_from_int(65535), 65535);
    let url_over = match url_port_from_int(65536) {
        Ok(_) => 0,
        Err(err) => url_invalid_port(err),
    };

    let http_zero = http_status_roundtrip(http_status_from_int(0), 0);
    let http_max = http_status_roundtrip(http_status_from_int(65535), 65535);
    let http_neg = match http_status_from_int(-1) {
        Ok(_) => 0,
        Err(err) => http_invalid_status(err),
    };
    let http_over = match http_status_from_int(65536) {
        Ok(_) => 0,
        Err(err) => http_invalid_status(err),
    };

    let server_zero = http_server_status_roundtrip(http_server_status_from_int(0), 0);
    let server_max = http_server_status_roundtrip(http_server_status_from_int(65535), 65535);
    let server_neg = match http_server_status_from_int(-1) {
        Ok(_) => 0,
        Err(err) => http_server_internal(err),
    };
    let server_over = match http_server_status_from_int(65536) {
        Ok(_) => 0,
        Err(err) => http_server_internal(err),
    };

    let score =
        proc_handle_zero + proc_handle_mid + proc_handle_max + proc_handle_negative + proc_handle_overflow +
        proc_status_min + proc_status_max + proc_status_too_low + proc_status_too_high +
        env_zero + env_pos + env_neg +
        url_none + url_zero + url_max + url_over +
        http_zero + http_max + http_neg + http_over +
        server_zero + server_max + server_neg + server_over;
    if score == 24 {
        print_int(42);
    } else {
        print_int(score);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_io_read_variants_and_prompt_behaviors() {
    let src = r#"
import std.io;
import std.string;

fn io_err_code(err: IoError) -> Int {
    match err {
        EndOfInput => 1,
        InvalidInput => 2,
        Io => 3,
    }
}

fn ok_len(v: Result[String, IoError], n: Int) -> Int {
    match v {
        Ok(text) => if len(text) == n { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn ok_char(v: Result[String, IoError], expected: String) -> Int {
    match v {
        Ok(text) => if len(text) == len(expected) && string.starts_with(text, expected) { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn expect_err(v: Result[String, IoError], code: Int) -> Int {
    match v {
        Err(err) => if io_err_code(err) == code { 1 } else { 0 },
        _ => 0,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let name_ok = ok_len(prompt("prompt> "), 5);
    let char_ok = ok_char(read_char(), "Q");
    let invalid_char = expect_err(read_char(), 2);
    let eof_line = expect_err(read_line(), 1);

    if name_ok + char_ok + invalid_char + eof_line == 4 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_input(src, "Alice\r\nQ\nab\r\n");
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "prompt> 42\n");
    assert_eq!(stderr, "");
}

#[test]
fn exec_io_read_int_reports_invalid_and_end_of_input() {
    let src = r#"
import std.io;

fn io_err_code(err: IoError) -> Int {
    match err {
        EndOfInput => 1,
        InvalidInput => 2,
        Io => 3,
    }
}

fn expect_ok(v: Result[Int, IoError], expected: Int) -> Int {
    match v {
        Ok(n) => if n == expected { 1 } else { 0 },
        Err(_) => 0,
    }
}

fn expect_err(v: Result[Int, IoError], code: Int) -> Int {
    match v {
        Err(err) => if io_err_code(err) == code { 1 } else { 0 },
        _ => 0,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let ok_value = expect_ok(read_int(), 99);
    let invalid = expect_err(read_int(), 2);
    let eof = expect_err(read_int(), 1);

    if ok_value + invalid + eof == 3 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_input(src, " 99 \nnope\n");
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
    assert_eq!(stderr, "");
}

#[test]
fn exec_io_stderr_stdout_separation_and_newline_semantics() {
    let src = r#"
import std.io;

fn main() -> Int effects { io } capabilities { io  } {
    eprint_str("err:");
    eprint_int(7);
    flush_stderr();

    println_str("alpha");
    println_int(12);
    print_bool(true);
    print_bool(false);
    println_bool(true);
    flush_stdout();
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "alpha\n12\ntruefalsetrue\n");
    assert_eq!(stderr, "err:7");
}

#[test]
fn exec_io_error_conversion_helpers_are_stable() {
    let src = r#"
import std.io;
import std.fs;
import std.net;
import std.proc;
import std.env;

fn io_code(err: IoError) -> Int {
    match err {
        EndOfInput => 1,
        InvalidInput => 2,
        Io => 3,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let fs_missing: FsError = NotFound();
    let fs_invalid: FsError = InvalidInput();
    let net_timeout: NetError = Timeout();
    let proc_invalid: ProcError = InvalidInput();
    let env_missing: EnvError = NotFound();

    let score =
        io_code(from_fs_error(fs_missing)) * 10000 +
        io_code(from_fs_error(fs_invalid)) * 1000 +
        io_code(from_net_error(net_timeout)) * 100 +
        io_code(from_proc_error(proc_invalid)) * 10 +
        io_code(from_env_error(env_missing));
    print_int(score);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "12121\n");
    assert_eq!(stderr, "");
}

#[test]
fn exec_io_stream_helpers_cover_stdin_stdout_and_stderr() {
    let src = r#"
import std.io;
import std.string;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn main() -> Int effects { io } capabilities { io  } {
    let reader = stdin_reader();
    let out = stdout_writer();
    let err = stderr_writer();

    let read_ok = match read_stream(reader) {
        Ok(text) => if len(text) == 5 && string.starts_with(text, "Alice") { 1 } else { 0 },
        Err(_) => 0,
    };
    let eof_ok = match read_stream_optional(reader) {
        Ok(value) => match value {
            None => 1,
            Some(_) => 0,
        },
        Err(_) => 0,
    };

    let out_ok = match write_stream(out, "hello-") {
        Ok(n) => if n == 6 { 1 } else { 0 },
        Err(_) => 0,
    };
    let err_ok = match write_stream(err, "warn") {
        Ok(n) => if n == 4 { 1 } else { 0 },
        Err(_) => 0,
    };
    let flush_ok =
        match flush_stream(out) {
            Ok(v) => bool_to_int(v),
            Err(_) => 0,
        } +
        match flush_stream(err) {
            Ok(v) => bool_to_int(v),
            Err(_) => 0,
        };

    if read_ok + eof_ok + out_ok + err_ok + flush_ok == 6 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_input(src, "Alice\n");
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "hello-42\n");
    assert_eq!(stderr, "warn");
}

#[test]
fn exec_io_stream_copy_supports_file_and_tcp_streams() {
    let src = r#"
import std.io;
import std.fs;
import std.net;
import std.string;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn close_reader_ok(reader: Reader) -> Int effects { io, fs, net } capabilities { io, fs, net  } {
    match close_reader(reader) {
        Ok(value) => bool_to_int(value),
        Err(_) => 0,
    }
}

fn close_writer_ok(writer: Writer) -> Int effects { io, fs, net } capabilities { io, fs, net  } {
    match close_writer(writer) {
        Ok(value) => bool_to_int(value),
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, fs, net } capabilities { io, fs, net  } {
    let file_reader_stream = match file_reader("stream_input.txt") {
        Ok(value) => value,
        Err(_) => stdin_reader(),
    };
    let file_writer_stream = match file_writer("stream_output.txt") {
        Ok(value) => value,
        Err(_) => stdout_writer(),
    };
    let copied_ok = match stream_copy(file_reader_stream, file_writer_stream) {
        Ok(written) => if written == 10 { 1 } else { 0 },
        Err(_) => 0,
    };
    let copied_text_ok = match fs.read_text("stream_output.txt") {
        Ok(text) => if len(text) == 10 && string.starts_with(text, "payload-42") { 1 } else { 0 },
        Err(_) => 0,
    };
    let file_close_ok = close_reader_ok(file_reader_stream) + close_writer_ok(file_writer_stream);

    let listener = match net.tcp_listen("127.0.0.1:0") {
        Ok(handle) => handle,
        Err(_) => return 1,
    };
    let local_addr = match net.tcp_local_addr(listener) {
        Ok(addr) => addr,
        Err(_) => "",
    };
    let client = match net.tcp_connect(local_addr, 1000) {
        Ok(handle) => handle,
        Err(_) => return 1,
    };
    let server = match net.tcp_accept(listener, 1000) {
        Ok(handle) => handle,
        Err(_) => return 1,
    };

    let writer_stream = tcp_writer(client);
    let reader_stream = tcp_reader(server, 64, 1000);
    let sent_ok = match write_stream(writer_stream, "echo") {
        Ok(written) => if written == 4 { 1 } else { 0 },
        Err(_) => 0,
    };
    let recv_ok = match read_stream(reader_stream) {
        Ok(text) => if len(text) == 4 && string.starts_with(text, "echo") { 1 } else { 0 },
        Err(_) => 0,
    };
    let tcp_close_ok =
        close_writer_ok(writer_stream) +
        close_reader_ok(reader_stream) +
        match net.tcp_close(listener) {
            Ok(value) => bool_to_int(value),
            Err(_) => 0,
        };

    if copied_ok + copied_text_ok + file_close_ok + sent_ok + recv_ok + tcp_close_ok == 9 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_setup(src, |root| {
        fs::write(root.join("stream_input.txt"), "payload-42").expect("write stream input");
    });
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
    assert_eq!(stderr, "");
}

#[test]
fn exec_debug_build_reports_panic_source_line() {
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("panic_line_map.aic");
    let source = r#"import std.io;

fn main() -> Int effects { panic } {
    panic("boom");
    0
}
"#;
    fs::write(&src, source).expect("write source");

    let front = run_frontend(&src).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics: {:#?}",
        front.diagnostics
    );

    let lowered = front.lowered();
    let llvm = emit_llvm_with_options(
        &lowered,
        &src.to_string_lossy(),
        CodegenOptions { debug_info: true },
    )
    .expect("emit llvm");

    let exe = dir.path().join("panic_line_map");
    compile_with_clang_artifact_with_options(
        &llvm.llvm_ir,
        &exe,
        dir.path(),
        ArtifactKind::Exe,
        CompileOptions {
            debug_info: true,
            ..CompileOptions::default()
        },
    )
    .expect("clang build");

    let output = Command::new(exe).output().expect("run exe");
    assert_ne!(output.status.code().unwrap_or(0), 0);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("AICore panic at panic_line_map.aic:4:"),
        "stderr did not contain mapped source line:\n{stderr}"
    );
}

#[test]
fn exec_o2_outperforms_o0_on_deterministic_workload() {
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("opt_bench.aic");
    let source = r#"import std.io;

fn mix(x: Int, y: Int) -> Int {
    let mixed = x.wrapping_mul(1103515245).wrapping_add(y.wrapping_mul(12345)) ^ (x >> 7);
    mixed.wrapping_add(17)
}

fn main() -> Int effects { io } capabilities { io  } {
    let mut i = 0;
    let mut acc = 1;
    while i < 12000000 {
        acc = mix(acc, i);
        i = i + 1;
    };
    print_int(acc);
    0
}
"#;
    fs::write(&src, source).expect("write source");

    let front = run_frontend(&src).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics: {:#?}",
        front.diagnostics
    );

    let lowered = front.lowered();
    let llvm = emit_llvm_with_resolution_and_options(
        &lowered,
        Some(&front.resolution),
        &src.to_string_lossy(),
        CodegenOptions::default(),
    )
    .expect("emit llvm");

    let exe_o0 = dir.path().join("bench_o0");
    let exe_o2 = dir.path().join("bench_o2");

    compile_with_clang_artifact_with_options(
        &llvm.llvm_ir,
        &exe_o0,
        dir.path(),
        ArtifactKind::Exe,
        CompileOptions {
            opt_level: OptimizationLevel::O0,
            ..CompileOptions::default()
        },
    )
    .expect("clang build o0");

    compile_with_clang_artifact_with_options(
        &llvm.llvm_ir,
        &exe_o2,
        dir.path(),
        ArtifactKind::Exe,
        CompileOptions {
            opt_level: OptimizationLevel::O2,
            ..CompileOptions::default()
        },
    )
    .expect("clang build o2");

    let _ = run_binary_best_of(&exe_o0, dir.path(), 1);
    let _ = run_binary_best_of(&exe_o2, dir.path(), 1);

    let (o0_best, o0_stdout, o0_stderr) = run_binary_best_of(&exe_o0, dir.path(), 4);
    let (o2_best, o2_stdout, o2_stderr) = run_binary_best_of(&exe_o2, dir.path(), 4);

    assert_eq!(o0_stdout, o2_stdout, "workload output mismatch");
    assert_eq!(o0_stderr, "", "o0 stderr={o0_stderr}");
    assert_eq!(o2_stderr, "", "o2 stderr={o2_stderr}");

    let speedup = o0_best.as_secs_f64() / o2_best.as_secs_f64();
    assert!(
        speedup > 1.05,
        "expected O2 speedup >5%; o0={o0_best:?} o2={o2_best:?} speedup={speedup:.3}"
    );
}

#[test]
fn exec_tail_call_fibonacci_handles_one_million_steps() {
    let src = r#"
import std.io;

fn fib_tail(n: Int, a: Int, b: Int) -> Int {
    if n == 0 {
        a
    } else {
        fib_tail(n - 1, b % 1000000007, (a + b) % 1000000007)
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let fib_mod = fib_tail(1000000, 0, 1);
    if fib_mod == 918091266 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_tail_call_mutual_recursion_handles_one_million_steps() {
    let src = r#"
import std.io;

fn is_even(n: Int) -> Bool {
    if n == 0 {
        true
    } else {
        is_odd(n - 1)
    }
}

fn is_odd(n: Int) -> Bool {
    if n == 0 {
        false
    } else {
        is_even(n - 1)
    }
}

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn main() -> Int effects { io } capabilities { io  } {
    let even_big = bool_to_int(is_even(1000000));
    let odd_big = bool_to_int(is_odd(999999));
    if even_big + odd_big == 2 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_tail_call_in_a_match_arm_handles_three_million_steps() {
    let src = r#"
import std.io;

fn count(n: Int, acc: Int) -> Int {
    match n {
        0 => acc,
        _ => count(n - 1, acc + 1),
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    print_int(count(3000000, 0));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "3000000\n");
}

#[test]
fn exec_calls_in_the_branches_of_an_operand_are_no_tail_calls() {
    let src = r#"
import std.io;

fn id(n: Int) -> Int { n }

fn in_match(n: Int, acc: Int) -> Int {
    1 + match n {
        0 => { acc },
        _ => { in_match(n - 1, acc) },
    }
}

fn in_argument(n: Int, acc: Int) -> Int {
    id(if n == 0 { acc } else { in_argument(n - 1, acc + 2) }) + 1
}

fn in_condition(n: Int, acc: Bool) -> Bool {
    if match n { 0 => { acc }, _ => { in_condition(n - 1, acc) }, } { false } else { true }
}

fn in_scrutinee(n: Int, acc: Int) -> Int {
    match if n == 0 { acc } else { in_scrutinee(n - 1, acc) } {
        5 => 6,
        _ => 5,
    }
}

fn in_left_side(n: Int, acc: Bool) -> Bool {
    (n == 0 && acc || n > 0 && in_left_side(n - 1, acc)) && n != 3
}

fn in_not(n: Int, acc: Bool) -> Bool {
    !(n == 0 && acc || n > 0 && in_not(n - 1, acc))
}

fn main() -> Int effects { io } capabilities { io  } {
    print_int(in_match(10, 0));
    print_int(in_argument(10, 0));
    print_int(if in_condition(2, true) { 1 } else { 0 });
    print_int(in_scrutinee(3, 0));
    println_bool(in_left_side(2, true));
    println_bool(in_left_side(5, true));
    println_bool(in_not(3, true));
    println_bool(in_not(4, true));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "11\n31\n0\n6\ntrue\nfalse\ntrue\nfalse\n");
}

#[test]
fn exec_tail_call_after_and_or_or_handles_one_million_steps() {
    let src = r#"
import std.io;
import std.vec;

fn all_below(list: Ref[Vec[Int]], at: Int, limit: Int) -> Bool {
    at >= (*list).len() || (*list)[at] < limit && all_below(list, at + 1, limit)
}

fn is_even(n: Int) -> Bool { n == 0 || is_odd(n - 1) }
fn is_odd(n: Int) -> Bool { n != 0 && is_even(n - 1) }

fn in_block(n: Int) -> Bool {
    n == 0 || { let half = n / 2; half >= 0 && if n % 2 == 0 { in_block(n - 1) } else { in_block(n - 1) } }
}

// All forms after `return` too.
fn returned(n: Int) -> Bool { return n == 0 || returned(n - 1); }
fn from_if(n: Int, sum: Int) -> Int {
    return if n == 0 { sum } else { from_if(n - 1, sum + 1) };
}
fn from_match(n: Int, sum: Int) -> Int {
    return match n { 0 => sum, _ => from_match(n - 1, sum + 2) };
}

fn main() -> Int effects { io } capabilities { io } {
    let count = 1000000;
    let mut list: Vec[Int] = [];
    for i in 0..count { list = vec.push(list, i); }
    println_bool(all_below(&list, 0, count));
    println_bool(all_below(&list, 0, count - 1));
    println_bool(is_even(count));
    println_bool(is_odd(count));
    println_bool(in_block(count));
    println_bool(returned(count));
    println_int(from_if(count, 0));
    println_int(from_match(count, 0));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "true\nfalse\ntrue\nfalse\ntrue\ntrue\n1000000\n2000000\n"
    );
}

#[test]
fn exec_tail_calls_with_large_results_run_in_constant_stack() {
    // LLVM has no `musttail` for a result that a function returns in memory.
    let src = r#"
import std.io;
import std.box;
import std.string;
enum List { Nil, Cons(Int, Box[List]), }
fn rev(l: List, acc: List) -> List { match l { Nil => acc, Cons(v, rest) => rev(*rest, Cons(v, box.new_box(acc))), } }
fn ping(l: List, acc: List) -> List { match l { Nil => acc, Cons(v, rest) => pong(*rest, Cons(v + 1, box.new_box(acc))), } }
fn pong(l: List, acc: List) -> List { match l { Nil => acc, Cons(v, rest) => ping(*rest, Cons(v - 1, box.new_box(acc))), } }
fn spin(n: Int, s: String, t: String, u: String) -> String { if n == 0 { u } else { spin(n - 1, t, u, s) } }
fn sum(l: List, acc: Int) -> Int { match l { Nil => acc, Cons(v, rest) => sum(*rest, acc + v), } }
fn head(l: List) -> Int { match l { Nil => 0, Cons(v, _) => v, } }
fn main() -> Int effects { io } capabilities { io } {
    let mut l = Nil(); let mut i = 0; while i < 1000000 { l = Cons(i, box.new_box(l)); i = i + 1; };
    let r = rev(l, Nil());
    io.println_int(head(r)); io.println_int(sum(r, 0)); io.println_int(sum(l, 0));
    let p = ping(r, Nil());
    io.println_int(head(p)); io.println_int(sum(p, 0));
    io.println_str(spin(1000001, f"a{1}", f"b{2}", f"c{3}"));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "0\n499999500000\n499999500000\n999998\n499999500000\nb2\n"
    );
}

#[test]
fn exec_non_tail_recursion_semantics_are_unchanged() {
    let src = r#"
import std.io;

fn countdown(n: Int) -> Int {
    if n == 0 {
        0
    } else {
        1 + countdown(n - 1)
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let value = countdown(1000);
    if value == 1000 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_optimization_levels_preserve_semantics_across_o0_to_o3() {
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("opt_semantics.aic");
    let source = r#"import std.io;

fn branchy(x: Int) -> Int {
    if x % 2 == 0 {
        (x * 3) - 7
    } else {
        (x * 5) + 11
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let mut i = 0;
    let mut acc = 0;
    while i < 10000 {
        acc = acc + branchy(i);
        i = i + 1;
    };
    print_int(acc);
    0
}
"#;
    fs::write(&src, source).expect("write source");

    let front = run_frontend(&src).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics: {:#?}",
        front.diagnostics
    );

    let lowered = front.lowered();
    let llvm = emit_llvm_with_resolution_and_options(
        &lowered,
        Some(&front.resolution),
        &src.to_string_lossy(),
        CodegenOptions::default(),
    )
    .expect("emit llvm");

    let levels = [
        OptimizationLevel::O0,
        OptimizationLevel::O1,
        OptimizationLevel::O2,
        OptimizationLevel::O3,
    ];
    let mut observed = Vec::new();
    for (idx, level) in levels.iter().enumerate() {
        let exe = dir.path().join(format!("opt_semantics_{idx}"));
        compile_with_clang_artifact_with_options(
            &llvm.llvm_ir,
            &exe,
            dir.path(),
            ArtifactKind::Exe,
            CompileOptions {
                opt_level: *level,
                ..CompileOptions::default()
            },
        )
        .expect("clang build");
        let output = Command::new(&exe).output().expect("run exe");
        assert_eq!(
            output.status.code(),
            Some(0),
            "opt level {level:?} failed: stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        observed.push(String::from_utf8_lossy(&output.stdout).to_string());
    }

    for window in observed.windows(2) {
        assert_eq!(window[0], window[1], "output mismatch across opt levels");
    }
}

// Signed types with their bit width; MIN is built as `1 << (bits - 1)`.
const DIVISION_SIGNED_TYPES: &[(&str, u32)] = &[
    ("Int", 64),
    ("Int8", 8),
    ("Int16", 16),
    ("Int32", 32),
    ("Int64", 64),
    ("Int128", 128),
    ("ISize", 64),
];

fn signed_min_setup(ty: &str, bits: u32, name: &str) -> String {
    format!(
        "let {name}_one: {ty} = 1;\n    let {name}_shift: {ty} = {};\n    let {name}: {ty} = {name}_one << {name}_shift;",
        bits - 1
    )
}
const DIVISION_UNSIGNED_TYPES: &[&str] =
    &["UInt8", "UInt16", "UInt32", "UInt64", "UInt128", "USize"];

fn division_panic_program(ty: &str, setup: &str, expr: &str) -> String {
    format!(
        r#"
import std.io;
fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    {setup}
    let r: {ty} = {expr};
    print_int(1);
    if r == r {{ 0 }} else {{ 1 }}
}}
"#
    )
}

#[test]
fn exec_integer_division_by_zero_panics_for_every_width() {
    let all_types = DIVISION_SIGNED_TYPES
        .iter()
        .map(|(ty, _)| *ty)
        .chain(DIVISION_UNSIGNED_TYPES.iter().copied());
    for ty in all_types {
        for (op, op_name, verb) in [("/", "div", "division"), ("%", "rem", "remainder")] {
            let src = division_panic_program(
                ty,
                &format!("let a: {ty} = 7;\n    let z: {ty} = 0;"),
                &format!("a {op} z"),
            );
            let (code, stdout, stderr) = compile_and_run(&src);
            assert_ne!(code, 0, "{ty} {op}: stdout={stdout} stderr={stderr}");
            assert!(stdout.is_empty(), "{ty} {op} kept running: stdout={stdout}");
            let expected =
                format!("division_by_zero{{op:{op_name},type:{ty}}}: integer {verb} by zero");
            assert!(stderr.contains(&expected), "{ty} {op}: stderr={stderr}");
        }
    }
}

#[test]
fn exec_signed_min_divided_by_minus_one_panics_for_every_width() {
    for (ty, bits) in DIVISION_SIGNED_TYPES {
        let src = division_panic_program(
            ty,
            &format!(
                "{}\n    let d: {ty} = -1;",
                signed_min_setup(ty, *bits, "m")
            ),
            "m / d",
        );
        let (code, stdout, stderr) = compile_and_run(&src);
        assert_ne!(code, 0, "{ty}: stdout={stdout} stderr={stderr}");
        assert!(stdout.is_empty(), "{ty} kept running: stdout={stdout}");
        let expected = format!("integer_overflow{{op:div,type:{ty}}}: {ty} division overflows (");
        assert!(stderr.contains(&expected), "{ty}: stderr={stderr}");
    }
}

/// `let min: T`, `let max: T` (and for signed types the bounds built with
/// shifts, so no literal is needed for 128-bit types).
fn int_bounds_setup(ty: &str, signed_bits: Option<u32>) -> String {
    match signed_bits {
        Some(bits) => format!(
            "{}\n    let max: {ty} = ~min;",
            signed_min_setup(ty, bits, "min")
        ),
        None => format!("let min: {ty} = 0;\n    let max: {ty} = ~min;"),
    }
}

/// Builds `source` once and runs it with `extra_args` extra arguments.
struct BuiltProgram {
    _dir: tempfile::TempDir,
    exe: std::path::PathBuf,
}

impl BuiltProgram {
    fn new(source: &str) -> Self {
        let dir = tempdir().expect("tempdir");
        let src = dir.path().join("main.aic");
        fs::write(&src, source).expect("write source");
        let front = run_frontend(&src).expect("frontend");
        assert!(
            !has_errors(&front.diagnostics),
            "diagnostics: {:#?}",
            front.diagnostics
        );
        let lowered = front.lowered();
        let llvm = emit_llvm_with_resolution_and_options(
            &lowered,
            Some(&front.resolution),
            &src.to_string_lossy(),
            CodegenOptions::default(),
        )
        .expect("emit llvm");
        let exe = dir.path().join("app");
        compile_with_clang(&llvm.llvm_ir, &exe, dir.path()).expect("clang build");
        BuiltProgram { _dir: dir, exe }
    }

    fn run(&self, extra_args: usize) -> (i32, String, String) {
        let output = Command::new(&self.exe)
            .args(std::iter::repeat_n("x", extra_args))
            .output()
            .expect("run exe");
        (
            output.status.code().unwrap_or(1),
            String::from_utf8_lossy(&output.stdout).to_string(),
            String::from_utf8_lossy(&output.stderr).to_string(),
        )
    }
}

#[test]
fn exec_integer_overflow_traps_for_every_width_and_operator() {
    let mut types: Vec<(&str, Option<u32>)> = DIVISION_SIGNED_TYPES
        .iter()
        .map(|(ty, bits)| (*ty, Some(*bits)))
        .collect();
    types.extend(DIVISION_UNSIGNED_TYPES.iter().map(|ty| (*ty, None)));
    // (type, statement that overflows, expected panic message)
    let mut cases = Vec::new();
    for (ty, signed_bits) in &types {
        let setup = int_bounds_setup(ty, *signed_bits);
        let mut push = |body: String, op: &str, noun: &str| {
            cases.push((
                *ty,
                format!("{setup}\n    let one: {ty} = 1;\n    let two: {ty} = 2;\n    {body}"),
                format!("integer_overflow{{op:{op},type:{ty}}}: {ty} {noun} overflows"),
            ));
        };
        push(
            format!("let r: {ty} = max + one; keep(r == r);"),
            "add",
            "addition",
        );
        push(
            format!("let r: {ty} = min - one; keep(r == r);"),
            "sub",
            "subtraction",
        );
        push(
            format!("let r: {ty} = max * two; keep(r == r);"),
            "mul",
            "multiplication",
        );
        push(
            format!("let mut r: {ty} = max; r += one; keep(r == r);"),
            "add",
            "addition",
        );
        push(
            format!("let mut r: {ty} = min; r -= one; keep(r == r);"),
            "sub",
            "subtraction",
        );
        push(
            format!("let mut r: {ty} = max; r *= two; keep(r == r);"),
            "mul",
            "multiplication",
        );
        if signed_bits.is_some() {
            push(
                format!("let r: {ty} = -min; keep(r == r);"),
                "neg",
                "negation",
            );
            push(
                format!("let r: {ty} = min * (-one); keep(r == r);"),
                "mul",
                "multiplication",
            );
        }
    }
    let functions = cases
        .iter()
        .enumerate()
        .map(|(idx, (_, body, _))| {
            format!(
                "fn case{idx}() -> () effects {{ io }} capabilities {{ io }} {{\n    {body}\n}}\n"
            )
        })
        .collect::<String>();
    let dispatch = (0..cases.len())
        .map(|idx| format!("    if selector == {idx} {{ case{idx}(); }};\n"))
        .collect::<String>();
    let src = format!(
        r#"
import std.io;
import std.env;

fn keep(ok: Bool) -> () effects {{ io }} capabilities {{ io }} {{
    if ok {{ print_int(1) }} else {{ print_int(0) }};
}}

{functions}
fn main() -> Int effects {{ io, env }} capabilities {{ io, env }} {{
    let selector = arg_count() - 1;
{dispatch}    print_int(-1);
    0
}}
"#
    );
    let program = BuiltProgram::new(&src);
    let (code, stdout, stderr) = program.run(cases.len());
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "-1\n", "no case runs past the selectors");
    for (idx, (ty, body, message)) in cases.iter().enumerate() {
        let (code, stdout, stderr) = program.run(idx);
        assert_ne!(code, 0, "{ty} `{body}` did not trap: stdout={stdout}");
        assert!(stdout.is_empty(), "{ty} `{body}` kept running: {stdout}");
        assert!(stderr.contains(message), "{ty} `{body}`: stderr={stderr}");
    }
}

#[test]
fn exec_integer_arithmetic_at_the_bounds_does_not_trap() {
    let mut checks = String::new();
    for (ty, bits) in DIVISION_SIGNED_TYPES {
        let setup = int_bounds_setup(ty, Some(*bits)).replace("min", &format!("min_{ty}"));
        let setup = setup.replace("max", &format!("max_{ty}"));
        checks.push_str(&format!(
            "    {setup}\n    let one_{ty}: {ty} = 1;\n    let zero_{ty}: {ty} = 0;\n    \
             ok = ok && max_{ty} - one_{ty} + one_{ty} == max_{ty};\n    \
             ok = ok && min_{ty} + one_{ty} - one_{ty} == min_{ty};\n    \
             ok = ok && -max_{ty} - one_{ty} == min_{ty};\n    \
             ok = ok && min_{ty} * one_{ty} == min_{ty} && max_{ty} * (-one_{ty}) == min_{ty} + one_{ty};\n    \
             ok = ok && zero_{ty} - max_{ty} == min_{ty} + one_{ty};\n    \
             let mut acc_{ty}: {ty} = min_{ty};\n    acc_{ty} += max_{ty};\n    acc_{ty} *= acc_{ty};\n    \
             ok = ok && acc_{ty} == one_{ty};\n"
        ));
    }
    for ty in DIVISION_UNSIGNED_TYPES {
        checks.push_str(&format!(
            "    let zero_{ty}: {ty} = 0;\n    let max_{ty}: {ty} = ~zero_{ty};\n    let one_{ty}: {ty} = 1;\n    \
             ok = ok && max_{ty} - one_{ty} + one_{ty} == max_{ty};\n    \
             ok = ok && max_{ty} - max_{ty} == zero_{ty} && max_{ty} * one_{ty} == max_{ty};\n    \
             let mut acc_{ty}: {ty} = max_{ty};\n    acc_{ty} -= max_{ty};\n    acc_{ty} += one_{ty};\n    \
             ok = ok && acc_{ty} == one_{ty};\n"
        ));
    }
    let src = format!(
        r#"
import std.io;
fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    let mut ok = true;
{checks}
    if ok {{ print_int(1) }} else {{ print_int(0) }};
    0
}}
"#
    );
    let (code, stdout, stderr) = compile_and_run(&src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "1\n", "stderr={stderr}");
}

#[test]
fn exec_wrapping_checked_and_saturating_methods_for_every_width() {
    let mut checks = String::new();
    for (ty, bits) in DIVISION_SIGNED_TYPES {
        let setup = int_bounds_setup(ty, Some(*bits))
            .replace("min", &format!("min_{ty}"))
            .replace("max", &format!("max_{ty}"));
        checks.push_str(&format!(
            "    {setup}\n    let one_{ty}: {ty} = 1;\n    let two_{ty}: {ty} = 2;\n    let zero_{ty}: {ty} = 0;\n    \
             ok = ok && max_{ty}.wrapping_add(one_{ty}) == min_{ty} && min_{ty}.wrapping_sub(one_{ty}) == max_{ty};\n    \
             ok = ok && max_{ty}.wrapping_mul(two_{ty}) == -two_{ty} && min_{ty}.wrapping_neg() == min_{ty};\n    \
             ok = ok && is_none_{ty}(max_{ty}.checked_add(one_{ty})) && is_none_{ty}(min_{ty}.checked_sub(one_{ty}));\n    \
             ok = ok && is_none_{ty}(max_{ty}.checked_mul(two_{ty})) && is_none_{ty}(min_{ty}.checked_neg());\n    \
             ok = ok && is_none_{ty}(min_{ty}.checked_div(-one_{ty})) && is_none_{ty}(one_{ty}.checked_div(zero_{ty}));\n    \
             ok = ok && is_none_{ty}(min_{ty}.checked_rem(-one_{ty})) && is_none_{ty}(one_{ty}.checked_rem(zero_{ty}));\n    \
             ok = ok && value_{ty}(max_{ty}.checked_sub(one_{ty})) == max_{ty} - one_{ty};\n    \
             ok = ok && value_{ty}(min_{ty}.checked_div(two_{ty})) == min_{ty} / two_{ty};\n    \
             ok = ok && value_{ty}((-two_{ty} - one_{ty}).checked_rem(two_{ty})) == -one_{ty};\n    \
             ok = ok && value_{ty}(max_{ty}.checked_neg()) == min_{ty} + one_{ty};\n    \
             ok = ok && max_{ty}.saturating_add(one_{ty}) == max_{ty} && min_{ty}.saturating_sub(one_{ty}) == min_{ty};\n    \
             ok = ok && max_{ty}.saturating_mul(two_{ty}) == max_{ty} && max_{ty}.saturating_mul(-two_{ty}) == min_{ty};\n    \
             ok = ok && min_{ty}.saturating_mul(-two_{ty}) == max_{ty} && min_{ty}.saturating_neg() == max_{ty};\n    \
             ok = ok && two_{ty}.saturating_mul(-two_{ty}) == -two_{ty} - two_{ty};\n"
        ));
    }
    for ty in DIVISION_UNSIGNED_TYPES {
        checks.push_str(&format!(
            "    let zero_{ty}: {ty} = 0;\n    let max_{ty}: {ty} = ~zero_{ty};\n    let one_{ty}: {ty} = 1;\n    let two_{ty}: {ty} = 2;\n    \
             ok = ok && max_{ty}.wrapping_add(one_{ty}) == zero_{ty} && zero_{ty}.wrapping_sub(one_{ty}) == max_{ty};\n    \
             ok = ok && max_{ty}.wrapping_mul(two_{ty}) == max_{ty} - one_{ty} && one_{ty}.wrapping_neg() == max_{ty};\n    \
             ok = ok && is_none_{ty}(max_{ty}.checked_add(one_{ty})) && is_none_{ty}(zero_{ty}.checked_sub(one_{ty}));\n    \
             ok = ok && is_none_{ty}(max_{ty}.checked_mul(two_{ty})) && is_none_{ty}(one_{ty}.checked_neg());\n    \
             ok = ok && is_none_{ty}(one_{ty}.checked_div(zero_{ty})) && is_none_{ty}(one_{ty}.checked_rem(zero_{ty}));\n    \
             ok = ok && value_{ty}(zero_{ty}.checked_neg()) == zero_{ty} && value_{ty}(max_{ty}.checked_div(max_{ty})) == one_{ty};\n    \
             ok = ok && max_{ty}.saturating_add(one_{ty}) == max_{ty} && zero_{ty}.saturating_sub(one_{ty}) == zero_{ty};\n    \
             ok = ok && max_{ty}.saturating_mul(two_{ty}) == max_{ty} && two_{ty}.saturating_mul(two_{ty}) == two_{ty} + two_{ty};\n"
        ));
    }
    let helpers = DIVISION_SIGNED_TYPES
        .iter()
        .map(|(ty, _)| *ty)
        .chain(DIVISION_UNSIGNED_TYPES.iter().copied())
        .map(|ty| {
            format!(
                "fn is_none_{ty}(o: Option[{ty}]) -> Bool {{ match o {{ Some(_) => false, None => true }} }}\n\
                 fn value_{ty}(o: Option[{ty}]) -> {ty} {{ match o {{ Some(v) => v, None => ~o_zero_{ty}() }} }}\n\
                 fn o_zero_{ty}() -> {ty} {{ 0 }}\n"
            )
        })
        .collect::<String>();
    let src = format!(
        r#"
import std.io;
{helpers}
fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    let mut ok = true;
{checks}
    if ok {{ print_int(1) }} else {{ print_int(0) }};
    0
}}
"#
    );
    let (code, stdout, stderr) = compile_and_run(&src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "1\n", "stderr={stderr}");
}

#[test]
fn exec_integer_division_results_are_defined_for_every_width() {
    let mut checks = Vec::new();
    for (ty, bits) in DIVISION_SIGNED_TYPES {
        let min_setup = signed_min_setup(ty, *bits, &format!("m_{ty}"));
        checks.push(format!(
            "    let a_{ty}: {ty} = 7;\n    let b_{ty}: {ty} = 2;\n    let n_{ty}: {ty} = -7;\n    {min_setup}\n    let d_{ty}: {ty} = -1;\n    let one_{ty}: {ty} = 1;\n    let zero_{ty}: {ty} = 0;\n    ok = ok && a_{ty} / b_{ty} == 3 && a_{ty} % b_{ty} == one_{ty};\n    ok = ok && n_{ty} / b_{ty} == -3 && n_{ty} % b_{ty} == -1;\n    ok = ok && m_{ty} % d_{ty} == zero_{ty} && m_{ty} / one_{ty} == m_{ty};\n    ok = ok && a_{ty} / d_{ty} == -7;\n"
        ));
    }
    for ty in DIVISION_UNSIGNED_TYPES {
        checks.push(format!(
            "    let a_{ty}: {ty} = 7;\n    let b_{ty}: {ty} = 2;\n    let one_{ty}: {ty} = 1;\n    ok = ok && a_{ty} / b_{ty} == 3 && a_{ty} % b_{ty} == one_{ty};\n"
        ));
    }
    let src = format!(
        r#"
import std.io;
fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    let mut ok = true;
{}
    if ok {{ print_int(1) }} else {{ print_int(0) }};
    0
}}
"#,
        checks.join("")
    );
    let (code, stdout, stderr) = compile_and_run(&src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "1\n", "stderr={stderr}");
}

#[test]
fn exec_division_guards_are_elided_only_when_requires_proves_divisor() {
    let src = r#"
import std.io;
fn ratio(a: Int, b: Int) -> Int requires b > 0 { a / b }
fn guarded(a: Int, b: Int) -> Int requires b != 0 { a / b }
fn main() -> Int effects { io } capabilities { io } {
    print_int(ratio(9, 3));
    print_int(guarded(9, -3));
    print_int(whole(0));
    0
}
// The compiler refuses `ratio(1, 0)` itself (`E4006`).
fn whole(b: Int) -> Int { ratio(1, b) }
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0);
    assert_eq!(stdout, "3\n-3\n", "stderr={stderr}");
    assert!(
        stderr.contains("contract_violation{kind:requires,owner:ratio}"),
        "the requires check must fire before the unguarded division: {stderr}"
    );
}

#[test]
fn exec_early_return_from_nested_blocks_and_diverging_branches() {
    let src = r#"import std.io;
import std.option;
import std.vec;

fn first_negative(xs: Vec[Int]) -> Int {
    for x in xs {
        if x < 0 {
            return x;
        } else {
            ()
        };
    };
    0
}

fn while_find(limit: Int) -> Int {
    let mut i = 0;
    while i < limit {
        if i * i > 50 {
            return i;
        } else {
            ()
        };
        i = i + 1;
    };
    -1
}

fn loop_find() -> Int {
    let mut i = 0;
    loop {
        i = i + 1;
        if i == 7 {
            return i * 10;
        } else {
            ()
        };
    }
}

fn unwrap_or_zero(v: Option[Int]) -> Int {
    let x = match v {
        Some(n) => n,
        None => return 0,
    };
    x + 100
}

fn nested(a: Int, b: Int) -> Int {
    if a > 0 {
        if b > 0 {
            return 1;
        } else {
            ()
        };
        2
    } else {
        3
    }
}

fn branch_value(x: Int) -> Int {
    if x > 0 { x } else { return -1 }
}

fn loop_break_or_continue() -> Int {
    let mut i = 0;
    let found = loop {
        i = i + 1;
        if i > 4 { break i * 2 } else { continue }
    };
    found
}

fn checked(x: Int) -> Int effects { panic } {
    if x >= 0 { x } else { panic("negative input") }
}

fn closure_return(x: Int) -> Int {
    let f = |v: Int| -> Int {
        if v > 10 {
            return 10;
        } else {
            ()
        };
        v
    };
    f(x) + 1
}

fn unit_early(x: Int) -> () effects { io } capabilities { io } {
    if x == 0 {
        return;
    } else {
        ()
    };
    print_int(x);
}

fn main() -> Int effects { io, panic } capabilities { io } {
    let mut xs: Vec[Int] = new_vec();
    xs = push(xs, 3);
    xs = push(xs, -4);
    xs = push(xs, -9);
    print_int(first_negative(xs));
    print_int(while_find(100));
    print_int(loop_find());
    print_int(unwrap_or_zero(Some(5)));
    print_int(unwrap_or_zero(None()));
    print_int(nested(1, 1));
    print_int(nested(1, 0));
    print_int(nested(0, 1));
    print_int(branch_value(4));
    print_int(branch_value(-4));
    print_int(loop_break_or_continue());
    print_int(checked(8));
    print_int(closure_return(50));
    print_int(closure_return(3));
    unit_early(0);
    unit_early(9);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout, "-4\n8\n70\n105\n0\n1\n2\n3\n4\n-1\n10\n8\n11\n4\n9\n",
        "stderr={stderr}"
    );
}

#[test]
fn exec_issue_repro_early_return_in_if_returns_six() {
    let src = r#"
fn f(x: Int) -> Int {
    if x < 0 {
        return 0;
    } else {
        ()
    };
    x + 1
}
fn main() -> Int { f(5) }
"#;
    let (code, _stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 6, "stderr={stderr}");
}

#[test]
fn exec_total_functions_and_control_effects_run() {
    // VERIFY-T2 (#487): total functions build and run like other functions,
    // `panic` needs no capability, and a declared `diverge` function builds.
    let src = r#"
import std.io;
import std.option;

total fn clamp(x: Int, lo: Int, hi: Int) -> Int {
    if x < lo { lo } else if x > hi { hi } else { x }
}

total fn sum_to(n: Int) -> Int requires n >= 0 && n <= 1000 {
    let mut total = 0;
    for i in 0..=n {
        total = total.saturating_add(i);
    };
    total.saturating_add(n * 2)
}

total fn halves(a: Int, b: Int) -> Int {
    a / 2 + b / 2
}

total fn pick(v: Option[Int]) -> Int {
    clamp(v.unwrap_or(0), 0, 9)
}

fn checked(x: Int) -> Int effects { panic } {
    if x < 0 { panic("negative input") } else { x }
}

fn spin() -> Int effects { diverge } {
    loop { () }
}

fn main() -> Int effects { io, panic, diverge } capabilities { io } {
    print_int(sum_to(4));
    print_int(pick(Some(15)));
    print_int(halves(9, 7));
    print_int(checked(5));
    if checked(1) > 5 { spin() } else { 0 };
    print_int(checked(-1));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0, "the final checked(-1) panics");
    assert_eq!(stdout, "18\n9\n7\n5\n");
    assert!(stderr.contains("negative input"), "stderr={stderr}");
}

#[test]
fn exec_panic_in_one_branch_diverges() {
    let src = r#"
import std.io;
fn checked(x: Int) -> Int effects { panic } {
    if x >= 0 { x } else { panic("negative input") }
}
fn main() -> Int effects { io, panic } capabilities { io } {
    print_int(checked(3));
    print_int(checked(-1));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0);
    assert_eq!(stdout, "3\n");
    assert!(stderr.contains("negative input"), "stderr={stderr}");
}

#[test]
fn exec_ensures_checks_return_expressions_in_match_arms() {
    let src = r#"
import std.option;
fn pick(v: Option[Int]) -> Int ensures result >= 0 {
    match v {
        Some(n) => n,
        None => return -1,
    }
}
fn main() -> Int {
    pick(None())
}
"#;
    let (code, _stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0);
    assert!(
        stderr.contains("contract_violation{kind:ensures,owner:pick}"),
        "stderr={stderr}"
    );
}

#[test]
fn exec_closure_return_does_not_trigger_outer_ensures() {
    let src = r#"
fn outer(x: Int) -> Int ensures result >= 100 {
    let clamp = |v: Int| -> Int {
        if v < 0 {
            return 0;
        } else {
            ()
        };
        v
    };
    clamp(x) + 100
}
fn main() -> Int {
    outer(-5) - 100
}
"#;
    let (code, _stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
}

#[test]
fn exec_closures_capture_by_value_at_creation() {
    let src = r#"
import std.io;
fn main() -> Int effects { io } capabilities { io } {
    let mut n = 1;
    let read = |d: Int| -> Int { n + d };
    n = 5;
    print_int(read(0));
    let next = |v: Int| -> Int { v + 1 };
    n = next(n);
    print_int(n);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "1\n6\n");
}

// A closure did not capture a local with the name of a function, so a call
// of a captured closure called the function: every value below was one that
// `total` (100 more) returned.
#[test]
fn exec_closures_call_captured_locals_named_like_functions() {
    let src = r#"
import std.concurrent;
import std.io;
import std.vec;

fn total(n: Int) -> Int { n + 100 }
fn apply(f: Fn(Int) -> Int, n: Int) -> Int { f(n) }
fn of_param(total: Fn(Int) -> Int) -> Int {
    let f = |n: Int| -> Int { total(n) };
    f(2)
}
fn made(total: Fn(Int) -> Int) -> Fn(Int) -> Int {
    |n: Int| -> Int { total(n) }
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let before = |n: Int| -> Int { total(n) };
    let triple = |n: Int| -> Int { n * 3 };
    let total = triple;

    let called = |n: Int| -> Int { total(n) };
    println_int(called(1));
    let passed = |n: Int| -> Int { apply(total, n) };
    println_int(passed(2));
    let nested = |n: Int| -> Int { let g = |m: Int| -> Int { total(m) }; g(n) };
    println_int(nested(3));
    let of_binding = match Some(triple) {
        Some(total) => { let g = |n: Int| -> Int { total(n) }; g(4) },
        None => 0,
    };
    println_int(of_binding);
    for total in [triple] {
        let g = |n: Int| -> Int { total(n) };
        println_int(g(5));
    };
    println_int(of_param(triple));
    println_int(made(triple)(7));
    let spawned = match try_spawn(|| -> Int { total(8) }) {
        Ok(task) => match join_value(task) { Ok(v) => v, Err(_) => 0 },
        Err(_) => 0,
    };
    println_int(spawned);
    // No local hides the function here.
    println_int(before(1));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "3\n6\n9\n12\n15\n6\n21\n24\n101\n");
}

// #506: names bound by a pattern inside a closure are locals of the
// closure, not captures (codegen used to report E5031 for them).
#[test]
fn exec_closure_match_and_if_let_bindings_build_and_run() {
    let src = r#"
import std.io;

fn main() -> Int effects { io } capabilities { io } {
    let o: Option[Int] = Some(1);
    let f = || -> Int { match o { Some(g) => g, None => 0 } };
    let h = || -> Int { if let Some(g) = o { g } else { 0 } };
    let none: Option[Int] = None;
    let k = || -> Int { if let Some(g) = none { g } else { 5 } };
    print_int(f() - 1);
    print_int(h());
    print_int(k());
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "0\n1\n5\n");
}

#[test]
fn exec_closure_nested_patterns_and_guards_bind_closure_locals() {
    let src = r#"
import std.io;

struct Point {
    x: Int,
    y: Int,
}

enum Shape {
    Dot(Point),
    Line(Point, Point),
    Empty,
}

enum Side {
    Left(Int),
    Right(Int),
    Mid,
}

fn apply(f: Fn(Int) -> Int, v: Int) -> Int {
    f(v)
}

fn main() -> Int effects { io } capabilities { io } {
    let limit = 10;
    let nested: Option[Option[Int]] = Some(Some(7));
    let pair: Result[(Int, Int), String] = Ok((3, 4));
    let shape = Line(Point { x: 1, y: 2 }, Point { x: 5, y: 9 });
    let side = Right(5);

    let f1 = || -> Int { match nested { Some(Some(inner)) => inner, Some(None) => -1, None => -2 } };
    let f2 = || -> Int { match pair { Ok((a, b)) => a * b, Err(_) => 0 } };
    let f3 = |bump: Int| -> Int {
        match shape {
            Line(Point { x: x1, y: y1 }, Point { x, y }) if x + y > limit => x1 + y1 + x + y + bump,
            Line(_, _) => -1,
            Dot(Point { x, .. }) => x,
            Empty => 0,
        }
    };
    let f4 = |n: Int| -> Int {
        match n {
            small @ 0..=9 => small,
            big @ _ => big * 2,
        }
    };
    let f5 = |k: Int| -> Int {
        match side {
            Left(v) | Right(v) if v > k => v * 10,
            Left(v) | Right(v) => v,
            Mid => 0,
        }
    };
    let f6 = |start: Int| -> Int {
        let Ok((a, _)) = pair else { return -1; };
        let mut cur: Option[Int] = Some(start);
        let mut total = 0;
        while let Some(k) = cur {
            total = total + k;
            cur = if k > 1 { Some(k - 1) } else { None };
        };
        total + a
    };
    // A closure nested in an arm captures the arm's binding.
    let f7 = || -> Int {
        match nested {
            Some(Some(v)) => apply(|w: Int| -> Int { w + v }, 35),
            _ => 0,
        }
    };
    // An arm binding of type `Fn` is called like any local.
    let maybe_fn: Option[Fn(Int) -> Int] = Some(|q: Int| -> Int { q * 3 });
    let f8 = || -> Int { match maybe_fn { Some(h) => h(5), None => 0 } };

    print_int(f1());
    print_int(f2());
    print_int(f3(100));
    print_int(f4(4) + f4(20));
    print_int(f5(1) + f5(9));
    print_int(f6(4));
    print_int(f7());
    print_int(f8());
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "7\n12\n117\n44\n55\n13\n42\n15\n");
}

#[test]
fn exec_closure_pattern_binding_shadows_outer_local() {
    // The arm binding `g: Int` shadows the outer `g: String` inside the
    // closure; the outer local is neither captured nor changed.
    let src = r#"
import std.io;
import std.string;

fn main() -> Int effects { io } capabilities { io } {
    let g = "outer";
    let o: Option[Int] = Some(41);
    let f = |d: Int| -> Int { match o { Some(g) if g > d => g + 1, Some(g) => g, None => 0 } };
    let h = || -> Int { if let Some(g) = o { g * 2 } else { 0 } };
    print_int(f(0));
    print_int(f(50));
    print_int(h());
    println_str(g);
    print_int(string.len(g));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n41\n82\nouter\n5\n");
}

#[test]
fn exec_closure_spawn_named_inline_match_and_lock() {
    // REL-T2's case: a `spawn_named` task closure that matches and locks
    // inline, and calls module-qualified functions.
    let src = r#"
import std.io;
import std.concurrent;
import std.map;

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let shared: Arc[Mutex[Int]] = arc_new(new_mutex(20));
    let first_shared = arc_clone(shared);
    let first = spawn_named("first", || -> Int {
        let deltas = map.insert(map.new_map(), "delta", 15);
        let delta = match map.get(deltas, "delta") { Some(d) => d, None => 0 };
        match arc_get(first_shared) {
            Ok(mutex) => match lock(mutex) {
                Ok(g) => {
                    let next = g.value + delta;
                    unlock_guard(guard_set(g, next));
                    1
                },
                Err(_) => 0,
            },
            Err(_) => 0,
        }
    });
    let first_ok = match join_value(first) { Ok(v) => v, Err(_) => -1 };
    let second_shared = arc_clone(shared);
    let second = spawn_named("second", || -> Int {
        if let Ok(mutex) = arc_get(second_shared) {
            if let Ok(g) = lock(mutex) {
                let next = g.value + 7;
                unlock_guard(guard_set(g, next));
                next
            } else {
                -2
            }
        } else {
            -3
        }
    });
    let second_value = match join_value(second) { Ok(v) => v, Err(_) => -1 };
    print_int(first_ok);
    print_int(second_value);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "1\n42\n");
}

/// Reference model for `std.vec` value semantics used by the property test.
fn vec_model_digest(values: &[i64]) -> i64 {
    let mut h = 0i64;
    for value in values {
        h = (h * 31 + value) % 1_000_003;
    }
    h * 1000 + values.len() as i64
}

struct VecPropertyRng(u64);

impl VecPropertyRng {
    fn next(&mut self, bound: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % bound
    }
}

/// Builds a random program over Vec values derived from shared bases and the
/// digests the reference model expects for every value at the end.
fn vec_property_program(seed: u64, ops: usize) -> (String, Vec<i64>) {
    let mut rng = VecPropertyRng(seed);
    let mut model: Vec<Vec<i64>> = vec![Vec::new()];
    let mut body = String::from("    let v0: Vec[Int] = vec.new_vec_with_capacity(4);\n");
    for _ in 0..ops {
        let src = rng.next(model.len() as u64) as usize;
        let cur = model[src].clone();
        let len = cur.len() as i64;
        let value = rng.next(1000) as i64;
        let index = rng.next((len + 2) as u64) as i64 - 1;
        let (expr, next): (String, Vec<i64>) = match rng.next(12) {
            0..=3 => {
                let mut next = cur.clone();
                next.push(value);
                (format!("vec.push(v{src}, {value})"), next)
            }
            4 => {
                let mut next = cur.clone();
                next.pop();
                (format!("vec.pop(v{src})"), next)
            }
            5 => {
                let mut next = cur.clone();
                if index >= 0 && index < len {
                    next[index as usize] = value;
                }
                (format!("vec.set(v{src}, {index}, {value})"), next)
            }
            6 => {
                let mut next = cur.clone();
                if index >= 0 && index <= len {
                    next.insert(index as usize, value);
                }
                (format!("vec.insert(v{src}, {index}, {value})"), next)
            }
            7 => {
                let mut next = cur.clone();
                if index >= 0 && index < len {
                    next.remove(index as usize);
                }
                (format!("vec.remove_at(v{src}, {index})"), next)
            }
            8 => {
                let mut next = cur.clone();
                next.reverse();
                (format!("vec.reverse(v{src})"), next)
            }
            9 => {
                let other = rng.next(model.len() as u64) as usize;
                let mut next = cur.clone();
                next.extend(model[other].iter().copied());
                (format!("vec.append(v{src}, v{other})"), next)
            }
            10 => {
                let start = rng.next((len + 1) as u64) as i64;
                let end = start + rng.next((len - start + 1) as u64) as i64;
                (
                    format!("vec.slice(v{src}, {start}, {end})"),
                    cur[start as usize..end as usize].to_vec(),
                )
            }
            _ => match rng.next(3) {
                0 => (format!("vec.clear(v{src})"), Vec::new()),
                1 => (format!("vec.reserve(v{src}, {})", rng.next(8)), cur.clone()),
                _ => (format!("vec.shrink_to_fit(v{src})"), cur.clone()),
            },
        };
        let id = model.len();
        body.push_str(&format!("    let v{id}: Vec[Int] = {expr};\n"));
        model.push(next);
    }
    for id in 0..model.len() {
        body.push_str(&format!("    print_int(digest(v{id}));\n"));
    }
    let program = format!(
        r#"
import std.io;
import std.option;
import std.vec;

fn digest(v: Vec[Int]) -> Int {{
    let mut i = 0;
    let mut h = 0;
    while i < vec.vec_len(v) {{
        let x = match vec.get(v, i) {{
            Some(n) => n,
            None => 0,
        }};
        h = (h * 31 + x) % 1000003;
        i = i + 1;
    }};
    h * 1000 + vec.vec_len(v)
}}

fn main() -> Int effects {{ io }} capabilities {{ io }} {{
{body}    0
}}
"#
    );
    let digests = model
        .iter()
        .map(|values| vec_model_digest(values))
        .collect();
    (program, digests)
}

#[test]
fn exec_vec_operations_never_change_other_values_property() {
    for seed in [1u64, 7, 42, 1234, 99_991, 0xC0FFEE] {
        let (program, expected) = vec_property_program(seed, 70);
        let (code, stdout, stderr) = compile_and_run(&program);
        assert_eq!(code, 0, "seed {seed}: stderr={stderr}\n{program}");
        let actual: Vec<i64> = stdout
            .lines()
            .map(|line| line.trim().parse().expect("digest"))
            .collect();
        assert_eq!(actual, expected, "seed {seed}: program:\n{program}");
    }
}

#[test]
fn exec_issue_repro_vec_push_from_shared_base_prints_100() {
    let src = r#"
import std.io;
import std.vec;
import std.option;
fn main() -> Int effects { io } capabilities { io } {
    let mut base: Vec[Int] = vec.new_vec_with_capacity(8);
    base = vec.push(base, 1);
    let a = vec.push(base, 100);
    let b = vec.push(base, 200);
    print_int(match vec.get(a, 1) { Some(x) => x, None => -1 });
    print_int(match vec.get(b, 1) { Some(x) => x, None => -1 });
    print_int(vec.vec_len(base));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "100\n200\n1\n");
}

#[test]
fn exec_vec_sort_returns_sorted_copy_and_keeps_input() {
    let src = r#"
import std.io;
import std.vec;
import std.option;
fn main() -> Int effects { io } capabilities { io } {
    let mut v: Vec[Int] = vec.new_vec();
    let mut i = 0;
    while i < 1500 {
        v = vec.push(v, (i * 7919) % 1000);
        i = i + 1;
    };
    let sorted = vec.sort(v, |a: Int, b: Int| -> Bool { a < b });
    let mut ok = true;
    let mut k = 1;
    while k < vec.vec_len(sorted) {
        let a = match vec.get(sorted, k - 1) { Some(x) => x, None => -1 };
        let b = match vec.get(sorted, k) { Some(x) => x, None => -1 };
        if a > b { ok = false; } else { () };
        k = k + 1;
    };
    print_int(if ok { 1 } else { 0 });
    print_int(vec.vec_len(sorted));
    print_int(match vec.get(v, 1) { Some(x) => x, None => -1 });
    let mut total = 0;
    for x in v {
        total = total + x;
    };
    print_int(total);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "1\n1500\n919\n749750\n");
}

#[test]
fn exec_user_functions_named_like_std_symbols_resolve_to_user_definitions() {
    let src = r#"import std.io;
import std.vec;
import std.map;
import std.string;
import std.env;
fn count(x: Int) -> Int { x + 1 }
fn size(x: Int) -> Int { x + 2 }
fn len(x: Int) -> Int { x + 3 }
fn get(x: Int) -> Int { x + 4 }
fn main() -> Int effects { io } capabilities { io } {
    print_int(count(1) + size(1) + len(1) + get(1));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "14\n");
}

#[test]
fn exec_user_methods_named_like_std_symbols_resolve_to_methods() {
    let src = r#"import std.io;
import std.env;
import std.vec;
struct Bag { n: Int }
impl Bag {
    fn get(self: Bag) -> Int { self.n }
    fn count(self: Bag) -> Int { self.n * 2 }
    fn len(self: Bag) -> Int { self.n * 3 }
    fn size(self: Bag) -> Int { self.n * 4 }
}
fn main() -> Int effects { io } capabilities { io } {
    let b = Bag { n: 5 };
    print_int(b.get() + b.count() + b.len() + b.size());
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "50\n");
}

#[test]
fn exec_user_function_values_shadow_std_names() {
    let src = r#"import std.io;
import std.vec;
fn count(x: Int) -> Int { x * 10 }
fn apply(f: Fn(Int) -> Int, v: Int) -> Int { f(v) }
fn main() -> Int effects { io } capabilities { io } {
    let f = count;
    print_int(apply(f, 2));
    print_int(apply(count, 3));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "20\n30\n");
}

#[test]
fn exec_user_functions_shadow_generic_std_functions_in_codegen() {
    // std.vec declares generic `first`, `last`, `get` and `contains`, and
    // std.string declares `len`. A call the checker resolved to the user
    // function must lower with the user's own signature, not the std one.
    let body = r#"import std.io;
import std.vec;
import std.string;

fn first(v: Vec[Int]) -> Int { 10 }
fn last(v: Vec[Int]) -> Int { 20 }
fn len(v: Vec[Int]) -> Int { 30 }
fn get(v: Vec[Int], index: Int) -> Int { 40 + index }
fn contains(a: Int, b: Int) -> Bool { a == b }

fn main() -> Int effects { io } capabilities { io } {
    let v: Vec[Int] = vec.push(vec.new_vec(), 7);
    print_int(first(v));
    print_int(last(v));
    print_int(len(v));
    print_int(get(v, 2));
    if contains(3, 3) { print_int(1); } else { print_int(0); };
    let f = first;
    print_int(f(v));
    match vec.first(v) { Some(x) => print_int(x), None => print_int(-1) };
    match vec.last(v) { Some(x) => print_int(x), None => print_int(-1) };
    match vec.get(v, 0) { Some(x) => print_int(x), None => print_int(-1) };
    print_int(string.len("abc"));
    0
}
"#;
    let expected = "10\n20\n30\n42\n1\n10\n7\n7\n7\n3\n";
    for src in [body.to_string(), format!("module app.main;\n{body}")] {
        let (code, stdout, stderr) = compile_and_run(&src);
        assert_eq!(code, 0, "stderr={stderr}\nsrc={src}");
        assert_eq!(stdout, expected, "src={src}");
    }
}

#[test]
fn exec_user_generic_functions_shadow_same_named_std_generics() {
    // Both `first[T]` functions are instantiated at `Int`; each call must
    // reach its own instance.
    let src = r#"import std.io;
import std.vec;

fn first[T](v: Vec[T], fallback: T) -> T {
    match vec.first(v) {
        Some(x) => x,
        None => fallback,
    }
}

fn last[T](v: Vec[T]) -> Int { 5 }

fn main() -> Int effects { io } capabilities { io } {
    let empty: Vec[Int] = vec.new_vec();
    let v: Vec[Int] = vec.push(empty, 4);
    match vec.last(v) { Some(x) => print_int(x), None => print_int(-1) };
    print_int(last(v));
    print_int(first(v, 99));
    print_int(first(empty, 99));
    match vec.first(v) { Some(x) => print_int(x), None => print_int(-1) };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "4\n5\n4\n99\n4\n");
}

const SAME_NAMED_METER_ALPHA: &str = r#"module app.alpha;

pub struct Meter { n: Int }

impl Meter {
    pub fn read(self) -> Int { self.n + 1 }
    pub fn bump(&mut self, by: Int) -> () { self.n = self.n + by; }
    pub fn pick[T](self, a: T, b: T) -> T { a }
}

pub fn total() -> Int {
    let mut m = Meter { n: 3 };
    m.bump(1);
    Meter::bump(m, 10);
    m.read() * 100 + Meter::read(m) + m.pick(1000000, 2000000)
}
"#;

const SAME_NAMED_METER_BETA: &str = r#"module app.beta;

pub struct Meter { n: Int }

impl Meter {
    pub fn read(self) -> Int { self.n * 2 }
    pub fn bump(&mut self, by: Int) -> () { self.n = self.n + by * 3; }
    pub fn pick[T](self, a: T, b: T) -> T { b }
}

pub fn total() -> Int {
    let mut m = Meter { n: 3 };
    m.bump(1);
    Meter::bump(m, 10);
    m.read() * 100 + Meter::read(m) + m.pick(1000000, 2000000)
}
"#;

#[test]
fn exec_same_named_methods_of_same_named_types_in_two_modules_reach_their_own_module() {
    // Both modules declare `Meter` with `Meter::read`, `Meter::bump`
    // (`&mut self`) and generic `Meter::pick`. Method syntax and
    // `Type::method` calls must reach the module's own method, not the
    // last one collected under the shared name.
    let src = r#"module app.main;
import std.io;
import app.alpha;
import app.beta;

fn main() -> Int effects { io } capabilities { io } {
    print_int(alpha.total());
    print_int(beta.total());
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_modules(
        src,
        &[
            ("app/alpha.aic", SAME_NAMED_METER_ALPHA),
            ("app/beta.aic", SAME_NAMED_METER_BETA),
        ],
    );
    assert_eq!(code, 0, "stderr={stderr}");
    // alpha: n = 3 + 1 + 10 = 14, read = 15, pick = a.
    // beta: n = 3 + 3 + 30 = 36, read = 72, pick = b.
    assert_eq!(stdout, "1001515\n2007272\n");
}

#[test]
fn exec_bare_variants_build_the_enum_that_the_checker_found() {
    // `Red` is the second variant of a private enum of another module, and
    // `Some`, `Ok` and `None` are variants of enums of the program too.
    let src = r#"module app.main;
import std.io;
import a.util;

enum Beta { Red(Int), Other(Int) }
enum Maybe { Some(Int), Nope }
enum Kept { Ok(Int), None }

fn maybe() -> Maybe { Maybe::Some(4) }
fn kept() -> Kept { Kept::None }

fn main() -> Int effects { io } capabilities { io } {
    let red = Red(5);
    println_int(match red { Red(n) => n, Other(n) => n + 100 });
    println_int(a.util.go());
    let some = Some(6);
    println_int(match some { Some(n) => n, None => 0 });
    println_int(match maybe() { Some(n) => n, Nope => 0 });
    println_int(match kept() { Ok(n) => n, None => 9 });
    0
}
"#;
    let alpha = "module a.util;\nenum Alpha { Zeroth(Int), Red(Int) }\n\
                 pub fn go() -> Int { let x = Zeroth(3); match x { Zeroth(n) => n, Red(n) => n + 10 } }\n";
    let (code, stdout, stderr) = compile_and_run_with_modules(src, &[("a/util.aic", alpha)]);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "5\n3\n6\n4\n9\n");
}

#[test]
fn exec_structs_and_variants_with_one_name_stay_apart() {
    // `std.concurrent` has an enum with `Closed`, `Full` and `Empty`, and
    // `a.names` has structs with the names of variants of `Own`. The module
    // itself goes before the others, and a known type before both.
    let src = r#"module app.main;
import std.io;
import std.concurrent;
import a.names;
struct Empty;
struct Closed(Int);
enum Own { Meters(Int), Origin, Pair(Int, Int) }
fn full(e: ChannelError) -> Int { match e { Closed => 1, Full => 2, Empty => 3, Timeout => 4 } }
fn own(o: Own) -> Int { match o { Meters(n) => n, Origin => 7, Pair(a, b) => a + b } }
fn opt(o: Option[Closed]) -> Int { match o { Some(Closed(n)) => n, None => 0 } }
fn main() -> Int effects { io } capabilities { io } {
    let e = Empty;
    let c = Closed(3);
    println_int(match c { Closed(n) => n });
    println_int(match e { Empty => 4 });
    let f: ChannelError = Empty;
    println_int(full(f) + full(ChannelError::Closed) * 10);
    println_int(own(Meters(5)) + own(Origin) * 10 + own(Pair(1, 2)) * 100);
    let m = Meters(6);
    println_int(own(m));
    println_int(opt(Some(Closed(8))));
    println_int(a.names.go());
    0
}
"#;
    let names = r#"module a.names;
pub struct Meters(pub Int);
pub struct Origin;
pub struct Pair(pub Int, pub Int);
pub struct Full;
pub fn go() -> Int {
    let m = Meters(4);
    let p = Pair(2, 3);
    let f = Full;
    let g = match f { Full => 100 };
    let o = match Origin { Origin => 1000 };
    o + g + match m { Meters(n) => n } * 10 + match p { Pair(a, b) => a + b }
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_modules(src, &[("a/names.aic", names)]);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "3\n4\n13\n375\n6\n8\n1145\n");
}

#[test]
fn exec_items_after_a_struct_with_defaults_keep_their_module() {
    // `Config::default` is one more item than the source has. The items after it
    // must not count as items of the next module.
    let src = r#"module app.main;
import std.io;
import a.util;

struct Local { x: Int = 1 }
fn after() -> Int { let local = Local::default(); local.x }

fn main() -> Int effects { io } capabilities { io } {
    println_int(a.util.first());
    println_int(a.util.last() + after());
    0
}
"#;
    let util =
        "module a.util;\nimport std.vec;\npub struct Config { pub x: Int = 3 }\nstruct Blank;\n\
                pub fn first() -> Int { let c = Config::default(); let e = Blank; c.x }\n\
                pub fn last() -> Int { let v: Vec[Int] = [1, 2]; vec.vec_len(v) }\n";
    let (code, stdout, stderr) = compile_and_run_with_modules(src, &[("a/util.aic", util)]);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "3\n3\n");
}

#[test]
fn exec_imports_sharing_a_last_segment_call_each_module_by_full_path() {
    // `a.util` and `b.util` both end in `util` and both declare `same`.
    // Full-path calls reach their own module, from the entry module and
    // from `c.mid`, which imports both; `util` (the full path of module
    // `util`) names that module, not `a.util`.
    let src = r#"import std.io;
import a.util;
import b.util;
import c.mid;
import util;

fn main() -> Int effects { io } capabilities { io } {
    print_int(a.util.same());
    print_int(b.util.same());
    print_int(a.util.one() + b.util.two());
    print_int(mid.total());
    print_int(util.same());
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_modules(
        src,
        &[
            (
                "a/util.aic",
                "module a.util;\n\npub fn one() -> Int {\n    1\n}\n\npub fn same() -> Int {\n    10\n}\n",
            ),
            (
                "b/util.aic",
                "module b.util;\n\npub fn two() -> Int {\n    2\n}\n\npub fn same() -> Int {\n    30\n}\n",
            ),
            (
                "c/mid.aic",
                "module c.mid;\nimport a.util;\nimport b.util;\n\npub fn total() -> Int {\n    a.util.same() * 100 + b.util.same()\n}\n",
            ),
            (
                "util.aic",
                "module util;\n\npub fn same() -> Int {\n    7\n}\n",
            ),
        ],
    );
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "10\n30\n3\n1030\n7\n");
}

#[test]
fn exec_functions_are_values_by_the_path_of_their_module() {
    // `let f = a.util.add;` was `E1208` for `a`. A local with the name of the
    // function, a closure and a contract must not change what the path names.
    let src = r#"import std.io;
import std.math;
import a.util;
import b.util;

struct Holder { f: Fn(Int, Int) -> Int }
fn apply(f: Fn(Int, Int) -> Int) -> Int { f(3, 4) }
fn pick(first: Bool) -> Fn(Int, Int) -> Int { if first { a.util.add } else { b.util.add } }
fn checked(x: Int) -> Int requires apply(a.util.add) == 7 { x }

fn main() -> Int effects { io } capabilities { io } {
    let add = f"text {1}";
    let f = a.util.add;
    let g = b.util.add;
    let holder = Holder { f: b.util.add };
    let held = holder.f;
    let chosen = pick(false);
    println_str(f"{f(3, 4)} {g(3, 4)} {held(2, 2)} {chosen(5, 5)} {add}");
    println_str(f"{apply(a.util.add)} {apply(b.util.add)} {checked(1)}");
    let inner = |k: Int| { let h = b.util.add; h(k, 2) + a.util.add(k, 1) };
    let absolute = math.abs;
    let make = a.util.Pair::make;
    println_str(f"{inner(4)} {absolute(-4)} {make(6).left}");
    0
}
"#;
    let modules = [
        (
            "a/util.aic",
            "module a.util;\npub struct Pair { pub left: Int }\nimpl Pair { pub fn make(n: Int) -> Pair { Pair { left: n } } }\npub fn add(x: Int, y: Int) -> Int { x + y }\n",
        ),
        (
            "b/util.aic",
            "module b.util;\npub fn add(x: Int, y: Int) -> Int { x * y }\n",
        ),
    ];
    let (code, stdout, stderr) = compile_and_run_with_modules(src, &modules);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "7 12 4 25 text 1\n7 12 1\n13 4 6\n");
}

#[test]
fn exec_same_named_methods_on_different_types_reach_their_own_type() {
    let src = r#"import std.io;

struct Coin { v: Int }
struct Note { v: Int }

impl Coin {
    fn value(self) -> Int { self.v }
    fn add(&mut self, x: Int) -> () { self.v = self.v + x; }
    fn tag[T](self, x: T) -> T { x }
}

impl Note {
    fn value(self) -> Int { self.v * 100 }
    fn add(&mut self, x: Int) -> () { self.v = self.v + x * 10; }
    fn tag[T](self, x: T) -> Int { 7 }
}

fn main() -> Int effects { io } capabilities { io } {
    let mut c = Coin { v: 1 };
    let mut n = Note { v: 2 };
    c.add(1);
    n.add(1);
    Coin::add(c, 2);
    Note::add(n, 2);
    print_int(c.value());
    print_int(n.value());
    print_int(Coin::value(c));
    print_int(Note::value(n));
    print_int(c.tag(5));
    print_int(n.tag(5));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "4\n3200\n4\n3200\n5\n7\n");
}

#[test]
fn exec_user_module_functions_named_like_std_json_generics_run_the_user_function() {
    // `codec.encode`, `codec.decode_with` and `codec.schema` share their
    // bare names with the std.json generics that codegen lowers as
    // builtins (`resolve_call_sig_for_types`). Both sets are instantiated
    // at `Point`; each call must reach the function the checker resolved.
    let codec = r#"module app.codec;
import std.json;

pub fn encode[T](value: T) -> Result[JsonValue, JsonError] {
    Ok(json.encode_int(77))
}

pub fn decode_with[T](value: JsonValue, marker: Option[T]) -> Result[Int, JsonError] {
    Ok(88)
}

pub fn schema[T](marker: Option[T]) -> Result[String, JsonError] {
    Ok("codec-schema")
}
"#;
    let src = r#"module app.main;
import std.io;
import std.json;
import app.codec;

struct Point { x: Int, y: Int }

fn show(r: Result[JsonValue, JsonError]) -> () effects { io } capabilities { io } {
    match r {
        Ok(v) => match json.stringify(v) {
            Ok(s) => print_str(s),
            Err(_) => print_int(-1),
        },
        Err(_) => print_int(-2),
    };
    print_str("\n");
}

fn main() -> Int effects { io } capabilities { io } {
    let p = Point { x: 1, y: 2 };
    show(codec.encode(p));
    show(json.encode(p));
    let marker: Option[Point] = None;
    let encoded = match json.encode(p) {
        Ok(v) => v,
        Err(_) => json.encode_null(),
    };
    match codec.decode_with(encoded, marker) {
        Ok(v) => print_int(v),
        Err(_) => print_int(-3),
    };
    match json.decode_with(encoded, marker) {
        Ok(q) => print_int(q.x * 10 + q.y),
        Err(_) => print_int(-4),
    };
    match codec.schema(marker) {
        Ok(s) => print_str(s),
        Err(_) => print_int(-5),
    };
    print_str("\n");
    match json.schema(marker) {
        Ok(s) => if is_std_schema(s) { print_int(1) } else { print_int(0) },
        Err(_) => print_int(-6),
    };
    0
}

fn is_std_schema(s: String) -> Bool { s != "codec-schema" }
"#;
    let (code, stdout, stderr) = compile_and_run_with_modules(src, &[("app/codec.aic", codec)]);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "77\n{\"x\":1,\"y\":2}\n88\n12\ncodec-schema\n1\n");
}

#[test]
fn exec_nested_generic_arguments_infer_without_annotations() {
    let src = r#"
import std.io;
import std.vec;
import std.option;
struct Box[T] { value: T }
fn unbox[T](b: Box[T]) -> T { b.value }
fn main() -> Int effects { io } capabilities { io } {
    print_int(unbox(Box { value: 41 }) + 1);
    let xs = vec.push(vec.new_vec(), 5);
    print_int(vec.vec_len(xs));
    let ys: Vec[Int] = vec.push(vec.push(vec.new_vec(), 1), 2);
    print_int(vec.vec_len(ys));
    print_int(vec.vec_len(vec.push(vec.new_vec_with_capacity(4), 9)));
    let names = vec.push(vec.new_vec(), "a");
    print_int(vec.vec_len(names));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n1\n2\n1\n1\n");
}

#[test]
fn exec_match_lowers_literals_strings_chars_structs_and_nested_payloads() {
    let src = r#"import std.io;
import std.option;
import std.result;
enum Shape { Circle(Int), Rect((Int, Int)), Empty }
enum Color { Red, Green, Blue }
struct Pixel { lit: Bool, color: Color, level: Int }

fn int_kind(n: Int) -> Int {
    match n {
        0 => 100,
        1 | 2 | 3 => 101,
        x if x < 0 => 102,
        _ => 103,
    }
}

fn small(n: Int8) -> Int {
    match n {
        0 => 1,
        127 => 2,
        _ => 3,
    }
}

fn wide(n: UInt64) -> Int {
    match n {
        4000000000u64 => 1,
        0 => 2,
        _ => 3,
    }
}

fn word(s: String) -> Int {
    match s {
        "" => 0,
        "alpha" => 1,
        "beta" | "gamma" => 2,
        other => 3,
    }
}

fn letter(c: Char) -> Int {
    match c {
        'a' => 1,
        'é' => 2,
        _ => 3,
    }
}

fn nested(x: Option[Option[Option[Int]]]) -> Int {
    match x {
        Some(Some(Some(7))) => 7,
        Some(Some(Some(v))) => v + 1000,
        Some(Some(None)) => 2,
        Some(None) => 1,
        None => 0,
    }
}

fn res(r: Result[Option[Int], String]) -> Int {
    match r {
        Ok(Some(3)) => 33,
        Ok(Some(n)) if n > 10 => n,
        Ok(Some(_)) => 1,
        Ok(None) => 0,
        Err("boom") => -1,
        Err(_) => -2,
    }
}

fn area(s: Shape) -> Int {
    match s {
        Circle(0) => 0,
        Circle(r) => 3 * r * r,
        Rect((w, 0)) => w,
        Rect((w, h)) => w * h,
        Empty => -1,
    }
}

fn pix(p: Pixel) -> Int {
    match p {
        Pixel { lit: false, .. } => 0,
        Pixel { lit: true, color: Red, level } => level,
        Pixel { lit: true, color: Green | Blue, level: 9 } => 99,
        Pixel { lit: true, level, .. } => level * 2,
    }
}

fn pair(t: ((Color, Bool), Int)) -> Int {
    match t {
        ((Red, true), n) => n,
        ((Red, false), _) => -1,
        ((c, _), 0) => 50,
        _ => 60,
    }
}

fn main() -> Int effects { io } capabilities { io } {
    print_int(int_kind(0) + int_kind(2) + int_kind(-5) + int_kind(9));
    print_int(small(0) * 100 + small(127) * 10 + small(5));
    print_int(wide(4000000000u64) * 100 + wide(0) * 10 + wide(5));
    print_int(word("") + word("alpha") * 10 + word("gamma") * 100 + word("zzz") * 1000);
    print_int(letter('a') + letter('é') * 10 + letter('q') * 100);
    print_int(nested(Some(Some(Some(7)))) + nested(Some(Some(Some(5)))) + nested(Some(Some(None()))) + nested(Some(None())) + nested(None()));
    print_int(res(Ok(Some(3))) + res(Ok(Some(20))) + res(Ok(Some(4))) + res(Ok(None())) + res(Err("boom")) + res(Err("x")));
    print_int(area(Circle(0)) + area(Circle(2)) + area(Rect((5, 0))) + area(Rect((2, 3))) + area(Empty()));
    print_int(pix(Pixel { lit: false, color: Red(), level: 4 }) + pix(Pixel { lit: true, color: Red(), level: 4 }) + pix(Pixel { lit: true, color: Blue(), level: 9 }) + pix(Pixel { lit: true, color: Green(), level: 3 }));
    print_int(pair(((Red(), true), 8)) + pair(((Red(), false), 8)) + pair(((Blue(), true), 0)) + pair(((Green(), false), 1)));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout, "406\n123\n123\n3210\n321\n1015\n51\n22\n109\n117\n",
        "stderr={stderr}"
    );
}

#[test]
fn exec_match_lowers_tuple_and_literal_payloads_three_levels_deep() {
    let src = r#"import std.io;

enum Shape { Rect((Int, (Int, Option[Int]))), Dot }

fn deep(s: Option[Shape]) -> Int {
    match s {
        Some(Rect((1, (2, Some(3))))) => 1,
        Some(Rect((w, (h, Some(d))))) => w * 100 + h * 10 + d,
        Some(Rect((w, (_, None)))) => w,
        Some(Dot) => 7,
        None => 0,
    }
}

fn chain(r: Result[Option[Result[Int, String]], String]) -> Int {
    match r {
        Ok(Some(Ok(5))) => 5,
        Ok(Some(Ok(n))) => n * 2,
        Ok(Some(Err("x"))) => 11,
        Ok(Some(Err(_))) => 12,
        Ok(None) => 13,
        Err(_) => 14,
    }
}

fn main() -> Int effects { io } capabilities { io } {
    print_int(deep(Some(Rect((1, (2, Some(3)))))));
    print_int(deep(Some(Rect((4, (5, Some(6)))))));
    print_int(deep(Some(Rect((9, (0, None))))));
    print_int(deep(Some(Dot)) + deep(None));
    print_int(chain(Ok(Some(Ok(5)))) + chain(Ok(Some(Ok(4)))) * 10);
    print_int(chain(Ok(Some(Err("x")))) + chain(Ok(Some(Err("y")))) * 100);
    print_int(chain(Ok(None)) + chain(Err("e")) * 100);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "1\n456\n9\n7\n85\n1211\n1413\n", "stderr={stderr}");
}

#[test]
fn exec_match_every_integer_width_uses_literal_patterns() {
    let mut functions = String::new();
    let mut calls = String::new();
    for ty in [
        "Int", "Int8", "Int16", "Int32", "Int64", "Int128", "ISize", "UInt8", "UInt16", "UInt32",
        "UInt64", "UInt128", "USize",
    ] {
        functions.push_str(&format!(
            "fn pick_{ty}(n: {ty}) -> Int {{\n    match n {{\n        0 => 1,\n        7 | 9 => 2,\n        100 => 3,\n        _ => 4,\n    }}\n}}\n"
        ));
        calls.push_str(&format!(
            "    let a_{ty}: {ty} = 0;\n    let b_{ty}: {ty} = 9;\n    let c_{ty}: {ty} = 100;\n    let d_{ty}: {ty} = 5;\n    total = total * 10 + pick_{ty}(a_{ty}) + pick_{ty}(b_{ty}) + pick_{ty}(c_{ty}) + pick_{ty}(d_{ty});\n"
        ));
    }
    let src = format!(
        "import std.io;\n{functions}fn main() -> Int effects {{ io }} capabilities {{ io }} {{\n    let mut total = 0;\n{calls}    print_int(total % 1000000007);\n    0\n}}\n"
    );
    let (code, stdout, stderr) = compile_and_run(&src);
    assert_eq!(code, 0, "stderr={stderr}\n{src}");
    // Each width contributes 1 + 2 + 3 + 4 = 10 as one decimal digit step.
    let mut expected: i64 = 0;
    for _ in 0..13 {
        expected = (expected * 10 + 10) % 1_000_000_007;
    }
    assert_eq!(stdout.trim(), expected.to_string());
}

#[test]
fn exec_match_guards_see_bindings_and_fall_through() {
    let src = r#"
import std.io;
fn classify(p: (Int, String)) -> Int {
    match p {
        (n, "skip") if n > 0 => 1,
        (n, s) if n == 0 => 2,
        (_, "skip") => 3,
        (n, _) => n,
    }
}
fn main() -> Int effects { io } capabilities { io } {
    print_int(classify((5, "skip")) * 1000 + classify((0, "x")) * 100 + classify((-1, "skip")) * 10 + classify((4, "y")));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "1234\n");
}

#[test]
fn exec_match_on_an_enum_without_variants() {
    // `match e { }` was `E1249`, and `Err(e)` for a `Result[Int, Never]` was both
    // required (`E1248`) and unreachable (`E1251`).
    let src = r#"
import std.box;
import std.io;
enum Never { }
enum Nothing[T] { }
fn never(n: Int) -> Never effects { panic } { panic(f"no value {n}") }
fn text(e: Never) -> String { match e { } }
fn sure[T](r: Result[T, Never]) -> T {
    match r { Ok(v) => v, Err(e) => match e { } }
}
fn wild(r: Result[Int, Never], small: Bool) -> Int {
    match (r, small) { (Ok(v), true) if v > 9 => 9, (Ok(v), _) => v, (Err(_), _) => 0 }
}
fn boxed(r: Result[Int, Box[Nothing[Int]]]) -> Int {
    match r { Ok(v) => v, Err(e) => match e { } }
}
fn take(s: String) -> () { () }
fn keeps(r: Result[Int, Never], s: String) -> String {
    let n = match r { Ok(v) => v, Err(e) => { take(s); match e { } } };
    f"{s} {n}"
}
fn main() -> Int effects { io, panic } capabilities { io } {
    let word = sure(Ok("a"));
    println_str(f"{sure(Ok(4))} {word} {wild(Ok(12), true)} {boxed(Ok(3))}");
    println_str(keeps(Ok(5), f"kept {1}"));
    println_str(text(never(7)));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(stdout, "4 a 9 3\nkept 1 5\n", "stderr={stderr}");
    assert_ne!(code, 0);
    assert!(stderr.contains("no value 7"), "stderr={stderr}");
}

#[test]
fn exec_each_field_of_a_variant_converts_its_value() {
    // `Two(n, 3)` was `E1216`, and `let e = One(A { });` failed in the build.
    let src = r#"
import std.io;
import std.string;
import std.vec;
trait Show { fn show(self: Self) -> String; }
struct A { }
impl Show[A] { fn show(self: A) -> String { "a" } }
enum E { Two(Int, Int), Mix(Int16, String, UInt64), One(dyn Show), Object(dyn Show, Int), Items(Vec[Int], Int) }
enum G[T] { Pair(T, T), Tag(T, Int), Named(dyn Show, T) }
fn sum(e: E) -> String {
    match e {
        Two(a, b) => f"{a + b}",
        Mix(a, s, c) => f"{a}{s}{c}",
        One(s) => s.show(),
        Object(s, n) => f"{s.show()}{n + 1000}",
        Items(v, n) => f"{v.len()}{n + 1000}",
    }
}
fn pair(g: G[Int]) -> Int { match g { Pair(a, b) => a + b, Tag(a, b) => a + b, Named(_, n) => n } }
fn tag[T](value: T, n: UInt8) -> G[T] { Tag(value, n) }
fn main() -> Int effects { io } capabilities { io } {
    let n = 200u8;
    let m = -5i8;
    let v = [1, 2];
    println_str(f"{sum(Two(n, 100))} {sum(Two(100, n))} {sum(Two(n, m))} {sum(E::Two(v.len(), n))}");
    println_str(sum(Mix(m, f"x{n}", 5u32)));
    let one = One(A { });
    let object = Object(A { }, n);
    println_str(f"{sum(one)} {sum(object)} {sum(Items([], n))}");
    println_str(f"{pair(Pair(n, 300))} {pair(Tag(n, n))} {pair(tag(1, n))}");
    match Named(A { }, n) {
        Named(s, k) => println_str(f"{s.show()}{k}"),
        _ => (),
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "300 300 195 202\n-5x2005\na a1200 01200\n500 400 201\na200\n"
    );
}

#[test]
fn exec_contract_failure() {
    let src = r#"
import std.io;

fn bad(x: Int) -> Int ensures result >= 0 {
    x
}

fn main() -> Int effects { io } capabilities { io  } {
    print_int(bad(-5));
    0
}
"#;
    let (code, _stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0);
    assert!(stderr.contains("ensures failed in bad"), "stderr={stderr}");
}

#[test]
fn exec_contract_failure_on_explicit_return() {
    let src = r#"
fn bad_return(x: Int) -> Int ensures result >= 0 {
    return x;
    x
}

fn main() -> Int {
    bad_return(-3)
}
"#;
    let (code, _stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0);
    assert!(
        stderr.contains("ensures failed in bad_return"),
        "stderr={stderr}"
    );
}

#[test]
fn exec_ensures_is_checked_when_a_question_mark_returns() {
    let src = r#"
import std.io;
import std.option;
import std.panic;
import std.result;
import std.string;
import std.vec;
struct Bag { items: Vec[String] }
impl Bag {
    fn nth(&mut self, n: Int) -> Option[String] ensures self.items.len() > 1 {
        let item = self.items.get(n)?;
        self.items = [];
        Some(item)
    }
}
fn long(result: Result[Int, String]) -> Bool {
    match result { Ok(_) => true, Err(e) => len(e) > 2 }
}
fn part(o: Option[Int]) -> Option[Int] ensures result != None { Some(o? + 1) }
fn size(r: Result[String, String]) -> Result[Int, String] ensures long(result) {
    let text = r?;
    Ok(len(text))
}
fn sum(items: Vec[Option[Int]]) -> Option[Int] ensures items.len() < 3 {
    let mut sum = 0;
    for item in items { sum += item?; }
    Some(sum)
}
fn guard(o: Option[Int], k: Int) -> Option[Int] ensures k > 0 {
    match k { n if o? > n => Some(n), _ => Some(0) }
}
fn first[T](items: Vec[T]) -> Option[T] ensures (if result == None { items.len() > 0 } else { true }) {
    let own = |o: Option[T]| -> Option[T] { Some(o?) };
    Some(own(items.get(0))?)
}
async fn later(o: Option[Int], k: Int) -> Option[Int] ensures k > 0 { Some(o? + 1) }
fn show[T](body: Fn() -> T) -> () effects { io, panic } capabilities { io } {
    println_str(match panic.catch(body) { Ok(_) => "returns", Err(_) => "panics" })
}
async fn main() -> Int effects { io, panic } capabilities { io } {
    let bag = Bag { items: ["a", string.repeat("b", 3)] };
    show(|| -> Option[String] { let mut own = bag; own.nth(5) });
    show(|| -> Option[String] { let mut own = bag; own.nth(1) });
    show(|| -> Option[Int] { part(Some(1)) });
    show(|| -> Option[Int] { part(None) });
    show(|| -> Result[Int, String] { size(Err(string.repeat("e", 3))) });
    show(|| -> Result[Int, String] { size(Err("e")) });
    show(|| -> Option[Int] { sum([Some(1), None]) });
    show(|| -> Option[Int] { sum([Some(1), None, Some(2)]) });
    show(|| -> Option[Int] { guard(None, 1) });
    show(|| -> Option[Int] { guard(None, 0) });
    show(|| -> Option[String] { first(["x"]) });
    show(|| -> Option[String] { first([]) });
    println_str(if await later(None, 1) == None { "returns" } else { "wrong" });
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "returns\npanics\n".repeat(6) + "returns\n");
}

#[test]
fn exec_ensures_keeps_its_names_when_a_local_hides_them() {
    let src = r#"
import std.io;
import std.panic;
import std.vec;
const top: Int = 4;
fn small(x: Int) -> Bool { x < 4 }
fn parameter(x: Int) -> Int ensures result < x { let x = 100; 5 + x - 100 }
fn constant(x: Int) -> Int ensures result < top { let top = 100; x + top - 100 }
fn function(x: Int) -> Int ensures small(result) {
    let small = |y: Int| -> Bool { y > 0 };
    if small(1) { x } else { 0 }
}
fn of_data(v: Vec[Int]) -> Int ensures result < v.len() {
    let mut v = v;
    v = v.push(2).push(3);
    v.len() - 1
}
fn pattern(x: Int) -> Int ensures result < x {
    match Some(100) { Some(x) => { return 5 + x - 100; }, None => 0 }
}
fn captured(x: Int) -> Int ensures result < x {
    let x = [x, 9];
    let last = |i: Int| -> Int { match x.get(i) { Some(x) => x, None => 0 } };
    last(1)
}
fn show(body: Fn() -> Int) -> () effects { io, panic } capabilities { io } {
    println_str(match panic.catch(body) { Ok(n) => f"{n}", Err(_) => "panics" })
}
fn main() -> Int effects { io, panic } capabilities { io } {
    show(|| -> Int { parameter(6) });
    show(|| -> Int { parameter(5) });
    show(|| -> Int { constant(3) });
    show(|| -> Int { constant(5) });
    show(|| -> Int { function(3) });
    show(|| -> Int { function(5) });
    show(|| -> Int { of_data([]) });
    show(|| -> Int { of_data([1]) });
    show(|| -> Int { pattern(6) });
    show(|| -> Int { pattern(5) });
    show(|| -> Int { captured(10) });
    show(|| -> Int { captured(9) });
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "5\npanics\n3\npanics\n3\npanics\npanics\npanics\n5\npanics\n9\npanics\n"
    );
}

#[test]
fn exec_inherent_method_requires_violation_panics_with_method_owner() {
    let src = r#"
import std.io;
struct Acct { bal: Int }
impl Acct {
    fn withdraw(self: Acct, amt: Int) -> Int requires amt <= self.bal {
        self.bal - amt
    }
}
fn pay(a: Acct, amt: Int) -> Int { a.withdraw(amt) }
fn main() -> Int effects { io } capabilities { io } {
    print_int(pay(Acct { bal: 5 }, 10));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0, "stdout={stdout}");
    assert!(
        stdout.is_empty(),
        "method body must not run: stdout={stdout}"
    );
    assert!(
        stderr.contains("contract_violation{kind:requires,owner:Acct::withdraw}"),
        "stderr={stderr}"
    );
}

#[test]
fn exec_inherent_method_contracts_pass_when_satisfied() {
    let src = r#"
import std.io;
struct Acct { bal: Int }
impl Acct {
    fn withdraw(self: Acct, amt: Int) -> Int requires amt <= self.bal ensures result >= 0 {
        if amt < 0 { self.bal } else { self.bal - amt }
    }
}
fn main() -> Int effects { io } capabilities { io } {
    let a = Acct { bal: 5 };
    print_int(a.withdraw(3));
    print_int(a.withdraw(-1));
    print_int(a.withdraw(5));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "2\n5\n0\n");
}

#[test]
fn exec_inherent_method_ensures_checks_tail_result() {
    let src = r#"
struct Acct { bal: Int }
impl Acct {
    fn delta(self: Acct, amt: Int) -> Int ensures result >= 0 {
        self.bal - amt
    }
}
fn main() -> Int {
    let a = Acct { bal: 1 };
    a.delta(4)
}
"#;
    let (code, _stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0);
    assert!(
        stderr.contains("contract_violation{kind:ensures,owner:Acct::delta}"),
        "stderr={stderr}"
    );
}

#[test]
fn exec_inherent_method_ensures_checks_early_return() {
    let src = r#"
struct Acct { bal: Int }
impl Acct {
    fn delta(self: Acct, amt: Int) -> Int ensures result >= 0 {
        return self.bal - amt;
        0
    }
}
fn main() -> Int {
    let a = Acct { bal: 1 };
    a.delta(4)
}
"#;
    let (code, _stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0);
    assert!(
        stderr.contains("contract_violation{kind:ensures,owner:Acct::delta}"),
        "stderr={stderr}"
    );
}

#[test]
fn exec_trait_impl_method_contracts_are_enforced() {
    let src = r#"
import std.io;
trait Score[T] {
    fn score(self: T, bonus: Int) -> Int requires bonus >= 0;
}
struct Meter { value: Int }
impl Score[Meter] {
    fn score(self: Meter, bonus: Int) -> Int requires bonus >= 0 ensures result >= self.value {
        self.value + bonus
    }
}
fn score_with(bonus: Int) -> Int { Meter { value: 10 }.score(bonus) }
fn main() -> Int effects { io } capabilities { io } {
    print_int(score_with(2));
    print_int(score_with(-1));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0);
    assert_eq!(stdout, "12\n", "stderr={stderr}");
    assert!(
        stderr.contains("contract_violation{kind:requires,owner:Meter::score}"),
        "stderr={stderr}"
    );
}

/// `line:column` (1-based) of the first `needle` in `src`, as a panic
/// message prints its location.
fn source_location(src: &str, needle: &str) -> String {
    let offset = src
        .find(needle)
        .unwrap_or_else(|| panic!("`{needle}` not in source"));
    let before = &src[..offset];
    let line = before.matches('\n').count() + 1;
    let column = offset - before.rfind('\n').map_or(0, |newline| newline + 1) + 1;
    format!("{line}:{column}")
}

/// Asserts that running `src` panics with a `kind` contract violation of
/// `owner`, reported at the clause `clause`.
fn assert_contract_panic_at(src: &str, kind: &str, owner: &str, clause: &str) {
    let (code, _stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0, "src={src}\nstderr={stderr}");
    let expected = format!(
        "AICore panic at main.aic:{}: contract_violation{{kind:{kind},owner:{owner}}}",
        source_location(src, clause)
    );
    assert!(
        stderr.contains(&expected),
        "expected `{expected}`\nsrc={src}\nstderr={stderr}"
    );
}

/// Repeated `requires` clauses (CORR-T14, #504): every clause is checked in
/// source order, and a violation panics at the clause that failed.
#[test]
fn exec_repeated_requires_clauses_are_all_checked() {
    let program = |call: &str| {
        format!(
            "\nfn f(x: Int) -> Int requires x > 0 requires x < 10 {{ x }}\nfn any(x: Int) -> Int {{ f(x) }}\nfn main() -> Int {{ {call} }}\n"
        )
    };
    // The issue's program: only the first clause is false.
    assert_contract_panic_at(&program("any(-5) + 5"), "requires", "f", "x > 0");
    assert_contract_panic_at(&program("any(50) - 50"), "requires", "f", "x < 10");
    let (code, _stdout, stderr) = compile_and_run(&program("f(5) - 5"));
    assert_eq!(code, 0, "stderr={stderr}");
}

#[test]
fn exec_repeated_ensures_clauses_are_all_checked() {
    let program = |call: &str| {
        format!(
            "\nfn g(x: Int) -> Int ensures result > 0 ensures result < 100 {{\n    if x == 7 {{ return x; }} else {{ () }};\n    x\n}}\nfn main() -> Int {{ {call} }}\n"
        )
    };
    assert_contract_panic_at(&program("g(-1) + 1"), "ensures", "g", "result > 0");
    assert_contract_panic_at(&program("g(500) - 500"), "ensures", "g", "result < 100");
    let (code, _stdout, stderr) = compile_and_run(&program("g(7) + g(3) - 10"));
    assert_eq!(code, 0, "stderr={stderr}");
}

#[test]
fn exec_repeated_method_contract_clauses_are_all_checked() {
    let program = |call: &str| {
        format!(
            r#"
import std.io;
struct Counter {{ value: Int }}
impl Counter {{
    fn add(self: Counter, n: Int) -> Int requires n > -100 requires n < 10 ensures result >= 0 ensures result < 5 {{
        self.value + n
    }}
}}
fn add(c: Counter, n: Int) -> Int {{ c.add(n) }}
fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    let c = Counter {{ value: 1 }};
    print_int(c.add(2));
    print_int({call});
    0
}}
"#
        )
    };
    let owner = "Counter::add";
    assert_contract_panic_at(&program("add(c, -200)"), "requires", owner, "n > -100");
    assert_contract_panic_at(&program("add(c, 20)"), "requires", owner, "n < 10");
    assert_contract_panic_at(&program("c.add(-50)"), "ensures", owner, "result >= 0");
    assert_contract_panic_at(&program("c.add(8)"), "ensures", owner, "result < 5");
    let (code, stdout, stderr) = compile_and_run(&program("c.add(0)"));
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "3\n1\n");
}

#[test]
fn exec_struct_invariant_is_enforced_for_literals_inside_methods() {
    let src = r#"
struct Positive { n: Int } invariant n > 0
struct Factory { seed: Int }
impl Factory {
    fn make(self: Factory) -> Positive {
        Positive { n: self.seed }
    }
}
fn main() -> Int {
    let f = Factory { seed: 0 };
    let p = f.make();
    p.n
}
"#;
    let (code, _stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0);
    assert!(stderr.contains("invariant"), "stderr={stderr}");
}

#[test]
fn exec_extern_effects_declared_on_libc_calls_run() {
    let src = r#"
extern "C" fn putchar(c: Int32) -> Int32 effects { io };
extern "C" fn abs(x: Int32) -> Int32 effects { };

fn magnitude(x: Int32) -> Int32 {
    unsafe { abs(x) }
}

fn emit(c: Int32) -> Int32 effects { io } capabilities { io } {
    unsafe { putchar(c) }
}

fn main() -> Int effects { io } capabilities { io } {
    let a = emit(48i32 + magnitude(-4i32));
    let b = emit(48i32 + magnitude(2i32));
    let c = emit(10i32);
    if a == 52i32 && b == 50i32 && c == 10i32 { 0 } else { 1 }
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[test]
fn exec_extern_effects_pure_caller_is_rejected_before_codegen() {
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("main.aic");
    fs::write(
        &src,
        r#"
extern "C" fn putchar(c: Int32) -> Int32 effects { io };

fn sneaky() -> Int32 {
    unsafe { putchar(33i32) }
}

fn main() -> Int {
    let written = sneaky();
    if written == 33i32 { 0 } else { 1 }
}
"#,
    )
    .expect("write source");
    let front = run_frontend(&src).expect("frontend");
    let codes = front
        .diagnostics
        .iter()
        .filter(|d| d.severity == aicore::diagnostics::Severity::Error)
        .map(|d| d.code.as_str())
        .collect::<Vec<_>>();
    assert!(codes.contains(&"E2001"), "codes={codes:?}");
    assert!(has_errors(&front.diagnostics));
}

#[test]
fn exec_extern_c_string_view_parameter_round_trips_through_native_fixture() {
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("ffi_string_view.aic");
    let source = r#"import std.io;

extern "C" fn ffi_string_len(s: String) -> Int effects { };

fn main() -> Int effects { io } capabilities { io  } {
    let tagged = "ffi:core";
    print_int(unsafe { ffi_string_len(tagged) });
    0
}
"#;
    fs::write(&src, source).expect("write source");

    let front = run_frontend(&src).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics: {:#?}",
        front.diagnostics
    );

    let lowered = front.lowered();
    let llvm = emit_llvm_with_resolution_and_options(
        &lowered,
        Some(&front.resolution),
        &src.to_string_lossy(),
        CodegenOptions::default(),
    )
    .expect("emit llvm");

    let c_fixture = dir.path().join("ffi_string_view.c");
    fs::write(
        &c_fixture,
        r#"#include <stdint.h>

int64_t ffi_string_len(const char* ptr, int64_t len, int64_t cap) {
    (void)ptr;
    (void)cap;
    return len;
}
"#,
    )
    .expect("write c fixture");

    let c_obj = dir.path().join("ffi_string_view.o");
    let compile_obj = Command::new("clang")
        .arg("-O0")
        .arg("-c")
        .arg(&c_fixture)
        .arg("-o")
        .arg(&c_obj)
        .output()
        .expect("compile c object");
    assert!(
        compile_obj.status.success(),
        "clang stderr={}",
        String::from_utf8_lossy(&compile_obj.stderr)
    );

    let exe = dir.path().join("ffi_string_view_demo");
    compile_with_clang_artifact_with_options(
        &llvm.llvm_ir,
        &exe,
        dir.path(),
        ArtifactKind::Exe,
        CompileOptions {
            link: LinkOptions {
                objects: vec![c_obj],
                ..LinkOptions::default()
            },
            ..CompileOptions::default()
        },
    )
    .expect("clang build");

    let output = Command::new(&exe).output().expect("run exe");
    assert_eq!(
        output.status.code().unwrap_or(1),
        0,
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "8\n");
}

#[test]
fn exec_object_artifact_links_from_external_c_harness() {
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("math.aic");
    let llvm_ir = compile_to_llvm(
        &src,
        r#"
fn add(x: Int, y: Int) -> Int {
    x + y
}
"#,
    );

    let obj = dir.path().join("math.o");
    compile_with_clang_artifact(&llvm_ir, &obj, dir.path(), ArtifactKind::Obj)
        .expect("build object");

    let harness = dir.path().join("harness_obj.c");
    fs::write(
        &harness,
        r#"#include <stdio.h>

long aic_add(long x, long y);

int main(void) {
    printf("%ld\n", aic_add(20, 22));
    return 0;
}
"#,
    )
    .expect("write harness");

    let exe = dir.path().join("harness_obj");
    let link = Command::new("clang")
        .arg(&harness)
        .arg(&obj)
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("link object");
    assert!(
        link.status.success(),
        "link stderr={}",
        String::from_utf8_lossy(&link.stderr)
    );

    let output = Command::new(&exe).output().expect("run harness");
    assert_eq!(
        output.status.code().unwrap_or(1),
        0,
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "42\n");
}

#[test]
fn exec_object_artifact_with_shared_values_links_without_the_runtime() {
    // #470: strings and closures need reference counting, and values with `Drop`
    // a function that knows about their copies in other threads (MEM-T8).
    // The module brings weak definitions for a C program that links only it.
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("shared.aic");
    let llvm_ir = compile_to_llvm(
        &src,
        r#"
trait Drop[T] { fn drop(self: T) -> (); }
struct Probe { name: String, id: Int }
impl Drop[Probe] { fn drop(self: Probe) -> () { let _id = self.id; } }

fn pick(first: Bool) -> String {
    let a = "first";
    let b = a;
    if first { b } else { "second" }
}

fn apply(f: Fn(Int) -> Int, x: Int) -> Int { f(x) }
fn twice(x: Int) -> Int { apply(|n: Int| -> Int { n * 2 }, x) }
fn keep(p: Probe) -> Probe { p }

fn answer(first: Bool) -> Int {
    let name = pick(first);
    let probe = keep(Probe { name: name, id: 20 });
    let copy = keep(probe);
    if first { twice(copy.id) + 2 } else { copy.id }
}
"#,
    );
    let obj = dir.path().join("shared.o");
    compile_with_clang_artifact(&llvm_ir, &obj, dir.path(), ArtifactKind::Obj)
        .expect("build object");
    let harness = dir.path().join("harness_shared.c");
    fs::write(
        &harness,
        r#"#include <stdbool.h>
#include <stdio.h>

long aic_answer(bool first);
void* aic_rt_heap_alloc(long size);

int main(int argc, char** argv) {
    (void)argv;
    printf("%ld %ld\n", aic_answer(true), aic_answer(false));
    return argc > 1 && aic_rt_heap_alloc(1L << 62) != 0;
}
"#,
    )
    .expect("write harness");
    let exe = dir.path().join("harness_shared");
    let link = Command::new("clang")
        .args([&harness, &obj])
        .arg("-fsanitize=address")
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("link object");
    assert!(
        link.status.success(),
        "link stderr={}",
        String::from_utf8_lossy(&link.stderr)
    );
    let output = Command::new(&exe).output().expect("run harness");
    assert_eq!(
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).as_ref()
        ),
        (Some(0), "42 20\n"),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    // An allocation that fails ends the program as in the runtime (MEM-T15).
    let output = Command::new(&exe)
        .arg("more")
        .env("ASAN_OPTIONS", "allocator_may_return_null=1")
        .output()
        .expect("run harness");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(71), "stderr={stderr}");
    assert!(
        stderr.ends_with(
            "AICore runtime: out of memory: cannot allocate 4611686018427387904 bytes\n"
        ),
        "stderr={stderr}"
    );
}

#[test]
fn exec_object_artifact_with_boxes_links_without_the_runtime() {
    // #473: the weak definitions release a long list in a loop as well, and
    // `drop` methods run in the same order as with the runtime.
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("boxes.aic");
    let llvm_ir = compile_to_llvm(
        &src,
        r#"
import std.box;
import std.traits;
extern "C" fn record(id: Int) -> () effects { };
trait Drop[T] { fn drop(self: T) -> (); }
struct Tag { id: Int, }
impl Drop[Tag] { fn drop(self: Tag) -> () { unsafe { record(self.id) }; } }
enum List { Nil, Cons(Int, Box[List]), }
enum Tree { Leaf, Node(Tag, Box[Tree], Tag, Box[Tree], Tag), }
struct Chain { tag: Tag, next: Option[Box[Chain]], last: Tag, }
impl Drop[Chain] { fn drop(self: Chain) -> () { unsafe { record(0 - self.tag.id) }; } }

fn build(n: Int) -> List { let mut l = Nil(); let mut i = 0; while i < n { l = Cons(i, box.new_box(l)); i = i + 1; }; l }
fn sum_list(l: List, acc: Int) -> Int { match l { Nil => acc, Cons(v, rest) => { sum_list(*rest, acc + v) }, } }
fn tree(depth: Int, id: Int) -> Tree {
    if depth == 0 { Leaf() } else { Node(Tag { id: id * 10 }, box.new_box(tree(depth - 1, id * 2)), Tag { id: id * 10 + 1 }, box.new_box(tree(depth - 1, id * 2 + 1)), Tag { id: id * 10 + 2 }) }
}
fn chain(n: Int) -> Chain {
    let mut c = Chain { tag: Tag { id: 0 }, next: None(), last: Tag { id: 0 } };
    let mut i = 1;
    while i < n { c = Chain { tag: Tag { id: i }, next: Some(box.new_box(c)), last: Tag { id: 1000000 + i } }; i = i + 1; };
    c
}
fn list_sum(n: Int) -> Int { let l = build(n); let m = l; sum_list(l, 0) + sum_list(m, 0) }
fn drop_tree(depth: Int) -> Int { let t = tree(depth, 1); 1 }
fn drop_chain(n: Int) -> Int { let t = chain(n); 2 }
fn grow(l: List) -> List { match l { Nil => Nil(), Cons(v, rest) => Cons(v + 1, rest), } }
fn bump(b: Box[Int]) -> Box[Int] { let mut c = b; *c = *c + 1; c }
struct Id { id: Int, other: Int, }
impl Eq[Id] { fn eq(self: Id, other: Id) -> Bool { box.new_box(self.id) == box.new_box(other.id) } }
enum Ids { End, More(Id, Box[Ids]), }
fn ids(n: Int, last: Int, other: Int) -> Ids {
    let mut l = More(Id { id: last, other: other }, box.new_box(End()));
    let mut i = 0;
    while i < n { l = More(Id { id: i, other: other }, box.new_box(l)); i = i + 1; };
    l
}
fn same(n: Int, last: Int) -> Int { if ids(n, 1, 2) == ids(n, last, 3) { 1 } else { 0 } }
fn mixed(n: Int) -> Int { let l = build(n); let m = l; let a = grow(l); let b = box.new_box(n); let c = bump(b); sum_list(a, 0) + sum_list(m, 0) + *b + *c }
"#,
    );
    let obj = dir.path().join("boxes.o");
    compile_with_clang_artifact(&llvm_ir, &obj, dir.path(), ArtifactKind::Obj)
        .expect("build object");
    let harness = dir.path().join("harness_boxes.c");
    fs::write(
        &harness,
        r#"#include <stdio.h>
long aic_list_sum(long n); long aic_drop_tree(long d); long aic_drop_chain(long n);
static unsigned long hash = 7, count = 0;
void record(long id) { hash = hash * 31 + (unsigned long)id; count++; }
long aic_mixed(long n); long aic_same(long n, long last);
int main(void) {
    printf("same %ld %ld\n", aic_same(1000000, 1), aic_same(1000000, 2));
    printf("%ld\n", aic_mixed(10));
    printf("%ld\n", aic_list_sum(1000000));
    aic_drop_tree(6); printf("tree %lu %lu\n", count, hash);
    aic_drop_chain(100000); printf("chain %lu %lu\n", count, hash);
    return 0;
}
"#,
    )
    .expect("write harness");
    let exe = dir.path().join("harness_boxes");
    let link = Command::new("clang")
        .args([&harness, &obj])
        .arg("-fsanitize=address")
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("link object");
    assert!(
        link.status.success(),
        "link stderr={}",
        String::from_utf8_lossy(&link.stderr)
    );
    let output = Command::new(&exe).output().expect("run harness");
    assert_eq!(
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).as_ref()
        ),
        (
            Some(0),
            "same 1 0\n112\n999999000000\ntree 189 402559494252472670\nchain 300189 11057397193480085070\n"
        ),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn exec_library_artifacts_report_overflow_panics_without_the_runtime() {
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("math.aic");
    let llvm_ir = compile_to_llvm(
        &src,
        r#"
fn add(x: Int, y: Int) -> Int {
    x + y
}
"#,
    );
    let harness = dir.path().join("harness_overflow.c");
    fs::write(
        &harness,
        r#"#include <stdint.h>
#include <stdio.h>

long aic_add(long x, long y);

int main(void) {
    printf("%ld\n", aic_add(40, 2));
    fflush(stdout);
    printf("%ld\n", aic_add(INT64_MAX, 1));
    return 0;
}
"#,
    )
    .expect("write harness");

    for (kind, artifact) in [
        (ArtifactKind::Obj, dir.path().join("math_overflow.o")),
        (ArtifactKind::Lib, dir.path().join("libmath_overflow.a")),
    ] {
        let work = dir.path().join(format!("work_{kind:?}"));
        compile_with_clang_artifact(&llvm_ir, &artifact, &work, kind).expect("build artifact");
        let exe = dir.path().join(format!("harness_overflow_{kind:?}"));
        let link = Command::new("clang")
            .arg(&harness)
            .arg(&artifact)
            .arg("-o")
            .arg(&exe)
            .output()
            .expect("link artifact");
        assert!(
            link.status.success(),
            "{kind:?} link stderr={}",
            String::from_utf8_lossy(&link.stderr)
        );
        let output = Command::new(&exe).output().expect("run harness");
        assert_eq!(output.status.code(), Some(1), "{kind:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "42\n", "{kind:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "AICore panic at math.aic:3:5: integer_overflow{op:add,type:Int}: Int addition overflows\n",
            "{kind:?}"
        );
    }
}

#[test]
fn exec_static_library_artifact_links_from_external_c_harness() {
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("math.aic");
    let llvm_ir = compile_to_llvm(
        &src,
        r#"
fn add(x: Int, y: Int) -> Int {
    x + y
}
"#,
    );

    let lib = dir.path().join("libmath.a");
    compile_with_clang_artifact(&llvm_ir, &lib, dir.path(), ArtifactKind::Lib)
        .expect("build static library");

    let harness = dir.path().join("harness_lib.c");
    fs::write(
        &harness,
        r#"#include <stdio.h>

long aic_add(long x, long y);

int main(void) {
    printf("%ld\n", aic_add(17, 25));
    return 0;
}
"#,
    )
    .expect("write harness");

    let exe = dir.path().join("harness_lib");
    let link = Command::new("clang")
        .arg(&harness)
        .arg(&lib)
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("link static library");
    assert!(
        link.status.success(),
        "link stderr={}",
        String::from_utf8_lossy(&link.stderr)
    );

    let output = Command::new(&exe).output().expect("run harness");
    assert_eq!(
        output.status.code().unwrap_or(1),
        0,
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "42\n");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn exec_signal_wait_for_sigterm_is_deterministic() {
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("signal_wait.aic");
    let source = r#"
import std.io;
import std.signal;

fn score(sig: Signal) -> Int {
    match sig {
        SigInt => 10,
        SigTerm => 42,
        SigHup => 30,
    }
}

fn main() -> Int effects { io, proc } capabilities { io, proc  } {
    let _ = register_shutdown_handlers();
    println_str("ready");
    flush_stdout();
    let out = match wait_for_signal() {
        Ok(sig) => score(sig),
        Err(_) => 0,
    };
    print_int(out);
    0
}
"#;
    fs::write(&src, source).expect("write source");

    let front = run_frontend(&src).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics: {:#?}",
        front.diagnostics
    );

    let lowered = front.lowered();
    let llvm = emit_llvm_with_resolution_and_options(
        &lowered,
        Some(&front.resolution),
        &src.to_string_lossy(),
        CodegenOptions::default(),
    )
    .expect("emit llvm");

    let exe = dir.path().join("signal_wait");
    compile_with_clang(&llvm.llvm_ir, &exe, dir.path()).expect("clang build");

    let mut child = Command::new(&exe)
        .current_dir(dir.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run exe");
    let stdout_pipe = child.stdout.take().expect("child stdout");
    let mut stdout_reader = BufReader::new(stdout_pipe);
    let mut stderr_pipe = child.stderr.take().expect("child stderr");

    let mut ready_line = String::new();
    stdout_reader
        .read_line(&mut ready_line)
        .expect("read ready line");
    assert_eq!(ready_line, "ready\n");

    let signal_status = Command::new("kill")
        .arg("-TERM")
        .arg(child.id().to_string())
        .status()
        .expect("send SIGTERM");
    assert!(
        signal_status.success(),
        "kill status was not successful: {signal_status:?}"
    );

    let status = child.wait().expect("wait child");
    let mut stdout_rest = String::new();
    stdout_reader
        .read_to_string(&mut stdout_rest)
        .expect("read remaining stdout");
    let mut stderr = String::new();
    stderr_pipe
        .read_to_string(&mut stderr)
        .expect("read stderr");

    assert_eq!(status.code().unwrap_or(1), 0, "stderr={stderr}");
    assert_eq!(format!("{ready_line}{stdout_rest}"), "ready\n42\n");
    assert_eq!(stderr, "");
}

#[test]
fn exec_fs_bytes_binary_roundtrip_and_conversion_semantics() {
    let src = r#"
import std.io;
import std.fs;
import std.bytes;
import std.string;

fn ok_bool(v: Result[Bool, FsError]) -> Int {
    match v {
        Ok(_) => 1,
        Err(_) => 0,
    }
}

fn bytes_err_code(v: Result[String, BytesError]) -> Int {
    match v {
        Ok(_) => 0,
        Err(_) => 1,
    }
}

fn main() -> Int effects { io, fs } capabilities { io, fs  } {
    let input = match read_bytes("blob.bin") {
        Ok(value) => value,
        Err(_) => bytes.empty(),
    };

    let input_utf8_err_ok = if bytes_err_code(bytes.to_string(input)) == 1 { 1 } else { 0 };
    let lossy_len_ok = if string.len(bytes.to_string_lossy(input)) >= 1 { 1 } else { 0 };

    let wrote = ok_bool(write_bytes("roundtrip.bin", input));
    let appended = ok_bool(append_bytes("roundtrip.bin", bytes.from_string("Z")));

    let output = match read_bytes("roundtrip.bin") {
        Ok(value) => value,
        Err(_) => bytes.empty(),
    };
    let output_utf8_err_ok = if bytes_err_code(bytes.to_string(output)) == 1 { 1 } else { 0 };
    let output_lossy_len_ok = if string.len(bytes.to_string_lossy(output)) >= 1 { 1 } else { 0 };
    let concat_ok =
        if bytes_err_code(bytes.to_string(bytes.concat(bytes.empty(), bytes.from_string("Z")))) == 0 {
            1
        } else {
            0
        };

    if input_utf8_err_ok + lossy_len_ok + wrote + appended + output_utf8_err_ok + output_lossy_len_ok + concat_ok == 7 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;

    let (code, stdout, stderr) = compile_and_run_with_setup(src, |root| {
        fs::write(root.join("blob.bin"), [0x66_u8, 0x6f_u8, 0x80_u8, 0x00_u8])
            .expect("write blob bytes");
    });
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_bytes_and_buffer_random_access_helpers() {
    let src = r#"
import std.io;
import std.bytes;
import std.buffer;
import std.vec;

fn int_or(v: Result[UInt8, BytesError], fallback: Int) -> Int {
    match v {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn int_or_buf(v: Result[UInt8, BufferError], fallback: Int) -> Int {
    match v {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn main() -> Int effects { io } capabilities { io } {
    let mut values: Vec[UInt8] = vec.new_vec();
    values = vec.push(values, 65);
    values = vec.push(values, 66);
    values = vec.push(values, 67);
    values = vec.push(values, 255);

    let payload = match bytes.from_byte_values(values) {
        Ok(data) => data,
        Err(_) => bytes.empty(),
    };

    let b0 = int_or(bytes.byte_at(payload, 0), -1);
    let b3 = int_or(bytes.byte_at(payload, 3), -1);
    let oob_ok = match bytes.byte_at(payload, 10) {
        Ok(_) => 0,
        Err(_) => 1,
    };

    let slice = match bytes.byte_slice(payload, 1, 3) {
        Ok(data) => data,
        Err(_) => bytes.empty(),
    };
    let slice_ok = if bytes.compare_bytes(slice, bytes.from_string("BC")) == 0 { 1 } else { 0 };
    let find_ff = match bytes.find_byte(payload, 255) {
        Some(index) => index,
        None => -1,
    };
    let prefix_ok = bool_to_int(bytes.starts_with(payload, bytes.from_string("AB")));
    let suffix_ok = bool_to_int(bytes.ends_with(slice, bytes.from_string("C")));

    let as_vec = bytes.to_byte_values(payload);
    let vec_len_ok = bool_to_int(as_vec.len == 4);
    let rebuilt = match bytes.from_byte_values(as_vec) {
        Ok(data) => data,
        Err(_) => bytes.empty(),
    };
    let vec_last = int_or(bytes.byte_at(rebuilt, 3), -1);

    let mut edge_values: Vec[UInt8] = vec.new_vec();
    edge_values = vec.push(edge_values, 0);
    edge_values = vec.push(edge_values, 255);
    let edge_payload = match bytes.from_byte_values(edge_values) {
        Ok(data) => data,
        Err(_) => bytes.empty(),
    };
    let edge_first = int_or(bytes.byte_at(edge_payload, 0), -1);
    let edge_last = int_or(bytes.byte_at(edge_payload, 1), -1);

    let buf = buffer_from_bytes(payload);
    let peek = int_or_buf(buf_peek_u8(buf, 2), -1);
    let pos_after_peek = buf_position(buf);
    let size = buf_size(buf);
    let sliced_buf = match buf_slice(buf, 1, 2) {
        Ok(value) => value,
        Err(_) => new_buffer(1),
    };
    let sliced_buf_ok =
        if bytes.compare_bytes(buffer_to_bytes(sliced_buf), bytes.from_string("BC")) == 0 { 1 } else { 0 };

    let score =
        bool_to_int(b0 == 65) +
        bool_to_int(b3 == 255) +
        oob_ok +
        slice_ok +
        bool_to_int(find_ff == 3) +
        prefix_ok +
        suffix_ok +
        vec_len_ok +
        bool_to_int(vec_last == 255) +
        bool_to_int(edge_first == 0) +
        bool_to_int(edge_last == 255) +
        bool_to_int(peek == 67) +
        bool_to_int(pos_after_peek == 0) +
        bool_to_int(size == 4) +
        sliced_buf_ok;

    if score == 15 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;

    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_net_tcp_bytes_pipeline_roundtrip() {
    let src = r#"
import std.io;
import std.net;
import std.bytes;
import std.string;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn decode_ok(v: Result[String, BytesError], expected: String) -> Int {
    match v {
        Ok(text) => if string.contains(text, expected) && string.len(text) == string.len(expected) {
            1
        } else {
            0
        },
        Err(_) => 0,
    }
}

fn main() -> Int effects { io, net } capabilities { io, net  } {
    let listener = match tcp_listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let listen_addr = match tcp_local_addr(listener) {
        Ok(addr) => addr,
        Err(_) => "",
    };

    let client = match tcp_connect(listen_addr, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let server = match tcp_accept(listener, 1000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    let outbound = bytes.concat(bytes.from_string("wire"), bytes.from_string("-bytes"));
    let sent = match tcp_send(client, outbound) {
        Ok(n) => if n == 10 { 1 } else { 0 },
        Err(_) => 0,
    };

    let received = match tcp_recv(server, 64, 1000) {
        Ok(data) => data,
        Err(_) => bytes.empty(),
    };
    let recv_decode = decode_ok(bytes.to_string(received), "wire-bytes");

    let echoed = match tcp_send(server, bytes.from_string("ack")) {
        Ok(n) => if n == 3 { 1 } else { 0 },
        Err(_) => 0,
    };
    let ack = match tcp_recv(client, 64, 1000) {
        Ok(data) => data,
        Err(_) => bytes.empty(),
    };
    let ack_decode = decode_ok(bytes.to_string(ack), "ack");

    let closed =
        match tcp_close(client) {
            Ok(value) => bool_to_int(value),
            Err(_) => 0,
        } +
        match tcp_close(server) {
            Ok(value) => bool_to_int(value),
            Err(_) => 0,
        } +
        match tcp_close(listener) {
            Ok(value) => bool_to_int(value),
            Err(_) => 0,
        };

    if sent + recv_decode + echoed + ack_decode + closed == 7 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;

    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_bitwise_and_shift_with_hex_literals_and_compound_assignments() {
    let src = r#"
import std.io;

fn main() -> Int effects { io } capabilities { io  } {
    let mut x = 0xFF;
    x &= 0x0F;
    x |= 0x20;
    x ^= 0x0A;
    x <<= 2;
    x >>= 3;
    x >>>= 1;

    let neg = ~0x0F;
    let logical = (-1) >>> 63;

    if x == 9 && neg == -16 && logical == 1 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_named_arguments_reorder_and_mixed_positional_are_stable() {
    let src = r#"
import std.io;

fn connect(host: Int, port: Int, timeout_ms: Int, retry: Bool) -> Int {
    if retry {
        host + port + timeout_ms
    } else {
        0
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let named = connect(timeout_ms: 30, retry: true, host: 10, port: 2);
    let mixed = connect(10, retry: true, timeout_ms: 30, port: 2);

    if named == 42 && mixed == 42 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_buffer_binary_protocol_roundtrip() {
    let src = r#"
import std.io;
import std.buffer;
import std.bytes;
import std.string;

fn read_i32_or(v: Result[Int32, BufferError], fallback: Int32) -> Int32 {
    match v {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn read_i16_or(v: Result[Int16, BufferError], fallback: Int16) -> Int16 {
    match v {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn read_string_or(v: Result[String, BufferError], fallback: String) -> String {
    match v {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn read_bytes_or_empty(v: Result[Bytes, BufferError]) -> Bytes {
    match v {
        Ok(value) => value,
        Err(_) => bytes.empty(),
    }
}

fn bytes_to_text_or(v: Bytes, fallback: String) -> String {
    match bytes.to_string(v) {
        Ok(text) => text,
        Err(_) => fallback,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let buf = new_buffer(128);
    let placeholder: Int32 = 0;
    let little_value: Int16 = 0x1234;
    let frame_len_patch: Int32 = 23;
    let wire_len_fallback: Int32 = -1;
    let little_fallback: Int16 = -1;
    let write_placeholder = buf_write_i32_be(buf, placeholder);
    let write_little = buf_write_i16_le(buf, little_value);
    let write_cstring = buf_write_cstring(buf, "hello");
    let write_payload = buf_write_string_prefixed(buf, "payload");

    let frame_len = buf_position(buf);
    let seek_to_header = buf_seek(buf, 0);
    let backpatch_len = buf_write_i32_be(buf, frame_len_patch);
    let seek_to_tail = buf_seek(buf, 23);
    let _write_status = write_placeholder;
    let _little_status = write_little;
    let _cstring_status = write_cstring;
    let _payload_status = write_payload;
    let _seek_header_status = seek_to_header;
    let _backpatch_status = backpatch_len;
    let _seek_tail_status = seek_to_tail;

    buf_reset(buf);
    let wire_len = read_i32_or(buf_read_i32_be(buf), wire_len_fallback);
    let little = read_i16_or(buf_read_i16_le(buf), little_fallback);
    let cstring = read_string_or(buf_read_cstring(buf), "bad");
    let payload = read_bytes_or_empty(buf_read_length_prefixed(buf));
    let payload_text = bytes_to_text_or(payload, "bad");

    let cstring_ok = string.len(cstring) == 5 && string.contains(cstring, "hello");
    let payload_ok = string.len(payload_text) == 7 && string.contains(payload_text, "payload");

    if frame_len == 23 && wire_len == frame_len_patch && little == little_value && cstring_ok && payload_ok {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_buffer_negative_paths_are_typed_and_deterministic() {
    let src = r#"
import std.io;
import std.buffer;

fn is_underflow(v: Result[UInt8, BufferError]) -> Bool {
    match v {
        Err(err) => match err {
            Underflow => true,
            _ => false,
        },
        _ => false,
    }
}

fn is_overflow(v: Result[(), BufferError]) -> Bool {
    match v {
        Err(err) => match err {
            Overflow => true,
            _ => false,
        },
        _ => false,
    }
}

fn is_invalid_utf8(v: Result[String, BufferError]) -> Bool {
    match v {
        Err(err) => match err {
            InvalidUtf8 => true,
            _ => false,
        },
        _ => false,
    }
}

fn is_invalid_input(v: Result[(), BufferError]) -> Bool {
    match v {
        Err(err) => match err {
            InvalidInput => true,
            _ => false,
        },
        _ => false,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let tiny = new_buffer(2);
    let overflow_probe: Int32 = 7;
    let invalid_utf8_byte: UInt8 = 255;
    let nul_byte: UInt8 = 0;
    let overflow_ok = is_overflow(buf_write_i32_be(tiny, overflow_probe));
    let underflow_ok = is_underflow(buf_read_u8(tiny));
    let invalid_seek_ok = is_invalid_input(buf_seek(tiny, 99));

    let utf = new_buffer(4);
    let write_invalid_utf8_byte = buf_write_u8(utf, invalid_utf8_byte);
    let write_nul = buf_write_u8(utf, nul_byte);
    buf_reset(utf);
    let _utf_write_status = write_invalid_utf8_byte;
    let _nul_status = write_nul;
    let invalid_utf8_ok = is_invalid_utf8(buf_read_cstring(utf));

    if overflow_ok && underflow_ok && invalid_seek_ok && invalid_utf8_ok {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_buffer_growable_mode_and_explicit_close_are_deterministic() {
    let src = r#"
import std.io;
import std.buffer;
import std.bytes;

fn is_ok_unit(v: Result[(), BufferError]) -> Bool {
    match v {
        Ok(_) => true,
        Err(_) => false,
    }
}

fn is_ok_true(v: Result[Bool, BufferError]) -> Bool {
    match v {
        Ok(value) => value,
        Err(_) => false,
    }
}

fn is_overflow(v: Result[(), BufferError]) -> Bool {
    match v {
        Err(err) => match err {
            Overflow => true,
            _ => false,
        },
        _ => false,
    }
}

fn is_invalid_input(v: Result[(), BufferError]) -> Bool {
    match v {
        Err(err) => match err {
            InvalidInput => true,
            _ => false,
        },
        _ => false,
    }
}

fn unwrap_growable(v: Result[ByteBuffer, BufferError]) -> ByteBuffer {
    match v {
        Ok(buf) => buf,
        Err(_) => new_buffer(1),
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let growable = unwrap_growable(new_growable_buffer(2, 12));
    let marker_value: UInt8 = 66;
    let cap_probe: Int32 = 7;
    let post_close_probe: UInt8 = 1;
    let payload = bytes.from_string("ABCDEFGH");
    let write_payload_ok = is_ok_unit(buf_write_bytes(growable, payload));
    let write_marker_ok = is_ok_unit(buf_write_u8(growable, marker_value));
    let cap_limit_hit = is_overflow(buf_write_i32_be(growable, cap_probe));

    let closed = ByteBuffer { handle: growable.handle };
    let close_ok = is_ok_true(buf_close(growable));
    let write_after_close_invalid = is_invalid_input(buf_write_u8(closed, post_close_probe));

    if write_payload_ok && write_marker_ok && cap_limit_hit && close_ok && write_after_close_invalid {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_in_std(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_buffer_unsigned_codecs_and_patch_helpers_are_stable() {
    let src = r#"
import std.io;
import std.buffer;

fn u16_or(v: Result[UInt16, BufferError], fallback: UInt16) -> UInt16 {
    match v {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn u32_or(v: Result[UInt32, BufferError], fallback: UInt32) -> UInt32 {
    match v {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn u64_or(v: Result[UInt64, BufferError], fallback: UInt64) -> UInt64 {
    match v {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn is_invalid_input_unit(v: Result[(), BufferError]) -> Bool {
    match v {
        Err(err) => match err {
            InvalidInput => true,
            _ => false,
        },
        _ => false,
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let max_u16: UInt16 = 65535;
    let zero_u32: UInt32 = 0;
    let sample_u64: UInt64 = 9007199254740991;
    let patched_len_expected: UInt32 = 14;
    let closed_write_value: UInt16 = 7;
    let invalid_patch_value: UInt32 = 7;
    let signed_minus_one: Int64 = -1;
    let fallback_u16: UInt16 = 0;
    let fallback_u32: UInt32 = 0;
    let fallback_u64: UInt64 = 0;
    let frame = new_buffer(64);
    let _a = buf_write_u16_be(frame, max_u16);
    let _b = buf_write_u32_be(frame, zero_u32);
    let _c = buf_write_u64_le(frame, sample_u64);
    let end = buf_position(frame);
    let _patch_ok = buf_patch_u32_be(frame, 2, patched_len_expected);

    buf_reset(frame);
    let u16 = u16_or(buf_read_u16_be(frame), fallback_u16);
    let patched_len = u32_or(buf_read_u32_be(frame), fallback_u32);
    let u64 = u64_or(buf_read_u64_le(frame), fallback_u64);

    let open = new_buffer(8);
    let closed = ByteBuffer { handle: open.handle };
    let _closed_once = buf_close(open);
    let invalid_u16_write = is_invalid_input_unit(buf_write_u16_be(closed, closed_write_value));
    let invalid_patch_offset = is_invalid_input_unit(buf_patch_u32_be(frame, 200, invalid_patch_value));

    let signed = new_buffer(16);
    let _signed_write = buf_write_i64_be(signed, signed_minus_one);
    buf_reset(signed);
    let all_bits: UInt64 = 18446744073709551615;
    let all_bits_read = u64_or(buf_read_u64_be(signed), fallback_u64) == all_bits;

    if end == 14
        && u16 == max_u16
        && patched_len == patched_len_expected
        && u64 == sample_u64
        && invalid_u16_write
        && invalid_patch_offset
        && all_bits_read {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_in_std(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_buffer_u64_codecs_take_every_value() {
    let src = r#"
import std.io;
import std.buffer;
import std.bytes;
import std.vec;

const TOP: UInt64 = 9223372036854775808;

fn shown(v: Result[UInt64, BufferError]) -> String {
    match v { Ok(value) => f"{value}", Err(_) => "error" }
}

fn main() -> Int effects { io } capabilities { io } {
    let values = [9223372036854775807u64, TOP, TOP + 1u64, 18446744073709551615u64];
    for value in values {
        let buf = new_buffer(32);
        let ok = buf_write_u64_be(buf, value).is_ok()
            && buf_write_u64_le(buf, value).is_ok()
            && buf_write_u64_be(buf, 0).is_ok()
            && buf_write_u64_be(buf, 0).is_ok()
            && buf_patch_u64_be(buf, 16, value).is_ok()
            && buf_patch_u64_le(buf, 24, value).is_ok();
        buf_reset(buf);
        let (a, b) = (shown(buf_read_u64_be(buf)), shown(buf_read_u64_le(buf)));
        let (c, d) = (shown(buf_read_u64_be(buf)), shown(buf_read_u64_le(buf)));
        println_str(f"{ok} {a} {b} {c} {d}");
    };

    // The bytes have the order that the name says.
    let buf = new_buffer(16);
    let _ = buf_write_u64_be(buf, TOP + 1u64);
    let _ = buf_write_u64_le(buf, TOP + 1u64);
    let data = bytes.to_byte_values(buffer_to_bytes(buf));
    let (first, last, le_first, le_last) = (data[0], data[7], data[8], data[15]);
    println_str(f"{first} {last} {le_first} {le_last}");
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    let same = |value: u64| format!("true {value} {value} {value} {value}\n");
    let top = 1 << 63;
    let lines = [top - 1, top, top + 1, u64::MAX].map(same).concat();
    assert_eq!(stdout, format!("{lines}128 1 1 128\n"));
}

#[test]
fn exec_buffer_u32_wrappers_and_int_compatibility_paths_are_deterministic() {
    let src = r#"
import std.io;
import std.buffer;
import std.bytes;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn u32_or(v: Result[UInt32, BufferError], fallback: UInt32) -> UInt32 {
    match v {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn is_ok_unit(v: Result[(), BufferError]) -> Bool {
    match v {
        Ok(_) => true,
        Err(_) => false,
    }
}

fn is_invalid_input_unit(v: Result[(), BufferError]) -> Bool {
    match v {
        Err(err) => match err {
            InvalidInput => true,
            _ => false,
        },
        _ => false,
    }
}

fn is_invalid_input_bytes(v: Result[Bytes, BufferError]) -> Bool {
    match v {
        Err(err) => match err {
            InvalidInput => true,
            _ => false,
        },
        _ => false,
    }
}

fn is_invalid_input_buf(v: Result[ByteBuffer, BufferError]) -> Bool {
    match v {
        Err(err) => match err {
            InvalidInput => true,
            _ => false,
        },
        _ => false,
    }
}

fn unwrap_buf(v: Result[ByteBuffer, BufferError]) -> ByteBuffer {
    match v {
        Ok(buf) => buf,
        Err(_) => new_buffer(1),
    }
}

fn main() -> Int effects { io } capabilities { io  } {
    let base = unwrap_buf(new_buffer_u32(16u32));
    let a: UInt8 = 65;
    let b: UInt8 = 66;
    let _w0 = buf_write_u8(base, a);
    let _w1 = buf_write_u8(base, b);
    let pos_u32 = u32_or(buf_position_u32(base), 0u32);
    let size_u32 = u32_or(buf_size_u32(base), 0u32);
    let seek_u32_ok = bool_to_int(is_ok_unit(buf_seek_u32(base, 0u32)));
    let read_two = match buf_read_bytes_u32(base, 2u32) {
        Ok(value) => value,
        Err(_) => bytes.empty(),
    };
    let read_two_ok = bool_to_int(bytes.compare_bytes(read_two, bytes.from_string("AB")) == 0);

    buf_reset(base);
    let sliced = match buf_slice_u32(base, 0u32, 2u32) {
        Ok(value) => value,
        Err(_) => new_buffer(1),
    };
    let sliced_ok = bool_to_int(
        bytes.compare_bytes(buffer_to_bytes(sliced), bytes.from_string("AB")) == 0
    );

    let growable = unwrap_buf(new_growable_buffer_u32(2u32, 8u32));
    let grow_write_ok = bool_to_int(is_ok_unit(buf_write_bytes(growable, bytes.from_string("WXYZ"))));
    let grow_pos_u32 = u32_or(buf_position_u32(growable), 0u32);

    let too_large: UInt32 = 2147483648u32;
    let invalid_new = bool_to_int(is_invalid_input_buf(new_buffer_u32(too_large)));
    let invalid_new_growable = bool_to_int(is_invalid_input_buf(new_growable_buffer_u32(1u32, too_large)));
    let invalid_seek = bool_to_int(is_invalid_input_unit(buf_seek_u32(base, too_large)));
    let invalid_read = bool_to_int(is_invalid_input_bytes(buf_read_bytes_u32(base, too_large)));
    let invalid_slice = bool_to_int(is_invalid_input_buf(buf_slice_u32(base, too_large, 1u32)));

    let compat = new_buffer(8);
    let z: UInt8 = 90;
    let _compat_write = buf_write_u8(compat, z);
    let compat_pos = buf_position(compat);
    let compat_size = buf_size(compat);
    let compat_seek_ok = bool_to_int(is_ok_unit(buf_seek(compat, 0)));
    let compat_read_ok = match buf_read_bytes(compat, 1) {
        Ok(value) => bool_to_int(bytes.byte_len(value) == 1),
        Err(_) => 0,
    };

    let score =
        bool_to_int(pos_u32 == 2u32) +
        bool_to_int(size_u32 == 2u32) +
        seek_u32_ok +
        read_two_ok +
        sliced_ok +
        grow_write_ok +
        bool_to_int(grow_pos_u32 == 4u32) +
        invalid_new +
        invalid_new_growable +
        invalid_seek +
        invalid_read +
        invalid_slice +
        bool_to_int(compat_pos == 1) +
        bool_to_int(compat_size == 1) +
        compat_seek_ok +
        compat_read_ok;

    if score == 16 {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_crypto_vectors_roundtrip_and_secure_compare_paths() {
    let src = r#"
import std.io;
import std.crypto;
import std.bytes;

fn bool_to_int(value: Bool) -> Int {
    if value { 1 } else { 0 }
}

fn bytes_or_empty(v: Result[Bytes, CryptoError]) -> Bytes {
    match v {
        Ok(value) => value,
        Err(_) => bytes.empty(),
    }
}

fn bytes_match_hex(data: Bytes, expected_hex: String) -> Bool {
    match hex_decode(expected_hex) {
        Ok(expected) => secure_eq(data, expected),
        Err(_) => false,
    }
}

fn digest_matches_hex(digest_hex: String, expected_hex: String) -> Bool {
    match hex_decode(digest_hex) {
        Ok(actual) => bytes_match_hex(actual, expected_hex),
        Err(_) => false,
    }
}

fn main() -> Int effects { io, rand } capabilities { io, rand } {
    let md5_ok = bool_to_int(
        digest_matches_hex(md5("hello"), "5d41402abc4b2a76b9719d911017c592")
    );
    let md5_empty_ok = bool_to_int(
        digest_matches_hex(md5(""), "d41d8cd98f00b204e9800998ecf8427e")
    );
    let sha_ok = bool_to_int(
        digest_matches_hex(
            sha256("hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
        )
    );
    let sha_empty_ok = bool_to_int(
        digest_matches_hex(
            sha256(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        )
    );
    let hmac_ok = bool_to_int(
        digest_matches_hex(
            hmac_sha256("key", "The quick brown fox jumps over the lazy dog"),
            "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8",
        )
    );
    let hmac_rfc_ok = bool_to_int(
        bytes_match_hex(
            hmac_sha256_raw(
                bytes_or_empty(hex_decode("0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b")),
                bytes.from_string("Hi There"),
            ),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
        )
    );

    let pb = bytes_or_empty(
        pbkdf2_sha256("password", bytes.from_string("salt"), 1, 32)
    );
    let pb_ok = bool_to_int(bytes_match_hex(pb, "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"));
    let pb_rfc_ok = bool_to_int(
        bytes_match_hex(
            bytes_or_empty(
                pbkdf2_sha256("password", bytes.from_string("salt"), 4096, 32)
            ),
            "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a",
        )
    );

    let sha_raw_len_ok = bool_to_int(bytes.byte_len(sha256_raw("hello")) == 32);
    let hmac_raw_len_ok = bool_to_int(
        bytes.byte_len(
            hmac_sha256_raw(bytes.from_string("key"), bytes.from_string("message"))
        ) == 32
    );

    let sample = bytes.from_string("aicore");
    let hex_roundtrip = match hex_decode(hex_encode(sample)) {
        Ok(decoded) => secure_eq(decoded, sample),
        Err(_) => false,
    };
    let b64_roundtrip = match base64_decode(base64_encode(sample)) {
        Ok(decoded) => secure_eq(decoded, sample),
        Err(_) => false,
    };

    let random_a = random_bytes(16);
    let random_b = random_bytes(16);
    let random_len_ok = bool_to_int(bytes.byte_len(random_a) == 16 && bytes.byte_len(random_b) == 16);

    let secure_eq_ok = bool_to_int(
        secure_eq(bytes.from_string("same"), bytes.from_string("same"))
            && !secure_eq(bytes.from_string("same"), bytes.from_string("diff"))
    );

    let score =
        md5_ok +
        md5_empty_ok +
        sha_ok +
        sha_empty_ok +
        hmac_ok +
        hmac_rfc_ok +
        pb_ok +
        pb_rfc_ok +
        sha_raw_len_ok +
        hmac_raw_len_ok +
        bool_to_int(hex_roundtrip) +
        bool_to_int(b64_roundtrip) +
        random_len_ok +
        secure_eq_ok;

    if score == 14 {
        print_int(42);
    } else {
        print_int(score);
    };
    0
}
"#;

    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_crypto_invalid_inputs_return_stable_error_variants() {
    let src = r#"
import std.io;
import std.crypto;
import std.bytes;

fn is_invalid_input(v: Result[Bytes, CryptoError]) -> Bool {
    match v {
        Err(err) => match err {
            InvalidInput => true,
            _ => false,
        },
        _ => false,
    }
}

fn pbkdf2_invalid(iterations: Int, key_len: Int) -> Bool {
    match pbkdf2_sha256("password", bytes.from_string("salt"), iterations, key_len) {
        Err(err) => match err {
            InvalidInput => true,
            _ => false,
        },
        _ => false,
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let bad_hex_len_ok = is_invalid_input(hex_decode("0"));
    let bad_hex_char_ok = is_invalid_input(hex_decode("zz"));
    let bad_b64_ok = is_invalid_input(base64_decode("%%%="));
    let bad_pbkdf2_iterations_ok = pbkdf2_invalid(0, 32);
    let bad_pbkdf2_key_len_ok = pbkdf2_invalid(1, 0);

    if bad_hex_len_ok &&
        bad_hex_char_ok &&
        bad_b64_ok &&
        bad_pbkdf2_iterations_ok &&
        bad_pbkdf2_key_len_ok {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;

    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_tls_local_server_handshake_and_certificate_paths() {
    if !(tls_backend_enabled_for_tests() && openssl_cli_available_for_tests()) {
        return;
    }

    let src = r#"
import std.io;
import std.fs;
import std.tls;
import std.env;
import std.net;
import std.string;
import std.bytes;
import std.net;
import std.vec;

fn bool_to_int(value: Bool) -> Int {
    if value { 1 } else { 0 }
}

fn read_file_or(path: String, fallback: String) -> String effects { fs } capabilities { fs } {
    match fs.read_text(path) {
        Ok(text) => text,
        Err(_) => fallback,
    }
}

fn read_env_or(key: String, fallback: String) -> String effects { env } capabilities { env } {
    match env.get(key) {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn cert_failure(err: TlsError) -> Bool {
    match err {
        CertificateInvalid => true,
        CertificateExpired => true,
        HostnameMismatch => true,
        HandshakeFailed => true,
        _ => false,
    }
}

fn none_string() -> Option[String] {
    None()
}

fn san_entries_ok(entries: Vec[String]) -> Bool effects { net } capabilities { net } {
    if vec.vec_len(entries) == 0 {
        true
    } else {
        let mut found = false;
        for entry in entries {
            found = if string.contains(entry, "localhost") {
                true
            } else {
                found
            };
        };
        found
    }
}

fn score_connected(stream: TlsStream, addr: String, secure: TlsConfig) -> Int effects { net } capabilities { net } {
    let write_ok = match tls_send_bytes(
        stream,
        bytes.from_string("GET / HTTP/1.0\nHost: localhost\n\n"),
    ) {
        Ok(sent) => sent > 0,
        Err(_) => false,
    };
    let recv = tls_recv_bytes(stream, 2048, 5000);
    let response_ok = match recv {
        Ok(payload) => string.contains(bytes.to_string_lossy(payload), "HTTP/"),
        Err(_) => false,
    };
    let subject_ok = match tls_peer_subject(stream) {
        Ok(subject) => string.contains(subject, "localhost"),
        Err(_) => false,
    };
    let cn_ok = match tls_peer_cn(stream) {
        Ok(cn) => string.contains(cn, "localhost"),
        Err(_) => false,
    };
    let issuer_ok = match tls_peer_issuer(stream) {
        Ok(issuer) => string.contains(issuer, "localhost"),
        Err(_) => false,
    };
    let fingerprint_ok = match tls_peer_fingerprint_sha256(stream) {
        Ok(value) => string.contains(value, ":") && len(value) >= 64,
        Err(_) => false,
    };
    let san_ok = match tls_peer_san_entries(stream) {
        Ok(entries) => san_entries_ok(entries),
        Err(_) => false,
    };
    let version_ok = match tls_version(stream) {
        Ok(v) => match v {
            Tls12 => true,
            Tls13 => true,
        },
        Err(_) => false,
    };
    let version_code_ok = match tls_version_code(stream) {
        Ok(code) => if code == tls_version_to_code(Tls12()) {
            true
        } else {
            code == tls_version_to_code(Tls13())
        },
        Err(_) => false,
    };
    let version_bridge_ok = match tls_version_code(stream) {
        Ok(code) => match tls_version_from_code(code) {
            Ok(v) => match v {
                Tls12 => true,
                Tls13 => true,
            },
            Err(_) => false,
        },
        Err(_) => false,
    };
    let close_ok = match tls_close(stream) {
        Ok(closed) => closed,
        Err(_) => false,
    };

    let secure_ok = match tls_connect_addr(addr, secure, 5000) {
        Ok(stream2) => match tls_close(stream2) {
            Ok(closed) => closed,
            Err(_) => false,
        },
        Err(_) => false,
    };

    let default_cert_reject = match tls_connect_addr(addr, default_tls_config(), 5000) {
        Ok(stream3) => match tls_close(stream3) {
            Ok(_) => false,
            Err(_) => false,
        },
        Err(err) => cert_failure(err),
    };

    let wrapped_ok = match tcp_connect(addr, 5000) {
        Ok(handle) => match tls_connect(handle, "localhost", secure) {
            Ok(stream4) => match tls_close(stream4) {
                Ok(closed) => closed,
                Err(_) => false,
            },
            Err(_) => false,
        },
        Err(_) => false,
    };

    let upgraded_ok = match tcp_connect(addr, 5000) {
        Ok(handle) => match tls_upgrade(handle, "localhost", secure) {
            Ok(stream5) => match tls_close(stream5) {
                Ok(closed) => closed,
                Err(_) => false,
            },
            Err(_) => false,
        },
        Err(_) => false,
    };

    let score = bool_to_int(write_ok)
        + bool_to_int(response_ok)
        + bool_to_int(subject_ok)
        + bool_to_int(cn_ok)
        + bool_to_int(issuer_ok)
        + bool_to_int(fingerprint_ok)
        + bool_to_int(san_ok)
        + bool_to_int(version_ok)
        + bool_to_int(version_code_ok)
        + bool_to_int(version_bridge_ok)
        + bool_to_int(close_ok)
        + bool_to_int(secure_ok)
        + bool_to_int(default_cert_reject)
        + bool_to_int(wrapped_ok)
        + bool_to_int(upgraded_ok);
    if score == 15 { 42 } else { score }
}

fn main() -> Int effects { io, net, env, fs } capabilities { io, net, env, fs } {
    let addr = read_env_or("AIC_TLS_ADDR", "127.0.0.1:65535");
    let ca_pem = read_file_or(read_env_or("AIC_TLS_CA_PATH", "tls_cert.pem"), "");

    let insecure = TlsConfig {
        verify_server: false,
        ca_cert_pem: none_string(),
        client_cert_pem: none_string(),
        client_key_pem: none_string(),
        server_name: Some("localhost"),
    };

    let secure = TlsConfig {
        verify_server: true,
        ca_cert_pem: Some(ca_pem),
        client_cert_pem: none_string(),
        client_key_pem: none_string(),
        server_name: Some("localhost"),
    };

    let result = match tls_connect_addr(addr, insecure, 5000) {
        Err(_) => 0,
        Ok(stream) => score_connected(stream, addr, secure),
    };
    print_int(result);
    0
}
"#;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind tls probe listener");
    let port = listener.local_addr().expect("listener addr").port();
    drop(listener);

    let addr_env = format!("127.0.0.1:{port}");
    let cert_env = "tls_cert.pem".to_string();
    let envs = [
        ("AIC_TLS_ADDR", addr_env.as_str()),
        ("AIC_TLS_CA_PATH", cert_env.as_str()),
    ];
    let (code, stdout, stderr) =
        compile_and_run_with_server_setup_and_args_and_input_and_env(src, &[], "", &envs, |root| {
            generate_local_tls_cert(root);
            let mut server = spawn_local_tls_server(root, port, true);
            wait_for_local_tls_server(port, &mut server);
            Some(server)
        });
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

/// Both ends show a certificate of an intermediate authority and trust only the root, so
/// each needs the whole chain of the other. The configuration holds text: the path of a file
/// with a certificate is not a certificate, whether the file is there or not.
#[test]
fn exec_tls_certificates_come_from_text_with_their_chain() {
    if !(tls_backend_enabled_for_tests() && openssl_cli_available_for_tests()) {
        return;
    }
    let program = r#"
import std.concurrent;
import std.fs;
import std.io;
import std.net;
import std.tls;

fn config(trusted: String, own: String, key: String) -> TlsConfig {
    TlsConfig {
        verify_server: true,
        ca_cert_pem: Some(trusted),
        client_cert_pem: Some(own),
        client_key_pem: Some(key),
        server_name: Some("localhost"),
    }
}

fn shown(result: Result[TlsStream, TlsError]) -> String {
    match result {
        Ok(_) => "connected",
        Err(err) => match err {
            CertificateInvalid => "invalid certificate",
            ProtocolError => "protocol error",
            _ => "another error",
        },
    }
}

fn try_both(server: TlsConfig, client: TlsConfig) -> () effects { io, net, concurrency } capabilities { io, net, concurrency } {
    let Ok(listener) = net.tcp_listen("127.0.0.1:0") else { return () };
    let Ok(addr) = net.tcp_local_addr(listener) else { return () };
    let connecting = spawn_named("client", || -> String { shown(tls_connect_addr(addr, client, 10000)) });
    let accepted = shown(tls_accept_timeout(listener, server, 10000));
    println_str(f"server: {accepted}");
    println_str(match join_value(connecting) { Ok(text) => f"client: {text}", Err(_) => "client: no result" });
}

fn main() -> Int effects { io, net, fs, concurrency } capabilities { io, net, fs, concurrency } {
    let Ok(root) = fs.read_text("root.pem") else { return 1 };
    let Ok(chain) = fs.read_text("chain.pem") else { return 1 };
    let Ok(leaf) = fs.read_text("leaf.pem") else { return 1 };
    let Ok(key) = fs.read_text("leaf.key") else { return 1 };
    try_both(config(root, chain, key), config(root, chain, key));
    let Ok(listener) = net.tcp_listen("127.0.0.1:0") else { return 1 };
    let Ok(addr) = net.tcp_local_addr(listener) else { return 1 };
    println_str(shown(tls_connect_addr(addr, config("root.pem", chain, key), 2000)));
    println_str(shown(tls_connect_addr(addr, config("missing.pem", chain, key), 2000)));
    println_str(shown(tls_connect_addr(addr, config(root, "leaf.pem", key), 2000)));
    println_str(shown(tls_connect_addr(addr, config(root, chain, "leaf.key"), 2000)));
    println_str(shown(tls_connect_addr(addr, config(root, f"{leaf}-----BEGIN CERTIFICATE-----\nx\n", key), 2000)));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_setup(program, |dir| {
        let make = |name: &str, issuer: Option<&str>, extensions: &[&str]| {
            make_tls_certificate(dir, name, issuer, extensions)
        };
        make("root", None, &[]);
        let middle = make(
            "middle",
            Some("root"),
            &["basicConstraints=critical,CA:TRUE"],
        );
        let leaf = make(
            "leaf",
            Some("middle"),
            &[
                "basicConstraints=critical,CA:FALSE",
                "subjectAltName=DNS:localhost",
            ],
        );
        std::fs::write(dir.join("chain.pem"), format!("{leaf}{middle}")).expect("write chain");
    });
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "server: connected\nclient: connected\ninvalid certificate\ninvalid certificate\n\
         protocol error\nprotocol error\nprotocol error\n",
        "stderr={stderr}"
    );
}

/// Makes `<name>.key` and `<name>.pem` in `dir`, signed by the certificate `issuer` or by
/// itself, and returns the certificate.
fn make_tls_certificate(
    dir: &Path,
    name: &str,
    issuer: Option<&str>,
    extensions: &[&str],
) -> String {
    let mut command = Command::new("openssl");
    command
        .current_dir(dir)
        .args(["req", "-x509", "-newkey", "rsa:2048", "-sha256", "-nodes"])
        .args(["-days", "8", "-subj", &format!("/CN={name}")])
        .args(["-keyout", &format!("{name}.key")])
        .args(["-out", &format!("{name}.pem")]);
    for extension in extensions {
        command.args(["-addext", extension]);
    }
    if let Some(issuer) = issuer {
        command
            .args(["-CA", &format!("{issuer}.pem")])
            .args(["-CAkey", &format!("{issuer}.key")]);
    }
    let made = command.output().expect("run openssl");
    assert!(made.status.success(), "{made:?}");
    std::fs::read_to_string(dir.join(format!("{name}.pem"))).expect("read certificate")
}

/// A client that checks the certificate wants one for the host that it connects to, and not only
/// one of an issuer that it trusts. All certificates here come from the same issuer.
#[test]
fn exec_tls_accepts_only_a_certificate_for_the_host_of_the_connection() {
    if !(tls_backend_enabled_for_tests() && openssl_cli_available_for_tests()) {
        return;
    }
    let program = r#"
import std.concurrent;
import std.fs;
import std.io;
import std.net;
import std.string;
import std.tls;
import std.vec;

fn text(path: String) -> String effects { fs } capabilities { fs } {
    match fs.read_text(path) { Ok(text) => text, Err(_) => "" }
}

fn server(name: String) -> TlsConfig effects { fs } capabilities { fs } {
    TlsConfig {
        verify_server: false,
        ca_cert_pem: None(),
        client_cert_pem: Some(text(f"{name}.pem")),
        client_key_pem: Some(text(f"{name}.key")),
        server_name: None(),
    }
}

fn client(verify: Bool, name: Option[String]) -> TlsConfig effects { fs } capabilities { fs } {
    TlsConfig {
        verify_server: verify,
        ca_cert_pem: Some(text("root.pem")),
        client_cert_pem: None(),
        client_key_pem: None(),
        server_name: name,
    }
}

fn shown(result: Result[TlsStream, TlsError]) -> String {
    match result {
        Ok(_) => "connected",
        Err(HostnameMismatch) => "another host",
        Err(ServerNameMissing) => "no name",
        Err(ProtocolError) => "wrong argument",
        Err(_) => "another error",
    }
}

// Connects to `host` in one of the three ways. The server there has the configuration `own`.
fn attempt(way: String, host: String, own: TlsConfig, config: TlsConfig) -> String effects { net, concurrency } capabilities { net, concurrency } {
    let place = if host == "[::1]" { host } else { "127.0.0.1" };
    let Ok(listener) = net.tcp_listen(f"{place}:0") else { return "no listener" };
    let Ok(bound) = net.tcp_local_addr(listener) else { return "no address" };
    let port = string.substring(bound, string.len(place) + 1, string.len(bound));
    let addr = f"{host}:{port}";
    let Ok(serving) = try_spawn(|| -> Bool {
        match tls_accept_timeout(listener, own, 10000) { Ok(_) => true, Err(_) => false }
    }) else { return "no task" };
    let result = if way == "address" {
        shown(tls_connect_addr(addr, config, 10000))
    } else {
        let Ok(stream) = net.tcp_connect(addr, 10000) else { return "no connection" };
        if way == "open" {
            shown(tls_connect_with_config(stream, config))
        } else {
            shown(tls_connect_timeout(stream, config, 10000))
        }
    };
    let _served = join_value(serving);
    result
}

fn main() -> Int effects { io, net, fs, concurrency } capabilities { io, net, fs, concurrency } {
    let name = Some("localhost");
    let number = Some("127.0.0.1");
    for way in ["address", "open", "limit"] {
        println_str(f"{way}: {attempt(way, "127.0.0.1", server("host"), client(true, name))}, {attempt(way, "127.0.0.1", server("other"), client(true, name))}");
        println_str(f"{way}: {attempt(way, "localhost", server("number"), client(true, number))}, {attempt(way, "localhost", server("host"), client(true, number))}");
        println_str(f"{way}: {attempt(way, "127.0.0.1", server("host"), client(true, Some("localhost.")))}, {attempt(way, "127.0.0.1", server("host"), client(true, Some("")))}");
        println_str(f"{way}: {attempt(way, "localhost", server("other"), client(false, None()))}, {attempt(way, "localhost", server("other"), client(false, name))}");
        println_str(f"{way}: {attempt(way, "127.0.0.1", server("other"), client(true, Some(".invalid")))}, {attempt(way, "127.0.0.1", server("number"), client(true, Some("127.0.0.1.")))}");
        println_str(f"{way}: {attempt(way, "localhost", server("host"), client(true, None()))}, {attempt(way, "localhost", server("other"), client(true, None()))}");
    };
    println_str(f"{attempt("address", "127.0.0.1", server("number"), client(true, None()))}, {attempt("address", "127.0.0.1", server("host"), client(true, None()))}");
    println_str(f"{attempt("address", "[::1]", server("number"), client(true, None()))}, {attempt("address", "[::1]", server("host"), client(true, None()))}");
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run_with_setup(program, |dir| {
        make_tls_certificate(dir, "root", None, &[]);
        for (name, names) in [
            ("host", "DNS:localhost,DNS:127.0.0.1,DNS:::1"),
            ("other", "DNS:other.invalid"),
            ("number", "IP:127.0.0.1,IP:::1"),
        ] {
            let names = format!("subjectAltName={names}");
            let extensions = ["basicConstraints=critical,CA:FALSE", names.as_str()];
            make_tls_certificate(dir, name, Some("root"), &extensions);
        }
    });
    assert_eq!(code, 0, "stderr={stderr}");
    let mut expected = String::new();
    for way in ["address", "open", "limit"] {
        let without_a_name = match way {
            "address" => "connected, another host",
            _ => "no name, no name",
        };
        expected.push_str(&format!(
            "{way}: connected, another host\n{way}: connected, another host\n\
             {way}: connected, no name\n{way}: connected, connected\n\
             {way}: wrong argument, connected\n{way}: {without_a_name}\n"
        ));
    }
    expected.push_str("connected, another host\n");
    // Not every machine has an IPv6 address.
    expected.push_str(match std::net::TcpListener::bind("[::1]:0") {
        Ok(_) => "connected, another host\n",
        Err(_) => "no listener, no listener\n",
    });
    assert_eq!(stdout, expected, "stderr={stderr}");
}

/// The first message of a client has the name of the server in it, but no IP address.
#[test]
fn exec_tls_tells_the_server_the_name_that_the_client_wants() {
    if !tls_backend_enabled_for_tests() {
        return;
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("address").port();
    let program = r#"
import std.io;
import std.net;
import std.tls;

fn client(verify: Bool, name: Option[String]) -> TlsConfig {
    TlsConfig {verify_server: verify, ca_cert_pem: None(), client_cert_pem: None(), client_key_pem: None(), server_name: name}
}

fn connects(host: String, config: TlsConfig) -> () effects { io, net } capabilities { io, net } {
    println_str(match tls_connect_addr(f"{host}:PORT", config, 10000) { Ok(_) => "connected", Err(_) => "no" });
}

fn main() -> Int effects { io, net } capabilities { io, net } {
    connects("localhost", client(true, None()));
    connects("127.0.0.1", client(true, None()));
    connects("127.0.0.1", client(true, Some("localhost")));
    connects("localhost", client(true, Some("127.0.0.1")));
    connects("localhost", client(false, None()));
    connects("127.0.0.1", client(false, Some("localhost")));
    connects("localhost", client(false, Some("::1%lo0")));
    let Ok(stream) = net.tcp_connect("127.0.0.1:PORT", 10000) else { return 1 };
    let _refused = tls_connect_timeout(stream, client(true, Some("localhost.")), 10000);
    0
}
"#
    .replace("PORT", &port.to_string());
    let server = std::thread::spawn(move || {
        let mut names = Vec::new();
        for _ in 0..8 {
            let (mut client, _) = listener.accept().expect("accept");
            let mut head = [0u8; 5];
            client.read_exact(&mut head).expect("read a record");
            let mut hello = vec![0u8; usize::from(head[3]) << 8 | usize::from(head[4])];
            client.read_exact(&mut hello).expect("read a hello");
            let has = |name: &[u8]| hello.windows(name.len()).any(|part| part == name);
            names.push(
                match (has(b"localhost"), has(b"127.0.0.1") || has(b"::1")) {
                    (true, false) if !has(b"localhost.") => "name",
                    (false, false) => "none",
                    _ => "wrong",
                },
            );
        }
        names
    });
    let (code, stdout, stderr) = compile_and_run(&program);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "no\n".repeat(7), "stderr={stderr}");
    assert_eq!(
        server.join().expect("server"),
        ["name", "none", "name", "none", "none", "name", "none", "name"]
    );
}

/// Connects three times to a local `openssl s_server` that serves a certificate
/// built from `subject` and `san`, and prints `a * 100 + b * 10 + c`, where each
/// digit is 0 for a successful handshake or the `TlsError` code otherwise:
/// a = verified connect to `localhost`, b = verified connect to `other.invalid`,
/// c = unverified connect. The CA file is the server certificate itself.
fn run_tls_hostname_verification_probe(subject: &str, san: Option<&str>) -> Option<String> {
    if !(tls_backend_enabled_for_tests() && openssl_cli_available_for_tests()) {
        return None;
    }

    let src = r#"
import std.io;
import std.fs;
import std.tls;
import std.env;

fn read_file_or(path: String, fallback: String) -> String effects { fs } capabilities { fs } {
    match fs.read_text(path) {
        Ok(text) => text,
        Err(_) => fallback,
    }
}

fn read_env_or(key: String, fallback: String) -> String effects { env } capabilities { env } {
    match env.get(key) {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn none_string() -> Option[String] {
    None()
}

fn tls_code(err: TlsError) -> Int {
    match err {
        HandshakeFailed => 1,
        CertificateInvalid => 2,
        CertificateExpired => 3,
        HostnameMismatch => 4,
        ProtocolError => 5,
        ConnectionClosed => 6,
        Io => 7,
        Timeout => 8,
        Cancelled => 9,
        ServerNameMissing => 10,
    }
}

fn connect_code(addr: String, verify: Bool, ca_pem: String, host: String) -> Int effects { net } capabilities { net } {
    let cfg = TlsConfig {
        verify_server: verify,
        ca_cert_pem: Some(ca_pem),
        client_cert_pem: none_string(),
        client_key_pem: none_string(),
        server_name: Some(host),
    };
    match tls_connect_addr(addr, cfg, 5000) {
        Ok(stream) => match tls_close(stream) {
            Ok(_) => 0,
            Err(err) => tls_code(err),
        },
        Err(err) => tls_code(err),
    }
}

fn main() -> Int effects { io, net, env, fs } capabilities { io, net, env, fs } {
    let addr = read_env_or("AIC_TLS_ADDR", "127.0.0.1:65535");
    let ca_pem = read_file_or(read_env_or("AIC_TLS_CA_PATH", "tls_cert.pem"), "");
    let a = connect_code(addr, true, ca_pem, "localhost");
    let b = connect_code(addr, true, ca_pem, "other.invalid");
    let c = connect_code(addr, false, ca_pem, "localhost");
    print_int(a * 100 + b * 10 + c);
    0
}
"#;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind tls probe listener");
    let port = listener.local_addr().expect("listener addr").port();
    drop(listener);

    let addr_env = format!("127.0.0.1:{port}");
    let envs = [
        ("AIC_TLS_ADDR", addr_env.as_str()),
        ("AIC_TLS_CA_PATH", "tls_cert.pem"),
    ];
    let (code, stdout, stderr) =
        compile_and_run_with_server_setup_and_args_and_input_and_env(src, &[], "", &envs, |root| {
            generate_local_tls_cert_with(root, subject, san);
            let mut server = spawn_local_tls_server(root, port, true);
            wait_for_local_tls_server(port, &mut server);
            Some(server)
        });
    assert_eq!(code, 0, "stderr={stderr}");
    Some(stdout)
}

#[test]
fn exec_tls_hostname_verification_ignores_subject_cn_without_san() {
    // A certificate whose only identity is the subject CN must not satisfy the
    // host name check. OpenSSL 3.x would accept it by default and OpenSSL 4.1
    // would not; the runtime sets X509_CHECK_FLAG_NEVER_CHECK_SUBJECT so both
    // versions reject it with HostnameMismatch.
    let Some(stdout) = run_tls_hostname_verification_probe("/CN=localhost", None) else {
        return;
    };
    assert_eq!(stdout, "440\n");
}

#[test]
fn exec_tls_hostname_verification_matches_subject_alt_name() {
    // The CN does not name the host; only the DNS subjectAltName does.
    let Some(stdout) =
        run_tls_hostname_verification_probe("/CN=aic-test-server", Some("DNS:localhost"))
    else {
        return;
    };
    assert_eq!(stdout, "40\n");
}

#[test]
#[ignore = "Flaky with OpenSSL 3.6 process lifecycle; pending deterministic harness fix"]
fn exec_tls_recv_timeout_then_connection_closed_is_deterministic() {
    let backend_enabled = tls_backend_enabled_for_tests();
    let openssl_cli_available = openssl_cli_available_for_tests();
    if !(backend_enabled && openssl_cli_available) {
        return;
    }

    let src = r#"
import std.io;
import std.tls;
import std.net;
import std.bytes;
import std.vec;
import std.vec;
import std.env;

fn read_env_or(key: String, fallback: String) -> String effects { env } capabilities { env } {
    match env.get(key) {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn none_string() -> Option[String] {
    None()
}

fn tls_code(err: TlsError) -> Int {
    match err {
        HandshakeFailed => 1,
        CertificateInvalid => 2,
        CertificateExpired => 3,
        HostnameMismatch => 4,
        ProtocolError => 5,
        ConnectionClosed => 6,
        Io => 7,
        Timeout => 8,
        Cancelled => 9,
        ServerNameMissing => 10,
    }
}

fn score_connected(stream: TlsStream) -> Int effects { net } capabilities { net } {
    let timeout_code = match tls_recv_bytes(stream, 64, 20) {
        Ok(_) => 0,
        Err(err) => tls_code(err),
    };
    let send_ok = match tls_send_bytes(
        stream,
        bytes.from_string("GET / HTTP/1.0\nHost: localhost\nConnection: close\n\n"),
    ) {
        Ok(sent) => if sent > 0 { 1 } else { 0 },
        Err(_) => 0,
    };
    let local_close_ok = match tls_close(stream) {
        Ok(closed) => if closed { 1 } else { 0 },
        Err(_) => 0,
    };

    if timeout_code == 8 && send_ok == 1 && local_close_ok == 1 {
        42
    } else {
        timeout_code * 100 + send_ok * 10 + local_close_ok
    }
}

fn main() -> Int effects { io, net, env } capabilities { io, net, env } {
    let addr = read_env_or("AIC_TLS_ADDR", "127.0.0.1:65535");
    let cfg = TlsConfig {
        verify_server: false,
        ca_cert_pem: none_string(),
        client_cert_pem: none_string(),
        client_key_pem: none_string(),
        server_name: Some("localhost"),
    };

    let result = match tls_connect_addr(addr, cfg, 5000) {
        Err(err) => tls_code(err),
        Ok(stream) => score_connected(stream),
    };

    print_int(result);
    0
}
"#;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind tls close listener");
    let port = listener.local_addr().expect("listener addr").port();
    drop(listener);

    let addr_env = format!("127.0.0.1:{port}");
    let envs = [("AIC_TLS_ADDR", addr_env.as_str())];
    let (code, stdout, stderr) =
        compile_and_run_with_server_setup_and_args_and_input_and_env(src, &[], "", &envs, |root| {
            generate_local_tls_cert(root);
            let mut server = spawn_local_tls_server(root, port, true);
            wait_for_local_tls_server(port, &mut server);
            Some(server)
        });
    if code != 0 && stderr.contains("[aic][tls-policy][unsafe]") {
        return;
    }
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[test]
fn exec_tls_async_cancel_reports_typed_cancelled_error() {
    let backend_enabled = tls_backend_enabled_for_tests();
    let openssl_cli_available = openssl_cli_available_for_tests();
    if !(backend_enabled && openssl_cli_available) {
        return;
    }

    let src = r#"
import std.io;
import std.tls;
import std.net;
import std.time;
import std.env;
import std.vec;

fn bool_to_int(value: Bool) -> Int {
    if value { 1 } else { 0 }
}
fn read_env_or(key: String, fallback: String) -> String effects { env } capabilities { env } {
    match env.get(key) {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn none_string() -> Option[String] {
    None()
}

fn tls_code(err: TlsError) -> Int {
    match err {
        HandshakeFailed => 1,
        CertificateInvalid => 2,
        CertificateExpired => 3,
        HostnameMismatch => 4,
        ProtocolError => 5,
        ConnectionClosed => 6,
        Io => 7,
        Timeout => 8,
        Cancelled => 9,
        ServerNameMissing => 10,
    }
}

fn main() -> Int effects { io, net, env, concurrency, time } capabilities { io, net, env, concurrency, time } {
    let addr = read_env_or("AIC_TLS_ADDR", "127.0.0.1:65535");
    let cfg = TlsConfig {
        verify_server: false,
        ca_cert_pem: none_string(),
        client_cert_pem: none_string(),
        client_key_pem: none_string(),
        server_name: Some("localhost"),
    };

    let result = match tls_connect_addr(addr, cfg, 5000) {
        Err(_) => 0,
        Ok(stream) => if true {
            let timeout_op = match tls_async_recv_submit(stream, 64, 2000) {
                Ok(value) => value,
                Err(_) => return 1,
            };
            let timeout_code = match tls_async_wait_many_string(vec.vec_of(timeout_op), 20) {
                Ok(_) => 0,
                Err(err) => tls_code(err),
            };
            let ignored_timeout_cancel = tls_async_cancel_string(timeout_op);
            let ignored_timeout_wait = tls_async_wait_string(timeout_op, 500);

            let op = match tls_async_recv_submit(stream, 64, 60000) {
                Ok(value) => value,
                Err(_) => return 1,
            };
            let cancel_ok = match tls_async_cancel_string(op) {
                Ok(value) => bool_to_int(value),
                Err(_) => 0,
            };
            let wait_code = match tls_async_wait_many_string(vec.vec_of(op), 500) {
                Ok(_) => 0,
                Err(err) => tls_code(err),
            };
            sleep_ms(100);
            let close_ok = match tls_close(stream) {
                Ok(value) => bool_to_int(value),
                Err(_) => 0,
            };
            let timeout_ok = if timeout_code == 8 || timeout_code == 6 { 1 } else { 0 };
            if timeout_ok == 1 && cancel_ok == 1 && wait_code == 9 && close_ok == 1 {
                42
            } else {
                timeout_ok * 1000 + cancel_ok * 100 + wait_code * 10 + close_ok
            }
        } else {
            0
        },
    };

    print_int(result);
    0
}
"#;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind tls cancel listener");
    let port = listener.local_addr().expect("listener addr").port();
    drop(listener);

    let addr_env = format!("127.0.0.1:{port}");
    let envs = [("AIC_TLS_ADDR", addr_env.as_str())];
    let (code, stdout, stderr) =
        compile_and_run_with_server_setup_and_args_and_input_and_env(src, &[], "", &envs, |root| {
            generate_local_tls_cert(root);
            let mut server = spawn_local_tls_server(root, port, true);
            wait_for_local_tls_server(port, &mut server);
            Some(server)
        });
    if code != 0 && stderr.contains("[aic][tls-policy][unsafe]") {
        return;
    }
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[test]
fn exec_tls_async_wait_selection_and_poll_paths_are_stable() {
    let backend_enabled = tls_backend_enabled_for_tests();
    let openssl_cli_available = openssl_cli_available_for_tests();
    if !(backend_enabled && openssl_cli_available) {
        return;
    }

    let src = r#"
import std.io;
import std.tls;
import std.net;
import std.time;
import std.env;
import std.bytes;
import std.vec;

fn bool_to_int(value: Bool) -> Int {
    if value { 1 } else { 0 }
}

fn read_env_or(key: String, fallback: String) -> String effects { env } capabilities { env } {
    match env.get(key) {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn none_string() -> Option[String] {
    None()
}

fn tls_cfg() -> TlsConfig {
    TlsConfig {
        verify_server: false,
        ca_cert_pem: none_string(),
        client_cert_pem: none_string(),
        client_key_pem: none_string(),
        server_name: Some("localhost"),
    }
}

fn connect_tls() -> Result[TlsStream, TlsError] effects { net, env } capabilities { net, env } {
    let addr = read_env_or("AIC_TLS_ADDR", "127.0.0.1:65535");
    tls_connect_addr(addr, tls_cfg(), 5000)
}

fn tls_code(err: TlsError) -> Int {
    match err {
        HandshakeFailed => 1,
        CertificateInvalid => 2,
        CertificateExpired => 3,
        HostnameMismatch => 4,
        ProtocolError => 5,
        ConnectionClosed => 6,
        Io => 7,
        Timeout => 8,
        Cancelled => 9,
        ServerNameMissing => 10,
    }
}

fn int_selection_ok(selection: TlsAsyncIntSelection) -> Int {
    if selection.index == 0 && selection.value > 0 {
        1
    } else {
        0
    }
}

fn string_selection_ok(selection: TlsAsyncStringSelection) -> Int {
    if selection.index == 0 && bytes.byte_len(selection.payload) > 0 {
        1
    } else {
        0
    }
}

fn main() -> Int effects { io, net, env, concurrency, time } capabilities { io, net, env, concurrency, time } {
    // The server says nothing before it has a request, so this read still waits
    // when it is cancelled. It has a connection of its own: a cancelled read can
    // take data from the stream.
    let cancel_score = match connect_tls() {
        Err(_) => 0,
        Ok(stream) => if true {
            let recv_cancel = match tls_async_recv_submit(stream, 2048, 60000) {
                Ok(value) => value,
                Err(_) => return 1,
            };
            let cancel_ok = match tls_async_cancel_string(recv_cancel) {
                Ok(value) => bool_to_int(value),
                Err(_) => 0,
            };
            let cancel_wait_ok = match tls_async_wait_string(recv_cancel, 10000) {
                Ok(_) => 0,
                Err(err) => if tls_code(err) == 9 { 1 } else { 0 },
            };
            let _closed = tls_close(stream);
            cancel_ok * 100 + cancel_wait_ok * 10
        } else {
            0
        },
    };

    let request = bytes.from_string("GET / HTTP/1.0\r\nHost: localhost\r\n\r\n");
    let result = match connect_tls() {
        Err(_) => 0,
        Ok(stream) => if true {
            let recv_ready = match tls_async_recv_submit(stream, 2048, 10000) {
                Ok(value) => value,
                Err(_) => return 1,
            };

            let poll_none_ok = match tls_async_poll_string(recv_ready) {
                Ok(option) => match option {
                    None() => 1,
                    Some(_) => 0,
                },
                Err(_) => 0,
            };

            let send_many_ok = match tls_async_send_submit(stream, request, 2000) {
                Ok(op) => match tls_async_wait_many_int(vec.vec_of(op), 10000) {
                    Ok(selection) => int_selection_ok(selection),
                    Err(_) => 0,
                },
                Err(_) => 0,
            };

            let wait_many_ok = match tls_async_wait_many_string(vec.vec_of(recv_ready), 10000) {
                Ok(selection) => string_selection_ok(selection),
                Err(_) => 0,
            };

            let shutdown_ok = match tls_async_shutdown() {
                Ok(value) => bool_to_int(value),
                Err(_) => 0,
            };
            let close_ok = match tls_close(stream) {
                Ok(value) => bool_to_int(value),
                Err(_) => 0,
            };

            let score = poll_none_ok * 100000
                + send_many_ok * 10000
                + wait_many_ok * 1000
                + cancel_score
                + shutdown_ok;
            if score == 111111 && close_ok == 1 {
                42
            } else {
                score + close_ok
            }
        } else {
            0
        },
    };

    print_int(result);
    0
}
"#;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind tls selection listener");
    let port = listener.local_addr().expect("listener addr").port();
    drop(listener);

    let addr_env = format!("127.0.0.1:{port}");
    let envs = [("AIC_TLS_ADDR", addr_env.as_str())];
    let (code, stdout, stderr) =
        compile_and_run_with_server_setup_and_args_and_input_and_env(src, &[], "", &envs, |root| {
            generate_local_tls_cert(root);
            let mut server = spawn_local_tls_server(root, port, true);
            wait_for_local_tls_server(port, &mut server);
            Some(server)
        });
    if code != 0 && stderr.contains("[aic][tls-policy][unsafe]") {
        return;
    }
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[test]
fn exec_tls_async_pressure_shutdown_and_backpressure_are_deterministic() {
    let backend_enabled = tls_backend_enabled_for_tests();
    let openssl_cli_available = openssl_cli_available_for_tests();
    if !(backend_enabled && openssl_cli_available) {
        return;
    }

    let src = r#"
import std.io;
import std.tls;
import std.net;
import std.env;
import std.time;

fn bool_to_int(value: Bool) -> Int {
    if value { 1 } else { 0 }
}

fn read_env_or(key: String, fallback: String) -> String effects { env } capabilities { env } {
    match env.get(key) {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn none_string() -> Option[String] {
    None()
}

fn tls_code(err: TlsError) -> Int {
    match err {
        HandshakeFailed => 1,
        CertificateInvalid => 2,
        CertificateExpired => 3,
        HostnameMismatch => 4,
        ProtocolError => 5,
        ConnectionClosed => 6,
        Io => 7,
        Timeout => 8,
        Cancelled => 9,
        ServerNameMissing => 10,
    }
}

fn pressure_ok(value: AsyncRuntimePressure, active: Int, depth: Int, limit: Int) -> Int {
    if value.active_ops == active
        && value.queue_depth == depth
        && value.op_limit == limit
        && value.queue_limit == limit {
        1
    } else {
        0
    }
}

fn pressure_u32_ok(value: AsyncRuntimePressureU32, active: UInt32, depth: UInt32, limit: UInt32) -> Int {
    if value.active_ops == active
        && value.queue_depth == depth
        && value.op_limit == limit
        && value.queue_limit == limit {
        1
    } else {
        0
    }
}

fn main() -> Int effects { io, net, env, concurrency, time } capabilities { io, net, env, concurrency, time } {
    let addr = read_env_or("AIC_TLS_ADDR", "127.0.0.1:65535");
    let cfg = TlsConfig {
        verify_server: false,
        ca_cert_pem: none_string(),
        client_cert_pem: none_string(),
        client_key_pem: none_string(),
        server_name: Some("localhost"),
    };

    let result = match tls_connect_addr(addr, cfg, 5000) {
        Err(_) => 0,
        Ok(stream) => if true {
            let baseline_ok = match tls_async_runtime_pressure() {
                Ok(value) => pressure_ok(value, 0, 0, 1),
                Err(_) => 0,
            };
            let baseline_u32_ok = match tls_async_runtime_pressure_u32() {
                Ok(value) => pressure_u32_ok(value, 0u32, 0u32, 1u32),
                Err(_) => 0,
            };

            let op = match tls_async_recv_submit(stream, 64, 60000) {
                Ok(value) => value,
                Err(_) => return 1,
            };

            let inflight_ok = match tls_async_runtime_pressure() {
                Ok(value) => pressure_ok(value, 1, 1, 1),
                Err(_) => 0,
            };
            let saturated_ok = match tls_async_recv_submit(stream, 64, 50) {
                Ok(_) => 0,
                Err(err) => if tls_code(err) == 8 { 1 } else { 0 },
            };

            let shutdown_ok = match tls_async_shutdown() {
                Ok(value) => bool_to_int(value),
                Err(_) => 0,
            };
            let cancelled_ok = match tls_async_wait_string(op, 500) {
                Ok(_) => 0,
                Err(err) => if tls_code(err) == 9 { 1 } else { 0 },
            };

            sleep_ms(1000);

            let after_ok = match tls_async_runtime_pressure() {
                Ok(value) => pressure_ok(value, 0, 0, 1),
                Err(_) => 0,
            };
            let close_ok = match tls_close(stream) {
                Ok(value) => bool_to_int(value),
                Err(_) => 0,
            };

            let score = baseline_ok * 10000000
                + baseline_u32_ok * 1000000
                + inflight_ok * 100000
                + saturated_ok * 10000
                + shutdown_ok * 1000
                + cancelled_ok * 100
                + after_ok * 10
                + close_ok;
            if score == 11111111 {
                42
            } else {
                score
            }
        } else {
            0
        },
    };

    print_int(result);
    0
}
"#;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind tls pressure listener");
    let port = listener.local_addr().expect("listener addr").port();
    drop(listener);

    let addr_env = format!("127.0.0.1:{port}");
    let envs = [
        ("AIC_TLS_ADDR", addr_env.as_str()),
        ("AIC_RT_LIMIT_TLS_ASYNC_OPS", "1"),
        ("AIC_RT_LIMIT_TLS_HANDLES", "4"),
        ("AIC_RT_LIMIT_NET_HANDLES", "8"),
    ];
    let (code, stdout, stderr) =
        compile_and_run_with_server_setup_and_args_and_input_and_env(src, &[], "", &envs, |root| {
            generate_local_tls_cert(root);
            let mut server = spawn_local_tls_server(root, port, true);
            wait_for_local_tls_server(port, &mut server);
            Some(server)
        });
    if code != 0 && stderr.contains("[aic][tls-policy][unsafe]") {
        return;
    }
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[test]
fn exec_tls_invalid_handle_paths_are_typed() {
    if !tls_backend_enabled_for_tests() {
        return;
    }
    let src = r#"
import std.io;
import std.tls;
import std.bytes;

fn is_protocol(v: Result[Int, TlsError]) -> Bool {
    match v {
        Err(err) => match err {
            ProtocolError => true,
            _ => false,
        },
        _ => false,
    }
}

fn is_protocol_version(v: Result[TlsVersion, TlsError]) -> Bool {
    match v {
        Err(err) => match err {
            ProtocolError => true,
            _ => false,
        },
        _ => false,
    }
}

fn is_protocol_version_code(v: Result[TlsVersionCode, TlsError]) -> Bool {
    match v {
        Err(err) => match err {
            ProtocolError => true,
            _ => false,
        },
        _ => false,
    }
}

fn is_protocol_string(v: Result[String, TlsError]) -> Bool {
    match v {
        Err(err) => match err {
            ProtocolError => true,
            _ => false,
        },
        _ => false,
    }
}

fn is_protocol_string_vec(v: Result[Vec[String], TlsError]) -> Bool {
    match v {
        Err(err) => match err {
            ProtocolError => true,
            _ => false,
        },
        _ => false,
    }
}

fn is_protocol_bool(v: Result[Bool, TlsError]) -> Bool {
    match v {
        Err(err) => match err {
            ProtocolError => true,
            _ => false,
        },
        _ => false,
    }
}

fn is_protocol_byte_stream(v: Result[Bytes, ByteStreamError]) -> Bool {
    match v {
        Err(err) => match err {
            Tls(tls) => match tls {
                ProtocolError => true,
                _ => false,
            },
            _ => false,
        },
        _ => false,
    }
}

fn bool_to_int(value: Bool) -> Int {
    if value { 1 } else { 0 }
}

fn main() -> Int effects { io, net, time } capabilities { io, net, time } {
    let bad = TlsStream { handle: 9999 };
    let send_ok = is_protocol(tls_send_bytes(bad, bytes.from_string("x")));
    let recv_ok = match tls_recv_bytes(bad, 8, 10) {
        Err(err) => match err {
            ProtocolError => true,
            _ => false,
        },
        _ => false,
    };
    let recv_exact_ok = match tls_recv_exact(bad, 8, 10) {
        Err(err) => match err {
            ProtocolError => true,
            _ => false,
        },
        _ => false,
    };
    let recv_framed_ok = match tls_recv_framed(bad, 64, 10) {
        Err(err) => match err {
            ProtocolError => true,
            _ => false,
        },
        _ => false,
    };
    let byte_stream_exact_ok =
        is_protocol_byte_stream(byte_stream_recv_exact(byte_stream_from_tls(bad), 8, 10));
    let byte_stream_framed_ok =
        is_protocol_byte_stream(byte_stream_recv_framed(byte_stream_from_tls(bad), 64, 10));
    let subject_ok = is_protocol_string(tls_peer_subject(bad));
    let cn_ok = is_protocol_string(tls_peer_cn(bad));
    let issuer_ok = is_protocol_string(tls_peer_issuer(bad));
    let fingerprint_ok = is_protocol_string(tls_peer_fingerprint_sha256(bad));
    let san_ok = is_protocol_string_vec(tls_peer_san_entries(bad));
    let version_ok = is_protocol_version(tls_version(bad));
    let version_code_ok = is_protocol_version_code(tls_version_code(bad));
    let close_ok = is_protocol_bool(tls_close(bad));
    let accept_ok = match tls_accept(TcpListener { handle: 9999 }, default_tls_config()) {
        Err(err) => match err {
            ProtocolError => true,
            _ => false,
        },
        _ => false,
    };

    let score = bool_to_int(send_ok)
        + bool_to_int(recv_ok)
        + bool_to_int(recv_exact_ok)
        + bool_to_int(recv_framed_ok)
        + bool_to_int(byte_stream_exact_ok)
        + bool_to_int(byte_stream_framed_ok)
        + bool_to_int(close_ok)
        + bool_to_int(subject_ok)
        + bool_to_int(cn_ok)
        + bool_to_int(issuer_ok)
        + bool_to_int(fingerprint_ok)
        + bool_to_int(san_ok)
        + bool_to_int(version_ok)
        + bool_to_int(version_code_ok)
        + bool_to_int(accept_ok);
    if score == 15 {
        print_int(42);
    } else {
        print_int(score);
    };
    0
}
"#;

    let (code, stdout, stderr) = compile_and_run_in_std(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_tls_async_invalid_handle_paths_are_typed() {
    let src = r#"
import std.io;
import std.tls;
import std.net;
import std.bytes;
import std.vec;

fn tls_code(err: TlsError) -> Int {
    match err {
        HandshakeFailed => 1,
        CertificateInvalid => 2,
        CertificateExpired => 3,
        HostnameMismatch => 4,
        ProtocolError => 5,
        ConnectionClosed => 6,
        Io => 7,
        Timeout => 8,
        Cancelled => 9,
        ServerNameMissing => 10,
    }
}

fn bool_to_int(value: Bool) -> Int {
    if value { 1 } else { 0 }
}

fn main() -> Int effects { io, net, concurrency, time } capabilities { io, net, concurrency, time } {
    let invalid_int_wait = match tls_async_wait_int(AsyncIntOp { handle: 0 }, 10) {
        Ok(_) => 0,
        Err(err) => tls_code(err),
    };
    let invalid_string_wait = match tls_async_wait_string(AsyncStringOp { handle: 0 }, 10) {
        Ok(_) => 0,
        Err(err) => tls_code(err),
    };
    let invalid_int_wait_many = match tls_async_wait_many_int(vec.vec_of(AsyncIntOp { handle: 0 }), 10) {
        Ok(_) => 0,
        Err(err) => tls_code(err),
    };
    let invalid_string_wait_many = match tls_async_wait_many_string(vec.vec_of(AsyncStringOp { handle: 0 }), 10) {
        Ok(_) => 0,
        Err(err) => tls_code(err),
    };

    let bad = TlsStream { handle: 9999 };
    let send_path = match tls_async_send_submit(bad, bytes.from_string("x"), 100) {
        Ok(op) => match tls_async_wait_int(op, 1000) {
            Ok(_) => 0,
            Err(err) => tls_code(err),
        },
        Err(err) => tls_code(err),
    };
    let recv_path = match tls_async_recv_submit(bad, 8, 100) {
        Ok(op) => match tls_async_wait_string(op, 1000) {
            Ok(_) => 0,
            Err(err) => tls_code(err),
        },
        Err(err) => tls_code(err),
    };
    let shutdown_ok = match tls_async_shutdown() {
        Ok(value) => bool_to_int(value),
        Err(_) => 0,
    };

    let score = (if invalid_int_wait == 5 { 1 } else { 0 })
        + (if invalid_string_wait == 5 { 1 } else { 0 })
        + (if invalid_int_wait_many == 5 { 1 } else { 0 })
        + (if invalid_string_wait_many == 5 { 1 } else { 0 })
        + (if send_path == 5 { 1 } else { 0 })
        + (if recv_path == 5 { 1 } else { 0 })
        + shutdown_ok;
    if score == 7 {
        print_int(42);
    } else {
        print_int(score);
    };
    0
}
"#;

    let (code, stdout, stderr) = compile_and_run_in_std(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_secure_error_contract_maps_cross_module_negative_paths() {
    let src = r#"
import std.io;
import std.buffer;
import std.bytes;
import std.crypto;
import std.tls;
import std.secure_errors;
import std.string;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn main() -> Int effects { io, net } capabilities { io, net } {
    let b = new_buffer(1);
    let buffer_info = match buf_read_u8(b) {
        Ok(_) => secure_error_info("none", "NONE", "none", false),
        Err(err) => buffer_error_info(err),
    };

    let crypto_info = match base64_decode("%%%=") {
        Ok(_) => secure_error_info("none", "NONE", "none", false),
        Err(err) => crypto_error_info(err),
    };

    let bad = TlsStream { handle: 9999 };
    let tls_info = match tls_send_bytes(bad, bytes.from_string("x")) {
        Ok(_) => secure_error_info("none", "NONE", "none", false),
        Err(err) => tls_error_info(err),
    };

    let pool_err: PoolErrorContract = Timeout();
    let pool_info = pool_error_info(pool_err);

    let score = bool_to_int(string.contains(buffer_info.code, "BUF_"))
        + bool_to_int(string.contains(crypto_info.code, "CRYPTO_"))
        + bool_to_int(string.contains(tls_info.code, "TLS_"))
        + bool_to_int(pool_info.retryable);
    if score == 4 {
        print_int(42);
    } else {
        print_int(score);
    };
    0
}
"#;

    let (code, stdout, stderr) = compile_and_run_in_std(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_postgres_tls_scram_replay_scenarios_are_deterministic() {
    let src = fs::read_to_string("examples/io/postgres_tls_scram_reference.aic")
        .expect("read examples/io/postgres_tls_scram_reference.aic");
    let replay_text = fs::read_to_string("docs/security-ops/postgres-tls-scram-replay.v1.json")
        .expect("read docs/security-ops/postgres-tls-scram-replay.v1.json");
    let replay: Value =
        serde_json::from_str(&replay_text).expect("parse postgres tls scram replay json");
    let scenarios = replay
        .get("scenarios")
        .and_then(|v| v.as_array())
        .expect("scenarios array");
    assert!(
        !scenarios.is_empty(),
        "replay contract must provide deterministic scenario cases"
    );

    for scenario in scenarios {
        let arg = scenario
            .get("arg")
            .and_then(|v| v.as_str())
            .expect("scenario arg");
        let expected = scenario
            .get("expected_print_int")
            .and_then(|v| v.as_i64())
            .expect("expected_print_int") as i32;
        let (code, stdout, stderr) = compile_and_run_with_args(&src, &[arg]);
        assert_eq!(code, 0, "scenario={arg} stderr={stderr}");
        assert_eq!(
            stdout,
            format!("{expected}\n"),
            "scenario={arg} expected deterministic replay output"
        );
    }

    let (suite_code, suite_stdout, suite_stderr) = compile_and_run(&src);
    assert_eq!(suite_code, 0, "stderr={suite_stderr}");
    assert_eq!(suite_stdout, "42\n");
}

#[test]
fn exec_tls_httpbin_https_handshake_or_deterministic_fallback() {
    if !tls_backend_enabled_for_tests() {
        return;
    }
    let src = r#"
import std.io;
import std.tls;
import std.bytes;
import std.string;

fn none_string() -> Option[String] {
    None()
}

fn fallback(err: TlsError) -> Bool {
    match err {
        ProtocolError => true,
        Io => true,
        Timeout => true,
        _ => false,
    }
}

fn score_https(stream: TlsStream) -> Int effects { net } capabilities { net } {
    let wrote = match tls_send_bytes(
        stream,
        bytes.from_string("HEAD /anything HTTP/1.0\nHost: httpbin.org\n\n"),
    ) {
        Ok(sent) => sent > 0,
        Err(_) => false,
    };
    let recv_ok = match tls_recv_bytes(stream, 2048, 5000) {
        Ok(payload) => string.contains(bytes.to_string_lossy(payload), "HTTP/"),
        Err(_) => false,
    };
    let close_ok = match tls_close(stream) {
        Ok(closed) => closed,
        Err(_) => false,
    };
    if wrote && recv_ok && close_ok { 42 } else { 0 }
}

fn main() -> Int effects { io, net } capabilities { io, net } {
    let cfg = TlsConfig {
        verify_server: true,
        ca_cert_pem: none_string(),
        client_cert_pem: none_string(),
        client_key_pem: none_string(),
        server_name: Some("httpbin.org"),
    };
    let result = match tls_connect_addr("httpbin.org:443", cfg, 5000) {
        Ok(stream) => score_https(stream),
        Err(err) => if fallback(err) { 43 } else { 0 },
    };
    print_int(result);
    0
}
"#;

    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert!(
        stdout == "42\n" || stdout == "43\n",
        "expected handshake success (42) or deterministic fallback (43), got stdout={stdout:?} stderr={stderr}"
    );
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_runtime_net_handle_limit_override_is_enforced() {
    let src = r#"
import std.io;
import std.net;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn net_code(err: NetError) -> Int {
    match err {
        NotFound => 1,
        PermissionDenied => 2,
        Refused => 3,
        Timeout => 4,
        AddressInUse => 5,
        InvalidInput => 6,
        Io => 7,
        ConnectionClosed => 8,
        Cancelled => 9,
    }
}

fn main() -> Int effects { io, net } capabilities { io, net } {
    let first = match tcp_listen("127.0.0.1:0") {
        Ok(handle) => handle,
        Err(_) => return 1,
    };
    let second_code = match tcp_listen("127.0.0.1:0") {
        Ok(handle) => if true {
            let ignored_close = tcp_close(handle);
            0
        } else {
            0
        },
        Err(err) => net_code(err),
    };
    let first_ok = match tcp_local_addr(first) { Ok(_) => true, Err(_) => false };
    let close_first = match tcp_close(first) {
        Ok(value) => bool_to_int(value),
        Err(_) => 0,
    };

    if first_ok && second_code == 7 && close_first == 1 {
        print_int(42);
    } else {
        print_int(second_code * 10 + close_first);
    };
    0
}
"#;

    let envs = [("AIC_RT_LIMIT_NET_HANDLES", "1")];
    let (code, stdout, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(src, &[], "", &envs, |_| {});
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_runtime_proc_handle_limit_override_is_enforced() {
    let src = r#"
import std.io;
import std.proc;

fn bool_to_int(v: Bool) -> Int {
    if v { 1 } else { 0 }
}

fn proc_code(err: ProcError) -> Int {
    match err {
        NotFound => 1,
        PermissionDenied => 2,
        InvalidInput => 3,
        Io => 4,
        UnknownProcess => 5,
    }
}

fn main() -> Int effects { io, proc, env } capabilities { io, proc, env } {
    let first = spawn("sleep 5");

    let second_code = match spawn("sleep 5") {
        Ok(handle) => if true {
            let ignored_kill = kill(handle);
            0
        } else {
            0
        },
        Err(err) => proc_code(err),
    };

    let cleanup = match first {
        Ok(handle) => if true {
            let ignored_kill_first = kill(handle);
            1
        } else {
            1
        },
        Err(_) => 0,
    };

    if cleanup == 1 && second_code == 4 {
        print_int(42);
    } else {
        print_int(second_code * 10 + cleanup);
    };
    0
}
"#;

    let envs = [("AIC_RT_LIMIT_PROC_HANDLES", "1")];
    let (code, stdout, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(src, &[], "", &envs, |_| {});
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_runtime_concurrency_limits_override_is_enforced() {
    let src = r#"
import std.io;
import std.concurrent;

fn conc_code(err: ConcurrencyError) -> Int {
    match err {
        NotFound => 1,
        Timeout => 2,
        Cancelled => 3,
        InvalidInput => 4,
        Panic => 5,
        Closed => 6,
        Io => 7,
    }
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let first_task = spawn_task(7, 2000);
    let second_task_code = match spawn_task(9, 2000) {
        Ok(task) => if true {
            let ignored_cancel = cancel_task(task);
            0
        } else {
            0
        },
        Err(err) => conc_code(err),
    };

    let first_channel = channel_int(1);
    let second_channel_code = match channel_int(1) {
        Ok(ch) => if true {
            let ignored_close_channel = close_channel(ch);
            0
        } else {
            0
        },
        Err(err) => conc_code(err),
    };

    let first_mutex = mutex_int(1);
    let second_mutex_code = match mutex_int(2) {
        Ok(m) => if true {
            let ignored_close_mutex = close_mutex(m);
            0
        } else {
            0
        },
        Err(err) => conc_code(err),
    };

    let cleanup_task = match first_task {
        Ok(task) => if true {
            let ignored_cleanup_cancel = cancel_task(task);
            1
        } else {
            0
        },
        Err(_) => 0,
    };
    let cleanup_channel = match first_channel {
        Ok(ch) => if true {
            let ignored_cleanup_channel = close_channel(ch);
            1
        } else {
            0
        },
        Err(_) => 0,
    };
    let cleanup_mutex = match first_mutex {
        Ok(m) => if true {
            let ignored_cleanup_mutex = close_mutex(m);
            1
        } else {
            0
        },
        Err(_) => 0,
    };

    if second_task_code == 7 && second_channel_code == 7 && second_mutex_code == 7 &&
        cleanup_task + cleanup_channel + cleanup_mutex == 3 {
        print_int(42);
    } else {
        print_int(second_task_code * 100 + second_channel_code * 10 + second_mutex_code);
    };
    0
}
"#;

    let envs = [
        ("AIC_RT_LIMIT_CONC_TASKS", "1"),
        ("AIC_RT_LIMIT_CONC_CHANNELS", "1"),
        ("AIC_RT_LIMIT_CONC_MUTEXES", "1"),
    ];
    let (code, stdout, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(src, &[], "", &envs, |_| {});
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_runtime_net_async_lifecycle_sustained_churn_is_leak_free() {
    let src = r#"
import std.io;
import std.net;

fn bool_to_int(value: Bool) -> Int {
    if value { 1 } else { 0 }
}

fn net_code(err: NetError) -> Int {
    match err {
        NotFound => 1,
        PermissionDenied => 2,
        Refused => 3,
        Timeout => 4,
        AddressInUse => 5,
        InvalidInput => 6,
        Io => 7,
        ConnectionClosed => 8,
        Cancelled => 9,
    }
}

fn cycle_once() -> Int effects { net, concurrency } capabilities { net, concurrency } {
    let listener = match tcp_listen("127.0.0.1:0") {
        Ok(handle) => handle,
        Err(_) => return 0,
    };
    let timeout_ok = match async_accept_submit(listener, 10) {
        Ok(op) => match async_wait_accept(op, 200) {
            Ok(_) => 0,
            Err(err) => if net_code(err) == 4 { 1 } else { 0 },
        },
        Err(_) => 0,
    };

    let cancel_ok = match async_accept_submit(listener, 60000) {
        Ok(op) => if true {
            let cancelled = match async_cancel_accept(op) {
                Ok(value) => bool_to_int(value),
                Err(_) => 0,
            };
            let waited = match async_wait_accept(op, 200) {
                Ok(_) => 0,
                Err(err) => if net_code(err) == 9 { 1 } else { 0 },
            };
            if cancelled == 1 && waited == 1 { 1 } else { 0 }
        } else {
            0
        },
        Err(_) => 0,
    };

    let close_ok = match tcp_close(listener) {
        Ok(value) => bool_to_int(value),
        Err(_) => 0,
    };

    if timeout_ok + cancel_ok + close_ok == 3 { 1 } else { 0 }
}

fn main() -> Int effects { io, net, concurrency } capabilities { io, net, concurrency } {
    let mut ok = 0;
    let mut i = 0;
    while i < 64 {
        ok = ok + cycle_once();
        i = i + 1;
    };

    let shutdown_ok = match async_shutdown() {
        Ok(value) => bool_to_int(value),
        Err(_) => 0,
    };

    if ok == 64 && shutdown_ok == 1 {
        print_int(42);
    } else {
        print_int(ok * 10 + shutdown_ok);
    };
    0
}
"#;

    let envs = [
        ("AIC_RT_LIMIT_NET_HANDLES", "8"),
        ("AIC_RT_LIMIT_NET_ASYNC_OPS", "8"),
        ("AIC_RT_LIMIT_NET_ASYNC_QUEUE", "8"),
    ];
    let (code, stdout, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(src, &[], "", &envs, |_| {});
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_runtime_net_async_multi_worker_service_load_is_stable() {
    let src = r#"
import std.io;
import std.net;
import std.bytes;
import std.vec;

fn bool_to_int(value: Bool) -> Int {
    if value { 1 } else { 0 }
}

fn zero_pressure() -> AsyncRuntimePressure {
    AsyncRuntimePressure {
        active_ops: 0,
        queue_depth: 0,
        op_limit: 0,
        queue_limit: 0,
    }
}

fn main() -> Int effects { io, net, concurrency } capabilities { io, net, concurrency } {
    let listener = match tcp_listen("127.0.0.1:0") {
        Ok(handle) => handle,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(value) => value,
        Err(_) => "",
    };

    let mut accept_ops: Vec[AsyncAcceptOp] = vec.new_vec();
    let mut i = 0;
    while i < 16 {
        accept_ops = match async_accept_submit(listener, 2000) {
            Ok(op) => vec.push(accept_ops, op),
            Err(_) => accept_ops,
        };
        i = i + 1;
    };

    let mut clients: Vec[TcpStream] = vec.new_vec();
    i = 0;
    while i < 16 {
        clients = match tcp_connect(addr, 1000) {
            Ok(handle) => vec.push(clients, handle),
            Err(_) => clients,
        };
        i = i + 1;
    };

    let mut servers: Vec[TcpStream] = vec.new_vec();
    i = 0;
    while i < 16 {
        servers = match vec.get(accept_ops, i) {
            Some(op) => match async_wait_accept(op, 2000) {
                Ok(stream) => vec.push(servers, stream),
                Err(_) => servers,
            },
            None => servers,
        };
        i = i + 1;
    };
    let accepted_ok = if vec.vec_len(servers) == 16 { 1 } else { 0 };

    let mut recv_ops: Vec[AsyncStringOp] = vec.new_vec();
    i = 0;
    while i < 16 {
        recv_ops = match vec.get(servers, i) {
            Some(handle) => match async_tcp_recv_submit(handle, 1, 2000) {
                Ok(op) => vec.push(recv_ops, op),
                Err(_) => recv_ops,
            },
            None => recv_ops,
        };
        i = i + 1;
    };

    let pressure_ok = match async_runtime_pressure() {
        Ok(value) => if value.op_limit == 64 &&
            value.queue_limit == 32 &&
            value.active_ops + value.queue_depth >= 16 {
            1
        } else {
            0
        },
        Err(_) => 0,
    };

    let mut sent_total = 0;
    i = 0;
    while i < 16 {
        let sent = match vec.get(clients, i) {
            Some(handle) => match tcp_send(handle, bytes.from_string("p")) {
                Ok(written) => written,
                Err(_) => 0,
            },
            None => 0,
        };
        sent_total = sent_total + sent;
        i = i + 1;
    };

    let mut recv_total = 0;
    i = 0;
    while i < 16 {
        let received = match vec.get(recv_ops, i) {
            Some(op) => match async_wait_string(op, 2000) {
                Ok(payload) => bytes.byte_len(payload),
                Err(_) => 0,
            },
            None => 0,
        };
        recv_total = recv_total + received;
        i = i + 1;
    };

    let mut send_ops: Vec[AsyncIntOp] = vec.new_vec();
    i = 0;
    while i < 16 {
        send_ops = match vec.get(servers, i) {
            Some(handle) => match async_tcp_send_submit(handle, bytes.from_string("q")) {
                Ok(op) => vec.push(send_ops, op),
                Err(_) => send_ops,
            },
            None => send_ops,
        };
        i = i + 1;
    };

    let mut ack_total = 0;
    i = 0;
    while i < 16 {
        let sent = match vec.get(send_ops, i) {
            Some(op) => match async_wait_int(op, 2000) {
                Ok(written) => written,
                Err(_) => 0,
            },
            None => 0,
        };
        ack_total = ack_total + sent;
        i = i + 1;
    };

    let mut echo_total = 0;
    i = 0;
    while i < 16 {
        let echoed = match vec.get(clients, i) {
            Some(handle) => match tcp_recv(handle, 1, 2000) {
                Ok(payload) => bytes.byte_len(payload),
                Err(_) => 0,
            },
            None => 0,
        };
        echo_total = echo_total + echoed;
        i = i + 1;
    };

    let shutdown_ok = match async_shutdown() {
        Ok(value) => bool_to_int(value),
        Err(_) => 0,
    };

    let mut close_count = match tcp_close(listener) {
        Ok(value) => bool_to_int(value),
        Err(_) => 0,
    };
    for stream in vec.append(clients, servers) {
        close_count = close_count + match tcp_close(stream) {
            Ok(value) => bool_to_int(value),
            Err(_) => 0,
        };
    };

    let score = accepted_ok +
        pressure_ok +
        (if sent_total == 16 { 1 } else { 0 }) +
        (if recv_total == 16 { 1 } else { 0 }) +
        (if ack_total == 16 { 1 } else { 0 }) +
        (if echo_total == 16 { 1 } else { 0 }) +
        shutdown_ok +
        (if close_count == 33 { 1 } else { 0 });
    if score == 8 {
        print_int(42);
    } else {
        print_int(score);
    };
    0
}
"#;

    let envs = [
        ("AIC_RT_LIMIT_NET_HANDLES", "64"),
        ("AIC_RT_LIMIT_NET_ASYNC_OPS", "64"),
        ("AIC_RT_LIMIT_NET_ASYNC_QUEUE", "32"),
        ("AIC_RT_LIMIT_NET_ASYNC_WORKERS", "4"),
    ];
    let (code, stdout, stderr) =
        compile_and_run_with_setup_and_args_and_input_and_env(src, &[], "", &envs, |_| {});
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[test]
fn exec_runtime_tls_async_lifecycle_sustained_churn_is_leak_free() {
    let backend_enabled = tls_backend_enabled_for_tests();
    let openssl_cli_available = openssl_cli_available_for_tests();
    if !(backend_enabled && openssl_cli_available) {
        return;
    }

    let src = r#"
import std.io;
import std.tls;
import std.env;

fn bool_to_int(value: Bool) -> Int {
    if value { 1 } else { 0 }
}

fn read_env_or(key: String, fallback: String) -> String effects { env } capabilities { env } {
    match env.get(key) {
        Ok(value) => value,
        Err(_) => fallback,
    }
}

fn none_string() -> Option[String] {
    None()
}

fn tls_code(err: TlsError) -> Int {
    match err {
        HandshakeFailed => 1,
        CertificateInvalid => 2,
        CertificateExpired => 3,
        HostnameMismatch => 4,
        ProtocolError => 5,
        ConnectionClosed => 6,
        Io => 7,
        Timeout => 8,
        Cancelled => 9,
        ServerNameMissing => 10,
    }
}

fn main() -> Int effects { io, env, net, concurrency } capabilities { io, env, net, concurrency } {
    let mut ok = 0;
    let mut i = 0;
    while i < 24 {
        let addr = read_env_or("AIC_TLS_ADDR", "127.0.0.1:65535");
        let cfg = TlsConfig {
            verify_server: false,
            ca_cert_pem: none_string(),
            client_cert_pem: none_string(),
            client_key_pem: none_string(),
            server_name: Some("localhost"),
        };

        let cycle_ok = match tls_connect_addr(addr, cfg, 5000) {
            Err(_) => 0,
            Ok(stream) => if true {
                let op = match tls_async_recv_submit(stream, 64, 60000) {
                    Ok(value) => value,
                    Err(_) => return 1,
                };
                let cancel_ok = match tls_async_cancel_string(op) {
                    Ok(value) => bool_to_int(value),
                    Err(_) => 0,
                };
                let wait_code = match tls_async_wait_string(op, 500) {
                    Ok(_) => 0,
                    Err(err) => tls_code(err),
                };
                let close_ok = match tls_close(stream) {
                    Ok(value) => bool_to_int(value),
                    Err(_) => 0,
                };
                if cancel_ok == 1 && wait_code == 9 && close_ok == 1 {
                    1
                } else {
                    0
                }
            } else {
                0
            },
        };

        ok = ok + cycle_ok;
        i = i + 1;
    };

    let shutdown_ok = match tls_async_shutdown() {
        Ok(value) => bool_to_int(value),
        Err(_) => 0,
    };

    if ok == 24 && shutdown_ok == 1 {
        print_int(42);
    } else {
        print_int(ok * 10 + shutdown_ok);
    };
    0
}
"#;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind tls churn listener");
    let port = listener.local_addr().expect("listener addr").port();
    drop(listener);

    let addr_env = format!("127.0.0.1:{port}");
    let envs = [
        ("AIC_TLS_ADDR", addr_env.as_str()),
        ("AIC_RT_LIMIT_TLS_HANDLES", "4"),
        ("AIC_RT_LIMIT_TLS_ASYNC_OPS", "4"),
        ("AIC_RT_LIMIT_NET_HANDLES", "8"),
    ];
    let (code, stdout, stderr) =
        compile_and_run_with_server_setup_and_args_and_input_and_env(src, &[], "", &envs, |root| {
            generate_local_tls_cert(root);
            let mut server = spawn_local_tls_server(root, port, true);
            wait_for_local_tls_server(port, &mut server);
            Some(server)
        });
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn exec_runtime_pool_churn_sustained_cycles_are_leak_free() {
    let src = r#"
import std.io;
import std.pool;
import std.concurrent;

struct FakeConn {
    id: Int,
    healthy: Bool,
}

fn wait_ms(ms: Int) -> () effects { concurrency } capabilities { concurrency } {
    match spawn_task(1, ms) {
        Ok(task) => if true {
            let _joined = join_task(task);
            ()
        } else {
            ()
        },
        Err(_) => (),
    }
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let created: AtomicInt = atomic_int(0);
    let create_cb: Fn() -> Result[FakeConn, PoolError] effects { concurrency } = || -> Result[FakeConn, PoolError] {
        let prior = atomic_add(created, 1);
        Ok(FakeConn {
            id: prior + 1,
            healthy: true,
        })
    };
    let check_cb: Fn(FakeConn) -> Bool = |conn: FakeConn| -> Bool { conn.healthy };
    let destroy_cb: Fn(FakeConn) -> () = |conn: FakeConn| -> () { () };

    let pool_result: Result[Pool[FakeConn], PoolError] = new_pool(
        PoolConfig {
            min_size: 1,
            max_size: 2,
            acquire_timeout_ms: 5000,
            idle_timeout_ms: 0,
            max_lifetime_ms: 0,
            health_check_ms: 0,
        },
        create_cb,
        check_cb,
        destroy_cb,
    );
    let pool: Pool[FakeConn] = match pool_result {
        Ok(p) => p,
        Err(_) => return 1,
    };

    let mut release_ok = 0;
    let mut i = 0;
    while i < 100 {
        let released = match acquire(pool) {
            Ok(conn) => if true {
                release(conn);
                1
            } else {
                0
            },
            Err(_) => 0,
        };
        release_ok = release_ok + released;
        i = i + 1;
    };

    let stats = pool_stats(pool);
    close_pool(pool);

    if release_ok == 100 && stats.in_use == 0 && stats.total <= 2 {
        print_int(42);
    } else {
        print_int(release_ok * 10 + stats.total);
    };
    0
}
"#;

    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[test]
fn exec_frontend_accepts_int128_uint128_boundary_literals() {
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("int128_frontend_ok.aic");
    let source = r#"
fn main() -> Int {
    let signed_min: Int128 = -170141183460469231731687303715884105728i128;
    let unsigned_max: UInt128 = 340282366920938463463374607431768211455u128;
    let signed_step: Int128 = signed_min + 1i128;
    let unsigned_step: UInt128 = unsigned_max - 1u128;
    if signed_step < 0i128 && unsigned_step > 0u128 {
        0
    } else {
        1
    }
}
"#;
    fs::write(&src, source).expect("write source");
    let front = run_frontend(&src).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diagnostics: {:#?}",
        front.diagnostics
    );
}

#[test]
fn exec_frontend_reports_int128_uint128_range_failures() {
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("int128_frontend_fail.aic");
    let source = r#"
fn main() -> Int {
    let bad_signed: Int128 = 170141183460469231731687303715884105728i128;
    let bad_unsigned_neg: UInt128 = -1u128;
    if bad_signed == 0i128 || bad_unsigned_neg == 0u128 {
        1
    } else {
        0
    }
}
"#;
    fs::write(&src, source).expect("write source");
    let front = run_frontend(&src).expect("frontend");
    assert!(
        has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    assert!(
        front
            .diagnostics
            .iter()
            .any(|d| d.code == "E1204" && d.message.contains("Int128")),
        "diagnostics={:#?}",
        front.diagnostics
    );
    assert!(
        front
            .diagnostics
            .iter()
            .any(|d| d.code == "E1204" && d.message.contains("UInt128")),
        "diagnostics={:#?}",
        front.diagnostics
    );
}

#[test]
fn exec_integer_literals_above_int64_max_print_their_exact_values() {
    // #516: `UInt64` / `USize` maximum and `Int64` minimum literals, in every
    // position a literal takes its type from: annotations, suffixes, consts,
    // field defaults, arguments, returns, patterns and contracts.
    let source = r#"
import std.io;

const U64_MAX: UInt64 = 18446744073709551615;
const INT_MIN: Int = -9223372036854775808;

struct Limits {
    top: USize = 18446744073709551615,
    low: Int64 = -9223372036854775808i64,
}

fn usize_max() -> USize {
    18446744073709551615
}

fn classify(x: UInt64) -> Int {
    match x {
        18446744073709551615 => 2,
        9223372036854775808..=18446744073709551614 => 1,
        _ => 0,
    }
}

fn is_min(x: Int) -> Bool {
    match x {
        -9223372036854775808 => true,
        _ => false,
    }
}

fn halve(x: UInt64) -> UInt64 requires x >= 9223372036854775808 {
    x / 2
}

fn main() -> Int effects { io } capabilities { io } {
    let a: UInt64 = 18446744073709551615u64;
    let b: USize = 9223372036854775808;
    let c: UInt = 0xFFFF_FFFF_FFFF_FFFF;
    let d = -9223372036854775808i64;
    let e: Int = -9223372036854775808;
    let wide: UInt128 = 340282366920938463463374607431768211455;
    let narrow: Int128 = -170141183460469231731687303715884105728;
    let limits = Limits {};
    let top = limits.top;
    let low = limits.low;
    println_str(f"{a} {b} {c}");
    println_str(f"{d} {e}");
    println_str(f"{U64_MAX} {INT_MIN} {top} {low} {usize_max()}");
    println_str(f"{wide} {narrow}");
    let below: UInt64 = 18446744073709551615 - 1;
    let wrapped: UInt64 = 18446744073709551615u64.wrapping_add(1);
    let half = halve(18446744073709551615);
    println_str(f"{below} {wrapped} {half}");
    let kinds = classify(18446744073709551615) * 100 + classify(9223372036854775808) * 10 + classify(7);
    let mins = if is_min(-9223372036854775808) && !is_min(-9223372036854775807) { 1 } else { 0 };
    println_str(f"{kinds} {mins}");
    let wider: UInt128 = 18446744073709551615;
    println_str(f"{wider + 1}");
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(source);
    assert_eq!(code, 0, "stdout={stdout}\nstderr={stderr}");
    assert_eq!(
        stdout,
        "18446744073709551615 9223372036854775808 18446744073709551615\n\
         -9223372036854775808 -9223372036854775808\n\
         18446744073709551615 -9223372036854775808 18446744073709551615 -9223372036854775808 18446744073709551615\n\
         340282366920938463463374607431768211455 -170141183460469231731687303715884105728\n\
         18446744073709551614 0 9223372036854775807\n\
         210 1\n\
         18446744073709551616\n"
    );
}

#[test]
fn exec_contract_with_literal_above_int64_max_is_checked_at_run_time() {
    // The verifier reasons in `Int`, so a clause with a wider literal stays a
    // run-time check, and that check compares the exact unsigned value.
    let source = r#"
fn halve(x: UInt64) -> UInt64 requires x >= 9223372036854775808 {
    x / 2
}

fn halve_any(x: UInt64) -> UInt64 { halve(x) }

fn main() -> Int {
    let h = halve_any(9223372036854775807);
    0
}
"#;
    let (code, _stdout, stderr) = compile_and_run(source);
    assert_ne!(code, 0, "stderr={stderr}");
    assert!(
        stderr.contains("contract_violation{kind:requires,owner:halve}"),
        "stderr={stderr}"
    );
}

#[test]
fn exec_size_integer_family_runtime_and_uint_alias_behavior() {
    let src = r#"
import std.io;

fn main() -> Int effects { io } capabilities { io  } {
    let signed: ISize = -5;
    let signed_abs: ISize = 5;
    let zero: ISize = 0;
    let unsigned: USize = 47u64;
    let alias_unsigned: UInt = unsigned;
    let one: USize = 1;
    let expected_sum: USize = 48;
    let sum: USize = alias_unsigned + one;

    if signed + signed_abs == zero && sum == expected_sum {
        print_int(42);
    } else {
        print_int(0);
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n", "stderr={stderr}");
}

#[test]
fn exec_frontend_rejects_size_integer_sign_change_and_kind_mismatch() {
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("size_integer_frontend_fail.aic");
    let source = r#"
fn sample(a: USize, b: Int) -> Int {
    let _bad_to_int: Int = a;
    let _bad_to_usize: USize = b;
    let _bad_op = a + b;
    0
}
"#;
    fs::write(&src, source).expect("write source");
    let front = run_frontend(&src).expect("frontend");
    assert!(
        has_errors(&front.diagnostics),
        "diagnostics={:#?}",
        front.diagnostics
    );
    assert!(
        front.diagnostics.iter().any(|d| d.code == "E1204"),
        "diagnostics={:#?}",
        front.diagnostics
    );
    assert!(
        front.diagnostics.iter().any(|d| d.code == "E1230"),
        "diagnostics={:#?}",
        front.diagnostics
    );
}

#[test]
fn exec_place_assignment_to_fields_tuples_and_vec_elements() {
    let src = r#"
import std.io;
import std.vec;

struct Inner { b: Int, tag: String }
struct Outer { a: Inner, n: Int, pair: (Int, Bool) }
struct Item { qty: Int }

fn main() -> Int effects { io } capabilities { io } {
    let mut o = Outer { a: Inner { b: 1, tag: "x" }, n: 2, pair: (3, false) };
    o.n = 20;
    o.a.b = 10;
    o.a.tag = "y";
    o.pair.0 = 30;
    o.pair.1 = true;
    print_int(o.n + o.a.b + o.pair.0);
    print_str(o.a.tag);
    print_int(if o.pair.1 { 1 } else { 0 });

    let mut t = (1, (2, 3));
    t.1.0 = 7;
    t.0 = 5;
    print_int(t.0 + t.1.0 + t.1.1);

    let mut v: Vec[Int] = vec.new_vec();
    v = vec.push(v, 1);
    v = vec.push(v, 2);
    let copy = vec.slice(v, 0, 2);
    let i = 1;
    v[i] = 9;
    v[i - 1] = v_first(v) + 4;
    print_int(v_at(v, 0) * 100 + v_at(v, 1));
    print_int(v_at(copy, 1));

    let mut items: Vec[Item] = vec.new_vec();
    items = vec.push(items, Item { qty: 1 });
    items = vec.push(items, Item { qty: 2 });
    items[1].qty = 40;
    o.a.b |= 5;
    print_int(item_qty(items, 0) + item_qty(items, 1));
    print_int(o.a.b);
    0
}

fn v_at(v: Vec[Int], i: Int) -> Int {
    match vec.get(v, i) { Some(x) => x, None => -1 }
}

fn v_first(v: Vec[Int]) -> Int {
    v_at(v, 0)
}

fn item_qty(items: Vec[Item], i: Int) -> Int {
    match vec.get(items, i) { Some(item) => item.qty, None => -1 }
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "60\ny1\n15\n509\n2\n41\n15\n");
}

#[test]
fn exec_mutable_self_methods_update_the_callers_value() {
    let src = r#"
import std.io;

struct Counter { n: Int, hits: Int }
struct Pair { left: Counter, right: Counter }

impl Counter {
    fn bump(&mut self, by: Int) -> Int {
        self.n = self.n + by;
        self.hits = self.hits + 1;
        self.n
    }
    fn reset(&mut self) -> () {
        self = Counter { n: 0, hits: self.hits };
    }
    fn twice(&mut self) -> () {
        self.bump(1);
        self.bump(1);
    }
    fn get(self) -> Int { self.n }
}

trait Tick[T] { fn tick(&mut self) -> Int; }
impl Tick[Counter] {
    fn tick(&mut self) -> Int { self.bump(10) }
}

fn make() -> Counter { Counter { n: 500, hits: 0 } }

fn main() -> Int effects { io } capabilities { io } {
    let mut c = Counter { n: 1, hits: 0 };
    print_int(c.bump(5));
    print_int(c.n);
    c.twice();
    print_int(c.n);
    let mut p = Pair { left: Counter { n: 0, hits: 0 }, right: Counter { n: 100, hits: 0 } };
    p.right.bump(1);
    p.left.twice();
    print_int(p.left.n + p.right.n);
    c.reset();
    print_int(c.n * 1000 + c.hits);
    c.tick();
    print_int(c.get());
    print_int(make().bump(1));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "6\n6\n8\n103\n3\n10\n501\n");
}

#[test]
fn exec_place_assignment_in_async_functions() {
    let src = r#"
import std.io;
import std.vec;

struct C { n: Int }
impl C {
    fn bump(&mut self) -> Int {
        self.n = self.n + 1;
        self.n
    }
}

async fn work(x: Int) -> Int {
    let mut c = C { n: x };
    c.n = c.n * 2;
    c.bump();
    let mut v: Vec[Int] = vec.new_vec();
    v = vec.push(v, 0);
    let i = 0;
    v[i] = c.n;
    match vec.get(v, 0) { Some(y) => y, None => -1 }
}

async fn main() -> Int effects { io } capabilities { io } {
    print_int(await work(20));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "41\n");
}

#[test]
fn exec_field_assignment_rechecks_struct_invariants() {
    let src = r#"
import std.io;

struct Range { lo: Int, hi: Int } invariant lo <= hi
struct Holder { r: Range, label: Int }

impl Range {
    fn widen(&mut self, by: Int) -> () {
        self.lo = self.lo - by;
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let mut h = Holder { r: Range { lo: 1, hi: 5 }, label: 0 };
    h.r.hi = 3;
    h.label = 7;
    h.r.widen(1);
    print_int(h.r.lo * 10 + h.r.hi);
    h.r.lo = 9;
    print_int(h.r.lo);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0);
    assert_eq!(stdout, "3\n", "stderr={stderr}");
    assert!(
        stderr.contains("contract_violation{kind:invariant,owner:Range}"),
        "assigning a field that breaks the invariant must panic: {stderr}"
    );
}

#[test]
fn exec_mutable_self_calls_recheck_the_invariants_around_the_receiver() {
    let src = r#"
import std.io;
import std.string;
import std.vec;

struct Part { n: Int }
impl Part {
    fn set(&mut self, n: Int) -> Int { let old = self.n; self.n = n; old }
}
struct Whole { name: String, part: Part } invariant self.part.n > 0 && string.len(self.name) == 5

fn main() -> Int effects { io } capabilities { io } {
    let mut w = Whole { name: f"name{1}", part: Part { n: 1 } };
    // The last use of `w.name` before the call: the invariant reads it.
    let names = [w.name];
    print_int(w.part.set(7));
    print_int(w.part.n);
    println_str(names[0]);
    print_int(w.part.set(0 - 5));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0);
    assert_eq!(stdout, "1\n7\nname1\n", "stderr={stderr}");
    assert!(
        stderr.contains("contract_violation{kind:invariant,owner:Whole}"),
        "a method that breaks the invariant around its receiver must panic: {stderr}"
    );
}

#[test]
fn exec_vec_index_assignment_out_of_bounds_panics() {
    let src = r#"
import std.io;
import std.vec;

struct P { x: Int }

fn main() -> Int effects { io } capabilities { io } {
    let mut v: Vec[P] = vec.new_vec();
    v = vec.push(v, P { x: 1 });
    v[0].x = 2;
    print_int(vec_len(v));
    let i = 3;
    v[i].x = 5;
    print_int(0);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0);
    assert_eq!(stdout, "1\n", "stderr={stderr}");
    assert!(
        stderr.contains("index_out_of_bounds{op:assign,type:Vec}"),
        "stderr={stderr}"
    );
}

#[test]
fn exec_compound_assignment_on_locals_places_and_vec_elements() {
    let src = r#"
import std.io;
import std.vec;

struct Stats { total: Int, ratio: Float64, small: (Int, UInt8) }
struct Item { qty: Int }

fn at(v: Vec[Int], i: Int) -> Int {
    match vec.get(v, i) { Some(x) => x, None => -1 }
}

fn qty(items: Vec[Item], i: Int) -> Int {
    match vec.get(items, i) { Some(item) => item.qty, None => -1 }
}

fn next_index(n: Int) -> Int effects { io } capabilities { io } {
    print_int(n);
    n
}

fn main() -> Int effects { io } capabilities { io } {
    let mut a = 10;
    a += 5;
    a -= 3;
    a *= 4;
    a /= 6;
    a %= 5;
    a <<= 2;
    a |= 1;
    print_int(a);

    let mut s = Stats { total: 7, ratio: 1.5, small: (2, 250u8) };
    s.total += 3;
    s.ratio *= 2.0;
    s.small.0 -= 1;
    s.small.1 += 5u8;
    print_int(s.total + s.small.0);
    print_int(if s.ratio == 3.0 { 1 } else { 0 });
    print_int(if s.small.1 == 255u8 { 1 } else { 0 });

    let mut v: Vec[Int] = vec.new_vec();
    v = vec.push(v, 4);
    v = vec.push(v, 9);
    v[1] *= 3;
    // The index is evaluated once.
    v[next_index(0)] += 10;
    print_int(at(v, 0) * 100 + at(v, 1));

    let mut items: Vec[Item] = vec.new_vec();
    items = vec.push(items, Item { qty: 5 });
    items[0].qty -= 2;
    print_int(qty(items, 0));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "13\n11\n1\n1\n0\n1427\n3\n");
}

#[test]
fn exec_compound_division_by_zero_panics() {
    let src = r#"
import std.io;

struct Acc { n: Int }

fn zero() -> Int { 0 }

fn main() -> Int effects { io } capabilities { io } {
    let mut acc = Acc { n: 10 };
    acc.n /= 2;
    print_int(acc.n);
    acc.n /= zero();
    print_int(acc.n);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0);
    assert_eq!(stdout, "5\n", "stderr={stderr}");
    assert!(stderr.contains("AICore panic"), "stderr={stderr}");
}

#[test]
fn exec_compound_assignment_through_mutable_self() {
    let src = r#"
import std.io;

struct Meter { reading: Int, peaks: (Int, Int) }

impl Meter {
    fn add(&mut self, amount: Int) -> () {
        self.reading += amount;
        self.peaks.0 += 1;
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let mut m = Meter { reading: 30, peaks: (0, 0) };
    m.add(10);
    m.add(1);
    m.reading += 1;
    print_int(m.reading);
    print_int(m.peaks.0);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n2\n");
}

#[test]
fn exec_block_expressions_and_if_without_else() {
    let src = r#"
import std.io;

fn classify(n: Int) -> Int {
    let label = match n {
        0 => {
            let base = 100;
            base + 1
        }
        1 => {
            if n > 0 {
                return 7;
            }
            0
        }
        _ => {
            let doubled = n * 2;
            doubled
        },
    };
    label
}

fn main() -> Int effects { io } capabilities { io } {
    let x = {
        let a = 20;
        let b = { let c = 1; c + a };
        a + b
    };
    print_int(x);
    let mut hits = 0;
    if x > 40 {
        hits = hits + 1;
    }
    if x > 100 {
        hits = hits + 10;
    }
    print_int(hits);
    {
        let shadow = 5;
        hits = hits + shadow;
    }
    print_int(hits);
    print_int(classify(0));
    print_int(classify(1));
    print_int(classify(4));
    let mut i = 0;
    while i < 3 {
        i = i + 1;
    }
    print_int(i);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "41\n1\n6\n101\n7\n8\n3\n");
}

#[test]
fn exec_bare_and_qualified_unit_variants() {
    let src = r#"
import std.io;

enum Light { Red, Yellow, Green }
enum Signal { Red, Wave(Int) }

fn next(l: Light) -> Light {
    match l {
        Light::Red => Light::Green,
        Green => Yellow,
        Light::Yellow => Red,
    }
}

fn code(l: Light) -> Int {
    match l { Red => 1, Yellow => 2, Green => 3 }
}

fn signal(s: Signal) -> Int {
    match s { Signal::Red => 100, Signal::Wave(n) => n }
}

fn first(v: Option[Int]) -> Int {
    match v { Option::Some(x) => x, None => -1 }
}

fn main() -> Int effects { io } capabilities { io } {
    let start: Light = Red;
    print_int(code(start) * 100 + code(next(start)) * 10 + code(next(next(start))));
    print_int(signal(Signal::Red) + signal(Signal::Wave(5)));
    let empty: Option[Int] = None;
    let legacy: Option[Int] = None();
    let qualified: Option[Int] = Option::None;
    print_int(first(empty) + first(legacy) + first(qualified) + first(Option::Some(10)));
    let r: Result[Int, Int] = Result::Err(4);
    print_int(match r { Result::Ok(v) => v, Result::Err(e) => e * 10 });
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "132\n105\n7\n40\n");
}

#[test]
fn exec_if_let_while_let_let_else_and_struct_destructuring() {
    let src = r#"
import std.io;
import std.vec;

struct Point { x: Int, y: Int }
struct Segment { from: Point, to: Point }

fn length(s: Segment) -> Int {
    let Segment { from: Point { x: x1, y: y1 }, to } = s;
    let Point { x: x2, y: y2 } = to;
    (x2 - x1) + (y2 - y1)
}

fn at_or(v: Vec[Int], i: Int, fallback: Int) -> Int {
    let Some(value) = vec.get(v, i) else {
        return fallback;
    };
    value
}

fn describe(o: Option[Int]) -> Int {
    if let Some(n) = o {
        n * 10
    } else if let None = o {
        -1
    } else {
        0
    }
}

fn main() -> Int effects { io } capabilities { io } {
    print_int(length(Segment { from: Point { x: 1, y: 2 }, to: Point { x: 4, y: 8 } }));
    let mut v: Vec[Int] = vec.new_vec();
    v = vec.push(v, 5);
    v = vec.push(v, 6);
    v = vec.push(v, 7);
    print_int(at_or(v, 1, 0) + at_or(v, 9, 100));
    print_int(describe(Some(4)) + describe(None));
    let mut i = 0;
    let mut sum = 0;
    while let Some(item) = vec.get(v, i) {
        i += 1;
        if item == 6 {
            continue;
        }
        sum += item;
    }
    print_int(sum);
    let (first, Some(second)) = (2, vec.get(v, 2)) else {
        return 1;
    };
    print_int(first * second);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "9\n106\n39\n12\n14\n");
}

#[test]
fn exec_option_result_combinators_and_option_try() {
    let src = r#"
import std.io;
import std.option;
import std.result;

fn add_first_two(a: Option[Int], b: Option[Int]) -> Option[Int] {
    let x = a?;
    let y = b?;
    Some(x + y)
}

fn flag(b: Bool) -> Int { if b { 1 } else { 0 } }

fn main() -> Int effects { io } capabilities { io } {
    let some: Option[Int] = Some(4);
    let none: Option[Int] = None;
    print_int(flag(some.is_some()) * 10 + flag(none.is_none()));
    print_int(none.unwrap_or_else(|| -> Int { 7 }) + some.unwrap_or_else(|| -> Int { 0 }));
    print_int(some.map_or(0, |n: Int| -> Int { n * 3 }) + none.map_or(5, |n: Int| -> Int { n }));
    let r1: Result[Int, String] = some.ok_or("missing");
    let r2: Result[Int, String] = none.ok_or_else(|| -> String { "gone" });
    print_int(r1.unwrap_or(0) + r2.unwrap_or(100));
    print_int(none.or(Some(9)).unwrap_or(0) + some.or_else(|| -> Option[Int] { Some(1) }).unwrap_or(0));
    print_int(some.filter(|n: Int| -> Bool { n % 2 == 0 }).unwrap_or(-1) + some.filter(|n: Int| -> Bool { n > 10 }).unwrap_or(-1));
    print_int(match some.zip(Some(true)) { Some((n, b)) => n + flag(b), None => -1 } + match some.zip(none) { Some(_) => 100, None => 0 });
    print_int(match add_first_two(Some(20), Some(22)) { Some(v) => v, None => -1 });
    print_int(match add_first_two(Some(20), None) { Some(v) => v, None => -1 });
    let ok: Result[Int, String] = Ok(6);
    let bad: Result[Int, String] = Err("boom");
    print_int(flag(ok.is_ok()) * 10 + flag(bad.is_err()));
    print_int(ok.ok().unwrap_or(0) + bad.ok().unwrap_or(1));
    print_int(match bad.err() { Some(_) => 1, None => 0 } + match ok.err() { Some(_) => 10, None => 0 });
    let coded: Result[Int, Int] = bad.map_err(|e: String| -> Int { 404 });
    print_int(match coded { Ok(v) => v, Err(code) => code });
    print_int(ok.map_or(0, |v: Int| -> Int { v + 1 }) + bad.map_or(50, |v: Int| -> Int { v }));
    print_int(bad.unwrap_or_else(|e: String| -> Int { 8 }));
    let retried: Result[Int, Int] = bad.or_else(|e: String| -> Result[Int, Int] { Ok(11) });
    print_int(retried.unwrap_or(0));
    let pick = |o: Option[Int]| -> Option[Int] { let v = o?; Some(v * 2) };
    print_int(pick(Some(21)).unwrap_or(0) + pick(None).unwrap_or(0));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "11\n11\n17\n104\n13\n3\n5\n42\n-1\n11\n7\n1\n404\n57\n8\n11\n42\n"
    );
}

#[test]
fn exec_multi_field_and_struct_like_variants() {
    let src = r#"
import std.io;
import std.json;

enum Shape {
    Circle(Int),
    Rect(Int, Int),
    Move { x: Int, y: Int },
    Empty,
}

enum Tree[T] {
    Leaf(T),
    Node { left: T, right: T, weight: Int },
}

fn area(s: Shape) -> Int {
    match s {
        Circle(r) => r * r * 3,
        Shape::Rect(w, 1) => w,
        Shape::Rect(w, h) => w * h,
        Move { x: 0, y } => y,
        Shape::Move { x, .. } => x * 100,
        Empty => 0,
    }
}

fn weigh(t: Tree[Int]) -> Int {
    match t {
        Tree::Leaf(v) => v,
        Tree::Node { left, right, weight } => (left + right) * weight,
    }
}

fn main() -> Int effects { io } capabilities { io } {
    print_int(area(Shape::Rect(2, 3)) + area(Shape::Rect(9, 1)));
    print_int(area(Move { x: 0, y: 7 }) + area(Shape::Move { y: 1, x: 2 }));
    print_int(area(Circle(1)) + area(Empty));
    print_int(weigh(Tree::Leaf(5)) + weigh(Tree::Node { left: 1, right: 2, weight: 10 }));
    let nested = Some(Shape::Rect(4, 4));
    print_int(match nested { Some(Shape::Rect(a, b)) => a + b, Some(_) => 0, None => -1 });
    let encoded = match json.encode(Shape::Move { x: 3, y: 4 }) {
        Ok(value) => value,
        Err(_) => json.encode_null(),
    };
    let marker: Option[Shape] = None;
    print_int(match json.decode_with(encoded, marker) {
        Ok(Move { x, y }) => x * 10 + y,
        Ok(_) => -2,
        Err(_) => -1,
    });
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "15\n207\n3\n35\n8\n34\n");
}

#[test]
fn exec_index_expressions_list_literals_and_std_methods() {
    let src = r#"
import std.io;
import std.vec;
import std.map;
import std.string;
import std.bytes;

fn total(v: Vec[Int]) -> Int {
    let mut sum = 0;
    let mut i = 0;
    while i < v.len() {
        sum += v[i];
        i += 1;
    }
    sum
}

fn main() -> Int effects { io } capabilities { io } {
    let v = [10, 20, 30];
    print_int(v[0] + v[2]);
    print_int(total(v.push(40)));
    let grid = [[1, 2], [3, 4]];
    print_int(grid[1][0] * 10 + grid[0][1]);
    let empty: Vec[Int] = [];
    print_int(empty.len());
    print_int(if v.contains(20) { 1 } else { 0 });
    let mut ages: Map[String, Int] = map.new_map();
    ages = map.insert(ages, "ada", 36);
    print_int(ages["ada"]);
    let word = "héllo";
    print_str(word[1]);
    print_str("\n");
    let raw = bytes.from_string("AB");
    let first: UInt8 = raw[1];
    print_int(if first == 66u8 { 1 } else { 0 });
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "40\n100\n32\n0\n1\n36\né\n1\n");
}

#[test]
fn exec_index_out_of_bounds_and_missing_key_panic() {
    for (body, expected_stdout) in [
        ("let v = [1, 2]; print_int(v[1]); let i = 2; print_int(v[i]);", "2\n"),
        ("let mut m: Map[String, Int] = map.new_map(); m = map.insert(m, \"a\", 1); print_int(m[\"a\"]); print_int(m[\"b\"]);", "1\n"),
    ] {
        let src = format!(
            "import std.io;\nimport std.vec;\nimport std.map;\nfn main() -> Int effects {{ io }} capabilities {{ io }} {{\n    {body}\n    0\n}}\n"
        );
        let (code, stdout, stderr) = compile_and_run(&src);
        assert_ne!(code, 0, "{body}");
        assert_eq!(stdout, expected_stdout, "{body}: stderr={stderr}");
        assert!(stderr.contains("index_out_of_bounds{op:index}"), "{body}: {stderr}");
    }
}

/// Integer types for the conversion matrix: (type, method suffix, signed, bits).
const CONVERSION_INT_TYPES: [(&str, &str, bool, u32); 12] = [
    ("Int8", "i8", true, 8),
    ("Int16", "i16", true, 16),
    ("Int32", "i32", true, 32),
    ("Int64", "i64", true, 64),
    ("Int128", "i128", true, 128),
    ("Int", "int", true, 64),
    ("UInt8", "u8", false, 8),
    ("UInt16", "u16", false, 16),
    ("UInt32", "u32", false, 32),
    ("UInt64", "u64", false, 64),
    ("UInt128", "u128", false, 128),
    ("USize", "usize", false, 64),
];

/// An integer value as sign and magnitude, wide enough for every Int128
/// and UInt128 value.
#[derive(Clone, Copy, PartialEq, Eq)]
struct ConvValue {
    neg: bool,
    mag: u128,
}

impl ConvValue {
    fn small(v: i64) -> Self {
        ConvValue {
            neg: v < 0,
            mag: u128::from(v.unsigned_abs()),
        }
    }

    fn type_max(signed: bool, bits: u32) -> Self {
        let mag = match (signed, bits) {
            (false, 128) => u128::MAX,
            (false, b) => (1u128 << b) - 1,
            (true, b) => (1u128 << (b - 1)) - 1,
        };
        ConvValue { neg: false, mag }
    }

    fn type_min(signed: bool, bits: u32) -> Self {
        if signed {
            ConvValue {
                neg: true,
                mag: 1u128 << (bits - 1),
            }
        } else {
            ConvValue { neg: false, mag: 0 }
        }
    }

    fn fits(self, signed: bool, bits: u32) -> bool {
        if self.neg {
            signed && self.mag <= Self::type_min(signed, bits).mag
        } else {
            self.mag <= Self::type_max(signed, bits).mag
        }
    }

    fn saturate(self, signed: bool, bits: u32) -> Self {
        if self.fits(signed, bits) {
            self
        } else if self.neg {
            Self::type_min(signed, bits)
        } else {
            Self::type_max(signed, bits)
        }
    }

    /// Two's complement truncation to `bits`, read back as `signed`.
    fn wrap(self, signed: bool, bits: u32) -> Self {
        let mask = if bits == 128 {
            u128::MAX
        } else {
            (1u128 << bits) - 1
        };
        let repr = if self.neg {
            self.mag.wrapping_neg()
        } else {
            self.mag
        } & mask;
        if signed && repr >> (bits - 1) & 1 == 1 {
            ConvValue {
                neg: true,
                mag: repr.wrapping_neg() & mask,
            }
        } else {
            ConvValue {
                neg: false,
                mag: repr,
            }
        }
    }

    /// An AICore expression of type `ty` with this value. Literals hold
    /// 64-bit values, so larger magnitudes are built from base-2^32 digits.
    fn expr(self, ty: &str) -> String {
        if self.mag <= i64::MAX as u128 {
            return format!("({}{})", if self.neg { "-" } else { "" }, self.mag);
        }
        if self.neg && self.mag == i64::MAX as u128 + 1 {
            return format!("((-{}) - 1)", i64::MAX);
        }
        let suffix = match ty {
            "UInt64" | "USize" => "u64",
            "UInt128" => "u128",
            "Int128" => "i128",
            other => panic!("unexpected wide value for {other}"),
        };
        let digits_of = |mut v: u128| {
            let mut digits = Vec::new();
            while v > 0 {
                digits.push(v & 0xffff_ffff);
                v >>= 32;
            }
            digits
        };
        let build = |v: u128| {
            let digits = digits_of(v);
            let mut out = format!("{}{suffix}", digits[digits.len() - 1]);
            for d in digits.iter().rev().skip(1) {
                out = format!("({out} * 4294967296{suffix} + {d}{suffix})");
            }
            out
        };
        if ty == "USize" {
            // `USize` has no literal suffix; widen from UInt64.
            return format!("({} as USize)", build(self.mag));
        }
        if self.neg {
            // `-(2^127)` has no positive counterpart: subtract one last.
            format!("((0{suffix} - {}) - 1{suffix})", build(self.mag - 1))
        } else {
            format!("({})", build(self.mag))
        }
    }
}

#[test]
fn exec_integer_conversions_match_two_complement_semantics() {
    let mut src = String::from("import std.io;\n\n");
    for (ty, suffix, _, _) in CONVERSION_INT_TYPES {
        src.push_str(&format!(
            "fn ck_{suffix}(got: {ty}, want: {ty}, id: Int) -> () effects {{ io }} capabilities {{ io }} {{\n    if got != want {{ print_int(id); }}\n}}\n\n\
             fn cko_{suffix}(got: Option[{ty}], some: Bool, want: {ty}, id: Int) -> () effects {{ io }} capabilities {{ io }} {{\n    match got {{\n        Some(v) => if !some || v != want {{ print_int(id); }},\n        None => if some {{ print_int(id); }},\n    }}\n}}\n\n"
        ));
    }
    let mut cases = 0usize;
    let mut fns = Vec::new();
    for (src_ty, src_suffix, src_signed, src_bits) in CONVERSION_INT_TYPES {
        let mut values = vec![
            ConvValue::type_min(src_signed, src_bits),
            ConvValue::small(-1),
            ConvValue::small(0),
            ConvValue::small(1),
            ConvValue::small(300),
            ConvValue::small(-300),
            ConvValue::type_max(src_signed, src_bits),
        ];
        values.retain(|v| v.fits(src_signed, src_bits));
        values.dedup();
        let fn_name = format!("from_{src_suffix}");
        let mut body = String::new();
        for value in values {
            body.push_str(&format!("    let v: {src_ty} = {};\n", value.expr(src_ty)));
            for (ty, suffix, signed, bits) in CONVERSION_INT_TYPES {
                let wrapped = value.wrap(signed, bits);
                let saturated = value.saturate(signed, bits);
                let fits = value.fits(signed, bits);
                cases += 1;
                body.push_str(&format!(
                    "    ck_{suffix}(v.wrapping_to_{suffix}(), {}, {cases});\n",
                    wrapped.expr(ty)
                ));
                cases += 1;
                body.push_str(&format!(
                    "    ck_{suffix}(v.saturating_to_{suffix}(), {}, {cases});\n",
                    saturated.expr(ty)
                ));
                cases += 1;
                body.push_str(&format!(
                    "    cko_{suffix}(v.checked_to_{suffix}(), {fits}, {}, {cases});\n",
                    if fits {
                        value.expr(ty)
                    } else {
                        "0".to_string()
                    }
                ));
                // `as` is accepted exactly when no value of the source type changes.
                let exact = ConvValue::type_min(src_signed, src_bits).fits(signed, bits)
                    && ConvValue::type_max(src_signed, src_bits).fits(signed, bits);
                if exact {
                    cases += 1;
                    body.push_str(&format!(
                        "    ck_{suffix}(v as {ty}, {}, {cases});\n",
                        value.expr(ty)
                    ));
                }
            }
        }
        src.push_str(&format!(
            "fn {fn_name}() -> () effects {{ io }} capabilities {{ io }} {{\n{body}}}\n\n"
        ));
        fns.push(fn_name);
    }
    src.push_str("fn main() -> Int effects { io } capabilities { io } {\n");
    for name in &fns {
        src.push_str(&format!("    {name}();\n"));
    }
    src.push_str("    print_str(\"done\");\n    0\n}\n");
    assert!(cases > 1500, "matrix too small: {cases}");
    let (code, stdout, stderr) = compile_and_run(&src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout, "done",
        "failing case ids (see generated source):\n{stdout}"
    );
}

/// An AICore Float64 expression with exactly this value.
fn conv_f64_expr(x: f64) -> String {
    if x.is_nan() {
        "f64_nan()".to_string()
    } else if x.is_infinite() {
        if x > 0.0 {
            "f64_inf()"
        } else {
            "(0.0 - f64_inf())"
        }
        .to_string()
    } else {
        let text = format!("{:e}", x.abs());
        let (mantissa, exponent) = text.split_once('e').expect("exponent");
        let mantissa = if mantissa.contains('.') {
            mantissa.to_string()
        } else {
            format!("{mantissa}.0")
        };
        format!(
            "({}{mantissa}e{exponent})",
            if x < 0.0 { "0.0 - " } else { "" }
        )
    }
}

fn conv_f32_expr(x: f32) -> String {
    format!("{}.to_f32()", conv_f64_expr(f64::from(x)))
}

/// Saturating and checked float-to-integer results: truncation toward
/// zero, NaN saturates to 0 and is `None` when checked.
fn conv_float_to_int(x: f64, signed: bool, bits: u32) -> (ConvValue, Option<ConvValue>) {
    if x.is_nan() {
        return (ConvValue::small(0), None);
    }
    let t = x.trunc();
    let lower = if signed {
        -(2f64.powi(bits as i32 - 1))
    } else {
        0.0
    };
    let upper = if signed {
        2f64.powi(bits as i32 - 1)
    } else {
        2f64.powi(bits as i32)
    };
    if t < lower {
        (ConvValue::type_min(signed, bits), None)
    } else if t >= upper {
        (ConvValue::type_max(signed, bits), None)
    } else {
        let value = ConvValue {
            neg: t < 0.0,
            mag: t.abs() as u128,
        };
        (value, Some(value))
    }
}

fn conv_int_to_f64(v: ConvValue) -> f64 {
    if v.neg {
        -(v.mag as f64)
    } else {
        v.mag as f64
    }
}

fn conv_int_to_f32(v: ConvValue) -> f32 {
    if v.neg {
        -(v.mag as f32)
    } else {
        v.mag as f32
    }
}

/// On Linux the runtime has its own function for these products.
#[test]
fn exec_int128_products_are_exact_or_an_overflow() {
    let (code, stdout, stderr) = compile_and_run(
        r#"
import std.io;
import std.panic;

fn product(a: Int128, b: Int128) -> Int128 { a * b }
fn shown(a: Int128, b: Int128) -> String {
    match panic.catch(|| -> Int128 { product(a, b) }) { Ok(n) => f"{n}", Err(_) => "overflow" }
}

fn main() -> Int effects { io } capabilities { io } {
    let max: Int128 = 170141183460469231731687303715884105727;
    let min: Int128 = -170141183460469231731687303715884105728;
    println_str(f"{shown(max, 1)} {shown(max, -1)} {shown(min, 1)}");
    println_str(f"{shown(min, -1)} {shown(-1, min)} {shown(max, 2)} {shown(max, max)} {shown(min, min)}");
    println_str(f"{shown(-85070591730234615865843651857942052864, 2)} {shown(85070591730234615865843651857942052864, 2)} {shown(0, min)} {shown(-3, -4)}");
    0
}
"#,
    );
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "170141183460469231731687303715884105727 -170141183460469231731687303715884105727 -170141183460469231731687303715884105728\n\
         overflow overflow overflow overflow overflow\n\
         -170141183460469231731687303715884105728 overflow 0 12\n"
    );
}

#[test]
fn exec_float_conversions_round_truncate_and_saturate() {
    let mut src = String::from(
        "import std.io;\n\n\
         fn f64_inf() -> Float64 {\n    let zero = 0.0;\n    1.0 / zero\n}\n\n\
         fn f64_nan() -> Float64 {\n    let zero = 0.0;\n    zero / zero\n}\n\n",
    );
    for (ty, suffix, _, _) in CONVERSION_INT_TYPES {
        src.push_str(&format!(
            "fn ck_{suffix}(got: {ty}, want: {ty}, id: Int) -> () effects {{ io }} capabilities {{ io }} {{\n    if got != want {{ print_int(id); }}\n}}\n\n\
             fn cko_{suffix}(got: Option[{ty}], some: Bool, want: {ty}, id: Int) -> () effects {{ io }} capabilities {{ io }} {{\n    match got {{\n        Some(v) => if !some || v != want {{ print_int(id); }},\n        None => if some {{ print_int(id); }},\n    }}\n}}\n\n"
        ));
    }
    for ty in ["Float32", "Float64"] {
        let suffix = if ty == "Float32" { "f32" } else { "f64" };
        // NaN is expected exactly when the result must be NaN.
        src.push_str(&format!(
            "fn ck_{suffix}(got: {ty}, want: {ty}, id: Int) -> () effects {{ io }} capabilities {{ io }} {{\n    let ok = if want != want {{ got != got }} else {{ got == want }};\n    if !ok {{ print_int(id); }}\n}}\n\n"
        ));
    }
    let floats: [f64; 34] = [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        0.0,
        -0.0,
        0.5,
        -0.5,
        0.99,
        -0.99,
        3.9,
        -3.9,
        127.9,
        128.0,
        -128.9,
        -129.0,
        255.5,
        256.0,
        65535.9,
        65536.0,
        2147483647.0,
        2147483648.0,
        -2147483648.9,
        -2147483649.0,
        4294967296.0,
        9.2e18,
        -9.3e18,
        1.8e19,
        2e19,
        1e30,
        1.7e38,
        -1.7e38,
        3.0e38,
        1e300,
        -1e300,
    ];
    let mut cases = 0usize;
    let mut body = String::new();
    for x in floats {
        let x32 = x as f32;
        body.push_str(&format!("    let v = {};\n", conv_f64_expr(x)));
        body.push_str(&format!("    let w: Float32 = {};\n", conv_f32_expr(x32)));
        cases += 1;
        body.push_str(&format!(
            "    ck_f32(v.to_f32(), {}, {cases});\n",
            conv_f32_expr(x32)
        ));
        cases += 1;
        body.push_str(&format!(
            "    ck_f64(w as Float64, {}, {cases});\n",
            conv_f64_expr(f64::from(x32))
        ));
        cases += 1;
        body.push_str(&format!(
            "    ck_f64(w.to_f64(), {}, {cases});\n",
            conv_f64_expr(f64::from(x32))
        ));
        for (ty, suffix, signed, bits) in CONVERSION_INT_TYPES {
            for (var, value) in [("v", x), ("w", f64::from(x32))] {
                let (saturated, checked) = conv_float_to_int(value, signed, bits);
                cases += 1;
                body.push_str(&format!(
                    "    ck_{suffix}({var}.saturating_to_{suffix}(), {}, {cases});\n",
                    saturated.expr(ty)
                ));
                cases += 1;
                body.push_str(&format!(
                    "    cko_{suffix}({var}.checked_to_{suffix}(), {}, {}, {cases});\n",
                    checked.is_some(),
                    checked.map_or("0".to_string(), |v| v.expr(ty))
                ));
            }
        }
    }
    src.push_str(&format!(
        "fn from_floats() -> () effects {{ io }} capabilities {{ io }} {{\n{body}}}\n\n"
    ));
    let mut body = String::new();
    for (src_ty, src_suffix, src_signed, src_bits) in CONVERSION_INT_TYPES {
        let mut values = vec![
            ConvValue::type_min(src_signed, src_bits),
            ConvValue::small(-1),
            ConvValue::small(0),
            ConvValue::small(16_777_217),
            ConvValue::small(-16_777_217),
            ConvValue::small(9_007_199_254_740_993),
            ConvValue::type_max(src_signed, src_bits),
        ];
        values.retain(|v| v.fits(src_signed, src_bits));
        values.dedup();
        for value in values {
            body.push_str(&format!(
                "    let i_{src_suffix}: {src_ty} = {};\n",
                value.expr(src_ty)
            ));
            cases += 1;
            body.push_str(&format!(
                "    ck_f32(i_{src_suffix}.to_f32(), {}, {cases});\n",
                conv_f32_expr(conv_int_to_f32(value))
            ));
            cases += 1;
            body.push_str(&format!(
                "    ck_f64(i_{src_suffix}.to_f64(), {}, {cases});\n",
                conv_f64_expr(conv_int_to_f64(value))
            ));
            if src_bits <= 16 {
                cases += 1;
                body.push_str(&format!(
                    "    ck_f32(i_{src_suffix} as Float32, {}, {cases});\n",
                    conv_f32_expr(conv_int_to_f32(value))
                ));
            }
            if src_bits <= 32 {
                cases += 1;
                body.push_str(&format!(
                    "    ck_f64(i_{src_suffix} as Float64, {}, {cases});\n",
                    conv_f64_expr(conv_int_to_f64(value))
                ));
            }
        }
    }
    src.push_str(&format!(
        "fn from_ints() -> () effects {{ io }} capabilities {{ io }} {{\n{body}}}\n\n"
    ));
    src.push_str(
        "fn main() -> Int effects { io } capabilities { io } {\n    from_floats();\n    from_ints();\n    print_str(\"done\");\n    0\n}\n",
    );
    assert!(cases > 1500, "matrix too small: {cases}");
    let (code, stdout, stderr) = compile_and_run(&src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout, "done",
        "failing case ids (see generated source):\n{stdout}"
    );
}

#[test]
fn exec_contracts_lower_alongside_checker_rewrites() {
    // Conversion methods and indexing are checker rewrites with synthetic
    // node ids; contract lowering must still allocate fresh ids.
    let src = r#"
import std.io;
import std.vec;

fn low_byte(x: Int) -> Int requires x >= 0 ensures result < 256 {
    x.wrapping_to_u8() as Int
}

fn main() -> Int effects { io } capabilities { io } {
    let v = [low_byte(300), low_byte(255)];
    print_int(v[0] + v[1]);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "299\n");
}

#[test]
fn exec_labeled_break_and_continue_target_outer_loops() {
    let src = r#"
import std.io;
import std.vec;
import std.string;

fn find(grid: Int, target: Int) -> Int {
    let mut found = -1;
    'rows: for r in 0..grid {
        for c in 0..grid {
            if r * c == target {
                found = r * 10 + c;
                break 'rows;
            }
            if c > r {
                continue 'rows;
            }
        }
    }
    found
}

fn first_long(words: Vec[String]) -> String {
    let mut index = 0;
    'search: loop {
        if index >= words.len() {
            break "none";
        }
        let word = words[index];
        index += 1;
        let shout = string.join([word, "!"], "");
        for i in 0..string.len(word) {
            if i >= 4 {
                break 'search shout;
            }
        }
    }
}

fn main() -> Int effects { io } capabilities { io } {
    print_int(find(9, 12));
    let mut n = 0;
    let v = 'outer: loop {
        let mut i = 0;
        'inner: while i < 10 {
            i += 1;
            n += 1;
            if i == 3 {
                continue 'inner;
            }
            if n > 20 {
                break 'outer n * 2;
            }
            if i == 7 {
                continue 'outer;
            }
        }
    };
    print_int(v);
    let mut k = 0;
    'w: while let Some(x) = if k < 5 { Some(k) } else { None } {
        k += 1;
        match x {
            3 => break 'w,
            _ => (),
        }
    }
    print_int(k);
    let mut skipped = 0;
    'each: for item in [1, 2, 3, 4, 5, 6] {
        let mut j = 0;
        loop {
            j += 1;
            if item % 2 == 0 {
                skipped += 1;
                continue 'each;
            }
            if j == item {
                break;
            }
        }
    }
    print_int(skipped);
    print_str(first_long(["ab", "abc", "abcdef", "xyzxyz"]));
    print_str("\n");
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "34\n42\n4\n3\nabcdef!\n");
}

#[test]
fn exec_range_negative_float_and_binding_patterns() {
    let src = r#"
import std.io;

fn classify(n: Int) -> Int {
    match n {
        -5..=-1 => 1,
        0 => 2,
        x @ 1..=9 => x * 10,
        10..100 => 4,
        100.. => 5,
        ..=-6 => 6,
    }
}

fn byte_kind(b: UInt8) -> Int {
    match b {
        0..=127 => 1,
        128..=255 => 2,
    }
}

fn extremes(n: Int8) -> Int {
    match n {
        -128 => 1,
        -127..=-1 => 2,
        0 => 3,
        1..=126 => 4,
        127 => 5,
    }
}

fn letter(c: Char) -> Int {
    match c {
        'a'..='z' => 1,
        'A'..='Z' => 2,
        d @ '0'..='9' => if d == '7' { 30 } else { 3 },
        _ => 0,
    }
}

fn temp(f: Float64) -> Int {
    match f {
        0.0 => 0,
        -1.5 => 1,
        _ => 2,
    }
}

fn narrow(f: Float32) -> Int {
    match f {
        0.1 => 1,
        _ => 0,
    }
}

fn main() -> Int effects { io } capabilities { io } {
    print_int(classify(-3) + classify(0) + classify(7) + classify(50) + classify(1000) + classify(-100));
    print_int(byte_kind(5u8) + byte_kind(127u8) * 10 + byte_kind(128u8) * 100 + byte_kind(255u8) * 1000);
    let lo: Int8 = -128;
    let hi: Int8 = 127;
    let m1: Int8 = -1;
    print_int(extremes(lo) + extremes(m1) * 10 + extremes(hi) * 100);
    print_int(letter('q') + letter('Q') + letter('5') + letter('7') + letter('!'));
    let zero = 0.0;
    print_int(temp(0.0) + temp(-1.5) + temp(3.0) + temp(zero / zero));
    let tenth: Float32 = 0.1f32;
    print_int(narrow(tenth));
    let o = Some(4);
    print_int(match o { whole @ Some(1..=5) => match whole { Some(v) => v, None => 0 }, Some(_) => 20, None => 30 });
    let pair @ (a, b) = (3, 4);
    print_int(a + b + pair.0);
    let Some(n @ 1..=9) = Some(5) else { return 1; };
    print_int(n);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "88\n2211\n521\n36\n5\n1\n4\n10\n5\n");
}

#[test]
fn exec_range_values_iteration_and_slices() {
    let src = r#"
import std.io;
import std.range;
import std.vec;
import std.string;
import std.bytes;

fn main() -> Int effects { io } capabilities { io } {
    let r = 1..=4;
    let mut total = 0;
    for i in r {
        total += i;
    }
    for j in 0..=3 {
        total += j * 100;
    }
    let mut count = 0;
    for k in 250u8..=255u8 {
        count += 1;
    }
    let mut lows = 0;
    for m in -128i8..=-126i8 {
        lows += 1;
    }
    let mut none = 0;
    for e in 5..=4 {
        none += 1;
    }
    for e in 5..5 {
        none += 1;
    }
    print_int(total);
    print_int(count * 100 + lows * 10 + none);
    print_int(range.range_len(0..10) + range.range_len(5..=5) + range.range_len(3..1));
    print_int(if range.range_contains(0..10, 10) { 1 } else { 0 } + if range.range_contains(0..=10, 10) { 10 } else { 0 });
    let v = [10, 20, 30, 40, 50];
    print_int(vec.vec_len(v[1..3]) * 100 + vec.vec_len(v[2..]) * 10 + vec.vec_len(v[..=1]));
    print_int(v[1..][0] + v[..][4] + v[4..=4][0]);
    print_int(vec.vec_len(v[5..]) + vec.vec_len(v[0..0]));
    let window = 1..3;
    print_int(vec.vec_len(v[window]));
    print_str(string.join(["héllo"[1..4], "|", "abc"[..], "|", "xyz"[1..=2]], ""));
    print_str("\n");
    let raw = bytes.from_string("abcdef");
    print_int(bytes.byte_len(raw[2..5]) * 10 + bytes.byte_len(raw[..]));
    let letters = 'a'..='z';
    print_int(if letters.inclusive { 1 } else { 0 });
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "610\n630\n11\n10\n232\n120\n0\n2\néll|abc|yz\n36\n1\n"
    );
}

#[test]
fn exec_char_and_fixed_width_integer_ranges_drive_for() {
    // #518: `Char` ranges in the loop head, and `Range[Char]` / `Range[UInt8]`
    // and other fixed-width ranges as values (stored, passed, returned,
    // borrowed with `&`), with `..` and `..=`, empty ranges, the surrogate
    // gap and type maxima.
    let src = r#"
import std.io;
import std.char;
import std.range;

fn spell(r: Range[Char]) -> String {
    let mut out = "";
    for c in r {
        out = f"{out}{c}";
    }
    f"[{out}]"
}

fn top_bytes() -> Range[UInt8] {
    253u8..=255u8
}

fn main() -> Int effects { io } capabilities { io } {
    let mut head = "";
    for c in 'a'..'e' {
        head = f"{head}{c}";
    }
    for c in 'x'..='z' {
        head = f"{head}{c}";
    }
    print_str(f"{head}\n");
    let r = 'a'..'c';
    print_str(f"{spell(r)}{spell('p'..='r')}{spell('c'..'c')}{spell('d'..='c')}\n");
    for c in '\u{D7FE}'..='\u{E001}' {
        print_int(char_to_int(c));
    }
    let top = '\u{10FFFE}'..='\u{10FFFF}';
    for c in top {
        print_int(char_to_int(c));
    }
    for c in '\u{10FFFE}'..='\u{10FFFF}' {
        print_int(char_to_int(c));
    }
    let small = 1u8..3u8;
    for b in small {
        print_int(b as Int);
    }
    let ints = 7..=8;
    for b in &small {
        print_int(b as Int);
    }
    for i in &ints {
        print_int(i);
    }
    for b in top_bytes() {
        print_int(b as Int);
    }
    let mut total = 0;
    for b in 0u8..=255u8 {
        total += b as Int;
    }
    let all: Range[UInt8] = 0u8..=255u8;
    for b in all {
        total += b as Int;
    }
    print_int(total);
    for i in -2i8..=1i8 {
        print_int(i as Int);
    }
    let edge = 126i8..=127i8;
    for i in edge {
        print_int(i as Int);
    }
    let mut count = 0;
    let wide = 18446744073709551614u64..=18446744073709551615u64;
    for v in wide {
        count += 1;
    }
    for v in 340282366920938463463374607431768211454u128..=340282366920938463463374607431768211455u128 {
        count += 1;
    }
    let empty: Range[UInt8] = 5u8..5u8;
    for b in empty {
        count += 100;
    }
    let backwards: Range[Int16] = 5i16..=4i16;
    for v in backwards {
        count += 100;
    }
    print_int(count);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "abcdxyz\n[ab][pqr][][]\n55294\n55295\n57344\n57345\n1114110\n1114111\n1114110\n1114111\n1\n2\n1\n2\n7\n8\n253\n254\n255\n65280\n-2\n-1\n0\n1\n126\n127\n4\n"
    );
}

#[test]
fn exec_out_of_range_slices_panic() {
    for (body, expected_stdout) in [
        (
            "let v = [1, 2, 3]; print_int(vec.vec_len(v[1..3])); print_int(vec.vec_len(v[2..4]));",
            "2\n",
        ),
        (
            "let v = [1, 2, 3]; let s = 2; print_int(vec.vec_len(v[s..1]));",
            "",
        ),
        ("let v = [1, 2, 3]; print_int(vec.vec_len(v[..=3]));", ""),
        ("print_str(\"abc\"[1..5]);", ""),
    ] {
        let src = format!(
            "import std.io;\nimport std.vec;\nimport std.range;\nfn main() -> Int effects {{ io }} capabilities {{ io }} {{\n    {body}\n    0\n}}\n"
        );
        let (code, stdout, stderr) = compile_and_run(&src);
        assert_ne!(code, 0, "{body}");
        assert_eq!(stdout, expected_stdout, "{body}: stderr={stderr}");
        assert!(
            stderr.contains("index_out_of_bounds{op:index}"),
            "{body}: {stderr}"
        );
    }
}

#[test]
fn exec_binary_octal_and_separated_literals() {
    let src = r#"
import std.io;

/* Literal forms /* nested */ in one program. */
fn main() -> Int effects { io } capabilities { io } {
    let million = 1_000_000;
    let mask = 0b1010_0101;
    let hex = 0xFF_FF;
    let mode = 0o755;
    let small = 0b1111_1111u8;
    let wide = 0x7FFF_FFFF_FFFF_FFFF;
    let ratio = 1_000.25;
    print_int(million /* inline */ + mask + hex + mode);
    print_int(small as Int);
    print_int(if wide == 9223372036854775807 { 1 } else { 0 });
    print_int((ratio * 4.0).saturating_to_int());
    print_int(match 0b11 { 0b11 => 1, _ => 0 } + match 1_0 { 0..=0b1001 => 0, 0xA => 10, _ => 0 });
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "1066193\n255\n1\n4001\n11\n");
}

#[test]
fn exec_closures_infer_types_and_call_any_callee() {
    let src = r#"
import std.io;
import std.vec;

struct Handler {
    name: String,
    run: Fn(Int) -> Int,
}

fn apply[T, U](x: T, f: Fn(T) -> U) -> U { f(x) }
fn pipe[T, U, V](g: Fn(U) -> V, f: Fn(T) -> U, x: T) -> V { g(f(x)) }
fn compose[A, B, C](f: Fn(A) -> B, g: Fn(B) -> C) -> Fn(A) -> C { |x| g(f(x)) }
fn adder(n: Int) -> Fn(Int) -> Int { |x| x + n }
fn twice[T](f: Fn(T) -> T) -> Fn(T) -> T { |x| f(f(x)) }

fn main() -> Int effects { io } capabilities { io } {
    print_int(apply(20, |x| x * 2) + 2);
    print_int(if apply(3, |x| x > 2) { 1 } else { 0 });
    print_int(pipe(|v| v * 2, |u| u + 1, 20));
    let mul = |a: Int, b: Int| a * b;
    print_int(mul(6, 7));
    let clamp = |n: Int| {
        if n > 100 {
            return 100;
        }
        if n < 0 {
            return 0;
        }
        n
    };
    print_int(clamp(500) + clamp(-3) * 10 + clamp(42) * 1000);
    print_int(compose(adder(1), |x| x * 2)(20));
    print_int(twice(adder(21))(0));
    print_int((|x: Int| x + 1)(41));
    print_int(adder(40)(2));
    let fs = [adder(1), |x| x * 3];
    print_int(fs[1](14));
    let h = Handler { name: "double", run: |v| v * 2 };
    print_int(h.run(21) + (h.run)(0));
    let label = apply(h.name, |s| s);
    print_str(label);
    print_str("\n");
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "42\n1\n42\n42\n42100\n42\n42\n42\n42\n42\n42\ndouble\n"
    );
}

#[test]
fn exec_explicit_type_arguments_convert_integer_arguments() {
    // `show::[Int](small)` ran `show[Int16]` and printed 16: code generation
    // found the instance by the types of the arguments.
    let src = r#"
import std.io;
import std.vec;

trait Bits[T] { fn bits(self: T) -> Int; }
impl Bits[Int16] { fn bits(self: Int16) -> Int { 16 } }
impl Bits[Int] { fn bits(self: Int) -> Int { 64 } }

struct Meter { k: Int }
impl Meter { fn show[T: Bits](self, a: T) -> Int { a.bits() } }

fn show[T: Bits](a: T) -> Int { a.bits() }
fn both[A: Bits, B: Bits](a: A, b: B) -> Int { a.bits() * 1000 + b.bits() }
fn outer[A: Bits, B: Bits](a: A, b: B) -> Int { both::[A, B](a, b) }
fn first[T](a: T, b: T) -> T { b }

fn main() -> Int effects { io } capabilities { io } {
    let small: Int16 = 7;
    let byte: UInt8 = 3;
    println_int(show::[Int](small));
    println_int(show(small));
    println_int(both::[Int, Int16](b: small, a: small));
    println_int(outer::[Int16, Int](byte, small));
    println_int(Meter { k: 1 }.show::[Int](small));
    println_int(show::[Int](if byte > 2u8 { small } else { 1i16 }));
    let wide = first::[Int](small, byte);
    println_int(wide.bits());
    let list = vec.push::[Int](vec.new_vec(), small);
    println_int(match vec.get(list, 0) { Some(x) => x.bits(), None => 0 });
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert_eq!(stdout, "64\n16\n64016\n16064\n64\n64\n64\n64\n");
}

#[test]
fn exec_explicit_type_arguments_select_instances() {
    let src = r#"
import std.io;
import std.vec;
import std.option;

enum Slot[T] {
    Filled(T),
    Blank,
}

fn make[T]() -> Vec[T] {
    vec.new_vec()
}

fn first_or[T](v: Vec[T], fallback: T) -> T {
    match vec.get(v, 0) {
        Some(x) => x,
        None => fallback,
    }
}

fn pick[A, B](a: A, b: B) -> B {
    b
}

fn main() -> Int effects { io } capabilities { io } {
    let empty = make::[Int]();
    let names = vec.push(make::[String](), "ada");
    print_int(vec.vec_len(empty) + vec.vec_len(names));
    print_str(first_or::[String](names, "none"));
    print_str("\n");
    print_int(first_or::[Int](vec.push(vec.new_vec::[Int](), 41), 0) + 1);
    print_int(if pick::[Int, Bool](0, true) { 1 } else { 0 });
    let maybe = Some::[Int](20);
    print_int(maybe.map_or::[Int, Int](0, |x| x * 2) + 2);
    let r = Ok::[Int, String](42);
    print_int(match r { Ok(v) => v, Err(_) => 0 });
    let s = Filled::[Int](42);
    print_int(match s { Filled(v) => v, Blank => 0 });
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "1\nada\n42\n1\n42\n42\n42\n");
}

#[test]
fn exec_tuple_and_unit_structs() {
    let src = r#"
import std.io;

struct Meters(Int);
struct Pair[T](T, T);
struct Origin;
struct Rgb(UInt8, UInt8, UInt8);
struct Positive(Int) invariant self.0 > 0;

impl Meters {
    fn double(self: Meters) -> Meters {
        Meters(self.0 * 2)
    }
}

fn sum(p: Pair[Int]) -> Int {
    match p {
        Pair(a, b) => a + b,
    }
}

fn describe(o: Origin) -> Int {
    match o {
        Origin => 7,
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let m = Meters(21).double();
    print_int(m.0);
    print_int(sum(Pair(40, 2)));
    print_int(describe(Origin) * 6);
    let c = Rgb(10u8, 12u8, 20u8);
    print_int(c.0 as Int + c.1 as Int + c.2 as Int);
    let firsts = match Pair(Meters(1), Meters(41)) {
        Pair(Meters(x), Meters(y)) => x + y,
    };
    print_int(firsts);
    let p = Positive(42);
    print_int(p.0);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "42\n42\n42\n42\n42\n42\n");
}

#[test]
fn exec_tuple_struct_invariant_is_enforced() {
    let src = r#"
import std.io;

struct Positive(Int) invariant self.0 > 0;

fn main() -> Int effects { io } capabilities { io } {
    let ok = Positive(1);
    print_int(ok.0);
    let bad = Positive(0);
    print_int(bad.0);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_ne!(code, 0);
    assert_eq!(stdout, "1\n");
    assert!(stderr.contains("Positive"), "stderr={stderr}");
}

#[test]
fn exec_string_concatenation_ordering_literals_and_interpolation() {
    let src = r##"
import std.io;
import std.string;

fn main() -> Int effects { io } capabilities { io } {
    let mut greeting = "hello" + ", ";
    greeting += "world";
    print_str(greeting + "\n");
    print_int(if "apple" < "banana" && "b" > "abc" && "x" <= "x" && "é" > "z" { 1 } else { 0 });
    print_int(string.compare("a", "b") + string.compare("b", "b") * 10 + string.compare("c", "b") * 100);
    print_int(string.char_count("héllo") * 10 + string.byte_count("héllo"));
    let path = r"C:\temp\new";
    let quoted = r#"she said "hi""#;
    print_str(path + "|" + quoted + "\n");
    let poem = """
        roses "are" red
          violets\tblue
        """;
    print_str(poem + "|\n");
    let n = 42;
    let big = (0 - 1).wrapping_to_u64();
    let small: Int8 = -128;
    let wide = 0i128 - 170141183460469231731687303715884105727i128 - 1i128;
    let ratio = 2.5;
    let half: Float32 = 0.5f32;
    let ok = true;
    let letter = 'é';
    print_str(f"{n} {big} {small} {wide}\n");
    print_str(f"{ratio} {half} {ok} {letter} {greeting}\n");
    let nul = "a\0b" + "c";
    print_int(string.byte_count(nul));
    0
}
"##;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "hello, world\n1\n99\n56\nC:\\temp\\new|she said \"hi\"\nroses \"are\" red\n  violets\tblue|\n42 18446744073709551615 -128 -170141183460469231731687303715884105728\n2.5 0.5 true é hello, world\n4\n"
    );
}

#[test]
fn exec_unreachable_arm_panics_with_its_message() {
    // DIAG-T2 (#465): `unreachable(msg)` needs no import, fits any arm type
    // and panics with `msg` when reached.
    let src = r#"
import std.io;

enum Color { Red, Green, Blue }

fn code(c: Color) -> Int effects { panic } {
    match c {
        Red => 1,
        Green => 2,
        Blue => unreachable("unhandled pattern: Blue"),
    }
}

fn name(c: Color) -> String effects { panic } {
    match c {
        Red => "red",
        _ => unreachable("only red has a name"),
    }
}

fn main() -> Int effects { io, panic } capabilities { io } {
    print_int(code(Red));
    print_int(code(Green));
    print_str(name(Red));
    print_int(code(Blue));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    // `print_str` adds no newline.
    assert_eq!(stdout, "1\n2\nred");
    assert_ne!(code, 0);
    assert!(stderr.contains("unhandled pattern: Blue"), "{stderr}");
}

#[test]
fn exec_integer_values_widen_into_fixed_type_arguments() {
    // #508: type arguments are invariant in their integer width, but a value
    // still widens where its type is fixed: a constructor payload under an
    // expected `Option[Int]` or `Result[Int, Int]`, a generic value whose
    // `T` an earlier argument bound, and a struct field (also when the
    // literal names the fields in another order than the declaration).
    let src = r#"
import std.io;
import std.vec;

struct P { a: Int, b: Int }
struct Pair[T] { a: T, b: T }

fn pick[T](a: T, b: T) -> T { b }

fn get(a: UInt8) -> Option[Int] { Some(a) }

fn res(flag: Bool, ok: UInt8, err: Int8) -> Result[Int, Int] {
    if flag { Ok(ok) } else { Err(err) }
}

fn main() -> Int effects { io } capabilities { io } {
    let small: UInt8 = 200;
    let negative: Int8 = -3;
    let big: Int = 1000;
    let o: Option[Int] = Some(small);
    print_int(match o { Some(v) => v + 1, None => 0 });
    print_int(match get(small) { Some(v) => v, None => 0 });
    print_int(match res(false, small, negative) { Ok(v) => v, Err(e) => e });
    print_int(pick(big, small));
    let v: Vec[Int] = vec.new_vec();
    let v2 = vec.push(v, small);
    print_int(match vec.get(v2, 0) { Some(x) => x + 56, None => 0 });
    let p = P { a: small, b: 1 };
    print_int(p.a + p.b);
    let q = Pair { b: big, a: small };
    print_int(q.a + q.b);
    let r: Pair[Int] = Pair { a: negative, b: big };
    print_int(r.a + r.b);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert_eq!(stdout, "201\n200\n-3\n200\n256\n201\n1200\n997\n");
}

#[test]
fn exec_integer_results_of_generic_calls_widen() {
    // The checker takes the instance from the arguments (`id[Int16]`) and
    // widens the result. Code generation looked for an instance with the
    // expected result type and failed with E5012.
    let src = r#"
import std.io;
import std.vec;

struct Count { n: Int }

fn id[T](a: T) -> T { a }
fn first[T](a: T, b: T) -> T { b }
fn or[T](a: T, o: Option[T]) -> T { match o { Some(v) => v, None => a } }
fn size[T](v: Vec[T]) -> Int16 { 5 }
fn from_result(small: Int16) -> Int { first(small, small) }
fn in_body[T](x: T) -> T { let y: T = id(x); y }

fn main() -> Int effects { io } capabilities { io } {
    let small: Int16 = 7;
    let other: Int16 = -8;
    println_int(first(small, 300));
    let r: Int = first(small, other);
    println_int(r);
    println_int(from_result(small));
    println_int(Count { n: id(other) }.n);
    let some: Option[Int] = Some(id(small));
    println_int(match some { Some(v) => v, None => 0 });
    println_int(or(small, None()) + 0i16);
    println_int(size(["a"]));
    println_int(in_body(small));
    let mut wide: Int = id(1);
    wide = id(small);
    println_int(wide + id(35));
    let bytes: UInt8 = 200;
    let signed: Int16 = id(bytes);
    println_int(signed);
    let word: UInt32 = 4000000000;
    let long: UInt64 = id(word);
    println_int(if long == 4000000000u64 { 1 } else { 0 });
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert_eq!(stdout, "300\n-8\n7\n-8\n7\n7\n5\n7\n42\n200\n1\n");
}

#[test]
fn exec_untyped_literals_reach_fixed_width_buffer_writers() {
    // #509: builtin lowerings generated their arguments without the
    // parameter type, so an untyped literal passed to a `std.buffer` writer
    // was lowered as `Int` and `aic build` failed with E5011 although
    // `aic check` passed. Every writer width and byte order gets a literal
    // (with the range limits and negative values), and the first write is
    // the program from the issue.
    let src = r#"
import std.io;
import std.buffer;

fn u8_or(v: Result[UInt8, BufferError]) -> Int { match v { Ok(x) => x, Err(_) => -1 } }
fn i16_or(v: Result[Int16, BufferError]) -> Int { match v { Ok(x) => x, Err(_) => -1 } }
fn u16_or(v: Result[UInt16, BufferError]) -> Int { match v { Ok(x) => x, Err(_) => -1 } }
fn i32_or(v: Result[Int32, BufferError]) -> Int { match v { Ok(x) => x, Err(_) => -1 } }
fn u32_or(v: Result[UInt32, BufferError]) -> Int { match v { Ok(x) => x, Err(_) => -1 } }
fn i64_or(v: Result[Int64, BufferError]) -> Int { match v { Ok(x) => x, Err(_) => -1 } }
fn u64_is(v: Result[UInt64, BufferError], want: UInt64) -> Int {
    match v { Ok(x) => if x == want { 1 } else { 0 }, Err(_) => -1 }
}

fn main() -> Int effects { io } capabilities { io } {
    let buf = buffer.new_buffer(128);
    let r = buffer.buf_write_u8(buf, 1);
    let w1 = buffer.buf_write_u8(buf, 255);
    let w2 = buffer.buf_write_i16_be(buf, -32768);
    let w3 = buffer.buf_write_i16_le(buf, 32767);
    let w4 = buffer.buf_write_u16_be(buf, 65535);
    let w5 = buffer.buf_write_u16_le(buf, 258);
    let w6 = buffer.buf_write_i32_be(buf, -2147483648);
    let w7 = buffer.buf_write_i32_le(buf, -100000);
    let w8 = buffer.buf_write_u32_be(buf, 4294967295);
    let w9 = buffer.buf_write_u32_le(buf, 4000000000);
    let w10 = buffer.buf_write_i64_be(buf, -5);
    let w11 = buffer.buf_write_i64_le(buf, 9223372036854775807);
    let w12 = buffer.buf_write_u64_be(buf, 1 + 2);
    let w13 = buffer.buf_write_u64_le(buf, (40));
    let w14 = buffer.buf_write_u8(buf, 6 * 7);
    let seek = buffer.buf_seek(buf, 0);
    print_int(u8_or(buffer.buf_read_u8(buf)));
    print_int(u8_or(buffer.buf_read_u8(buf)));
    print_int(i16_or(buffer.buf_read_i16_be(buf)));
    print_int(i16_or(buffer.buf_read_i16_le(buf)));
    print_int(u16_or(buffer.buf_read_u16_be(buf)));
    print_int(u16_or(buffer.buf_read_u16_le(buf)));
    print_int(i32_or(buffer.buf_read_i32_be(buf)));
    print_int(i32_or(buffer.buf_read_i32_le(buf)));
    print_int(u32_or(buffer.buf_read_u32_be(buf)));
    print_int(u32_or(buffer.buf_read_u32_le(buf)));
    print_int(i64_or(buffer.buf_read_i64_be(buf)));
    print_int(i64_or(buffer.buf_read_i64_le(buf)));
    print_int(u64_is(buffer.buf_read_u64_be(buf), 3u64));
    print_int(u64_is(buffer.buf_read_u64_le(buf), 40u64));
    print_int(u8_or(buffer.buf_read_u8(buf)));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert_eq!(
        stdout,
        "1\n255\n-32768\n32767\n65535\n258\n-2147483648\n-100000\n4294967295\n4000000000\n-5\n9223372036854775807\n1\n1\n42\n"
    );
}

#[test]
fn exec_untyped_literals_reach_buffer_patch_writers() {
    // #509: the `buf_patch_*` family takes an `Int` offset and a fixed-width
    // value; an untyped literal value failed with E5011 in `aic build`.
    let src = r#"
import std.io;
import std.buffer;

fn u16_or(v: Result[UInt16, BufferError]) -> Int { match v { Ok(x) => x, Err(_) => -1 } }
fn u32_or(v: Result[UInt32, BufferError]) -> Int { match v { Ok(x) => x, Err(_) => -1 } }
fn u64_is(v: Result[UInt64, BufferError], want: UInt64) -> Int {
    match v { Ok(x) => if x == want { 1 } else { 0 }, Err(_) => -1 }
}

fn main() -> Int effects { io } capabilities { io } {
    let buf = buffer.new_buffer(64);
    let zero16: UInt16 = 0;
    let zero32: UInt32 = 0;
    let zero64: UInt64 = 0;
    let a = buffer.buf_write_u16_be(buf, zero16);
    let b = buffer.buf_write_u16_le(buf, zero16);
    let c = buffer.buf_write_u32_be(buf, zero32);
    let d = buffer.buf_write_u32_le(buf, zero32);
    let e = buffer.buf_write_u64_be(buf, zero64);
    let f = buffer.buf_write_u64_le(buf, zero64);
    let p1 = buffer.buf_patch_u16_be(buf, 0, 513);
    let p2 = buffer.buf_patch_u16_le(buf, 2, 65535);
    let p3 = buffer.buf_patch_u32_be(buf, 4, 4294967295);
    let p4 = buffer.buf_patch_u32_le(buf, 8, 16909060);
    let p5 = buffer.buf_patch_u64_be(buf, 12, 7);
    let p6 = buffer.buf_patch_u64_le(buf, 20, 255 + 1);
    let seek = buffer.buf_seek(buf, 0);
    print_int(u16_or(buffer.buf_read_u16_be(buf)));
    print_int(u16_or(buffer.buf_read_u16_le(buf)));
    print_int(u32_or(buffer.buf_read_u32_be(buf)));
    print_int(u32_or(buffer.buf_read_u32_le(buf)));
    print_int(u64_is(buffer.buf_read_u64_be(buf), 7u64));
    print_int(u64_is(buffer.buf_read_u64_le(buf), 256u64));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert_eq!(stdout, "513\n65535\n4294967295\n16909060\n1\n1\n");
}

#[test]
fn exec_function_values_convert_arguments_and_results() {
    // A call of a function value did not give its parameter types to the
    // arguments (E5014), and a closure did not convert its result (E5035).
    let src = r#"
import std.io;

trait Name { fn name(self: Self) -> String; }
struct Dog { n: String }
impl Name[Dog] { fn name(self: Dog) -> String { self.n } }

struct Step { run: Fn(Float32) -> Float32 }

fn half(f: Fn(Float32) -> Float32) -> Float32 { f(0.5) }

fn main() -> Int effects { io } capabilities { io } {
    let small: Int16 = 7;
    let widen = |x: Int16| -> Int { x };
    println_int(widen(35) + widen(small));
    let next = |x: Int| -> Int { x + 1 };
    println_int(next(small));
    let step = Step { run: |x: Float32| -> Float32 { x } };
    println_int(if half(step.run) == 0.5f32 && (step.run)(-0.5) == -0.5f32 { 1 } else { 0 });
    let text = "do";
    let make = |n: Int| -> dyn Name { Dog { n: f"{text}{n}" } };
    let tell = |d: dyn Name| -> String { d.name() };
    println_str(tell(make(1)));
    println_str(tell(Dog { n: f"{text}g" }));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert_eq!(stdout, "42\n8\n1\ndo1\ndog\n");
}

#[test]
fn exec_narrow_integers_widen_into_builtin_parameters() {
    // #509: an integer the checker widens into a parameter (`UInt8` for a
    // `UInt16` or `Int` parameter) was passed to builtin lowerings as is and
    // rejected with E5011 (`print_int expects Int`, `repeat expects
    // (String, Int)`, `get expects Int index`, `new_buffer expects Int`).
    // Builtin call arguments now widen as user call arguments do, also at a
    // generic std function's fixed `Int` parameter (`vec.get`).
    let src = r#"
import std.io;
import std.buffer;
import std.string;
import std.vec;

fn main() -> Int effects { io } capabilities { io } {
    let byte: UInt8 = 7;
    let short: Int8 = -3;
    let cap: UInt16 = 16;
    let idx: UInt8 = 1;
    print_int(byte);
    print_int(short);
    print_str(string.repeat("ab", byte));
    print_str("\n");
    let v: Vec[Int] = vec.push(vec.push(vec.new_vec(), 10), 20);
    print_int(match vec.get(v, idx) { Some(x) => x, None => -1 });
    let buf = buffer.new_buffer(cap);
    let w1 = buffer.buf_write_u16_be(buf, byte);
    let w2 = buffer.buf_write_i32_le(buf, short);
    let seek = buffer.buf_seek(buf, 0);
    print_int(match buffer.buf_read_u16_be(buf) { Ok(x) => x, Err(_) => -1 });
    print_int(match buffer.buf_read_i32_le(buf) { Ok(x) => x, Err(_) => -1 });
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert_eq!(stdout, "7\n-3\nababababababab\n20\n7\n-3\n");
}

#[test]
fn exec_untyped_literals_reach_fixed_width_std_wrappers() {
    // #509 audit: the other std functions with a fixed-width parameter
    // (`bytes.find_byte`'s `UInt8`, `http.status_reason`'s `UInt16`,
    // `env.exit`'s `Int32`) run as std code and take an untyped literal.
    let src = r#"
import std.io;
import std.bytes;
import std.env;
import std.http;

fn main() -> Int effects { io, env } capabilities { io, env } {
    let data = bytes.from_string("abc");
    print_int(match bytes.find_byte(data, 99) { Some(i) => i, None => -1 });
    print_str(match http.status_reason(404) { Ok(text) => text, Err(_) => "err" });
    print_str("\n");
    env.exit(3);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 3, "stdout={stdout} stderr={stderr}");
    assert_eq!(stdout, "2\nNot Found\n");
}

#[test]
fn exec_unit_values_from_the_issue_build_and_run() {
    // #510: each program passed `aic check` and failed `aic build` because
    // codegen emitted `alloca void`, `void %arg0` or `{ void }`.
    let cases = [
        ("fn main() -> Int { let u = (); 0 }\n", 0),
        ("fn f(u: ()) -> Int { 0 }\nfn main() -> Int { f(()) }\n", 0),
        (
            "struct S { u: () }\nfn main() -> Int { let s = S { u: () }; 0 }\n",
            0,
        ),
        ("fn main() -> Int { let t = ((), 1); t.1 }\n", 1),
    ];
    for (src, expected) in cases {
        let (code, stdout, stderr) = compile_and_run(src);
        assert_eq!(code, expected, "{src}\nstdout={stdout} stderr={stderr}");
    }
}

#[test]
fn exec_unit_values_in_locals_parameters_fields_and_tuple_elements() {
    let src = r#"
import std.io;

struct Step { done: (), weight: Int }

struct Counter { n: Int }

impl Counter {
    fn bump(&mut self, u: ()) -> () { self.n = self.n + 1; }
    fn get(self, u: ()) -> Int { self.n }
}

enum Event { Tick((), Int), Stop }

fn mark(u: ()) -> () { u }
fn make(done: (), weight: Int) -> Step { Step { done: done, weight: weight } }
fn pair() -> ((), Int) { ((), 7) }
fn countdown(n: Int, u: ()) -> Int { if n == 0 { 0 } else { countdown(n - 1, u) + 1 } }

fn main() -> Int effects { io } capabilities { io } {
    let mut u = ();
    u = mark(u);
    let v: () = u;

    let mut s = make(v, 3);
    s.done = ();
    let d: () = s.done;
    print_int(s.weight);

    let t = pair();
    let nested = ((t.0, 1), d);
    let inner: () = (nested.0).0;
    print_int(t.1 + (nested.0).1);

    let matched = match s { Step { done, weight } => { let k = done; weight * 2 } };
    print_int(matched);
    let from_tuple = match nested { ((a, n), b) => { let k = a; n + 10 } };
    print_int(from_tuple);

    let mut c = Counter { n: 40 };
    c.bump(());
    c.bump(inner);
    print_int(c.get(()));

    let e = Tick((), 5);
    print_int(match e { Tick(x, k) => { let z = x; k }, Stop => 0 });
    print_int(countdown(4, ()));

    let loop_value: () = loop { break (); };
    print_int(0);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert_eq!(stdout, "3\n8\n6\n11\n42\n5\n4\n0\n");
}

#[test]
fn exec_unit_values_in_closures_function_values_dyn_and_async() {
    let src = r#"
import std.io;

trait Tag { fn tag(self: Self) -> Int; }
impl Tag[()] { fn tag(self: ()) -> Int { 8 } }

fn via_dyn(t: dyn Tag) -> Int { t.tag() }
fn five(u: ()) -> Int { 5 }
fn apply(f: Fn(()) -> Int, u: ()) -> Int { f(u) }

async fn wait_on(u: ()) -> Int { let k = u; let t = (k, 9); t.1 }
async fn echo(u: ()) -> () { u }

async fn main() -> Int effects { io } capabilities { io } {
    let u = ();
    let take = |x: ()| -> Int { 3 };
    let captured = || -> Int { let y = u; 4 };
    let same = |x: ()| -> () { x };
    let r: () = same(u);
    print_int(take(()) + captured());
    print_int(apply(five, r));
    let g: Fn(()) -> Int = five;
    print_int(g(()));
    print_int(u.tag() + via_dyn(()));
    print_int(await wait_on(()));
    let back: () = await echo(u);
    print_int(0);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert_eq!(stdout, "7\n5\n5\n16\n9\n0\n");
}

#[test]
fn exec_unit_as_a_type_argument_of_generic_code() {
    // #510: generic functions, structs, enums and std containers
    // instantiated with `()` store `T` in locals, parameters, fields and
    // `Vec` elements.
    let src = r#"
import std.io;
import std.vec;
import std.option;
import std.deque;

struct Box[T] { v: T, n: Int }
enum Wrap[T] { One(T), Two(T, Int) }

fn id[T](x: T) -> T { x }
fn unbox[T](b: Box[T]) -> T { b.v }
fn second[A, B](a: A, b: B) -> B { b }
fn apply[T](f: Fn(T) -> T, x: T) -> T { f(x) }

fn main() -> Int effects { io } capabilities { io } {
    let u: () = id(());
    let b: Box[()] = Box { v: u, n: 2 };
    let w: () = unbox(b);
    print_int(b.n);

    let two: Wrap[()] = Two((), 3);
    print_int(match two { One(x) => 1, Two(x, k) => k });
    let picked: () = second(1, ());
    print_int(second((), 4));
    let applied: () = apply(|x: ()| -> () { x }, picked);

    let mut v: Vec[()] = vec.new_vec();
    v = vec.push(v, ());
    v = vec.push(v, w);
    v = vec.push(v, applied);
    v = vec.set(v, 1, ());
    v[0] = ();
    let first: () = v[0];
    let mut seen = 0;
    for e in v { let k = e; seen = seen + 1; }
    print_int(seen);
    print_int(match vec.get(v, 2) { Some(x) => 1, None => 0 });
    print_int(match vec.get(v, 3) { Some(x) => 1, None => 0 });
    v = vec.pop(v);
    print_int(vec.vec_len(v));

    let o: Option[()] = Some(first);
    let m: Option[Int] = o.map(|x: ()| -> Int { 6 });
    print_int(match o.zip(m) { Some(p) => p.1, None => 0 });

    let mut q: Deque[()] = deque.new_deque();
    q = deque.push_back(q, ());
    q = deque.push_front(q, ());
    let popped = deque.pop_front(q);
    print_int(deque.deque_len(popped.1));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert_eq!(stdout, "2\n3\n4\n3\n1\n0\n2\n6\n1\n");
}

#[test]
fn exec_unit_struct_fields_round_trip_through_json() {
    let src = r#"
import std.io;
import std.json;

struct S { u: (), n: Int }

fn show(r: Result[JsonValue, JsonError]) -> () effects { io } capabilities { io } {
    match r {
        Ok(v) => match json.stringify(v) {
            Ok(text) => println_str(text),
            Err(_) => println_str("stringify error"),
        },
        Err(_) => println_str("encode error"),
    }
}

fn decode_n(text: String) -> Int {
    match json.parse(text) {
        Ok(v) => {
            let r: Result[S, JsonError] = json.decode_with(v, None);
            match r { Ok(s) => { let k = s.u; s.n }, Err(_) => -1 }
        },
        Err(_) => -2,
    }
}

fn main() -> Int effects { io } capabilities { io } {
    show(json.encode(S { u: (), n: 1 }));
    show(json.encode(((), 2)));
    print_int(decode_n("{\"n\":5,\"u\":null}"));
    print_int(decode_n("{\"n\":5,\"u\":3}"));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert_eq!(
        stdout,
        "{\"n\":1,\"u\":null}\n{\"0\":null,\"1\":2}\n5\n-1\n"
    );
}

#[test]
fn exec_unit_parameters_of_extern_c_functions_are_not_passed() {
    // A `()` parameter of an extern C function carries no data: the C
    // function declares no parameter for it, at any position.
    let src = r#"
import std.io;

extern "C" fn abs(u: (), x: Int32, w: ()) -> Int32 effects { };

fn main() -> Int effects { io } capabilities { io } {
    let a = unsafe { abs((), -42i32, ()) };
    print_int(a);
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert_eq!(stdout, "42\n");
}

#[test]
fn exec_lets_typed_by_a_later_use_build_and_run() {
    // #513: an unannotated `let` typed only by a later use passed `aic check`
    // and failed `aic build` (`E5012` for `aic_vec_new_intrinsic`, then
    // `E5001`). Each program now builds and runs.
    let cases = [
        (
            "import std.vec;\nfn main() -> Int {\n    let v = vec.new_vec();\n    let w = vec.push(v, 42);\n    0\n}\n",
            0,
        ),
        (
            "import std.vec;\nfn main() -> Int {\n    let v = vec.new_vec();\n    let w = vec.push(v, 42);\n    match vec.get(w, 0) { Some(x) => x, None => 0 }\n}\n",
            42,
        ),
        (
            "import std.map;\nfn main() -> Int {\n    let m = map.new_map();\n    let m2 = map.insert(m, \"a\", 41);\n    match map.get(m2, \"a\") { Some(x) => x + 1, None => 0 }\n}\n",
            42,
        ),
        (
            "fn take(o: Option[String]) -> Int { match o { Some(_) => 1, None => 7 } }\nfn main() -> Int {\n    let o = None;\n    take(o)\n}\n",
            7,
        ),
        (
            "struct Pair[T] { a: T, b: T }\nfn make[T](a: T, b: T, keep: Bool) -> Option[Pair[T]] { if keep { Some(Pair { a: a, b: b }) } else { None } }\nfn none_of[T]() -> Option[T] { None }\nfn sum(o: Option[Pair[Int]]) -> Int { match o { Some(p) => p.a + p.b, None => 0 } }\nfn main() -> Int {\n    let o = none_of();\n    let p = make(40, 2, true);\n    sum(o) + sum(p)\n}\n",
            42,
        ),
        (
            "enum Tree[T] { Leaf, Node(T) }\nfn leaf[T]() -> Tree[T] { Leaf }\nfn depth(t: Tree[String]) -> Int { match t { Leaf => 9, Node(_) => 1 } }\nfn main() -> Int {\n    let t = leaf();\n    depth(t)\n}\n",
            9,
        ),
    ];
    for (src, expected) in cases {
        let (code, stdout, stderr) = compile_and_run(src);
        assert_eq!(code, expected, "{src}\nstdout={stdout} stderr={stderr}");
    }
}

#[test]
fn exec_lets_typed_in_loops_shadows_and_chains_run() {
    let src = r#"
import std.io;
import std.vec;
import std.map;

struct Stack[T] { items: Vec[T] }

fn empty[T]() -> Stack[T] { Stack { items: vec.new_vec() } }
fn push_on[T](s: Stack[T], x: T) -> Stack[T] { Stack { items: vec.push(s.items, x) } }
fn first_word(o: Option[String]) -> String { match o { Some(s) => s, None => "none" } }

fn main() -> Int effects { io } capabilities { io } {
    let mut squares = vec.new_vec();
    for i in 1..4 {
        squares = vec.push(squares, i * i);
    }
    print_int(vec.vec_len(squares));

    let names = vec.new_vec();
    let before = vec.vec_len(names);
    let names = vec.push(names, "ada");
    let names = names.push("grace");
    print_int(before + names.len());

    let a = None;
    let b = a;
    println_str(first_word(b));

    let s = empty();
    let s = push_on(s, 2.5);
    print_int(vec.vec_len(s.items));

    let counts = map.new_map();
    let counts = map.insert(counts, "x", 40);
    match map.get(counts, "x") { Some(n) => n + vec.vec_len(squares) - 1, None => 0 }
}
"#;
    let (code, stdout, stderr) = compile_and_run(src);
    assert_eq!(code, 42, "stdout={stdout} stderr={stderr}");
    assert_eq!(stdout, "3\n2\nnone\n1\n", "stderr={stderr}");
}

/// `Noisy` prints when it is dropped; `Holder` owns one and prints too.
const DISCARD_PRELUDE: &str = r#"
import std.io;
import std.iterator;
import std.map;
import std.vec;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Noisy { name: String }

impl Drop[Noisy] {
    fn drop(self: Noisy) -> () effects { io } capabilities { io } {
        println_str(f"drop {self.name}");
    }
}

struct Holder { item: Noisy }

impl Drop[Holder] {
    fn drop(self: Holder) -> () effects { io } capabilities { io } {
        println_str(f"drop holder of {self.item.name}");
    }
}

fn make(name: String) -> Noisy { Noisy { name: name } }
fn pass(n: Noisy) -> Noisy { n }
fn take(n: Noisy) -> Int { 1 }
fn hold(n: Noisy) -> Holder { Holder { item: n } }
"#;

fn assert_discard_output(body: &str, expected: &[&str]) {
    let (code, stdout, stderr) = compile_and_run(&format!("{DISCARD_PRELUDE}{body}"));
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        expected,
        "stderr={stderr}"
    );
}

#[test]
fn exec_let_underscore_drops_a_new_value_at_the_end_of_the_statement() {
    // #519: a value nobody else owns is dropped at once; a value that
    // belongs to a local is left to that local's scope.
    // MEM-T8: `hold` takes `inner` over, so it goes away with the holder.
    assert_discard_output(
        r#"
fn main() -> Int effects { io } capabilities { io } {
    let named = make("named");
    let _ = make("a");
    let _: Noisy = make("b");
    println_str("locals");
    let _ = named;
    let _ = named.name;
    let _ = pass(named);
    let _ = take(named);
    let _ = &named;
    println_str(f"still {named.name}");
    let inner = make("inner");
    let _ = hold(inner);
    let _ = Holder { item: make("literal") };
    println_str("nested");
    let _ = { let _ = make("first"); println_str("between"); make("second") };
    let _unused = make("unused");
    println_str("end");
    0
}
"#,
        &[
            "drop a",
            "drop b",
            "locals",
            "still named",
            "drop holder of inner",
            "drop inner",
            "drop holder of literal",
            "drop literal",
            "nested",
            "drop first",
            "between",
            "drop second",
            "end",
            "drop unused",
            "drop named",
        ],
    );
}

#[test]
fn exec_let_underscore_drops_once_on_every_branch() {
    // `break 'outer kept` moves the value out of the loop.
    assert_discard_output(
        r#"
fn branches(c: Bool) -> () effects { io } capabilities { io } {
    let kept = make("kept");
    let _ = if c { kept } else { make("else") };
    let _ = match c { true => make("arm"), false => kept };
    let _ = { let local = make("local"); local };
    let _ = 'outer: loop {
        loop { if c { break 'outer make("break"); } else { break; } }
        break 'outer kept;
    };
    println_str("end");
}

fn fallible(ok: Bool) -> Result[Noisy, Int] {
    if ok { Ok(make("ok")) } else { Err(1) }
}

fn early(ok: Bool) -> Result[Int, Int] effects { io } capabilities { io } {
    let held = make("held");
    let _ = fallible(ok)?;
    println_str("after ?");
    let _ = if ok { return Ok(1); } else { make("unreachable") };
    Ok(2)
}

fn main() -> Int effects { io } capabilities { io } {
    branches(true);
    println_str("--");
    branches(false);
    println_str("--");
    let _ = early(true);
    println_str("--");
    let _ = early(false);
    0
}
"#,
        &[
            "drop arm",
            "drop local",
            "drop break",
            "end",
            "drop kept",
            "--",
            "drop else",
            "drop local",
            "drop kept",
            "end",
            "--",
            "drop ok",
            "after ?",
            "drop held",
            "--",
            "drop held",
        ],
    );
}

#[test]
fn exec_for_underscore_discards_each_item_before_the_body() {
    // #519: items are dropped before the body, so leaving the body early
    // changes nothing. The loop takes them out of a `Vec` too (MEM-T8).
    assert_discard_output(
        r#"
struct Source { next_id: Int, end: Int }

impl Iterator[Source] {
    type Item = Noisy;

    fn next(self: Source) -> IterStep[Noisy, Source] {
        if self.next_id < self.end {
            IterStep {
                item: Some(make(f"item{self.next_id}")),
                iter: Source { next_id: self.next_id + 1, end: self.end },
            }
        } else {
            IterStep { item: None, iter: self }
        }
    }
}

fn first() -> Int effects { io } capabilities { io } {
    for _ in (Source { next_id: 7, end: 9 }) {
        println_str("return");
        return 5;
    }
    0
}

fn main() -> Int effects { io } capabilities { io } {
    let mut n = 0;
    for _ in 0..3 { n += 1; }
    for _ in 0..=3 { n += 10; }
    let items = [make("kept0"), make("kept1")];
    println_str(items[1].name);
    for _ in items { n += 100; }
    println_str(f"{n}");
    for _ in (Source { next_id: 0, end: 2 }) {
        println_str("body");
    }
    for _ in (Source { next_id: 2, end: 4 }) {
        if n > 0 { continue; }
        println_str("skipped");
    }
    for _ in (Source { next_id: 4, end: 6 }) {
        println_str("break");
        break;
    }
    n = first();
    for _ in 0..2 {
        let _ = make("again");
    }
    println_str("end");
    n - 5
}
"#,
        &[
            "kept1",
            "drop kept0",
            "drop kept1",
            "243",
            "drop item0",
            "body",
            "drop item1",
            "body",
            "drop item2",
            "drop item3",
            "drop item4",
            "break",
            "drop item7",
            "return",
            "drop again",
            "drop again",
            "end",
        ],
    );
}

#[test]
fn exec_let_underscore_with_handles_and_futures() {
    // `map.insert` returns the map it was given, so discarding its result
    // must not close the map. A future that is never awaited drops what it
    // was given.
    assert_discard_output(
        r#"
async fn named(name: String) -> Noisy { make(name) }

async fn work(n: Noisy) -> Int effects { io } capabilities { io } {
    println_str("work");
    1
}

fn maps() -> () effects { io } capabilities { io } {
    let m: Map[String, Int] = map.new_map();
    let _ = map.insert(m, "a", 1);
    let _ = map.insert(m, "b", 2);
    let _ = m;
    println_str(f"size {map.size(m)}");
    let _: Map[String, Int] = map.new_map();
}

async fn main() -> Int effects { io } capabilities { io } {
    maps();
    let _ = await named("awaited");
    println_str("next");
    let _ = await work(make("argument"));
    let _ = work(make("never run"));
    println_str("end");
    0
}
"#,
        &[
            "size 2",
            "drop awaited",
            "next",
            "work",
            "drop argument",
            "drop never run",
            "end",
        ],
    );
}

#[test]
fn exec_braces_in_assignment_indexes_and_empty_head_blocks() {
    // #520: the index block runs once, before the right-hand side, also in a
    // compound assignment; `if x {}` tests `x` and runs an empty block.
    let source = r#"
import std.io;
import std.vec;

struct Item { qty: Int, tags: Vec[Int] }
struct Pair(pub (Int, Int), pub(crate) (Int, Int));
struct Flags { on: Bool = true }

fn at(name: String, i: Int) -> Int effects { io } capabilities { io } {
    println_str(f"{name} {i}");
    i
}

fn check(name: String, value: Bool) -> Bool effects { io } capabilities { io } {
    println_str(f"{name} {value}");
    value
}

fn guarded(ready: Bool) -> () requires ready {}

fn main() -> Int effects { io } capabilities { io } {
    let mut v = [10, 20, 30];
    v[{0}] = 2;
    v[{ at("index", 0) }] += { at("value", 1) };
    v[{ let i = 1; i + 1 }] = v[{0}] * 2;
    let mut items = [Item { qty: 1, tags: [1, 2] }];
    items[{0}].tags[{ let mut w = [0]; w[{0}] = 1; w[0] }] = 9;
    items[{ 0 }].qty -= 5;
    for value in [v[0], v[1], v[2], items[0].tags[1], items[0].qty] {
        println_str(f"{value}");
    }

    let ready = true;
    if ready {}
    if check("if", false) || ready {} else if check("skipped", true) {}
    let stop = false;
    while stop {}
    for i in v {}
    guarded(ready);
    if (Flags {}).on { println_str("flags"); }
    let pair = Pair((1, 2), (3, 4));
    pair.0.1 * 20 + pair.1.0 - 1
}
"#;
    let (code, stdout, stderr) = compile_and_run(source);
    assert_eq!(code, 42, "stdout={stdout} stderr={stderr}");
    assert_eq!(
        stdout, "index 0\nvalue 1\n3\n20\n6\n9\n-4\nif false\nflags\n",
        "stderr={stderr}"
    );
}

#[test]
fn exec_method_arguments_have_the_type_of_their_parameter() {
    // `None()`, `Ok(..)` and a literal get their type from the parameter, for
    // `&mut self` and `self` methods and for methods of a bound.
    let source = r#"
import std.io;
import std.vec;

struct Holder { item: Option[String], all: Vec[Int], small: UInt8 }

impl Holder {
    fn swap(&mut self, item: Option[String]) -> Bool { self.item = item; true }
    fn put(self: Holder, item: Option[String]) -> Bool { match item { None => true, Some(_) => false } }
    fn fill(&mut self, all: Vec[Int]) -> () { self.all = all; }
    fn both(self: Holder, a: Option[Option[String]], b: Result[Int, String]) -> Int {
        let x = match a { None => 1, Some(None) => 2, Some(Some(_)) => 3 };
        match b { Ok(n) => x + n, Err(_) => x * 10 }
    }
    fn small_one(&mut self, n: UInt8) -> () { self.small = n; }
}

trait Keep[T] { fn keep(self: T, item: Option[String]) -> Bool; }
impl Keep[Holder] { fn keep(self: Holder, item: Option[String]) -> Bool { match item { None => true, Some(_) => false } } }

fn ask[T: Keep](x: T) -> Bool { x.keep(None()) }

fn main() -> Int effects { io } capabilities { io } {
    let mut h = Holder { item: Some("a"), all: vec.new_vec(), small: 0u8 };
    let a = h.put(None());
    let b = h.swap(None());
    let c = Holder::swap(h, None());
    h.fill(vec.new_vec());
    h.small_one(7);
    println_str(f"{a} {b} {c} {vec.vec_len(h.all)} {h.small}");
    println_int(h.both(None(), Ok(4)));
    println_int(h.both(Some(None()), Err("no")));
    println_int(h.both(Some(Some("x")), Err("no")));
    println_bool(ask(h));
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(source);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(stdout, "true true true 0 7\n5\n20\n30\ntrue\n");
}

#[test]
fn exec_logical_operators_run_the_right_side_only_when_it_decides() {
    let (code, stdout, stderr) = compile_and_run(
        r##"
import std.io;
import std.string;
import std.vec;

const SAFE: Bool = false && 1 / 0 == 0;
const EITHER: Bool = true || 1 % 0 == 0;

fn t(name: String) -> Bool effects { io } capabilities { io } { print_str(f"{name}+ "); true }
fn f(name: String) -> Bool effects { io } capabilities { io } { print_str(f"{name}- "); false }
fn end(value: Bool) -> () effects { io } capabilities { io } { println_str(f"= {value}"); }

fn first_positive(v: Vec[Int]) -> Int {
    let mut i = 0;
    while i < v.len() && v[i] <= 0 { i = i + 1; };
    i
}
fn guard(x: Option[Vec[Int]]) -> Int {
    match x {
        Some(v) if v.len() > 1 && v[1] == 5 => 1,
        Some(v) if v.len() == 0 || v[0] == 7 => 2,
        Some(_) => 3,
        None => 4,
    }
}
fn ratio(n: Int, total: Int) -> Int
    requires n == 0 || total / n < 1000
    ensures result == 0 || total / result >= 0
{
    if n != 0 && total / n > 10 { n } else { 0 }
}
fn closure(go: Bool) -> Int {
    let names = [f"x", f"y"];
    let ask = |n: Int| -> Bool { n < names.len() && string.len(names[n]) == 1 };
    if ask(1) && !ask(2) && go { 1 } else { 2 }
}
fn is_sorted(v: Vec[Int], i: Int) -> Bool { i + 1 >= v.len() || v[i] <= v[i + 1] && is_sorted(v, i + 1) }
fn assigns(go: Bool) -> String {
    let mut name = f"old";
    let before = name;
    let r = go && { name = f"new"; string.len(name) > 0 } && { name = f"{name}!"; true };
    f"{before} {name} {r}"
}

fn main() -> Int effects { io } capabilities { io } {
    end(t("a") && t("b"));
    end(t("a") && f("b") && t("c"));
    end(f("a") && t("b"));
    end(t("a") || t("b"));
    end(f("a") || f("b") || t("c"));
    end(f("a") && t("b") || t("c"));
    end((t("a") || t("b")) && (f("c") || t("d")));
    end(!(f("a") || t("b")));
    if f("a") && t("b") { println_str("then"); } else { println_str("else"); };
    println_str(f"{SAFE} {EITHER}");
    println_str(f"{first_positive([0, -1, 5])} {first_positive([0])} {first_positive([])}");
    println_str(f"{guard(Some([1, 5]))} {guard(Some([7]))} {guard(Some([]))} {guard(Some([1]))} {guard(None())}");
    println_str(f"{ratio(0, 5)} {ratio(1, 50)} {closure(true)} {closure(false)}");
    println_str(f"{is_sorted([1, 2, 3], 0)} {is_sorted([1, 3, 2], 0)}");
    println_str(f"{assigns(true)}, {assigns(false)}");
    0
}
"##,
    );
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        [
            "a+ b+ = true",
            "a+ b- = false",
            "a- = false",
            "a+ = true",
            "a- b- c+ = true",
            "a- c+ = true",
            "a+ c- d+ = true",
            "a- b+ = false",
            "a- else",
            "false true",
            "2 1 0",
            "1 2 2 3 4",
            "0 1 1 2",
            "true false",
            "old new! true, old old false",
        ]
    );
}

#[test]
fn exec_the_right_side_of_a_logical_operator_can_leave_or_wait() {
    let (code, stdout, stderr) = compile_and_run(
        r##"
import std.io;
import std.string;
import std.vec;

fn check(a: Int, b: Int) -> Result[Bool, String] { if b == 0 { Err("zero") } else { Ok(a / b > 0) } }
fn find(v: Vec[Int], x: Int) -> Result[Bool, String] { Ok(v.len() > 0 && check(v[0], x)?) }
fn show(found: Result[Bool, String]) -> String {
    match found { Ok(value) => f"{value}", Err(text) => text }
}
fn leave(a: Bool, b: Bool) -> Int {
    let name = f"leave {a}";
    let x = a || return 1;
    let y = b && { return 2 };
    string.len(name)
}
fn count(v: Vec[Int]) -> Option[Int] {
    let mut i = 0;
    let mut odd = 0;
    loop {
        let label = f"at {i}";
        i < v.len() || return None();
        v[i] >= 0 || break;
        i = i + 1;
        v[i - 1] % 2 == 0 && continue;
        odd = odd + string.len(label);
    };
    Some(odd)
}
fn must(a: Bool) -> Bool effects { panic } { a || panic("not allowed") }

async fn slow(name: String, value: Bool) -> Bool effects { io } capabilities { io } {
    println_str(f"start {name}");
    value
}
async fn both(a: Bool, b: Bool) -> Bool effects { io } capabilities { io } {
    let name = f"both {a}";
    let left = f"{name} left";
    let r = await slow(left, a) && await slow(f"{name} right", b);
    println_str(name);
    r
}
async fn rounds(n: Int) -> Int effects { io } capabilities { io } {
    let mut i = 0;
    while i < n && await slow(f"round {i}", i < 1) || await slow(f"again {i}", false) { i = i + 1; };
    i
}

async fn main() -> Int effects { io, panic } capabilities { io } {
    println_str(f"{show(find([5], 0))} {show(find([], 0))} {show(find([5], 1))}");
    println_str(f"{leave(true, false)} {leave(false, false)} {leave(true, true)}");
    match count([1, 2, 3, -1]) { Some(n) => println_int(n), None => println_str("none") };
    match count([1, 2]) { Some(n) => println_int(n), None => println_str("none") };
    let x = await both(true, false);
    let y = await both(false, true);
    let n = await rounds(5);
    println_str(f"{x} {y} {n} {must(true)}");
    must(false);
    0
}
"##,
    );
    assert_eq!(code, 1, "stderr={stderr}");
    assert!(stderr.contains("not allowed"), "stderr={stderr}");
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        [
            "zero false true",
            "10 1 2",
            "8",
            "none",
            "start both true left",
            "start both true right",
            "both true",
            "start both false left",
            "both false",
            "start round 0",
            "start round 1",
            "start again 1",
            "false false 1 true",
        ]
    );
}

#[test]
fn exec_a_requires_clause_does_not_use_its_right_side_early() {
    // `n != 0` holds in the body. It does not hold yet when `10 / n` runs.
    let program = |clause: &str, argument: &str| {
        let source = format!(
            "fn f(n: Int) -> Int requires {clause} {{ 100 / n }}\nfn g(n: Int) -> Int {{ f(n) }}\nfn main() -> Int {{ g({argument}) }}\n"
        );
        let (code, _, stderr) = compile_and_run(&source);
        (code, stderr)
    };
    let (code, stderr) = program("10 / n > 1 && n != 0", "0");
    assert_eq!(code, 1, "stderr={stderr}");
    assert!(stderr.contains("division_by_zero"), "stderr={stderr}");
    let (code, stderr) = program("n + 1 > n && n < 10", "9223372036854775807");
    assert_eq!(code, 1, "stderr={stderr}");
    assert!(stderr.contains("integer_overflow"), "stderr={stderr}");
    let (code, stderr) = program("n != 0 && 10 / n > 1", "0");
    assert_eq!(code, 1, "stderr={stderr}");
    assert!(stderr.contains("kind:requires"), "stderr={stderr}");
}

#[test]
fn exec_a_match_whose_arms_all_leave_has_no_value() {
    // Every form of `match` has a generator of its own. The parts of an
    // expression around a `return` are not reached either.
    let (code, stdout, stderr) = compile_and_run(
        r#"
import std.io;
import std.string;
import std.vec;

struct Pair { a: Int, b: String }

fn add(a: Int, b: Int) -> Int { a + b }

fn variant(o: Option[Int]) -> Int {
    match o { Some(v) => return v + 1, None => return 0, }
}
fn variant_guard(o: Option[Int]) -> Int {
    match o { Some(v) if v > 3 => return 1, _ => return 2, }
}
fn boolean(b: Bool) -> Int { match b { true => return 5, false => return 6, } }
fn boolean_guard(b: Bool, n: Int) -> Int {
    match b { true if n > 3 => return 1, _ => return 2, }
}
fn tuple(p: (Int, Bool)) -> Int { match p { (0, true) => return 1, (n, _) => return n, } }
fn tuple_guard(p: (Int, Bool)) -> Int {
    match p { (n, true) if n > 3 => return 1, (n, _) => return n, }
}
fn text(s: String, n: Int) -> Int {
    match s {
        "a" => return 1,
        _ => match n { 0 => return 2, _ => return 4, },
    }
}
fn owned(o: Option[String]) -> String { match o { Some(v) => return v, None => return "none", } }
fn nothing(o: Option[Int]) -> () { match o { Some(_) => return (), None => return (), } }

fn in_let(o: Option[Int]) -> Int {
    let x: String = match o { Some(v) => return v, None => return 9, };
    len(x)
}
fn in_argument(s: String, o: Option[Int]) -> Int {
    len(f"{s}!") + add(len(s), match o { Some(v) => return v, None => return 9, })
}
fn in_list(s: String) -> Int { let v: Vec[String] = [s, return 4]; v.len }
fn in_text(s: String) -> Int { let t = f"{s} {return 5}"; len(t) }
fn in_field(p: Pair) -> Int { let mut q = p; q.a = return 8; q.a }
fn in_self_call(n: Int, s: String) -> Int {
    if n == 0 { len(s) } else { in_self_call(n - 1, return 77) }
}
fn in_loop(o: Option[Int]) -> Int {
    let mut total = 0;
    loop {
        total = total + 1;
        let seen: Int = match o {
            Some(v) => if total > v { break } else { continue },
            None => break,
        };
        total = total + seen;
    };
    total
}

fn main() -> Int effects { io } capabilities { io } {
    let some = Some(4);
    println_str(f"{variant(some)} {variant(None())} {variant_guard(some)} {variant_guard(None())}");
    println_str(f"{boolean(true)} {boolean(false)} {boolean_guard(true, 9)} {boolean_guard(true, 1)}");
    println_str(f"{tuple((0, true))} {tuple((7, true))} {tuple_guard((4, true))} {tuple_guard((3, true))}");
    let (a, b) = ("a", "b");
    println_str(f"{text(a, 0)} {text(b, 0)} {text(b, 1)}");
    println_str(f"{owned(Some(a))} {owned(None())}");
    nothing(some);
    println_str(f"{in_let(some)} {in_let(None())} {in_argument(a, some)} {in_list(a)} {in_text(a)}");
    println_str(f"{in_field(Pair { a: 1, b: b })} {in_self_call(2, a)} {in_loop(some)} {in_loop(None())}");
    0
}
"#,
    );
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout,
        "5 0 1 2\n5 6 1 2\n1 7 1 3\n1 2 4\na none\n4 9 4 4 5\n8 77 5 1\n"
    );
}

/// The program of #540: each function with a `match` that binds a large enum
/// added 455 KB.
#[test]
fn a_function_that_binds_a_large_enum_adds_little_code() {
    let size_with = |functions: usize| {
        let list =
            |each: &dyn Fn(usize) -> String, count: usize| (0..count).map(each).collect::<Vec<_>>();
        let source = format!(
            "import std.io;\nenum Big {{ {} }}\nfn rest(b: Big) -> String {{ match b {{ V1(t) => t, _ => \"rest\" }} }}\n{}\nfn main() -> Int effects {{ io }} capabilities {{ io }} {{\n{}\n    0\n}}\n",
            list(&|n| format!("V{n}(String)"), 70).join(", "),
            list(
                &|n| format!("fn get{n}(v: Big) -> String {{ match v {{ V{n}(t) => t, other => rest(other) }} }}"),
                functions
            )
            .join("\n"),
            list(&|n| format!("    println_str(get{n}(V{n}(\"a\")));"), functions).join("\n"),
        );
        let dir = tempdir().expect("tempdir");
        let file = dir.path().join("main.aic");
        let program = dir.path().join("program");
        fs::write(&file, source).expect("write source");
        let built = Command::new(support::aic())
            .arg("build")
            .arg(&file)
            .arg("-o")
            .arg(&program)
            .output()
            .expect("run aic");
        assert!(built.status.success(), "{built:?}");
        fs::metadata(&program).expect("program").len()
    };
    let added = (size_with(12) - size_with(2)) / 10;
    // The same moves take 13 KB on aarch64 and 25 KB on x86-64, whose instructions with
    // an address in the stack are longer.
    let limit = if cfg!(target_arch = "x86_64") {
        30_000
    } else {
        20_000
    };
    assert!(added < limit, "each function adds {added} bytes");
}

/// The number of digits of a float text without zeros at its ends, and the
/// exponent of the first digit.
fn float_digits(text: &str) -> (usize, i32) {
    let text = text.trim_start_matches('-');
    let (number, exponent) = text.split_once('e').unwrap_or((text, "0"));
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    let all = format!("{whole}{fraction}");
    let zeros = all.len() - all.trim_start_matches('0').len();
    let exponent = exponent.parse::<i32>().expect("exponent") + whole.len() as i32 - 1;
    let digits = all[zeros..].trim_end_matches('0');
    (digits.len(), exponent - zeros as i32)
}

/// #526: the text of a float was the one with 17 digits.
#[test]
fn exec_floats_have_the_shortest_text_that_reads_back() {
    // Given numbers and no results of the C library, which differ by system.
    let cases = [
        ("0.3", "0.3"),
        ("0.1", "0.1"),
        ("-0.0", "-0.0"),
        ("2.0", "2.0"),
        ("1e-7", "1e-07"),
        ("0.0001", "0.0001"),
        ("0.00012345", "0.00012345"),
        ("0.00001", "1e-05"),
        ("0.1 + 0.2", "0.30000000000000004"),
        ("123456789012345680.0", "1.2345678901234568e+17"),
        ("1e15", "1000000000000000.0"),
        ("1234567890123456.7", "1234567890123456.8"),
        ("9007199254740993.0", "9007199254740992.0"),
        ("9999999999999998.0", "9999999999999998.0"),
        ("1e16", "1e+16"),
        ("1e100", "1e+100"),
        ("5e-324", "5e-324"),
        ("1.5e-323", "1.5e-323"),
        ("2.2250738585072014e-308", "2.2250738585072014e-308"),
        ("-1.7976931348623157e308", "-1.7976931348623157e+308"),
        // Powers of two, where the closest text with 16 digits is another number.
        ("5.684341886080802e-14", "5.684341886080802e-14"),
        ("0.0 / 0.0", "NaN"),
        ("-1.0 / 0.0", "-inf"),
        ("0.1f32", "0.1"),
        ("16777216.0f32", "16777216.0"),
        ("1e11f32", "100000000000.0"),
        ("3.4028234663852886e38f32", "3.4028235e+38"),
        ("1e-45f32", "1e-45"),
    ];
    let mut lines = String::new();
    for (value, _) in cases {
        lines.push_str(&format!("    println_str(f\"{{{value}}}\");\n"));
    }
    let source = format!(
        r#"
import std.io;
import std.json;
import std.string;
import std.traits;
import std.vec;
#[derive(Debug, Serialize)]
struct Both {{ wide: Float, narrow: Float32 }}
fn main() -> Int effects {{ io }} capabilities {{ io }} {{
{lines}
    println_str(float_to_string(0.3));
    print_float(0.3);
    print_float(0.0 / 0.0);
    let both = Both {{ wide: 0.3, narrow: 0.1f32 }};
    println_str(both.debug());
    for value in [json.encode(both), Ok(json.encode_float(0.3))] {{
        let Ok(value) = value else {{ return 1; }};
        let Ok(text) = json.stringify(value) else {{ return 1; }};
        println_str(text);
    }};
    0
}}
"#
    );
    let (code, stdout, stderr) = compile_and_run(&source);
    assert_eq!(code, 0, "{stderr}");
    let mut expected = cases.map(|(_, text)| text).to_vec();
    expected.extend([
        "0.3",
        "0.3",
        "NaN",
        "Both { wide: 0.3, narrow: 0.1 }",
        "{\"narrow\":0.1,\"wide\":0.3}",
        "0.3",
    ]);
    assert_eq!(stdout.lines().collect::<Vec<_>>(), expected);
}

/// The program reads each text back itself. The test compares the number of
/// digits with the text of Rust, which is the shortest one, too. The digits can
/// differ: 0.00024414062 and 0.00024414063 are equally close to 2^-12.
#[test]
fn exec_the_text_of_each_finite_float_reads_back() {
    let source = r#"
import std.io;
import std.string;

// `whole` times a power of two.
fn scaled(whole: UInt64, power: Int) -> Float {
    let mut number = whole.to_f64();
    let mut left = power;
    while left > 0 { number = number * 2.0; left -= 1; };
    while left < 0 { number = number / 2.0; left += 1; };
    number
}
fn next(state: UInt64) -> UInt64 {
    let a = state ^ (state << 13u64);
    let b = a ^ (a >> 7u64);
    b ^ (b << 17u64)
}
fn is_same(text: String, number: Float) -> Bool {
    match parse_float(text) { Ok(back) => back == number, Err(_) => false }
}
fn main() -> Int effects { io } capabilities { io } {
    let mut state = 88172645463325252u64;
    let mut bad = 0;
    for i in 0..4500 {
        state = next(state);
        // One of three is a power of two, and the last ones are close to zero.
        let whole = if i % 3 == 0 { 1u64 } else { state >> 11u64 };
        let power = if i < 3000 { i % 1900 - 1000 } else { -1022 - i % 52 };
        let number = scaled(whole, power);
        if number > 1.7976931348623157e308 { continue; };
        let text = f"{number}";
        if !is_same(text, number) || !is_same(float_to_string(-number), -number) { bad += 1; };
        println_str(f"64 {text}");

        let whole = if i % 3 == 0 { 1u64 } else { state >> 40u64 };
        let power = if i < 3000 { i % 230 - 126 } else { -149 + i % 24 };
        let number = scaled(whole, power).to_f32();
        if number > 3.4028235e38f32 { continue; };
        let text = f"{number}";
        match parse_float(text) {
            Ok(back) => { if back.to_f32() != number { bad += 1; }; },
            Err(_) => { bad += 1; },
        };
        println_str(f"32 {text}");
    };
    bad
}
"#;
    let (code, stdout, stderr) = compile_and_run(source);
    assert_eq!(code, 0, "{stderr}");
    let mut count = 0;
    let mut small = 0;
    for line in stdout.lines() {
        let (bits, text) = line.split_once(' ').expect("text");
        let shortest = if bits == "64" {
            let number = text.parse::<f64>().expect("f64");
            small += usize::from(number.is_subnormal());
            format!("{number:e}")
        } else {
            let number = text.parse::<f32>().expect("f32");
            small += usize::from(number.is_subnormal());
            format!("{number:e}")
        };
        assert_eq!(float_digits(text), float_digits(&shortest), "{line}");
        count += 1;
    }
    assert!(count > 8000 && small > 1000, "{count} texts, {small} small");
}

#[test]
fn exec_parse_float_takes_decimal_numbers() {
    let malformed = "invalid float: malformed";
    let cases = [
        ("4.9e-324", "5e-324"),
        ("1e-310", "1e-310"),
        ("1e-400", "0.0"),
        ("-1e-400", "-0.0"),
        ("1e999", "invalid float: out of range"),
        ("-1e999", "invalid float: out of range"),
        (" \\t+2.5E3\\n", "2500.0"),
        ("1.", "1.0"),
        (".5", "0.5"),
        ("007", "7.0"),
        ("", "invalid float: empty"),
        ("  ", "invalid float: empty"),
        (".", malformed),
        ("-", malformed),
        ("1e", malformed),
        ("1e+", malformed),
        ("e5", malformed),
        ("0x10", malformed),
        ("0x1p4", malformed),
        ("1_000", malformed),
        ("1.5f32", malformed),
        ("1 2", malformed),
        ("1.5\\0", malformed),
        ("inf", "invalid float: non-finite"),
        ("NaN", "invalid float: non-finite"),
    ];
    let mut lines = String::new();
    for (text, _) in cases {
        lines.push_str(&format!("    show(\"{text}\");\n"));
    }
    let source = format!(
        r#"
import std.io;
import std.string;
fn show(text: String) -> () effects {{ io }} capabilities {{ io }} {{
    println_str(match parse_float(text) {{ Ok(number) => f"{{number}}", Err(reason) => reason }})
}}
fn main() -> Int effects {{ io }} capabilities {{ io }} {{
{lines}
    0
}}
"#
    );
    let (code, stdout, stderr) = compile_and_run(&source);
    assert_eq!(code, 0, "{stderr}");
    let expected = cases.map(|(_, text)| text);
    assert_eq!(stdout.lines().collect::<Vec<_>>(), expected);
}

extern "C" {
    fn snprintf(
        out: *mut std::ffi::c_char,
        size: usize,
        format: *const std::ffi::c_char,
        ...
    ) -> std::ffi::c_int;
}

/// What `printf` of C writes for `format`, which has a `.*`.
fn c_text(format: &std::ffi::CStr, count: i32, value: f64) -> String {
    let mut out = vec![0u8; 2048];
    // SAFETY: the format takes an `int` and a `double`, and the size is that of `out`.
    let len = unsafe {
        snprintf(
            out.as_mut_ptr().cast(),
            out.len(),
            format.as_ptr(),
            count,
            value,
        )
    };
    out.truncate(usize::try_from(len).expect("length"));
    String::from_utf8(out).expect("text")
}

/// The program writes numbers with their texts. A third of the numbers are ties for a
/// small number of digits, and the counts go from 0 to 24.
#[test]
fn exec_floats_with_a_number_of_digits_agree_with_printf() {
    let source = r#"
import std.io;
import std.string;

fn next(state: UInt64) -> UInt64 {
    let a = state ^ (state << 13u64);
    let b = a ^ (a >> 7u64);
    b ^ (b << 17u64)
}
fn scaled(whole: Float, power: Int) -> Float {
    let mut number = whole;
    for _ in 0..power { number = number / 2.0; };
    for _ in power..0 { number = number * 2.0; };
    number
}
fn main() -> Int effects { io } capabilities { io } {
    let mut state = 88172645463325252u64;
    for i in 0..6000 {
        state = next(state);
        let number = match i % 3 {
            0 => scaled((state >> 44u64).to_f64() - 524288.0, i % 12),
            1 => (state >> 40u64).to_f64() / 1000.0,
            _ => scaled((state >> 11u64).to_f64(), i % 2090 - 960),
        };
        let count = i % 25;
        println_str(f"{count} {number} {string.float_to_fixed(number, count)} {string.float_to_precision(number, count + 1)}");
    };
    0
}
"#;
    let (code, stdout, stderr) = compile_and_run(source);
    assert_eq!(code, 0, "{stderr}");
    let mut ties = 0;
    for line in stdout.lines() {
        let [count, number, fixed, precise] = line.split(' ').collect::<Vec<_>>()[..] else {
            panic!("{line}");
        };
        let count = count.parse::<i32>().expect("count");
        let number = number.parse::<f64>().expect("number");
        assert_eq!(fixed, c_text(c"%.*f", count, number), "{line}");
        // `#` keeps the zeros at the end, and also a point without digits behind it.
        let want = c_text(c"%#.*g", count + 1, number);
        let want = want.replace(".e", "e");
        assert_eq!(precise, want.strip_suffix('.').unwrap_or(&want), "{line}");
        let last = number.abs() * 10f64.powi(count);
        ties += usize::from(last < 4e15 && last.fract() == 0.5);
    }
    assert_eq!(stdout.lines().count(), 6000);
    assert!(ties > 50, "{ties} ties");
}

#[test]
fn exec_floats_have_a_chosen_number_of_digits() {
    let cases = [
        ("string.float_to_fixed(2.0 / 3.0, 3)", "0.667"),
        ("string.float_to_fixed(0.9996, 3)", "1.000"),
        ("string.float_to_fixed(9.5, 0)", "10"),
        ("string.float_to_fixed(0.5, 0)", "0"),
        ("string.float_to_fixed(0.125, 2)", "0.12"),
        ("string.float_to_fixed(-0.001, 2)", "-0.00"),
        ("string.float_to_fixed(-0.0, 1)", "-0.0"),
        ("string.float_to_fixed(1e21, 1)", "1000000000000000000000.0"),
        ("string.float_to_fixed(0.0 / 0.0, 2)", "NaN"),
        ("string.float_to_fixed(-1.0 / 0.0, 2)", "-inf"),
        ("string.float_to_fixed(0.1f32.to_f64(), 9)", "0.100000001"),
        ("string.float_to_precision(2.0 / 3.0, 3)", "0.667"),
        ("string.float_to_precision(0.0, 3)", "0.00"),
        ("string.float_to_precision(-0.0, 1)", "-0"),
        ("string.float_to_precision(1.0, 3)", "1.00"),
        ("string.float_to_precision(100.0, 3)", "100"),
        ("string.float_to_precision(999.5, 3)", "1.00e+03"),
        ("string.float_to_precision(0.00099996, 4)", "0.001000"),
        ("string.float_to_precision(0.000099996, 4)", "0.0001000"),
        ("string.float_to_precision(0.0000123, 2)", "1.2e-05"),
        ("string.float_to_precision(1e300, 1)", "1e+300"),
        ("string.float_to_precision(1.0 / 0.0, 2)", "inf"),
        // A number has at most 1074 decimals and 767 digits. The rest is zeros.
        (
            "string.substring(string.float_to_fixed(5e-324, 2000), 1070, 1080)",
            "2656250000",
        ),
        (
            "f\"{string.len(string.float_to_fixed(5e-324, 100000))}\"",
            "100002",
        ),
        (
            "f\"{string.len(string.float_to_precision(1.5, 100000))}\"",
            "100001",
        ),
        (
            "string.float_to_precision(1e22, 800)",
            &format!("1{}.{}", "0".repeat(22), "0".repeat(777)),
        ),
    ];
    let lines = cases.map(|(call, _)| format!("    println_str({call});\n"));
    let source = format!(
        "import std.io;\nimport std.string;\nfn main() -> Int effects {{ io }} capabilities {{ io }} {{\n{}    0\n}}\n",
        lines.concat()
    );
    let (code, stdout, stderr) = compile_and_run(&source);
    assert_eq!(code, 0, "{stderr}");
    let expected = cases.map(|(_, text)| text);
    assert_eq!(stdout.lines().collect::<Vec<_>>(), expected);
}

#[test]
fn exec_a_wrong_number_of_digits_panics() {
    let small = "code=INVALID_INPUT|detail=digit-count-too-small";
    let large = "code=OVERFLOW|detail=output-size-overflow";
    for (call, reason) in [
        ("float_to_fixed(1.5, -1)", small),
        ("float_to_precision(1.5, 0)", small),
        ("float_to_fixed(1.5, 9223372036854775807)", large),
        ("float_to_precision(1.5, 9223372036854775807)", large),
    ] {
        let source = format!(
            "import std.string;\nfn main() -> Int {{\n    let text = {call};\n    string.len(text)\n}}\n"
        );
        let (code, stdout, stderr) = compile_and_run(&source);
        assert_ne!(code, 0, "{call}: {stderr}");
        assert_eq!(stdout, "");
        let api = call.split('(').next().expect("name");
        let want = format!("AIC_RT_STRING_ERROR|api={api}|{reason}");
        assert!(stderr.contains(&want), "{call}: {stderr}");
    }
}
