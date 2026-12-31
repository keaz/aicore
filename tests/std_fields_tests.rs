//! What `std` keeps for itself (#495): the number of a file, a socket, a lock or another
//! resource, the memory of a `Vec`, and the functions that make a value out of a number.
//! No program can make a handle by hand (`E2102`), in whatever way it tries.

use std::path::Path;
use std::process::{Command, Output};

use liyana::ast::{Field, Item, Visibility};
use liyana::diagnostics::{Diagnostic, Severity};
use liyana::ownership::{COUNTED_TYPES, HANDLE_TYPES};
use tempfile::tempdir;

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

fn errors(source: &str) -> Vec<Diagnostic> {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    std::fs::write(&path, source).expect("write source");
    let front = run_on_compiler_stack("std_fields", move || run_frontend(&path))
        .expect("compiler thread")
        .expect("frontend");
    let is_error = |found: &Diagnostic| matches!(found.severity, Severity::Error);
    front.diagnostics.into_iter().filter(is_error).collect()
}

/// Each case: a name, a program, and for each error a text that it starts with.
fn check(cases: &[(&str, &str, &[&str])]) {
    for (name, source, expected) in cases {
        let found: Vec<String> = errors(source)
            .iter()
            .map(|error| format!("{} {}", error.code, error.message))
            .collect();
        let as_expected = found.len() == expected.len()
            && found.iter().zip(*expected).all(|(a, b)| a.starts_with(b));
        assert!(as_expected, "{name}: {found:#?}\n{source}");
    }
}

fn aic(args: &[&str], dir: &Path) -> Output {
    Command::new(support::liyana())
        .args(args)
        .current_dir(dir)
        .env("LIYANA_BACKTRACE", "0")
        .output()
        .expect("run aic")
}

struct Closed {
    module: String,
    name: String,
    type_params: usize,
    field: String,
}

/// The first field of each struct of `std` that only `std` can use, without those of
/// `Vec`, whose length a program can read.
fn closed_fields() -> Vec<Closed> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("std");
    let mut closed = Vec::new();
    for entry in std::fs::read_dir(root).expect("read std") {
        let path = entry.expect("entry of std").path();
        if path.extension().is_none_or(|it| it != "aic") {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("read a module of std");
        let (program, _) = support::library::parser::parse(&source, &path.to_string_lossy());
        let program = program.expect("parse a module of std");
        let module = program.module.expect("name of a module of std").path;
        for item in program.items {
            let Item::Struct(it) = item else { continue };
            let is_closed = |field: &&Field| field.visibility == Visibility::Crate;
            if let Some(field) = it.fields.iter().find(is_closed) {
                closed.push(Closed {
                    module: module.join("."),
                    name: it.name,
                    type_params: it.generics.len(),
                    field: field.name.clone(),
                });
            }
        }
    }
    closed.retain(|it| it.name != "Vec");
    closed
}

/// The list comes from the sources of `std`, and it has every type that the compiler
/// closes or counts. So a new one cannot leave its number open.
#[test]
fn a_program_cannot_make_or_look_into_a_handle() {
    let closed = closed_fields();
    let names: Vec<&str> = closed.iter().map(|it| it.name.as_str()).collect();
    for name in HANDLE_TYPES.iter().chain(COUNTED_TYPES) {
        // The compiler makes an `Async`. It is no struct.
        assert!(*name == "Async" || names.contains(name), "{name}");
    }

    for it in &closed {
        let Closed { name, field, .. } = it;
        let ty = match it.type_params {
            0 => name.clone(),
            n => format!("{name}[{}]", vec!["Int"; n].join(", ")),
        };
        let source = format!(
            "import std.map;
import {};
fn id(n: Ref[Int]) -> () {{ () }}
fn makes() -> {ty} {{ {name} {{ {field}: 0 }} }}
fn makes_inside() -> Option[{ty}] {{ Some({name} {{ {field}: 0 }}) }}
fn reads(x: {ty}) -> () {{ let n = x.{field}; }}
fn lends(x: {ty}) -> () {{ id(&x.{field}); }}
fn writes(x: {ty}) -> () {{ let mut y = x; y.{field} = 0; }}
fn matches(x: {ty}) -> () {{ match x {{ {name} {{ {field}: n, .. }} => () }} }}
fn in_a_closure(x: {ty}) -> () {{ let f = || -> () {{ let n = x.{field}; }}; f(); }}
impl {ty} {{ fn forged() -> {ty} {{ {name} {{ {field}: 0 }} }} }}
fn main() -> Int {{ 0 }}
",
            it.module
        );
        // A type with two closed fields can name the other one.
        let literal = format!("a program cannot make a '{name}' by hand: its field '");
        let used = format!("field '{name}.{field}' belongs to `std`, and a program cannot use it");
        let found: Vec<String> = errors(&source)
            .iter()
            .map(|error| format!("{} {}", error.code, error.message))
            .collect();
        for (message, count) in [(literal, 3), (used, 5)] {
            let message = format!("E2102 {message}");
            let times = found
                .iter()
                .filter(|text| text.starts_with(&message))
                .count();
            assert_eq!(times, count, "{message}: {found:#?}\n{source}");
        }
        assert_eq!(found.len(), 8, "{found:#?}\n{source}");
    }
}

#[test]
fn no_other_way_leads_to_a_handle() {
    check(&[
        (
            "JSON",
            "import std.fs;\nimport std.json;\nfn f() -> Result[FileHandle, JsonError] { json.decode_with(json.parse(\"{}\")?, None()) }\nfn main() -> Int { 0 }",
            &["E1319 "],
        ),
        (
            "a default value",
            "import std.fs;\nfn f() -> FileHandle { FileHandle::default() }\nfn main() -> Int { 0 }",
            &["E1218 "],
        ),
        (
            "a derived default value",
            "import std.fs;\n#[derive(Default)]\nstruct Log { file: FileHandle }\nfn main() -> Int { 0 }",
            &["E1358 "],
        ),
        (
            "a derived generator for tests",
            "import std.fs;\nimport std.testing;\n#[derive(Arbitrary)]\nstruct Log { file: FileHandle }\nfn main() -> Int { 0 }",
            &["E1359 "],
        ),
        (
            "a C function that returns one",
            "import std.net;\nextern \"C\" fn dup(fd: Int32) -> TcpStream effects { net };\nfn main() -> Int { 0 }",
            &["E2123 "],
        ),
        (
            "a C function that gets one",
            "import std.net;\nextern \"C\" fn number(s: TcpStream) -> Int32 effects { net };\nfn main() -> Int { 0 }",
            &["E2123 "],
        ),
        (
            "a cast",
            "import std.net;\nfn f() -> TcpStream { 3 as TcpStream }\nfn main() -> Int { 0 }",
            &["E1305 "],
        ),
        (
            "the former function for a number",
            "import std.net;\nfn f() -> () { let _ = net.tcp_stream(3); }\nfn main() -> Int { 0 }",
            &["E1218 "],
        ),
        (
            "an intrinsic of `std`",
            "import std.net;\nfn f(s: TcpStream) -> TcpStream { aic_net_own_handle_intrinsic(s) }\nfn main() -> Int { 0 }",
            &["E2102 "],
        ),
        (
            "a value behind an `Arc`, which keeps it",
            "import std.concurrent;\nimport std.net;\nfn f(shared: Arc[TcpStream]) -> () effects { net, concurrency } capabilities { net, concurrency } { let Ok(own) = arc_get(shared) else { return (); }; let _ = tcp_close(own); }\nfn main() -> Int { 0 }",
            &["E1327 "],
        ),
    ]);
}

/// A second name for a connection was the way to share it.
#[test]
fn the_help_says_how_to_share_a_connection() {
    let recipe = "docs/agent-recipes/memory-ownership.md#share-one-connection";
    let text = std::fs::read_to_string("docs/agent-recipes/memory-ownership.md").expect("recipe");
    assert!(text.contains("\n## Share One Connection\n"));
    for (module, name, what) in [
        ("net", "TcpStream", "a connection"),
        ("tls", "TlsStream", "a connection"),
        ("net", "UdpSocket", "a socket"),
        ("fs", "FileHandle", "a file"),
    ] {
        let help = format!(
            "to share {what} between several values, keep it in a `Mutex[{name}]`: see {recipe}"
        );
        let source = format!(
            "import std.{module};\nfn id(x: {name}) -> Int {{ x.handle }}\nfn second(n: Int) -> {name} {{ {name} {{ handle: n }} }}\nfn main() -> Int {{ 0 }}"
        );
        let found = errors(&source);
        assert_eq!(found.len(), 2, "{found:#?}");
        for error in &found {
            assert!(error.help.contains(&help), "{error:#?}");
        }
    }
    // Copies of a lock or a channel share it already.
    let found = errors(
        "import std.concurrent;\nfn id(x: Sender[Int]) -> Int { x.handle }\nfn main() -> Int { 0 }",
    );
    assert!(!found[0].help.join(" ").contains("to share"), "{found:#?}");
}

/// A payload number stands for a value of any type. A program that could read one with
/// another type would take the memory of one type for the other.
#[test]
fn the_functions_for_payload_numbers_are_for_std() {
    let main = "\nfn main() -> Int { 0 }";
    for call in [
        "decode_payload_for_mutex(3, m)",
        "concurrent.decode_payload_for_mutex(3, m)",
        "decode_rwlock_read_payload(w, 3)",
    ] {
        let source = format!(
            "import std.concurrent;\nfn f(m: Mutex[Int], w: RwLock[Int]) -> () effects {{ concurrency }} capabilities {{ concurrency }} {{ let _ = {call}; }}{main}"
        );
        let found = errors(&source);
        assert_eq!(found.len(), 1, "{call}: {found:#?}");
        assert_eq!(found[0].code, "E2102", "{call}: {found:#?}");
        let message = &found[0].message;
        assert!(message.contains("belongs to `std`"), "{call}: {message}");
    }
    check(&[(
        "as a value",
        "import std.concurrent;\nfn main() -> Int { let f = decode_payload_for_mutex; 0 }",
        &["E2102 symbol 'std.concurrent.decode_payload_for_mutex' belongs to `std`"],
    )]);
}

#[test]
fn only_std_changes_the_length_of_a_vector() {
    let change = "E2102 a program cannot change '";
    let cases: &[(&str, &str, &[&str])] = &[
        ("reads", "fn f(v: Vec[Int]) -> Int { let n = v.len; n + size(&v.len) }", &[]),
        ("an assignment", "fn f() -> () { let mut v = [1]; v.len = 9; }", &[change]),
        ("a step", "fn f() -> () { let mut v = [1]; v.len += 1; }", &[change]),
        ("a field", "struct Bag { items: Vec[Int] }\nfn f(b: RefMut[Bag]) -> () { b.items.len = 9; }", &[change]),
        ("a reference", "fn set(n: RefMut[Int]) -> () { *n = 9; }\nfn f() -> () { let mut v = [1]; set(&mut v.len); }", &[change]),
        ("the memory", "fn f(v: Vec[Int]) -> Int { v.cap }", &["E2102 field 'Vec.cap' belongs to `std`"]),
        ("a literal", "fn f() -> Vec[Int] { Vec { ptr: 0, len: 3, cap: 3 } }", &["E2102 a program cannot make a 'Vec' by hand"]),
    ];
    let sources: Vec<String> = (cases.iter())
        .map(|(_, body, _)| {
            format!("import std.vec;\nfn size(n: Ref[Int]) -> Int {{ *n }}\n{body}\nfn main() -> Int {{ 0 }}")
        })
        .collect();
    let cases: Vec<_> = (cases.iter().zip(&sources))
        .map(|((name, _, expected), source)| (*name, source.as_str(), *expected))
        .collect();
    check(&cases);

    // A type of the program has its own rules.
    check(&[(
        "a type of the program",
        "struct Row { len: Int, handle: Int }\nfn main() -> Int { let mut r = Row { len: 1, handle: 2 }; r.len = 3; r.handle = 4; r.len - 3 }",
        &[],
    )]);
}

/// The message names what makes a value, and `liyana diag apply-fixes` changes the arm of
/// a `match` that has none. Only `main` has an obvious way out.
#[test]
fn apply_fixes_leaves_main_where_there_is_no_file() {
    let source = r#"import std.fs;
import std.io;

fn size(path: String) -> Int effects { fs } capabilities { fs } {
    match open_read(path) {
        Ok(file) => match file_read_line(file) { Ok(_) => 1, Err(_) => 0 },
        Err(_) => -1,
    }
}

fn main() -> Int effects { io, fs } capabilities { io, fs } {
    let file = match open_read("missing.txt") {
        Ok(opened) => opened,
        Err(_) => FileHandle { handle: 0 },
    };
    print_int(size("missing.txt"));
    match file_close(file) { Ok(_) => 0, Err(_) => 2 }
}
"#;
    let found = errors(source);
    assert_eq!(found.len(), 1, "{found:#?}");
    let help = found[0].help.join("\n");
    assert!(help.contains("`fs.open_read(..)`"), "{help}");
    assert!(help.contains("`return 1`"), "{help}");

    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    std::fs::write(&path, source).expect("write source");
    let fixed = aic(&["diag", "apply-fixes", "main.aic"], dir.path());
    assert!(fixed.status.success(), "{fixed:?}");
    let text = std::fs::read_to_string(&path).expect("read source");
    assert!(text.contains("Err(_) => return 1,"), "{text}");
    assert!(errors(&text).is_empty(), "{text}");
    let output = aic(&["run", "--check-leaks", "main.aic"], dir.path());
    assert_eq!(output.status.code(), Some(1), "{output:?}");

    // In another function, in a closure and outside of a failed arm the program decides.
    for body in [
        "fn open() -> FileHandle effects { fs } capabilities { fs } { match open_read(\"a\") { Ok(f) => f, Err(_) => FileHandle { handle: 0 } } }\nfn main() -> Int { 0 }",
        "fn main() -> Int effects { fs } capabilities { fs } { let open = || -> FileHandle { match open_read(\"a\") { Ok(f) => f, Err(_) => FileHandle { handle: 0 } } }; let _f = open(); 0 }",
        "fn main() -> Int { let f = FileHandle { handle: 0 }; 0 }",
    ] {
        let found = errors(&format!("import std.fs;\n{body}\n"));
        assert_eq!(found.len(), 1, "{body}: {found:#?}");
        assert!(found[0].suggested_fixes.is_empty(), "{body}: {found:#?}");
    }
}

/// The result of an accept is the connection, with an owner that closes it. Before, it
/// was a number.
#[test]
#[cfg(not(target_os = "windows"))]
fn an_accept_gives_the_connection_and_no_number() {
    let source = r#"
import std.io;
import std.net;
import std.vec;

async fn first(listener: TcpListener) -> Result[TcpStream, NetError] effects { net, concurrency } capabilities { net, concurrency } {
    await async_accept_submit(listener, 2000)
}

fn connected(addr: String) -> Bool effects { net } capabilities { net } {
    match tcp_connect(addr, 1000) { Ok(_) => true, Err(_) => false }
}

async fn main() -> Int effects { io, net, concurrency, time } capabilities { io, net, concurrency, time } {
    let a = match tcp_listen("127.0.0.1:0") { Ok(l) => l, Err(_) => return 1 };
    let b = match tcp_listen("127.0.0.1:0") { Ok(l) => l, Err(_) => return 1 };
    let addr_a = match tcp_local_addr(a) { Ok(l) => l, Err(_) => return 1 };
    let addr_b = match tcp_local_addr(b) { Ok(l) => l, Err(_) => return 1 };
    // await in a function and in main
    let c = match tcp_listen("127.0.0.1:0") { Ok(l) => l, Err(_) => return 1 };
    let addr_c = match tcp_local_addr(c) { Ok(l) => l, Err(_) => return 1 };
    let c1 = match tcp_connect(addr_c, 1000) { Ok(c) => c, Err(_) => return 2 };
    match await first(c) { Ok(s) => println_int(match tcp_close(s) { Ok(_) => 1, Err(_) => 0 }), Err(_) => println_int(0) };
    let c2 = match tcp_connect(addr_a, 1000) { Ok(c) => c, Err(_) => return 2 };
    let got = await async_accept_submit(a, 2000);
    println_int(match got { Ok(s) => match tcp_peer_addr(s) { Ok(p) => if p == (match tcp_local_addr(c2) { Ok(x) => x, Err(_) => "?" }) { 2 } else { 0 }, Err(_) => 0 }, Err(_) => 0 });
    // time
    println_int(match await async_accept_submit(a, 30) { Ok(_) => 0, Err(Timeout) => 3, Err(_) => 9 });
    // poll, cancel
    let op = match async_accept_submit(a, 2000) { Ok(o) => o, Err(_) => return 3 };
    println_int(match async_poll_accept(op) { Ok(None) => 4, Ok(_) => 0, Err(_) => 9 });
    println_int(match async_cancel_accept(op) { Ok(true) => 5, Ok(_) => 0, Err(_) => 9 });
    println_int(match async_wait_accept(op, 100) { Ok(_) => 0, Err(Cancelled) => 6, Err(_) => 9 });
    // many
    let o1 = match async_accept_submit(a, 2000) { Ok(o) => o, Err(_) => return 3 };
    let o2 = match async_accept_submit(b, 2000) { Ok(o) => o, Err(_) => return 3 };
    let c3 = match tcp_connect(addr_b, 1000) { Ok(c) => c, Err(_) => return 2 };
    println_int(match async_wait_any_accept(o1, o2, 1000) { Ok(sel) => if sel.index == 1 { match tcp_peer_addr(sel.stream) { Ok(p) => if p == (match tcp_local_addr(c3) { Ok(x) => x, Err(_) => "?" }) { 7 } else { 0 }, Err(_) => 0 } } else { 0 }, Err(_) => 0 });
    println_int(match async_wait_many_accept([o1], 20) { Ok(_) => 0, Err(Timeout) => 8, Err(_) => 0 });
    println_int(match async_wait_many_accept([], 20) { Ok(_) => 0, Err(InvalidInput) => 9, Err(_) => 0 });
    // not waited: a connection that came is closed
    let o3 = match async_accept_submit(b, 2000) { Ok(o) => o, Err(_) => return 3 };
    println_int(if connected(addr_b) { 10 } else { 0 });
    match async_accept(a, 20) { Ok(_) => println_int(0), Err(Timeout) => println_int(11), Err(_) => println_int(0) };
    0
}
"#;
    let dir = tempdir().expect("tempdir");
    std::fs::write(dir.path().join("main.aic"), source).expect("write source");
    let output = aic(&["run", "--check-leaks", "main.aic"], dir.path());
    let lines: Vec<String> = (1..=11).map(|n| n.to_string()).collect();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout.lines().collect::<Vec<_>>(), lines, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}
