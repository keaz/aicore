//! `newtype UserId = Int;`, `let UserId(n) = id;`, and tuple structs in constants (#494).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use liyana::diagnostics::Diagnostic;
use tempfile::{tempdir, TempDir};

#[path = "newtype_tests/facts.rs"]
mod facts;
#[path = "newtype_tests/refinements.rs"]
mod refinements;
mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

/// A project with the modules `files`, such as `("ports", source)`. The entry is the
/// module `main`. The `module` lines are added.
fn project(files: &[(&str, &str)]) -> (TempDir, PathBuf) {
    let dir = tempdir().expect("tempdir");
    let manifest = "[package]\nname = \"newtypes\"\nmain = \"src/main.liy\"\n";
    std::fs::write(dir.path().join("liyana.toml"), manifest).expect("write liyana.toml");
    let source_dir = dir.path().join("src");
    std::fs::create_dir_all(&source_dir).expect("create folder");
    for (module, source) in files {
        let file = source_dir.join(format!("{module}.liy"));
        std::fs::write(file, format!("module {module};\n{source}")).expect("write source");
    }
    let entry = source_dir.join("main.liy");
    (dir, entry)
}

fn run(entry: &Path) -> Output {
    Command::new(support::liyana())
        .args(["run", "--check-leaks"])
        .arg(entry)
        .env("LIYANA_LEAK_TRACE", "1")
        .output()
        .expect("run aic")
}

#[track_caller]
fn assert_lines_of(files: &[(&str, &str)], expected: &[&str]) {
    let (_dir, entry) = project(files);
    let output = run(&entry);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines, expected, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

#[track_caller]
fn assert_lines(source: &str, expected: &[&str]) {
    assert_lines_of(&[("main", source)], expected);
}

fn errors_of(files: &[(&str, &str)]) -> Vec<Diagnostic> {
    let (_dir, entry) = project(files);
    let front = run_on_compiler_stack("newtypes", move || run_frontend(&entry));
    let front = front.expect("start the checker").expect("run the checker");
    let errors = front.diagnostics.into_iter().filter(|it| it.is_error());
    errors.collect()
}

/// Checks that the module `main` of `files` has exactly these errors. Each has a code,
/// the text of the source from its first span on, and a part of its message or its help.
/// They are in the order of the source, and then of their codes.
#[track_caller]
fn assert_errors_of(files: &[(&str, &str)], expected: &[(&str, &str, &str)]) {
    let (_, source) = files
        .iter()
        .find(|(name, _)| *name == "main")
        .expect("main");
    let text = format!("module main;\n{source}");
    let diagnostics = errors_of(files);
    let mut found: Vec<_> = diagnostics
        .iter()
        .map(|diagnostic| {
            let span = diagnostic.spans.first().expect("a span");
            let help = diagnostic.help.join(" | ");
            let shown = format!("{} | {help}", diagnostic.message);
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

#[track_caller]
fn assert_errors(source: &str, expected: &[(&str, &str, &str)]) {
    assert_errors_of(&[("main", source)], expected);
}

const GUARD: &str = r#"
import std.io;
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Guard(Int);
impl Drop[Guard] {
    fn drop(self: Guard) -> () effects { io } capabilities { io } { println_str(f"drop {self.0}"); }
}
"#;

#[test]
fn a_newtype_is_a_type_of_its_own() {
    assert_errors(
        r#"
newtype UserId = Int;
newtype OrderId = Int;
newtype Small = UInt8;
fn load(id: UserId) -> Int { id.0 }
fn back() -> UserId { 3 }
fn main() -> Int {
    let order = OrderId(3);
    let wide: Int = Small(3);
    let id: UserId = 4;
    let user = UserId(order);
    let two = UserId(1, 2);
    let none = UserId();
    let sum = UserId(1) + 1;
    let same = UserId(1) == order;
    let less = UserId(1) < 3;
    load(order) + load(5) + order.1
}
"#,
        &[
            (
                "E1202",
                "{ 3 }",
                "`UserId(value)` makes a 'UserId' from the value",
            ),
            ("E1204", "let wide", "`.0` is the 'UInt8' in a 'Small'"),
            (
                "E1204",
                "let id",
                "`UserId(value)` makes a 'UserId' from the value",
            ),
            (
                "E1226",
                "order);",
                "field 'UserId.0' expects 'Int', found 'OrderId'",
            ),
            ("E1213", "UserId(1, 2)", "takes 1 field(s), got 2"),
            ("E1213", "UserId()", "takes 1 field(s), got 0"),
            ("E1230", "UserId(1) + 1", "`.0` is the 'Int' in a 'UserId'"),
            (
                "E1231",
                "UserId(1) == order",
                "found 'UserId' and 'OrderId'",
            ),
            (
                "E1232",
                "UserId(1) < 3",
                "`UserId(value)` makes a 'UserId' from the value",
            ),
            (
                "E1214",
                "order) + load",
                "expected 'UserId', found 'OrderId'",
            ),
            (
                "E1214",
                "5) + order",
                "`UserId(value)` makes a 'UserId' from the value",
            ),
            ("E1228", "order.1", "struct 'OrderId' has no field '1'"),
        ],
    );
}

#[test]
fn a_newtype_has_methods_traits_and_type_parameters() {
    assert_lines(
        r#"
import std.io;
import std.traits;
#[derive(Eq, Ord, Hash, Clone, Debug)]
newtype UserId = Int;
impl UserId {
    const FIRST: Self = Self(1);
    fn next(self) -> Self { let Self(n) = self; Self(n + 1) }
}
trait Area[T] { fn area(self: T) -> Int; }
newtype Side = Int;
impl Area[Side] { fn area(self: Side) -> Int { self.0 * self.0 } }
newtype Id[T] = Int;
newtype Pair[T: Eq] = (T, String);
struct User { name: String }
fn number(id: Id[User]) -> Int { id.0 }
// `newtype` stays a name.
newtype newtype = Int;
fn open(newtype: Int) -> Int { newtype }
fn main() -> Int effects { io } capabilities { io } {
    let id = UserId::FIRST.next();
    println_str(f"{id.0} {id == UserId(2)} {id < UserId(3)} {id.debug()} {Side(5).area()}");
    let Pair((n, text)) = Pair((7, "seven"));
    println_str(f"{n} {text} {number(Id(3))} {open(newtype(4).0)}");
    0
}
"#,
        &["2 true true UserId(2) 25", "7 seven 3 4"],
    );
}

#[test]
fn a_newtype_needs_a_name_a_type_and_a_semicolon() {
    let cases = [
        ("newtype UserId;", "E1076"),
        ("newtype UserId { x: Int }", "E1076"),
        ("newtype UserId = Int\nfn f() -> Int { 1 }", "E1077"),
        ("newtype Rec = Rec;", "E1294"),
        ("newtype Lost = Nope;", "E1228"),
        ("newtype Two = Int;\nstruct Two { x: Int }", "E1100"),
    ];
    for (source, code) in cases {
        let source = format!("{source}\nfn main() -> Int {{ 0 }}\n");
        let errors = errors_of(&[("main", &source)]);
        let codes: Vec<_> = errors.iter().map(|it| it.code.as_str()).collect();
        assert_eq!(codes, [code], "{source}: {errors:#?}");
    }
    let errors = errors_of(&[("main", "newtype Rec = Rec;\nfn main() -> Int { 0 }\n")]);
    assert!(errors[0].help[0].contains("`Box[Rec]`"), "{errors:#?}");
}

/// The type arguments in `Wrap::[Int](value)` were ignored (defect 214).
#[test]
fn written_type_arguments_say_the_type_of_a_tuple_struct() {
    let types = "import std.io;\nstruct Wrap[T](T);\nnewtype Tag[T] = Int;\nstruct Port(Int);\n";
    let main = "fn main() -> Int effects { io } capabilities { io } {\n";
    let body = r#"
    let small: UInt8 = 4;
    let a = Wrap::[Int](small);
    let b: Wrap[Int] = a;
    let c = Wrap::[Option[Int]](None());
    let d = Tag::[String](5);
    let e: Tag[String] = d;
    println_int(b.0 + c.0.unwrap_or(3) + e.0);
    0
}
"#;
    assert_lines(&format!("{types}{main}{body}"), &["12"]);
    let body = r#"
    let a = Wrap::[Int]("x");
    let b = Wrap::[Int, Int](1);
    let c = Port::[Int](3);
    let d: Wrap[String] = Wrap::[Int](1);
    0
}
"#;
    let expected = [
        (
            "E1226",
            "\"x\");",
            "field 'Wrap.0' expects 'Int', found 'String'",
        ),
        (
            "E1312",
            "Wrap::[Int, Int]",
            "'Wrap' takes 1 type argument(s), found 2",
        ),
        (
            "E1312",
            "Port::[Int]",
            "'Port' takes 0 type argument(s), found 1",
        ),
        (
            "E1204",
            "let d",
            "expected type 'Wrap[String]', found 'Wrap[Int]'",
        ),
    ];
    assert_errors_of(&[("main", &format!("{types}{main}{body}"))], &expected);
}

#[test]
fn a_let_takes_tuple_structs_apart() {
    assert_lines(
        r#"
import std.io;
newtype UserId = Int;
struct Two(Int, String);
struct Wrap((Int, String));
struct Holder { id: UserId, rest: Option[Int] }
enum One { Only(Int) }
fn main() -> Int effects { io } capabilities { io } {
    let UserId(a) = UserId(1);
    let UserId(b): UserId = UserId(2);
    let Two(c, d) = Two(3, "x");
    let Two(e, f): Two = Two(4, "y");
    let Wrap((g, h)) = Wrap((5, "z"));
    let Only(i) = Only(6);
    let One::Only(j) = Only(7);
    let Holder { id: UserId(k), .. } = Holder { id: UserId(8), rest: None };
    let whole @ UserId(l) = UserId(9);
    let (UserId(m), _) = (UserId(10), 1);
    let UserId(_) = whole;
    println_str(f"{a} {b} {c} {d} {e} {f} {g} {h} {i} {j} {k} {l} {m} {whole.0}");
    let mut all @ Two(n, o) = Two(11, "v");
    all = Two(n + 1, "w");
    println_str(f"{all.0} {all.1} {n} {o}");
    0
}
"#,
        &["1 2 3 x 4 y 5 z 6 7 8 9 10 9", "12 w 11 v"],
    );
}

#[test]
fn a_let_with_a_tuple_struct_releases_parts_like_a_struct() {
    let source = r#"
struct Named { a: Guard, b: Guard }
struct Two(Guard, Guard);
fn named(n: Int) -> Named { Named { a: Guard(n), b: Guard(n + 1) } }
fn two(n: Int) -> Two { Two(Guard(n), Guard(n + 1)) }
fn main() -> Int effects { io } capabilities { io } {
    { let Named { a, .. } = named(1); println_str("end"); }
    { let Two(a, _) = two(1); println_str("end"); }
    { let all = two(1); let Two(a, _) = all; println_str("end"); }
    { let all = two(1); let Two(a, _): Two = all; println_str("end"); }
    { let all = two(1); let Two(_, _) = all; println_str("end"); }
    0
}
"#;
    let part = ["drop 2", "end", "drop 1"];
    let mut expected = part.repeat(4);
    expected.extend(["drop 1", "drop 2", "end"]);
    assert_lines(&format!("{GUARD}{source}"), &expected);
}

#[test]
fn a_wrong_let_pattern_has_one_error() {
    assert_errors(
        r#"
import std.vec;
newtype UserId = Int;
struct Two(Int, UserId);
newtype List[T] = Vec[T];
fn a(t: Two) -> Int { let Two(x) = t; x }
fn b(t: Two) -> Int { let UserId(x) = t; x }
fn c(t: Two) -> Int { let Three(x) = t; x }
fn d(t: Two) -> Int { let Two(x, Some(y)) = t; x + y }
fn e(o: Option[Int]) -> Int { let Some(x) = o; x }
fn f() -> Int { let List(x) = List([]); 3 }
fn g(t: Two) -> Int { let Two(x, y): UserId = t; x }
fn h(u: UserId) -> Int { let UserId(x) = u else { return 1; }; x }
fn main() -> Int { 0 }
"#,
        &[
            ("E1242", "Two(x) = t", "takes 2 field(s), found 1"),
            (
                "E1245",
                "UserId(x) = t",
                "does not match scrutinee type 'Two'",
            ),
            (
                "E1245",
                "Three(x)",
                "variant pattern 'Three' not valid for type 'Two'",
            ),
            ("E1245", "Some(y)", "not valid for type 'UserId'"),
            (
                "E1110",
                "Some(x) = o",
                "does not match every value, such as `None`",
            ),
            ("E1204", "List([])", "`let <pattern>: List[Int] = ...;`"),
            (
                "E1245",
                "Two(x, y)",
                "does not match scrutinee type 'UserId'",
            ),
            (
                "E1204",
                "t; x }\nfn h",
                "the value of this `let` pattern expected type 'UserId'",
            ),
            ("E1251", "{ return 1; }", "always matches"),
        ],
    );
}

#[test]
fn missing_values_of_a_tuple_struct_are_patterns() {
    assert_errors(
        r#"
struct Two(Bool, Bool);
fn f(two: Two) -> Int { match two { Two(true, _) => 1, Two(_, true) => 2 } }
fn main() -> Int { 0 }
"#,
        &[("E1290", "match two", "missing pattern `Two(false, false)`")],
    );
}

#[test]
fn constants_can_be_tuple_structs() {
    assert_lines(
        r#"
import std.io;
struct Port(Int) invariant 1 <= self.0 && self.0 <= MAX_PORT;
struct Range(Int, Int) invariant self.0 <= self.1;
newtype Name = String;
newtype Ratio = Float64;
newtype Small = UInt8;
struct Wrap[T](T);
struct Both(Port, Name);
const MAX_PORT: Int = 65535;
const HTTP: Port = Port(80);
const ALT: Port = Port(HTTP.0 + 8000);
const NOBODY: Name = Name("no" + "body");
const HALF: Ratio = Ratio(0.5);
const TOP: Small = Small(255);
const SPAN: Range = Range(1, HTTP.0);
const WRAP: Wrap[UInt8] = Wrap(200 + 55);
const BOTH: Both = Both(HTTP, Name("web"));
const DEEP: Int = BOTH.0.0 + SPAN.1;
const PART: Int = Range(3, 4).1;
struct Server { port: Port = Port(8080), owner: Name = NOBODY }
impl Server { const TLS: Port = Port(443); const SUM: Int = Self::TLS.0 + HTTP.0; }
fn main() -> Int effects { io } capabilities { io } {
    println_str(f"{HTTP.0} {ALT.0} {NOBODY.0} {HALF.0} {TOP.0} {WRAP.0} {DEEP} {PART}");
    for _ in 0..2 { let Both(port, name) = BOTH; println_str(f"{port.0} {name.0}"); }
    let server = Server {};
    println_str(f"{server.port.0} {server.owner.0} {Server::TLS.0} {Server::SUM}");
    0
}
"#,
        &[
            "80 8080 nobody 0.5 255 255 160 4",
            "80 web",
            "80 web",
            "8080 nobody 443 523",
        ],
    );
}

#[test]
fn a_constant_has_a_new_value_in_each_place() {
    let source = r#"
struct Mix(Guard, Int);
trait Limit[T] { const MAX: Int; }
struct Low { a: Int }
struct High { a: Int }
impl Limit[Low] { const MAX: Int = 3; }
impl Limit[High] { const MAX: Int = 300; }
struct Capped[T: Limit](Int) invariant self.0 <= T::MAX;
struct Pack[T] { value: T }
impl[T: Limit] Pack[T] {
    const TOP: Capped[T] = Capped(T::MAX);
    fn top(self) -> Int { Self::TOP.0 }
}
const ONE: Guard = Guard(1);
const MIX: Mix = Mix(Guard(2), 4);
fn take(guard: Guard) -> Int { guard.0 }
fn main() -> Int effects { io } capabilities { io } {
    let first = ONE;
    println_str(f"{take(ONE)}");
    let _ = MIX;
    println_str(f"{Pack { value: Low { a: 1 } }.top()} {Pack { value: High { a: 1 } }.top()}");
    0
}
"#;
    assert_lines(
        &format!("{GUARD}{source}"),
        &["1", "drop 1", "drop 2", "3 300", "drop 1"],
    );
}

#[test]
fn a_constant_with_a_false_invariant_is_an_error() {
    let false_invariant = "it breaks the invariant of 'Port'";
    assert_errors(
        r#"
struct Port(Int) invariant 1 <= self.0 && self.0 <= 65535;
struct Even(Int) invariant is_even(self.0);
struct Div(Int) invariant 10 / self.0 > 0;
struct Named { x: Int }
newtype Small = UInt8;
struct Deep(Int) invariant Deep(self.0 + 1).0 > 0;
fn is_even(n: Int) -> Bool { n % 2 == 0 }
const ZERO: Port = Port(0);
const BIG: Port = Port(65535 + 1);
const CALL: Even = Even(4);
const TRAP: Div = Div(0);
const FAR: Small = Small(200 + 100);
const NAMED: Named = Named { x: 1 };
const LOOP: Deep = Deep(1);
const WRONG: Port = Small(3);
const COUNT: Port = Port(1, 2);
const USES_BAD: Int = ZERO.0 + 1;
struct Server { port: Port = Port(70000) }
impl Server { const PORT: Port = Port(-1); }
fn main() -> Int { 0 }
"#,
        &[
            ("E1317", "Port(0)", false_invariant),
            ("E1317", "Port(65535 + 1)", false_invariant),
            ("E1317", "Even(4)", "uses unsupported function call"),
            (
                "E1317",
                "Div(0)",
                "it needs the invariant of 'Div', which divides by zero",
            ),
            ("E1317", "200 + 100", "it overflows 'UInt8'"),
            ("E1287", "Named { x: 1 }", "tuple structs of them"),
            (
                "E1317",
                "Deep(1)",
                "which needs itself for more and more values",
            ),
            ("E1288", "const WRONG", "expects type 'Port', found 'Small'"),
            ("E1213", "Port(1, 2)", "takes 1 field(s), got 2"),
            ("E1317", "Port(70000)", false_invariant),
            ("E1317", "Port(-1)", false_invariant),
        ],
    );
}

#[test]
fn constants_in_invariants_have_no_cycles() {
    assert_errors(
        r#"
struct A(Int) invariant self.0 < LIMIT;
const LIMIT: Int = MAX.0;
const MAX: A = A(3);
struct B(Int) invariant self.0 < Holder::TOP;
struct Holder { x: Int }
impl Holder { const TOP: Int = SEED.0; }
const SEED: B = B(3);
fn main() -> Int { 0 }
"#,
        &[
            ("E1316", "MAX.0", "LIMIT -> MAX -> LIMIT"),
            ("E1347", "SEED.0", "Holder::TOP -> SEED -> Holder::TOP"),
        ],
    );
}

const PORTS: &str = r#"
pub struct Port(pub Int) invariant 1 <= self.0 && self.0 <= MAX;
pub newtype Secret = Int;
pub newtype Open = pub Int;
const MAX: Int = 100;
const HTTP: Port = Port(80);
const KEY: Secret = Secret(5);
pub fn reveal(secret: Secret) -> Int { secret.0 }
"#;

#[test]
fn a_newtype_of_another_module_keeps_its_value() {
    let main = r#"
import ports;
const KEY_COPY: Secret = KEY;
const MADE: Secret = Secret(5);
const READ: Int = KEY.0;
const FAR: Port = Port(101);
fn main() -> Int {
    let Secret(n) = KEY;
    let id: Secret = 3;
    n + KEY.0
}
"#;
    let private = "field 'Secret.0' is private and not accessible from this module";
    let files = [("ports", PORTS), ("main", main)];
    assert_errors_of(
        &files,
        &[
            ("E2102", "5);", private),
            ("E2102", "KEY.0;", private),
            ("E1317", "Port(101)", "it breaks the invariant of 'Port'"),
            ("E2102", "n) = KEY", private),
            ("E1204", "let id", "expected type 'Secret', found 'Int'"),
            ("E2102", "KEY.0\n", private),
        ],
    );
    let errors = errors_of(&files);
    let id = errors.iter().find(|it| it.message.contains("'id'"));
    let help = &id.expect("the error for `id`").help;
    assert!(
        !help.iter().any(|it| it.contains("Secret(value)")),
        "{help:?}"
    );
}

#[test]
fn modules_share_constants_of_newtypes() {
    let main = r#"
import std.io;
import ports;
// The invariant of `Port` uses the `MAX` of its own module.
const MAX: Int = 3;
const MINE: Port = Port(90);
const OPEN: Open = Open(4);
const SUM: Int = HTTP.0 + OPEN.0;
fn main() -> Int effects { io } capabilities { io } {
    let Open(n) = OPEN;
    println_str(f"{MINE.0} {SUM} {reveal(KEY)} {n} {MAX} {ports.Port(12).0}");
    0
}
"#;
    assert_lines_of(&[("ports", PORTS), ("main", main)], &["90 84 5 4 3 12"]);
}

#[test]
fn the_json_of_a_newtype_is_its_value() {
    assert_lines(
        r#"
import std.io;
import std.json;
import std.option;
import std.result;
import std.string;
import std.vec;
#[derive(Serialize, Deserialize)]
newtype UserId = Int;
newtype Name = String;
newtype Small = UInt8;
newtype Tree = Vec[Tree];
struct Old(Int);
struct Port(Int) invariant 1 <= self.0 && self.0 <= 65535;
newtype Http = Port;
enum Event { Made(Name), Both { a: Name, b: UserId }, Gone }
struct User { id: UserId, name: Name, old: Old, all: Vec[UserId] }
fn text[T](value: T) -> String {
    match encode(value) { Ok(json) => stringify(json).unwrap_or("?"), Err(_) => "refused" }
}
fn read[T](text: String, marker: Option[T]) -> Result[T, JsonError] {
    decode_with(parse(text)?, marker)
}
fn describe[T](marker: Option[T]) -> String { schema(marker).unwrap_or("?") }
fn why[T](result: Result[T, JsonError]) -> String {
    match result {
        Ok(_) => "ok",
        Err(InvalidType(_)) => "type",
        Err(InvalidInput(_)) => "input",
        Err(_) => "other",
    }
}
fn name_of(event: Event) -> String {
    match event { Made(Name(n)) => n, Both { a: Name(n), b: UserId(i) } => f"{n} {i}", Gone => "-" }
}
fn main() -> Int effects { io } capabilities { io } {
    let user = User { id: UserId(4), name: Name("Ada"), old: Old(1), all: [UserId(5), UserId(6)] };
    let json = text(user);
    println_str(json);
    let users: Option[User] = None;
    match read(json, users) {
        Ok(back) => println_str(f"{back.id.0} {back.name.0} {back.old.0} {back.all.len()}"),
        Err(_) => println_str("not read"),
    };
    let ids: Option[UserId] = None;
    println_str(describe(ids));
    let trees: Option[Tree] = None;
    println_str(describe(trees));
    println_str(text(Tree([Tree([]), Tree([Tree([])])])));
    let id_json = UserId(7).to_json().map(|json: JsonValue| -> String { stringify(json).unwrap_or("?") });
    println_str(id_json.unwrap_or("?"));
    let events = text([Made(Name("x")), Both { a: Name("q"), b: UserId(3) }, Gone]);
    println_str(events);
    let marker: Option[Vec[Event]] = None;
    match read(events, marker) {
        Ok(back) => { for event in back { println_str(name_of(event)); }; },
        Err(_) => println_str("not read"),
    };
    let small: Option[Small] = None;
    let http: Option[Http] = None;
    for json in ["300", "{\"0\": 3}", "3"] { println_str(why(read(json, small))); };
    for json in ["{\"0\": 0}", "{\"0\": 1}"] { println_str(why(read(json, http))); };
    0
}
"#,
        &[
            r#"{"all":[5,6],"id":4,"name":"Ada","old":{"0":1}}"#,
            "4 Ada 1 2",
            r#"{"kind":"int"}"#,
            r#"{"kind":"newtype","name":"Tree","type":{"kind":"array","items":{"kind":"ref","name":"Tree"}}}"#,
            "[[],[[]]]",
            "7",
            r#"[{"tag":"Made","value":"x"},{"tag":"Both","value":{"a":"q","b":3}},{"tag":"Gone","value":null}]"#,
            "x",
            "q 3",
            "-",
            "type",
            "type",
            "ok",
            "input",
            "ok",
        ],
    );
}
