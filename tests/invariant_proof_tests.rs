//! What the list of `liyana check --show-checks` says about a struct with an `invariant` that a
//! function got from somewhere else.
//!
//! The list counts on the invariant and names the struct, so that nobody takes the answer for
//! a proof about each program. [`BROKEN`] has the ways on which code sees a struct whose
//! invariant is false: each program prints such a struct, and the list must not count on it.
//! [`REFUSED`] has the ways that the compiler closes. The rule in
//! `src/contracts/rounds/trust.rs` needs each of these errors.

mod support;

#[path = "support/proofs.rs"]
mod proofs;

use std::fs;

use proofs::{aic, functions, program, stdout};
use serde_json::{json, Value};
use tempfile::tempdir;

const HEAD: &str = r#"import std.concurrent;
import std.io;
import std.option;
import std.panic;
import std.range;
import std.vec;

struct Span {
    low: Int,
    high: Int,
} invariant 0 <= low && low <= high && high <= 100

impl Span {
    fn end_at(&mut self, n: Int) -> () {
        self.high = n;
    }
}

fn width(span: Span) -> Int {
    span.high - span.low + 1
}

fn show(span: Span) -> () effects { io } capabilities { io } {
    let is_right = 0 <= span.low && span.low <= span.high && span.high <= 100;
    let word = if is_right { "right" } else { "broken" };
    println_str(f"{word} {span.low} {span.high} {width(span)}");
}
"#;

const DROP: &str = r#"
trait Drop[T] {
    fn drop(self: T) -> () effects { io, concurrency } capabilities { io, concurrency };
}
"#;

const PROVED: &str = r#"
struct Cursor {
    items: Vec[Int],
    at: Int,
} invariant 0 <= at && at < items.len()

struct Pair[T] {
    left: T,
    right: T,
    count: Int,
} invariant count > 0

enum Shape {
    Line(Span),
    Nothing,
}

impl Cursor {
    fn current(&self) -> Int {
        self.items[self.at]
    }
}

struct Holder {
    name: String,
    handle: Mutex[Int],
}

impl Drop[Holder] {
    fn drop(self: Holder) -> () effects { io, concurrency } capabilities { io, concurrency } {
        println_str(self.name);
    }
}

fn of_a_list(spans: Vec[Span]) -> Int {
    if spans.len() == 0 {
        return 0;
    };
    100 / (spans[0].high + 1)
}

fn of_an_enum(shape: Shape) -> Int {
    match shape {
        Line(span) => span.high - span.low,
        Nothing => 0,
    }
}

fn of_a_generic_struct(pair: Pair[Int]) -> Int {
    100 / pair.count
}

fn of_two(cursor: Cursor, span: Span) -> Int {
    cursor.items[cursor.at] / (span.high + 1)
}

fn after_a_loop(other: Span) -> Int {
    let mut span = Span { low: 0, high: 1 };
    let mut last = 0;
    for _ in 0..2 {
        last = 100 / (span.high + 1);
        span = other;
    };
    last
}

fn never(span: Span) -> Int {
    if span.low > span.high {
        return 100 / span.low;
    };
    1
}

fn own() -> Int {
    let span = Span { low: 1, high: 2 };
    span.high - span.low
}

fn with_a_difference(span: Span, n: Int) -> Int {
    span.high - n
}

fn main() -> Int effects { io, panic, concurrency } capabilities { io, concurrency } {
    let span = Span { low: 0, high: 100 };
    let cursor = Cursor { items: [7], at: 0 };
    println_int(width(span) + cursor.current() + of_a_list([span]) + of_an_enum(Line(span)));
    let pair = Pair { left: 1, right: 2, count: 1 };
    println_int(of_a_generic_struct(pair) + of_two(cursor, span) + after_a_loop(span));
    let Ok(lock) = concurrent.try_new_mutex(1) else { return 1 };
    let holder = Holder { name: "dropped", handle: lock };
    println_int(never(span) + own() + with_a_difference(span, 1));
    0
}
"#;

/// The answers of the places in the function `name`, each with its structs.
fn answers(functions: &[(String, Vec<Value>)], name: &str) -> Vec<(String, Value)> {
    let found = functions.iter().find(|(key, _)| key == name);
    let (_, places) = found.unwrap_or_else(|| panic!("no places in {name}"));
    let places = places.iter().map(|place| {
        let answer = place["answer"].as_str().expect("an answer");
        (answer.to_string(), place["relies_on"].clone())
    });
    places.collect()
}

#[test]
fn a_proof_names_the_invariants_that_it_needs() {
    let text = [HEAD, DROP, PROVED].concat();
    let found = functions(&program(&text));
    let with = |structs: Value| ("proved_with_invariant".to_string(), structs);
    let proved = ("proved".to_string(), Value::Null);
    let span = || with(json!(["Span"]));
    let expected = [
        ("width", vec![span(), span()]),
        ("Cursor::current", vec![with(json!(["Cursor"]))]),
        ("of_a_list", vec![span(), span(), proved.clone()]),
        ("of_an_enum", vec![span()]),
        ("of_a_generic_struct", vec![with(json!(["Pair"]))]),
        // Each place has only the struct that it needs.
        ("of_two", vec![with(json!(["Cursor"])), span(), span()]),
        ("never", vec![span()]),
        ("own", vec![proved.clone(), proved.clone()]),
    ];
    for (name, mut expected) in expected {
        let mut found = answers(&found, name);
        let key = |it: &(String, Value)| (it.0.clone(), it.1.to_string());
        found.sort_by_key(key);
        expected.sort_by_key(key);
        assert_eq!(found, expected, "{name}");
    }
    let mut after = answers(&found, "after_a_loop").into_iter();
    assert!(after.any(|it| it == span()));
    let open = answers(&found, "with_a_difference");
    assert_eq!(open, [("open".to_string(), Value::Null)]);
}

#[test]
fn the_text_and_the_numbers_keep_these_proofs_apart() {
    let folder = program(&[HEAD, DROP, PROVED].concat());
    let all = stdout(&aic(
        &folder,
        &["check", "main.liy", "--show-checks=all"],
        None,
    ));
    let line = "index (element) proved, with the invariant of `Cursor`: \
                `self.items[self.at]` in Cursor::current\n";
    assert!(all.contains(line), "{all}");
    let open = stdout(&aic(&folder, &["check", "main.liy", "--show-checks"], None));
    assert!(!open.contains("`self.items[self.at]`"), "{open}");

    let args = ["check", "main.liy", "--show-checks", "--json"];
    let report: Value = serde_json::from_str(&stdout(&aic(&folder, &args, None))).expect("JSON");
    let index = &report["programs"][0]["counts"]["index"];
    let expected = json!({
        "proved": 1, "not_reached": 0, "proved_with_invariant": 2, "counter": 0, "open": 0,
        "accepted": 0, "without_check": 0
    });
    assert_eq!(*index, expected);
    let line = "\n  index     3 places, 1 proved, 2 proved with an invariant, 0 open\n";
    assert!(open.contains(line), "{open}");
}

#[test]
fn a_run_agrees_with_these_proofs() {
    let folder = program(&[HEAD, DROP, PROVED].concat());
    let outputs = [None, Some("1")].map(|mode| {
        let out = aic(&folder, &["run", "main.liy"], mode);
        let errors = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{mode:?}: {errors}");
        stdout(&out)
    });
    assert_eq!(outputs[0], "208\n100\n101\ndropped\n");
    assert_eq!(outputs[0], outputs[1]);
}

/// Each program prints a struct whose invariant is false.
const BROKEN: [(&str, &str); 8] = [
    (
        "a `drop` method reads its value",
        r#"
struct Holder { span: Span }
impl Drop[Holder] {
    fn drop(self: Holder) -> () effects { io, concurrency } capabilities { io, concurrency } {
        show(self.span);
    }
}
fn change(n: Int) -> () effects { io, concurrency } capabilities { io, concurrency } {
    let mut holder = Holder { span: Span { low: 0, high: 1 } };
    holder.span.high = n;
}
fn main() -> Int effects { io, panic, concurrency } capabilities { io, concurrency } {
    let _ = panic.catch(|| change(-5));
    0
}
"#,
    ),
    (
        "a `drop` method puts it into a lock",
        r#"
struct Holder { span: Span, lock: Mutex[Span] }
impl Drop[Holder] {
    fn drop(self: Holder) -> () effects { io, concurrency } capabilities { io, concurrency } {
        let Ok(held) = concurrent.lock(self.lock) else { return };
        let mut guard = held;
        guard.value = self.span;
    }
}
fn change(lock: Mutex[Span], n: Int) -> () effects { io, concurrency } capabilities { io, concurrency } {
    let mut holder = Holder { span: Span { low: 0, high: 1 }, lock: lock };
    holder.span.end_at(n);
}
fn main() -> Int effects { io, panic, concurrency } capabilities { io, concurrency } {
    let Ok(lock) = concurrent.try_new_mutex(Span { low: 0, high: 1 }) else { return 1 };
    let _ = panic.catch(|| change(lock, -5));
    let Ok(guard) = concurrent.lock(lock) else { return 1 };
    show(guard.value);
    0
}
"#,
    ),
    (
        "a `drop` method sends it to a channel",
        r#"
struct Holder { spans: Vec[Span], sender: Sender[Span] }
impl Drop[Holder] {
    fn drop(self: Holder) -> () effects { io, concurrency } capabilities { io, concurrency } {
        let _ = concurrent.send(self.sender, self.spans[0]);
    }
}
fn change(sender: Sender[Span], n: Int) -> () effects { io, concurrency } capabilities { io, concurrency } {
    let mut holder = Holder { spans: [Span { low: 0, high: 1 }], sender: sender };
    holder.spans[0].high = n;
}
fn main() -> Int effects { io, panic, concurrency } capabilities { io, concurrency } {
    let (sender, receiver): (Sender[Span], Receiver[Span]) = concurrent.buffered_channel(4);
    let _ = panic.catch(|| change(sender, -5));
    let Ok(span) = concurrent.recv(receiver) else { return 1 };
    show(span);
    0
}
"#,
    ),
    (
        "a `drop` method of a generic struct",
        r#"
struct Holder[T] { value: T, use: Fn(T) -> () effects { io } }
impl[T] Drop[Holder[T]] {
    fn drop(self: Holder[T]) -> () effects { io, concurrency } capabilities { io, concurrency } {
        (self.use)(self.value);
    }
}
fn change(n: Int) -> () effects { io, concurrency } capabilities { io, concurrency } {
    let mut holder = Holder { value: Span { low: 0, high: 1 }, use: show };
    holder.value.high = n;
}
fn main() -> Int effects { io, panic, concurrency } capabilities { io, concurrency } {
    let _ = panic.catch(|| change(-5));
    0
}
"#,
    ),
    (
        "a place without its value",
        r#"
struct Step { size: Int } invariant size > 0
struct Names { all: Vec[Int], step: Step, span: Span }
struct Holder { names: Names }
impl Drop[Holder] {
    fn drop(self: Holder) -> () effects { io, concurrency } capabilities { io, concurrency } {
        let word = if self.names.step.size > 0 { "right" } else { "broken" };
        println_str(f"{word} {steps(self.names.step)}");
    }
}
fn steps(step: Step) -> Int {
    if step.size == 0 { -1 } else { 100 / step.size }
}
fn longer(names: Names, n: Int) -> Names {
    let more = 10 / n;
    Names { all: names.all.push(more), step: names.step, span: names.span }
}
fn replace(names: RefMut[Names], n: Int) -> () {
    *names = longer(*names, n);
}
fn change(n: Int) -> () effects { io, concurrency } capabilities { io, concurrency } {
    let mut holder = Holder { names: Names { all: [1], step: Step { size: 1 }, span: Span { low: 1, high: 1 } } };
    replace(&mut holder.names, n);
}
fn main() -> Int effects { io, panic, concurrency } capabilities { io, concurrency } {
    let _ = panic.catch(|| change(0));
    0
}
"#,
    ),
    (
        "`clear_panic`",
        r#"
fn read(lock: Mutex[Span]) -> () effects { io, concurrency } capabilities { io, concurrency } {
    let _ = concurrent.clear_panic(lock);
    let Ok(guard) = concurrent.lock(lock) else { return };
    show(guard.value);
}
fn change(lock: Mutex[Span], n: Int) -> () effects { io, concurrency } capabilities { io, concurrency } {
    let Ok(held) = concurrent.lock(lock) else { return };
    let mut guard = held;
    guard.value.high = n;
}
fn main() -> Int effects { io, panic, concurrency } capabilities { io, concurrency } {
    let Ok(lock) = concurrent.try_new_mutex(Span { low: 0, high: 1 }) else { return 1 };
    let _ = panic.catch(|| change(lock, -5));
    read(lock);
    0
}
"#,
    ),
    (
        "`clear_panic` in a closure",
        r#"
fn open(clear: Fn(Mutex[Span]) -> Result[Bool, ConcurrencyError] effects { concurrency }, lock: Mutex[Span]) -> () effects { concurrency } {
    let _ = clear(lock);
}
fn change(lock: Mutex[Span], n: Int) -> () effects { io, concurrency } capabilities { io, concurrency } {
    let Ok(held) = concurrent.lock(lock) else { return };
    let mut guard = held;
    guard.value.high = n;
}
fn main() -> Int effects { io, panic, concurrency } capabilities { io, concurrency } {
    let Ok(lock) = concurrent.try_new_mutex(Span { low: 0, high: 1 }) else { return 1 };
    let _ = panic.catch(|| change(lock, -5));
    let clear = |lock: Mutex[Span]| -> Result[Bool, ConcurrencyError] { concurrent.clear_panic(lock) };
    open(clear, lock);
    let Ok(guard) = concurrent.lock(lock) else { return 1 };
    show(guard.value);
    0
}
"#,
    ),
    (
        "`clear_rwlock_panic`",
        r#"
fn change(lock: RwLock[Span], n: Int) -> () effects { io, concurrency } capabilities { io, concurrency } {
    let Ok(held) = concurrent.write_lock(lock) else { return };
    let mut guard = held;
    guard.value.high = n;
}
fn main() -> Int effects { io, panic, concurrency } capabilities { io, concurrency } {
    let Ok(lock) = concurrent.try_new_rwlock(Span { low: 0, high: 1 }) else { return 1 };
    let _ = panic.catch(|| change(lock, -5));
    let _ = concurrent.clear_rwlock_panic(lock);
    let Ok(value) = concurrent.read_lock(lock) else { return 1 };
    show(value);
    0
}
"#,
    ),
];

#[test]
fn no_proof_counts_on_a_struct_that_a_panic_can_break() {
    for (name, text) in BROKEN {
        let text = [HEAD, DROP, text].concat();
        let folder = program(&text);
        for (function, places) in functions(&folder) {
            for place in places {
                let is_right = place["relies_on"].is_null();
                assert!(is_right, "{name}: {function}: {place}");
            }
        }
        let open = answers(&functions(&folder), "width");
        assert!(open.iter().all(|(answer, _)| answer == "open"), "{name}");
        // The program shows that the exception is needed.
        for mode in [None, Some("1")] {
            let out = aic(&folder, &["run", "main.liy"], mode);
            let errors = String::from_utf8_lossy(&out.stderr).into_owned();
            assert!(out.status.success(), "{name}: {errors}");
            assert!(stdout(&out).contains("broken "), "{name}: {}", stdout(&out));
        }
    }
}

/// The value of a `drop` method can have a `Span` in it, also when the names of its fields do
/// not say so.
const CAN_HOLD_IT: [&str; 6] = [
    "shape: Shape",
    "both: (Int, Option[Span])",
    "lock: Mutex[Span]",
    "read: Fn() -> Int",
    "part: Box[dyn Part]",
    "inner: Inner[Span]",
];

#[test]
fn the_types_in_a_drop_method_decide() {
    let text = |field: &str| {
        format!(
            "{HEAD}\nimport std.box;\n{DROP}
enum Shape {{ Line(Span), Nothing }}
struct Inner[T] {{ value: T }}
trait Part {{ fn size(&self) -> Int; }}
struct Holder {{ name: String, {field} }}
impl Drop[Holder] {{
    fn drop(self: Holder) -> () effects {{ io, concurrency }} capabilities {{ io, concurrency }} {{
        println_str(self.name);
    }}
}}
fn main() -> Int {{ 0 }}
"
        )
        .replace("\nimport std.box;\n", "\n")
        .replacen("import std.io;", "import std.box;\nimport std.io;", 1)
    };
    for field in CAN_HOLD_IT {
        let found = answers(&functions(&program(&text(field))), "width");
        assert!(found.iter().all(|(answer, _)| answer == "open"), "{field}");
    }
    let found = answers(&functions(&program(&text("inner: Inner[Int]"))), "width");
    let is_right = |(answer, _): &(String, Value)| answer == "proved_with_invariant";
    assert!(found.iter().all(is_right));
}

/// Each of these programs would give a broken struct to other code.
const REFUSED: [(&str, &str, &str); 9] = [
    (
        "E1341",
        "",
        "let mut span = Span { low: 0, high: 1 }; let _ = panic.catch(|| { span.high = -5; });",
    ),
    (
        "E1341",
        "",
        "let mut span = Span { low: 0, high: 1 }; let _ = panic.catch(|| { span.end_at(-5); });",
    ),
    (
        "E1341",
        "fn change(span: RefMut[Span]) -> () { span.high = -5; }",
        "let mut span = Span { low: 0, high: 1 }; let _ = panic.catch(|| { change(&mut span); });",
    ),
    (
        "E1340",
        "fn change(span: RefMut[Span]) -> () effects { panic } { let _ = panic.catch(|| { span.high = -5; }); }",
        "",
    ),
    (
        "E1332",
        "struct Borrowed { span: RefMut[Span] }",
        "",
    ),
    (
        "E1289",
        "",
        "let mut span = Span { low: 0, high: 1 }; let _ = concurrent.try_spawn(|| -> Int { span.high = -5; 1 });",
    ),
    (
        "E1289",
        "",
        "let mut span = Span { low: 0, high: 1 }; let _ = concurrent.try_spawn(|| -> Int { span.end_at(-5); 1 });",
    ),
    (
        "E1335",
        "fn change(n: RefMut[Int]) -> () { *n = -5; }",
        "let mut span = Span { low: 0, high: 1 }; change(&mut span.high);",
    ),
    (
        "E2123",
        "extern \"C\" fn change(span: Span) -> Span effects { };",
        "",
    ),
];

#[test]
fn the_compiler_closes_the_other_ways_to_a_broken_struct() {
    for (code, items, body) in REFUSED {
        let text = format!(
            "{HEAD}\n{items}\nfn main() -> Int effects {{ io, panic, concurrency }} \
             capabilities {{ io, concurrency }} {{\n    {body}\n    0\n}}\n"
        );
        let out = aic(&program(&text), &["check", "main.liy", "--json"], None);
        assert!(
            stdout(&out).contains(code),
            "{code}: {items} {body}: {}",
            stdout(&out)
        );
    }
}

/// A change that breaks the struct stops the closure, so no code after it gets the value.
#[test]
fn a_caught_panic_gives_no_broken_struct() {
    let text = [
        HEAD,
        r#"
struct Frame { span: Span, name: String }
fn by_reference(span: RefMut[Span]) -> () { span.high = -5; }
fn from(result: Result[Span, PanicInfo]) -> () effects { io } capabilities { io } {
    match result {
        Ok(span) => show(span),
        Err(_) => println_str("stopped"),
    }
}
fn main() -> Int effects { io, panic, concurrency } capabilities { io, concurrency } {
    from(panic.catch(|| -> Span { let mut all = [Span { low: 0, high: 1 }]; all[0].high = -5; all[0] }));
    from(panic.catch(|| -> Span { let mut both = (1, Span { low: 0, high: 1 }); both.1.high = -5; both.1 }));
    from(panic.catch(|| -> Span { let mut frame = Frame { span: Span { low: 0, high: 1 }, name: "a" }; frame.span.high = -5; frame.span }));
    from(panic.catch(|| -> Span { let mut span = Span { low: 0, high: 1 }; by_reference(&mut span); span }));
    from(panic.catch(|| -> Span { let mut span = Span { low: 0, high: 1 }; for _ in 0..3 { span.end_at(span.high - 1); }; span }));
    from(panic.catch(|| -> Span { let mut span = Span { low: 0, high: 1 }; span.high -= 5; span }));
    let Ok(shared) = concurrent.try_arc_new(Span { low: 0, high: 1 }) else { return 1 };
    let copy = concurrent.arc_clone(shared);
    let Ok(task) = concurrent.try_spawn(|| -> Span {
        let Ok(got) = concurrent.arc_get(copy) else { return Span { low: 0, high: 0 } };
        let mut span = got;
        span.high = -5;
        span
    }) else { return 1 };
    match concurrent.join_value(task) {
        Ok(span) => show(span),
        Err(_) => println_str("stopped"),
    };
    let Ok(span) = concurrent.arc_get(shared) else { return 1 };
    show(span);
    let Ok(lock) = concurrent.try_new_mutex(Span { low: 0, high: 1 }) else { return 1 };
    let _ = panic.catch(|| {
        let Ok(held) = concurrent.lock(lock) else { return };
        let mut guard = held;
        guard.value.high = -5;
    });
    match concurrent.lock(lock) {
        Ok(guard) => show(guard.value),
        Err(_) => println_str("marked"),
    };
    0
}
"#,
    ]
    .concat();
    let folder = program(&text);
    for (answer, structs) in answers(&functions(&folder), "width") {
        assert_eq!(
            (answer.as_str(), structs),
            ("proved_with_invariant", json!(["Span"]))
        );
    }
    let out = aic(&folder, &["run", "main.liy"], Some("1"));
    let errors = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{errors}");
    let expected = "stopped\n".repeat(7) + "right 0 1 2\nmarked\n";
    assert_eq!(stdout(&out), expected);
}

/// Only one of two structs with one name has an invariant, and the other can hold anything.
#[test]
fn a_struct_with_the_same_name_has_no_invariant() {
    let folder = tempdir().expect("a folder");
    let source = folder.path().join("src");
    fs::create_dir(&source).expect("make a folder");
    let span = |clause: &str| {
        format!(
            "struct Span {{ low: Int, high: Int }}{clause}\n\
             pub fn make(low: Int, high: Int) -> Span {{ Span {{ low: low, high: high }} }}\n\
             pub fn part(span: Span) -> Int {{ 100 / (span.high - span.low + 1) }}\n"
        )
    };
    let bounds = " invariant 0 <= low && low <= high && high <= 100";
    let files = [
        (
            "liyana.toml",
            "[package]\nname = \"two\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n".to_string(),
        ),
        ("src/a.liy", format!("module two.a;\n{}", span(bounds))),
        ("src/b.liy", format!("module two.b;\n{}", span(""))),
        (
            "src/main.liy",
            "module two.main;\nimport two.a;\nimport two.b;\n\
             fn main() -> Int { a.part(a.make(0, 1)) + b.part(b.make(0, 9)) }\n"
                .to_string(),
        ),
    ];
    for (name, text) in files {
        fs::write(folder.path().join(name), text).expect("write a file");
    }
    let args = ["check", ".", "--show-checks=all", "--json"];
    let report = stdout(&aic(&folder, &args, None));
    let report: Value = serde_json::from_str(&report).expect("JSON");
    let functions = report["programs"][0]["functions"].as_array();
    let functions = functions.unwrap_or_else(|| panic!("no functions: {report}"));
    let answers = |name: &str| {
        let part = functions.iter().find(|it| it["key"] == name);
        let places = part.and_then(|it| it["places"].as_array());
        let places = places.unwrap_or_else(|| panic!("no places in {name}: {report}"));
        let answers = places.iter().map(|it| it["answer"].as_str());
        answers.collect::<Option<Vec<_>>>().expect("answers")
    };
    assert_eq!(answers("two.a::part"), ["proved_with_invariant"; 3]);
    assert_eq!(answers("two.b::part"), ["open"; 3]);
}
