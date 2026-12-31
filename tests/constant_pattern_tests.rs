//! Constants as patterns: `LIMIT => ..`, `codes.LIMIT => ..`, `Header::SIZE => ..` and
//! `LOW..=HIGH => ..`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use liyana::diagnostics::{Diagnostic, Severity};
use tempfile::{tempdir, TempDir};

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

/// A project with the modules `files`, such as `("items.codes", source)`. The entry is
/// the module `main`. The `module` lines are added.
fn project(files: &[(&str, &str)]) -> (TempDir, PathBuf) {
    let dir = tempdir().expect("tempdir");
    let manifest = "[package]\nname = \"items\"\nmain = \"src/main.liy\"\n";
    std::fs::write(dir.path().join("liyana.toml"), manifest).expect("write liyana.toml");
    let source_dir = dir.path().join("src");
    for (module, source) in files {
        let file = source_dir.join(format!("{}.liy", module.replace('.', "/")));
        std::fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
        let name = match *module {
            "main" => "items.main",
            module => module,
        };
        std::fs::write(file, format!("module {name};\n{source}")).expect("write source");
    }
    let entry = source_dir.join("main.liy");
    (dir, entry)
}

fn aic(args: &[&str], path: &Path) -> Output {
    Command::new(support::liyana())
        .args(args)
        .arg(path)
        .output()
        .expect("run aic")
}

fn assert_lines(files: &[(&str, &str)], expected: &[&str]) {
    let (_dir, entry) = project(files);
    let output = aic(&["run"], &entry);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines, expected, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

fn diagnostics_of(files: &[(&str, &str)]) -> Vec<Diagnostic> {
    let (_dir, entry) = project(files);
    let front = run_on_compiler_stack("items", move || run_frontend(&entry));
    let front = front.expect("start the checker").expect("run the checker");
    front.diagnostics
}

/// Checks that `source` has exactly these findings. Each has a code, the text of the
/// source from its first span on, and a part of its message or its help.
fn assert_findings(source: &str, expected: &[(&str, &str, &str)]) {
    let text = format!("module items.main;\n{source}");
    let diagnostics = diagnostics_of(&[("main", source)]);
    let mut found: Vec<_> = diagnostics
        .iter()
        .map(|diagnostic| {
            let span = diagnostic.spans.first().expect("a span");
            let shown = format!("{} | {}", diagnostic.message, diagnostic.help.join(" | "));
            (diagnostic.code.as_str(), &text[span.start..], shown)
        })
        .collect();
    found.sort_by_key(|(code, at, _)| (at.as_ptr(), *code));
    let matches = found.len() == expected.len()
        && (found.iter().zip(expected)).all(|((code, at, shown), (want, start, part))| {
            code == want && at.starts_with(start) && shown.contains(part)
        });
    assert!(matches, "found={found:#?}\nexpected={expected:#?}");
}

#[test]
fn a_constant_matches_its_value() {
    assert_lines(
        &[(
            "main",
            r##"
import std.io;
type Port = Int where 1 <= self && self <= 65535;
const LIMIT: Int = BASE * 2;
const BASE: Int = 5;
const LEAST: Int = -9223372036854775808;
const BYTE: UInt8 = 200u8;
const BIG: UInt128 = 340282366920938463463374607431768211455u128;
const ON: Bool = true;
const LETTER: Char = 'q';
const LAST: Char = 'z';
const WORD: String = "stop";
const HTTP: Int = 80;
const HTTPS: Port = Port(443);
struct Header { n: Int }
impl Header { const SIZE: Int = 12; }
enum Shape { Dot(Int), Text(String) }
fn number(n: Int) -> Int { match n { LEAST => 1, LIMIT => 2, Header::SIZE => 3, _ => 0 } }
fn byte(n: UInt8) -> Int { match n { ..=BYTE => 1, _ => 2 } }
fn big(n: UInt128) -> Int { match n { BIG => 1, _ => 2 } }
fn flag(b: Bool) -> Int { match b { ON => 1, false => 2 } }
fn letter(c: Char) -> Int { match c { LETTER..=LAST => 1, 'a'..LETTER => 2, _ => 3 } }
fn word(s: String) -> Int { match s { WORD => 1, _ => 2 } }
fn port(p: Port) -> Int { match p { HTTP => 1, HTTPS => 2, _ => 3 } }
fn shape(s: Shape) -> Int { match s { Dot(all @ (LIMIT | 0)) => all, Dot(_) => -1, Text(WORD) => 1, Text(_) => 2 } }
fn pair(p: (Int, Bool)) -> Int { match p { (LIMIT, ON) => 1, (BASE..LIMIT, _) => 2, _ => 3 } }
fn in_let(n: Int) -> Int { let Header::SIZE = n else { return 0; }; 1 }
fn main() -> Int effects { io } capabilities { io } {
    println_str(f"{number(-9223372036854775808)} {number(10)} {number(12)} {number(5)}");
    println_str(f"{byte(200u8)} {byte(201u8)} {big(340282366920938463463374607431768211455u128)} {big(1u128)}");
    println_str(f"{flag(true)} {flag(false)} {letter('q')} {letter('p')} {letter('A')}");
    println_str(f"{word("stop")} {word("go")} {port(Port(80))} {port(Port(443))} {port(Port(81))}");
    println_str(f"{shape(Dot(10))} {shape(Dot(3))} {shape(Text("stop"))} {shape(Text("a"))}");
    println_str(f"{pair((10, true))} {pair((9, false))} {pair((10, false))} {in_let(12)} {in_let(1)}");
    0
}
"##,
        )],
        &[
            "1 2 3 0",
            "1 2 1 2",
            "1 2 1 2 3",
            "1 2 1 2 3",
            "10 -1 1 2",
            "1 2 3 1 0",
        ],
    );
}

#[test]
fn a_constant_of_another_module_is_a_pattern() {
    let one = "const LIMIT: Int = 1;\nconst FIRST: Int = 10;\nconst LAST: Int = 19;\n";
    let two = "const LIMIT: Int = 2;\npub struct Header { n: Int }\nimpl Header { pub const SIZE: Int = 12; const HIDDEN: Int = 13; }\n";
    let main = r##"
import std.io;
import items.one;
import items.two;
enum Level { LIMIT, Other }
fn number(n: Int) -> Int {
    match n { one.LIMIT => 1, two.LIMIT => 2, FIRST..=LAST if n != 12 => 3, Header::SIZE => 4, _ => 0 }
}
fn level(l: Level) -> Int { match l { LIMIT => 1, Other => 2 } }
fn main() -> Int effects { io } capabilities { io } {
    println_str(f"{number(1)} {number(2)} {number(15)} {number(12)} {number(3)} {level(Level::LIMIT)} {level(Level::Other)}");
    0
}
"##;
    let files = [("main", main), ("items.one", one), ("items.two", two)];
    assert_lines(&files, &["1 2 3 4 0 1 2"]);

    let hidden = "import items.two;\nfn f(n: Int) -> Int { match n { Header::HIDDEN => 1, _ => 0 } }\nfn main() -> Int { f(1) }\n";
    let found = diagnostics_of(&[("main", hidden), ("items.two", two)]);
    let [diagnostic] = &found[..] else {
        panic!("{found:#?}");
    };
    assert_eq!(diagnostic.code, "E2102");
}

#[test]
fn missing_and_unreachable_arms_count_the_values_of_constants() {
    assert_findings(
        r##"
const LIMIT: Int = SAME;
const SAME: Int = 5;
const ON: Bool = true;
const HALF: UInt8 = 127u8;
const WORD: String = "a";
fn twice(n: Int) -> Int { match n { LIMIT => 1, SAME => 2, _ => 0 } }
fn inside(n: Int) -> Int { match n { 0..=9 => 1, LIMIT => 3, _ => 0 } }
fn text(s: String) -> Int { match s { WORD => 1, "a" => 4, _ => 0 } }
fn all(n: UInt8) -> Int { match n { ..=HALF => 1, 128.. => 2 } }
fn no_other(b: Bool) -> Int { match b { ON => 1 } }
fn rest(n: UInt8) -> Int { match n { 0..HALF => 1, 128.. => 2 } }
fn nested(o: Option[Bool]) -> Int { match o { Some(ON) => 1, None => 2 } }
fn empty(n: Int) -> Int { match n { LIMIT..=3 => 1, _ => 0 } }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1251",
                "SAME => 2",
                "'LIMIT' and 'SAME' have the same value 5",
            ),
            (
                "E1251",
                "LIMIT => 3",
                "earlier arms match its values, and 'LIMIT' is 5",
            ),
            ("E1251", "\"a\" => 4", "'WORD' is \"a\""),
            ("E1246", "match b { ON", "missing: false"),
            ("E1290", "match n { 0..HALF", "missing pattern `127`"),
            ("E1247", "match o", "Some(false)"),
            ("E1309", "LIMIT..=3", "`LIMIT..=3` matches no value"),
        ],
    );
}

#[test]
fn a_constant_with_another_type_is_one_error_with_one_fix() {
    let source = r##"
const SMALL: Int32 = 3;
const LARGE: Int = 3;
const WORD: String = "a";
const PART: Float = 0.5;
fn narrow(n: Int) -> Int { match n { SMALL => 1, _ => 0 } }
fn wide(value: Int32) -> Int { match value { LARGE => 1, _ => 0 } }
fn text(n: Int) -> Int { match n { WORD => 1, _ => 0 } }
fn float(x: Float) -> Int { match x { PART => 1, _ => 0 } }
fn range(n: Int) -> Int { match n { SMALL..=9 => 1, _ => 0 } }
fn main() -> Int { 0 }
"##;
    assert_findings(
        source,
        &[
            (
                "E1394",
                "SMALL => 1",
                "has the type 'Int32', but the matched value is 'Int'",
            ),
            (
                "E1394",
                "LARGE => 1",
                "`value if value as Int == LARGE => ..`",
            ),
            ("E1394", "WORD => 1", "use a constant of the type 'Int'"),
            ("E1394", "PART => 1", "value if value == PART"),
            ("E1394", "SMALL..=9", "has the type 'Int32'"),
        ],
    );

    // The fix makes a program that is right.
    let source = "const SMALL: Int32 = 3;\nfn f(n: Int) -> Int { match n { SMALL => 1, _ => 0 } }\nfn main() -> Int { f(3) - 1 }\n";
    let found = diagnostics_of(&[("main", source)]);
    let [fix] = &found[0].suggested_fixes[..] else {
        panic!("{found:#?}");
    };
    let text = format!("module items.main;\n{source}");
    let (start, end) = (fix.start.expect("start"), fix.end.expect("end"));
    let replacement = fix.replacement.as_deref().expect("replacement");
    let fixed = format!("{}{replacement}{}", &text[..start], &text[end..]);
    let fixed = fixed.trim_start_matches("module items.main;\n");
    assert_lines(&[("main", fixed)], &[]);
}

#[test]
fn the_matched_type_decides_between_a_constant_and_a_variant() {
    let source = r##"
const LIMIT: Int = 3;
enum Level { LIMIT, Other }
fn number(n: Int) -> Int { match n { LIMIT => 1, _ => 0 } }
fn level(l: Level) -> Int { match l { LIMIT => 2, Other => 0 } }
fn main() -> Int { number(3) + level(Level::LIMIT) - 3 }
"##;
    assert_lines(&[("main", source)], &[]);
    assert_findings(
        r##"
const LIMIT: Int = 3;
enum Level { LIMIT, Other }
enum Color { Red, Green }
fn text(s: String) -> Int { match s { LIMIT => 1, _ => 0 } }
fn color(c: Color) -> Int { match c { LIMIT => 2, _ => 0 } }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1394",
                "LIMIT => 1",
                "'LIMIT' is also a variant of 'Level'",
            ),
            (
                "E1394",
                "LIMIT => 2",
                "'LIMIT' is also a variant of 'Level'",
            ),
        ],
    );
}

#[test]
fn a_name_that_is_no_constant_stays_a_variable() {
    let source = "const limit: Int = 3;\nfn f(n: Int) -> Int { match n { limit => limit } }\nfn g(n: Int) -> Int { match n { other => other } }\nfn main() -> Int { f(0) + g(0) }\n";
    assert_findings(
        source,
        &[("E1393", "limit => limit", "is a new variable here")],
    );
    let found = diagnostics_of(&[("main", source)]);
    assert!(matches!(found[0].severity, Severity::Warning), "{found:#?}");
    assert_lines(&[("main", source)], &[]);

    assert_findings(
        r##"
const LIMIT: Int = 3;
fn unknown(n: Int) -> Int { match n { LIMTI => 1, _ => 0 } }
fn bound(n: Int) -> Int { match n { 0..LIMTI => 1, _ => 0 } }
trait Packet[T] { const SIZE: Int; }
fn generic[T: Packet](x: T, n: Int) -> Int { match n { T::SIZE => 1, _ => 0 } }
fn main() -> Int { 0 }
"##,
        &[
            ("E1245", "LIMTI => 1", "did you mean 'LIMIT'?"),
            ("E1394", "LIMTI => 1", "did you mean 'LIMIT'?"),
            ("E1245", "T::SIZE => 1", "value if value == T::SIZE"),
        ],
    );
}

#[test]
fn an_error_in_a_constant_is_reported_once() {
    assert_findings(
        "const BAD: Int = 1 / 0;\nfn f(n: Int) -> Int { match n { BAD => 1, 1 => 2, _ => 0 } }\nfn main() -> Int { f(1) }\n",
        &[("E1317", "1 / 0", "cannot be evaluated at compile time")],
    );
}
