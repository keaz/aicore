//! Code with many levels, and long code without levels. The compiler accepts it or says
//! that it has too many levels. It never crashes, and never runs without an end.

use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tempfile::tempdir;

mod support;

/// Far more than any of the programs needs, also in a build without optimization and on a
/// machine with other work.
const LIMIT: Duration = Duration::from_secs(120);

struct Ran {
    code: Option<i32>,
    output: String,
}

/// Waits for the end of `child`, and ends it after [`LIMIT`].
fn finish(mut child: Child, what: &str) -> Ran {
    let mut stdout = child.stdout.take().expect("stdout");
    let mut stderr = child.stderr.take().expect("stderr");
    let errors = std::thread::spawn(move || {
        let mut text = Vec::new();
        stderr.read_to_end(&mut text).expect("read stderr");
        text
    });
    let output = std::thread::spawn(move || {
        let mut text = Vec::new();
        stdout.read_to_end(&mut text).expect("read stdout");
        text
    });
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait") {
            break status;
        }
        if start.elapsed() > LIMIT {
            child.kill().expect("end the program");
            child.wait().expect("wait for the end");
            panic!("{what} still ran after {LIMIT:?}");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let mut text = output.join().expect("stdout");
    text.extend(errors.join().expect("stderr"));
    Ran {
        code: status.code(),
        output: String::from_utf8_lossy(&text).into_owned(),
    }
}

fn aic(folder: &Path, args: &[&str]) -> Ran {
    let mut command = Command::new(support::liyana());
    command.args(args).current_dir(folder);
    command.env(
        "LIYANA_STD_ROOT",
        concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
    );
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    finish(command.spawn().expect("start aic"), &args.join(" "))
}

/// Runs `liyana <args>` on a file `t.aic` with `source`.
fn on_source(source: &str, args: &[&str]) -> Ran {
    let folder = tempdir().expect("temporary folder");
    fs::write(folder.path().join("t.aic"), source).expect("write the source");
    aic(folder.path(), args)
}

/// The number of errors in the output of `liyana check`, and the text of the first.
fn first_error(output: &str) -> (usize, &str) {
    let mut errors = output.lines().filter(|line| line.starts_with("error["));
    let first = errors.next().unwrap_or_default();
    (usize::from(!first.is_empty()) + errors.count(), first)
}

fn within(open: &str, count: usize, code: &str, close: &str) -> String {
    format!("{}{code}{}", open.repeat(count), close.repeat(count))
}

/// A program with `code` as the last expression of a function with an `Int` and a `Bool`.
fn body(code: &str) -> String {
    format!(
        "module t;\nfn f(a: Int, b: Bool) -> Int {{\n    {code}\n}}\nfn main() -> Int {{ 0 }}\n"
    )
}

/// Each way in which the text of a program can make levels, with a number of levels that is
/// accepted and one that is not. The names are only for the messages.
type Form = (&'static str, usize, usize, fn(usize) -> String);

const DEEP: &[Form] = &[
    ("parentheses", 1_900, 2_100, |n| {
        body(&within("(", n, "a", ")"))
    }),
    ("a chain of `+`", 1_900, 2_100, |n| {
        body(&("a".to_string() + &" + 1".repeat(n)))
    }),
    ("a chain of `&&`", 1_900, 2_100, |n| {
        body(&format!("if b{} {{ 1 }} else {{ 0 }}", " && b".repeat(n)))
    }),
    ("minus signs", 1_900, 2_100, |n| {
        body(&("- ".repeat(n) + "a"))
    }),
    ("exclamation marks", 1_900, 2_100, |n| {
        body(&format!("if {}b {{ 1 }} else {{ 0 }}", "!".repeat(n)))
    }),
    ("`else if`", 1_900, 2_100, |n| {
        body(&("if a == 0 { 1 } else ".repeat(n) + "{ 2 }"))
    }),
    ("`else if let`", 1_900, 2_100, |n| {
        body(&("if let 1 = a { 1 } else ".repeat(n) + "{ 2 }"))
    }),
    ("blocks", 490, 510, |n| body(&within("{ ", n, "a", " }"))),
    ("`if` in `if`", 490, 510, |n| {
        body(&within("if b { ", n, "a", " } else { 0 }"))
    }),
    ("loops", 64, 66, |n| {
        body(&(within("while b { ", n, "let _ = a;", " break; };") + " a"))
    }),
    ("`match` in `match`", 900, 2_100, |n| {
        body(&within("match a { _ => ", n, "a", " }"))
    }),
    ("calls in calls", 900, 2_100, |n| {
        body(&within("f(", n, "a", ", b)"))
    }),
    ("closures", 200, 2_100, |n| {
        body(&format!("let c = {}1;\n    a", "|x: Int| ".repeat(n)))
    }),
    ("types", 200, 300, |n| {
        format!(
            "module t;\nfn f(a: {}) -> Int {{ 0 }}\n",
            within("Option[", n, "Int", "]")
        )
    }),
    ("tuple types", 200, 300, |n| {
        format!(
            "module t;\nfn f(a: {}) -> Int {{ 0 }}\n",
            within("(", n, "Int", ", Int)")
        )
    }),
    ("function types", 200, 300, |n| {
        format!(
            "module t;\nfn f(a: {}Int) -> Int {{ 0 }}\n",
            "Fn(Int) -> ".repeat(n)
        )
    }),
];

#[test]
fn deep_code_is_accepted_or_has_too_many_levels() {
    for (name, accepted, refused, form) in DEEP {
        let checked = on_source(&form(*accepted), &["check", "t.aic"]);
        let (_, first) = first_error(&checked.output);
        assert_eq!((checked.code, first), (Some(0), ""), "{accepted} {name}");

        // Nothing after the limit is read, so there is no other error.
        let checked = on_source(&form(*refused), &["check", "t.aic"]);
        let (count, first) = first_error(&checked.output);
        assert!(
            first.starts_with("error[E1381]"),
            "{refused} {name}: {first}"
        );
        assert_eq!(
            (checked.code, count),
            (Some(1), 1),
            "{refused} {name}: {first}"
        );
    }
}

#[test]
fn the_formatter_and_the_other_tools_have_the_same_limit() {
    for (name, accepted, refused, form) in DEEP {
        // `fmt --check` ends with 1 for code that it would write in another way.
        let formatted = on_source(&form(*accepted), &["fmt", "--check", "t.aic"]);
        assert!(matches!(formatted.code, Some(0 | 1)), "{accepted} {name}");
        assert!(!formatted.output.contains("error["), "{accepted} {name}");
        let formatted = on_source(&form(*refused), &["fmt", "--check", "t.aic"]);
        assert_eq!(formatted.code, Some(1), "{refused} {name}");
        assert!(formatted.output.contains("E1381"), "{refused} {name}");
    }
    // Each level of the code is a level of the JSON, and once was an indentation of its own.
    let chain = body(&("a".to_string() + &" + 1".repeat(1_900)));
    let json = on_source(&chain, &["ir", "t.aic", "--emit", "json"]);
    assert_eq!(json.code, Some(0));
    assert!(
        json.output.len() < 20_000_000,
        "{} bytes",
        json.output.len()
    );
}

#[test]
fn the_syntax_tree_of_deep_code_is_indented_for_100_levels() {
    let chain = body(&["a"; 150].join(" + "));
    let ast = on_source(&chain, &["ast", "t.aic", "--json"]);
    assert_eq!(ast.code, Some(0), "{}", ast.output);
    // The brackets give the level of each line. So only spaces are missing, and the value is
    // the one of a text with an indentation for all levels.
    let (mut level, mut deepest) = (0_usize, 0);
    for line in ast.output.lines() {
        let code = line.trim_start_matches(' ');
        if code.starts_with(['}', ']']) {
            level -= 1;
        }
        assert_eq!(line.len() - code.len(), 2 * level.min(100), "{line}");
        if code.ends_with(['{', '[']) {
            level += 1;
        }
        deepest = deepest.max(level);
    }
    assert_eq!(level, 0);
    assert!(deepest > 150, "{deepest}");
}

/// Chains as a generator of code writes them, with the value of the program in the output.
#[test]
fn long_chains_run() {
    let source = format!(
        "module t;\nimport std.io;\nimport std.string;\n\
         struct P {{ x: Int }}\n\
         impl P {{ fn next(self) -> P {{ P {{ x: self.x + 1 }} }} }}\n\
         fn pick(a: Int) -> Int {{ {branches}{{ 0 - 1 }} }}\n\
         fn main() -> Int effects {{ io }} capabilities {{ io }} {{\n\
         let one = 1;\n    print_int(0{sum});\n\
         print_int(string.len(\"\"{text}));\n\
         print_int(string.len(f\"{template}\"));\n\
         print_int(P {{ x: 0 }}{calls}.x);\n\
         print_int(pick(1899));\n    0\n}}\n",
        branches = (0..1_900)
            .map(|at| format!("if a == {at} {{ {} }} else ", at * 2))
            .collect::<String>(),
        sum = " + one".repeat(1_900),
        text = " + \"ab\"".repeat(1_900),
        template = "{one}x".repeat(4_000),
        calls = ".next()".repeat(900),
    );
    let ran = on_source(&source, &["run", "t.aic"]);
    assert_eq!(ran.output, "1900\n3800\n8000\n900\n3798\n");
    assert_eq!(ran.code, Some(0));
}

/// The receiver of a call was checked twice, so the time doubled with each call.
#[test]
fn a_chain_of_calls_is_checked_once() {
    let source = |calls: usize| {
        let method = "impl P { fn next(self) -> Result[P, Int] { Ok(self) } }";
        let chain = ".next()?".repeat(calls);
        format!(
            "module t;\nstruct P {{ x: Int }}\n{method}\n\
             fn f(p: P) -> Result[P, Int] {{ Ok(p{chain}) }}\nfn main() -> Int {{ 0 }}\n"
        )
    };
    let checked = on_source(&source(600), &["check", "t.aic"]);
    assert_eq!(
        (checked.code, first_error(&checked.output)),
        (Some(0), (0, ""))
    );
}

/// None of them has a level more than the short form of the program.
#[test]
fn long_code_without_levels_is_accepted() {
    let numbered =
        |count: usize, part: fn(usize) -> String| (0..count).map(part).collect::<String>();
    let list = |count: usize, part: fn(usize) -> String| {
        (0..count).map(part).collect::<Vec<_>>().join(", ")
    };
    let sources = [
        ("elements", {
            let list = list(4_000, |at| at.to_string());
            format!("module t;\nimport std.vec;\nfn main() -> Int {{ let a = [{list}]; a[0] }}\n")
        }),
        ("arms", {
            let arms = numbered(4_000, |at| format!("{at} => {at}, "));
            body(&format!("match a {{ {arms}_ => 0 }}"))
        }),
        (
            "statements",
            body(&(numbered(4_000, |at| format!("let _a{at} = {at};\n    ")) + "a")),
        ),
        ("structs", {
            let structs = numbered(4_000, |at| {
                format!("struct S{at} {{ a: Int, b: String }}\n")
            });
            format!("module t;\n{structs}fn main() -> Int {{ 0 }}\n")
        }),
        ("alternatives", {
            let alternatives = numbered(4_000, |at| format!("{at} | "));
            body(&format!("match a {{ {alternatives}4000 => 1, _ => 0 }}"))
        }),
        ("structs in structs", {
            let structs = numbered(2_000, |at| format!("struct S{} {{ a: S{at} }}\n", at + 1));
            format!("module t;\nstruct S0 {{ a: Int }}\n{structs}fn main() -> Int {{ 0 }}\n")
        }),
        ("aliases of aliases", {
            let aliases = numbered(200, |at| format!("type A{} = A{at};\n", at + 1));
            format!("module t;\ntype A0 = Int;\n{aliases}fn f(a: A200) -> Int {{ a }}\nfn main() -> Int {{ f(0) }}\n")
        }),
    ];
    for (name, source) in sources {
        let checked = on_source(&source, &["check", "t.aic"]);
        assert_eq!(
            (checked.code, first_error(&checked.output)),
            (Some(0), (0, "")),
            "{name}"
        );
    }
}

/// A short program can have a type that is far longer than the program.
#[test]
fn a_type_that_grows_has_a_limit() {
    let doubled = |open: &str, close: &str| {
        // Each name has twice the type of the one before.
        let line = |at: usize| format!("{open}{at} = (a{0}, a{0});{close}", at - 1);
        (1..=40).map(line).collect::<String>()
    };
    let lets = doubled("    let a", "\n");
    let aliases = doubled("type A", "\n")
        .replace("(a", "(A")
        .replace(", a", ", A");
    let tuple = within("(", 300, "1", ", 1)");
    let list = within("[", 300, "1", "]");
    // The place is the one of the first type that is too large.
    let sources = [
        (
            16,
            format!("module t;\nfn main() -> Int {{\n    let a0 = 1;\n{lets}    0\n}}\n"),
        ),
        (15, {
            let main = "fn f(a: A40) -> Int { 0 }\nfn main() -> Int { 0 }";
            format!("module t;\ntype A0 = Int;\n{aliases}{main}\n")
        }),
        (3, body(&format!("let c = {tuple};\n    a"))),
        (4, {
            let main = format!("fn main() -> Int {{\n    let a = {list};\n    0\n}}");
            format!("module t;\nimport std.vec;\n{main}\n")
        }),
    ];
    for (line, source) in sources {
        let start = &source[..source.len().min(80)];
        let checked = on_source(&source, &["check", "t.aic"]);
        let (count, first) = first_error(&checked.output);
        assert!(first.starts_with("error[E1381]"), "{first}\n{start}");
        assert_eq!((checked.code, count), (Some(1), 1), "{first}\n{start}");
        let place = checked.output.lines().find(|line| line.contains("--> "));
        let is_there = place.is_some_and(|place| place.contains(&format!("t.aic:{line}:")));
        assert!(is_there, "line {line}, not {place:?}\n{start}");
    }
}

/// The time of the search for the last use of each value grew with a power of the number of
/// loops in each other.
#[test]
fn loops_in_loops_are_compiled() {
    let nest = |open: &str, close: &str| {
        let code = within(open, 40, "count = count + 1;", close);
        format!(
            "module t;\nimport std.io;\nfn main() -> Int effects {{ io }} capabilities {{ io }} {{\n    let mut count = 0;\n    \
             {code}\n    print_int(count);\n    0\n}}\n"
        )
    };
    for source in [
        nest("for _ in 0..1 { ", " };"),
        nest("loop { ", " break; };"),
    ] {
        let ran = on_source(&source, &["run", "t.aic"]);
        assert_eq!((ran.code, ran.output.as_str()), (Some(0), "1\n"));
    }
}

/// The cases of `compile-fail` are checked on threads of their own.
#[test]
fn a_test_with_deep_code_does_not_crash() {
    let folder = tempdir().expect("temporary folder");
    let write = |name: &str, text: String| {
        let file = folder.path().join(name);
        fs::create_dir_all(file.parent().expect("a folder")).expect("make the folder");
        fs::write(file, text).expect("write the source");
    };
    let deep = "a".to_string() + &" + 1".repeat(1_900);
    write(
        "compile-fail/deep.aic",
        body(&format!("let c: Bool = {deep};\n    a")),
    );
    write(
        "compile-fail/too_deep.aic",
        body(&within("(", 5_000, "a", ")")),
    );
    let test = format!("#[test]\nfn deep() -> () {{ let a = 1; assert({deep} == 1901); }}");
    write(
        "attributes.aic",
        format!("module t;\n{test}\nfn main() -> Int {{ 0 }}\n"),
    );
    let tested = aic(folder.path(), &["test", "."]);
    assert!(
        tested.output.contains("passed=3 failed=0"),
        "{}",
        tested.output
    );
    assert_eq!(tested.code, Some(0));
}

/// The server reads what somebody types, also when it is no program.
#[test]
fn the_language_server_goes_on_after_deep_code() {
    let folder = tempdir().expect("temporary folder");
    let uri = |name: &str| format!("file://{}", folder.path().join(name).to_string_lossy());
    let mut input = Vec::new();
    let mut send = |message: Value| {
        let text = message.to_string();
        write!(input, "Content-Length: {}\r\n\r\n{text}", text.len()).expect("write");
    };
    let params = json!({"rootUri": uri(""), "capabilities": {}});
    send(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": params}));
    let texts = [
        ("deep.aic", body(&within("(", 1_900, "a", ")"))),
        ("too_deep.aic", body(&within("(", 5_000, "a", ")"))),
        ("open.aic", body(&"[ { ( ".repeat(5_000))),
        ("wrong.aic", body("b")),
    ];
    for (name, text) in &texts {
        fs::write(folder.path().join(name), text).expect("write the source");
        let document = json!({"uri": uri(name), "languageId": "aic", "version": 1, "text": text});
        let params = json!({"textDocument": document});
        send(json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": params}));
        let params = json!({
            "textDocument": {"uri": uri(name)},
            "options": {"tabSize": 4, "insertSpaces": true},
        });
        send(
            json!({"jsonrpc": "2.0", "id": 2, "method": "textDocument/formatting", "params": params}),
        );
    }
    send(json!({"jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": null}));

    let mut server = Command::new(support::liyana());
    server.arg("lsp").current_dir(folder.path());
    server.env(
        "LIYANA_STD_ROOT",
        concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
    );
    server
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut server = server.spawn().expect("start the server");
    let mut stdin = server.stdin.take().expect("stdin");
    // The server answers while it reads, so both have to go on at the same time.
    let writer = std::thread::spawn(move || {
        // A server that crashed reads nothing more. The end of it is what the test looks at.
        let _ = stdin.write_all(&input);
    });
    let ran = finish(server, "lsp");
    writer.join().expect("write to the server");
    assert_eq!(
        ran.code,
        Some(0),
        "{}",
        &ran.output[..ran.output.len().min(2_000)]
    );
    // The answer for the last file and the one for `shutdown` came.
    assert!(ran.output.contains("\"id\":3"));
    assert!(ran.output.contains("wrong.aic"));
}
