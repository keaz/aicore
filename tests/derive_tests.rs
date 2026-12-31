//! `#[derive(..)]` for the core traits and for JSON (TRAIT-T6, #482): derived traits do
//! what an `impl` with the same rule does, in programs that run under
//! `liyana run --check-leaks`, and the diagnostics of derives that are not possible.
//!
//! Every program here passes `liyana check` first, so a program that the checker
//! accepts and the code generator refuses fails its test.

use std::path::Path;
use std::process::Command;

use liyana::diagnostics::Severity;
use tempfile::tempdir;

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

const PRELUDE: &str = r#"
import std.box;
import std.io;
import std.map;
import std.string;
import std.traits;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
"#;

fn assert_file_lines(entry: &Path, expected: &[&str]) {
    let output = Command::new(support::liyana())
        .args(["run", "--check-leaks"])
        .arg(entry)
        .env("LIYANA_LEAK_TRACE", "1")
        .output()
        .expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines, expected, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

fn assert_lines(source: &str, expected: &[&str]) {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    std::fs::write(&file, source).expect("write source");
    assert_file_lines(&file, expected);
}

/// The errors of a program as `CODE message (help)`.
fn errors(source: &str) -> Vec<String> {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    std::fs::write(&path, format!("{source}\nfn main() -> Int {{ 0 }}\n")).expect("write source");
    let front = run_on_compiler_stack("derive", move || run_frontend(&path))
        .expect("compiler thread")
        .expect("frontend");
    let found = front.diagnostics.iter();
    found
        .filter(|diagnostic| matches!(diagnostic.severity, Severity::Error))
        .map(|it| format!("{} {} ({})", it.code, it.message, it.help.join("; ")))
        .collect()
}

/// Each program has exactly one error, which has all the given parts.
fn assert_errors(cases: &[(&str, &[&str])]) {
    for (source, parts) in cases {
        let found = errors(source);
        let [error] = &found[..] else {
            panic!("{source}\nexpected one error, found {found:#?}");
        };
        for part in *parts {
            assert!(error.contains(part), "{source}\nno '{part}' in: {error}");
        }
    }
}

/// The hand-written `impl` blocks have the rule that the derive promises. Both
/// kinds of types answer each question for each pair of values.
#[test]
fn derived_traits_match_hand_written_ones() {
    let source = format!(
        r#"{PRELUDE}
#[derive(Eq, Ord, Hash, Debug, Clone)]
struct Card {{ suit: Int, name: String }}
#[derive(Eq, Ord, Hash, Debug, Clone)]
enum Move {{ Pass, Draw(Int), Play {{ card: Card, last: Bool }}, Swap(Int, String) }}
#[derive(Eq, Ord, Hash, Debug, Clone, Display)]
enum Color {{ Red, Green }}
#[derive(Display)]
struct Id(Int);

struct OwnCard {{ suit: Int, name: String }}
enum OwnMove {{ Pass, Draw(Int), Play {{ card: OwnCard, last: Bool }}, Swap(Int, String) }}
enum OwnColor {{ Red, Green }}
struct OwnId(Int);

fn then(first: Ordering, second: Ordering) -> Ordering {{
    if first == Ordering::Equal {{ second }} else {{ first }}
}}

impl Eq[OwnCard] {{
    fn eq(self: OwnCard, other: OwnCard) -> Bool {{
        self.suit == other.suit && self.name == other.name
    }}
}}
impl Ord[OwnCard] {{
    fn cmp(self: OwnCard, other: OwnCard) -> Ordering {{
        then(self.suit.cmp(other.suit), self.name.cmp(other.name))
    }}
}}
impl Hash[OwnCard] {{
    fn hash(self: OwnCard) -> UInt64 {{ (self.suit, self.name).hash() }}
}}
impl Debug[OwnCard] {{
    fn debug(self: OwnCard) -> String {{
        f"Card {{{{ suit: {{self.suit}}, name: {{self.name.debug()}} }}}}"
    }}
}}
impl Clone[OwnCard] {{
    fn clone(self: OwnCard) -> OwnCard {{
        OwnCard {{ suit: self.suit.clone(), name: self.name.clone() }}
    }}
}}

fn place(it: OwnMove) -> Int {{
    match it {{ Pass => 0, Draw(_) => 1, Play {{ .. }} => 2, Swap(_, _) => 3 }}
}}
impl Eq[OwnMove] {{
    fn eq(self: OwnMove, other: OwnMove) -> Bool {{ self.cmp(other) == Ordering::Equal }}
}}
impl Ord[OwnMove] {{
    fn cmp(self: OwnMove, other: OwnMove) -> Ordering {{
        match (self, other) {{
            (Draw(a), Draw(b)) => a.cmp(b),
            (Play {{ card: a, last: x }}, Play {{ card: b, last: y }}) => then(a.cmp(b), x.cmp(y)),
            (Swap(a, x), Swap(b, y)) => then(a.cmp(b), x.cmp(y)),
            _ => place(self).cmp(place(other)),
        }}
    }}
}}
impl Hash[OwnMove] {{
    fn hash(self: OwnMove) -> UInt64 {{ place(self).hash() }}
}}
impl Debug[OwnMove] {{
    fn debug(self: OwnMove) -> String {{
        match self {{
            Pass => "Pass",
            Draw(n) => f"Draw({{n}})",
            Play {{ card, last }} => f"Play {{{{ card: {{card.debug()}}, last: {{last}} }}}}",
            Swap(n, name) => f"Swap({{n}}, {{name.debug()}})",
        }}
    }}
}}
impl Clone[OwnMove] {{
    fn clone(self: OwnMove) -> OwnMove {{
        match self {{
            Pass => Pass,
            Draw(n) => Draw(n),
            Play {{ card, last }} => Play {{ card: card.clone(), last: last }},
            Swap(n, name) => Swap(n, name.clone()),
        }}
    }}
}}
impl Display[OwnColor] {{
    fn display(self: OwnColor) -> String {{ match self {{ Red => "Red", Green => "Green" }} }}
}}
impl Display[OwnId] {{ fn display(self: OwnId) -> String {{ f"{{self.0}}" }} }}

fn all_moves() -> Vec[Move] {{
    [
        Pass, Draw(1), Draw(2), Swap(1, "a"), Swap(1, "b"), Swap(0, "c"),
        Play {{ card: Card {{ suit: 1, name: "ten" }}, last: false }},
        Play {{ card: Card {{ suit: 1, name: "ten" }}, last: true }},
        Play {{ card: Card {{ suit: 1, name: "a\"b" }}, last: false }},
        Play {{ card: Card {{ suit: 0, name: "z" }}, last: true }},
    ]
}}
fn all_own_moves() -> Vec[OwnMove] {{
    [
        Pass, Draw(1), Draw(2), Swap(1, "a"), Swap(1, "b"), Swap(0, "c"),
        Play {{ card: OwnCard {{ suit: 1, name: "ten" }}, last: false }},
        Play {{ card: OwnCard {{ suit: 1, name: "ten" }}, last: true }},
        Play {{ card: OwnCard {{ suit: 1, name: "a\"b" }}, last: false }},
        Play {{ card: OwnCard {{ suit: 0, name: "z" }}, last: true }},
    ]
}}

/// What the traits say about each pair of `items`.
fn answers[T: Eq + Ord + Hash + Debug + Clone](items: Vec[T]) -> Vec[String] {{
    let mut found: Vec[String] = [];
    for a in items {{
        found = vec.push(found, a.debug());
        found = vec.push(found, a.clone().debug());
        for b in items {{
            // Equal values have equal hashes.
            let agrees = a != b || a.hash() == b.hash();
            found = vec.push(found, f"{{a == b}} {{a.cmp(b).debug()}} {{a < b}} {{a >= b}} {{agrees}}");
        }}
    }}
    found
}}

fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    let derived = answers(all_moves());
    let written = answers(all_own_moves());
    println_bool(derived == written);
    println_int(vec.vec_len(derived));
    println_str(all_moves().debug());
    let card = Card {{ suit: 1, name: "x" }};
    println_bool(card.hash() == OwnCard {{ suit: 1, name: "x" }}.hash());
    println_str(f"{{Color::Red}} {{OwnColor::Red}} {{Color::Green}} {{OwnColor::Green}} {{Id(-5)}} {{OwnId(-5)}}");
    0
}}
"#
    );
    assert_lines(
        &source,
        &[
            "true",
            "120",
            "[Pass, Draw(1), Draw(2), Swap(1, \"a\"), Swap(1, \"b\"), Swap(0, \"c\"), \
             Play { card: Card { suit: 1, name: \"ten\" }, last: false }, \
             Play { card: Card { suit: 1, name: \"ten\" }, last: true }, \
             Play { card: Card { suit: 1, name: \"a\\\"b\" }, last: false }, \
             Play { card: Card { suit: 0, name: \"z\" }, last: true }]",
            "true",
            "Red Red Green Green -5 -5",
        ],
    );
}

/// The type arguments decide, a type can contain itself, and the text of a value
/// looks like the code that makes it.
#[test]
fn a_type_has_a_derived_trait_when_its_parts_have_it() {
    let source = format!(
        r#"{PRELUDE}
#[derive(Eq, Ord, Hash, Debug, Clone)]
struct Pair[T] {{ a: T, b: Option[T] }}
#[derive(Debug, Clone)]
enum Holder[T] {{ One(T), Two(T, T), Named {{ it: T }}, Empty }}
#[derive(Eq, Ord, Hash, Debug, Clone)]
struct Unit;
#[derive(Eq, Ord, Hash, Debug, Clone)]
struct Both(Int, String);
#[derive(Ord, Hash, Debug, Clone)]
struct Tree {{ value: Int, children: Vec[Tree] }}
#[derive(Ord, Debug, Clone)]
enum List {{ Nil, Cons(Int, Box[List]) }}

trait Show[T] {{ fn show(self: T) -> String; }}
impl[T: Debug] Show[Vec[T]] {{ fn show(self: Vec[T]) -> String {{ self.debug() }} }}

fn largest[T: Ord + Clone](items: Vec[T], first: T) -> T {{
    let mut best = first;
    for item in items {{ if item > best {{ best = item.clone(); }} }}
    best
}}
total fn is_less(a: Both, b: Both) -> Bool {{ a < b }}

fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    let pairs = [Pair {{ a: "x", b: None }}, Pair {{ a: "y", b: Some("z") }}];
    println_str(largest(pairs, Pair {{ a: "a", b: None }}).debug());
    // A `Pair[Float]` has no `Ord`, and the other traits all the same.
    println_str(Pair {{ a: 1.5, b: None }}.clone().debug());
    println_str([Holder::One((1, 2)), Two((1, 2), (3, 4)), Named {{ it: (5, 6) }}, Empty].show());
    println_str(f"{{Unit.debug()}} {{Unit < Unit}} {{Unit.hash() == Unit.hash()}}");
    let both = Both(1, "b");
    println_str(f"{{both.debug()}} {{is_less(both, Both(1, "a"))}}");
    let tree = Tree {{ value: 1, children: [Tree {{ value: 2, children: [] }}] }};
    let other = Tree {{ value: 1, children: [Tree {{ value: 3, children: [] }}] }};
    println_str(tree.clone().debug());
    println_str(f"{{tree < other}} {{tree.hash() == other.hash()}} {{tree == tree.clone()}}");
    let list = Cons(1, box.new_box(Cons(2, box.new_box(Nil))));
    println_str(f"{{list.debug()}} {{list.cmp(Cons(1, box.new_box(Nil))).debug()}}");
    0
}}
"#
    )
    .replace("{is_less(both, Both(1, \"a\"))}", "{is_less(both, small)}")
    .replace(
        "    let both = Both(1, \"b\");\n",
        "    let both = Both(1, \"b\");\n    let small = Both(1, \"a\");\n",
    );
    assert_lines(
        &source,
        &[
            "Pair { a: \"y\", b: Some(\"z\") }",
            "Pair { a: 1.5, b: None }",
            "[One((1, 2)), Two((1, 2), (3, 4)), Named { it: (5, 6) }, Empty]",
            "Unit false true",
            "Both(1, \"b\") false",
            "Tree { value: 1, children: [Tree { value: 2, children: [] }] }",
            "true false true",
            "Cons(1, Cons(2, Nil)) Greater",
        ],
    );
}

/// An `impl` of a part decides inside the derived type too, and `drop` runs once.
#[test]
fn an_impl_decides_inside_a_derived_type() {
    let source = format!(
        r#"{PRELUDE}
struct Loud {{ n: Int }}
impl Clone[Loud] {{ fn clone(self: Loud) -> Loud {{ Loud {{ n: self.n + 1 }} }} }}
impl Debug[Loud] {{ fn debug(self: Loud) -> String {{ f"loud {{self.n}}" }} }}
impl Ord[Loud] {{ fn cmp(self: Loud, other: Loud) -> Ordering {{ other.n.cmp(self.n) }} }}
impl Hash[Loud] {{ fn hash(self: Loud) -> UInt64 {{ 7u64 }} }}

#[derive(Clone, Debug, Ord, Hash)]
struct Around {{ name: String, items: Vec[Loud], one: Option[Loud], inner: Box[Loud] }}
#[derive(Clone, Debug, Ord)]
enum List {{ Nil, Cons {{ head: Loud, tail: Box[List] }}, Two(Loud, Int) }}

#[derive(Debug, Ord, Hash)]
struct Guard {{ name: String }}
impl Drop[Guard] {{
    fn drop(self: Guard) -> () effects {{ io }} capabilities {{ io }} {{ println_str(f"drop {{self.name}}"); }}
}}

fn loud(n: Int) -> Loud {{ Loud {{ n: n }} }}
fn around(n: Int) -> Around {{
    Around {{ name: "a", items: [loud(1), loud(n)], one: Some(loud(3)), inner: box.new_box(loud(4)) }}
}}

fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    let a = around(2);
    println_str(a.debug());
    println_str(a.clone().debug());
    println_str(f"{{a < around(3)}} {{a.hash() == around(3).hash()}} {{a == around(3)}}");
    let list = List::Cons {{ head: loud(1), tail: box.new_box(Two(loud(2), 5)) }};
    println_str(list.clone().debug());
    println_bool(list < List::Cons {{ head: loud(0), tail: box.new_box(Nil) }});
    let first = Guard {{ name: "first" }};
    let second = Guard {{ name: "second" }};
    println_str(f"{{first.debug()}} {{first < second}} {{first.hash() == second.hash()}}");
    0
}}
"#
    );
    assert_lines(
        &source,
        &[
            "Around { name: \"a\", items: [loud 1, loud 2], one: Some(loud 3), inner: loud 4 }",
            "Around { name: \"a\", items: [loud 2, loud 3], one: Some(loud 4), inner: loud 5 }",
            "false true false",
            "Cons { head: loud 2, tail: Two(loud 3, 5) }",
            "true",
            "Guard { name: \"first\" } true false",
            "drop second",
            "drop first",
        ],
    );
}

/// Operators, interpolation and map keys find a derived trait without
/// `import std.traits;`. A trait `Ord` of the program is another one.
#[test]
fn a_derive_needs_no_import() {
    assert_lines(
        r#"
import std.io;
import std.map;

trait Ord[T] { fn rank(self: T) -> Int; }

#[derive(Ord, Hash, Display)]
struct UserId(String);
#[derive(Ord, Display)]
enum Level { Low, High }
impl Ord[Level] { fn rank(self: Level) -> Int { 5 } }

fn main() -> Int effects { io } capabilities { io } {
    let ann = UserId("ann");
    println_str(f"{ann} {ann < UserId("bob")} {Level::High} {Level::Low < High} {High.rank()}");
    let mut ages: Map[UserId, Int] = map.new_map();
    ages = map.insert(ages, ann, 30);
    ages = map.insert(ages, UserId("ann"), 31);
    ages = map.insert(ages, UserId("Bob"), 32);
    for id in map.keys(ages) {
        println_str(f"{id}");
    }
    0
}
"#
        .replace("ann < UserId(\"bob\")", "ann < bob")
        .replace(
            "    let ann = UserId(\"ann\");\n",
            "    let ann = UserId(\"ann\");\n    let bob = UserId(\"bob\");\n",
        )
        .as_str(),
        &["ann true High true 5", "Bob", "ann"],
    );
}

/// Only the type with the derive has the trait, and a text shows the name that the
/// program wrote.
#[test]
fn types_with_one_name_in_two_modules_stay_apart() {
    let dir = tempdir().expect("tempdir");
    let files = [
        (
            "aic.toml",
            "[package]\nname = \"derive_names\"\nmain = \"src/main.aic\"\n",
        ),
        (
            "src/a.aic",
            "module derive_names.a;\nimport std.traits;\n\
             #[derive(Ord, Debug)]\npub struct Id { n: Int }\n\
             #[derive(Debug)]\npub enum Step { Go { by: Int } }\n\
             pub fn make(n: Int) -> Id { Id { n: n } }\n\
             pub fn text() -> String { (make(1), Step::Go { by: 2 }).debug() }\n",
        ),
        (
            "src/b.aic",
            "module derive_names.b;\nimport std.traits;\n\
             pub struct Id { s: String }\n\
             impl Debug[Id] { fn debug(self: Id) -> String { f\"own {self.s}\" } }\n\
             #[derive(Debug, Clone)]\npub enum Step { Go(Id) }\n\
             pub fn text() -> String { Step::Go(Id { s: \"x\" }).clone_text() }\n\
             impl Step { fn clone_text(self) -> String { self.debug() } }\n",
        ),
        (
            "src/main.aic",
            "module derive_names.main;\nimport derive_names.a;\nimport derive_names.b;\nimport std.io;\n\
             fn main() -> Int effects { io } capabilities { io } {\n\
                 println_str(a.text());\n    println_str(b.text());\n\
                 println_bool(a.make(1) < a.make(2));\n    0\n}\n",
        ),
    ];
    std::fs::create_dir_all(dir.path().join("src")).expect("create folder");
    for (name, source) in files {
        let source = source.replace("#[derive(Debug, Clone)]", "#[derive(Debug)]");
        std::fs::write(dir.path().join(name), source).expect("write source");
    }
    assert_file_lines(
        &dir.path().join("src/main.aic"),
        &["(Id { n: 1 }, Go { by: 2 })", "Go(own x)", "true"],
    );
}

/// The same for JSON, in both directions: each kind of type reads what the other wrote.
#[test]
fn derived_json_matches_hand_written_impls() {
    let source = format!(
        r#"import std.json;
{PRELUDE}
#[derive(Serialize, Deserialize, Debug, Clone)]
struct Card {{ suit: Int, name: String }}
#[derive(Serialize, Deserialize, Debug, Clone)]
enum Move {{ Pass, Draw(Int), Play {{ card: Card, last: Bool }}, Swap(Int, String), Many(Vec[Card]) }}

#[derive(Debug, Clone)]
struct OwnCard {{ suit: Int, name: String }}
#[derive(Debug, Clone)]
enum OwnMove {{ Pass, Draw(Int), Play {{ card: OwnCard, last: Bool }}, Swap(Int, String), Many(Vec[OwnCard]) }}

fn object(first: String, one: JsonValue, second: String, two: JsonValue) -> Result[JsonValue, JsonError] {{
    object_set(object_set(object_empty(), first, one)?, second, two)
}}
fn field(value: JsonValue, name: String) -> Result[JsonValue, JsonError] {{
    match object_get(value, name)? {{ Some(it) => Ok(it), None => Err(MissingField(name)) }}
}}
fn tagged(name: String, value: JsonValue) -> Result[JsonValue, JsonError] {{
    object("tag", encode_string(name), "value", value)
}}

impl Serialize[OwnCard] {{
    fn to_json(self: OwnCard) -> Result[JsonValue, JsonError] {{
        object("suit", encode_int(self.suit), "name", encode_string(self.name))
    }}
}}
impl Deserialize[OwnCard] {{
    fn from_json(value: JsonValue) -> Result[OwnCard, JsonError] {{
        Ok(OwnCard {{ suit: decode_int(field(value, "suit")?)?, name: decode_string(field(value, "name")?)? }})
    }}
}}
impl Serialize[OwnMove] {{
    fn to_json(self: OwnMove) -> Result[JsonValue, JsonError] {{
        match self {{
            Pass => tagged("Pass", encode_null()),
            Draw(n) => tagged("Draw", encode_int(n)),
            Play {{ card: c, last: l }} => tagged("Play", object("card", c.to_json()?, "last", encode_bool(l))?),
            Swap(n, t) => tagged("Swap", object("0", encode_int(n), "1", encode_string(t))?),
            Many(cards) => {{
                let mut items: Vec[JsonValue] = [];
                for card in cards {{ items = vec.push(items, card.to_json()?); }};
                tagged("Many", array_of(items)?)
            }},
        }}
    }}
}}
impl Deserialize[OwnMove] {{
    fn from_json(value: JsonValue) -> Result[OwnMove, JsonError] {{
        let inner = field(value, "value")?;
        match decode_string(field(value, "tag")?)? {{
            "Pass" => Ok(OwnMove::Pass),
            "Draw" => Ok(OwnMove::Draw(decode_int(inner)?)),
            "Play" => Ok(OwnMove::Play {{
                card: OwnCard::from_json(field(inner, "card")?)?,
                last: decode_bool(field(inner, "last")?)?,
            }}),
            "Swap" => Ok(OwnMove::Swap(decode_int(field(inner, "0")?)?, decode_string(field(inner, "1")?)?)),
            "Many" => {{
                let mut cards: Vec[OwnCard] = [];
                for item in array_items(inner)? {{ cards = vec.push(cards, OwnCard::from_json(item)?); }};
                Ok(OwnMove::Many(cards))
            }},
            _ => Err(InvalidType("tag")),
        }}
    }}
}}

fn text_of(json: Result[JsonValue, JsonError]) -> String {{
    match json {{ Ok(value) => value.raw, Err(_) => "error" }}
}}
// What `from_json` makes of the text, as `debug` shows it.
fn read[T: Deserialize + Debug](text: String) -> String {{
    match parse(text) {{
        Ok(json) => match T::from_json(json) {{ Ok(it) => it.debug(), Err(_) => "error" }},
        Err(_) => "no JSON",
    }}
}}
fn texts[T: Serialize](items: Vec[T]) -> Vec[String] {{
    let mut found: Vec[String] = [];
    for item in items {{ found = vec.push(found, text_of(item.to_json())); }};
    found
}}

fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    let derived = texts([
        Move::Pass, Move::Draw(-7), Move::Play {{ card: Card {{ suit: 1, name: "a\"b" }}, last: true }},
        Move::Swap(2, "é"), Move::Many([]), Move::Many([Card {{ suit: 3, name: "" }}, Card {{ suit: 4, name: "x" }}]),
    ]);
    let written = texts([
        OwnMove::Pass, OwnMove::Draw(-7), OwnMove::Play {{ card: OwnCard {{ suit: 1, name: "a\"b" }}, last: true }},
        OwnMove::Swap(2, "é"), OwnMove::Many([]), OwnMove::Many([OwnCard {{ suit: 3, name: "" }}, OwnCard {{ suit: 4, name: "x" }}]),
    ]);
    println_bool(derived == written);
    for text in derived {{
        println_str(text);
        println_bool(string.replace(read::[OwnMove](text), "Own", "") == read::[Move](text));
    }};
    // The errors are the same, too.
    for text in ["1", "{{\"tag\":\"Draw\"}}", "{{\"tag\":\"Draw\",\"value\":\"1\"}}", "{{\"tag\":\"Many\",\"value\":[1]}}"] {{
        println_str(f"{{read::[Move](text)}} {{read::[OwnMove](text)}}");
    }};
    0
}}
"#
    );
    assert_lines(
        &source,
        &[
            "true",
            r#"{"tag":"Pass","value":null}"#,
            "true",
            r#"{"tag":"Draw","value":-7}"#,
            "true",
            r#"{"tag":"Play","value":{"card":{"name":"a\"b","suit":1},"last":true}}"#,
            "true",
            r#"{"tag":"Swap","value":{"0":2,"1":"é"}}"#,
            "true",
            r#"{"tag":"Many","value":[]}"#,
            "true",
            r#"{"tag":"Many","value":[{"name":"","suit":3},{"name":"x","suit":4}]}"#,
            "true",
            "error error",
            "error error",
            "error error",
            "error error",
        ],
    );
}

#[test]
fn a_part_without_the_trait_is_reported_at_the_derive() {
    assert_errors(&[
        (
            "#[derive(Eq, Debug, Ord)] struct A { n: Int, price: Float }",
            &[
                "E1359",
                "cannot derive `Ord` for 'A'",
                "the field 'price' has no `Ord`",
                "NaN has no place in an order",
            ],
        ),
        (
            "#[derive(Hash)] enum A { X, Y(Float), Z { a: Int, b: Float } }",
            &[
                "E1359",
                "the payload of the variant 'Y' and one other part have no `Hash`",
            ],
        ),
        (
            "#[derive(Hash)] enum A { X, Z { a: Int, b: (Int, Float) } }",
            &["E1359", "the field 'b' of the variant 'Z' has no `Hash`"],
        ),
        (
            "#[derive(Eq)] struct A { f: Fn(Int) -> Int }",
            &["E1359", "the field 'f' has no `Eq`"],
        ),
        (
            "import std.fs; #[derive(Clone)] struct A { file: FileHandle }",
            &["E1359", "'FileHandle' has no `Clone`"],
        ),
        (
            "struct B { n: Int } #[derive(Ord)] struct A[T] { t: T, b: B }",
            &[
                "E1359",
                "cannot derive `Ord` for 'A[T]'",
                "write `#[derive(Ord)]` before the declaration of 'B'",
            ],
        ),
        // The type argument decides in a type parameter.
        (
            "#[derive(Ord)] struct B[T] { t: T } #[derive(Ord)] struct A { b: B[Float], c: B[Int] }",
            &["E1359", "the field 'b' has no `Ord`", "field 'B.t'"],
        ),
        (
            "#[derive(Ord)] struct B[T] { t: T } fn f(a: B[Float]) -> Bool { a < a }",
            &["E1355", "field 'B.t': 'Float64' has no `Ord`"],
        ),
        // Only the type with the wrong part gets an error.
        (
            "#[derive(Ord)] struct A { b: B } #[derive(Ord)] struct B { x: Float }",
            &["E1359", "cannot derive `Ord` for 'B'"],
        ),
        // A type that is not there has an error of its own.
        (
            "#[derive(Ord)] struct A { b: Missing }",
            &["E1228", "unknown type 'Missing'"],
        ),
    ]);
}

#[test]
fn a_type_without_a_json_form_is_refused() {
    let json = |rest: &str| format!("import std.json; import std.vec; {rest}");
    let one = "struct One { x: Int }
        impl Serialize[One] { fn to_json(self: One) -> Result[JsonValue, JsonError] { Ok(encode_int(self.x)) } }";
    let cases: &[(String, &[&str])] = &[
        (
            json("struct B { x: Int } #[derive(Serialize)] struct A { b: B }"),
            &["E1359", "the field 'b' has no `Serialize`", "write `#[derive(Serialize)]`"],
        ),
        (
            json("import std.set; #[derive(Deserialize)] struct A { b: Set[Int] }"),
            &["E1359", "JSON has no list of this kind; use a `Vec[Int]`"],
        ),
        (
            json("import std.map; #[derive(Serialize)] struct A { b: Map[Int, Int] }"),
            &["E1359", "its keys are 'Int'; use `String` keys"],
        ),
        (
            json("import std.map; fn f[K](m: Map[K, Int]) -> Result[JsonValue, JsonError] { encode(m) }"),
            &["E1319", "its keys are 'K'"],
        ),
        (
            json("import std.map; #[derive(Serialize)] struct A[K] { b: Map[K, Int] }
                fn f(a: A[String], b: A[Int]) -> Result[JsonValue, JsonError] { a.to_json()?; b.to_json() }"),
            &["E1228", "field 'A.b'", "its keys are 'Int'"],
        ),
        (
            json("trait Source[S] { type Item; fn next(self: S) -> Option[Self::Item]; }
                struct Funs(Int);
                impl Source[Funs] { type Item = Fn(Int) -> Int; fn next(self: Funs) -> Option[Fn(Int) -> Int] { None } }
                fn f[S: Source](source: S) -> Result[JsonValue, JsonError] { encode(source.next()) }
                fn g() -> Result[JsonValue, JsonError] { f(Funs(1)) }"),
            &["E1319", "for type parameter 'S::Item'", "a function is code"],
        ),
        (
            json("#[derive(Serialize)] struct A { b: Fn(Int) -> Int }"),
            &["E1359", "because a function is code"],
        ),
        // A form has two directions. One `impl` says nothing about the other.
        (
            json(&format!("{one} #[derive(Deserialize)] struct A {{ b: One }}")),
            &["E1359", "'One' has no `Deserialize`: add `impl Deserialize[One]"],
        ),
        (
            json(&format!("{one} fn f(j: JsonValue) -> Result[One, JsonError] {{ decode_with(j, None()) }}")),
            &["E1319", "'One' has no JSON form", "add `impl Deserialize[One]"],
        ),
        (
            json("#[derive(Deserialize)] struct A { x: Int }
                impl Serialize[A] { fn to_json(self: A) -> Result[JsonValue, JsonError] { Ok(encode_int(self.x)) } }"),
            &["E1360", "it has an `impl Serialize`", "write both"],
        ),
        // The traits need a derive, `encode` does not.
        (
            json("struct A { x: Int } fn f(a: A) -> Result[JsonValue, JsonError] { encode([a])?; a.to_json() }"),
            &["E1228", "'A' has no `Serialize`"],
        ),
        (
            json("struct A { x: Int } fn f(j: JsonValue) -> Result[A, JsonError] { A::from_json(j) }"),
            &["E1218", "'A' has no `Deserialize`"],
        ),
        (
            json("#[derive(Deserialize)] struct A { x: Int }
                fn f(a: A, j: JsonValue) -> Result[A, JsonError] { a.from_json(j) }"),
            &["E1228", "call it with the type, `A::from_json(..)`"],
        ),
    ];
    for (source, parts) in cases {
        assert_errors(&[(source, parts)]);
    }
}

#[test]
fn a_derive_that_would_be_wrong_is_refused() {
    let drop = "trait Drop[T] { fn drop(self: T) -> (); }";
    let with_drop = |rest: &str| format!("import std.traits; {drop} {rest}");
    let dropped = with_drop(
        "#[derive(Debug, Clone)] struct A { n: Int } impl Drop[A] { fn drop(self: A) -> () { } }",
    );
    assert_errors(&[
        (
            "#[derive(Display)] struct A { x: Int, y: Int }",
            &[
                "E1360",
                "it has 2 fields",
                "derive `Debug`",
                "`impl Display[A]",
            ],
        ),
        (
            "#[derive(Display)] struct A;",
            &["E1360", "it has no field"],
        ),
        (
            "#[derive(Display)] enum A { X, Y(Int) }",
            &["E1360", "the variant 'Y' has a payload"],
        ),
        (
            &dropped,
            &[
                "E1360",
                "cannot derive `Clone` for 'A'",
                "`drop`",
                "`impl Clone[A]",
            ],
        ),
        (
            "import std.traits; #[derive(Hash)] struct A { x: Int }
            impl Eq[A] { fn eq(self: A, other: A) -> Bool { true } }",
            &[
                "E1360",
                "it has an `impl Eq`",
                "write both",
                "`impl Hash[A]",
            ],
        ),
        (
            "import std.traits; #[derive(Ord)] struct A[T] { x: T }
            impl Eq[A[Int]] { fn eq(self: A[Int], other: A[Int]) -> Bool { true } }",
            &[
                "E1360",
                "it has an `impl Eq`",
                "write both",
                "`impl Ord[A[T]]",
            ],
        ),
        (
            "import std.traits; #[derive(Debug)] struct A { x: Int }
            impl Debug[A] { fn debug(self: A) -> String { \"a\" } }",
            &["E1351", "`Debug` is derived for 'A'", "remove the `impl`"],
        ),
        (
            "import std.traits; #[derive(Eq, Hash)] struct A[T] { x: T }
            impl Eq[A[Int]] { fn eq(self: A[Int], other: A[Int]) -> Bool { true } }",
            &["E1351", "`Eq` is derived for 'A[T]'"],
        ),
    ]);
}

/// `S::Item` is the type that the `impl` of the trait says, also inside a derived type.
#[test]
fn json_of_associated_types_is_that_of_their_types() {
    let source = r#"
import std.io;
import std.json;
import std.traits;
import std.vec;

trait Source[S] { type Item; fn next(self: S) -> Option[Self::Item]; }
struct Words { text: String }
impl Source[Words] { type Item = String; fn next(self: Words) -> Option[String] { Some(self.text) } }
struct Numbers { from: Int }
impl Source[Numbers] { type Item = Int; fn next(self: Numbers) -> Option[Int] { Some(self.from) } }

#[derive(Serialize, Deserialize, Debug)]
struct Peek[S: Source] { item: Option[S::Item], items: Vec[S::Item] }

fn by_form[S: Source](source: S) -> Result[String, JsonError] {
    let json = encode(source.next())?;
    Ok(json.raw)
}
fn by_trait[S: Source](peek: Peek[S]) -> Result[String, JsonError] where S::Item: Serialize {
    let json = peek.to_json()?;
    Ok(json.raw)
}
fn show(result: Result[String, JsonError]) -> () effects { io } capabilities { io } {
    match result { Ok(text) => println_str(text), Err(_) => println_str("error") }
}

fn main() -> Int effects { io } capabilities { io } {
    let words: Peek[Words] = Peek { item: Some("a"), items: ["b"] };
    show(by_trait(words));
    show(by_form(Words { text: "w" }));
    show(by_form(Numbers { from: 4 }));
    match parse("{\"item\":{\"tag\":\"Some\",\"value\":7},\"items\":[8,9]}") {
        Ok(json) => {
            match Deserialize::from_json::[Peek[Numbers]](json) {
                Ok(back) => println_str(back.debug()),
                Err(_) => println_str("error"),
            };
            match Deserialize::from_json::[Peek[Words]](json) {
                Err(InvalidType(_)) => println_str("InvalidType"),
                _ => println_str("other"),
            };
        },
        Err(_) => println_str("no JSON"),
    };
    0
}
"#;
    assert_lines(
        source,
        &[
            r#"{"item":{"tag":"Some","value":"a"},"items":["b"]}"#,
            r#"{"tag":"Some","value":"w"}"#,
            r#"{"tag":"Some","value":4}"#,
            "Peek { item: Some(7), items: [8, 9] }",
            "InvalidType",
        ],
    );
}

/// An unexpected error goes into a log first, and an enum of a program can have one of `std`
/// in it. The test reads the files of `std`, so it also finds an error enum that is new.
#[test]
fn every_error_of_std_has_debug() {
    let mut imports = String::new();
    let mut lines = String::new();
    let mut fields = String::new();
    let mut expected = Vec::new();
    let mut enums = 0;
    let std_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("std");
    let mut files: Vec<_> = std::fs::read_dir(std_dir)
        .expect("read std")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.extension().is_some_and(|it| it == "aic"))
        .collect();
    files.sort();
    for file in files {
        let source = std::fs::read_to_string(&file).expect("read a module");
        let module = file.file_stem().expect("a name").to_string_lossy();
        let mut source = source.lines();
        while let Some(line) = source.next() {
            let name = line
                .strip_prefix("enum ")
                .and_then(|rest| rest.strip_suffix(" {"));
            let Some(name) = name.filter(|name| {
                name.ends_with("Error") || ["Signal", "TlsVersion", "JsonKind"].contains(name)
            }) else {
                continue;
            };
            enums += 1;
            imports += &format!("import std.{module};\n");
            fields += &format!("    Of{name}({name}),\n");
            let variants = source.by_ref().take_while(|line| *line != "}");
            for (index, variant) in variants
                .map(str::trim)
                .filter(|line| !line.starts_with("//"))
                .enumerate()
            {
                let variant = variant.trim_end_matches(',');
                let (variant, types) = variant.split_once('(').unwrap_or((variant, ""));
                let payload = types
                    .replace("String", "\"a\"")
                    .replace("FsError", "AlreadyExists()")
                    .replace("NetError", "Refused()")
                    .replace("TlsError", "HostnameMismatch()");
                let shown = match payload.strip_suffix(')') {
                    Some(values) => format!("{variant}({})", values.replace("()", "")),
                    None => variant.to_string(),
                };
                let call = if payload.is_empty() { ")" } else { &payload };
                lines += &format!(
                    "    let e{enums}x{index}: {name} = {variant}({call};\n    \
                     println_str(e{enums}x{index}.debug());\n"
                );
                if index == 0 {
                    lines += &format!("    println_str(Of{name}(e{enums}x0).debug());\n");
                    expected.push(shown.clone());
                    expected.push(format!("Of{name}({shown})"));
                } else {
                    expected.push(shown);
                }
            }
        }
    }
    assert!(enums >= 22, "{enums}");
    let source = format!(
        "{imports}import std.io;\nimport std.traits;\n#[derive(Debug)]\nenum Failure {{\n{fields}}}\n\
         fn main() -> Int effects {{ io }} capabilities {{ io }} {{\n{lines}    0\n}}\n"
    );
    let expected: Vec<&str> = expected.iter().map(String::as_str).collect();
    assert_lines(&source, &expected);
}
