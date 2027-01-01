//! `type Port = Int where 1 <= self;`, and newtypes with a condition (#494).

use super::*;

const PORT: &str = "type Port = Int where 1 <= self && self <= 65535;\n";

/// `source` after the declaration of `Port`.
fn with_port(source: &str) -> String {
    format!("{PORT}{source}")
}

#[test]
fn a_refinement_type_reads_as_its_base() {
    assert_lines(
        r#"
import std.io;
import std.option;
import std.vec;
type Port = Int where 1 <= self && self <= 65535;
type Small = UInt8 where self < 10;
type Name = String where self != "";
type Flag = Bool where self;
type Half = Float where self < 1.0;
struct Server { port: Int, name: String }
fn next(n: Int) -> Int { n + 1 }
fn raw(p: Port) -> Int { p }
fn early(p: Port) -> Int { if p > 5 { return p; }; 0 }
fn id[T](x: T) -> T { x }
fn second[T](a: T, b: T) -> T { b }
fn change(r: RefMut[Port]) -> Int { *r = Port(*r + 1); *r + 1 }
fn main() -> Int effects { io } capabilities { io } {
    let p = Port(8080);
    let s = Small(7);
    let a: Int = p;
    let mut b = 1;
    b = p;
    let server = Server { port: p, name: Name("web") };
    println_str(f"{a} {b} {next(p)} {server.port} {server.name} {raw(p)} {early(p)}");
    println_str(f"{p + 1} {1 + p} {p * p} {-p} {~p} {s + 1} {p as Int}");
    println_str(f"{p} {s} {p == 80} {80 < p} {p == p} {s < 200} {!Flag(true)} {Half(0.5)}");
    let e = if a > 3 { p } else { 3 };
    let f = if a > 3 { 3 } else { p };
    let g = match a { 1 => p, _ => 9 };
    let h = loop { if a > 3 { break p; }; break 4; };
    let i = loop { if a > 3 { break 4; }; break p; };
    let j: Port = if a > 3 { p } else { Port(5) };
    println_str(f"{e} {f} {g} {h} {i} {j}");
    let v = [10, 20, 30];
    let some: Option[Int] = Some(p);
    println_str(f"{v[Small(2)]} {some.unwrap_or(0)} {id(p)} {second(1, p)} {second(p, 1)}");
    let mut q = p;
    println_str(f"{change(&mut q)} {q}");
    let list: Vec[Int] = [p, 3];
    println_str(f"{list.len()} {[p, 3][0]}");
    if Flag(true) { println_str("yes"); };
    0
}
"#,
        &[
            "8080 8080 8081 8080 web 8080 8080",
            "8081 8081 65286400 -8080 -8081 8 8080",
            "8080 7 false true true true false 0.5",
            "8080 3 9 8080 4 8080",
            "30 8080 8080 8080 1",
            "8082 8081",
            "2 8080",
            "yes",
        ],
    );
}

#[test]
fn a_match_takes_a_refinement_type_like_its_base() {
    assert_lines(
        r#"
import std.io;
import std.vec;
type Port = Int where 1 <= self && self <= 65535;
type Name = String where self != "";
type Letter = Char where self != 'x';
type Flag = Bool where self || !self;
fn show(p: Port) -> String {
    match p { 80 => "http", 443 | 8443 => "https", low @ 1..=1023 => f"low {low}", _ => "other" }
}
fn name(n: Name) -> Int { match n { "a" => 1, "b" | "c" => 2, _ => 3 } }
fn letter(c: Letter) -> Int { match c { 'a' => 1, 'b'..='f' => 2, _ => 3 } }
fn flag(f: Flag) -> Int { match f { true => 1, false => 2 } }
fn option(p: Option[Port]) -> Int {
    match p { Some(80) => 1, Some(q) if q > 1000 => 2, Some(Port(n)) => n, None => 0 }
}
fn behind(r: Ref[Port]) -> Int { match r { 80 => 1, _ => 2 } }
fn pair(t: (Port, Int)) -> Int { match t { (80, 1) => 1, (_, n) => n } }
fn main() -> Int effects { io } capabilities { io } {
    for p in [80, 8443, 22, 9999] { println_str(show(Port(p))); };
    let (a, c, d) = (Name("a"), Name("c"), Letter('d'));
    println_str(f"{name(a)} {name(c)} {letter(d)} {flag(Flag(false))}");
    println_str(f"{option(Some(Port(80)))} {option(Some(Port(2000)))} {option(Some(Port(7)))}");
    let p = Port(80);
    println_str(f"{behind(&p)} {pair((p, 1))} {pair((p, 5))}");
    let Port(n) = p;
    if let 80 = p { print_int(n); };
    0
}
"#,
        &[
            "http", "https", "low 22", "other", "1 2 2 2", "1 2 7", "1 1 5", "80",
        ],
    );
    assert_errors(
        &with_port(
            r#"
fn a(p: Port) -> Int { match p { 80 => 1 } }
fn b(p: Port) -> Int { match p { 80 => 1, "x" => 3, _ => 4 } }
fn main() -> Int { 0 }
"#,
        ),
        &[
            (
                "E1290",
                "match p { 80 => 1 }",
                "missing patterns `-9223372036854775808..=79`, `81..=9223372036854775807`",
            ),
            ("E1245", "\"x\"", "string pattern requires String"),
        ],
    );
}

#[test]
fn only_a_checked_value_is_one_of_the_type() {
    let help = "`Port(value)` makes a 'Port'";
    assert_errors(
        r#"
import std.vec;
type Port = Int where 1 <= self && self <= 65535;
struct Server { port: Port }
enum Way { To(Port), No }
fn id[T](x: T) -> T { x }
fn set(n: RefMut[Int]) -> () { *n = 0; () }
fn a() -> Port { 80 }
fn b(p: Port) -> Port { if p > 3 { p } else { 0 } }
fn c(p: Port) -> Port { p + 1 }
fn d() -> Option[Port] { Some(0) }
fn e() -> Vec[Port] { [Port(1), 2] }
fn f(v: Vec[Int]) -> Vec[Port] { v }
fn g(v: Vec[Port]) -> Vec[Int] { v }
fn h() -> Way { Way::To(0) }
fn i() -> Port { id(3) }
fn j() -> Port { 80 as Port }
fn k(s: RefMut[Server]) -> () { s.port = 0; () }
fn l() -> () { let mut p = Port(3); set(&mut p); () }
fn m() -> () { let mut n = Port(3); n += 1; n = 5; () }
fn n(p: RefMut[Port]) -> () { *p = 3; () }
fn o(p: Port) -> Int32 { p }
fn main() -> Int { 0 }
"#,
        &[
            ("E1202", "{ 80 }", help),
            ("E1202", "{ if p > 3", help),
            ("E1202", "{ p + 1", help),
            ("E1202", "{ Some(0)", "Option[Port]"),
            ("E1214", "2]", "have type 'Port'"),
            ("E1202", "{ v }\nfn g", "Vec[Port]"),
            ("E1202", "{ v }\nfn h", "Vec[Int]"),
            ("E1216", "0) }", "expected 'Port'"),
            ("E1202", "{ id(3)", help),
            ("E1305", "80 as Port", "numeric types only"),
            ("E1269", "s.port = 0", help),
            ("E1214", "&mut p)", "expected 'RefMut[Int]'"),
            ("E1269", "n += 1", "make a new value: `n = Port(n + ..)`"),
            ("E1269", "n = 5", "`let mut n: Int = ..`"),
            ("E1269", "*p = 3", help),
            ("E1202", "{ p }\nfn main", "Int32"),
        ],
    );
}

#[test]
fn no_code_changes_a_part_of_a_checked_value() {
    let port = "the condition of 'Port' would not be checked";
    let percent = "the condition of 'Percent' would not be checked";
    assert_errors(
        r#"
type Port = Int where 1 <= self && self <= 65535;
newtype Percent = Int where 0 <= self && self <= 100;
trait Bump[T] { fn bump(&mut self) -> (); }
impl Bump[Int] { fn bump(&mut self) -> () { self = self - 100; } }
impl Port { fn clear(&mut self) -> () { self.0 = 0; () } }
struct Server { port: Port }
fn a() -> () { let mut p = Port(3); p.0 = 0; () }
fn b() -> () { let mut p = Percent(3); p.0 += 200; () }
fn c() -> () { let mut p = Port(3); let r = &mut p.0; () }
fn d(s: RefMut[Server]) -> () { s.port.0 = 0; () }
fn e() -> () { let mut p = Port(3); p.bump(); () }
fn f() -> () { let mut p = Percent(3); p.0.bump(); () }
fn main() -> Int { 0 }
"#,
        &[
            ("E1368", "0 = 0; () } }", port),
            ("E1368", "0 = 0; () }\nfn b", port),
            ("E1368", "0 += 200", percent),
            ("E1368", "&mut p.0", port),
            ("E1368", "0 = 0; () }\nfn e", port),
            ("E1368", "p.bump()", port),
            ("E1368", "p.0.bump()", percent),
        ],
    );
}

#[test]
fn a_call_that_always_breaks_the_condition_is_an_error() {
    let port = "'Port' requires `1 <= self`, but `self` is `0` here";
    assert_errors(
        r#"
type Port = Int where 1 <= self && self <= 65535;
newtype Percent = Int where 0 <= self && self <= 100;
fn at(n: Int) -> Port { Port(n) }
fn a() -> Port { Port(0) }
fn b(n: Int) -> Int { if n > 65535 { Port(n) } else { 1 } }
fn c(n: Int) -> Percent requires n < 0 { Percent(n) }
fn d(p: Port) -> Port requires p > Port(70000) { p }
fn main() -> Int { let n = 0; let p = Port(n); if false { Port(0) } else { 3 } }
"#,
        &[
            ("E4006", "Port(0) }", port),
            (
                "E4006",
                "Port(n) } else",
                "`self` is at least `65536`, for example `65536` here",
            ),
            ("E4006", "Percent(n)", "'Percent' requires `0 <= self`"),
            ("E4006", "Port(70000)", "'Port' requires `self <= 65535`"),
            ("E4006", "Port(n);", port),
        ],
    );
    let (_dir, entry) = project(&[(
        "main",
        &with_port("fn at(n: Int) -> Port { Port(n) }\nfn main() -> Int { at(70000) }"),
    )]);
    let output = run(&entry);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected = "contract_violation{kind:invariant,owner:Port}: invariant failed in Port";
    assert!(stderr.contains(expected), "stderr={stderr}");
}

#[test]
fn try_new_gives_none_when_the_condition_is_false() {
    assert_lines(
        r#"
import std.io;
import std.string;
import std.vec;
type Port = Int where 1 <= self && self <= 65535;
newtype Percent = Int where 0 <= self && self <= 100;
fn is_word(s: String) -> Bool { len(s) > 2 }
type Word = String where is_word(self);
fn value() -> Int { 3 }
type Big = Int where self > value();
fn main() -> Int effects { io } capabilities { io } {
    for n in [80, 0, 65535, 65536] {
        match Port::try_new(n) { Some(p) => print_int(p), None => println_str("none") };
    };
    for n in [100, 101] {
        match Percent::try_new(n) { Some(p) => print_int(p.0), None => println_str("none") };
    };
    for s in ["abc", "ab"] {
        match Word::try_new(s) { Some(w) => println_str(w), None => println_str("none") };
    };
    match Big::try_new(4) { Some(n) => print_int(n), None => println_str("none") };
    0
}
"#,
        &[
            "80", "none", "65535", "none", "100", "none", "abc", "none", "4",
        ],
    );
    assert_errors(
        r#"
type Port = Int where 1 <= self && self <= 65535;
newtype Percent = Int where 0 <= self && self <= 100;
newtype Id = Int;
trait Make[T] { fn try_new(n: Int) -> T; }
impl Id { fn try_new(n: Int) -> Id { Id(n) } }
impl Port { fn try_new(n: Int) -> Int { n } }
impl Make[Percent] { fn try_new(n: Int) -> Percent { Percent(n) } }
fn main() -> Int { Id::try_new(3).0 }
"#,
        &[
            (
                "E1369",
                "fn try_new(n: Int) -> Int",
                "'Port' has the function 'try_new' already",
            ),
            (
                "E1369",
                "fn try_new(n: Int) -> Percent",
                "another name, such as `parse`",
            ),
        ],
    );
}

#[test]
fn a_wrong_condition_has_one_error() {
    assert_errors(
        r#"
import std.io;
import std.vec;
struct S { a: Int }
type Base = Int where self > 0;
type A = Int where self;
type B = Int where self > nothing;
type C = Int where self > 5 && self < 3;
type D = Vec[Int] where true;
type E = Base where self > 80;
type F[T] = T where true;
newtype G = Base where true;
type H = S where self.a > 0;
fn loud(n: Int) -> Bool effects { io } capabilities { io } { print_int(n); true }
type I = Int where loud(self);
fn main() -> Int { 0 }
"#,
        &[
            ("E1203", "self;", "the condition of 'A' must be Bool"),
            ("E1208", "nothing", ""),
            ("E4004", "self > 5", "the condition of 'C' is always false"),
            ("E1367", "Vec[Int]", "a value with parts"),
            (
                "E1367",
                "Base where self > 80",
                "a type with one value itself",
            ),
            ("E1367", "T where true", "a type parameter"),
            ("E1367", "Base where true", "a type with one value itself"),
            ("E1367", "S where", "`struct H { value: S } invariant ..`"),
            ("E2001", "loud(self)", ""),
            ("E2002", "loud(self)", "contracts must be pure"),
        ],
    );
}

#[test]
fn constants_can_have_a_refinement_type() {
    assert_lines(
        r#"
import std.io;
type Port = Int where 1 <= self && self <= 65535;
type Even = Int where self % 2 == 0;
struct Server { port: Port = Port(8080) }
const HTTP: Port = Port(80);
const PLAIN: Int = HTTP;
const SUM: Int = -HTTP + Port(3) * 2;
const IS: Bool = HTTP == 80;
const NEXT: Even = Even(HTTP + 2);
fn main() -> Int effects { io } capabilities { io } {
    println_str(f"{HTTP} {PLAIN} {SUM} {IS} {NEXT} {HTTP + 1} {Server::default().port}");
    0
}
"#,
        &["80 80 -74 true 82 81 8080"],
    );
    assert_errors(
        r#"
type Port = Int where 1 <= self && self <= 65535;
type Div = Int where 10 / self > 2;
struct Server { port: Port = Port(-1) }
const A: Port = Port(0);
const B: Div = Div(0);
const C: Port = 80;
fn main() -> Int { 0 }
"#,
        &[
            ("E1317", "Port(-1)", "it breaks the condition of 'Port'"),
            ("E1317", "Port(0)", "it breaks the condition of 'Port'"),
            (
                "E1317",
                "Div(0)",
                "the condition of 'Div', which divides by zero",
            ),
            ("E1288", "const C", "`Port(value)` makes a 'Port'"),
        ],
    );
}

#[test]
fn a_refinement_type_has_the_core_traits_of_its_base() {
    assert_lines(
        r#"
import std.io;
import std.map;
import std.set;
import std.traits;
import std.vec;
type Port = Int where 1 <= self && self <= 65535;
type Name = String where self != "";
type Half = Float where self < 1.0;
#[derive(Eq, Ord, Hash, Debug, Clone)]
struct Server { port: Port, name: Name }
trait Kind[T] { fn kind(self: T) -> String; }
impl Kind[Port] { fn kind(self) -> String { if self < 1024 { "system" } else { "user" } } }
impl Port { fn next(self) -> Port { Port(self + 1) } }
fn show[T: Display](x: T) -> String { x.display() }
fn debug_of[T: Debug](x: T) -> String { x.debug() }
fn most[T: Ord](a: T, b: T) -> T { if a > b { a } else { b } }
fn twice[T: Clone](a: T) -> (T, T) { (a.clone(), a) }
fn same[T: Eq](a: T, b: T) -> Bool { a == b }
fn main() -> Int effects { io } capabilities { io } {
    let a = Port(80);
    let b = Port(443);
    println_str(f"{show(a)} {debug_of(a)} {a.debug()} {debug_of(Half(0.5))}");
    let top: Port = most(a, b);
    let (c, d) = twice(a);
    println_str(f"{top} {c + d} {same(a, b)} {same(a, a)} {a < b} {a.cmp(b).debug()}");
    println_str(debug_of(Server { port: a, name: Name("web") }));
    let mut names: Map[Port, String] = map.new_map();
    names = names.insert(a, "http").insert(b, "https");
    println_str(names.get(Port(443)).unwrap_or("none"));
    let ports: Set[Port] = set.new_set();
    println_str(f"{ports.add(a).add(Port(80)).size()} {a.next()} {a.kind()}");
    0
}
"#,
        &[
            "80 Port(80) Port(80) Half(0.5)",
            "443 160 false true true Less",
            "Server { port: Port(80), name: Name(\"web\") }",
            "https",
            "1 81 system",
        ],
    );
    assert_errors(
        r#"
import std.traits;
type Port = Int where 1 <= self && self <= 65535;
type Half = Float where self < 1.0;
newtype Percent = Int where 0 <= self && self <= 100;
trait Drop[T] { fn drop(self: T) -> (); }
impl Eq[Port] { fn eq(self, other: Port) -> Bool { true } }
impl Hash[Half] { fn hash(self) -> UInt64 { 1u64 } }
impl Drop[Port] { fn drop(self) -> () { () } }
fn hash_of[T: Hash](x: T) -> UInt64 { x.hash() }
#[derive(Hash)]
struct S { half: Half }
fn main() -> Int {
    let a = hash_of(Half(0.5));
    let b = hash_of(Percent(3));
    if Percent(3) < Percent(4) { 1 } else { 0 }
}
"#,
        &[
            (
                "E1356",
                "impl Eq[Port]",
                "has `Eq` already, from its base 'Int'",
            ),
            (
                "E1356",
                "impl Hash[Half]",
                "`newtype Half = Float64 where ..`",
            ),
            ("E1375", "impl Drop[Port]", "which is a refinement type"),
            ("E1359", "Hash)]", "the field 'half' has no `Hash`"),
            ("E1258", "hash_of(Half", "NaN is not equal to itself"),
            ("E1258", "hash_of(Percent", "write `#[derive(Hash)]`"),
            ("E1355", "Percent(3) <", "write `#[derive(Ord)]`"),
        ],
    );
}

#[test]
fn the_json_of_a_refinement_type_is_the_value_and_reading_checks_it() {
    assert_lines(
        r#"
import std.io;
import std.json;
import std.map;
import std.vec;
type Port = Int where 1 <= self && self <= 65535;
type Name = String where self != "";
#[derive(Serialize, Deserialize)]
newtype Percent = Int where 0 <= self && self <= 100;
#[derive(Serialize, Deserialize)]
struct Server { all: Vec[Port], load: Percent, name: Name, port: Port }
fn text[T](value: T) -> String {
    match encode(value) { Ok(json) => stringify(json).unwrap_or("?"), Err(_) => "refused" }
}
fn read(text: String) -> Result[Server, JsonError] { Server::from_json(parse(text)?) }
fn why(text: String) -> String {
    match read(text) {
        Ok(_) => "ok",
        Err(InvalidInput(_)) => "input",
        Err(InvalidType(_)) => "type",
        Err(_) => "other",
    }
}
fn main() -> Int effects { io } capabilities { io } {
    let server = Server { all: [Port(1)], load: Percent(5), name: Name("a"), port: Port(80) };
    println_str(text(server));
    println_str(text(map.new_map().insert("a", Port(3))));
    println_str(why("{\"all\":[1,2],\"load\":0,\"name\":\"a\",\"port\":1}"));
    println_str(why("{\"all\":[1,0],\"load\":0,\"name\":\"a\",\"port\":1}"));
    println_str(why("{\"all\":[],\"load\":101,\"name\":\"a\",\"port\":1}"));
    println_str(why("{\"all\":[],\"load\":0,\"name\":\"\",\"port\":1}"));
    println_str(why("{\"all\":[],\"load\":0,\"name\":\"a\",\"port\":65536}"));
    println_str(why("{\"all\":[],\"load\":0,\"name\":\"a\",\"port\":\"1\"}"));
    let marker: Option[Port] = None;
    println_str(schema(marker).unwrap_or("?"));
    0
}
"#,
        &[
            r#"{"all":[1],"load":5,"name":"a","port":80}"#,
            r#"{"a":3}"#,
            "ok",
            "input",
            "input",
            "input",
            "input",
            "type",
            r#"{"kind":"int"}"#,
        ],
    );
}

#[test]
fn a_refinement_type_of_another_module_keeps_its_condition() {
    let ports = r#"
const LOW: Int = 1;
fn is_system(n: Int) -> Bool { n < 1024 }
type Port = Int where LOW <= self && self <= 65535;
type System = Int where is_system(self) && self > 0;
pub newtype Percent = pub Int where 0 <= self && self <= 100;
pub newtype Hidden = Int where 0 <= self;
const HTTP: Port = Port(80);
"#;
    let main = r#"
import std.io;
import ports;
fn next(p: Port) -> Option[Port] { Port::try_new(p + 1) }
fn main() -> Int effects { io } capabilities { io } {
    let p: ports.Port = ports.Port(443);
    println_str(f"{p + ports.HTTP} {next(Port(65535)).is_some()} {next(p).is_some()}");
    let made = ports.System::try_new(1024).is_some();
    println_str(f"{made} {System::try_new(22).is_some()} {Percent(5).0}");
    0
}
"#;
    assert_lines_of(
        &[("ports", ports), ("main", main)],
        &["523 false true", "false true 5"],
    );
    let main = r#"
import ports;
fn main() -> Int { let h = Hidden::try_new(3); let p: Port = 3; 0 }
"#;
    assert_errors_of(
        &[("ports", ports), ("main", main)],
        &[
            ("E2102", "Hidden::try_new", "`newtype Hidden = pub ..`"),
            ("E1204", "let p: Port", "`Port(value)` makes a 'Port'"),
        ],
    );
}

#[test]
fn clauses_of_loops_and_quantifiers_read_the_base() {
    let source = r#"
import std.io;
type Port = Int where 1 <= self && self <= 65535;
type Flag = Bool where self || !self;
type Even = Int where exists i in 0..100 { i * 2 == self };
fn count(p: Port) -> Int decreases p { if p <= 1 { 1 } else { 1 + count(Port(p - 1)) } }
fn sum(p: Port) -> Int {
    let mut i = 0;
    let mut n = 0;
    while i < p invariant i <= p invariant Flag(true) decreases p - i { n = n + i; i = i + 1; };
    n
}
fn down(p: Port) -> Int { let mut q = p; while q > 1 decreases q { q = Port(q - 1); }; q }
fn all(p: Port) -> Bool { forall i in 0..p { i < p } }
fn some(p: Port) -> Bool { exists i in 0..p { Flag(i == 3) } }
fn bump(p: RefMut[Port]) -> () ensures *p == old(*p) + 1 { *p = Port(*p + 1); () }
fn main() -> Int effects { io } capabilities { io } {
    println_str(f"{count(Port(5))} {sum(Port(5))} {down(Port(9))} {all(Port(3))}");
    println_str(f"{some(Port(3))} {some(Port(4))}");
    let mut p = Port(3);
    bump(&mut p);
    println_str(f"{p} {Even::try_new(8).is_some()} {Even::try_new(9).is_some()}");
    0
}
"#;
    assert_lines(source, &["5 10 1 true", "false true", "4 true false"]);
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn the_solver_checks_conditions_and_names_the_value() {
    let source = with_port(
        r#"
fn a(n: Int) -> Port requires n > 5 { Port(n) }
fn b(n: Int) -> Port requires n > 5 && n < 100 { Port(n * n - 2 * n) }
fn c(p: Port) -> Port { let mut q = p; while q > 1 { q = Port(q * 2 - 2); }; q }
fn main() -> Int { 0 }
"#,
    );
    let (_dir, entry) = project(&[("main", &source)]);
    let output = Command::new(support::liyana())
        .args(["check", "--solver"])
        .arg(entry)
        .output()
        .expect("run liyana check --solver");
    let text = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    for expected in [
        "error[E4007]",
        "for `n = 65536`",
        "the condition `(1 <= self) && (self <= 65535)` of 'Port' is always true here",
        "the solver does not know the value of `q`",
    ] {
        assert!(text.contains(expected), "expected={expected}\n{text}");
    }
}

#[test]
fn attributes_know_refinement_types() {
    assert_errors(
        r#"
#[derive(Eq)]
type Port = Int where 1 <= self;
#[must_end(close)]
type Id = Int where 1 <= self;
#[must_end(close)]
newtype Lock = Int where 1 <= self;
impl Lock { fn close(self) -> Int { self.0 } }
fn a(n: Int) -> Int { let lock = Lock::try_new(n); 4 }
fn b(n: Int) -> Int { match Lock::try_new(n) { Some(lock) => lock.close(), None => 0 } }
fn main() -> Int { 0 }
"#,
        &[
            ("E1358", "#[derive(Eq)]", "a refinement type"),
            (
                "E2027",
                "#[must_end(close)]\ntype Id",
                "not supported on a refinement type",
            ),
        ],
    );
    assert_errors(
        r#"
#[must_end(close)]
newtype Lock = Int where 1 <= self;
impl Lock { fn close(self) -> Int { self.0 } }
fn a(n: Int) -> Int { let lock = Lock::try_new(n); 4 }
fn b(n: Int) -> Int { match Lock::try_new(n) { Some(lock) => lock.close(), None => 0 } }
fn main() -> Int { 0 }
"#,
        &[(
            "E2025",
            "}\nfn b",
            "it can hold a 'Lock', which must be ended with `close`",
        )],
    );
}

#[test]
fn tools_show_a_refinement_type_as_the_program_writes_it() {
    let source = r#"
import std.vec;
type Port = Int where 1 <= self && self <= 65535;
newtype Percent = Int where 0 <= self && self <= 100;
type Ports[T] = Vec[T];
struct Pair(Int, Int) invariant self.0 > 2 && self.1 > 0;
const HTTP: Port = Port(80);
fn next(p: Port) -> Int requires p < 100 { p + 1 }
fn main() -> Int { 0 }
"#;
    let (dir, entry) = project(&[("main", source)]);
    let root = dir.path().to_str().expect("path of the project");
    let aic = |args: &[&str]| {
        let mut command = Command::new(support::liyana());
        let output = command.args(args).output().expect("run aic");
        let error = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success(), "args={args:?}\nstderr={error}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let symbols: serde_json::Value =
        serde_json::from_str(&aic(&["symbols", "--project", root, "--json"])).expect("json");
    let symbols = symbols["symbols"].as_array().expect("symbols");
    let mut found: Vec<_> = (symbols.iter())
        .map(|it| {
            let [kind, name, signature] =
                ["kind", "name", "signature"].map(|key| it[key].as_str().unwrap_or("?"));
            format!("{kind} {name}: {signature}")
        })
        .filter(|it| !it.starts_with("module"))
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            "const HTTP: const HTTP: Port",
            "function main: fn main() -> Int",
            "function next: fn next(p: Port) -> Int requires p < 100",
            "struct Pair: struct Pair(Int, Int) invariant self.0 > 2 && self.1 > 0",
            "struct Percent: newtype Percent = Int where 0 <= self && self <= 100",
            "struct Port: type Port = Int where 1 <= self && self <= 65535",
            "type Ports: type Ports[T] = Vec[T]",
        ]
    );
    let docs = dir.path().join("docs");
    let docs_text = docs.to_str().expect("path of the docs");
    let entry = entry.to_str().expect("path of the entry");
    aic(&["doc", entry, "--output", docs_text, "--format", "markdown"]);
    let mut text = String::new();
    for file in std::fs::read_dir(&docs).expect("docs").flatten() {
        text += &std::fs::read_to_string(file.path()).unwrap_or_default();
    }
    for expected in [
        "type Port = Int where (1 <= self) && (self <= 65535)
",
        "newtype Percent = Int where (0 <= self) && (self <= 100)
",
        "- Invariant: `((self.0 > 2) && (self.1 > 0))`",
        "- Invariant: `((1 <= self) && (self <= 65535))`",
        "fn Port::try_new(value: Int) -> Option[Port]",
        "- Requires: `(p < 100)`",
    ] {
        assert!(text.contains(expected), "expected={expected}\n{text}");
    }
    for hidden in ["p.0", "0 <= 0", "__aic_"] {
        assert!(!text.contains(hidden), "hidden={hidden}\n{text}");
    }
}
