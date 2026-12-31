//! Which instance of a generic function a call runs.
//!
//! The checker decides it. The types of the arguments do not say it when a type
//! parameter is in none of them: `reads::[Int, String](1, text)` for
//! `fn reads[A, B](a: A, text: String) -> Bool`.
//!
//! The programs run under `liyana run --check-leaks`, because an instance of another
//! type also releases a value of another type.

use std::process::Command;

use liyana::codegen::emit_llvm;
use liyana::driver::has_errors;
use tempfile::tempdir;

mod support;

use support::library::driver::{run_frontend, run_frontend_for_diagnostics, run_on_compiler_stack};

fn assert_lines(source: &str, expected: &[&str]) {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, source).expect("write source");
    let output = Command::new(support::liyana())
        .args(["run", "--check-leaks"])
        .arg(&file)
        .env("LIYANA_LEAK_TRACE", "1")
        .output()
        .expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines, expected, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

#[test]
fn calls_take_the_instance_that_the_checker_chose() {
    // Code generation took the only instance whose values had the same types,
    // the type of a parameter with the same name in the caller, or `Int`, so
    // `"300"` was read as another type than the call says.
    assert_lines(
        r#"
import std.io;
import std.json;

fn reads[A, B](a: A, text: String) -> Bool {
    let marker: Option[B] = None();
    match parse(text) {
        Ok(value) => match decode_with(value, marker) { Ok(_) => true, Err(_) => false },
        Err(_) => false,
    }
}
struct Probe { n: Int }
impl Probe {
    fn ok[A, B](self: Probe, a: A) -> Bool { reads::[A, B](a, "300") }
    fn first[A, B](a: A) -> Bool { reads::[A, B](a, "300") }
}
trait Conv[T] { fn conv[B](self: T, n: Int) -> Bool; }
impl Conv[Int] { fn conv[B](self: Int, n: Int) -> Bool { reads::[Int, B](n, "300") } }
struct Mark[T] { n: Int }
enum Side[T] { Left(Int), Right(T) }

fn only_match[U](x: U) -> Bool { reads::[U, String](x, "300") }
fn same_name[B](x: B) -> Bool { reads::[B, String](x, "300") }
fn swapped[A, B](a: A, b: B) -> Bool { reads::[B, A](b, "300") }
fn method[B](r: Probe, x: B) -> Bool { r.ok::[B, String](x) }
fn associated[B](x: B) -> Bool { Probe::first::[B, String](x) }
fn in_closure[B](x: B) -> Bool {
    let f = |y: B| -> Bool { reads::[B, String](y, "300") };
    f(x)
}
fn again[A, B](n: Int, a: A) -> Bool {
    if n == 0 { reads::[A, B](a, "300") } else { again::[A, B](n - 1, a) }
}
fn recursive[B](x: B) -> Bool { again::[B, String](2, x) }
fn needs[A, B](a: A) -> Int requires reads::[A, B](a, "300") { 7 }
fn in_contract[B](b: B) -> Int { needs::[Int, Int](1) + needs::[B, Int](b) }
fn in_struct[T](m: Mark[T]) -> Bool { reads::[Int, T](m.n, "300") }
fn in_enum[T](s: Side[T]) -> Bool { reads::[Int, T](1, "300") }
fn left[T](x: T) -> Bool { let s: Side[String] = Left(1); in_enum(s) }
async fn later[A, B](a: A) -> Bool { reads::[A, B](a, "300") }
async fn awaited[B](x: B) -> Bool { await later::[B, String](x) }

async fn main() -> Int effects { io } capabilities { io } {
    let (a, text) = ("a", "300");
    println_str(f"{reads::[Int, Int](1, text)} {reads::[Int, String](1, text)}");
    println_str(f"{only_match(1)} {same_name(1)} {swapped(1, true)} {swapped(a, 1)}");
    println_str(f"{method(Probe { n: 1 }, 1)} {associated(1)} {in_closure(1)} {recursive(1)}");
    let n = 1;
    println_str(f"{n.conv::[Int](1)} {n.conv::[String](1)} {in_contract(a)}");
    let ints: Mark[Int] = Mark { n: 1 };
    let texts: Mark[String] = Mark { n: 1 };
    println_str(f"{in_struct(ints)} {in_struct(texts)} {left(1)} {await awaited(1)}");
    0
}
"#,
        &[
            "true false",
            "false false true false",
            "false false false false",
            "true false 14",
            "true false false false",
        ],
    );
}

#[test]
fn an_instance_releases_values_and_handles_of_its_own_types() {
    assert_lines(
        r#"
import std.concurrent;
import std.io;
import std.json;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Guard { id: Int }
impl Drop[Guard] {
    fn drop(self: Guard) -> () effects { io } capabilities { io } { println_str(f"drop {self.id}"); }
}
struct Link { tx: Sender[Int], name: String }
impl Drop[Link] {
    fn drop(self: Link) -> () effects { io } capabilities { io } { println_str(f"drop {self.name}"); }
}

fn read[T](text: String) -> Option[T] {
    let marker: Option[T] = None();
    match parse(text) {
        Ok(value) => match decode_with(value, marker) { Ok(x) => Some(x), Err(_) => None() },
        Err(_) => None(),
    }
}
// The channel is a handle, and its queue owns a value of the type that only the call names.
fn queued[A, T](a: A, text: String) -> Int effects { concurrency } capabilities { concurrency } {
    let (tx, rx): (Sender[T], Receiver[T]) = buffered_channel(4);
    let found: Option[T] = read(text);
    let copy = found;
    let sent = match copy { Some(x) => match send(tx, x) { Ok(_) => 1, Err(_) => 5 }, None => 0 };
    let list: Vec[Option[T]] = [found, found];
    sent + vec.vec_len(list) * 10
}
fn through[T](x: T, text: String) -> Int effects { io, concurrency } capabilities { io, concurrency } { queued::[T, Guard](x, text) + queued::[T, String](x, text) }

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let guard = "{\"id\": 7}";
    let word = "\"word\"";
    print_int(queued::[Int, Int](1, "4"));
    print_int(queued::[Int, Int](1, word));
    print_int(queued::[Int, String](1, word));
    print_int(queued::[Int, Guard](1, guard));
    print_int(through(1, guard));
    print_int(through("a", word));
    let (tx, rx): (Sender[Int], Receiver[Int]) = channel();
    let link = Link { tx: tx, name: "link" };
    print_int(through(link, guard));
    0
}
"#,
        &[
            "21",
            "20",
            "21",
            "drop 7",
            "21",
            "drop 7",
            "41",
            "41",
            "drop 7",
            "41",
            "drop link",
        ],
    );
}

#[test]
fn an_arm_says_what_the_matched_value_is() {
    // `liyana check` accepted these. The open type was `Int` in the build, so the
    // build failed for every other type.
    assert_lines(
        r#"
import std.io;
import std.string;
import std.vec;

struct Mark[T] { n: Int }
struct Pos[T] { n: Int } invariant n > 0
enum Side[T] { Left(Int), Right(T) }
fn blank[T]() -> Option[Vec[T]] { Some(vec.new_vec()) }
fn text(m: Mark[String]) -> Int { m.n }
fn plus(n: Int) -> Int { n + 1 }

fn main() -> Int effects { io } capabilities { io } {
    print_int(match None() { Some(x) => len(x), None => 1 });
    print_int(match Ok(2) { Ok(v) => v, Err(e) => len(e) });
    print_int(match Mark { n: 3 } { m => text(m) });
    print_int(match Left(4) { Left(n) => n, Right(s) => len(s) });
    print_int(match Ok(Some("five!")) { Ok(Some(s)) => len(s), Ok(None) => 0, Err(e) => plus(e) });
    let given = match None() { Some(v) => v, None => "six" };
    println_str(given);
    let error = match Err("seven") { Ok(v) => v, Err(e) => e };
    println_str(error);
    print_int(match Ok(8) { Ok(v) => v, Err(e) => { let e = 0; e } });
    let Some(list) = blank() else { return 1; };
    print_int(vec.vec_len(vec.push(list, "a")) + 8);
    if let Some(list) = blank() { print_int(vec.vec_len(vec.push(list, "a")) + 9); };
    print_int(Pos { n: 11 }.n);
    // `300` was stored as the `UInt8` 44, by the instance of the other call.
    let bytes: Option[Vec[UInt8]] = blank();
    print_int(match blank() { Some(v) => match vec.get(vec.push(v, 300), 0) { Some(x) => x, None => 7 }, None => 9 });
    0
}
"#,
        &[
            "1", "2", "3", "4", "5", "six", "seven", "8", "9", "10", "11", "300",
        ],
    );
}

#[test]
fn a_text_shows_a_value_with_the_type_of_a_later_use() {
    // The text said that each value was a `String`. So `liyana check` refused some of these
    // lines, and it accepted the one with `Some(n) = o`, but the build failed.
    assert_lines(
        r#"
import std.io;
import std.string;
import std.traits;

#[derive(Display)]
struct Tile { side: Int }
fn pick[T](values: Option[T], other: T) -> T { match values { Some(v) => v, None => other } }
fn blank[T]() -> Option[T] { None }
fn size(t: Tile) -> Int { t.side }

fn main() -> Int effects { io } capabilities { io } {
    println_int(match Right(4) { Left(n) => n, Right(m) => { println_str(f"{m}"); m + 1 } });
    println_int(match Right(Tile { side: 6 }) { Left(n) => n, Right(t) => { println_str(f"{t}"); size(t) } });
    println_int(match Left(7) { Left(n) => { println_str(f"{n}"); n }, Right(t) => { println_str(f"{t}"); size(t) } });
    if let Some(t) = blank() { println_str(f"{t}"); println_int(size(t)); };
    println_int(match Ok(10) { Ok(v) => v, Err(e) => { println_str(f"{e}"); len(e) } });
    let o = blank();
    if let Some(n) = o { println_str(f"{n}"); };
    let p: Option[Int] = o;
    println_int(pick(p, 11));
    0
}

enum Side[A, B] { Left(A), Right(B) }
"#,
        &["4", "5", "6", "6", "7", "7", "10", "11"],
    );
}

#[test]
fn a_later_use_types_a_call_in_a_struct_literal() {
    // The field expects a `Vec[T]`, and that does not say what `T` is. The call
    // was `E1212` at once, and the later use came too late.
    assert_lines(
        r#"
import std.io;
import std.vec;

struct Row[T] { cells: Vec[T], id: Int }
fn blank[T]() -> Option[T] { None }
struct Slot[T] { value: Option[T] }
fn total(row: Row[Int]) -> Int { vec.vec_len(row.cells) + row.id }
fn names(row: Row[String]) -> Int { vec.vec_len(row.cells) + row.id }
fn text(slot: Slot[String]) -> String { match slot.value { Some(text) => text, None => "none" } }

fn main() -> Int effects { io } capabilities { io } {
    let empty = Row { cells: vec.new_vec(), id: 4 };
    let mut row = Row { cells: vec.new_vec(), id: 5 };
    row.cells = vec.push(row.cells, "a");
    let slot = Slot { value: blank() };
    println_str(f"{total(empty)} {names(row)} {text(slot)}");
    0
}
"#,
        &["4 6 none"],
    );
}

#[test]
fn an_argument_has_the_type_parameter_of_its_caller() {
    // `Stop(..)` says nothing about `T`. The `T` of `stop` was taken for the `T` of
    // `give`, which nothing had fixed, and code generation built a `Request[Int]`.
    assert_lines(
        r#"
import std.io;
import std.vec;

struct Reply { code: Option[Int] }
enum Request[T] { Put(T), Stop(Reply), Wait }
trait Desk[D] { fn take[T](self: D, last: Request[T], request: Request[T]) -> Int; }
struct Front { base: Int }
impl Desk[Front] { fn take[T](self: Front, last: Request[T], request: Request[T]) -> Int { self.base + give(last, request) } }

fn code_of(reply: Reply) -> Int { match reply.code { Some(code) => code, None => 0 } }
fn give[T](last: Request[T], request: Request[T]) -> Int {
    match (last, request) { (_, Stop(reply)) => code_of(reply), (_, Put(_)) => 1, (_, Wait) => 2 }
}
fn all[T](last: Request[T], requests: Vec[Request[T]]) -> Int {
    let mut sum = 0;
    for request in requests { sum = sum + give(last, request); };
    sum
}

fn literal[T](last: Request[T]) -> Int { let code = Some(41); give(last, Stop(Reply { code: code })) }
fn variable[T](last: Request[T]) -> Int { let reply = Reply { code: Some(42) }; give(last, Stop(reply)) }
fn parameter[T](last: Request[T], reply: Reply) -> Int { give(last, Stop(reply)) }
fn other_name[U](last: Request[U], reply: Reply) -> Int { give(last, Stop(reply)) }
fn empty[T](last: Request[T]) -> Int { give(last, Wait()) }
fn in_list[T](last: Request[T], reply: Reply) -> Int { all(last, [Stop(reply), Wait()]) }
fn in_closure[T](last: Request[T], reply: Reply) -> Int { let f = || -> Int { give(last, Stop(reply)) }; f() }
fn by_bound[D: Desk, T](desk: D, last: Request[T], reply: Reply) -> Int { desk.take(last, Stop(reply)) }
fn by_method[T](last: Request[T], reply: Reply) -> Int { Front { base: 100 }.take(last, Stop(reply)) }

fn main() -> Int effects { io } capabilities { io } {
    println_str(f"{literal(Put("a"))} {variable(Put("a"))} {parameter(Put("a"), Reply { code: Some(43) })}");
    println_str(f"{other_name(Put("a"), Reply { code: Some(44) })} {empty(Put("a"))}");
    println_str(f"{in_list(Put("a"), Reply { code: Some(45) })} {in_closure(Put("a"), Reply { code: Some(46) })}");
    println_str(f"{by_bound(Front { base: 10 }, Put("a"), Reply { code: Some(1) })} {by_method(Put("a"), Reply { code: None })}");
    0
}
"#,
        &["41 42 43", "44 2", "47 46", "11 100"],
    );
}

#[test]
fn code_generation_does_not_guess_an_instance() {
    let source = r#"
trait Tag[T] { fn tag(self: T) -> Int; }
impl Tag[Int] { fn tag(self: Int) -> Int { 1 } }
fn tagged[T: Tag](n: Int) -> Int { n }
fn main() -> Int { tagged::[Int](3) }
"#;
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.liy");
    std::fs::write(&path, source).expect("write source");
    let (front, path) = run_on_compiler_stack("generic instances", move || {
        run_frontend(&path).map(|front| (front, path))
    })
    .expect("compiler thread")
    .expect("frontend");
    assert!(!has_errors(&front.diagnostics), "{:#?}", front.diagnostics);
    let mut program = front.lowered();
    let file = path.to_string_lossy();
    assert!(
        emit_llvm(&program, &file).is_ok(),
        "a call with type arguments builds"
    );

    // `tagged[Int]` is the only instance, and still no answer.
    program.call_type_args.clear();
    let Err(errors) = emit_llvm(&program, &file) else {
        panic!("a call without type arguments builds");
    };
    assert!(
        errors.iter().any(|error| error.code == "E5012"
            && error
                .message
                .contains("internal error: no type arguments for the call of 'tagged'")),
        "{errors:#?}"
    );
}

#[test]
fn a_broken_file_keeps_partial_names_and_all_syntax_fixes() {
    use liyana::driver::FrontendOptions;
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    let check = |flags: &[&str], status: i32| {
        let output = Command::new(support::liyana())
            .arg("check")
            .arg(&file)
            .args(flags)
            .output()
            .expect("check");
        assert_eq!(output.status.code(), Some(status), "{output:?}");
        serde_json::from_slice::<serde_json::Value>(&output.stdout).expect("JSON")
    };
    let main = "fn main() -> Int { 0 }\n";
    let next = "fn next(p: _) -> Int { let text = f\"{p}\"; p + 1 }\n";
    let broken = "fn a() -> Int { let n = ; 1 }\nfn b() -> Int { let x = ; 1 }\nfn bad(";
    std::fs::write(&file, format!("{next}{main}{broken}")).expect("broken");
    run_on_compiler_stack("partial-file", || {
        let full = run_frontend(&file).expect("editor check");
        let cli =
            run_frontend_for_diagnostics(&file, FrontendOptions::default()).expect("CLI check");
        assert_eq!(cli.diagnostics, full.diagnostics);
        assert_eq!(cli.item_modules, full.item_modules);
        assert_eq!(cli.module_files, full.module_files);
        assert_eq!(cli.ast.items.len(), full.ast.items.len());
        assert_eq!(cli.ast.items[0].name(), "next");
        assert_eq!(cli.timings.typecheck_ms, 0.0);
        assert!(cli.typecheck.holes.is_empty());
        assert_eq!(full.typecheck.holes[0].inferred, "Int");
    })
    .expect("compiler stack");
    let all = check(&["--json"], 1);
    let codes: Vec<_> = all
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, ["E1041", "E1041", "E1022"]);
    assert_eq!(all[0]["spans"][0]["start_line"], 3);
    assert_eq!(all[0]["suggested_fixes"][0]["replacement"], "0");
    let limited = check(&["--json", "--max-errors", "1"], 1);
    assert_eq!(limited, serde_json::json!([all[0]]));
    let holes = check(&["--show-holes"], 1);
    assert_eq!(holes["holes"][0]["inferred"], "Int");

    std::fs::write(&file, format!("{next}{main}fn bad() -> Int {{ 0 }}\n")).expect("repair");
    assert_eq!(check(&["--show-holes"], 0), holes);
    let repaired = check(&["--json"], 0);
    assert_eq!(repaired[0]["code"], "E6003");

    // A stopped semantic check is the exception to the syntax-only diagnostics.
    let mut grows = String::from("fn main() -> Int { let a0 = 1;\n");
    for i in 0..20 {
        grows.push_str(&format!("let a{} = (a{i}, a{i});\n", i + 1));
    }
    grows.push_str("0 }\nfn broken(");
    std::fs::write(&file, grows).expect("growing type");
    let reported = check(&["--json"], 1);
    assert_eq!(reported[0]["code"], "E1381");
    assert_eq!(reported[1]["code"], "E1022");
}

#[test]
fn text_inference_uses_callers_across_modules() {
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("src");
    std::fs::create_dir(&src).expect("src");
    std::fs::write(
        dir.path().join("liyana.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n",
    )
    .unwrap();
    std::fs::write(
        src.join("util.liy"),
        "module app.util;\npub fn show(p: _) -> String { f\"{p}\" }\n",
    )
    .unwrap();
    let main = src.join("main.liy");
    std::fs::write(&main,
        "module app.main;\nimport app.util;\nfn run() -> String { util.show(4) }\nfn main() -> Int { 0 }\n").unwrap();
    let front = run_on_compiler_stack("text-types", || run_frontend(&main))
        .unwrap()
        .unwrap();
    assert!(!has_errors(&front.diagnostics), "{:?}", front.diagnostics);
    assert_eq!(front.typecheck.holes.len(), 1);
    assert_eq!(front.typecheck.holes[0].inferred, "Int");
    assert!(front.typecheck.holes[0].file.ends_with("util.liy"));
}
